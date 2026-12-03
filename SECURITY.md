# Security Policy

Apple Bridge reads sensitive personal data on your Mac (Messages, Mail, Calendar, Notes, Photos, Contacts, and Files). We take security reports seriously.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for suspected security vulnerabilities.

Instead, report privately through GitHub Security Advisories:
- **[Report a vulnerability](https://github.com/JohanSardar/apple-bridge/security/advisories/new)**

Please include:
- The affected version or commit SHA and macOS version
- Minimal reproduction steps using **synthetic data** (never include real messages, tokens, or private addresses)
- Expected vs. actual behavior and potential impact

We will review the report and coordinate a fix and disclosure inside the private advisory.

## Security Model & Boundaries

- **Local by default:** Apple Bridge listens only on `127.0.0.1` and authenticated local Unix sockets unless you explicitly enable private Tailscale access (`bridge tailscale`).
- **Explicit consent:** Every new local or remote agent requires explicit owner approval via the native Mac Allow panel (or CLI/paired iPhone) before receiving credentials.
- **Least privilege:** Agents can be scoped to specific sources and restricted to `--level read` or `--level approve` (confirm before every write).

## Known Scope Limits

- **Same-user malware:** Malware already executing under the same macOS user account can access files and local sockets owned by that user. Apple Bridge narrows casual access with private `0700`/`0600` paths and signed Helper checks, but cannot defend against a compromised local user account.
- **Early access:** Only the latest `main` revision and latest release are currently maintained. Always review requested scopes before approving an agent.
