# User guide

- [Inbox screen](#inbox-screen)
- [Commands](#commands)
- [Addresses](#addresses)
- [Backup and restore](#backup-and-restore)
- [Sending mail](#sending-mail)
- [Reading mail](#reading-mail)
- [Ordinary email](#ordinary-email)
- [Gmail](#gmail)
- [Using Tor](#using-tor)
- [Settings](#settings)
- [Scripting](#scripting)
- [AI agents](#ai-agents)
- [Troubleshooting](#troubleshooting)

## Inbox screen

`email` alone opens your inbox on the full screen. It shows the saved mail at once, and looks for
new mail when it opens and every 60 seconds.

| Key | What it does |
|-----|--------------|
| `↑` `↓` or `k` `j` | Move, or scroll the open message |
| `Enter`, `Esc` | Open a message, go back |
| `c`, `r` | Write a message, reply |
| `n` | Show the next of your addresses |
| `a` | Create an address |
| `g` | [Link a Gmail account](#gmail) to the address shown |
| `R` | Look for new mail now |
| `?`, `q` | Show all keys, quit |

`⚠` marks a message with a [sender warning](#sender-warnings). Mail that you write leaves from the
address shown, even if another one is current. The screen runs the commands below, so writing and
linking work as they do there.

## Commands

| Command | Alias | Description |
|---------|-------|-------------|
| `email create [NAME]` | | Create an address and make it the current one |
| `email import [NAME]` | | Restore an address from its private key and fetch its mail |
| `email list` | `ls` | List your addresses. `➤` marks the current one |
| `email use <ADDRESS>` | `set` | Choose the current address |
| `email current` | | Show the current address |
| `email inbox [ADDRESS]` | `check` | Download new mail and list all messages |
| `email read <ID> [ADDRESS]` | `show` | Read a message |
| `email send [--from ADDRESS] [--dry-run] [TO] [SUBJECT] [BODY]` | `compose` | Send a message, from the current address unless `--from` names another |
| `email reply <ID> [BODY] [--dry-run]` | | Answer a message, from the address that received it |
| `email gmail [ADDRESS] [--unlink]` | | Link a Gmail account to an address, or unlink it |
| `email serve [--direct-only]` | | Receive mail directly over Tor while it runs |
| `email mcp [--read-only]` | | Let AI agents use email, see [AI agents](#ai-agents) |
| `email export [ADDRESS]` | | Print the private key of an address |
| `email delete <ADDRESS> [--yes]` | `del`, `rm` | Delete an address, its key and its mail |
| `email clear [--yes]` | | Delete all addresses, keys and mail |

Every command except `gmail`, `delete` and `clear` takes `--no-gmail`, and so does the inbox screen.
It leaves Gmail out: its mail is not fetched, shown or answered, and ordinary email goes through
the bridge.

`email help <COMMAND>` shows the details of a command. Where `[ADDRESS]` is optional, the current
address is used.

## Addresses

An address has two parts:

- **The public key,** `npub1...@nostr`. This is what you give to others.
- **A name,** such as `work`. Only you see it. It can contain letters, digits and `. _ - +`.

`email create` asks for a name if you leave it out. Press Enter to get a random one.

Commands that take an address accept its name, or any part of its name or `npub`. If several
addresses match, the command lists them and does nothing.

```bash
email use work
email inbox personal
```

`email delete` and `email clear` ask you to type `yes` first. They delete the data on your
computer. Encrypted copies may remain on relays, but without the key nobody can read them.

## Backup and restore

Your private key exists only on your computer. There is no password reset.

There are two ways to back up:

| Backup | Restores |
|--------|----------|
| The private key | One address, and the mail that its relays still hold |
| The data folder | All addresses, all received mail and your settings |

A backup is not encrypted. Anyone who gets it can read your mail and write as you, so keep it
somewhere safe.

### The private key

`email export` prints the key, a text that starts with `nsec1`. Other Nostr apps understand it too.

To restore the address, run `email import` and paste the key when asked:

```bash
email import work
```

Never type the key as part of a command, because your shell saves commands in its history.

Import needs a connection. It fetches the mail that is waiting on the address's previous relays, and
then announces the relays from your own [settings](#settings). Use an address on one computer at a
time: the last one to announce its relays gets the new mail.

### The data folder

Stop `email serve` first if it is running. Then copy the folder:

```bash
tar -czf email-backup.tar.gz -C ~/.config email-cli
```

Restore it on a computer that has no Email CLI data yet:

```bash
mkdir -p ~/.config
tar -xzf email-backup.tar.gz -C ~/.config
```

## Sending mail

Give everything at once, or leave parts out and the command asks for them:

```bash
email send npub1...@nostr "Subject" "Message"
email send npub1...@nostr "Subject"      # type the message, then press Ctrl+D
email send
```

The message can also come from another program or a file:

```bash
email send npub1...@nostr "Report" < report.txt
```

Messages are plain text. The limit is about 32 KB, including headers.

`--dry-run` shows who a message would go to, and whether a bridge or Gmail would carry it, without
sending it. It works for `email reply` too.

### Replying

```bash
email reply 25307de3 "Yes, at noon"
email reply 25307de3      # type the message, then press Ctrl+D
```

The answer goes to the key that signed the message, from the address that received it, even if
another address is the current one. For mail from a bridge, it goes to the ordinary sender, or to
their `Reply-To` address if they set one. The original text is not quoted.

If the message has a [sender warning](#sender-warnings), `email reply` refuses, because the answer
could go to an impostor.

### Results

The output tells you what happened:

| Output | Meaning |
|--------|---------|
| `encrypted and stored on 3 relay(s)` | It waits on the recipient's relays until they check their mail |
| `delivered straight to the recipient` | It is on the recipient's computer |
| `handed to the bridge` | The bridge's relays have it. This does not confirm that it reached the final inbox |
| `Not sent yet` | It is in your outbox |
| `refused, not sent` | Every relay rejected it. It is not kept |

**Outbox.** Mail that cannot be delivered is tried again on every `email inbox` and `email send`,
and every minute while `email serve` runs. The outbox is shared by all your addresses.

## Reading mail

```console
$ email inbox
📬 Checking mail for work
📨 1 message(s), 1 new

ID: 25307de3
From: npub1rct0...jkc2dd@nostr
Subject: Lunch
Date: 2026-12-27 16:02 UTC
---
$ email read 25307de3
```

The first characters of an ID are enough, as long as only one message matches. `email read` works
without an internet connection. Times are in UTC, and the sender's computer sets them.

Messages in HTML are shown as text. Attachments are only counted. Messages too large to travel
through relays are downloaded separately, up to 64 MB, and tried again on the next
`email inbox` if that fails.

### Sender warnings

`From` shows the key that signed the message. A warning appears when the message claims
something else:

| Warning | Meaning |
|---------|---------|
| `says it is from ..., which is not verified` | The sender wrote an address into the message that does not match their key |
| `claims to be from ... through a bridge, but no bridge you use signed it` | It looks like ordinary email, but none of your bridges delivered it |

Treat both as possible forgeries. Mail that your bridge delivered is shown as
`name@example.com (via uid.ovh)`. This proves only that the bridge delivered it. Whether the
original sender was checked is up to the bridge.

## Ordinary email

A bridge connects Nostr addresses with ordinary email. The default is `uid.ovh`, a public bridge
run by a third party.

> **The bridge can read and store every message that passes through it.** Do not use it for
> anything confidential.

- **To receive,** give people the address that ends in the bridge's domain, for example
  `npub1...@uid.ovh`. `email current` shows it.
- **To send,** use the ordinary address: `email send friend@example.com "Hi" "How are you?"`

The bridge's operator may have to approve your address before it forwards your mail. Email CLI
cannot see whether a bridge forwarded a message or dropped it.

In a test through `uid.ovh`, a message sent to Gmail arrived in its spam folder, and a reply from
Gmail never arrived. Send yourself a test message before you rely on it. To avoid the bridge,
[link a Gmail account](#gmail).

To use another bridge, set `BRIDGE_DOMAIN`. You can also run your own with
[nostr-mail-server](https://github.com/nogringo/nostr-mail-server). For that you need at
least a domain, a public IPv4 address and an open port 25.

## Gmail

You can link your Gmail account to an address. Then:

- `email inbox` also shows the newest 50 messages of your Gmail inbox, marked `(via Gmail)`.
- Mail that you send or reply to ordinary addresses leaves from your Gmail address, not through the
  bridge.
- Mail to `npub1...` addresses still goes over Nostr, encrypted.

Google can read everything you send and receive through Gmail, as with any Gmail.

### Set up a Google app, once

Gmail only lets in programs that are registered with Google, so you register your own. It is free.

1. Open the [Google Cloud console](https://console.cloud.google.com/) and create a project.
2. Under **APIs & Services → Library**, enable the **Gmail API**.
3. Set up the **OAuth consent screen**: choose **External**, and add your Gmail address as a test
   user.
4. Under **Credentials**, create an **OAuth client ID** of type **Desktop app**.
5. Put its ID and secret in `~/.config/email-cli/.env`:

   ```bash
   GMAIL_CLIENT_ID=1234-abcd.apps.googleusercontent.com
   GMAIL_CLIENT_SECRET=GOCSPX-...
   ```

### Link and unlink

```bash
email gmail             # link it to the current address
email gmail work        # link it to the address named work
email gmail --unlink    # unlink it, and take back the access
```

`email gmail` opens Google's page in your browser, or prints a link to open. Email CLI asks only to
read and send mail, so it cannot delete messages or change settings.

While your Google app is in testing, Google ends the access after 7 days, and `email inbox` says
so. Run `email gmail` again, or set the app's publishing status to **In production**. Google then
warns that the app is not verified, which is expected for an app that only you use.

The access is saved in `~/.config/email-cli/gmail/`, readable only by you. Anyone who copies it can
read and send your Gmail until you unlink it, or remove the access at
<https://myaccount.google.com/permissions>.

## Using Tor

Install Tor first, for example with `sudo apt install tor`.

### Hide your IP address

Add this to your [settings](#settings):

```ini
TOR_SOCKS=127.0.0.1:9050
```

All connections now go through Tor. If Tor is not running, nothing is sent. This setting also lets
you deliver directly to people who run `email serve`. The first connection to someone can take
more than 30 seconds.

### Receive mail directly

```bash
email serve
```

This publishes an onion address for your current address and saves mail as it arrives. It starts
its own Tor process, so you do not need `TOR_SOCKS` for it. Leave it running, and press Ctrl+C to
stop.

Senders who use Tor deliver straight to your computer, and no relay stores the message. Everyone
else still reaches you through your relays.

### Receive only direct mail

```bash
email serve --direct-only
```

This removes the public relays from your address. It has three consequences:

- Senders need Tor.
- You have to be online. Otherwise the message waits in the sender's outbox.
- Mail from a bridge no longer arrives.

**Your address stays in this mode after you stop the command.** To use public relays again, run
`email serve` once without `--direct-only`, wait until it says that it takes direct mail, and stop
it with Ctrl+C. Until then, `email inbox` reminds you.

## Settings

Email CLI works without any settings. To change something, copy the sample and edit the copy:

```bash
mkdir -pm 700 ~/.config/email-cli
cp .env.sample ~/.config/email-cli/.env
```

| Setting | Default | Description |
|---------|---------|-------------|
| `RELAYS` | `wss://relay.primal.net` `wss://nos.lol` `wss://nostr.mom` | Relays that hold your mail until you read it. Use two to four, run by different people |
| `DISCOVERY_RELAYS` | `wss://purplepag.es` `wss://indexer.coracle.social` `wss://relay.damus.io` | Where addresses announce their relays, and where others look them up |
| `BRIDGE_DOMAIN` | `uid.ovh` | Bridge to ordinary email |
| `TOR_SOCKS` | empty | Tor's SOCKS address and port, such as `127.0.0.1:9050`. Empty means no Tor. Gmail is reached through it too |
| `GMAIL_CLIENT_ID` | empty | ID of your own Google app, for [Gmail](#gmail) |
| `GMAIL_CLIENT_SECRET` | empty | Its secret |

Separate relays with spaces or commas.

An environment variable with the prefix `EMAIL_` overrides the file, for example
`EMAIL_TOR_SOCKS=127.0.0.1:9050 email inbox`. There are two more variables:

| Variable | Description |
|----------|-------------|
| `EMAIL_DIR` | Data folder to use instead of `~/.config/email-cli` |
| `NO_COLOR` | Turns off colors |

After you change `RELAYS`, run `email inbox` for each address. This announces the new relays and
collects mail that is still waiting on the old ones.

## Scripting

- **Exit codes:** 0 for success, 1 for an error, 2 for wrong usage, such as no command without a
  terminal. A message that goes to the outbox also counts as success. To tell the difference, look
  for `Not sent yet` in the output.
- **Colors** appear only in a terminal.
- **Confirmation:** `--yes` skips the question in `delete` and `clear`.
- **Export:** `email export` prints the key to standard output and its notice to standard error,
  so only the key ends up in a pipe or file.
- **Import:** `email import NAME` reads the key from standard input, for example
  `email import work < key.txt`.
- **Separate data:** set `EMAIL_DIR` to keep a script's addresses apart from your own.

## AI agents

`email mcp` lets AI agents use email through the
[Model Context Protocol](https://modelcontextprotocol.io). The agent's app starts it when needed,
so you only register it once. In Claude Code:

```bash
claude mcp add email -- email mcp
```

Other apps, such as Claude Desktop or Cursor, take an entry like this in their MCP settings:

```json
{
  "mcpServers": {
    "email": { "command": "email", "args": ["mcp"] }
  }
}
```

If the app cannot find `email`, use its full path, which `command -v email` prints.

| Tool | What it does | With `--read-only` |
|------|--------------|--------------------|
| `list_addresses` | Lists your addresses | Yes |
| `check_inbox` | Downloads new mail and lists the messages of an address | Yes |
| `read_message` | Reads one message | Yes |
| `send_message` | Sends a message, from the current address or another one | No |
| `reply_to_message` | Answers a message, from the address that received it | No |
| `create_address` | Creates an address | No |

Agents cannot export keys, delete anything, link Gmail or run `email serve`. Each tool runs the
`email` command with your settings and data folder. To give an agent addresses of its own, set
`EMAIL_DIR` for it, for example `claude mcp add email -e EMAIL_DIR=$HOME/agent-mail -- email mcp`.

To keep your Gmail from agents, register `email mcp --no-gmail` instead.

> **Anyone can email you, and an agent that reads the message may follow instructions in it.**
> Email CLI marks what senders wrote as untrusted, but that does not stop every agent. Have your
> app ask you before each `send_message` and `reply_to_message`, or use `email mcp --read-only`.

## Troubleshooting

| Problem | What to do |
|---------|------------|
| `email: command not found` | Open a new terminal, or check that `~/.local/bin` is in your `PATH` |
| `Nobody can write to it yet` or `Nobody can write to you yet` | Your relays could not be announced. Check your connection and run `email inbox` |
| `no relay is reachable` | Check your connection. If `TOR_SOCKS` is set, check that Tor is running |
| `... is not reachable` in the inbox | One relay is down. The others still work, and it is checked again next time |
| `the recipient has not published a mailbox yet` | The address is new or has never been online. Your message stays in the outbox |
| `the recipient only takes direct mail` | Set `TOR_SOCKS` to reach them |
| `set GMAIL_CLIENT_ID and GMAIL_CLIENT_SECRET first` | Follow [Set up a Google app, once](#set-up-a-google-app-once) |
| `Access blocked` on Google's page | Add your Gmail address as a test user of your Google app |
| `cannot log in to Gmail` | The access ended or was removed. Run `email gmail` |
| `the recipient is offline` | They only take direct mail. Your message stays in the outbox |
| `the message is too large` | Shorten it to less than about 32 KB |
| `not answered: this message ...` | The sender is not verified. Check who it is before you write to them |
| `the key of the bridge ... changed` | Someone may be impersonating the bridge. Ask its operator before you delete the saved key |
| `cannot start tor` | Install Tor |
