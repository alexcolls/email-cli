//! End to end: the real program against a relay on this computer.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use nostr_sdk::prelude::*;

const BRIDGE: &str = "bridge.invalid";

struct User {
    dir: PathBuf,
    relay: String,
    discovery: String,
}

impl Drop for User {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl User {
    /// A computer without any address yet.
    fn empty(relay: &RelayUrl, discovery: &RelayUrl) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self {
            dir: std::env::temp_dir().join(format!("email-cli-{}-{n}", std::process::id())),
            relay: relay.to_string(),
            discovery: discovery.to_string(),
        }
    }

    async fn new(name: &str, relay: &RelayUrl) -> Self {
        let user = Self::empty(relay, relay);
        let out = user.ok(&["create", name]).await;
        assert!(!out.contains("Nobody can write to it"), "{out}");
        user
    }

    async fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, "").await
    }

    async fn run_with(&self, args: &[&str], input: &str) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_email"));
        command
            .args(args)
            .env("EMAIL_DIR", &self.dir)
            .env("EMAIL_RELAYS", &self.relay)
            .env("EMAIL_DISCOVERY_RELAYS", &self.discovery)
            .env("EMAIL_BRIDGE_DOMAIN", BRIDGE)
            .env("EMAIL_TOR_SOCKS", "")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let input = input.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut child = command.spawn().unwrap();
            // Fails if the program ended without reading, which is fine.
            let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
            child.wait_with_output().unwrap()
        })
        .await
        .unwrap()
    }

    async fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args).await;
        let text = String::from_utf8(out.stdout).unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {text}{errors}");
        text
    }

    async fn keys(&self) -> Keys {
        Keys::parse(self.ok(&["export"]).await.trim()).unwrap()
    }

    async fn npub(&self) -> String {
        self.keys().await.public_key().to_bech32().unwrap()
    }

    /// Check for mail and read the only message.
    async fn read_only_message(&self) -> String {
        let inbox = self.ok(&["inbox"]).await;
        let ids: Vec<_> = inbox
            .lines()
            .filter_map(|l| l.strip_prefix("ID: "))
            .collect();
        assert_eq!(ids.len(), 1, "{inbox}");
        self.ok(&["read", ids[0]]).await
    }

    fn pin_bridge(&self, key: &PublicKey) {
        std::fs::write(self.dir.join("bridges").join(BRIDGE), key.to_hex()).unwrap();
    }
}

async fn relay(port: u16) -> LocalRelay {
    let relay = LocalRelay::builder().port(port).build();
    relay.run().await.unwrap();
    relay
}

async fn free_relay() -> LocalRelay {
    start(LocalRelay::builder).await
}

/// Start a relay on a random port. Something else can take the port just before
/// the relay does, so try again on another one.
async fn start(builder: impl Fn() -> LocalRelayBuilder) -> LocalRelay {
    for _ in 0..5 {
        let relay = builder().build();
        if relay.run().await.is_ok() {
            return relay;
        }
    }
    panic!("no relay could start");
}

fn email(author: &Keys, to: PublicKey, tags: Vec<Tag>, mime: &str) -> Event {
    let rumor = UnsignedEvent::new(
        author.public_key(),
        Timestamp::now(),
        Kind::Custom(1301),
        tags,
        mime,
    );
    GiftWrapBuilder::new(to, rumor).finalize(author).unwrap()
}

#[tokio::test]
async fn message_arrives_unchanged() {
    let relay = free_relay().await;
    let url = relay.url().await;
    let (alice, bob) = tokio::join!(User::new("alice", &url), User::new("bob", &url));
    let subject = r#"Héllo "wörld" $(id) 🎉"#;
    let body =
        "Line one: ñ 漢字\n\"\"\"\nprint('pwned')\n$(touch /tmp/x) `id` \\n %s\n.\nlast line";

    let sent = alice.ok(&["send", &bob.npub().await, subject, body]).await;
    assert!(sent.contains("stored on 1 relay"), "{sent}");
    let message = bob.read_only_message().await;

    assert!(
        message.contains(&format!("Subject: {subject}\n")),
        "{message}"
    );
    assert!(message.contains(&format!("\n\n{body}")), "{message}");
    assert!(message.contains(&format!("From: {}@nostr\n", alice.npub().await)));
    assert!(!message.contains("⚠️"), "{message}");
    // A second check must not show it twice.
    assert!(bob.ok(&["inbox"]).await.contains("1 message(s), 0 new"));
}

#[tokio::test]
async fn relay_never_sees_sender_or_content() {
    let relay = free_relay().await;
    let url = relay.url().await;
    let (alice, bob) = tokio::join!(User::new("alice", &url), User::new("bob", &url));
    alice
        .ok(&["send", &bob.npub().await, "topsecret", "topsecret"])
        .await;

    let client = Client::new();
    client.add_relay(&url).await.unwrap();
    client.try_connect().await;
    let stored = client
        .fetch_events(Filter::new().kind(Kind::GiftWrap))
        .timeout(Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
    let json = stored.first().unwrap().as_json();
    assert!(!json.contains(&alice.keys().await.public_key().to_hex()));
    assert!(!json.contains("topsecret"));

    // The message itself must not reveal this computer's name either.
    let gift = UnwrappedGift::from_gift_wrap(&bob.keys().await, stored.first().unwrap()).unwrap();
    let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    let id = gift
        .rumor
        .content
        .lines()
        .find(|l| l.starts_with("Message-ID:"))
        .unwrap();
    assert!(id.trim_end().ends_with("@nostr>"), "{id}");
    assert!(host.trim().is_empty() || !gift.rumor.content.contains(host.trim()));
}

#[tokio::test]
async fn forged_senders_are_exposed_and_garbage_does_not_block() {
    let relay = free_relay().await;
    let bob = User::new("bob", &relay.url().await).await;
    let to = bob.keys().await.public_key();
    let mallory = Keys::generate();
    let victim = Keys::generate();

    // Not decryptable at all.
    let garbage = EventBuilder::new(Kind::GiftWrap, "garbage")
        .tag(Tag::public_key(to))
        .finalize(&mallory)
        .unwrap();
    relay.add_event(garbage).await.unwrap();

    // Signed by Mallory, but the inner event claims the victim wrote it.
    let mut rumor = UnsignedEvent::new(
        victim.public_key(),
        Timestamp::now(),
        Kind::Custom(1301),
        [],
        "Subject: impersonated\r\n\r\nx",
    );
    rumor.ensure_id();
    let sealed = mallory.nip44_encrypt(&to, &rumor.as_json()).unwrap();
    let seal = EventBuilder::new(Kind::Seal, sealed)
        .finalize(&mallory)
        .unwrap();
    let outer = Keys::generate();
    let wrapped = outer.nip44_encrypt(&to, &seal.as_json()).unwrap();
    let forged = EventBuilder::new(Kind::GiftWrap, wrapped)
        .tag(Tag::public_key(to))
        .finalize(&outer)
        .unwrap();
    relay.add_event(forged).await.unwrap();

    // Honest signature, dishonest From header, and terminal escape codes.
    let mime = "From: Your Bank <security@bank.example>\r\n\
                Subject: =?utf-8?B?G1szMW1yZWQbXTA7dGl0bGUH?=\r\n\r\n\
                \u{1b}[2J\u{1b}]0;owned\u{7}visible\u{202e}txt\r\n";
    relay
        .add_event(email(&mallory, to, vec![], mime))
        .await
        .unwrap();

    let message = bob.read_only_message().await;
    let mallory = mallory.public_key().to_bech32().unwrap();
    assert!(
        message.contains(&format!("From: {mallory}@nostr\n")),
        "{message}"
    );
    assert!(
        message.contains("says it is from security@bank.example, which is not verified"),
        "{message}"
    );
    assert!(message.contains("visible"));
    let unsafe_char = |c: char| (c.is_control() && c != '\n') || c == '\u{202e}';
    assert!(!message.contains(unsafe_char), "{message:?}");
}

#[tokio::test]
async fn outbox_keeps_mail_until_the_relay_is_back() {
    let first = free_relay().await;
    let url = first.url().await;
    let port = url.as_str().rsplit(':').next().unwrap();
    let port: u16 = port.trim_end_matches('/').parse().unwrap();
    let (alice, bob) = tokio::join!(User::new("alice", &url), User::new("bob", &url));
    let to = bob.npub().await;

    first.shutdown();
    drop(first);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = alice.ok(&["send", &to, "late", "but here"]).await;
    assert!(sent.contains("in your outbox"), "{sent}");

    // The new relay is empty, so Bob has to publish his mailbox again.
    let second = relay(port).await;
    let list = InboxRelayList::new([url])
        .finalize(&bob.keys().await)
        .unwrap();
    second.add_event(list).await.unwrap();
    let inbox = alice.ok(&["inbox"]).await;
    assert!(inbox.contains("Sent 1 queued message(s)"), "{inbox}");
    assert!(bob.read_only_message().await.contains("but here"));
    assert!(!alice.ok(&["inbox"]).await.contains("queued"));
}

#[tokio::test]
async fn exported_key_restores_the_address() {
    let (old, new) = tokio::join!(free_relay(), free_relay());
    let (old_url, new_url) = (old.url().await, new.url().await);
    let (alice, bob) = tokio::join!(User::new("alice", &old_url), User::new("bob", &old_url));
    let npub = bob.npub().await;
    alice.ok(&["send", &npub, "one", "before the move"]).await;
    let key = bob.ok(&["export"]).await;

    // Relay lists are dated to the second, and of two with the same date a relay
    // may keep either one.
    tokio::time::sleep(Duration::from_millis(1100)).await;

    // Another computer with other relays: it has to find the mail on the old one.
    let moved = User::empty(&new_url, &old_url);
    let out = moved.run_with(&["import", "bob"], &key).await;
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains(&npub) && text.contains("1 message(s), 1 new"),
        "{text}"
    );
    assert!(!text.contains(key.trim()), "the key was printed");
    assert!(moved.read_only_message().await.contains("before the move"));

    // New mail must go to the relay of this computer.
    alice.ok(&["send", &npub, "two", "after the move"]).await;
    let inbox = moved.ok(&["inbox"]).await;
    assert!(inbox.contains("2 message(s), 1 new"), "{inbox}");
    let inbox = bob.ok(&["inbox"]).await;
    assert!(inbox.contains("1 message(s), 1 new"), "{inbox}");

    let again = moved.run_with(&["import", "copy"], &key).await;
    let errors = String::from_utf8_lossy(&again.stderr).into_owned();
    assert!(errors.contains("already have this address"), "{errors}");
    for bad in ["", "nsec1wrong", &npub] {
        let out = moved.run_with(&["import", "bad"], bad).await;
        let errors = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(errors.contains("not a valid private key"), "{errors}");
        assert!(bad.is_empty() || !errors.contains(bad), "{errors}");
    }
    let out = moved.run_with(&["import", key.trim()], &key).await;
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(errors.contains("looks like a private key"), "{errors}");
    assert_eq!(moved.ok(&["list"]).await.lines().count(), 1);
}

#[tokio::test]
async fn reply_answers_the_signer_from_the_address_that_got_the_mail() {
    let relay = free_relay().await;
    let url = relay.url().await;
    let (alice, bob) = tokio::join!(User::new("alice", &url), User::new("bob", &url));
    let (alice_npub, bob_npub) = (alice.npub().await, bob.npub().await);
    alice.ok(&["send", &bob_npub, "Lunch", "Friday?"]).await;
    let id = |inbox: String| {
        let line = inbox.lines().find_map(|l| l.strip_prefix("ID: "));
        line.unwrap().to_owned()
    };
    let first = id(bob.ok(&["inbox"]).await);

    // Another address is the current one now. It must not be the one to answer.
    bob.ok(&["create", "other"]).await;
    let out = bob.run_with(&["reply", &first], "Yes, at noon").await;
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains(&format!("To: {alice_npub}@nostr")), "{text}");
    let answer = alice.read_only_message().await;
    assert!(
        answer.contains(&format!("From: {bob_npub}@nostr")),
        "{answer}"
    );
    assert!(answer.contains("Subject: Re: Lunch\n") && answer.contains("Yes, at noon"));

    // An answer to the answer does not pile up "Re:".
    let second = id(alice.ok(&["inbox"]).await);
    alice.ok(&["reply", &second, "Good"]).await;
    let inbox = bob.ok(&["inbox", "bob"]).await;
    assert!(inbox.contains("Subject: Re: Lunch\n") && !inbox.contains("Re: Re:"));

    // Nothing is sent to whoever pretends to be someone else.
    let mime = "From: boss@example.com\r\nSubject: urgent\r\n\r\npay";
    let to = alice.keys().await.public_key();
    let forged = email(&Keys::generate(), to, vec![], mime);
    let forged_id = forged.id.to_hex();
    relay.add_event(forged).await.unwrap();
    alice.ok(&["inbox"]).await;
    let out = alice.run(&["reply", &forged_id, "ok"]).await;
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && errors.contains("not answered"),
        "{errors}"
    );
    assert!(!alice.run(&["reply", "zzzz", "ok"]).await.status.success());
}

#[tokio::test]
async fn inbox_warns_while_only_direct_mail_arrives() {
    let relay = free_relay().await;
    let bob = User::new("bob", &relay.url().await).await;
    let onion = format!("ws://{}.onion", "a".repeat(56));
    let path = bob.dir.join("addresses.json");
    let mut list: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let warning = "only takes direct mail";
    assert!(!bob.ok(&["inbox"]).await.contains(warning));
    for (mailbox, warns) in [(vec![&onion], true), (vec![&onion, &bob.relay], false)] {
        list[0]["mailbox"] = serde_json::json!(mailbox);
        std::fs::write(&path, list.to_string()).unwrap();
        assert_eq!(bob.ok(&["inbox"]).await.contains(warning), warns);
    }
}

#[tokio::test]
async fn relays_that_require_a_login_work() {
    let relay = start(|| {
        LocalRelay::builder()
            .nip42(LocalRelayBuilderNip42::read_and_write())
            .auth_dm(true)
    })
    .await;
    let url = relay.url().await;
    let (alice, bob) = tokio::join!(User::new("alice", &url), User::new("bob", &url));
    alice
        .ok(&["send", &bob.npub().await, "hi", "past the login"])
        .await;
    assert!(bob.read_only_message().await.contains("past the login"));
}

#[tokio::test]
async fn bridge_gets_routing_tags_and_impostors_are_flagged() {
    let relay = free_relay().await;
    let url = relay.url().await;
    let alice = User::new("alice", &url).await;
    let bridge = Keys::generate();
    alice.pin_bridge(&bridge.public_key());
    relay
        .add_event(
            InboxRelayList::new([url.clone()])
                .finalize(&bridge)
                .unwrap(),
        )
        .await
        .unwrap();
    let npub = alice.npub().await;

    // Out: Alice to an ordinary address.
    let sent = alice.ok(&["send", "bob@example.com", "hi", "there"]).await;
    assert!(sent.contains("can read this message"), "{sent}");
    let client = Client::new();
    client.add_relay(&url).await.unwrap();
    client.try_connect().await;
    let wraps = client
        .fetch_events(Filter::new().pubkey(bridge.public_key()))
        .timeout(Duration::from_secs(5))
        .await
        .unwrap();
    let rumor = UnwrappedGift::from_gift_wrap(&bridge, wraps.first().unwrap())
        .unwrap()
        .rumor;
    let tag = |name: &str| {
        rumor
            .tags
            .iter()
            .find(|t| t.as_slice()[0] == name)
            .map(|t| t.as_slice()[1].clone())
    };
    assert_eq!(tag("mail-from"), Some(format!("{npub}@{BRIDGE}")));
    assert_eq!(tag("rcpt-to").as_deref(), Some("bob@example.com"));
    assert!(rumor.content.contains("bob@example.com"));

    // In: the real bridge, then someone who only pretends to be one.
    let to = alice.keys().await.public_key();
    let tags = || vec![Tag::custom("mail-from", ["bob@example.com"])];
    let mime = "From: Bob <bob@example.com>\r\nSubject: re\r\n\r\n<ok>";
    for author in [&bridge, &Keys::generate()] {
        relay
            .add_event(email(author, to, tags(), mime))
            .await
            .unwrap();
    }
    let inbox = alice.ok(&["inbox"]).await;
    let real = format!("From: Bob <bob@example.com> (via {BRIDGE})");
    assert_eq!(inbox.matches(&real).count(), 1, "{inbox}");
    assert_eq!(
        inbox.matches("no bridge you use signed it").count(),
        1,
        "{inbox}"
    );
}

#[tokio::test]
async fn bad_input_is_rejected_and_keys_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let relay = free_relay().await;
    let alice = User::new("alice", &relay.url().await).await;
    let npub = alice.npub().await;
    let (start, last) = npub.split_at(npub.len() - 1);
    let typo = format!("{start}{}", if last == "x" { "q" } else { "x" });
    let large = "a".repeat(40_000);

    for to in [
        &typo,
        "bob",
        "a b@example.com",
        "x@y@example.com",
        "<a@example.com>",
    ] {
        let out = alice.run(&["send", to, "s", "b"]).await;
        assert!(!out.status.success(), "{to} was accepted");
    }
    let out = alice.run(&["send", &npub, "s", &large]).await;
    assert!(String::from_utf8_lossy(&out.stderr).contains("too large"));
    assert!(!alice.run(&["create", "alice"]).await.status.success());
    assert!(!alice.run(&["create", "../x"]).await.status.success());

    let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let key = alice.keys().await.public_key().to_hex();
    assert_eq!(mode(alice.dir.clone()), 0o700);
    assert_eq!(mode(alice.dir.join("keys").join(&key)), 0o600);

    // Without an explicit yes, nothing is deleted.
    assert!(alice.ok(&["delete", "alice"]).await.contains("Cancelled"));
    assert!(alice.ok(&["list"]).await.contains("alice"));
    alice.ok(&["delete", "alice", "--yes"]).await;
    assert!(!alice.dir.join("keys").join(&key).exists());
}
