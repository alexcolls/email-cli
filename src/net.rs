//! Everything that talks to the network: relays, bridge lookup, large messages.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use bitcoin_hashes::Sha256;
use nostr_sdk::prelude::*;
use tokio::sync::watch;
use tokio::task::{JoinSet, spawn_blocking};

use crate::mail;
use crate::store::{Address, Config, Mail, Outgoing, Store, npub};

/// Blob servers that Nostr Mail clients check as a last resort.
const BLOB_SERVERS: [&str; 4] = [
    "https://blossom.nmail.li",
    "https://blossom.yakihonne.com",
    "https://blossom.ditto.pub",
    "https://blossom.primal.net",
];
const MAX_BLOB_SIZE: u64 = 64 * 1024 * 1024;
/// A recipient writes their own relay list, so do not follow an endless one.
const MAX_RELAYS: usize = 8;
const PAGE: usize = 500;

/// How a message left this computer.
pub enum Delivery {
    /// Straight to the recipient's own computer.
    Direct,
    /// Stored, encrypted, on this many relays.
    Relays(usize),
}

/// Why a message did not leave.
pub enum Failure {
    /// Could work later: nobody reachable, or no mailbox published yet.
    Later(anyhow::Error),
    /// Every relay answered and said no.
    Refused(String),
}

impl From<anyhow::Error> for Failure {
    fn from(e: anyhow::Error) -> Self {
        Self::Later(e)
    }
}

pub struct Synced {
    pub new: usize,
    pub unreachable: Vec<RelayUrl>,
}

/// Whether a relay asked who is connecting (NIP-42), and how that went.
#[derive(Clone, Copy, PartialEq)]
enum Login {
    NotAsked,
    Pending,
    Accepted,
    Rejected,
}

struct Connection {
    client: Client,
    reached: Vec<RelayUrl>,
    logins: HashMap<RelayUrl, watch::Receiver<Login>>,
}

#[derive(Clone)]
pub struct Net {
    pub store: Store,
    pub config: Config,
}

impl Net {
    pub fn new(store: Store, config: Config) -> Self {
        // Two TLS backends end up compiled in, and rustls panics on the first
        // connection unless one is chosen. An error means it already was.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        Self { store, config }
    }

    fn timeout(&self, urls: &[RelayUrl]) -> Duration {
        // The first connection to an onion address regularly takes over 30 seconds.
        let secs = match self.config.tor {
            Some(_) if urls.iter().any(RelayUrl::is_onion) => 75,
            Some(_) => 30,
            None => 8,
        };
        Duration::from_secs(secs)
    }

    /// Connect to all relays at once.
    async fn connect(&self, urls: &[RelayUrl], identity: Keys) -> Result<Connection> {
        let mut builder = Client::builder().authenticator(SignerAuthenticator::new(identity));
        if let Some(tor) = self.config.tor {
            builder = builder.proxy(Proxy::all(tor));
        }
        let client = builder.build();
        let timeout = self.timeout(urls);
        let mut logins = HashMap::new();
        for url in urls {
            client
                .add_relay(url)
                .connect_timeout(timeout)
                .reconnect(false)
                .await?;
            // Listen before connecting, because relays ask right away.
            if let Some(relay) = client.relay(url).await? {
                logins.insert(url.clone(), watch_login(&relay));
            }
        }
        let connected = client.try_connect().timeout(timeout).await;
        Ok(Connection {
            client,
            reached: connected.success.into_keys().collect(),
            logins,
        })
    }

    /// Publish an event. Returns the relays that took it, and why others did not.
    async fn publish(
        &self,
        event: &Event,
        urls: &[RelayUrl],
    ) -> Result<(Vec<RelayUrl>, BTreeMap<RelayUrl, String>)> {
        let mut failed: BTreeMap<RelayUrl, String> = urls
            .iter()
            .map(|u| (u.clone(), "not reachable".to_owned()))
            .collect();
        // Relays may ask who is connecting. A throwaway key keeps the sender private.
        let Connection {
            client, reached, ..
        } = self.connect(urls, Keys::generate()).await?;
        let mut accepted = Vec::new();
        if !reached.is_empty() {
            let output = client
                .send_event(event)
                .to(&reached)
                .ok_timeout(self.timeout(urls))
                .await?;
            failed.extend(output.failed);
            accepted.extend(output.success.into_keys());
            failed.retain(|url, _| !accepted.contains(url));
        }
        client.shutdown().await;
        Ok((accepted, failed))
    }

    /// Fetch every event that matches, page by page. Also returns the relays
    /// that could not be asked.
    async fn fetch(
        &self,
        filter: Filter,
        urls: &[RelayUrl],
        identity: Keys,
    ) -> Result<(Vec<Event>, Vec<RelayUrl>)> {
        let Connection {
            client,
            reached,
            mut logins,
        } = self.connect(urls, identity).await?;
        let mut missing: Vec<RelayUrl> = urls.to_vec();
        missing.retain(|u| !reached.contains(u));

        let timeout = self.timeout(urls);
        let mut tasks = JoinSet::new();
        for url in reached {
            let (client, filter) = (client.clone(), filter.clone());
            let login = logins.remove(&url);
            tasks.spawn(async move {
                let result = fetch_from(&client, &url, filter, login, timeout).await;
                (url, result)
            });
        }
        let mut events = BTreeMap::new();
        while let Some(done) = tasks.join_next().await {
            match done? {
                (_, Ok(page)) => events.extend(page.into_iter().map(|e| (e.id, e))),
                (url, Err(_)) => missing.push(url),
            }
        }
        client.shutdown().await;
        Ok((events.into_values().collect(), missing))
    }

    /// The newest event of each kind by `author`, from the directory relays.
    async fn lists(&self, author: PublicKey, kinds: &[Kind]) -> Result<BTreeMap<Kind, Event>> {
        let filter = Filter::new().author(author).kinds(kinds.iter().copied());
        let urls = union(&self.config.discovery, &self.config.relays);
        let (events, missing) = self.fetch(filter, &urls, Keys::generate()).await?;
        ensure!(missing.len() < urls.len(), "no relay is reachable");
        let mut newest: BTreeMap<Kind, Event> = BTreeMap::new();
        for event in events {
            // Relays are not trusted to answer only what was asked.
            if event.pubkey == author
                && newest
                    .get(&event.kind)
                    .is_none_or(|e| e.created_at < event.created_at)
            {
                newest.insert(event.kind, event);
            }
        }
        Ok(newest)
    }

    /// Where a key wants its mail: its inbox list, else its general read relays.
    pub async fn mailbox(&self, owner: PublicKey) -> Result<Vec<RelayUrl>> {
        let lists = self
            .lists(owner, &[Kind::InboxRelays, Kind::RelayList])
            .await?;
        let mut relays: Vec<RelayUrl> = lists
            .get(&Kind::InboxRelays)
            .map(|e| nip17::extract_relay_list(e).collect())
            .unwrap_or_default();
        if relays.is_empty() {
            relays = lists
                .get(&Kind::RelayList)
                .map(|e| {
                    nip65::extract_relay_list(e)
                        .filter(|(_, meta)| *meta != Some(RelayMetadata::Write))
                        .map(|(url, _)| url)
                        .collect()
                })
                .unwrap_or_default();
        }
        relays.truncate(MAX_RELAYS);
        Ok(relays)
    }

    /// Tell the world which relays hold the mail of `address`.
    pub async fn publish_mailbox(&self, address: &Address, relays: &[RelayUrl]) -> Result<()> {
        let keys = self.store.keys(address)?;
        let list = InboxRelayList::new(relays.to_vec()).finalize(&keys)?;
        let urls = union(&self.config.discovery, &self.config.relays);
        let (accepted, failed) = self.publish(&list, &urls).await?;
        // Others look on the discovery relays, so one of those must have it.
        ensure!(
            accepted.iter().any(|r| self.config.discovery.contains(r)),
            "no discovery relay took the mailbox list ({})",
            reasons(&failed)
        );
        self.store.set_mailbox(address, relays)
    }

    /// Hand over an encrypted message, directly if the recipient is online.
    pub async fn deliver(&self, out: &Outgoing) -> Result<Delivery, Failure> {
        let (onion, public): (Vec<_>, Vec<_>) = self
            .mailbox(out.to)
            .await?
            .into_iter()
            .partition(RelayUrl::is_onion);
        if onion.is_empty() && public.is_empty() {
            return Err(anyhow!("the recipient has not published a mailbox yet").into());
        }
        if self.config.tor.is_some() && !onion.is_empty() {
            let (accepted, _) = self.publish(&out.wrap, &onion).await?;
            if !accepted.is_empty() {
                return Ok(Delivery::Direct);
            }
        }
        if public.is_empty() {
            let why = match self.config.tor {
                Some(_) => "the recipient is offline",
                None => "the recipient only takes direct mail, set TOR_SOCKS to reach them",
            };
            return Err(anyhow!(why).into());
        }
        let (accepted, failed) = self.publish(&out.wrap, &public).await?;
        if !accepted.is_empty() {
            return Ok(Delivery::Relays(accepted.len()));
        }
        let refused = |why: &String| {
            ["blocked:", "restricted:", "invalid:"]
                .iter()
                .any(|p| why.contains(p))
        };
        if failed.values().all(refused) {
            return Err(Failure::Refused(reasons(&failed)));
        }
        Err(anyhow!("no relay of the recipient took it ({})", reasons(&failed)).into())
    }

    /// Try everything in the outbox again, all at once. Returns how many
    /// messages left.
    pub async fn flush_outbox(&self) -> Result<usize> {
        let mut tasks = JoinSet::new();
        for out in self.store.outbox()? {
            let net = self.clone();
            tasks.spawn(async move { (net.deliver(&out).await, out) });
        }
        let mut sent = 0;
        while let Some(done) = tasks.join_next().await {
            match done? {
                (Ok(_), out) => {
                    self.store.unqueue(&out)?;
                    sent += 1;
                }
                (Err(Failure::Refused(why)), out) => {
                    self.store.unqueue(&out)?;
                    eprintln!("A queued message to {} was refused: {why}", npub(&out.to));
                }
                (Err(Failure::Later(_)), _) => {}
            }
        }
        Ok(sent)
    }

    /// Download new mail for `address`.
    pub async fn sync(&self, address: &Address) -> Result<Synced> {
        let keys = self.store.keys(address)?;
        let started = Timestamp::now();
        let mut filter = Filter::new().kind(Kind::GiftWrap).pubkey(address.pubkey);
        if let Some(since) = self.store.sync_since(address)? {
            filter = filter.since(since);
        }
        // Mail may still sit on relays that were used before RELAYS changed.
        let mut urls = union(&self.config.relays, &address.mailbox);
        urls.retain(|u| !u.is_onion());
        let (wraps, unreachable) = self.fetch(filter, &urls, keys.clone()).await?;

        let mut new = 0;
        for wrap in wraps {
            if self.store.is_known(address, &wrap.id.to_hex()) {
                continue;
            }
            match mail::open(&keys, &wrap) {
                Ok(mail) => {
                    self.store.save_mail(address, &wrap.id.to_hex(), &mail)?;
                    new += 1;
                }
                // Anyone can send garbage. It must not hide the mail behind it.
                Err(_) => self.store.ignore(address, &wrap.id)?,
            }
        }
        // A relay that was down may hold older mail, so look back as far next time.
        if unreachable.is_empty() {
            self.store.set_synced(address, started)?;
        }
        self.download_pending(address).await?;
        Ok(Synced { new, unreachable })
    }

    /// Download the contents of large messages that are still missing.
    async fn download_pending(&self, address: &Address) -> Result<()> {
        for (id, mut mail) in self.store.mails(address)? {
            if !mail.is_pending() {
                continue;
            }
            match self.download(&mail).await {
                Ok(mime) => {
                    mail.mime = mime;
                    self.store.save_mail(address, &id, &mail)?;
                }
                Err(e) => eprintln!("Message {} is not complete yet: {e:#}", &id[..8]),
            }
        }
        Ok(())
    }

    async fn download(&self, mail: &Mail) -> Result<String> {
        let tag = |name| mail.tag(name).with_context(|| format!("no {name} tag"));
        let hash = tag("x")?.to_lowercase();
        ensure!(
            hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()),
            "bad blob hash"
        );
        let key = BASE64.decode(tag("decryption-key")?)?;
        let nonce = BASE64.decode(tag("decryption-nonce")?)?;

        // Asking relays for the sender's servers shows who writes to you, and
        // those servers see your IP address. So only do it when nothing else works.
        let common = BLOB_SERVERS.map(str::to_owned).to_vec();
        let mut blob = find_blob(self.http()?, common, hash.clone()).await?;
        if blob.is_none() {
            let sender = mail.sender.context("no sender to ask")?;
            let lists = self.lists(sender, &[Kind::BlossomServerList]).await?;
            let servers = lists
                .values()
                .flat_map(|e| e.tags.iter())
                .filter_map(|t| match t.as_slice() {
                    [name, url, ..] if name == "server" => {
                        Some(url.trim_end_matches('/').to_owned())
                    }
                    _ => None,
                })
                .take(MAX_RELAYS)
                .collect();
            blob = find_blob(self.http()?, servers, hash).await?;
        }
        decrypt_blob(&blob.context("no server has it")?, &key, &nonce)
    }

    /// The key of a bridge, checked against the one used before.
    pub async fn bridge_key(&self, domain: &str) -> Result<PublicKey> {
        let pinned = self.store.pinned_bridge(domain)?;
        let agent = self.http()?;
        let url = format!("https://{domain}/.well-known/nostr.json?name=_smtp");
        let found = spawn_blocking(move || -> Result<PublicKey> {
            let json: serde_json::Value = serde_json::from_slice(&get(&agent, &url, 64 * 1024)?)?;
            let hex = json["names"]["_smtp"]
                .as_str()
                .context("this domain does not run a bridge")?;
            Ok(PublicKey::from_hex(hex)?)
        })
        .await?;
        match (pinned, found) {
            (Some(pinned), Ok(found)) if pinned != found => bail!(
                "the key of the bridge {domain} changed. Someone may be impersonating it. \
                 If its operator confirms the change, delete {} and try again",
                self.store.bridge_path(domain).display()
            ),
            (Some(pinned), _) => Ok(pinned),
            (None, Ok(found)) => {
                self.store.pin_bridge(domain, &found)?;
                Ok(found)
            }
            (None, Err(e)) => Err(e.context(format!("cannot look up the bridge {domain}"))),
        }
    }

    fn http(&self) -> Result<ureq::Agent> {
        self.http_agent(true)
    }

    /// Answers come back whatever their status, so that their errors can be read.
    pub fn http_agent(&self, https_only: bool) -> Result<ureq::Agent> {
        let mut config = ureq::Agent::config_builder()
            .https_only(https_only)
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(60)));
        if let Some(tor) = self.config.tor {
            // socks5h: the proxy resolves names, so DNS does not leak them.
            config = config.proxy(Some(ureq::Proxy::new(&format!("socks5h://{tor}"))?));
        }
        Ok(config.build().into())
    }
}

fn watch_login(relay: &Relay) -> watch::Receiver<Login> {
    let (sender, receiver) = watch::channel(Login::NotAsked);
    let mut notifications = relay.notifications();
    tokio::spawn(async move {
        while let Some(notification) = notifications.next().await {
            let login = match notification {
                RelayNotification::Message { message }
                    if matches!(*message, RelayMessage::Auth { .. }) =>
                {
                    Login::Pending
                }
                RelayNotification::Authenticated => Login::Accepted,
                RelayNotification::AuthenticationFailed => Login::Rejected,
                _ => continue,
            };
            if sender.send(login).is_err() {
                break;
            }
        }
    });
    receiver
}

/// Fetch from one relay. Some relays answer "nothing" until the login is
/// complete, instead of saying that one is needed, so ask those again.
async fn fetch_from(
    client: &Client,
    url: &RelayUrl,
    filter: Filter,
    login: Option<watch::Receiver<Login>>,
    timeout: Duration,
) -> Result<Vec<Event>> {
    let mut events = fetch_pages(client, url, filter.clone(), timeout).await?;
    if let Some(mut login) = login
        && *login.borrow() != Login::NotAsked
    {
        let done = login.wait_for(|l| *l != Login::Pending);
        let result = *tokio::time::timeout(timeout, done).await??;
        ensure!(result == Login::Accepted, "the relay rejected the login");
        events.extend(fetch_pages(client, url, filter, timeout).await?);
    }
    Ok(events)
}

/// Relays cap how much they return at once, so ask again for what is older
/// until nothing new comes.
async fn fetch_pages(
    client: &Client,
    url: &RelayUrl,
    filter: Filter,
    timeout: Duration,
) -> Result<Vec<Event>> {
    let mut seen = HashSet::new();
    let mut events = Vec::new();
    let mut page_filter = filter.limit(PAGE);
    loop {
        let page = client
            .fetch_events(ReqTarget::single(url, [page_filter.clone()]))
            .timeout(timeout)
            .await?;
        let Some(oldest) = page.iter().map(|e| e.created_at).min() else {
            break;
        };
        let before = events.len();
        events.extend(page.into_iter().filter(|e| seen.insert(e.id)));
        if events.len() == before {
            break;
        }
        page_filter = page_filter.until(oldest);
    }
    Ok(events)
}

/// The first copy of a blob that is what its hash says.
async fn find_blob(
    agent: ureq::Agent,
    servers: Vec<String>,
    hash: String,
) -> Result<Option<Vec<u8>>> {
    let search = move || {
        servers
            .iter()
            .filter_map(|server| get(&agent, &format!("{server}/{hash}"), MAX_BLOB_SIZE).ok())
            .find(|blob| Sha256::hash(blob).to_string() == hash)
    };
    Ok(spawn_blocking(search).await?)
}

fn get(agent: &ureq::Agent, url: &str, max: u64) -> Result<Vec<u8>> {
    let mut response = agent.get(url).call()?;
    ensure!(response.status().is_success(), "HTTP {}", response.status());
    let mut bytes = Vec::new();
    let mut reader = response.body_mut().as_reader().take(max + 1);
    reader.read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "the answer is too large");
    Ok(bytes)
}

fn decrypt_blob(blob: &[u8], key: &[u8], nonce: &[u8]) -> Result<String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| anyhow!("bad blob key"))?;
    let nonce: [u8; 12] = nonce.try_into().context("bad blob nonce")?;
    let mime = cipher
        .decrypt(&Nonce::from(nonce), blob)
        .map_err(|_| anyhow!("the blob cannot be decrypted"))?;
    Ok(String::from_utf8_lossy(&mime).into_owned())
}

fn union(a: &[RelayUrl], b: &[RelayUrl]) -> Vec<RelayUrl> {
    let mut all = a.to_vec();
    all.extend(b.iter().filter(|u| !a.contains(u)).cloned());
    all
}

fn reasons(failed: &BTreeMap<RelayUrl, String>) -> String {
    failed
        .iter()
        .map(|(url, why)| format!("{url}: {}", mail::clean_line(why)))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_round_trip_and_tampering() {
        let (key, nonce) = ([7u8; 32], [9u8; 12]);
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let mut blob = cipher
            .encrypt(&Nonce::from(nonce), b"Subject: hi\r\n\r\nbig".as_slice())
            .unwrap();
        assert_eq!(
            decrypt_blob(&blob, &key, &nonce).unwrap(),
            "Subject: hi\r\n\r\nbig"
        );
        blob[0] ^= 1;
        assert!(decrypt_blob(&blob, &key, &nonce).is_err());
        assert!(decrypt_blob(&blob, &key[..5], &nonce).is_err());
        assert!(decrypt_blob(&blob, &key, &nonce[..5]).is_err());
    }

    /// TLS is set up lazily, so a wrong setup only shows on a real connection.
    #[tokio::test]
    async fn tls_works_for_relays_and_https() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // Answers the handshake with something that is not TLS.
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = std::io::Write::write_all(&mut &stream, b"not tls");
            }
        });
        let dir = std::env::temp_dir().join(format!("email-tls-{}", std::process::id()));
        let store = Store::at(&dir).unwrap();
        let config = store.config().unwrap();
        let net = Net::new(store, config);

        // HTTPS first: a relay connection would set the TLS default for it.
        let agent = net.http().unwrap();
        let url = format!("https://127.0.0.1:{port}/");
        let got = spawn_blocking(move || get(&agent, &url, 10)).await;
        assert!(got.expect("no panic").is_err());
        let relay = RelayUrl::parse(&format!("wss://127.0.0.1:{port}")).unwrap();
        let connection = net.connect(&[relay], Keys::generate()).await.unwrap();
        assert!(connection.reached.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
