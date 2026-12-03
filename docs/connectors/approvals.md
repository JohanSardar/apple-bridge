# Connector Approvals & Access Levels

Every app or agent that connects to Apple Bridge must be explicitly approved on your Mac (or a paired iPhone) before it can read or change anything.

---

## How Approval Works

### Local agents (`bridge mcp`)
When a local agent (Claude Code, Codex, Cursor, etc.) starts `bridge mcp` for the first time:
1. Apple Bridge shows a small floating **Allow / Don't Allow** panel on your Mac naming the agent and the app running it (e.g., *"Claude Code in Terminal"*).
2. The panel **never steals keyboard focus**, so an accidental Enter or Space keystroke while typing cannot approve an agent.
3. Clicking **Allow** issues a private key saved under `local-agents/` (`0700`/`0600`) in your Apple Bridge data folder. Future sessions connect automatically without asking again.

### Remote agents (Tailscale or SSH)
- **Tailscale:** Remote agents request access at `/connect/request`. The Mac Allow panel names both the agent and the Tailscale device it came from (e.g., *"Claude Code on my-vps"*).
- **SSH:** Agents launching `bridge mcp` over SSH appear as *"Claude Code over SSH from `<host>`"*.
- **Matching codes:** When multiple requests are waiting at once, or when a request arrives from outside your Mac/Tailscale network, a 4-digit matching code appears so you can be sure which request you are approving ([ADR 0032](../adr/0032-approve-on-the-mac-without-a-code.md)).

Requests expire after 5 minutes if unanswered.

---

## Access Levels

| Level | Reads | Writes & Actions |
| --- | --- | --- |
| `full` *(default on Allow)* | Allowed | Execute immediately |
| `approve` | Allowed | Every write waits for your explicit approval |
| `read` | Allowed | Refused (cannot be upgraded to write; connect a new agent instead) |

Switch an existing agent's level anytime:

```sh
bridge agents list
bridge agents update <id> --level approve
bridge agents update <id> --level full
bridge agents revoke <id>
```

---

## Approving from the CLI

You can also inspect and decide pending requests from your terminal (authenticated over an owner-only Unix socket):

```sh
bridge connectors list
bridge connectors allow --request <id> --code <four-digit-code>
bridge connectors deny  --request <id> --code <four-digit-code>
```

---

## Safety Guardrails

- Five failed matching-code attempts lock out further attempts on that request.
- Request creation is rate-limited per client and capped globally.
- Approval tokens and redirect codes are single-use.
- If a passkey is enrolled, the browser consent page also offers **"Use a passkey instead"** with explicit choices for **Full access**, **Ask before every change**, or **Read only**.
