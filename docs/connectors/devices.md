# Remote Access (Other Computers, Servers & Grok Bot)

Agents on the same Mac connect directly via `bridge link <agent>` ([Local Setup](../local-setup.md)). Anything off your Mac connects over your private **Tailscale** network or **SSH** — Apple Bridge never opens a public internet endpoint, and every new agent still requires your **Allow** click on the Mac.

> Your Mac must stay awake and online while remote agents use it.

---

## Option 1: Over Tailscale (VPS, Other Computers, Grok Bot)

On your Mac, run:

```sh
bridge tailscale
```

This turns on a private **Tailscale Serve** route (reachable only inside your tailnet) and prints one sentence to hand to your remote agent:

```text
Connect to Apple Bridge at https://your-mac.tail1234.ts.net:8443/connect and use it from now on.
```

1. Give that sentence to your remote agent (Claude Code/Codex on a VPS, another Mac, or Grok Bot).
2. The agent requests access, your Mac shows an **Allow** panel naming the agent and its Tailscale device (e.g., *"Claude Code on my-vps"*), and you click **Allow**.
3. The agent receives its own bearer token and configures itself — no browser needed on the remote machine.

### Managing Tailscale Access

```sh
bridge agents create --tailnet     # mint a tailnet-scoped key directly
bridge agents revoke <id>          # revoke a specific remote agent
bridge tailscale --off             # turn off remote Tailscale access
```

### Grok Bot (One-Command Setup)

If an agent has terminal access on your Mac, it can run:

```sh
bridge link grok-bot --json
```

This enables private Tailscale access, pops the Allow panel on your Mac, waits for your click, and outputs the MCP URL, bearer header, and ready-to-use config JSON (keep stdout private). Make sure Grok Bot's Tailscale plugin is connected to your tailnet.

### Troubleshooting Tailscale ACLs

If your Tailscale ACL policy blocks another device from reaching your Mac's port (default `8443`), `bridge tailscale` detects it automatically and prints the exact ACL rule to add in your Tailscale admin console. Apple Bridge never modifies your Tailscale policy automatically.

---

## Option 2: Over Plain SSH

If your remote server can already SSH into your Mac (with Remote Login enabled and its SSH key in `~/.ssh/authorized_keys`), no Tailscale setup is needed. Configure the remote agent's MCP command as:

```sh
ssh -T you@your-mac ~/.applebridge/bin/bridge mcp
```

As JSON:

```json
{
  "mcpServers": {
    "apple-bridge": {
      "command": "ssh",
      "args": ["-T", "you@your-mac", "~/.applebridge/bin/bridge mcp"]
    }
  }
}
```

The first time it connects, your Mac shows an **Allow** panel naming the SSH source (e.g., *"Claude Code over SSH from my-vps"*).

---

## Pairing the iPhone App

To pair the companion Apple Bridge iPhone app over your Tailscale route:

```sh
bridge pair --iphone --via-remote
```
