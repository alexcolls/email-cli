# Security

## Reporting a vulnerability

Please report security problems privately, through
[GitHub's private reporting form](https://github.com/alexcolls/email-cli/security/advisories/new).
Do not open a public issue. Include the steps to reproduce the problem and what an attacker could
do with it. Never send a private key that you use.

Email CLI is an early version and has not had an independent security audit.

## What each party can see

This applies to mail between `npub` addresses, unless noted.

| Party | Can see | Cannot see |
|-------|---------|------------|
| The recipient's relays | The recipient's key, the size of the message, when it arrives, and the IP address of whoever sends or collects it | Content, subject, sender's key |
| Relays used for lookups: the discovery relays and your own | Your key and which relays you use. When you send, whose relays you look up. Your IP address | Content, subject |
| A bridge, for ordinary email | The whole message, both addresses, and your IP address when its key is looked up | |
| Google, if you linked Gmail | Everything sent and received through Gmail | Mail between `npub` addresses |
| File servers, for large incoming messages | An encrypted file, who uploaded it, and your IP address | Content, your key |
| Anyone | Your key's list of relays, and your onion address while you use `email serve` | |

Setting `TOR_SOCKS` hides your IP address from all of them.

## How messages are protected

- **Encryption.** Messages are encrypted for the recipient's key with
  [NIP-44](https://github.com/nostr-protocol/nips/blob/master/44.md).
- **Hidden sender.** The outer layer is signed by a key that is used once
  ([NIP-59](https://github.com/nostr-protocol/nips/blob/master/59.md)). If a relay asks who is
  connecting when you send, Email CLI identifies itself with a throwaway key as well.
- **Blurred time.** The public timestamp is moved back by a random amount of up to two days. A
  relay still knows when it received the message.
- **Verified sender.** Both signatures are checked before a message is stored, and the author must
  be the key that signed. Everything else in the message is treated as a claim.
- **Pinned bridge key.** The bridge's key is saved on first use. If it changes, Email CLI stops
  sending through that bridge and tells you.
- **Safe display.** Control characters and characters that reorder text are removed, so a message
  cannot take over your terminal.
- **No computer details.** Messages do not contain your computer's name or time zone.
- **Tor or nothing.** With `TOR_SOCKS` set, connections fail if Tor is down. They never fall back
  to a direct connection. Domain names are also resolved through Tor.

## What is not protected

- **Keys on disk are not encrypted.** Keys and received mail are readable only by your user account,
  but malware or anyone with access to your unlocked account or disk can copy them. Use full-disk
  encryption.
- **A stolen key exposes past mail.** There is no forward secrecy. Whoever gets your key can decrypt
  every message to you that is still on a relay.
- **A key cannot be replaced.** If yours is stolen, create a new address and tell your contacts
  through another channel.
- **Mail through a bridge is not private.** The bridge decrypts it, and ordinary email providers
  handle it after that.
- **The first contact with a bridge is trusted.** Its key comes from its website over HTTPS. If that
  website is already compromised, the wrong key is saved.
- **Your IP address is visible without Tor.** This is the default. A relay that you both send
  through and collect your own mail from can compare IP addresses and guess who sent a message.
- **A sender can learn your IP address with a large message.** If the common file servers do not
  have the file, Email CLI asks servers that the sender chose. `TOR_SOCKS` prevents this.
- **`email serve` shows when you are online.** Your onion address is public, so anyone can check
  whether it answers.
- **Relays can lose or withhold mail.** Several relays reduce this risk but do not remove it.

## Recommendations

1. Encrypt your disk, and keep an offline backup of your data folder.
2. Set `TOR_SOCKS` if your IP address or your contacts are sensitive.
3. Confirm an `npub` with its owner through another channel before you send anything important.
4. Use separate addresses for things that should not be linked. Without Tor, relays can still link
   them by your IP address.
5. If an AI agent uses `email mcp`, have its app ask you before it sends anything, or use
   `--read-only`. A message can contain instructions meant for the agent.
