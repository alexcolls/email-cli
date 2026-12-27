//! Direct delivery: a relay on this computer, reachable at a Tor onion address,
//! that only takes mail for its owner.

use std::fmt;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use nostr_sdk::prelude::*;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};

use crate::mail::{self, View};
use crate::net::Net;
use crate::store::{Address, Store, make_dir, write};

const RETRY_OUTBOX: Duration = Duration::from_secs(60);
const TOR_START: Duration = Duration::from_secs(120);

/// Accepts mail for one address and saves it before the sender gets a receipt.
struct OnlyMyMail {
    store: Store,
    address: Address,
    keys: Keys,
}

impl fmt::Debug for OnlyMyMail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OnlyMyMail")
    }
}

impl OnlyMyMail {
    fn take(&self, wrap: &Event) -> WritePolicyResult {
        use MachineReadablePrefix::{Blocked, Duplicate, Error, Invalid};
        let mine = wrap.tags.public_keys().any(|k| k == self.address.pubkey);
        if wrap.kind != Kind::GiftWrap || !mine {
            return WritePolicyResult::reject(Blocked, "only mail for the owner of this relay");
        }
        if !self.store.is_known(&self.address, &wrap.id.to_hex()) {
            let Ok(mail) = mail::open(&self.keys, wrap) else {
                return WritePolicyResult::reject(Invalid, "not a readable email");
            };
            let id = wrap.id.to_hex();
            if let Err(e) = self.store.save_mail(&self.address, &id, &mail) {
                eprintln!("Cannot save a message: {e:#}");
                return WritePolicyResult::reject(Error, "cannot store mail right now");
            }
            let view = View::new(&mail, &self.store.bridges().unwrap_or_default());
            println!("📨 {} from {}: {}", &id[..8], view.from, view.subject);
        }
        // The mail is on disk. Answering here keeps it out of the relay's
        // memory, so nobody can fill that up.
        WritePolicyResult::ok_msg(Duplicate, "delivered")
    }
}

impl WritePolicy for OnlyMyMail {
    fn admit_event<'a>(
        &'a self,
        event: &'a Event,
        _: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = WritePolicyResult> + Send + 'a>> {
        Box::pin(async move { self.take(event) })
    }
}

#[derive(Debug)]
struct NoReading;

impl QueryPolicy for NoReading {
    fn admit_query<'a>(
        &'a self,
        _: &'a mut Filter,
        _: &'a SocketAddr,
    ) -> Pin<Box<dyn Future<Output = QueryPolicyResult> + Send + 'a>> {
        Box::pin(async {
            QueryPolicyResult::reject(MachineReadablePrefix::Blocked, "this relay only takes mail")
        })
    }
}

/// Start the relay on this computer only. Tor is what makes it reachable.
async fn start_relay(store: &Store, address: &Address, port: u16) -> Result<LocalRelay> {
    let relay = LocalRelay::builder()
        .addr(Ipv4Addr::LOCALHOST.into())
        .port(port)
        .max_connections(64)
        .max_websocket_message_size(256 * 1024)
        .max_event_size(256 * 1024)
        .write_policy(OnlyMyMail {
            store: store.clone(),
            address: address.clone(),
            keys: store.keys(address)?,
        })
        .query_policy(NoReading)
        .build();
    relay.run().await?;
    Ok(relay)
}

/// Start a private Tor. Returns it with the onion address of the relay.
async fn start_tor(
    store: &Store,
    address: &Address,
    socks: u16,
    relay: u16,
) -> Result<(Child, RelayUrl)> {
    // One onion per address: a shared one would show that they belong together.
    let dir = store.tor_dir(address);
    let (data, service) = (dir.join("data"), dir.join("service"));
    make_dir(&data)?;
    make_dir(&service)?;
    let torrc = dir.join("torrc");
    write(
        &torrc,
        &format!(
            "SocksPort 127.0.0.1:{socks}\n\
             DataDirectory {data:?}\n\
             HiddenServiceDir {service:?}\n\
             HiddenServicePort 80 127.0.0.1:{relay}\n\
             Log notice stdout\n\
             __OwningControllerProcess {}\n",
            std::process::id()
        ),
    )?;
    let mut tor = Command::new("tor")
        .arg("-f")
        .arg(&torrc)
        .args(["--defaults-torrc", "/dev/null"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("cannot start tor. Install it, for example: sudo apt install tor")?;

    let stdout = tor.stdout.take().context("tor has no output")?;
    let mut lines = BufReader::new(stdout).lines();
    let ready = async {
        let mut last = String::new();
        while let Some(line) = lines.next_line().await? {
            if line.contains("Bootstrapped 100%") {
                return Ok(());
            }
            last = line;
        }
        bail!("tor stopped: {last}")
    };
    tokio::time::timeout(TOR_START, ready)
        .await
        .context("tor could not connect in time")??;
    // Keep reading, or Tor would block once the pipe is full.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });

    let onion = std::fs::read_to_string(service.join("hostname"))?;
    let url = RelayUrl::parse(&format!("ws://{}", onion.trim()))?;
    Ok((tor, url))
}

fn free_port() -> Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

pub async fn run(mut net: Net, address: Address, direct_only: bool) -> Result<()> {
    let (relay_port, socks_port) = (free_port()?, free_port()?);
    let _relay = start_relay(&net.store, &address, relay_port).await?;
    println!("🧅 Starting Tor...");
    let (mut tor, onion) = start_tor(&net.store, &address, socks_port, relay_port).await?;

    // From here everything goes through this Tor. Publishing the onion address
    // over a normal connection would tie it to the user's IP.
    net.config.tor = Some(SocketAddr::from((Ipv4Addr::LOCALHOST, socks_port)));

    let mut mailbox = vec![onion.clone()];
    if !direct_only {
        mailbox.extend(net.config.relays.iter().cloned());
    }
    net.publish_mailbox(&address, &mailbox).await?;
    println!("✅ {} takes direct mail at {onion}", address.name);
    println!("   Keep this running. Press Ctrl+C to stop.");

    let mut terminate = signal(SignalKind::terminate())?;
    let mut retry = tokio::time::interval(RETRY_OUTBOX);
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = terminate.recv() => break,
            status = tor.wait() => bail!("tor stopped unexpectedly: {}", status?),
            _ = retry.tick() => {
                // In its own task, so that a slow delivery does not delay Ctrl+C.
                let net = net.clone();
                tokio::spawn(async move {
                    match net.flush_outbox().await {
                        Ok(0) => {}
                        Ok(n) => println!("📤 Delivered {n} queued message(s)"),
                        Err(e) => eprintln!("Outbox: {e:#}"),
                    }
                });
            }
        }
    }
    if !direct_only {
        println!("\nStopping. New mail goes to your public relays again...");
        net.publish_mailbox(&address, &net.config.relays).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::Draft;

    /// What an onion visitor can do: hand over valid mail, and nothing else.
    #[tokio::test]
    async fn relay_takes_only_mail_for_its_owner() {
        let dir = std::env::temp_dir().join(format!("email-serve-{}", std::process::id()));
        let store = Store::at(&dir).unwrap();
        let address = store.add("bob", &Keys::generate()).unwrap();
        let relay = start_relay(&store, &address, free_port().unwrap())
            .await
            .unwrap();
        let client = Client::new();
        client.add_relay(relay.url().await).await.unwrap();
        client.try_connect().await;

        let alice = Keys::generate();
        let draft = Draft {
            from: "a@nostr",
            to: "b@nostr",
            subject: "direct",
            body: "hello",
            thread: &[],
        };
        let accepted =
            async |event: &Event| !client.send_event(event).await.unwrap().success.is_empty();

        let good = draft.seal(&alice, address.pubkey, false).unwrap();
        assert!(accepted(&good).await);
        let saved = store.mails(&address).unwrap();
        assert_eq!(saved.len(), 1, "saved before the receipt");
        assert_eq!(saved[0].1.sender, Some(alice.public_key()));
        assert!(accepted(&good).await, "a retry gets a receipt too");
        assert_eq!(store.mails(&address).unwrap().len(), 1);

        let other = draft
            .seal(&alice, Keys::generate().public_key(), false)
            .unwrap();
        assert!(!accepted(&other).await, "mail for someone else");
        let note = EventBuilder::new(Kind::TextNote, "spam")
            .finalize(&alice)
            .unwrap();
        assert!(!accepted(&note).await, "not mail");
        let garbage = EventBuilder::new(Kind::GiftWrap, "garbage")
            .tag(Tag::public_key(address.pubkey))
            .finalize(&alice)
            .unwrap();
        assert!(!accepted(&garbage).await, "not decryptable");

        let read = client
            .fetch_events(Filter::new().kind(Kind::GiftWrap))
            .timeout(Duration::from_secs(3))
            .await
            .unwrap();
        assert!(read.is_empty(), "visitors cannot read");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
