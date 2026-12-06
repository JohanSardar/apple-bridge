# Local Setup Guide

Apple Bridge runs locally on your Mac so AI agents like Claude Code, Codex, and Cursor can read and act on your Apple apps through one local MCP server (`bridge mcp`). No cloud account, browser sign-in, or public server is needed.

---

## Install

### Homebrew (recommended)

```sh
brew install JohanSardar/tap/apple-bridge
```

### Curl installer

```sh
curl -fsSL https://raw.githubusercontent.com/JohanSardar/apple-bridge/main/docs/install | sh
```

The [installer script](install) requires no Node.js or `sudo`. It downloads the signed release from GitHub Releases, verifies the SHA-256 checksum, installs Apple Bridge into `~/.applebridge`, links `bridge` into `~/.local/bin`, and adds `~/.local/bin` to your shell `PATH`.

To update later, run `brew upgrade apple-bridge` or rerun the curl installer, then run `bridge up`. Your macOS permissions carry over.

---

## Quick Start

```sh
bridge up                   # start the gateway in the background
bridge permissions guide    # guided walkthrough for macOS permissions
bridge link claude          # connect Claude Code (or codex, cursor, vscode, zed, gemini, goose, opencode, claude-desktop)
bridge stats --wait         # watch synced item counts per source
```

Then ask your agent:
> *"Check my unread texts and emails, show my reminder lists, and tell me how much has synced."*

---

## Starting and Stopping

- **`bridge up`** starts the local gateway in the background and returns as soon as it is ready. When piped, stdout prints only the MCP address and everything else goes to stderr.
- **`bridge down`** cleanly stops a gateway started by `bridge up`.
- Useful flags: `--home DIR` (custom data folder), `--api-addr 127.0.0.1:PORT` (custom port), `--json` (machine-readable output).

> Always run `bridge down` before moving or uninstalling Apple Bridge. Deleting the binary does not stop a running gateway process.

---

## Connecting Agents on This Mac

Local agents connect via stdio by launching `bridge mcp` directly — no browser, account, or open network port required.

The first time an agent connects, a small native Mac panel asks: **"Allow `<Agent>` to use your Mac?"** Click **Allow** once and it stays connected across restarts.

| Agent | Command | What it configures |
| --- | --- | --- |
| Claude Code | `bridge link claude` | Runs `claude mcp add` |
| Codex | `bridge link codex` | Runs `codex mcp add` |
| Gemini CLI | `bridge link gemini` | Runs `gemini mcp add` |
| Cursor | `bridge link cursor` | Updates `~/.cursor/mcp.json` |
| Visual Studio Code | `bridge link vscode` | Runs `code --add-mcp` (or install link) |
| Zed | `bridge link zed` | Updates `~/.config/zed/settings.json` |
| OpenCode | `bridge link opencode` | Updates `~/.config/opencode/opencode.json` |
| Goose | `bridge link goose` | Opens Goose's install link |
| Claude Desktop | `bridge link claude-desktop` | Updates Claude Desktop config (restart app after) |
| Any other MCP client | `bridge link other` | Prints the JSON MCP snippet to paste |

Common `bridge link` options:
- `--scope project` *(Claude Code)* — writes to `.mcp.json` in the current project instead of global user config
- `--name NAME` — register under a custom server name
- `--print` — preview the exact command/config without modifying anything
- `--timeout DURATION` — override the 30s timeout for external CLI tools

To disconnect an agent, run `bridge unlink <agent>`. To revoke its credentials as well, run `bridge agents list` followed by `bridge agents revoke <id>`.

### Controlling Write Access

By default, an approved agent gets `full` access (reads and writes execute immediately). To tighten access at any time:

```sh
bridge agents list
bridge agents update <id> --level approve   # ask you before every write
bridge agents update <id> --level read      # read-only access
bridge agents update <id> --level full      # restore immediate writes
```

See [Connector Approvals](connectors/approvals.md) for details.

### HTTP / REST Bots

For local scripts or bots that speak HTTP instead of stdio, create a least-privilege token:

```sh
bridge agents create --name my-bot --level read --scope messages:read,contacts:read
```

Pass `Authorization: Bearer <token>` to `http://127.0.0.1:7780/mcp` or `POST http://127.0.0.1:7780/v1/op/<operation>`.

---

## macOS Permissions

Run `bridge permissions guide` to walk through Contacts, Calendar, Reminders, Photos, Full Disk Access, and Screen Recording. Already-granted permissions are skipped automatically.

- For **Full Disk Access** and **Screen Recording**, the guide opens System Settings at the exact page and shows an overlay beside it.
- To walk through optional permissions only: `bridge permissions guide --only camera,microphone,location`.
- To check current permission status without triggering any macOS prompt: `bridge permissions status`.
- **Reminders** requires Calendar access to be granted as well.
- If you previously clicked **Don't Allow**, macOS will not re-prompt automatically — enable Apple Bridge in **System Settings → Privacy & Security**, then restart with `bridge down && bridge up`.

---

## Checking Sync & Reading from the Terminal

`bridge stats` shows synced counts only (never message or email content):

```text
$ bridge stats
✓ Messages        163,101 messages · 708 chats · 6,791 attachments
✓ Contacts        154 contacts
✓ Calendar        1,776 events · 30 calendars
✓ Mail            12,410 messages · 18 mailboxes
```

You can also inspect synced data directly from your terminal (read-only):

```sh
bridge read messages --limit 5
bridge read chats --limit 10
bridge read mail --limit 10
bridge read calendar --days 3
bridge read reminders
bridge read notes
bridge read contacts
bridge read photos --limit 10 --json
bridge search "invoice"
```

Add `--json` for structured output, `--limit N` (1–200) to bound results, or `--all` to page up to 10,000 items.

---

## Built-in Agent Instructions

The `bridge` binary embeds version-matched guides so any agent can teach itself how to use Apple Bridge safely:

```sh
bridge skills list
bridge skills get core     # safe reading patterns & tool guide
bridge skills get setup    # setup walkthrough for agents
```

---

## Try It in a Throwaway Folder

Test Apple Bridge without touching your real data folder or Keychain:

```sh
export APPLE_BRIDGE_SECRET_STORE=file
bridge up --home /tmp/bridge-try --api-addr 127.0.0.1:7790 --peer-addr 127.0.0.1:0
bridge stats --home /tmp/bridge-try
bridge down --home /tmp/bridge-try
```

*(Only use `APPLE_BRIDGE_SECRET_STORE=file` for disposable test folders.)*

---

## Uninstall

```sh
bridge unlink claude          # repeat for any other linked agents
bridge down
brew uninstall apple-bridge   # if installed via Homebrew
rm -rf ~/.applebridge ~/.local/bin/bridge
```

To also remove your local synced database and credentials:

```sh
rm -rf ~/Library/Application\ Support/AppleBridge
```

Revoke macOS permissions in **System Settings → Privacy & Security** whenever you like.
