# 📧 Email CLI - Decentralized Email

A command-line tool for email without a provider. Your address is a key pair that you
create yourself, so nobody issues it and nobody can take it away.

[![Version](https://img.shields.io/badge/version-0.1.0-blue.svg)](CHANGELOG.md)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](#license)

## Features

✨ **Create addresses** - No account, no sign-up  
🔒 **Encrypted mail** - Relays store it but cannot read it or see who sent it  
✅ **Verified senders** - Every message is signed, and forged senders are flagged  
🧅 **Direct delivery** - Receive straight to your computer over Tor (optional)  
🌉 **Ordinary email** - Exchange mail with Gmail and others through a bridge  
📤 **Outbox** - Mail that cannot be delivered yet is kept and tried again  
📋 **Several addresses** - Store and switch between them

## Installation

1. Clone or copy the repository:
```bash
cd ~/labs
git clone <repo-url> email-cli
cd email-cli
```

2. Run the install script. It needs [Rust](https://rustup.rs) 1.98 or newer and a C compiler,
and builds the command into `~/.local/bin`:
```bash
./install.sh
```

The defaults work without any configuration. To change relays, the bridge or Tor, copy the
sample and edit it:
```bash
mkdir -pm 700 ~/.config/email-cli
cp .env.sample ~/.config/email-cli/.env
```

## Usage

### Create an address
```bash
email create
```

You'll be prompted for a name, or press Enter for a random one. The name is only for you.
The address that you give to others looks like `npub1...@nostr`.

### Back up your private key
```bash
email export
```

⚠️ Only your computer has this key. If you lose it, the address and its mail are gone for good.
Anyone who gets it can read your mail and write as you.

### List your addresses
```bash
email list
```

### Check inbox
```bash
email inbox
```

Or check a specific address:
```bash
email inbox work
```

### Read a message
```bash
email read <id>
```

### Send an email

**Interactive mode:**
```bash
email send
```
You'll be prompted for recipient, subject, and body.

**Quick send:**
```bash
email send npub1...@nostr "Hello!" "How are you?"
```

**Multi-line body:**
```bash
email send npub1...@nostr "My Subject"
# Then type your message and press Ctrl+D when done
```

### Write to Gmail and other ordinary addresses
```bash
email send friend@example.com "Hello!" "How are you?"
```
This goes through a bridge, `uid.ovh` by default. **The bridge can read these messages**, and its
operator has to approve your address before you can send through it. For mail in the other
direction, give people the `npub1...@uid.ovh` address that `email create` shows.

### Receive directly over Tor
```bash
email serve
```
While this runs, others can deliver straight to your computer and no relay stores the message.
It needs `tor` installed, and senders need `TOR_SOCKS` set. Everyone else still reaches you
through relays, unless you add `--direct-only`. That option also stops mail from the bridge.

### Set the current address
```bash
email use work
```

### Show the current address
```bash
email current
```

### Delete an address, its private key and its mail
```bash
email delete work
```

### Delete everything
```bash
email clear
```

## Commands Reference

| Command | Alias | Description |
|---------|-------|-------------|
| `create` | - | Create a new address |
| `list` | `ls` | List your addresses |
| `inbox` | `check` | Check for new mail |
| `read` | `show` | Read a message by its ID |
| `send` | `compose` | Send a message |
| `use` | `set` | Choose the current address (supports partial match) |
| `current` | - | Show the current address |
| `serve` | - | Receive directly over Tor |
| `export` | - | Print the private key, to back it up |
| `delete` | `del`, `rm` | Delete an address, its key and its mail |
| `clear` | - | Delete all addresses, keys and mail |
| `help` | `-h`, `--help` | Show help message |

## How It Works

Messages use the [Nostr Mail](https://nogringo.github.io/nostr-mail/protocol) format: an ordinary
email, encrypted and signed, carried by independent [Nostr](https://nostr.com) relays.

| Route | Who can see what |
|-------|------------------|
| Relays (default) | The recipient's key, your IP address and the time. Not the content or the sender |
| Relays through Tor (`TOR_SOCKS`) | The same, without your IP address |
| Direct (`email serve`) | No third party stores the message |
| Bridge (ordinary email) | The bridge reads the whole message |

## Data Storage

Everything is in `~/.config/email-cli/`, readable only by you:
- `keys/` - Your private keys, not encrypted
- `addresses.json`, `current` - Your addresses, and the one in use
- `mail/`, `outbox/` - Received messages, and those waiting to be sent
- `.env` - Settings (optional)

## Notes

- Messages are plain text and at most 32 KB. Attachments cannot be sent yet
- Relays do not promise to keep mail forever, so check your inbox now and then

## Version

Current version: **0.1.0**

See [CHANGELOG.md](CHANGELOG.md) for detailed version history and release notes.

## License

Free to use and modify.

## Contributing

Feel free to submit issues or pull requests!

---

Made with ❤️ for email that belongs to you
