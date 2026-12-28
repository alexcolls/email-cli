# Email CLI

Email from the command line, without an email provider.

**Website:** <https://alexcolls.github.io/email-cli/>

[![Version](https://img.shields.io/badge/version-0.4.0-blue.svg)](CHANGELOG.md)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)

Your address is a key pair that you create on your own computer, such as `npub1...@nostr`.
Nobody issues it, so nobody can suspend it or take it away. Messages are encrypted for the
recipient, signed by the sender, and carried by independent servers that cannot read them.

> **Status:** early version. Mail between `npub` addresses and direct delivery over Tor have
> been tested on the public network. Through the default bridge, a message to Gmail arrived (in
> spam) and a reply from Gmail did not. Linking a Gmail account is tested against a stand-in for
> Google, not yet against Google itself. The code has not had an independent security audit.

## Features

- **No account.** Create as many addresses as you like, with no sign-up.
- **End-to-end encryption** between `npub` addresses.
- **Verified senders.** The sender shown is the key that signed the message. Forged `From`
  headers are flagged.
- **Several relays at once.** Mail still arrives if one of them is down.
- **Direct delivery.** Receive mail straight on your computer, through a Tor onion address.
- **Bridge to ordinary email,** for people who do not use Nostr.
- **Gmail, if you want it.** Link your Gmail account to read it here and send ordinary email from
  it, without a bridge.
- **An inbox on the full screen.** Type `email` to read, write and reply without remembering IDs.
- **For AI agents.** `email mcp` lets agents check, read and send mail through the Model Context
  Protocol.
- **Outbox.** Mail that cannot be delivered yet is kept and tried again.

## How it works

Email CLI uses the [Nostr Mail](https://nogringo.github.io/nostr-mail/protocol) format: a
standard email message, encrypted, signed and sent through [Nostr](https://nostr.com) relays.

```mermaid
flowchart LR
    S["Sender"] -->|"encrypted"| R["Relays"] -->|"encrypted"| N["npub recipient"]
    S -->|"encrypted, over Tor"| N
    S -->|"encrypted"| B["Bridge"] -->|"readable"| G["Gmail and others"]
```

| Route | When it is used | Who can read the message |
|-------|-----------------|--------------------------|
| Relays | By default | Only the recipient |
| Direct, over Tor | The recipient runs `email serve` and you have set `TOR_SOCKS` | Only the recipient |
| Bridge | The recipient has an ordinary email address | The bridge and the recipient's email provider |
| Gmail | You linked a Gmail account, and the recipient has an ordinary email address | Google and the recipient's email provider |

Mail that goes through a bridge is neither private nor decentralized. [SECURITY.md](SECURITY.md)
explains what each party can see.

## Installation

You need:

- Linux. The installer also supports macOS, but this has not been tested.
- [Rust](https://rustup.rs) 1.98 or newer, and a C compiler.
- Optional: Tor, to receive mail directly or hide your IP address.

```bash
git clone https://github.com/alexcolls/email-cli.git
cd email-cli
./install.sh
```

The first build takes a few minutes. The command is installed as `~/.local/bin/email`.

Or install it from [crates.io](https://crates.io/crates/nostr-email), where it is called
`nostr-email`. The command is still `email`, in `~/.cargo/bin`:

```bash
cargo install nostr-email --locked
```

To update, run `git pull` and then `./install.sh` again, or run the `cargo install` command again.
To uninstall, delete `~/.local/bin/email`, or run `cargo uninstall nostr-email`. Your keys and mail
stay in `~/.config/email-cli` until you delete them.

## Quick start

Create an address. The name is only for you:

```console
$ email create work
✅ Address created
📧 work
   npub1rct0...jkc2dd@nostr
   npub1rct0...jkc2dd@uid.ovh (for ordinary email)
💾 Only this computer has its private key. Back it up with: email export
```

Send a message, and check for replies:

```bash
email send npub1...@nostr "Lunch" "Is Friday good?"
email inbox
email read 25307de3
email reply 25307de3 "Yes, at noon"
```

To read and send Gmail here, see [Gmail](docs/usage.md#gmail). To let AI agents use email, see
[AI agents](docs/usage.md#ai-agents).

**Back up your address** with `email export`. Nobody can reset it for you: if you lose the private
key, the address and its mail are gone. See [Backup and restore](docs/usage.md#backup-and-restore).

## Documentation

| Document | Contents |
|----------|----------|
| [User guide](docs/usage.md) | All commands, settings, backups, Tor, scripting and troubleshooting |
| [Security](SECURITY.md) | What is protected, what is not, and how to report a vulnerability |
| [Architecture](docs/architecture.md) | Message format, delivery, storage and code layout |
| [Changelog](CHANGELOG.md) | Version history |

## Limitations

- Messages are plain text, up to about 32 KB. Attachments cannot be sent, and received ones are
  only counted.
- Sent messages are not kept.
- There is no spam filter.
- Relays do not promise to store mail forever, so check your inbox regularly.

## Development

```bash
cargo build --locked
cargo test --locked
cargo clippy --all-targets --locked
cargo fmt --check
```

The tests run the real command against a relay on your own computer and need no internet
connection. [Architecture](docs/architecture.md) describes the code.

## Contributing

Issues and pull requests are welcome. Before opening a pull request, run the four commands above
and add a test for any change in behavior. Please report security problems
[privately](SECURITY.md#reporting-a-vulnerability), not in an issue.

## License

[MIT](LICENSE)
