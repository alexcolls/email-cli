//! Everything kept on disk: configuration, keys, received mail and the outbox.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::net::SocketAddr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use nostr_sdk::prelude::*;
use serde::{Deserialize, Serialize};

use crate::gmail::Login;
use crate::mail::Bridges;

/// Gift wrap timestamps are randomized up to two days back, so every sync has
/// to look further back than that.
const SYNC_OVERLAP: u64 = 3 * 24 * 60 * 60;

#[derive(Clone)]
pub struct Config {
    pub relays: Vec<RelayUrl>,
    pub discovery: Vec<RelayUrl>,
    pub bridge: String,
    pub tor: Option<SocketAddr>,
    /// The user's own Google OAuth client, an ID and a secret, for Gmail.
    pub gmail: Option<(String, String)>,
    /// Where Google's services are, when not at Google: only for tests.
    pub google: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Address {
    pub name: String,
    pub pubkey: PublicKey,
    pub created: u64,
    /// The mailbox list last published for this address, empty if none was.
    #[serde(default)]
    pub mailbox: Vec<RelayUrl>,
}

impl Address {
    pub fn npub(&self) -> String {
        npub(&self.pubkey)
    }
}

pub fn npub(key: &PublicKey) -> String {
    let Ok(npub) = key.to_bech32();
    npub
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Mail {
    /// Key that signed the message. Verified before the mail is stored.
    /// `None` for mail from the user's Gmail account, which Gmail checked.
    pub sender: Option<PublicKey>,
    pub sent: u64,
    pub tags: Vec<Vec<String>>,
    /// Empty until the encrypted blob of a large message was downloaded.
    pub mime: String,
}

impl Mail {
    pub fn tag(&self, name: &str) -> Option<&str> {
        self.tags
            .iter()
            .find(|t| t.first().is_some_and(|n| n == name))
            .and_then(|t| t.get(1))
            .map(String::as_str)
    }

    pub fn is_pending(&self) -> bool {
        self.mime.is_empty() && self.tag("x").is_some()
    }
}

#[derive(Serialize, Deserialize)]
pub struct Outgoing {
    pub to: PublicKey,
    pub wrap: Event,
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    /// Leave Gmail out, as if no account were linked and none of its mail were here.
    pub no_gmail: bool,
}

impl Store {
    pub fn open(no_gmail: bool) -> Result<Self> {
        let dir = match std::env::var_os("EMAIL_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => std::env::home_dir()
                .context("no home directory")?
                .join(".config/email-cli"),
        };
        Ok(Self {
            no_gmail,
            ..Self::at(&dir)?
        })
    }

    pub fn at(dir: &Path) -> Result<Self> {
        let store = Self {
            dir: dir.to_owned(),
            no_gmail: false,
        };
        for sub in ["", "keys", "mail", "outbox", "bridges", "gmail"] {
            make_dir(&store.dir.join(sub))?;
        }
        Ok(store)
    }

    /// Settings come from `EMAIL_<NAME>` variables, then `.env`, then defaults.
    pub fn config(&self) -> Result<Config> {
        let file = read_optional(&self.dir.join(".env"))?.unwrap_or_default();
        let file: HashMap<&str, &str> = file
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim(), v.trim().trim_matches(['"', '\''])))
            .collect();
        let get = |name: &str, default: &str| {
            std::env::var(format!("EMAIL_{name}"))
                .ok()
                .or_else(|| file.get(name).map(ToString::to_string))
                .unwrap_or_else(|| default.to_owned())
        };
        let relays = |name: &str, default: &str| -> Result<Vec<RelayUrl>> {
            get(name, default)
                .split([' ', ','])
                .filter(|s| !s.is_empty())
                .map(|s| RelayUrl::parse(s).with_context(|| format!("{name}: bad relay \"{s}\"")))
                .collect()
        };
        let tor = get("TOR_SOCKS", "");
        let (id, secret) = (get("GMAIL_CLIENT_ID", ""), get("GMAIL_CLIENT_SECRET", ""));
        let google = get("GOOGLE_API", "");
        let config = Config {
            relays: relays(
                "RELAYS",
                "wss://relay.primal.net wss://nos.lol wss://nostr.mom",
            )?,
            discovery: relays(
                "DISCOVERY_RELAYS",
                "wss://purplepag.es wss://indexer.coracle.social wss://relay.damus.io",
            )?,
            bridge: get("BRIDGE_DOMAIN", "uid.ovh").to_lowercase(),
            // A bad value must stop the program: ignoring it would expose the user's IP.
            tor: (!tor.is_empty())
                .then(|| tor.parse())
                .transpose()
                .context("TOR_SOCKS must look like 127.0.0.1:9050")?,
            gmail: (!id.is_empty() && !secret.is_empty()).then_some((id, secret)),
            google: (!google.is_empty()).then_some(google),
        };
        ensure!(!config.relays.is_empty(), "RELAYS is empty");
        // It gets the Gmail login, so plain HTTP only to a test server here.
        ensure!(
            config.google.as_ref().is_none_or(|url| {
                url.starts_with("https://") || url.starts_with("http://127.0.0.1:")
            }),
            "GOOGLE_API must start with https://"
        );
        ensure!(
            config
                .bridge
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
                && config.bridge.contains('.')
                && !config.bridge.starts_with('.'),
            "BRIDGE_DOMAIN must be a domain name"
        );
        Ok(config)
    }

    pub fn addresses(&self) -> Result<Vec<Address>> {
        match read_optional(&self.dir.join("addresses.json"))? {
            Some(json) => serde_json::from_str(&json).context("addresses.json is damaged"),
            None => Ok(Vec::new()),
        }
    }

    fn save_addresses(&self, list: &[Address]) -> Result<()> {
        write(
            &self.dir.join("addresses.json"),
            &serde_json::to_string_pretty(list)?,
        )
    }

    pub fn add(&self, name: &str, keys: &Keys) -> Result<Address> {
        let mut list = self.addresses()?;
        ensure!(
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || "._-+".contains(c)),
            "a name can only contain letters, digits and . _ - +"
        );
        ensure!(
            !list.iter().any(|a| a.name == name),
            "you already have an address named {name}"
        );
        if let Some(same) = list.iter().find(|a| a.pubkey == keys.public_key()) {
            bail!("you already have this address, it is named {}", same.name);
        }
        let address = Address {
            name: name.to_owned(),
            pubkey: keys.public_key(),
            created: Timestamp::now().as_secs(),
            mailbox: Vec::new(),
        };
        let Ok(nsec) = keys.secret_key().to_bech32();
        // The key goes first: an address without its key would be useless.
        write(&self.key_path(&address), &nsec)?;
        list.push(address.clone());
        self.save_addresses(&list)?;
        self.set_current(&address)?;
        Ok(address)
    }

    pub fn delete(&self, address: &Address) -> Result<()> {
        let mut list = self.addresses()?;
        list.retain(|a| a.pubkey != address.pubkey);
        self.save_addresses(&list)?;
        if self.current()?.is_some_and(|c| c.pubkey == address.pubkey) {
            fs::remove_file(self.dir.join("current"))?;
        }
        for dir in [self.mail_dir(address), self.tor_dir(address)] {
            if dir.exists() {
                fs::remove_dir_all(dir)?;
            }
        }
        self.set_gmail(address, None)?;
        fs::remove_file(self.key_path(address))?;
        Ok(())
    }

    fn gmail_path(&self, address: &Address) -> PathBuf {
        self.dir.join("gmail").join(address.pubkey.to_hex())
    }

    /// The Gmail account linked to `address`, if any.
    pub fn gmail(&self, address: &Address) -> Result<Option<Login>> {
        if self.no_gmail {
            return Ok(None);
        }
        read_optional(&self.gmail_path(address))?
            .map(|json| serde_json::from_str(&json).context("the saved Gmail login is damaged"))
            .transpose()
    }

    pub fn set_gmail(&self, address: &Address, login: Option<&Login>) -> Result<()> {
        let path = self.gmail_path(address);
        match login {
            Some(login) => write(&path, &serde_json::to_string(login)?),
            None => match fs::remove_file(path) {
                Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            },
        }
    }

    pub fn set_mailbox(&self, address: &Address, mailbox: &[RelayUrl]) -> Result<()> {
        let mut list = self.addresses()?;
        for a in list.iter_mut().filter(|a| a.pubkey == address.pubkey) {
            a.mailbox = mailbox.to_vec();
        }
        self.save_addresses(&list)
    }

    pub fn set_current(&self, address: &Address) -> Result<()> {
        write(&self.dir.join("current"), &address.pubkey.to_hex())
    }

    pub fn current(&self) -> Result<Option<Address>> {
        let Some(hex) = read_optional(&self.dir.join("current"))? else {
            return Ok(None);
        };
        Ok(self
            .addresses()?
            .into_iter()
            .find(|a| a.pubkey.to_hex() == hex.trim()))
    }

    /// Find an address by name or by any part of its name or npub. Without a
    /// query, the current address.
    pub fn find(&self, query: Option<&str>) -> Result<Address> {
        let Some(query) = query else {
            return self
                .current()?
                .context("no current address, create one with: email create");
        };
        let list = self.addresses()?;
        if let Some(exact) = list.iter().find(|a| a.name == query) {
            return Ok(exact.clone());
        }
        let key = query.split('@').next().unwrap_or(query);
        let mut found: Vec<Address> = list
            .into_iter()
            .filter(|a| a.name.contains(query) || a.npub().contains(key))
            .collect();
        match found.len() {
            0 => bail!("no address matches \"{query}\""),
            1 => Ok(found.remove(0)),
            _ => {
                let names: Vec<_> = found.iter().map(|a| a.name.as_str()).collect();
                bail!(
                    "\"{query}\" matches several addresses: {}",
                    names.join(", ")
                )
            }
        }
    }

    fn key_path(&self, address: &Address) -> PathBuf {
        self.dir.join("keys").join(address.pubkey.to_hex())
    }

    pub fn keys(&self, address: &Address) -> Result<Keys> {
        let path = self.key_path(address);
        let nsec = fs::read_to_string(&path)
            .with_context(|| format!("cannot read the private key {}", path.display()))?;
        Keys::parse(nsec.trim()).context("the private key file is damaged")
    }

    pub fn tor_dir(&self, address: &Address) -> PathBuf {
        self.dir.join("tor").join(address.pubkey.to_hex())
    }

    fn mail_dir(&self, address: &Address) -> PathBuf {
        self.dir.join("mail").join(address.pubkey.to_hex())
    }

    fn mail_path(&self, address: &Address, id: &str) -> PathBuf {
        self.mail_dir(address).join(id).with_extension("json")
    }

    pub fn is_known(&self, address: &Address, id: &str) -> bool {
        self.mail_path(address, id).exists()
    }

    /// Remember a wrap that can never be read, so it is not tried again.
    pub fn ignore(&self, address: &Address, id: &EventId) -> Result<()> {
        make_dir(&self.mail_dir(address))?;
        write(&self.mail_path(address, &id.to_hex()), "")
    }

    pub fn save_mail(&self, address: &Address, id: &str, mail: &Mail) -> Result<()> {
        make_dir(&self.mail_dir(address))?;
        write(
            &self.mail_path(address, id),
            &serde_json::to_string_pretty(mail)?,
        )
    }

    /// Every stored email with its id, newest first.
    pub fn mails(&self, address: &Address) -> Result<Vec<(String, Mail)>> {
        let mut mails = Vec::new();
        for (path, json) in read_json_files(&self.mail_dir(address))? {
            if json.is_empty() {
                continue;
            }
            let id = path.file_stem().unwrap_or_default().to_string_lossy();
            match serde_json::from_str::<Mail>(&json) {
                Ok(mail) if self.no_gmail && mail.sender.is_none() => {}
                Ok(mail) => mails.push((id.into_owned(), mail)),
                Err(e) => eprintln!("skipping damaged file {}: {e}", path.display()),
            }
        }
        mails.sort_by_key(|(_, m)| std::cmp::Reverse(m.sent));
        Ok(mails)
    }

    /// Where the next sync has to start, `None` for the first one.
    pub fn sync_since(&self, address: &Address) -> Result<Option<Timestamp>> {
        let last = read_optional(&self.mail_dir(address).join("last_sync"))?;
        Ok(last
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|t| Timestamp::from_secs(t.saturating_sub(SYNC_OVERLAP))))
    }

    pub fn set_synced(&self, address: &Address, at: Timestamp) -> Result<()> {
        make_dir(&self.mail_dir(address))?;
        write(
            &self.mail_dir(address).join("last_sync"),
            &at.as_secs().to_string(),
        )
    }

    fn outbox_path(&self, out: &Outgoing) -> PathBuf {
        self.dir
            .join("outbox")
            .join(out.wrap.id.to_hex())
            .with_extension("json")
    }

    pub fn queue(&self, out: &Outgoing) -> Result<()> {
        write(&self.outbox_path(out), &serde_json::to_string(out)?)
    }

    pub fn unqueue(&self, out: &Outgoing) -> Result<()> {
        match fs::remove_file(self.outbox_path(out)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn outbox(&self) -> Result<Vec<Outgoing>> {
        read_json_files(&self.dir.join("outbox"))?
            .into_iter()
            .map(|(path, json)| {
                serde_json::from_str(&json)
                    .with_context(|| format!("{} is damaged", path.display()))
            })
            .collect()
    }

    /// Bridge keys this user has relied on, by domain.
    pub fn bridges(&self) -> Result<Bridges> {
        let mut bridges = Bridges::new();
        for entry in fs::read_dir(self.dir.join("bridges"))? {
            let entry = entry?;
            let key = fs::read_to_string(entry.path())?;
            if let Ok(key) = PublicKey::from_hex(key.trim()) {
                bridges.insert(key, entry.file_name().to_string_lossy().into_owned());
            }
        }
        Ok(bridges)
    }

    pub fn bridge_path(&self, domain: &str) -> PathBuf {
        self.dir.join("bridges").join(domain)
    }

    pub fn pinned_bridge(&self, domain: &str) -> Result<Option<PublicKey>> {
        read_optional(&self.bridge_path(domain))?
            .map(|hex| PublicKey::from_hex(hex.trim()).context("the saved bridge key is damaged"))
            .transpose()
    }

    pub fn pin_bridge(&self, domain: &str, key: &PublicKey) -> Result<()> {
        write(&self.bridge_path(domain), &key.to_hex())
    }
}

fn read_json_files(dir: &Path) -> Result<Vec<(PathBuf, String)>> {
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "json") {
            // A file can vanish here when another `email` process delivers it.
            if let Some(json) = read_optional(&path)? {
                files.push((path, json));
            }
        }
    }
    Ok(files)
}

pub fn make_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("cannot create {}", path.display()))
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Write a private file so that a crash never leaves half of it behind.
pub fn write(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let result = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    result.with_context(|| format!("cannot write {}", path.display()))
}
