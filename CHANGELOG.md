# Changelog

All notable changes to Email CLI will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.4.1] - 2026-12-28

Pre-release. The same program as 0.4.0, built with two dependencies that have been out for at least
a week.

### Changed
- The full-screen inbox now uses `kasuari` 0.4.13 and `line-clipping` 0.3.8. In 0.4.0 they were
  0.4.15 and 0.3.9, which had been out for less than a week

## [0.4.0] - 2026-12-28

Pre-release. Adds an inbox on the full screen, and an option to leave Gmail out.

Linking Gmail has been tested against a stand-in for Google's servers, not against Google itself.
macOS has not been tested, and the code has not had an independent security audit.

### Added
- `email` alone opens an inbox on the full screen. It shows saved mail at once and looks for new
  mail every 60 seconds, with keys to read, write, reply, change address and link Gmail
- `--no-gmail` leaves Gmail out of any command: its mail is not fetched, shown or answered, and
  nothing is sent through it. `email mcp --no-gmail` keeps it from AI agents
- `--dry-run` for `email send` and `email reply` shows who a message would go to, and how, without
  sending it

### Changed
- `email` without a command shows its help only where there is no terminal. It still exits with 2

## [0.3.0] - 2026-12-27

Pre-release. Adds replies, a linked Gmail account as an alternative to the bridge, and a server
that lets AI agents use email.

Linking Gmail has been tested against a stand-in for Google's servers, not against Google itself.
Through the default bridge, a message to Gmail arrived in its spam folder, and a reply from Gmail
did not arrive. macOS has not been tested, and the code has not had an independent security audit.

### Added
- `email reply` to answer a message from the address that received it, keeping the conversation
  together in other mail programs. Messages from unverified senders are not answered
- `email gmail` to link a Gmail account. Its inbox shows in `email inbox`, and mail to ordinary
  addresses leaves from it instead of the bridge. It only asks to read and send mail, and
  `--unlink` takes the access back
- `email mcp` to let AI agents list, check, read, send and answer mail through the Model Context
  Protocol. `--read-only` leaves only listing and reading
- `email send --from` to send from an address other than the current one
- `GMAIL_CLIENT_ID` and `GMAIL_CLIENT_SECRET` settings, for your own Google app

### Changed
- `email inbox` warns while an address only takes direct mail, which stays so after
  `email serve --direct-only` stops
- `email delete` and `email clear` also take back the access to a linked Gmail account

### Fixed
- `install.sh` set up `PATH` in `.bashrc` for zsh users too, so a new zsh terminal could not find
  `email`
- The test of `email import` no longer fails in about one run out of four

## [0.2.0] - 2026-12-27

Pre-release. Email CLI is now a decentralized mail client, rewritten in Rust. An address is a key
pair that you create yourself, and messages travel encrypted through independent Nostr relays.

Exchange with ordinary email, such as Gmail, has not been tested end to end yet. macOS has not been
tested, and the code has not had an independent security audit.

### Added
- Encrypted and signed mail between `npub` addresses, in the Nostr Mail format
- Warnings for messages whose sender does not match the key that signed them
- `email serve` to receive mail directly over Tor, with `--direct-only` to leave out public relays
- `email export` and `email import` to back up and restore an address
- Bridge to ordinary email, `uid.ovh` by default. The bridge can read those messages
- Outbox for mail that cannot be delivered yet
- `TOR_SOCKS` setting to send everything through Tor
- User guide, architecture reference, security policy and website
- MIT license file

### Changed
- `install.sh` builds the program from source. It needs Rust 1.98 or newer and a C compiler
- `email delete` and `email clear` ask for confirmation, because they delete private keys
- Data is stored in `~/.config/email-cli`. The old `~/.config/tempmail` is not read or changed

### Removed
- **Breaking:** temporary addresses from 1secmail.com, whose service no longer works
- **Breaking:** sending through your own SMTP account
- The need for `curl`, `jq` and `python3`

## [0.1.0] - 2025-10-02

### Added
- 📤 Email sending functionality with SMTP support
  - Send emails using Gmail, Outlook, SendGrid, or other SMTP providers
  - Interactive and command-line send modes
  - Multi-line body support
  - Reply-To header using temporary email address
  - Python-based SMTP implementation for cross-platform compatibility
- ✨ Partial matching support for `email use` command
  - Match emails by username prefix
  - Smart matching with exact match priority
  - Multiple match detection and warnings
- ✨ Professional installation script (`install.sh`)
  - Automatic OS detection (Linux, macOS)
  - Shell detection (bash, zsh)
  - Dependency checking and installation (curl, jq, python3)
  - Symlink creation to `~/.local/bin/`
  - PATH configuration with automatic shell config updates
  - Colored output and progress indicators
  - Installation logging for troubleshooting
- 📝 Configuration management
  - `.env.sample` file with SMTP configuration examples
  - Support for multiple email providers (Gmail, Outlook, SendGrid, Mailgun)
  - Environment variable loading
  - Secure local credential storage in `~/.config/tempmail/.env`
- ♻️ Renamed command from `tempmail` to `email` for simpler usage
  - More intuitive command name
  - Easier to type and remember
- 📝 Added `.gitignore` file for repository cleanliness

### Changed
- Updated README.md with comprehensive documentation
  - Email sending instructions
  - SMTP configuration guide
  - Free provider options and setup steps
  - Enhanced command reference with aliases
  - Installation methods (install.sh, manual, alias)
  - Updated examples with send functionality
  - Version bumped to 1.1.0 in documentation

### Technical Details
- Script version: 1.1.0
- Core API: 1secmail.com for receiving emails
- SMTP support: Python's smtplib for sending
- Data storage: JSON-based in `~/.config/tempmail/`
- Dependencies: bash 4.0+, curl, jq, python3

## [0.0.1] - 2025-10-01

### Added
- 🎉 Initial release of Email CLI
- ✨ Temporary email creation using 1secmail.com API
  - Random email name generation with adjectives and nouns
  - Custom email name support
  - Domain selection from available domains
- 📋 Email list management
  - List all temporary emails with creation timestamps
  - Current email indicator
  - JSON-based storage in `~/.config/tempmail/emails.json`
- 📬 Inbox checking functionality
  - Check current or specific email inbox
  - Display message list with ID, from, subject, and date
  - Real-time message fetching via API
- 📖 Email reading capability
  - Read full email content by ID
  - Display headers and text body
  - Support for current or specific email
- 🔧 Email management commands
  - `create` - Create new temporary email
  - `list` - List all stored emails
  - `inbox` - Check inbox for messages
  - `read` - Read specific email by ID
  - `use` - Set current active email
  - `current` - Show current email
  - `delete` - Remove email from list
  - `clear` - Delete all emails
  - `help` - Show help message
- 🎨 Colored CLI output
  - Color-coded messages (green for success, red for errors, blue for info, yellow for warnings)
  - Emoji indicators for better UX
- 💾 Data persistence
  - Local storage in `~/.config/tempmail/`
  - Current email tracking
  - Email list with metadata (username, domain, creation date)

### Technical Details
- Written in Bash with JSON parsing via jq
- API integration with 1secmail.com
- Local data directory: `~/.config/tempmail/`
- No external dependencies beyond bash, curl, and jq
- Executable script: `email` (originally `tempmail`)

---

## Version Number Guide
- **0.0.x** - Initial development and core features
- **0.1.x** - First feature-complete version with send capability
- **0.x.0** - Minor version for significant new features
- **1.0.0** - Will be released when deemed production-ready by maintainer
