//! Decentralized email from the command line.

mod gmail;
mod mail;
mod mcp;
mod net;
mod serve;
mod store;
mod tui;

use std::io::{IsTerminal, Read, Write, stderr, stdin, stdout};
use std::process::{ExitCode, Stdio};

use anyhow::{Context, Result, anyhow, bail, ensure};
use clap::{CommandFactory, Parser, Subcommand};
use nostr_sdk::prelude::{Keys, Timestamp, ToBech32};

use crate::mail::{Draft, Recipient, Reply, View};
use crate::net::{Delivery, Failure, Net};
use crate::store::{Address, Outgoing, Store};

const RED: &str = "31";
const GREEN: &str = "32";
const YELLOW: &str = "33";
const BLUE: &str = "34";

/// Decentralized email. Your address is a key that only you hold.
///
/// Without a command, it opens your inbox on the full screen.
#[derive(Parser)]
#[command(name = "email", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// Leave Gmail out: its mail is not fetched, shown or answered, and nothing is sent through it
    #[arg(long, global = true)]
    no_gmail: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Create a new address
    Create {
        /// Your own name for it, never shown to others. Asked for if left out
        name: Option<String>,
    },
    /// Restore an address from its private key, which is asked for
    Import {
        /// Your own name for it, never shown to others. Asked for if left out
        name: Option<String>,
    },
    /// List your addresses
    #[command(alias = "ls")]
    List,
    /// Check for new mail
    #[command(alias = "check")]
    Inbox { address: Option<String> },
    /// Read a message by its ID, or the first characters of it
    #[command(alias = "show")]
    Read { id: String, address: Option<String> },
    /// Send a message. Asks for anything you leave out
    #[command(alias = "compose")]
    Send {
        /// Address to send from, the current one if left out
        #[arg(long)]
        from: Option<String>,
        /// npub1... for encrypted mail, or an ordinary address through a bridge
        to: Option<String>,
        subject: Option<String>,
        body: Option<String>,
        /// Show who it would go to, and how, without sending it
        #[arg(long)]
        dry_run: bool,
    },
    /// Answer a message, from the address that received it
    Reply {
        /// ID of the message, or the first characters of it
        id: String,
        /// Asked for if left out
        body: Option<String>,
        /// Show who it would go to, and how, without sending it
        #[arg(long)]
        dry_run: bool,
    },
    /// Choose the current address by name, or part of it
    #[command(alias = "set")]
    Use { address: String },
    /// Show the current address
    Current,
    /// Receive directly over Tor while this runs
    Serve {
        /// Take mail only while this runs, never through public relays
        #[arg(long)]
        direct_only: bool,
    },
    /// Link your Gmail account: its inbox shows here, and ordinary email goes through it
    Gmail {
        /// The address to link it to, the current one if left out
        address: Option<String>,
        /// Unlink it, and take back this program's access to Gmail
        #[arg(long)]
        unlink: bool,
    },
    /// Let AI agents use email, as a Model Context Protocol server on stdin and stdout
    Mcp {
        /// Only list and read mail, never send it or create addresses
        #[arg(long)]
        read_only: bool,
    },
    /// Print the private key of an address, to back it up
    Export { address: Option<String> },
    /// Delete an address, its private key and its mail
    #[command(aliases = ["del", "rm"])]
    Delete {
        address: String,
        /// Do not ask for confirmation
        #[arg(long)]
        yes: bool,
    },
    /// Delete all addresses, private keys and mail
    Clear {
        /// Do not ask for confirmation
        #[arg(long)]
        yes: bool,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let Cli { command, no_gmail } = Cli::parse();
    if command.is_none() && !(stdin().is_terminal() && stdout().is_terminal()) {
        eprint!("{}", Cli::command().render_help());
        return ExitCode::from(2);
    }
    match run(command, no_gmail).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let text = format!("❌ {e:#}");
            eprintln!("{}", paint(RED, &text, stderr().is_terminal()));
            ExitCode::FAILURE
        }
    }
}

async fn run(command: Option<Command>, no_gmail: bool) -> Result<()> {
    if let Some(Command::Mcp { read_only }) = command {
        return mcp::run(read_only, no_gmail).await;
    }
    let store = Store::open(no_gmail)?;
    let Some(command) = command else {
        // Ctrl+C ends a command that the inbox runs, not the inbox.
        tokio::spawn(async { while tokio::signal::ctrl_c().await.is_ok() {} });
        return tokio::task::spawn_blocking(|| tui::run(store)).await?;
    };
    ensure!(
        !no_gmail
            || !matches!(
                command,
                Command::Gmail { .. } | Command::Delete { .. } | Command::Clear { .. }
            ),
        "--no-gmail does not go with this command, which links Gmail or takes its access back"
    );
    let config = store.config()?;
    let net = Net::new(store, config);
    match command {
        Command::Create { name } => create(&net, name).await,
        Command::Import { name } => import(&net, name).await,
        Command::List => list(&net.store),
        Command::Inbox { address } => inbox(&net, address.as_deref()).await,
        Command::Read { id, address } => read(&net.store, &id, address.as_deref()),
        Command::Send {
            from,
            to,
            subject,
            body,
            dry_run,
        } => {
            let from = net.store.find(from.as_deref())?;
            send(&net, &from, to, subject, body, dry_run).await
        }
        Command::Reply { id, body, dry_run } => reply(&net, &id, body, dry_run).await,
        Command::Use { address } => {
            let address = net.store.find(Some(&address))?;
            net.store.set_current(&address)?;
            say(GREEN, &format!("✅ Current address: {}", address.name));
            Ok(())
        }
        Command::Current => {
            show(&net, &net.store.find(None)?);
            Ok(())
        }
        Command::Serve { direct_only } => {
            let address = net.store.find(None)?;
            serve::run(net, address, direct_only).await
        }
        Command::Gmail { address, unlink } => link_gmail(&net, address.as_deref(), unlink).await,
        Command::Mcp { .. } => unreachable!("handled above"),
        Command::Export { address } => export(&net.store, address.as_deref()),
        Command::Delete { address, yes } => {
            let address = net.store.find(Some(&address))?;
            delete(&net, &[address], yes).await
        }
        Command::Clear { yes } => delete(&net, &net.store.addresses()?, yes).await,
    }
}

fn choose_name(name: Option<String>) -> Result<String> {
    let name = match name {
        Some(name) => name,
        None => ask("Name for this address (leave empty for a random one): ")?,
    };
    Ok(if name.is_empty() { random_name() } else { name })
}

async fn create(net: &Net, name: Option<String>) -> Result<()> {
    let address = net.store.add(&choose_name(name)?, &Keys::generate())?;
    say(GREEN, "✅ Address created");
    show(net, &address);
    if let Err(e) = net.publish_mailbox(&address, &net.config.relays).await {
        say(
            YELLOW,
            &format!("⚠️  Nobody can write to it yet: {e:#}\n   \"email inbox\" will try again."),
        );
    }
    say(
        BLUE,
        "💾 Only this computer has its private key. Back it up with: email export",
    );
    Ok(())
}

async fn import(net: &Net, name: Option<String>) -> Result<()> {
    // Never an argument: those end up in the shell history and process list.
    ensure!(
        !name.as_ref().is_some_and(|n| n.starts_with("nsec1")),
        "this looks like a private key, not a name. Run \"email import\" and paste the key when \
         asked. Your shell may have saved the command you just typed, so remove it from the history"
    );
    let key = ask("Private key (nsec1...): ")?;
    let keys = Keys::parse(&key).map_err(|_| anyhow!("this is not a valid private key"))?;
    let name = choose_name(name)?;

    // Mail may wait on relays that another app or computer announced. Look
    // them up before saving anything, because `inbox` announces RELAYS instead.
    let mut before = net.mailbox(keys.public_key()).await?;
    before.retain(|r| !r.is_onion());
    let address = net.store.add(&name, &keys)?;
    // If it stays empty, `inbox` announces RELAYS even when they are the same.
    // That also removes the onion address of another computer.
    if before != net.config.relays {
        net.store.set_mailbox(&address, &before)?;
    }
    say(GREEN, "✅ Address imported");
    show(net, &address);
    inbox(net, Some(&name)).await
}

fn show(net: &Net, address: &Address) {
    let npub = address.npub();
    println!("📧 {}", address.name);
    println!("   {npub}@nostr");
    println!("   {npub}@{} (for ordinary email)", net.config.bridge);
    if let Ok(Some(login)) = net.store.gmail(address) {
        println!("   {} (Gmail, sends your ordinary email)", login.email);
    }
}

fn list(store: &Store) -> Result<()> {
    let addresses = store.addresses()?;
    if addresses.is_empty() {
        say(YELLOW, "No addresses yet. Create one with: email create");
    }
    let current = store.current()?.map(|c| c.pubkey);
    for a in addresses {
        let mut line = format!("{}  {}@nostr", a.name, a.npub());
        if let Ok(Some(login)) = store.gmail(&a) {
            line.push_str(&format!("  {}", login.email));
        }
        line.push_str(&format!("  (created {})", mail::format_date(a.created)));
        if current == Some(a.pubkey) {
            say(GREEN, &format!("➤ {line}"));
        } else {
            println!("  {line}");
        }
    }
    Ok(())
}

async fn inbox(net: &Net, address: Option<&str>) -> Result<()> {
    let address = net.store.find(address)?;
    say(BLUE, &format!("📬 Checking mail for {}", address.name));

    // A mailbox list with an onion in it belongs to `email serve`.
    let is_served = address.mailbox.iter().any(|r| r.is_onion());
    if is_served && address.mailbox.iter().all(|r| r.is_onion()) {
        say(
            YELLOW,
            &format!(
                "⚠️  {} only takes direct mail, while \"email serve --direct-only\" runs.\n   \
                 To use relays again, run \"email serve\" once and stop it.",
                address.name
            ),
        );
    }
    let republish = async {
        if !is_served && address.mailbox != net.config.relays {
            net.publish_mailbox(&address, &net.config.relays).await?;
        }
        Ok::<_, anyhow::Error>(())
    };
    let gmail = async {
        match net.store.gmail(&address)? {
            Some(login) => gmail::sync(net, &address, &login).await,
            None => Ok(0),
        }
    };
    let (synced, flushed, published, gmail) =
        tokio::join!(net.sync(&address), net.flush_outbox(), republish, gmail);
    let from_gmail = gmail.unwrap_or_else(|e| {
        say(YELLOW, &format!("⚠️  Gmail: {e:#}"));
        0
    });
    if let Err(e) = published {
        say(YELLOW, &format!("⚠️  Nobody can write to you yet: {e:#}"));
    }
    match flushed {
        Ok(0) => {}
        Ok(n) => say(GREEN, &format!("📤 Sent {n} queued message(s)")),
        Err(e) => say(YELLOW, &format!("⚠️  Outbox: {e:#}")),
    }
    let synced = synced?;
    for relay in &synced.unreachable {
        say(YELLOW, &format!("⚠️  {relay} is not reachable"));
    }

    let mails = net.store.mails(&address)?;
    let is_bridged = |m: &store::Mail| m.tag("mail-from").is_some();
    if mails.iter().any(|(_, m)| is_bridged(m))
        && net.store.pinned_bridge(&net.config.bridge)?.is_none()
    {
        // Without its key, mail from the user's own bridge would look forged.
        if let Err(e) = net.bridge_key(&net.config.bridge).await {
            say(YELLOW, &format!("⚠️  {e:#}"));
        }
    }
    if mails.is_empty() {
        say(YELLOW, "📭 No messages");
        return Ok(());
    }
    say(
        GREEN,
        &format!(
            "📨 {} message(s), {} new\n",
            mails.len(),
            synced.new + from_gmail
        ),
    );
    let bridges = net.store.bridges()?;
    for (id, mail) in &mails {
        let view = View::new(mail, &bridges);
        println!("ID: {}", &id[..8]);
        print_headers(&view);
        println!("---");
    }
    Ok(())
}

fn print_headers(view: &View) {
    println!("From: {}", view.from);
    if let Some(warning) = &view.warning {
        say(YELLOW, &format!("⚠️  This message {warning}"));
    }
    println!("Subject: {}", view.subject);
    println!("Date: {}", view.date);
}

/// The only item whose ID starts with `id`.
fn pick<T>(items: Vec<(String, T)>, id: &str) -> Result<T> {
    let mut found = items.into_iter().filter(|(full, _)| full.starts_with(id));
    let (_, item) = found
        .next()
        .with_context(|| format!("no message {id}, see: email inbox"))?;
    ensure!(
        found.next().is_none(),
        "several messages start with {id}, type more of the ID"
    );
    Ok(item)
}

fn read(store: &Store, id: &str, address: Option<&str>) -> Result<()> {
    let address = store.find(address)?;
    let mail = pick(store.mails(&address)?, id)?;
    let view = View::new(&mail, &store.bridges()?);
    print_headers(&view);
    println!("To: {}\n\n{}", view.to, view.body);
    Ok(())
}

fn ask_body(body: Option<String>) -> Result<String> {
    if let Some(body) = body {
        return Ok(body);
    }
    if stdin().is_terminal() {
        say(
            BLUE,
            "📝 Message (press Ctrl+D on an empty line when done):",
        );
    }
    let mut body = String::new();
    stdin().read_to_string(&mut body)?;
    Ok(body)
}

/// How a message to `recipient` would go, for a dry run.
fn show_route(net: &Net, address: &Address, recipient: &Recipient) -> Result<()> {
    if let Recipient::Bridged(to) = recipient {
        match net.store.gmail(address)? {
            Some(login) => println!("Through: Gmail, from {}", login.email),
            None => say(
                YELLOW,
                &format!(
                    "⚠️  {to} is ordinary email: the bridge {} can read this message",
                    net.config.bridge
                ),
            ),
        }
    }
    say(BLUE, "Not sent: this is a dry run");
    Ok(())
}

async fn reply(net: &Net, id: &str, body: Option<String>, dry_run: bool) -> Result<()> {
    // The current address may be another one than the one that got the message.
    let mut mails = Vec::new();
    for address in net.store.addresses()? {
        for (id, mail) in net.store.mails(&address)? {
            mails.push((id, (address.clone(), mail)));
        }
    }
    let (address, mail) = pick(mails, id)?;
    let reply = Reply::new(&mail, &net.store.bridges()?)?;
    println!("From: {}", address.name);
    println!("To: {}", reply.to);
    println!("Subject: {}", reply.subject);
    if dry_run {
        return show_route(net, &address, &reply.to);
    }
    let body = ask_body(body)?;
    post(
        net,
        &address,
        &reply.to,
        &reply.subject,
        &body,
        &reply.thread,
    )
    .await
}

async fn send(
    net: &Net,
    address: &Address,
    to: Option<String>,
    subject: Option<String>,
    body: Option<String>,
    dry_run: bool,
) -> Result<()> {
    let to = to.map_or_else(|| ask("To: "), Ok)?;
    let recipient: Recipient = to.parse()?;
    let subject = subject.map_or_else(|| ask("Subject: "), Ok)?;
    if dry_run {
        println!("From: {}", address.name);
        println!("To: {recipient}");
        println!("Subject: {}", mail::clean_line(&subject));
        return show_route(net, address, &recipient);
    }
    let body = ask_body(body)?;
    post(net, address, &recipient, &subject, &body, &[]).await
}

/// Send through Gmail when it is linked and the recipient uses ordinary
/// email. Otherwise encrypt it and deliver it, or leave it in the outbox.
async fn post(
    net: &Net,
    address: &Address,
    recipient: &Recipient,
    subject: &str,
    body: &str,
    thread: &[String],
) -> Result<()> {
    let to = recipient.to_string();
    if let Recipient::Bridged(_) = recipient
        && let Some(login) = net.store.gmail(address)?
    {
        let draft = Draft {
            from: &login.email,
            to: &to,
            subject,
            body,
            thread,
        };
        let (_, mime) = draft.mime(Timestamp::now())?;
        say(BLUE, "📤 Sending through Gmail...");
        gmail::send(net, &login, mime).await.context("not sent")?;
        say(GREEN, &format!("✅ Sent from {}\n   To: {to}", login.email));
        return Ok(());
    }
    let keys = &net.store.keys(address)?;
    let npub = address.npub();
    let (receiver, from, bridged) = match recipient {
        Recipient::Native(key) => (*key, format!("{npub}@nostr"), false),
        Recipient::Bridged(_) => {
            let bridge = &net.config.bridge;
            say(
                YELLOW,
                &format!("⚠️  {to} is ordinary email: the bridge {bridge} can read this message"),
            );
            let key = net.bridge_key(bridge).await?;
            (key, format!("{npub}@{bridge}"), true)
        }
    };
    let draft = Draft {
        from: &from,
        to: &to,
        subject,
        body,
        thread,
    };
    let out = Outgoing {
        to: receiver,
        wrap: draft.seal(keys, receiver, bridged)?,
    };

    say(BLUE, "📤 Sending...");
    // Before this message is queued, or it could be sent twice.
    let flushed = net.flush_outbox().await;
    if let Ok(n @ 1..) = flushed {
        say(GREEN, &format!("📤 Sent {n} queued message(s)"));
    }
    // Saved before the first attempt, so a crash cannot lose it.
    net.store.queue(&out)?;
    match net.deliver(&out).await {
        Ok(delivery) => {
            net.store.unqueue(&out)?;
            let how = match delivery {
                Delivery::Direct => "delivered straight to the recipient".to_owned(),
                Delivery::Relays(n) if bridged => format!("handed to the bridge ({n} relay)"),
                Delivery::Relays(n) => format!("encrypted and stored on {n} relay(s)"),
            };
            say(GREEN, &format!("✅ Sent, {how}\n   To: {to}"));
            Ok(())
        }
        Err(Failure::Refused(why)) => {
            net.store.unqueue(&out)?;
            bail!("refused, not sent: {why}")
        }
        Err(Failure::Later(e)) => {
            say(
                YELLOW,
                &format!(
                    "⏳ Not sent yet: {e:#}\n   It is in your outbox. \"email inbox\" and \"email send\" try it again."
                ),
            );
            Ok(())
        }
    }
}

fn export(store: &Store, address: Option<&str>) -> Result<()> {
    let address = store.find(address)?;
    let Ok(nsec) = store.keys(&address)?.secret_key().to_bech32();
    eprintln!(
        "🔑 Private key of {}. Anyone who has it can read and send your mail:",
        address.name
    );
    println!("{nsec}");
    Ok(())
}

async fn link_gmail(net: &Net, address: Option<&str>, unlink: bool) -> Result<()> {
    let address = net.store.find(address)?;
    if unlink {
        let login = net
            .store
            .gmail(&address)?
            .with_context(|| format!("{} has no Gmail account linked", address.name))?;
        revoke_gmail(net, &login).await;
        net.store.set_gmail(&address, None)?;
        say(
            GREEN,
            &format!(
                "✅ {} is no longer linked to {}. Ordinary email goes through the bridge again.",
                login.email, address.name
            ),
        );
        return Ok(());
    }
    let pending = gmail::start(net)?;
    say(
        BLUE,
        "🌐 To let email read and send your Gmail, open this page and allow it:",
    );
    println!("{}", pending.url);
    if stdout().is_terminal() {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        // Only a shortcut: the link above works without it.
        let _ = std::process::Command::new(opener)
            .arg(&pending.url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    let login = pending.finish().await?;
    net.store.set_gmail(&address, Some(&login))?;
    say(
        GREEN,
        &format!(
            "✅ {} is linked to {}\n   Its inbox shows in \"email inbox\", and ordinary email you \
             send goes through Gmail, not through the bridge.",
            login.email, address.name
        ),
    );
    Ok(())
}

async fn revoke_gmail(net: &Net, login: &gmail::Login) {
    if let Err(e) = gmail::revoke(net, login).await {
        say(
            YELLOW,
            &format!(
                "⚠️  Google did not confirm that the access to {} was taken back: {e:#}\n   \
                 Remove it at https://myaccount.google.com/permissions",
                login.email
            ),
        );
    }
}

async fn delete(net: &Net, addresses: &[Address], yes: bool) -> Result<()> {
    if addresses.is_empty() {
        say(YELLOW, "Nothing to delete");
        return Ok(());
    }
    let names: Vec<_> = addresses.iter().map(|a| a.name.as_str()).collect();
    if !yes {
        say(
            YELLOW,
            &format!(
                "⚠️  This deletes {} with its mail and private key.\n   \
                 Without a backup (email export) the address is lost forever.",
                names.join(", ")
            ),
        );
        if ask("Type \"yes\" to continue: ")? != "yes" {
            say(YELLOW, "Cancelled, nothing was deleted");
            return Ok(());
        }
    }
    for address in addresses {
        if let Some(login) = net.store.gmail(address)? {
            revoke_gmail(net, &login).await;
        }
        net.store.delete(address)?;
    }
    say(GREEN, &format!("✅ Deleted {}", names.join(", ")));
    Ok(())
}

fn random_name() -> String {
    const ADJECTIVES: [&str; 8] = [
        "swift", "brave", "clever", "bright", "cosmic", "electric", "golden", "happy",
    ];
    const NOUNS: [&str; 8] = [
        "tiger", "falcon", "dragon", "phoenix", "wolf", "eagle", "panda", "cobra",
    ];
    // A fresh public key is a handy source of random bytes.
    let key = Keys::generate().public_key().to_bytes();
    let pick = |i: usize| usize::from(key[i]) % 8;
    let number = u16::from_be_bytes([key[2], key[3]]) % 1000;
    format!("{}{}{number}", ADJECTIVES[pick(0)], NOUNS[pick(1)])
}

fn ask(question: &str) -> Result<String> {
    eprint!("{question}");
    stderr().flush()?;
    let mut line = String::new();
    stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

fn paint(color: &str, text: &str, terminal: bool) -> String {
    if terminal && std::env::var_os("NO_COLOR").is_none() {
        format!("\x1b[{color}m{text}\x1b[0m")
    } else {
        text.to_owned()
    }
}

fn say(color: &str, text: &str) {
    println!("{}", paint(color, text, stdout().is_terminal()));
}
