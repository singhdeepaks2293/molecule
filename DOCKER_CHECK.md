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

## Step 16 — local Relay (2026-12-02)

Step 16 adds the local Relay (Python worker + Rust engine
supervisor) and its UI. The Docker web image is the FIRST
execution environment (Decision 5, 2026-12-02): the pinned Python
runtime + locked dependencies are baked into `Dockerfile.web`.

### What changed in `Dockerfile.web`

- New `relay-runtime` build stage: downloads the pinned
  `python-build-standalone` release (SHA-256 verified against the
  release's `SHA256SUMS` at build time — a hash mismatch refuses
  the download), extracts it to `/app/relay-python`, creates the
  venv at `/app/relay-venv`, and installs
  `relay/requirements-relay.lock` — the hash-pinned lockfile, with
  `--require-hashes` (a hash mismatch refuses the install).
  The Dockerfile does NOT change any pin in that file
  (the `nornir-netmiko` pin is 1.1.0, decided by the user
  2026-12-02; lockfile generated 2026-12-02 on CPython 3.13.18,
  20 packages, verified by a fresh-venv `--require-hashes`
  install + worker pytest 80 passed / 3 skipped).
- The final stage copies the interpreter (`/app/relay-python`),
  the venv (`/app/relay-venv`) and the licence text
  (`/app/licenses`) in from the build stage at the SAME absolute
  paths (the venv's `pyvenv.cfg` points at `/app/relay-python`),
  plus the worker code at `/app/relay` (`COPY relay ./relay`).
- New environment: `MOLECULE_RELAY_PYTHON=/app/relay-venv/bin/python`
  and `MOLECULE_RELAY_DIR=/app/relay`. The engine spawns the
  worker from this venv exactly as on the desktop (stdio, HMAC
  per-launch key).
- No new port, no new container, container stays loopback-only.
  `docker-compose.web.yml` is unchanged (same port mapping, same
  `molecule-data` volume). The venv lives in the image
  (read-only), NOT in the volume — the volume holds the data dir
  (DB + evidence) and the runtime is part of the image, so a
  container rebuild updates the runtime cleanly.

### Interpreter pin (OPEN-15-P2-2 — decided-by-build, Step 16)

- Release: `python-build-standalone` **20261110** (published
  2026-11-11), CPython **3.13.18**, flavour
  `install_only_stripped`, `x86_64-unknown-linux-gnu`.
- Asset:
  `cpython-3.13.18+20261110-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz`
  (35,596,130 bytes).
- SHA-256:
  `f2d2199eb25880e07863b391cf7124e7ffa1338b0d65600dfcec117c4223a7fb`
  — verified 2026-12-02 against the release's `SHA256SUMS` file,
  and re-verified by downloading the asset and hashing it locally
  (hash matched). The Dockerfile re-verifies the hash at build
  time. Recorded in the `Dockerfile.web` comments too.
- Why 3.13.x from a 2026-11 release: Packaging doc §3 — the
  version every Oct–Nov 2026 check in the Dependency Review used,
  and the version whose wheels exist for `cryptography`/`lxml`.

### LGPL-2.1 — paramiko (Dependency Review §2.6 checklist)

- L1 licence text: the Dockerfile copies Paramiko's `LICENSE` from
  the installed wheel's dist-info into the image at
  `/app/licenses/paramiko-LICENSE`, and the build FAILS if the
  file is missing or does not name the LGPL.
- L2 source availability: `paramiko==5.1.0` sdist —
  `paramiko-5.1.0.tar.gz`,
  SHA-256 `239b5f9b2a53006cd54f83cf8495ee742083708ead947882c8dd2786de79f39b`,
  https://files.pythonhosted.org/packages/76/cb/b1fde76618d84b1acf54d3d03d2b833ba5878afd12b9899346cc080f209d/paramiko-5.1.0.tar.gz
  (wheel SHA-256 `d9fe6d67a9d0bbf3eb85b051d26ab850b678c02d060f32915b944e5ca6d0d9e1`).
  The image is built FROM the released wheel, not from a private
  fork. Paramiko ships unmodified (L5).
- L3 replaceability: paramiko is imported as an ordinary Python
  library from the venv (`site-packages/paramiko`) — not statically
  linked, not vendored into Molecule's code; replaceable by
  rebuilding the image with a new pin. L4: no further restrictions
  are imposed on it.

### LGPL-2.1-or-later — scp (Dependency Review §4.2)

`scp` is the second copyleft-family licence in the Step 16 tree
(LGPL-2.1-or-later); the §2.6 checklist applies in kind:

- L1 licence text: the Dockerfile also copies scp's `LICENSE` from
  the installed wheel's dist-info into the image at
  `/app/licenses/scp-LICENSE`, and the build FAILS if the file is
  missing or does not name the LGPL.
- L2 source availability: `scp==0.16.2` sdist —
  `scp-0.16.2.tar.gz`,
  SHA-256 `d049f9aa77db4042c44b922cecabe97ef0716fb334a95701d68d1c7991684fc2`,
  https://files.pythonhosted.org/packages/38/c3/4d0230664b7c505ba2fa7bf9fe4bee83f6f1fa195e865ad7f92b12917e59/scp-0.16.2.tar.gz
  (wheel SHA-256 `98d2e9ecdbe09e6bd41c22d6b69a93f203589a6590624685373e81f8bfdc60fd`).
  The image is built FROM the released wheel, not from a private
  fork. scp ships unmodified (L5).
- L3 replaceability: scp is imported as an ordinary Python library
  from the venv (`site-packages/scp`) — not statically linked, not
  vendored; replaceable by rebuilding the image with a new pin.
  L4: no further restrictions are imposed on it. scp ships
  unmodified (L5).

### Relay UI

- New page `/app/relay` (nav: ITSM → Relay, needs `relay:read`):
  relay health (worker + runtime state, honest
  `relay-runtime-not-installed`), Relay Groups (rollout stage +
  lab-only flag), Relay nodes (state + last heartbeat), Relay jobs
  (state, capability, target CI, failure kind/code, evidence
  links; job detail with lifecycle timeline + per-target results +
  evidence refs; cancel), a read-only job submit form (read-only
  capabilities only — write capabilities are shown as honestly
  not-implemented, disabled with reasons), an evidence viewer
  (chunked fetch, redacted artifacts shown as redacted), and
  host-key trust (type-to-confirm with the fingerprint shown).
  Everything calls the engine through `getApi()` (Electron preload
  or web bridge); the `relay.*` methods are in the preload bridge,
  the web bridge method map, and the renderer API. Until the engine
  implements them, calls return the engine's honest refusal and the
  page shows that error — no fake data, no simulated success.

### What is NOT verified — host check required

- **The Docker image build was NOT run in the sandbox (Docker is
  unavailable there).** The `Dockerfile.web` change above is
  written carefully but unbuilt: run
  `docker compose -f docker-compose.web.yml up --build` on the host
  and treat that as the check. In particular the relay-runtime
  stage (interpreter download + hash check, venv creation,
  lockfile install, licence copy) has never executed.
- **Prerequisite met:** `relay/` (worker code +
  `requirements-relay.txt` + `requirements-relay.lock`) is in the
  tree and in the build context. The lockfile install itself was
  proven outside Docker (fresh CPython 3.13.18 venv,
  `--require-hashes`, succeeds — see the lockfile section above);
  what has never executed is the Dockerfile's relay-runtime stage
  as a whole.
- The Electron package does NOT yet bundle the interpreter
  (Packaging doc: Electron second, deferred, not dropped).
- The Relay UI was typechecked and built in the sandbox (see
  below), and render-checked headlessly against the design
  preview; it has NOT been exercised against a live engine
  (the `relay.*` methods do not exist in the engine yet), so the
  honest-refusal path is the live behaviour until the engine
  worker lands.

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
