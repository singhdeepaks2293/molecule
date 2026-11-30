# Molecule MVP — how to check this zip

Snapshot date: **2026-12-01**. State: Phases A–D verified, plus Step 2
(native ITSM foundation) **in progress** — the versioned SQLite
migration system is committed; ITSM domain work is in the tree and the
current tree builds and passes its tests (see below). Step 2 is not
finished yet; Steps 3–13 are queued behind it.

## What is in the zip

- The Electron app (React + TypeScript + Vite) with all 24 AAA screens.
- The real Rust AAA engine (Argon2id, TOTP + recovery codes, opaque
  sessions, 13 permissions, hash-chained audit, AES-256-GCM secrets,
  SQLite) — 64 JSON-RPC methods, apiVersion 1.
- The 38 ITSM architecture/research documents (`docs/itsm/`) and the
  five Step 1 design notes.
- `Dockerfile`, `docker-compose.yml`, `.dockerignore`,
  `scripts/engine-smoke.mjs`, `scripts/docker-check.sh` (the check
  harness added for this zip).

## Check with Docker Compose (recommended on the Fedora host)

Prereqs: Docker Engine + Docker Compose v2, network access (npm
registry, crates.io, rustup), ~4 GiB free.

```bash
unzip molecule-mvp-2026-12-01.zip
cd molecule-mvp-2026-12-01
docker compose up --build
```

This builds the image (npm install, Rust release build, Electron
build) and runs the check: an engine smoke test (ping → first-admin →
login → wrong-password refused → health → logout → clean exit) plus a
headless Electron start under Xvfb. It exits 0 when both pass. Fresh
throwaway state on every run; no port is published and nothing is
persisted. The GUI is **not** shown from the container — use the
native run below for that.

## Run the app natively (the GUI)

Prereqs: Node.js 20+, Rust toolchain (cargo), network access.

```bash
unzip molecule-mvp-2026-12-01.zip
cd molecule-mvp-2026-12-01
cargo build --release --manifest-path rust/Cargo.toml
npm install
npm run build
npm start
```

First launch shows first-admin setup (create the admin, save the 10
recovery codes). Then log in; all 24 AAA screens are wired to the real
engine. Design preview (no engine) is available with
`VITE_DESIGN_PREVIEW=1 npm run build && npm start`.

## What was verified before this zip was made

In the sandbox (no Docker there, so the compose run itself is
**unverified** — please run `docker compose up --build` on the host
and treat that as the compose check):

- `npm run typecheck` — exit 0
- `npm run build` — exit 0 (renderer 358.53 kB)
- `cargo test --release` — 27 + 14 passed, 0 failed
- Engine smoke + headless Electron start from a fresh extract of this
  zip (the same checks `docker compose up` runs) — see the delivery
  note for the exact results.

## Known limits of this snapshot

- Step 2 (native ITSM: incidents, custom fields, outbox) is unfinished;
  the ITSM domain code in the tree is work in progress.
- TACACS+/RADIUS protocol servers are not implemented (config + client
  registry only; health honestly reports `not-implemented`).
- Secret store reports `degraded` without a running secret service
  (GNOME Keyring/KWallet); the DEK then lives in a 0600 key file.
- No packaged installer yet (packaging evaluation is Step 13).
- No live-device testing; nothing here was tested against real
  production data.
