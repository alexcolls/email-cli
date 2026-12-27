//! Ordinary email through the user's own Gmail account, instead of a bridge.
//!
//! Google's login for desktop programs: the user's browser sends a one-time
//! code back to this computer, which trades it for a token. Only the refresh
//! token is kept, readable by the user alone. It can read and send mail,
//! nothing else.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, URL_SAFE_NO_PAD};
use bitcoin_hashes::Sha256;
use nostr_sdk::prelude::{Keys, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

use crate::mail::clean_line;
use crate::net::Net;
use crate::store::{Address, Mail};

const SCOPES: &str = "https://www.googleapis.com/auth/gmail.readonly \
                      https://www.googleapis.com/auth/gmail.send";
/// Newest inbox messages looked at on each check.
// ponytail: one page, so more new messages than this between two checks leave
// the oldest out. Follow nextPageToken until a known one if that matters.
const PAGE: u32 = 50;
/// Gmail takes messages up to 25 MB, which grow by a third as base64.
const MAX_ANSWER: u64 = 48 * 1024 * 1024;
const LOGIN_TIME: Duration = Duration::from_secs(5 * 60);

/// Gmail encodes in base64url, with or without padding.
const BASE64URL: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

#[derive(Clone, Serialize, Deserialize)]
pub struct Login {
    pub email: String,
    refresh_token: String,
}

struct Google {
    agent: ureq::Agent,
    id: String,
    secret: String,
    base: Option<String>,
}

impl Google {
    fn new(net: &Net) -> Result<Self> {
        let (id, secret) = net.config.gmail.clone().context(
            "set GMAIL_CLIENT_ID and GMAIL_CLIENT_SECRET first, see \
             https://github.com/alexcolls/email-cli/blob/main/docs/usage.md#gmail",
        )?;
        let base = net.config.google.clone();
        Ok(Self {
            agent: net.http_agent(base.is_none())?,
            id,
            secret,
            base,
        })
    }

    fn url(&self, name: &str) -> String {
        let real = match name {
            "auth" => "https://accounts.google.com/o/oauth2/v2/auth",
            "token" => "https://oauth2.googleapis.com/token",
            "revoke" => "https://oauth2.googleapis.com/revoke",
            _ => "https://gmail.googleapis.com/gmail/v1/users/me",
        };
        match &self.base {
            Some(base) => format!("{base}/{name}"),
            None => real.to_owned(),
        }
    }

    fn token(&self, form: &[(&str, &str)]) -> Result<Value> {
        let mut form = form.to_vec();
        form.extend([
            ("client_id", self.id.as_str()),
            ("client_secret", &self.secret),
        ]);
        answer(self.agent.post(self.url("token")).send_form(form))
    }

    /// A token for the next hour.
    fn access(&self, login: &Login) -> Result<String> {
        let json = self
            .token(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", &login.refresh_token),
            ])
            .context("cannot log in to Gmail. To link it again, run: email gmail")?;
        Ok(json["access_token"]
            .as_str()
            .context("no access token")?
            .to_owned())
    }

    fn get(&self, path: &str, token: &str) -> Result<Value> {
        let url = format!("{}{path}", self.url("me"));
        answer(
            self.agent
                .get(url)
                .header("Authorization", format!("Bearer {token}"))
                .call(),
        )
    }
}

/// The JSON of a successful answer, or Google's explanation of the error.
fn answer(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value> {
    let mut response = response?;
    let status = response.status();
    let json: Value = response
        .body_mut()
        .with_config()
        .limit(MAX_ANSWER)
        .read_json()
        .unwrap_or_default();
    if !status.is_success() {
        let why = json["error"]["message"]
            .as_str()
            .or(json["error_description"].as_str())
            .or(json["error"].as_str())
            .unwrap_or("no reason given");
        bail!("Google answered {status}: {}", clean_line(why));
    }
    Ok(json)
}

/// A login that waits for the user to allow it in their browser.
pub struct Pending {
    google: Google,
    listener: TcpListener,
    redirect: String,
    state: String,
    verifier: String,
    pub url: String,
}

pub fn start(net: &Net) -> Result<Pending> {
    let google = Google::new(net)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let redirect = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    // Fresh secret keys are random enough for these.
    let random = || Keys::generate().secret_key().to_secret_hex();
    let (state, verifier) = (random(), random());
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::hash(verifier.as_bytes()).to_byte_array());
    let url = Url::parse_with_params(
        &google.url("auth"),
        [
            ("client_id", google.id.as_str()),
            ("redirect_uri", &redirect),
            ("response_type", "code"),
            ("scope", SCOPES),
            // Without these, Google gives no refresh token.
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ],
    )?
    .into();
    Ok(Pending {
        google,
        listener,
        redirect,
        state,
        verifier,
        url,
    })
}

impl Pending {
    pub async fn finish(self) -> Result<Login> {
        let work = spawn_blocking(move || {
            let code = wait_for_code(&self.listener, &self.state)?;
            let json = self.google.token(&[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", &self.redirect),
                ("code_verifier", &self.verifier),
            ])?;
            let refresh_token = json["refresh_token"]
                .as_str()
                .context("Google gave no refresh token")?
                .to_owned();
            let access = json["access_token"].as_str().context("no access token")?;
            let profile = self.google.get("/profile", access)?;
            let email = profile["emailAddress"]
                .as_str()
                .context("no email address")?;
            Ok(Login {
                email: clean_line(email),
                refresh_token,
            })
        });
        tokio::time::timeout(LOGIN_TIME, work)
            .await
            .context("nobody allowed it in the browser within 5 minutes")??
    }
}

/// Answer the browser that Google sends back, and take the code it carries.
fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String> {
    loop {
        let (mut stream, _) = listener.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut lines = BufReader::new(&stream).lines();
        let first = lines.next().transpose()?.unwrap_or_default();
        // Read the rest, or closing could reset the connection before the page shows.
        for line in lines.by_ref().take(100) {
            if line?.is_empty() {
                break;
            }
        }
        let path = first.split(' ').nth(1).unwrap_or("/");
        let url = Url::parse(&format!("http://127.0.0.1{path}"))?;
        let get = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        // Anything else, such as the browser asking for an icon, is ignored.
        if get("state").as_deref() != Some(state) {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            continue;
        }
        let code = get("code");
        let page = if code.is_some() {
            "Gmail is linked to email. You can close this tab."
        } else {
            "Gmail was not linked. You can close this tab."
        };
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        return code.with_context(|| {
            let why = get("error").unwrap_or_default();
            format!("Google did not link Gmail: {}", clean_line(&why))
        });
    }
}

/// Download new messages of the Gmail inbox. Returns how many there were.
pub async fn sync(net: &Net, address: &Address, login: &Login) -> Result<usize> {
    let google = Google::new(net)?;
    let (store, address, login) = (net.store.clone(), address.clone(), login.clone());
    spawn_blocking(move || {
        let token = google.access(&login)?;
        let list = google.get(
            &format!("/messages?labelIds=INBOX&maxResults={PAGE}"),
            &token,
        )?;
        let mut new = 0;
        for message in list["messages"].as_array().into_iter().flatten() {
            // IDs become file names.
            let Some(id) = message["id"]
                .as_str()
                .filter(|id| (1..=64).contains(&id.len()))
                .filter(|id| id.bytes().all(|b| b.is_ascii_alphanumeric()))
            else {
                continue;
            };
            if store.is_known(&address, id) {
                continue;
            }
            let full = google.get(&format!("/messages/{id}?format=raw"), &token)?;
            let raw = BASE64URL.decode(full["raw"].as_str().context("no message")?)?;
            let sent = full["internalDate"]
                .as_str()
                .and_then(|ms| ms.parse::<u64>().ok())
                .unwrap_or_default()
                / 1000;
            let mail = Mail {
                sender: None,
                sent,
                tags: Vec::new(),
                mime: String::from_utf8_lossy(&raw).into_owned(),
            };
            store.save_mail(&address, id, &mail)?;
            new += 1;
        }
        Ok(new)
    })
    .await?
}

pub async fn send(net: &Net, login: &Login, mime: String) -> Result<()> {
    let google = Google::new(net)?;
    let login = login.clone();
    spawn_blocking(move || {
        let token = google.access(&login)?;
        let raw = json!({ "raw": URL_SAFE_NO_PAD.encode(mime) });
        let url = format!("{}/messages/send", google.url("me"));
        let sent = google
            .agent
            .post(url)
            .header("Authorization", format!("Bearer {token}"));
        answer(sent.send_json(raw))?;
        Ok(())
    })
    .await?
}

/// Take back the access this program was given.
pub async fn revoke(net: &Net, login: &Login) -> Result<()> {
    let google = Google::new(net)?;
    let token = login.refresh_token.clone();
    spawn_blocking(move || {
        answer(
            google
                .agent
                .post(google.url("revoke"))
                .send_form([("token", token.as_str())]),
        )
        .map(drop)
    })
    .await?
}
