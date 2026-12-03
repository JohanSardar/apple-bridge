# Contributing to Apple Bridge

Thanks for your interest in contributing! Apple Bridge is a local-first Rust + Swift system designed for speed, reliability, and strict data safety.

Before opening a substantial PR, start by skimming [PRINCIPLES.md](PRINCIPLES.md), [GLOSSARY.md](GLOSSARY.md), and any relevant [Architecture Decision Records](docs/adr/). For large behavior changes, open an issue first so we can align on the design.

---

## Architecture at a Glance

- **Rust (`rust/crates/`)** owns all domain logic, SQLite state, replication, trust/auth, command lifecycle, and the MCP/REST frontdoor.
- **Swift (`native/Sources/`)** is strictly the native macOS boundary: Apple frameworks (PhotoKit, EventKit, Contacts, OSAKit, Accessibility), TCC permissions, and native UI panels. Do not add SQLite reads or gateway logic in Swift.

---

## Building from Source

You will need:
- **Rust** (edition 2024 support)
- **Python 3** and `make`
- On macOS: the matching **Swift 6** toolchain and Apple SDK (no Node.js or pnpm required on `main`)

```sh
make build        # builds the Rust workspace and (on macOS) the Swift Helper
make lint         # source lint (zero-comment & Swift boundary rules) + registration checks
make features     # validates features.yaml
make rust-ci      # full Rust CI gate: tests, fmt, clippy, cargo-deny, goldens, lab independence
```

> **Note on `make lint` and code comments:**
> Apple Bridge enforces a strict source lint (`ab-lint`) that rejects inline code comments (and currently doc comments) outside required `// SAFETY:` justifications in `ab-sys`, alongside `clippy::pedantic` (`-D warnings`), `unsafe_code = "forbid"`, and `unwrap_used`/`expect_used = "deny"`. Express intent through clear names, types, ADRs, and `GLOSSARY.md` so `make lint` stays green.

---

## Running Tests

```sh
# Focused Rust crate tests
rust/check.sh test -p ab-frontdoor --locked

# Golden contract tests (OpenAPI, catalog, MCP surface & 6,000-token connect budget)
make rust-golden

# Lab scenarios (synthetic Apple simulation)
packaging/dev/rust-lab.sh sim lab/scenarios/core/CORE-PERMISSION-STATUS.yaml
```

- Real-data (`make real`) and replica (`make replica`) runs require an explicitly authorized macOS test host and must never target personal user data.
- `make features` updates `design/features.html` locally; avoid committing incidental generated changes to that file.

---

## iPhone App

The gateway owns pairing, `/v1/iphone/*`, command admission, and signed record ingestion. The companion iOS app lives in [apple-bridge-iphone](https://github.com/JohanSardar/apple-bridge-iphone). Mac builds do not require the iOS repo or iOS SDK.

---

## Pull Request Guidelines

- Use short-lived branches and **Conventional Commit** titles (`feat:`, `fix:`, `perf:`, `docs:`, `chore:`).
- Keep PRs focused and describe the user-visible impact along with exact verification commands and known limits.
- **Never commit personal data**, phone numbers, emails, message text, tokens, or host-specific configuration. Use synthetic examples in tests and reports.
- Changes affecting security or data loss require an independent review before merging.
- Report security vulnerabilities privately via [SECURITY.md](SECURITY.md).
