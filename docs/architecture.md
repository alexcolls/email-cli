# Architecture

Email CLI is a single Rust program with no background service. Each command reads its state from
disk, does its work and exits. Only `email serve` keeps running.

- [Code layout](#code-layout)
- [Message format](#message-format)
- [Sending](#sending)
- [Receiving](#receiving)
- [Direct delivery](#direct-delivery)
- [Bridges](#bridges)
- [Data on disk](#data-on-disk)
- [Limits and timeouts](#limits-and-timeouts)
- [Tests](#tests)
- [Dependencies](#dependencies)

## Code layout

| File | Responsibility |
|------|----------------|
| `src/main.rs` | Commands, prompts and output |
| `src/tui.rs` | The inbox screen. It reads the saved mail, and runs the commands for the rest |
| `src/gmail.rs` | Gmail: Google's login for desktop programs, the inbox and sending |
| `src/mcp.rs` | The MCP server. Each tool runs one of the commands |
| `src/mail.rs` | Addresses, composing, encrypting, decrypting, sender checks and safe display |
| `src/net.rs` | Relays, delivery, synchronization, bridge lookup and large messages |
| `src/serve.rs` | Direct delivery: the local relay and its Tor process |
| `src/store.rs` | Settings, keys, received mail and the outbox |
| `tests/cli.rs` | End-to-end tests of the built command |
| `docs/index.html` | The website. GitHub Pages publishes the `docs` folder of `main` |

## Message format

Messages follow the unofficial [Nostr Mail](https://github.com/nogringo/protocols) specification,
so other clients that implement it should be able to read them. An email is wrapped in three
layers:

```text
Gift wrap   kind 1059   signed by a one-time key, addressed to the recipient
└─ Seal     kind 13     signed by the sender, encrypted for the recipient
   └─ Email kind 1301   an RFC 2822 message, plus tags for its main headers
```

| Standard | Used for |
|----------|----------|
| [RFC 2822](https://datatracker.ietf.org/doc/html/rfc2822) | The email itself |
| [NIP-44](https://github.com/nostr-protocol/nips/blob/master/44.md) | Encryption |
| [NIP-59](https://github.com/nostr-protocol/nips/blob/master/59.md) | Gift wrap and seal |
| [NIP-17](https://github.com/nostr-protocol/nips/blob/master/17.md) | Mailbox list (kind 10050): the relays where an address takes mail |
| [NIP-65](https://github.com/nostr-protocol/nips/blob/master/65.md) | Fallback for addresses without a mailbox list |
| [NIP-42](https://github.com/nostr-protocol/nips/blob/master/42.md) | Login to relays that ask for one |
| [Blossom](https://github.com/hzrd149/blossom) | Encrypted files that hold large messages |

`Message-ID` and `Date` are set explicitly. The defaults of the mail library would reveal the name
of the computer.

## Sending

1. Build the message, encrypt it for the recipient and check its size.
2. Retry older messages in the outbox.
3. Save the new message in the outbox, so that a crash cannot lose it.
4. Look up the recipient's mailbox list on the discovery relays and on your own relays.
5. If the list has an onion address and `TOR_SOCKS` is set, try that first.
6. Otherwise, or if that fails, publish to all public relays in the list at once. One acceptance is
   enough.
7. Remove the message from the outbox. If every relay refused it for good (`blocked:`,
   `restricted:` or `invalid:`), it is also removed, and the command reports an error.

## Receiving

`email inbox` runs three jobs at the same time: it downloads mail, retries the outbox, and
announces the mailbox list again if `RELAYS` has changed.

- **Overlap.** Gift wraps carry a timestamp of up to two days in the past. Every download
  therefore starts three days before the last complete one. Messages already on disk are skipped.
- **Unreachable relays.** The download only counts as complete if every relay answered. Otherwise,
  the next one looks back just as far.
- **Relays with a login.** Some relays answer "no messages" until the login is complete. If a relay
  asks for a login, Email CLI waits for the result and asks again.
- **Unreadable messages.** They are remembered as an empty file and never tried again, so they
  cannot block the messages behind them.
- **Large messages.** The event has no content, only the hash, key and nonce of an AES-256-GCM
  encrypted file. Common file servers are tried first. The sender's own servers are only looked up
  if none of them has the file, because that reveals more about you.

## Direct delivery

`email serve` starts two things for the current address:

- **A relay** that listens on `127.0.0.1` only. It accepts readable mail for its owner, rejects
  everything else and answers no queries. A message is written to disk before the sender gets a
  confirmation, and is not kept in memory.
- **A Tor process** with its own configuration, which makes the relay reachable at an onion
  address. Each email address has its own onion address, which stays the same between runs. A shared
  one would reveal that the addresses belong together.

The onion address is then added to the mailbox list, so senders need no other protocol. From that
moment all connections use this Tor process. Announcing the onion address over a normal connection
would link it to your IP address.

When the command stops, the mailbox list goes back to the public relays only. With `--direct-only`
it is left as it is.

## Bridges

A bridge is a Nostr address that forwards mail to and from SMTP.

- **Key lookup:** `https://<domain>/.well-known/nostr.json?name=_smtp`. The key is saved on first
  use, and a different key later is an error.
- **Outgoing mail** is encrypted for the bridge. The tags `mail-from` and `rcpt-to` tell it where to
  deliver.
- **Incoming mail** is signed by the bridge and has a `mail-from` tag. The ordinary sender is only
  shown if the signature belongs to a saved bridge.

## Data on disk

Everything is in `~/.config/email-cli`, or in `EMAIL_DIR` if that is set. Folders are created with
mode 700 and files with mode 600.

| Path | Contents |
|------|----------|
| `addresses.json` | Names, public keys and the mailbox list last announced |
| `current` | Public key of the current address |
| `keys/<public key>` | Private key, not encrypted |
| `mail/<public key>/<message>.json` | A decrypted message. An empty file marks an unreadable one |
| `mail/<public key>/last_sync` | Time of the last complete download |
| `outbox/<message>.json` | An encrypted message that waits to be sent |
| `bridges/<domain>` | Saved key of a bridge |
| `gmail/<public key>` | Gmail address and refresh token of a linked account |
| `tor/<public key>/` | Tor's data and the private key of the onion address |
| `.env` | Settings, if you created the file |

Files are written to a temporary file first and then renamed, so a crash does not leave half a file
behind.

## Limits and timeouts

| Limit | Value |
|-------|-------|
| Outgoing message, including headers and tags | 32 KB |
| Incoming large message | 64 MB |
| Relays used per recipient | 8 |
| Connection to relays | 8 s, 30 s through Tor, 75 s if an onion address is involved |
| HTTPS request | 60 s |
| Start of Tor | 120 s |
| Outbox retry in `email serve` | Every 60 s |
| Connections to `email serve` | 64 at once |

The timeout for onion addresses is long because the first connection to a new one often takes more
than 30 seconds.

## Tests

```bash
cargo test --locked
```

The tests in `tests/cli.rs` run the built command against a relay on the same computer, each with
its own data folder. They cover delivery, privacy towards the relay, forged senders, the outbox,
bridge tags, relays with a login, invalid input, Gmail against a stand-in for Google
(`EMAIL_GOOGLE_API`, a test-only setting), and the MCP server as an agent's app uses it. Unit tests cover the encryption of large
messages, the rules of the direct delivery relay, and the TLS setup.

Real relays, Tor, bridges and Google are not part of the automated tests. After a change to `src/net.rs` or
`src/serve.rs`, also send a message between two test addresses, using a separate `EMAIL_DIR` for
each.

## Dependencies

- `Cargo.lock` is part of the repository, and builds use `--locked`.
- When you update a dependency, prefer releases that are at least a week old. Broken or malicious
  releases are often discovered within days.
- Two TLS backends end up in the build, and rustls panics if none is chosen. `Net::new` chooses
  one, so create every network client through it.
