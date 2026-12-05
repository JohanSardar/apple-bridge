<img src="docs/assets/logo.png" width="72" height="72" alt="">

# Apple Bridge

**Give Claude Code, Codex, Cursor, and any MCP agent fast, verified access to your Mac's Messages, Mail, Calendar, Reminders, Contacts, Notes, and Photos — through one local MCP server.**

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Platform: macOS 26+ Apple Silicon](https://img.shields.io/badge/macOS-26%2B%20Apple%20Silicon-black.svg)](#requirements)
[![MCP: 5.3k tokens](https://img.shields.io/badge/MCP-17%20tools%20%C2%B7%205.3k%20tokens-brightgreen.svg)](#why-apple-bridge)

![Apple Bridge demo: connecting an agent, approving on Mac, and querying Messages, Mail, Calendar, and Photos](docs/assets/demo.gif)

---

## Why Apple Bridge?

Most Mac MCP servers are thin AppleScript wrappers that stall for seconds, dump huge unpaged blobs into context, or claim a text was sent when it never went through. Apple Bridge is built as a real local system:

- **Millisecond reads from a synced local SQLite store.** Messages, Mail, Calendar, Reminders, Contacts, Notes, and Screen Time stay continuously synced on your Mac so agents query them in milliseconds without waking Apple apps.
- **Verified Messages delivery.** After sending a text, Apple Bridge checks Messages' own database for the outgoing row, failure flags, and delivery receipts — so an agent never tells you a text went through when it didn't.
- **Compact, agent-friendly MCP surface (~5,375 tokens).** 17 focused tools cover 100+ operations without blowing your context window. Answers stay small (~2,000 tokens by default), cleanly paged, and surface missing macOS permissions instead of empty lists.
- **Full Apple ecosystem depth.** First-class `mail.list` (unread/mailbox/sender/date), rich Messages (threads, replies, tapbacks, attachments, edits, unsends), Calendar & free-slot search, Reminders, Contacts, Notes, Screen Time, Voicemail transcripts, and live PhotoKit search/display (512 KiB chunk transfers, real full-frame photos, never forcing contact-sheet grids on people).
- **One-line setup for 9+ agents.** No browser sign-in, no cloud account, and no manual JSON editing — just `bridge link <agent>` and click **Allow** once on your Mac.

---

## Privacy & Trust

Apple Bridge asks for sensitive macOS permissions, so its security boundary is designed to be simple and verifiable:

- **100% local by default.** Nothing leaves your Mac unless you explicitly turn on private Tailscale access (`bridge tailscale`). Zero cloud relays, accounts, or telemetry.
- **Signed & notarized.** Public releases are Developer ID–signed and Apple-notarized, with SHA-256 verification and full open-source Rust + Swift code you can inspect or build yourself.
- **Explicit Mac approval & least privilege.** Every new agent must be approved in a native Mac **Allow** panel (which never steals keyboard focus). Switch any agent to read-only (`--level read`) or ask-before-every-write (`--level approve`) at any time.
- **Honest about AI providers.** While Apple Bridge never sends your data off your Mac, any AI agent you connect may send what it reads to its model provider.

---

## Quick Start

### 1. Install

**Homebrew (recommended):**

```sh
brew install JohanSardar/tap/apple-bridge
```

**Or curl installer (SHA-256 verified, installs to `~/.applebridge`, no `sudo`):**

```sh
curl -fsSL https://eilmer.si/applebridge/install | sh
```

### 2. Start, grant permissions, and link your agent

```sh
bridge up                   # start Apple Bridge in the background
bridge permissions guide    # visual walkthrough for macOS permissions
bridge link claude          # or: codex, cursor, vscode, zed, gemini, goose, opencode, claude-desktop
```

`bridge permissions guide` opens System Settings beside a small floating helper window that walks you through each permission and closes automatically when you're done.

The first time an agent connects, a small native panel asks you to approve it on your Mac:

<p align="center">
  <img src="docs/assets/allow-panel.png" alt="Apple Bridge native Mac Allow panel" width="520" />
</p>

Once approved, try asking your agent:
> *"Check my unread texts and emails, see when I'm free tomorrow afternoon, and show me my reminder lists."*

### Let your agent set it up

Give any agent with terminal access `https://eilmer.si/applebridge/install` and say *"connect to Apple Bridge."* The installer points directly to the version-matched [agent setup guide](https://eilmer.si/applebridge/setup.md) (`bridge skills get setup`). You still click **Allow** and grant macOS permissions yourself.

---

## Connect Any Agent

### On this Mac

| Agent | Command |
| --- | --- |
| Claude Code | `bridge link claude` |
| Codex | `bridge link codex` |
| Cursor | `bridge link cursor` |
| Visual Studio Code | `bridge link vscode` |
| Zed | `bridge link zed` |
| Gemini CLI | `bridge link gemini` |
| Goose | `bridge link goose` |
| OpenCode | `bridge link opencode` |
| Claude Desktop | `bridge link claude-desktop` |
| Any other MCP client | `bridge link other` (prints `{"command": "~/.applebridge/bin/bridge", "args": ["mcp"]}`) |

### From another computer, VPS, or Grok Bot

Apple Bridge never exposes a public internet endpoint. Remote agents connect only over your private **Tailscale** network or **SSH**, and still require your **Allow** click on the Mac:

| Route | Setup on your Mac | Next step |
| --- | --- | --- |
| **Tailscale** (VPS, other Mac, Grok Bot) | `bridge tailscale` | Give the printed `/connect` sentence to your remote agent and click **Allow** once. For Grok Bot with Mac shell access, `bridge link grok-bot --json` handles this in one command. |
| **SSH** (any server with SSH access) | Nothing | Set the agent's MCP command to `ssh -T you@your-mac ~/.applebridge/bin/bridge mcp` and click **Allow** once. |

See [Remote access & other devices](docs/connectors/devices.md) for Tailscale ACL diagnostics and details.

---

## What It Can Reach

| Source | Read | Write / Actions |
| --- | --- | --- |
| **Messages** | Chats, threads, attachments, search, shared links/media | Send (with delivery check), reply, react/tapback, edit, unsend, mark read, delete |
| **Mail** | List (`mail.list`: unread, mailbox, sender, date), search, full bodies | Draft, send, move, flag, mark read, delete |
| **Calendar** | Calendars, events, multi-day/all-day agenda, free slots | Create, update, and delete events; create calendars |
| **Reminders** | Lists, today/overdue/upcoming views, reminders | Create, update, complete, delete, manage lists |
| **Contacts** | Contacts, groups, fuzzy name/phone/email lookup | Create, update, delete, manage groups |
| **Notes** | Folders, notes, previews, full note content, search | Create, update (plain text or HTML), delete, move, manage folders |
| **Photos** | Live PhotoKit search, places (with coordinates), full-frame display, originals (iCloud-aware) | Favorites and regular albums |
| **Files** *(opt-in)* | Metadata, Spotlight search, chunked reads | Create, write, move, rename, trash, tag |
| **Screen Time** | Estimated daily app usage per device | — |
| **Phone & Voicemail** | Call history (cellular, FaceTime, CallKit), voicemail transcripts & audio | — |
| **Voice Memos** | Recordings metadata & audio | — |

An optional companion [iPhone app](https://github.com/JohanSardar/apple-bridge-iphone) (internal testing) adds health, location, alarms, and Face ID approvals. See the full [operations reference](docs/reference/operations.md) and [feature status](features.yaml).

---

## Essential Commands

```sh
# Lifecycle & diagnostics
bridge up                          # start the local gateway
bridge down                        # stop the gateway
bridge stats                       # synced item counts per source (never prints content)
bridge stats --wait                # watch initial sync progress
bridge doctor                      # check data, files, and credentials

# Permissions & agent access
bridge permissions guide           # guided macOS permission setup
bridge permissions status          # inspect permissions without triggering prompts
bridge agents list                 # list connected agents and access levels
bridge agents update <id> --level approve   # require approval before each write
bridge agents update <id> --level read      # restrict an agent to read-only
bridge agents revoke <id>          # revoke an agent's access

# Direct CLI reads & maintenance
bridge read messages --limit 5     # also: chats, mail, calendar, reminders, contacts, notes, photos, voicemail
bridge search "flight"             # search across all synced sources
bridge backup ~/bridge-backup.db   # create a private (0600) snapshot
bridge restore ~/bridge-backup.db  # restore a snapshot
```

Run `bridge --help` or `bridge help search <word>` for everything else, or see the [CLI reference](docs/reference/cli.md).

---

## How It Works

```text
Claude Code, Codex, Cursor, other MCP clients
        │  stdio (`bridge mcp`) or local HTTP (127.0.0.1:7780/mcp)
        ▼
bridge (Rust gateway)  ── synced local SQLite store, trust & policy
        │  authenticated local IPC
        ▼
Apple Bridge Helper (Swift)  ── holds macOS permissions & native UI
        │
        ▼
Messages, Mail, Calendar, Reminders, Contacts, Notes, Photos, ...

Optional (off by default):
Other devices / VPS / Grok Bot ──▶ your Tailscale network ──▶ bridge
```

- **Rust** owns all domain logic, SQLite state, replication, trust/auth, command lifecycle, and the MCP/REST frontdoor.
- **Swift** is a thin native macOS boundary for Apple frameworks, TCC permissions, and the approval/permission UI.

---

## Uninstall

Apple Bridge is cleanly removable at any time:

```sh
bridge unlink claude               # repeat for any other agents you linked
bridge down
brew uninstall apple-bridge        # if installed via Homebrew
rm -rf ~/.applebridge ~/.local/bin/bridge
```

To also delete your local synced copy and credentials:

```sh
rm -rf ~/Library/Application\ Support/AppleBridge
```

You can revoke macOS permissions anytime in **System Settings → Privacy & Security**.

---

## Requirements

- **Apple Silicon Mac** running **macOS 26 or later**
- No Node.js, Docker, or cloud account required

---

## Documentation

- [Local Setup & Troubleshooting](docs/local-setup.md)
- [Connector Approvals & Access Levels](docs/connectors/approvals.md)
- [Remote Access (Tailscale, SSH, Grok Bot)](docs/connectors/devices.md)
- [Photos Reference (Live PhotoKit)](docs/reference/photos.md)
- [Voicemail Reference](docs/reference/voicemail.md)
- [CLI Reference](docs/reference/cli.md) & [Operations Reference](docs/reference/operations.md)
- [Architecture Decisions (ADRs)](docs/adr/) · [Changelog](CHANGELOG.md) · [Security Policy](SECURITY.md) · [Contributing](CONTRIBUTING.md)

## License

[MIT](LICENSE)
