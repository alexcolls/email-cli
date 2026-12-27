//! The email format: addressing, composing, opening and safe display.
//!
//! Follows <https://github.com/nogringo/protocols>: an RFC 2822 message inside
//! a kind 1301 event, encrypted to one recipient with a NIP-59 gift wrap.

use std::collections::HashMap;
use std::fmt;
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

/// Most messages of a conversation that a reply refers to.
const MAX_THREAD: usize = 10;

/// Known bridge keys and the domain each one belongs to.
pub type Bridges = HashMap<PublicKey, String>;

#[derive(Debug, PartialEq)]
pub enum Recipient {
    /// Another Nostr key: encrypted all the way.
    Native(PublicKey),
    /// An ordinary email address, reached through a bridge.
    Bridged(String),
}

impl fmt::Display for Recipient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Native(key) => write!(f, "{}@nostr", npub(key)),
            Self::Bridged(address) => f.write_str(address),
        }
    }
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
    /// Message IDs of the conversation, the one being answered last.
    pub thread: &'a [String],
}

impl Draft<'_> {
    /// Encrypt this message for `receiver`, which is the bridge's key when
    /// `bridged` is set.
    pub fn seal(&self, keys: &Keys, receiver: PublicKey, bridged: bool) -> Result<Event> {
        let now = Timestamp::now();
        let (id, mime) = self.mime(now)?;
        let subject = clean_line(self.subject);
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

    /// The message as RFC 2822 text, and the local part of its Message-ID.
    pub fn mime(&self, now: Timestamp) -> Result<(String, String)> {
        let id = Keys::generate().public_key().to_hex();
        let domain = self.from.rsplit('@').next().unwrap_or("nostr");
        let subject = clean_line(self.subject);
        // Message-ID and Date are set here because the defaults would reveal
        // the name of this computer.
        let mut message = MessageBuilder::new()
            .message_id(format!("{id}@{domain}"))
            .date(Date::new(i64::try_from(now.as_secs())?))
            .from(self.from)
            .to(self.to)
            .subject(subject.as_str())
            .text_body(self.body);
        if let Some(answered) = self.thread.last() {
            message = message
                .in_reply_to(answered.as_str())
                .references(self.thread);
        }
        Ok((id, message.write_to_string()?))
    }
}

/// Where the answer to a message goes, and what ties it to the original.
#[derive(Debug)]
pub struct Reply {
    pub to: Recipient,
    pub subject: String,
    pub thread: Vec<String>,
}

impl Reply {
    pub fn new(mail: &Mail, bridges: &Bridges) -> Result<Self> {
        ensure!(
            !mail.is_pending(),
            "this message is not downloaded yet, run: email inbox"
        );
        let view = View::new(mail, bridges);
        if let (Some(warning), Some(signer)) = (view.warning, mail.sender) {
            // The answer would go to the key that signed, not to whom the
            // message claims to be from.
            bail!(
                "not answered: this message {warning}. To write to whoever signed it, use: \
                 email send {}@nostr",
                npub(&signer)
            );
        }
        let parsed = MessageParser::default()
            .parse(mail.mime.as_bytes())
            .unwrap_or_default();
        let to = if let Some(key) = mail.sender.filter(|k| !bridges.contains_key(k)) {
            Recipient::Native(key)
        } else {
            // Ordinary email, from a bridge or from Gmail.
            let first = |list: Option<mail_parser::AddressList<'_>>| {
                list?.first()?.address().map(str::to_owned)
            };
            first(parsed.reply_to())
                .or_else(|| first(parsed.from()))
                .or_else(|| mail.tag("mail-from").map(str::to_owned))
                .context("this message does not say who to answer")?
                .parse()?
        };

        // These are written into headers as they are, so let nothing through
        // that could end a header and start another one.
        let is_safe = |id: &str| {
            (1..=250).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>'))
        };
        let mut thread = Vec::new();
        if let Some(id) = parsed.message_id().filter(|id| is_safe(id)) {
            if let Some(earlier) = parsed.references() {
                thread.extend(earlier.iter().filter(|id| is_safe(id)).map(str::to_owned));
            }
            thread.push(id.to_owned());
            thread.drain(..thread.len().saturating_sub(MAX_THREAD));
        }

        let is_reply = view
            .subject
            .get(..3)
            .is_some_and(|start| start.eq_ignore_ascii_case("re:"));
        Ok(Self {
            to,
            subject: if is_reply {
                view.subject
            } else {
                format!("Re: {}", view.subject)
            },
            thread,
        })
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
        sender: Some(gift.sender),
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

        let claimed = header(parsed.from());
        let Some(sender) = mail.sender else {
            // Gmail checked where it came from, as it does in its own inbox.
            let from = format!("{} (via Gmail)", claimed.map(full).unwrap_or_default());
            return Self::finish(mail, &parsed, from, None, header(parsed.to()).map(full));
        };
        let signer = npub(&sender);
        let envelope = mail.tag("mail-from").map(clean_line);
        // The From header is only text. What is proven is the key that signed,
        // so show that, unless it belongs to a bridge the user relies on.
        let (from, warning) = match (bridges.get(&sender), envelope, claimed) {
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
        Self::finish(mail, &parsed, from, warning, header(parsed.to()).map(full))
    }

    fn finish(
        mail: &Mail,
        parsed: &mail_parser::Message<'_>,
        from: String,
        warning: Option<String>,
        to: Option<String>,
    ) -> Self {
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
            to: to.unwrap_or_default(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(sender: PublicKey, mime: &str) -> Mail {
        Mail {
            sender: Some(sender),
            sent: 0,
            tags: Vec::new(),
            mime: mime.replace('\n', "\r\n"),
        }
    }

    #[test]
    fn reply_goes_to_the_right_place_and_keeps_the_thread() {
        let (me, bridge) = (Keys::generate(), Keys::generate().public_key());
        let bridges = Bridges::from([(bridge, "bridge.example".to_owned())]);
        let mime = "From: Bob <bob@example.com>\nReply-To: Team <team@example.com>\n\
                    Subject: RE: Lunch\nMessage-ID: <two@example.com>\n\
                    References: <one@example.com>\n\nhi";
        let reply = Reply::new(&mail(bridge, mime), &bridges).unwrap();
        assert_eq!(reply.to, Recipient::Bridged("team@example.com".to_owned()));
        assert_eq!(reply.subject, "RE: Lunch");
        assert_eq!(reply.thread, ["one@example.com", "two@example.com"]);

        let draft = Draft {
            from: "me@bridge.example",
            to: &reply.to.to_string(),
            subject: &reply.subject,
            body: "yes",
            thread: &reply.thread,
        };
        let receiver = Keys::generate();
        let wrap = draft.seal(&me, receiver.public_key(), true).unwrap();
        let sent = open(&receiver, &wrap).unwrap().mime;
        assert!(
            sent.contains("In-Reply-To: <two@example.com>\r\n"),
            "{sent}"
        );
        assert!(
            sent.contains("<one@example.com>") && sent.contains("References: "),
            "{sent}"
        );

        // The same message from anyone else is a forgery.
        let forged = Reply::new(&mail(me.public_key(), mime), &bridges).unwrap_err();
        assert!(forged.to_string().contains("not verified"), "{forged}");
    }

    #[test]
    fn hostile_message_ids_do_not_reach_the_reply() {
        let bridge = Keys::generate().public_key();
        let bridges = Bridges::from([(bridge, "bridge.example".to_owned())]);
        let long = "x".repeat(300);
        for id in ["a b@x", "a\n Bcc: eve@x", "a\u{1b}[31m@x", "ñ@x", "", &long] {
            let mime = format!("From: b@example.com\nMessage-ID: <{id}>\n\nhi");
            let reply = Reply::new(&mail(bridge, &mime), &bridges).unwrap();
            assert!(reply.thread.is_empty(), "{id:?} gave {:?}", reply.thread);
        }
        let many: String = (0..50).map(|n| format!(" <{n}@x>")).collect();
        let mime = format!(
            "From: b@example.com\nMessage-ID: <last@x>\nReferences:{many} <bad id@x>\n\nhi"
        );
        let thread = Reply::new(&mail(bridge, &mime), &bridges).unwrap().thread;
        assert_eq!(thread.len(), MAX_THREAD);
        assert_eq!(thread.last().unwrap(), "last@x");
        assert!(thread.iter().all(|id| !id.contains(' ')), "{thread:?}");
    }
}
