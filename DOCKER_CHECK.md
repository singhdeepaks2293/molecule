# Molecule — how to check this zip

Snapshot date: **2026-12-01**. State: Phases A–D verified, and the
approved ITSM Steps 2–13 **complete and verified** — the Steps 3–13
roadmap is finished. Tree clean at the commit recorded in the delivery
note.

## What is in the zip

- The Electron app (React + TypeScript + Vite) with all 24 AAA screens
  plus the ITSM, Events, Search, Integrations and Intelligence screens.
- The real Rust AAA + ITSM engine (Argon2id, TOTP + recovery codes,
  opaque sessions, hash-chained audit, AES-256-GCM secrets, single-file
  SQLite, migration v15) — 201 JSON-RPC methods, apiVersion 1, counted
  from the engine dispatch (dispatch and `is_known_method` agree
  exactly). Admin holds 41 permissions; Approver/Operator/Read-Only
  are separate roles with their own grants.
- Native ITSM: incidents, change management, problems, service
  requests + catalog, CMDB, SLA, knowledge, approvals/CAB, custom
  fields.
- Shared events: versioned event envelope, transactional SQLite
  outbox, in-engine ECA rules, optional Kafka transport (disabled by
  default; no broker bundled).
- Search: FTS5 provider (default) + Elasticsearch provider (optional,
  Model B one-command local, not default-on).
- Adapter framework + 7 platform adapters (ServiceNow, BMC Helix,
  Jira Service Management, ManageEngine, Ivanti, Freshservice,
  SolarWinds); OpenText SMAX is gated, not implemented.
- Intelligence foundation + Laya prototype (evaluation-gated,
  local-only; production wiring needs a second approval).
- The ITSM architecture/research documents (`docs/itsm/`) and the
  step records, including the 2026-12-01 open-decisions resolution
  (approved direction only — implementation of those resolutions is
  NOT in this build).
- `Dockerfile`, `docker-compose.yml`, `.dockerignore`,
  `scripts/engine-smoke.mjs`, `scripts/docker-check.sh` (the check
  harness).
- Docker web serving (browser access): `Dockerfile.web`,
  `docker-compose.web.yml`, `scripts/web-server.mjs` (Node stdlib
  only — serves the built renderer over HTTP on :8080 and proxies
  JSON-RPC to the real engine). The renderer falls back to
  `POST /api/rpc` when there is no Electron preload bridge
  (`src/renderer/lib/webBridge.ts`); the Electron path is unchanged.

## Check with Docker Compose (recommended on the Fedora host)

Prereqs: Docker Engine + Docker Compose v2, network access (npm
registry, crates.io, rustup), ~4 GiB free.

```bash
unzip molecule-2026-12-01.zip
cd molecule-2026-12-01
docker compose up --build
```

This builds the image (npm install, Rust release build, Electron
build) and runs the check: an engine smoke test (ping → first-admin →
login → wrong-password refused → health → logout → clean exit) plus a
headless Electron start under Xvfb. It exits 0 when both pass. Fresh
throwaway state on every run; no port is published and nothing is
persisted. The GUI is **not** shown from the container — use the
native run below for that, or the browser run in the next section.

## Run in Docker (browser access)

One container serves the built frontend over HTTP and proxies
JSON-RPC to the real Rust engine — the same app, in a browser, with
no Electron window needed. The Electron app is untouched; this is an
additional path alongside it.

```bash
docker compose -f docker-compose.web.yml up --build
```

Then open **http://localhost:8080** in a browser.

On first run the browser shows first-admin setup: create the admin
and save the 10 recovery codes, then log in. All data persists in
the named `molecule-data` volume, so the admin account and everything
else survive container restarts. To reset completely (fresh
first-admin setup):

```bash
docker compose -f docker-compose.web.yml down -v
```

Honest limits:

- **Loopback-only by design** (D-18): the port is mapped to
  `127.0.0.1` on the host, never `0.0.0.0`. The server binds
  `0.0.0.0` inside the container only so Docker port mapping works.
  The frontend and `/api/rpc` share one origin; no CORS headers are
  sent.
- The engine is the same real engine (same binary, same data dir
  layout); the web server adds no auth of its own and never strips
  or forges session ids.
- The "Restart engine" button on the Health page is not available
  in the browser build (`app.restartEngine` is an Electron-side
  operation); restart the container instead. If the engine child
  crashes, the server reports it down on `/health` and returns 502
  for `/api/rpc` — it does not auto-restart it.
- No live-device testing; nothing here was tested against real
  production data.
- The compose run itself was **not** verified in the sandbox
  (Docker is unavailable there) — run it on the host and treat that
  as the check. What was verified in the sandbox is the web server
  itself: static serving, `/health`, and a full login flow against
  the real engine (see the delivery note).

## Run the app natively (the GUI)

Prereqs: Node.js 20+, Rust toolchain (cargo), network access.

```bash
unzip molecule-2026-12-01.zip
cd molecule-2026-12-01
cargo build --release --manifest-path rust/Cargo.toml
npm install
npm run build
npm start
```

First launch shows first-admin setup (create the admin, save the 10
recovery codes). Then log in; the AAA and ITSM screens are wired to
the real engine. Design preview (no engine) is available with
`VITE_DESIGN_PREVIEW=1 npm run build && npm start`.

## What was verified before this zip was made

In the sandbox (no Docker there, so the compose run itself is
**unverified** — please run `docker compose up --build` on the host
and treat that as the compose check):

- `npm run typecheck` — exit 0
- `npm run build` — exit 0 (renderer 355.78 kB)
- `cargo test --release` — 240 passed, 0 failed (13 suites)
- `cargo clippy --all-targets` — 0 warnings; `cargo fmt --check` — clean
- Engine smoke + headless Electron start from a fresh extract of this
  zip (the same checks `docker compose up` runs) — see the delivery
  note for the exact results.
- **Host result, 2026-12-01:** `docker compose up --build` on the
  user's host built the image and the engine smoke test passed 7/7
  (schema v15, all migrations applied). The Electron check failed
  only because the image was missing `xauth`, which `xvfb-run`
  requires — the Dockerfile installed `xvfb` with
  `--no-install-recommends`, which skips `xauth`. Fixed by adding
  `xauth` to the image; the r2 zip contains that fix.
- **Host result, 2026-12-01 (r2):** `docker compose up --build`
  again — the xauth error was gone, but Electron itself then failed
  to load: `libgtk-3.so.0: cannot open shared object file`. The
  image's Electron runtime libraries were incomplete. Fixed by adding
  the full Electron runtime set (`libgtk-3-0`, `libnotify4`,
  `libxss1`, `libxtst6`, `xdg-utils`, `libxcb1`, `libxcursor1`,
  `libxi6`, `libxinerama1`, `libxrender1`, `libxext6`), chosen from
  the Electron binary's own linked-library list (`ldd`); the r3 zip
  contains the fix.
- **Host result, 2026-12-01 (r3): PASS — 2 passed, 0 failed.**
  `docker compose up --build` on the user's host: image built
  (248 s), engine smoke 7/7 PASS, headless Electron start PASS
  (app still running after 18s under Xvfb), container exited 0.
  The compose check is done.

## Known limits of this snapshot

- TACACS+/RADIUS protocol servers are not implemented (config +
  client registry only; health honestly reports `not-implemented`).
- Secret store reports `degraded` without a running secret service
  (GNOME Keyring/KWallet); the DEK then lives in a 0600 key file.
- No packaged installer yet. Packaging evaluation (Step 13)
  recommends electron-builder v26, Linux-first — not adopted yet;
  the bridge change for `process.resourcesPath` (OPEN-D22-1) is still
  open, so a packaged build currently starts with the engine down.
- The 2026-12-01 open-decisions resolutions are recorded as approved
  direction only; none of them is implemented in this build
  (Approver `itsm.incident:read`, `events:manage` boundaries, Helix
  AR-JWT in-engine, rdkafka/ureq+rustls/chrono-tz, SLA immutability
  enforcement, knowledge-publish approval gate, class-definition
  restriction, notification events/topic).
- Laya production wiring needs a second approval; no live Laya
  inference was run. No live Elasticsearch cluster check. No adapter
  was tested against a live tenant (no credentials).
- No live-device testing; nothing here was tested against real
  production data.
