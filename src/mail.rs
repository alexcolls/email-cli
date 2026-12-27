//! The email format: addressing, composing, opening and safe display.
//!
//! Follows <https://github.com/nogringo/protocols>: an RFC 2822 message inside
//! a kind 1301 event, encrypted to one recipient with a NIP-59 gift wrap.

use std::collections::HashMap;
use std::str::FromStr;

use anyhow::{Context, Result, bail, ensure};
use mail_builder::MessageBuilder;
use mail_builder::headers::date::Date;
use mail_parser::{DateTime, MessageParser};
use nostr_sdk::prelude::*;

use crate::store::{Mail, npub};

pub const EMAIL_KIND: Kind = Kind::Custom(1301);

/// Largest event other clients accept inline. Encryption is applied twice and
/// must stay under the 64 KiB limit of NIP-44.
const MAX_EVENT_SIZE: usize = 32 * 1024;

/// Known bridge keys and the domain each one belongs to.
pub type Bridges = HashMap<PublicKey, String>;

#[derive(Debug, PartialEq)]
pub enum Recipient {
    /// Another Nostr key: encrypted all the way.
    Native(PublicKey),
    /// An ordinary email address, reached through a bridge.
    Bridged(String),
}

impl FromStr for Recipient {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let text = text.trim();
        let (local, domain) = text.split_once('@').unwrap_or((text, "nostr"));
        if local.starts_with("npub1") {
            let key = PublicKey::from_bech32(local)
                .with_context(|| format!("{local} is not a valid npub, check for typos"))?;
            return Ok(Self::Native(key));
        }
        let is_plain = |s: &str| {
            !s.is_empty()
                && !s
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || "<>,;:\"()[]\\@".contains(c))
        };
        ensure!(
            text.contains('@') && is_plain(local) && is_plain(domain) && domain.contains('.'),
            "\"{}\" is not an address, use npub1... or name@example.com",
            clean_line(text)
        );
        Ok(Self::Bridged(text.to_owned()))
    }
}

pub struct Draft<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub subject: &'a str,
    pub body: &'a str,
}

impl Draft<'_> {
    /// Encrypt this message for `receiver`, which is the bridge's key when
    /// `bridged` is set.
    pub fn seal(&self, keys: &Keys, receiver: PublicKey, bridged: bool) -> Result<Event> {
        let now = Timestamp::now();
        let id = Keys::generate().public_key().to_hex();
        let domain = self.from.rsplit('@').next().unwrap_or("nostr");
        let subject = clean_line(self.subject);
        // Message-ID and Date are set here because the defaults would reveal
        // the name of this computer.
        let mime = MessageBuilder::new()
            .message_id(format!("{id}@{domain}"))
            .date(Date::new(i64::try_from(now.as_secs())?))
            .from(self.from)
            .to(self.to)
            .subject(subject.as_str())
            .text_body(self.body)
            .write_to_string()?;

        let mut tags = vec![
            Tag::custom("p", [receiver.to_hex()]),
            Tag::custom("email-id", [id]),
            Tag::custom("subject", [subject]),
            Tag::custom("from", [self.from]),
            Tag::custom("to", [self.to]),
            Tag::custom("date", [now.as_secs().to_string()]),
        ];
        if bridged {
            tags.push(Tag::custom("mail-from", [self.from]));
            tags.push(Tag::custom("rcpt-to", [self.to]));
        }
        let mut rumor = UnsignedEvent::new(keys.public_key(), now, EMAIL_KIND, tags, mime);
        rumor.ensure_id();
        let size = rumor.as_json().len();
        ensure!(
            size < MAX_EVENT_SIZE,
            "the message is too large: {} KB, the limit is about 32 KB",
            size.div_ceil(1024)
        );
        Ok(GiftWrapBuilder::new(receiver, rumor).finalize(keys)?)
    }
}

/// Decrypt a gift wrap and check who wrote it.
pub fn open(keys: &Keys, wrap: &Event) -> Result<Mail> {
    // Checks both signatures, and that the inner author is the one who signed.
    let gift = UnwrappedGift::from_gift_wrap(keys, wrap)?;
    if gift.rumor.kind != EMAIL_KIND {
        bail!("not an email");
    }
    Ok(Mail {
        sender: gift.sender,
        sent: gift.rumor.created_at.as_secs(),
        tags: gift
            .rumor
            .tags
            .iter()
            .map(|t| t.as_slice().to_vec())
            .collect(),
        mime: gift.rumor.content,
    })
}

/// A message ready to print. Nothing in it can control the terminal.
#[derive(Debug)]
pub struct View {
    pub from: String,
    pub to: String,
    pub subject: String,
    pub date: String,
    pub body: String,
    pub warning: Option<String>,
}

impl View {
    pub fn new(mail: &Mail, bridges: &Bridges) -> Self {
        let parsed = MessageParser::default()
            .parse(mail.mime.as_bytes())
            .unwrap_or_default();
        let header = |list: Option<mail_parser::AddressList<'_>>| {
            let mailbox = list.and_then(|l| l.first())?;
            let address = clean_line(mailbox.address()?);
            Some((mailbox.name().map(clean_line), address))
        };
        let full = |(name, address): (Option<String>, String)| match name {
            Some(name) if !name.is_empty() => format!("{name} <{address}>"),
            _ => address,
        };

        let signer = npub(&mail.sender);
        let claimed = header(parsed.from());
        let envelope = mail.tag("mail-from").map(clean_line);
        // The From header is only text. What is proven is the key that signed,
        // so show that, unless it belongs to a bridge the user relies on.
        let (from, warning) = match (bridges.get(&mail.sender), envelope, claimed) {
            (Some(domain), envelope, claimed) => {
                let who = claimed.map(full).or(envelope).unwrap_or_default();
                (format!("{who} (via {domain})"), None)
            }
            (None, Some(envelope), claimed) => (
                format!("{signer}@nostr"),
                Some(format!(
                    "claims to be from {} through a bridge, but no bridge you use signed it",
                    claimed.map(full).unwrap_or(envelope)
                )),
            ),
            (None, None, Some((_, address)))
                if address.split('@').next() != Some(signer.as_str()) =>
            {
                (
                    format!("{signer}@nostr"),
                    Some(format!("says it is from {address}, which is not verified")),
                )
            }
            (None, None, _) => (format!("{signer}@nostr"), None),
        };

        let mut body = if mail.is_pending() {
            "[This large message could not be downloaded yet. It is tried again on every inbox.]"
                .to_owned()
        } else {
            clean(&parsed.body_text(0).unwrap_or_default())
        };
        let attachments = parsed.attachments().count();
        if attachments > 0 {
            body.push_str(&format!("\n\n[{attachments} attachment(s) not shown]"));
        }

        Self {
            from,
            to: header(parsed.to()).map(full).unwrap_or_default(),
            subject: parsed
                .subject()
                .or_else(|| mail.tag("subject"))
                .map(clean_line)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "(no subject)".to_owned()),
            date: format_date(mail.sent),
            body,
            warning,
        }
    }
}

/// Format a time in UTC. Senders pick these, so absurd values must not panic.
pub fn format_date(secs: u64) -> String {
    const YEAR_9999: i64 = 253_402_300_799;
    let secs = i64::try_from(secs).unwrap_or(YEAR_9999).min(YEAR_9999);
    let date = DateTime::from_timestamp(secs);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        date.year, date.month, date.day, date.hour, date.minute
    )
}

/// Remove everything that could control a terminal or reorder its text.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| {
            matches!(c, '\n' | '\t')
                || !(c.is_control()
                    || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        })
        .collect()
}

pub fn clean_line(text: &str) -> String {
    clean(text).replace(['\n', '\t'], " ").trim().to_owned()
}
