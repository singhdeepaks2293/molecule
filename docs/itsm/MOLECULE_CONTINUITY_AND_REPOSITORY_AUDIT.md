# Molecule — Continuity & Repository Audit (Step 0, Track A)

- **Document:** `docs/itsm/MOLECULE_CONTINUITY_AND_REPOSITORY_AUDIT.md`
- **Date:** 2026-12-01 (~03:20 IST; sandbox clock 2026-11-30 21:47–21:48 UTC at smoke-test time)
- **Author:** Track A (Step 0 continuity audit)
- **Scope:** RESEARCH AND DOCUMENTATION ONLY. No source code, config, `package.json`, `Cargo.toml`, migration, or database was written or modified. No package was installed and nothing was downloaded. Read-only inspection only; the only file written is this one.
- **Repo inspected:** `~/workspace/molecule/` (local clone/tree; see §2 — it is **not a git repository**)
- **Audit basis:** the master spec §1.4 requirements, checked against the actual files. README/contract claims were **not** trusted on their own; every material claim below was re-checked in source or by running a read-only command, and the check is stated next to the claim.

## How to read the labels

Every finding carries one label:

| Label | Meaning |
|---|---|
| **Implemented and verified** | In source, and re-verified by this audit (code read and/or command run in this session) |
| **Implemented** | In source, read by this audit, but not re-executed by this audit |
| **Partially implemented** | Present but incomplete in a named, specific way |
| **UI only** | Renderer exists; no engine/backend behind it, or the backend call is a stub/preview |
| **Contract only** | Defined in `src/shared/ipc.ts` / `docs/phase-c-contract.md` but not implemented in the engine |
| **Planned** | Decided/documented, no code yet |
| **Missing** | Neither code nor contract; absent |
| **Unverified** | Claimed in a doc or by a prior phase, but this audit could not re-check it (reason stated) |

Three further distinctions are kept apart throughout: **verified facts** (checked in this session), **assumptions** (stated as such, with the basis), and **recommendations / unresolved decisions** (things for the user/coordinator to decide, not facts).

## 0. Executive summary

- **Phases A–D are real and substantially as claimed.** Electron ^37 + React ^18.3 + Vite ^6 + TypeScript ^5.7; a real Rust AAA engine (`rust/target/release/molecule-engine`, 8.5 MiB) speaking stdio NDJSON JSON-RPC 2.0, `apiVersion: "1"`; single-file SQLite WAL; Argon2id, TOTP + single-use recovery codes, opaque revocable sessions, 13 engine-enforced permissions, no-self-approval, lockout after 5 failures, SHA-256 hash-chained append-only audit, AES-256-GCM secrets. This audit re-ran `cargo test --release` (5 unit + 14 integration, all pass), `cargo clippy --release --all-targets` (clean), `npm run typecheck` (exit 0), and two live stdio smoke sessions against a throwaway data dir (ping/status/health, unknown-method `-32601`, `auth.me` → `-32601`, `users.delete` → `-32601`, 0700 dir / 0600 `molecule.db` / 0600 `dek.key`).
- **The spec's §1 baseline is stale, exactly as the task warned.** The Rust engine, SQLite, OS credential store path, real auth, and Python SDK are all present; §1 must be corrected, not repeated. The correction table is §1.
- **Two count corrections to the handoff itself.** (a) The engine exposes **64 methods including `app.ping`** (`is_known_method` in `rust/src/handlers.rs`, counted in this audit), i.e. 63 business methods + `app.ping`; the bridge/preload expose **65 methods** (the same 63 + `auth.me` + `app.restartEngine`, which are bridge-only). The handoff's "64 methods" is correct only if `app.ping` is counted and `auth.me`/`app.restartEngine` are not — see §6. (b) The app has **21 shell routes + 4 pre-shell routes = 25 routable pages**, against the spec's 24 screens (UI-01–UI-24). The one-screen discrepancy is unresolved — see §11 and §15.
- **Biggest single risk found: there is no git repository.** `~/workspace/molecule/` contains a `.gitignore` but no `.git` directory; `git status/log/branch` all fail with "not a git repository". There is therefore no branch, no commit history, and no way to tell which commit Phases A–D correspond to, or to roll back. This is the first item in the continuity plan (§16).
- **For the ITSM continuation, the starting point is clean but empty.** Confirmed from source: **no event outbox**, **no Kafka/NATS/any broker**, **no search backend** (no FTS5 table, no search method; only per-page client-side filtering of already-fetched rows), **no ML/Laya code of any kind**, **no ITSM tables** (no incidents/changes/problems/requests/CMDB/SLA/knowledge tables — the 15 SQLite tables are all AAA). The ITSM work therefore starts from a solid, verified AAA foundation and a genuinely empty event/search/ML surface — nothing to untangle, but also nothing to reuse there.
- **Known open items from Phase D all still hold** (re-checked in source where checkable): `auth.me` not implemented in the engine (live-verified `-32601`); no `users.delete` (live-verified `-32601`); no per-user MFA enroll/reset; no security-event acknowledge method; no `aaa.policies.delete`; MFA-required roles are flagged, not hard-blocked; packaging tool unchosen (no electron-builder/forge/packager anywhere); PyO3 deferred (SDK is stdio JSON-RPC, stdlib only). One adjacent hazard is confirmed in source: removing the Admin **role** from the last admin via `users.update` is **not** guarded — only status changes are (§9.5).

---

## 1. Baseline correction — spec §1 vs. verified reality

The spec's §1 describes Phase A only and lists the items below as incomplete. Each was re-checked against the repo in this audit.

| Spec §1 claim (stale) | Verified reality | Label |
|---|---|---|
| Rust AAA engine incomplete | Real engine in `rust/`; binary `rust/target/release/molecule-engine` 8.5 MiB (built 2026-11-30 21:30); `cargo test --release` re-run by this audit: 5 unit + 14 integration pass; clippy clean | **Implemented and verified** |
| SQLite incomplete | Single-file `molecule.db`, WAL mode, 15 tables, prepared statements; live smoke test created `molecule.db` (0600) in a throwaway dir | **Implemented and verified** |
| OS credential store incomplete | Implemented via `keyring` 4.2, with an honest 0600 key-file fallback; health reports `degraded` in this sandbox (no libsecret/dbus secret service) — live-verified in smoke test | **Implemented and verified** (keyring path itself **Unverified** — no secret service exists here to exercise it) |
| Real auth incomplete | Argon2id, TOTP + recovery codes, opaque sessions, lockout, RBAC — all in `rust/src/handlers.rs` + `engine.rs`, covered by integration tests re-run by this audit | **Implemented and verified** |
| Python SDK incomplete | Skeleton in `python-sdk/` (stdlib only, stdio JSON-RPC client, read-mostly); 23 tests claimed (22 + 1 smoke) — **Unverified** by this audit (pytest not installed in sandbox; see §10) | **Partially implemented** |
| Electron app | Electron ^37, React ^18.3, Vite ^6, TS ^5.7; `npm run typecheck` re-run clean; `dist/` build present with engine copied in | **Implemented and verified** |
| TACACS+/RADIUS protocol servers | Config + client registry + server groups + health + accounting records only; protocol servers report `not-implemented` — live-verified in `health.list` | **Partially implemented** (by design, per contract) |
| Phase D verification | README §"Verification (Phase D)" + 154 screenshots in `docs/screenshots/phase-d/` (count re-verified: 154 files); 12 defects listed as fixed; A-D1 fix re-verified in source (`ensure_not_last_active_admin`, `handlers.rs:933`) | **Implemented** (screenshots counted; the UI walkthrough itself was **not** re-run by this audit — **Unverified** by this audit) |

---

## 2. Current branch and commit

| Item | Finding |
|---|---|
| Branch | **None — not a git repository.** `git -C ~/workspace/molecule status`, `log --oneline -5`, and `branch --show-current` all fail: `fatal: not a git repository (or any parent up to mount point /home)` |
| Commit | **None determinable.** No `.git` directory exists in `~/workspace/molecule/` (verified by `ls -a`). No commit hash, tag, or reflog is available |
| `.gitignore` | Present (contents: `node_modules/`, `dist/`, `.molecule/`, `*.log`, `.DS_Store`, `engine`, `main`, `preload`, `renderer`, `shared`) — i.e. the tree was prepared for git but never initialised, or `.git` was removed |
| Consequence | Phase A–D work cannot be attributed to a commit, diffed, or rolled back. Any ITSM work that lands without first initialising version control repeats the risk. **Recommendation (§16, item 1): `git init` + first commit of the exact Phase D tree before any ITSM code is written.** |

**Label: Missing** (version control). This is the most important continuity finding in this audit.

---

## 3. Repository directory structure

Top level of `~/workspace/molecule/` (excluding `node_modules/`, `rust/target/`, `dist/` contents, `.git` — absent):

```text
molecule/
├── README.md                    # 638 lines; project record incl. Phase B/C/D verification sections
├── package.json                 # molecule 0.2.0; electron ^37, react ^18.3, vite ^6, typescript ^5.7
├── package-lock.json
├── vite.config.ts               # renderer -> dist/renderer, port 5173 strict
├── tsconfig.json                # renderer + shared, strict
├── tsconfig.node.json           # main + preload
├── index.html
├── .gitignore
├── src/
│   ├── main/                    # Electron main: main.ts (83 lines), bridge.ts (721 lines)
│   ├── preload/                 # preload.ts (210 lines) — contextBridge only
│   ├── shared/                  # ipc.ts (717 lines) — the versioned contract
│   └── renderer/                # React app: App.tsx, main.tsx, lib/, pages/ (25 files), components/, styles/
├── rust/                        # molecule-engine 0.1.0; Cargo.toml, Cargo.lock, src/ (5 files), tests/, ENGINE_READY.md
├── python-sdk/                  # molecule-sdk 0.1.0; molecule_sdk/ (5 modules), tests/ (3 files), pyproject.toml
├── scripts/                     # copy-engine.mjs, dev.mjs
├── docs/
│   ├── CRATE_REVIEW.md          # Phase C crate review (C0), resolved versions + licences
│   ├── phase-c-contract.md      # frozen Phase C engine<->Electron contract
│   ├── screenshots/             # 14 Phase A–C + ~10 Phase B screenshots
│   ├── screenshots/phase-d/     # 154 files (counted by this audit)
│   └── itsm/                    # EMPTY directory (created 2026-11-30 21:46); this audit is its first file
├── dist/                        # built output (gitignored): dist/main, dist/preload, dist/renderer, dist/engine/molecule-engine
├── node_modules/                # present (electron binary present at node_modules/.bin/electron)
└── rust/target/release/molecule-engine   # 8.5 MiB, built 2026-11-30 21:30
```

Notable absences (verified by listing, not assumed): no `src/main/` test files, no e2e test directory, no CI config (no `.github/`, no workflow files), no packaging config (no electron-builder/forge/packager config or dependency), no `.env` / config files, no migrations directory (schema is `CREATE TABLE IF NOT EXISTS` in `rust/src/engine.rs`), no `docs/itsm/` content before this audit.

---

## 4. Electron and renderer architecture

**Implemented and verified** (source read; `npm run typecheck` re-run clean, exit 0).

- **Entry / versions:** `package.json` — `molecule` 0.2.0, `main: dist/main/main.js`; scripts: `build` (`tsc -p tsconfig.node.json && tsc --noEmit -p tsconfig.json && vite build && node scripts/copy-engine.mjs`), `typecheck`, `dev` (`node scripts/dev.mjs`), `start` (`electron .`). Deps: `react`/`react-dom` ^18.3.1 only. DevDeps: `electron` ^37.0.0, `typescript` ^5.7.2, `vite` ^6.0.3, `@vitejs/plugin-react` ^4.3.4, `@types/*`. Node engines `>=20`. No other runtime dependency exists — no router library, no state library, no CSS framework, no test runner.
- **Main process (`src/main/main.ts`, 83 lines):** creates one `BrowserWindow` (1440×900, min 1024×640), `contextIsolation: true`, `nodeIntegration: false`, `sandbox: true`, preload `dist/preload/preload.js`; loads Vite dev server when `VITE_DEV_SERVER_URL` is set, else `dist/renderer/index.html`. Registers a single `ipcMain.handle("molecule:invoke", …)` forwarding to `bridge.handleMethod`. Pushes engine lifecycle events via `webContents.send("molecule:engine-status", …)`. On `before-quit`, stops the engine cleanly (stdin EOF / SIGTERM) before quitting.
- **Bridge (`src/main/bridge.ts`, 721 lines):** spawns the engine sidecar and speaks JSON-RPC 2.0 over stdio (NDJSON), one request/response per line, matched by id, with a request timeout. Binary resolution order: `dist/engine/molecule-engine` (production copy) → `rust/target/release/molecule-engine` (dev) → `dist/engine/…` under app path. One automatic restart attempt on unexpected exit, then manual restart via `app.restartEngine`. Engine-down behaviour: every method fails with `AUTH_SERVICE_UNAVAILABLE` (except `auth.logout`, which succeeds locally so the renderer can clear its in-memory session, and `health.list`, which synthesises an honest all-`unavailable` list). Design-preview mode (`VITE_DESIGN_PREVIEW=1`) does **not** spawn the engine and returns stub/empty results with a banner — **UI only** by design. Engine stderr is drained to `<userData>/logs/engine.log` (Phase D OBS-1 fix).
- **Renderer (`src/renderer/`, React + Vite):** hash routing (`src/renderer/lib/router.ts`, 50 lines; no router dependency). `App.tsx` (284 lines) gates on session: pre-shell routes `/login`, `/mfa`, `/first-admin`, `/recovery`; shell routes under `/app/*` rendered inside `Shell.tsx` (338 lines: sidebar with collapsible nav, topbar, theme selector, account menu; sidebar collapse persisted in localStorage). State: session id held **in memory only** (`src/renderer/lib/api.ts`, 523 lines); localStorage holds only `molecule-theme` and `molecule-nav-collapsed` (README Phase D leak audit: 32/32 checks pass — **Unverified** by this audit, not re-run). Themes: dark/light/system via `src/renderer/lib/theme.ts` + design tokens in `src/renderer/styles/tokens.css`. Shared UI: `src/renderer/components/` — `Table.tsx` (457 lines, sort/filter/search/pagination/selection/column visibility — client-side, over already-fetched rows), `primitives.tsx` (531 lines: buttons, dialogs incl. focus-trapped type-to-confirm, forms), `feedback.tsx`, `Logo.tsx`; shared form/validation helpers in `src/renderer/lib/forms.ts` (445 lines) and `useForm`/`useUnsavedChanges`; toast in `lib/toast.tsx`.
- **Design-preview mode:** `VITE_DESIGN_PREVIEW=1` runs the full UI with stub data and a banner; it is a design tool, not a backend. Any ITSM design work must not mistake preview-mode behaviour for real behaviour.

---

## 5. IPC and preload security boundary

**Implemented and verified** (contract read end-to-end; counts computed in this audit; live engine behaviour probed).

- **Contract file:** `src/shared/ipc.ts` (717 lines). `API_VERSION = "1"`; every request/response carries `apiVersion: "1"` in the `ApiResult<T>` envelope (`{ok: true, data}` / `{ok: false, error: {code, message}}`). `ErrorCode` union includes `PASSWORD_CHANGE_REQUIRED` — defined in the contract and mapped in `Login.tsx`, but **no engine path returns it** (see §9.5). `ServiceState` includes `"not-implemented"` for honestly-unavailable capabilities. `PERMISSIONS` lists the 13 granular permissions (§9).
- **Method counts — corrected.** The handoff's "64 methods" needs precision:
  - Engine (`rust/src/handlers.rs::is_known_method` + `dispatch`): **64 methods including `app.ping`** = 63 business methods + `app.ping`. Counted by this audit from the `matches!` list.
  - Bridge/preload contract (`MoleculeMethod` in `ipc.ts`, mirrored 1:1 in `src/preload/preload.ts`): **65 methods** = the same 63 business methods + `auth.me` + `app.restartEngine`.
  - Differences: `app.ping` is engine-only (used by the bridge as a liveness probe, never exposed to the renderer); `auth.me` and `app.restartEngine` are bridge-only — `auth.me` is **not implemented in the engine** (live-verified: `-32601 Method not found: auth.me`), `app.restartEngine` is implemented in the bridge itself (respawns the sidecar).
  - So "64 methods" is true of the engine **iff** `app.ping` is counted; the renderer-facing surface is 65 names, of which 64 reach the engine and 63 succeed.
- **Preload (`src/preload/preload.ts`, 210 lines):** exposes exactly one object, `window.molecule`, via `contextBridge`; every method is a thin `ipcRenderer.invoke("molecule:invoke", method, params)` wrapper. No Node/Electron internals, no direct DB or secret access, no `remote`. Session ids are passed through as opaque values the renderer holds in memory only; the engine is the sole authority that validates them.
- **Bridge translation layer (verified in `bridge.ts`):** the bridge is not a pure passthrough — it adapts shapes in both directions, and ITSM work must preserve these adapters: `policies.getAuth/setAuth` camelCase↔snake_case normalisation; `settings.get/set` fan-out (bridge splits one `AppSettings` object into per-key `settings.set` engine calls, then re-reads); `sessions.revoke` renames `targetSessionId` → `id`; `aaa.*.addClient` renames `sharedSecret` → `secret`; `audit.verifyChain` maps `firstBadId` → `brokenAt` + human detail; a `NULL_RESULT_METHODS` set normalises bare `{<verb>: true}` engine payloads to `null`. Any new ITSM method that needs shape adaptation belongs in this same switch, not in the renderer.
- **Error handling:** engine errors surface as `ApiResult` failures with user-safe messages (no secrets/tokens/stack traces in messages, per contract); unknown methods and malformed requests are JSON-RPC errors (`-32601` / `-32700` / `-32600` / `-32602`) — live-verified `-32601` for `bogus.method`, `auth.me`, and `users.delete` in this audit.

---

## 6. Rust workspace, crates, and actual status

**Implemented and verified** (Cargo.toml + Cargo.lock + `docs/CRATE_REVIEW.md` read; binary, tests, clippy re-run).

- **Layout:** single binary crate, not a workspace: `rust/Cargo.toml` (`molecule-engine` 0.1.0, edition 2021, `[[bin]] molecule-engine` from `src/main.rs`, `[profile.release] opt-level = 2`). Sources: `src/main.rs` (193 lines: stdio NDJSON loop, signal handling via `libc` `poll(2)`/`signal(2)`, `MOLECULE_DATA_DIR` resolution, JSON-RPC error mapping), `src/engine.rs` (917 lines: `Engine` struct, schema, sessions, auth policy, audit hash chain, DEK loading), `src/handlers.rs` (2,303 lines: dispatch + all method handlers), `src/crypto.rs` (243 lines), `src/error.rs` (118 lines). Tests: `rust/tests/engine_tests.rs` (582 lines, 14 integration tests, each spawning a fresh engine process against a fresh temp data dir over real stdio).
- **Direct dependencies (Cargo.toml; resolved versions from `docs/CRATE_REVIEW.md` / Cargo.lock, user-approved 2026-12-01 02:25 IST):**

| Crate | Required | Resolved | Used for (verified in source) |
|---|---|---|---|
| argon2 | 0.6 | 0.6.0 | Argon2id password + recovery-code hashing (OWASP params m=19 MiB, t=2, p=1) |
| totp-lite | 2.0 | 2.0.1 | TOTP RFC 6238, SHA-1, 6 digits, 30 s, skew ±1 step |
| rusqlite | 0.43 (bundled) | 0.43.0 | SQLite; bundled libsqlite3, no system SQLite needed |
| serde / serde_json | 1.0 | 1.0.229 / 1.0.154 | JSON-RPC + DB-row (de)serialisation |
| keyring | 4.2 | 4.2.0 | OS credential store for the 32-byte DEK only |
| aes-gcm | 0.10 | 0.10.3 | AES-256-GCM for secret values + TOTP secrets at rest |
| rand | 0.10 | 0.10.4 | CSPRNG: tokens, recovery codes, nonces, DEK |
| sha2 | 0.11 | 0.11.3 | SHA-256: session-token hashes, audit hash chain |
| uuid | 1.18 (v4) | 1.29.3 | v4 UUIDs for rows/sessions/instance id |
| chrono | 0.4 (clock) | 0.4.45 | UTC timestamps, lockout/session expiry arithmetic |
| thiserror | 2.0 | 2.0.21 | Typed `EngineError` enum |
| tracing / tracing-subscriber | 0.1 / 0.3 (fmt, env-filter) | 0.1.44 / 0.3.23 | Structured logging to **stderr only** |
| base32 | 0.5 | 0.5.1 | Base32 TOTP secrets |
| zeroize | 1.8 | 1.9.2 | DEK wiped on drop (`Zeroizing<[u8; 32]>`) |
| data-encoding | 2.9 | 2.11.1 | Hex/base64 for hashes, nonces, ciphertext blobs |
| libc | 0.2 | — | `poll(2)` on stdin + `signal(2)` handler only |

- **Evaluated and NOT adopted (per `docs/CRATE_REVIEW.md`, confirmed in Cargo.toml — absent):** `jsonwebtoken` (no distributed verifier; opaque revocable tokens instead), `tokio` (single-threaded blocking stdio loop needs no async runtime), TACACS+/RADIUS protocol crates (none maintained found), `sqlx`/`diesel`, `ring`/`rustls` (no TLS — local stdio transport). No Postgres/Redis/Keycloak/Vault/Temporal/Docker anywhere.
- **Engine status:** builds, tests pass, clippy clean (all re-run by this audit, §13). Binary `rust/target/release/molecule-engine` 8.5 MiB (8,813,808 bytes per `ENGINE_READY.md`; `ls` in this audit: 8.5M). Startup well under the 5 s contract (first `app.ping` answered immediately in this audit's smoke test). Clean shutdown on stdin EOF and SIGTERM/SIGINT, exit 0 (verified in this audit's smoke runs: exit 0 on EOF).
- **Engine data dir:** `MOLECULE_DATA_DIR` env var, else `~/.local/share/molecule`. No `molecule.db` exists under the sandbox home (`~/.local/share/molecule/` does not exist) — the engine has not been run with a persistent data dir in this sandbox; all runs used throwaway temp dirs. **Unverified:** behaviour against a pre-existing production data dir (none exists here).

---

## 7. SQLite status

**Implemented and verified** (schema read in `engine.rs:210–344`; live smoke test created a real DB with correct permissions).

- **File:** single `molecule.db` in the data dir; `PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;` on open; prepared statements only. Permissions verified live by this audit: data dir `0700`, `molecule.db` `0600`, `dek.key` `0600`.
- **Tables (15, all `CREATE TABLE IF NOT EXISTS` in `engine.rs`):** `users`, `roles`, `role_permissions`, `sessions`, `settings`, `audit`, `secrets`, `approvals`, `aaa_policies`, `service_config`, `clients`, `server_groups`, `accounting`, `security_events`, `access_decisions`. Indexes: `idx_sessions_token`, `idx_sessions_user` only.
- **No migrations system.** Schema evolves only by adding `CREATE TABLE IF NOT EXISTS` / new columns in code; there is no version table and no migration runner. **This is a direct ITSM design input:** the ITSM phase needs a migration strategy for its new tables (and for any change to these 15), because the current pattern cannot alter an existing table.
- **No FTS5 table, no outbox table, no ITSM tables.** Confirmed by reading the full schema block — the 15 tables above are exhaustive.
- **Storage notes:** JSON-in-TEXT columns are used for `roles_json`, `recovery_codes_json`, `rules_json`, `members_json`, `details_json`, `config_json`; `service_config` stores TACACS+/RADIUS config as opaque JSON. Secrets are stored encrypted (`value_enc`, `secret_enc`, `mfa_secret_enc`); only hashes are stored for passwords, recovery codes, and session tokens.

---

## 8. IAM / AAA implementation status

**Implemented and verified** (handlers + engine read; live smoke test: first-admin create → 10 recovery codes, login → Admin session; integration tests re-run).

- **Auth:** first-admin-once-only via `auth.setupFirstAdmin` (refused when users exist); no default admin, no hardcoded credentials; Argon2id (m=19 MiB, t=2, p=1); dummy Argon2 verify for unknown usernames (no account-enumeration timing leak; unknown user and wrong password return the same generic `INVALID_CREDENTIALS` — covered by integration test, re-run passing).
- **Lockout:** 5 failed logins → 15 min lockout (`ACCOUNT_LOCKED`), per-account, audited. Defaults (engine.rs): min password length 12, lockout threshold 5, lockout minutes 15, session idle 30 min, session absolute 8 h, MFA-required roles `["Admin", "Approver"]`, recovery codes 10.
- **MFA:** TOTP (RFC 6238, SHA-1, 6 digits, 30 s, ±1 step) + single-use Argon2-hashed recovery codes (10, shown once at creation/regeneration, never again). Login returns `pendingSessionId` (never `""`) when MFA is required; `auth.mfaChallenge` completes the session. **Partially implemented:** roles whose policy requires MFA but who have not enrolled get `mfaSetupRequired: true` in the login response — flagged, not hard-blocked (deliberate Phase C decision; the shell shows an enrollment prompt — Phase D B-D-01 fix). No per-user MFA enroll/reset by an admin; no password-recovery endpoint.
- **Sessions:** opaque 256-bit random tokens; only SHA-256 hash stored; idle 30 min / absolute 8 h (configurable via auth policy); revocation on logout, password change, role change, explicit revoke/revoke-all. Idle expiry verified for real in Phase D (1-min policy, 70 s idle → `SESSION_EXPIRED`); **absolute (8 h) expiry and lockout (15 min) expiry are Unverified** (wall-clock; not testable in-session — recorded as not verified in README, correctly).
- **RBAC — 13 permissions, engine-enforced on every method** (`engine.rs:30–44` + `ipc.ts` `PERMISSIONS`):

| Role | Permissions (count) | Verified in source |
|---|---|---|
| Admin | all 13 | `BUILTIN_ROLES`, engine.rs |
| Network Engineer-Operator | `aaa.intent:read`, `aaa.intent:write`, `aaa.apply:request`, `device:backup:read` (4) | same |
| Read-Only | `aaa.intent:read`, `audit:read`, `device:backup:read` (3) | same |
| Approver | `change:approve`, `aaa.intent:read`, `audit:read`, `device:backup:read` (4) | same |

  Full list: `aaa.intent:read`, `aaa.intent:write`, `aaa.apply:request`, `change:approve`, `device:backup:read`, `audit:read`, `user:admin`, `role:admin`, `secret:reference:read`, `secret:reference:manage`, `session:revoke`, `policy:admin`, `service:admin`. No-self-approval enforced by the engine (approving/rejecting your own request → `PERMISSION_DENIED`); built-in roles cannot be deleted; deleting a role assigned to users is refused; built-in role permissions cannot be changed (description only). Denials are recorded in `access_decisions` + audit.
- **AAA policies:** vendor-neutral intent policies (`aaa.policies.list/create/update`) — rules stored as opaque JSON; **no `aaa.policies.delete` method exists anywhere** (grep across `handlers.rs`, `ipc.ts`, `bridge.ts`, `preload.ts`: 0 hits). No enable/disable flag on policies.
- **Approvals:** `aaa.approvals.list/request/approve/reject`; approve/reject require a reason; self-approval refused. Approvers cannot *request* approvals (`aaa.apply:request` is not an Approver permission) — only Admins and Operators can request.
- **TACACS+/RADIUS:** config + client registry + server groups + health + accounting records only. Client secrets encrypted, returned once at creation/rotation, never in lists. Protocol servers **not implemented** — `health.list` returns `not-implemented` for both, live-verified in this audit's smoke test. EAP/802.1X honestly disabled in the UI (Phase B record). No vendor device adapters exist in this phase (explicitly out of scope).
- **Settings:** engine `settings.get/set` are single key/value; the bridge fans `AppSettings` (`instanceName`, `auditRetentionDays`, `logLevel`) out into per-key calls. `settings.set` refuses `auth_policy` and `instance_id` keys.

---

## 9. Audit, secret store, and other subsystems

### 9.1 Audit — **Implemented and verified**

- Append-only `audit` table with `prev_hash`/`hash`; each row stores `SHA-256(actor|action|resource|timestamp|result|reason|prev_hash)` (engine.rs `audit()` + `verify_audit_chain()`). `audit.verifyChain` does **not** write a row for itself (Phase D OBS-2 fix — verified in `handlers.rs` comment + code). Tamper detection covered by integration test (direct SQLite edit detected, `valid: false` with `firstBadId`) — re-run passing in this audit. No secrets in any audit record. `audit.list` supports actor/action/from/to filters; requires `audit:read`.
- **Gap for ITSM:** audit is a single flat table with no retention enforcement in code (`auditRetentionDays` is a setting, but no purge job was found in source — **Unverified** whether anything enforces it; grep found no purge/cleanup code in `rust/src` or `src/main`). ITSM's much higher event volume makes this a design question, not a bug to fix silently.

### 9.2 Secret store — **Implemented and verified** (fallback path); keyring path **Unverified**

- DEK (32-byte, `Zeroizing`) via `keyring` 4.2 (`molecule` / `data-encryption-key`) where a secret service exists; else 0600 key file `$MOLECULE_DATA_DIR/dek.key`. `SecretStoreState::{Running, DegradedFallback}`; health reports `degraded` with the fallback detail, never `running` while the fallback is in use. Live-verified in this audit: secret-store `degraded`, detail naming the missing libsecret/dbus service, `dek.key` 0600. The keyring path itself could not be exercised here (no secret service in this sandbox; `pkg-config libsecret-1` absent per `CRATE_REVIEW.md`) — it will be used automatically on a host with GNOME Keyring/KWallet, **unverified on such a host**.
- Secret values encrypted AES-256-GCM (random 96-bit nonce per value, nonce prepended). Values never returned except once at creation/rotation; `aaa.secrets.list` is metadata only.

### 9.3 Health — **Implemented and verified**

- `health.list` needs no session; returns 5 entries: engine `running`, database `running`, secret-store `running|degraded`, tacacs-server / radius-server `not-implemented`. Live-verified in smoke test. Engine-down synthesis in the bridge returns honest `unavailable` entries (never fake `running`).

### 9.4 Access decisions & security events — **Implemented** (list-only)

- `aaa.accessDecisions.list`, `aaa.securityEvents.list` — read-only lists populated by the engine (denials → access decisions; lockouts/failed MFA → security events). **No acknowledge/resolve method exists** for security events (no `aaa.securityEvents.acknowledge` in contract or engine) — open item, see §15.

### 9.5 The two NOT-IMPLEMENTED auth states + adjacent hazards

| Item | Status | Evidence in this audit |
|---|---|---|
| `password-change-required` | **Missing** (engine) / **Contract only** (UI mapping exists) | `ErrorCode` includes `PASSWORD_CHANGE_REQUIRED`; `Login.tsx:91,168` maps it; `error.rs:27` defines it; **no handler in `rust/src/handlers.rs` returns it** (grep: no `passwordChangeRequired` / `PASSWORD_CHANGE_REQUIRED` emission in `rust/src`) |
| Secure recovery flow | **Missing** | No engine endpoint; `/recovery` page honestly says "not configured" (README Phase D §3). Recovery codes work as an MFA method at sign-in — that is not a recovery flow |
| A-D1 (sole-admin self-suspend) | **Implemented and verified** (fixed) | `ensure_not_last_active_admin` (`handlers.rs:933`) refuses suspend/disable of the last active Admin with `VALIDATION_FAILED`; called from both `users_set_status` and the status branch of `users_update` |
| A-D1 adjacent hazard: removing the Admin **role** from the last admin via `users.update` | **Missing** (guard) | Verified in source: the `roles` branch of `users_update` (`handlers.rs:887–906`) updates `roles_json` and revokes sessions but never calls `ensure_not_last_active_admin`. An admin can therefore de-admin the last admin and brick the instance by role edit, the exact failure A-D1 fixed for status changes |
| `auth.me` | **Contract only** (bridge/preload/api) / **Missing** (engine) | Live-verified: engine returns JSON-RPC `-32601 Method not found: auth.me` with a valid Admin session. `api.ts:351` treats it as best-effort; `refreshSession()` therefore always returns `false` in real mode. The Overview page additionally fetches `listUsers`/`listSessions` (per handoff) — not re-verified here |
| `users.delete` | **Missing** | Live-verified: `-32601 Method not found: users.delete`. No delete in `ipc.ts`, `bridge.ts`, or `preload.ts` either |
| Per-user MFA enroll/reset (by admin) | **Missing** | No method in contract or engine |
| Security-event acknowledge | **Missing** | No method in contract or engine |
| `aaa.policies.delete` | **Missing** | 0 hits across contract, bridge, preload, engine |
| MFA-required roles hard block | **Planned / decision open** | Flagged via `mfaSetupRequired`, not blocked (deliberate Phase C decision, `ENGINE_READY.md` decision 2; user decision still open) |
| A-D5 engine wedge | **Unverified** | Single observation in Phase D Track A, trigger unknown, never reproduced (README). No code or log in the repo identifies it; cannot be confirmed or refuted from source |
| Proposed-defaults vs blank fields | **Unresolved decision** | Phase D A-D3 fixed forms re-baselining after seeding engine values; the underlying "proposed defaults vs blank" design question is still open per README |
| Packaging tool | **Missing / Planned** | No electron-builder, electron-forge, or electron-packager dependency or config anywhere (`package.json`, `package-lock.json` grepped). `dist/` is a raw build, not an installer |
| PyO3 | **Planned / deferred** | Explicitly deferred pending user approval; SDK is stdio JSON-RPC instead (see §10) |

---

## 10. Python SDK status

**Partially implemented** (read-mostly skeleton; honest about its limits).

- **Layout:** `python-sdk/` — `molecule_sdk/__init__.py`, `client.py` (587 lines, `MoleculeClient`), `types.py` (273 lines, dataclasses), `errors.py` (128 lines), `validation.py` (74 lines); `tests/fake_engine.py` (167 lines), `tests/test_client.py` (22 tests), `tests/test_smoke_real_engine.py` (1 test); `pyproject.toml` (`molecule-sdk` 0.1.0, Python ≥3.12, **zero runtime dependencies — stdlib only**).
- **What it does:** spawns the engine as a subprocess with `MOLECULE_DATA_DIR`, verifies `app.ping` within 5 s, speaks NDJSON JSON-RPC 2.0, shuts down cleanly (stdin EOF → wait → SIGTERM → SIGKILL). ~25 public methods: `ping`, `app_status`, `list_health`, `setup_first_admin`, `login`, `mfa_challenge`, `logout`, `list_users`, `get_user`, `list_sessions`, `get_auth_policy`, `list_aaa_policies`, `validate_intent` (local validation, not an engine call), `request_approval`, `list_approvals`, `list_audit`, `verify_audit_chain`, TACACS+/RADIUS config/client/accounting reads, `list_accounting`. Session ids passed through; engine enforces permissions; SDK performs no permission check of its own and never reads `molecule.db` or the secret store directly.
- **Deliberate omissions (stated in `python-sdk/README.md`):** write methods gated behind `user:admin` / `policy:admin` / `service:admin` (user create/update, role create, TACACS+/RADIUS config writes, secret create/rotate) are **not** exposed; the read surface plus approval-request is the engineer-facing core.
- **Tests:** README claims 23 tests pass (22 + 1 smoke). **Unverified by this audit:** `pytest` is not installed in this sandbox (`/usr/bin/python3: No module named pytest`), so the SDK test suite could not be re-run here. The test files exist and were read; the claim is plausible but not re-verified. (The SDK smoke test requires the real engine binary, which exists.)
- **PyO3:** deferred pending user approval — no PyO3 code, no Rust extension module, no `pyproject.toml` build dependency for it.

---

## 11. Existing UI modules — all screens

**Implemented** (routes + pages read; the visual walkthrough was Phase D's, not re-run by this audit).

Routable pages: **21 shell routes + 4 pre-shell routes = 25**. The spec's 24 screens (UI-01–UI-24) therefore exceed the route count by one — **unresolved discrepancy**: either two spec screens share one route (most likely candidates: MFA challenge `/mfa` vs MFA Management `/app/mfa`, or TACACS+/RADIUS dashboard vs config pairs), or one spec screen has no route. The ITSM architecture track should reconcile UI numbers against this table rather than assume 24 = 25.

| # | Route | Page file | Screen |
|---|---|---|---|
| 1 | `/login` | `Login.tsx` | Login (all 14 auth states attempted in Phase D; 12 pass, 2 not implemented) |
| 2 | `/mfa` | `Mfa.tsx` | MFA challenge (TOTP / recovery code) |
| 3 | `/first-admin` | `FirstAdmin.tsx` | First-admin setup (+ recovery codes, once-only) |
| 4 | `/recovery` | `Recovery.tsx` | Recovery — honestly "not configured" (no engine endpoint) |
| 5 | `/app/overview` | `Overview.tsx` | AAA overview |
| 6 | `/app/users` | `Users.tsx` | Users |
| 7 | `/app/roles` | `Roles.tsx` | Roles & Permissions (matrix of all 10 spec permissions — see note below) |
| 8 | `/app/auth-policies` | `AuthPolicies.tsx` | Authentication Policies |
| 9 | `/app/sessions` | `Sessions.tsx` | Sessions |
| 10 | `/app/mfa` | `MfaManagement.tsx` | MFA Management |
| 11 | `/app/tacacs` | `TacacsDashboard.tsx` | TACACS+ Server (dashboard; protocol server shown not-implemented) |
| 12 | `/app/tacacs-config` | `TacacsConfig.tsx` | TACACS+ Configuration |
| 13 | `/app/radius` | `RadiusDashboard.tsx` | RADIUS Server (dashboard; protocol server shown not-implemented) |
| 14 | `/app/radius-config` | `RadiusConfig.tsx` | RADIUS Configuration |
| 15 | `/app/server-groups` | `ServerGroups.tsx` | Server Groups |
| 16 | `/app/aaa-policies` | `AaaPolicies.tsx` | AAA Policies |
| 17 | `/app/clients` | `DeviceClients.tsx` | Network Device Clients |
| 18 | `/app/accounting` | `Accounting.tsx` | Accounting |
| 19 | `/app/audit` | `AuditLogs.tsx` | Audit Logs (+ chain verification) |
| 20 | `/app/security-events` | `SecurityEvents.tsx` | Security Events (list only — no acknowledge) |
| 21 | `/app/access-decisions` | `AccessDecisions.tsx` | Access Decisions |
| 22 | `/app/secrets` | `Secrets.tsx` | Secret References |
| 23 | `/app/health` | `Health.tsx` | Service Health |
| 24 | `/app/approvals` | `Approvals.tsx` | Approvals |
| 25 | `/app/settings` | `Settings.tsx` | Settings |

Plus shell chrome (`Shell.tsx`: sidebar/topbar) and a `NotFoundPage` for unknown routes (honest "Page not found", never silently renders Overview).

**Note — "all 10 spec permissions" vs 13 engine permissions:** the handoff says the Roles matrix shows "all 10 spec permissions", while the engine enforces 13 (`PERMISSIONS` in `ipc.ts` / `ALL_PERMISSIONS` in `engine.rs`). This audit did not resolve whether the matrix shows 10 of 13 (and which 3 are omitted) or whether "10" counts something else. **Unverified — flag for the ITSM UI track:** count the matrix columns in `Roles.tsx` before reusing that component for ITSM role/permission UI. (The 13-permission list itself is verified in both `ipc.ts` and `engine.rs`.)

**No ITSM UI exists.** No incident/change/problem/request/CMDB/SLA/knowledge screen, route, or component is present anywhere in `src/renderer/`.

---

## 12. Existing event infrastructure — **Missing (confirmed)**

Searched `src/`, `rust/src/`, `python-sdk/`, `README.md`, `docs/CRATE_REVIEW.md`, `docs/phase-c-contract.md`, `rust/ENGINE_READY.md` for: `outbox`, `kafka`, `elasticsearch`, `fts5`, `laya`, `nats`, `rabbitmq`, `eventbus`, `event_bus`, `machine learning`, `embedding`, `neural`.

- **Result: no matches in any project source.** (The only `fts5` hits in the tree are inside `rust/target/release/build/libsqlite3-sys/.../out/bindgen.rs` — generated SQLite bindings, not project code. The only "neural" hits are in unrelated workspace docs outside this repo.)
- **No event outbox table** (schema §7 is exhaustive — 15 tables, none an outbox), **no broker client or dependency**, **no event-emission code** (the engine writes audit rows synchronously in the same SQLite transaction path as the operation; there is no publish/subscribe, no queue, no retry, no dead-letter concept).
- **Closest existing primitives the ITSM event design can build on:** the hash-chained `audit` table (append-only, ordered by `rowid`, verifiable — a usable event *log* shape, but not an outbox: rows are written by the operation itself, with no delivery state, no subscriber cursor, and no at-least-once semantics); `security_events` and `access_decisions` tables (already event-shaped rows, list-only); the bridge's engine-status push (`molecule:engine-status`) as the only existing main→renderer push channel.
- **Implication:** the ITSM "shared event infrastructure (SQLite outbox, optional Kafka)" starts from zero. The audit-table pattern shows the codebase's idiom (SQLite + prepared statements + hash chain), but an outbox must be designed, not assumed to exist.

## 13. Existing search functionality — **Missing (backend); per-page client-side filtering only**

- **No search backend:** no FTS5 table, no search method in the engine (`is_known_method` has no `*.search` / `search.*` entry), no search index, no query language.
- **What does exist:** the shared `Table` component (`src/renderer/components/Table.tsx`) provides per-page client-side search/filter/sort/pagination over rows already fetched from the engine (`SearchField`, `TableFilter`, `searchText` per row). `audit.list` supports server-side filtering by actor/action/from/to — that is a filtered list, not full-text search.
- **Implication:** the ITSM "SQLite FTS5 default, optional Elasticsearch" search starts from zero. Per-page table filtering is reusable UI, not a search backend.

## 14. Existing ML functionality — **Missing (confirmed)**

- No ML code, model, inference call, feature store, training data, or ML dependency exists anywhere in `src/`, `rust/`, or `python-sdk/` (grep for `laya`, `machine learning`, `embedding`, `neural`, model/inference terms: no project-source matches). No model files, no download code, no `Laya` reference.
- **Implication:** "shared ML + Laya decision intelligence" starts from zero and must be designed as a new subsystem, including where models live, how they are loaded offline, and what happens when they are absent (the codebase's honesty rule — §16 — requires an explicit not-available state, not a simulated one).

---

## 15. Dependencies and their actual usage

### 15.1 Node / Electron (package.json — verified by reading; `npm run typecheck` re-run clean)

| Dependency | Version | Actually used for |
|---|---|---|
| react, react-dom | ^18.3.1 | Entire renderer |
| electron | ^37.0.0 (devDep) | Main + preload runtime; `electron .` |
| typescript | ^5.7.2 | `tsc` typecheck + build |
| vite + @vitejs/plugin-react | ^6.0.3 / ^4.3.4 | Renderer build/dev server |
| @types/node, @types/react, @types/react-dom | ^22 / ^18.3 | Types only |

No test runner, no linter, no router, no state, no CSS, no packaging dependency. `node_modules/` is present and `electron` runs. Node in sandbox: v24.22.1.

### 15.2 Rust (Cargo.toml — verified; see §6 for the full table)

17 direct crates, all user-approved 2026-12-01 (02:25 IST). All are actually used (each maps to a named subsystem in §6). No unused direct dependency was found by reading `Cargo.toml` against the sources; `cargo clippy --release --all-targets` is clean (re-run by this audit).

### 15.3 Python (pyproject.toml — verified by reading)

Zero runtime dependencies (stdlib only). `setuptools>=68` build backend. No pytest in the sandbox, so SDK tests could not be re-run (§10).

### 15.4 System / host assumptions (verified where possible)

- Rust toolchain `~/.cargo/bin` (rustc/cargo 1.100.0 per `CRATE_REVIEW.md`/`ENGINE_READY.md`; `cargo` is **not** on the default `PATH` in this sandbox — it lives in `$HOME/.cargo/bin`, which is why the handoff's "just not on PATH" note matters for any future verification command).
- No libsecret/dbus secret service in this sandbox → secret store degraded (live-verified).
- No Docker, Postgres, Redis, Keycloak, Vault, Temporal anywhere in the repo or its dependencies.
- `dist/` build output exists (8.9M) with `dist/engine/molecule-engine` copied in — the last `npm run build` output is present, but this audit did **not** re-run `npm run build` (typecheck was re-run; a full rebuild was out of the "quick" scope and would have rewritten `dist/`).

---

## 16. Existing tests and verification commands

### 16.1 Commands re-run by THIS audit (2026-12-01, sandbox)

| Command | Result |
|---|---|
| `cargo test --release` (in `rust/`, `PATH=$HOME/.cargo/bin:$PATH`) | **Pass.** 5 unit (crypto) + 14 integration (engine_tests) = 19 passed, 0 failed. ~5.6 s total (0.93 s unit, 4.70 s integration) |
| `cargo clippy --release --all-targets` | **Clean** (finished, no warnings reported) |
| `npm run typecheck` | **Exit 0**, clean (renderer + main/preload) |
| Live stdio smoke #1 (throwaway `MOLECULE_DATA_DIR`): `app.ping`, `app.getStatus`, `health.list`, `bogus.method` | **Pass.** ping ok; status `firstAdminRequired: true`, `appVersion 0.1.0`, fresh `instanceId`; health engine/database `running`, secret-store `degraded` (0600 key-file detail), tacacs/radius `not-implemented`; unknown method `-32601`. Exit 0 on stdin EOF. Dir 0700, `molecule.db` 0600, `dek.key` 0600 |
| Live stdio smoke #2 (throwaway dir): `setupFirstAdmin` → login → `auth.me` → `users.delete` | **Pass (as a negative test).** First admin created (10 recovery codes, shown once); login ok as Admin; `auth.me` → `-32601 Method not found`; `users.delete` → `-32601 Method not found`. (Recovery codes from this throwaway run were discarded with the temp dir and are not reproduced here.) |
| `ls docs/screenshots/phase-d/ \| wc -l` | **154 files** — matches the handoff claim |
| `git status / log / branch` | **Fail — not a git repository** (§2) |
| `python3 -m pytest python-sdk/tests/test_client.py` | **Could not run — pytest not installed** in sandbox (§10) |

### 16.2 Tests that exist (read, not re-run by this audit unless noted above)

- **Rust:** 5 unit tests in `src/crypto.rs` (AES-GCM roundtrip + tamper, TOTP ±1-step, recovery-code hash/lookup, Argon2id hash/verify, token-hash stability); 14 integration tests in `tests/engine_tests.rs` (ping/status, first-admin once-only, login/logout revokes, generic unknown-user error, lockout after 5, RBAC operator limits, secrets metadata-only, MFA TOTP + recovery single-use, self-approval refusal, audit chain + tamper, unknown method `-32601`, session revoke + password-change revokes others, TACACS/RADIUS config/health not-implemented). All 19 re-run passing by this audit (§16.1).
- **Python SDK:** 22 tests in `tests/test_client.py` (fake-engine based) + 1 smoke test in `tests/test_smoke_real_engine.py` = 23 claimed passing in README. **Unverified** by this audit (no pytest).
- **Electron/renderer:** no automated test files exist (no `*.test.*`, no test runner in `package.json`). Verification is `tsc` typecheck + `vite build` + Phase D's headless-Electron CDP walkthrough (screenshots as evidence). `cargo fmt --check` is recorded clean in `ENGINE_READY.md` — **not** re-run by this audit.
- **Phase D (per README, not re-run by this audit):** four parallel tracks (navigation/forms/themes; auth/sessions/RBAC; service status/error states/keyboard; leak audit + audit chain + baselines) + fix pass; 12 defects found and fixed (A-D1 severe, A-D2, A-D3, A-D4, B-D-01/02/03, C-D-C1/2/3, OBS-1/2); 154 screenshots; per-item results §29 items 1–10 (navigation/forms/auth/RBAC/sessions/service-status/error-states/keyboard/themes/no-leaks). **Unverified by this audit:** the UI walkthrough itself, keyboard/screen-reader checks, and the 32/32 leak checks were not re-executed here; the README record and the screenshots' existence/count were verified, and the A-D1 engine fix was verified in source.

---

## 17. Reusable code for the ITSM continuation

These are the parts the ITSM tracks should build on rather than reinvent (all read in source):

| Reusable piece | Location | Why it matters for ITSM |
|---|---|---|
| Versioned IPC contract pattern (`apiVersion: "1"`, `ApiResult<T>`, additive-only extension) | `src/shared/ipc.ts` | New ITSM methods must follow it; v1 must not break |
| Engine dispatch + `is_known_method` + JSON-RPC error mapping | `rust/src/handlers.rs`, `rust/src/main.rs` | New methods plug in here; unknown-method `-32601` behaviour is the honesty mechanism for unimplemented ITSM operations |
| Session/permission enforcement helpers (`require_session`, `require_any`) | `rust/src/engine.rs`, `handlers.rs` | Every ITSM method must be permission-gated the same way; ITSM will need new permissions (decide names early — the 13 existing names are the pattern) |
| Hash-chained append-only audit + `verifyChain` | `rust/src/engine.rs`, `handlers.rs` | The ITSM event/audit story should extend this, not build a second audit log |
| AES-256-GCM secret handling + DEK loading (keyring → 0600 fallback) | `rust/src/crypto.rs`, `engine.rs` | ITSM external-adapter credentials must go through this, never plaintext in SQLite |
| Bridge adapters (shape normalisation, fan-out, null normalisation) | `src/main/bridge.ts` | ITSM methods needing shape adaptation belong here |
| Preload boundary (single `window.molecule`, no Node in renderer) | `src/preload/preload.ts`, `src/main/main.ts` | ITSM UI must not widen this boundary |
| Shared `Table` (client-side search/filter/sort/pagination), `primitives` (dialogs, type-to-confirm), `forms.ts`, `useForm`/`useUnsavedChanges`, toast | `src/renderer/components/`, `src/renderer/lib/` | ITSM list/detail screens should reuse these, not build new table/dialog primitives |
| Design tokens + dark/light/system themes | `src/renderer/styles/tokens.css`, `lib/theme.ts` | ITSM screens must match both themes |
| `health.list` pattern + `not-implemented` / `degraded` states | `handlers.rs`, `bridge.ts`, `Health.tsx` | ITSM adapters/services must report honestly the same way (never fake `running`) |
| Python SDK client pattern (stdio JSON-RPC, session passthrough, no local permission checks) | `python-sdk/molecule_sdk/` | ITSM Python surface (if any) should follow it; note its read-mostly scope decision |
| Crate-review discipline (probe crate, licence check, smallest justified set, user approval before adoption) | `docs/CRATE_REVIEW.md` | Any new ITSM dependency (Kafka client, Elasticsearch client, ML runtime) must go through this — and needs user approval first (see §19) |

---

## 18. Technical debt

1. **No version control** (§2) — the largest debt item; blocks attribution, review, and rollback.
2. **No migration system** (§7) — schema is `CREATE TABLE IF NOT EXISTS` only; altering a table has no path.
3. **`auth.me` is a contract lie in one direction** (§5, §9.5): the renderer exposes it, the bridge forwards it, the engine rejects it with `-32601`, and `api.ts` silently treats the failure as best-effort. Session refresh therefore never works in real mode. Fix is small (implement the engine method) but must be an explicit decision, since the renderer currently tolerates its absence.
4. **Bridge/engine shape drift is handled by ad-hoc adapters** (§5): camelCase/snake_case tolerance, per-key settings fan-out, `targetSessionId`→`id`, `sharedSecret`→`secret`. It works, but each new method risks a new silent mismatch; the contract doc and the bridge switch must be kept in lockstep (there is no test that enumerates the contract against the engine — the closest is the SDK's fake engine).
5. **No automated renderer tests** (§16.2) — UI correctness rests on typecheck + manual/headless walkthroughs.
6. **Audit retention setting with no enforcement found** (§9.1) — `auditRetentionDays` exists as a setting; no purge code was found. Either it is enforced somewhere this audit missed (flag it) or it is a setting that does nothing.
7. **Session ids in renderer memory + `refreshSession` broken** (§9.5) — combined, the shell cannot refresh roles/permissions without a re-login; Overview's extra `listUsers`/`listSessions` fetches (per handoff) look like a workaround for this.
8. **Roles matrix count question** (§11 note) — "10 spec permissions" (handoff) vs 13 engine permissions; unresolved.
9. **Route/screen count question** (§11) — 25 routable pages vs 24 spec screens; unresolved.
10. **A-D5 engine wedge** (§9.5) — one unreproduced observation, no diagnostic artefact in the repo.
11. **`dist/` and `rust/target/` are the only build artefacts; no packaging, no installer, no update mechanism** (§9.5, §15.4).
12. **Python SDK test suite cannot run in this sandbox** (no pytest) — CI (which does not exist) would have caught this; the SDK's "23 tests pass" claim is currently only verifiable where pytest exists.

---

## 19. Missing functionality (relative to the ITSM continuation, not to AAA)

Everything in this section is **Missing** (confirmed by source search, §12–§14, plus the gaps in §9.5). It is a starting-point inventory, not a criticism of Phases A–D, which did not include ITSM.

- **Native ITSM:** no incidents, changes, problems, service requests, CMDB/CI records, service catalog, SLA policies/timers, knowledge base, approvals/CAB beyond the AAA `approvals` table (which is a generic approval workflow, not a change-approval/CAB workflow — reusing it for CAB needs a design decision), no ITSM tables, routes, or screens.
- **External ITSM adapters:** no ServiceNow / BMC Helix / Jira SM / ManageEngine / Ivanti / Freshservice / OpenText SMAX / SolarWinds adapter, no generic REST/OpenAPI adapter, no adapter credential storage design (though the secret store in §9.2 is the obvious home), no outbound HTTP client in the engine or bridge.
- **Shared event infrastructure:** no outbox, no broker, no event schema, no subscriber/consumer, no delivery tracking or retry.
- **Search:** no FTS5, no Elasticsearch client, no search API, no ranking.
- **ML / Laya decision intelligence:** no model, no inference, no feature code, no model lifecycle.
- **AAA-adjacent gaps carried into ITSM (from §9.5):** `auth.me`, `users.delete`, per-user MFA enroll/reset, security-event acknowledge, `aaa.policies.delete`, password-change-required state, secure recovery flow, last-admin role-removal guard, packaging tool, PyO3 decision. Each needs a decision (implement / defer / wont-do) before ITSM UI is built on top of it — several of them (especially `auth.me` and the role-removal guard) are cheap and load-bearing.

---

## 20. Conflicts between the spec and the actual repo

| # | Conflict | Resolution recommended |
|---|---|---|
| C1 | Spec §1 baseline is stale (engine/SQLite/keyring/auth/SDK listed as incomplete) | **Correct §1 from §1 of this audit.** Do not repeat the stale baseline in any of the 38 ITSM docs; cite this audit as the baseline source |
| C2 | Spec §1 (via handoff) says "64 methods"; engine has 64 *including* `app.ping`, bridge exposes 65 names, 63 business methods are shared | State counts precisely (§5): engine 64 incl. `app.ping`; renderer surface 65 names; `auth.me` + `app.restartEngine` bridge-only |
| C3 | Spec says 24 screens (UI-01–UI-24); repo has 25 routable pages | Reconcile UI numbering against §11 before ITSM screen numbering starts; do not renumber AAA screens silently |
| C4 | Handoff says Roles matrix has "all 10 spec permissions"; engine + contract enforce 13 | Count the matrix in `Roles.tsx` and reconcile (10 vs 13) before reusing the matrix for ITSM permissions |
| C5 | Spec's ITSM phase assumes a repository with history ("audit + architecture only until approval — no repo modifications"); the tree has no `.git` at all | Initialise git first (§16 plan item 1); the "no repo modifications" rule needs a baseline commit to be meaningful |
| C6 | Spec §1-era assumption that secret storage is unbuilt; reality is keyring-implemented with degraded fallback in sandbox | ITSM adapter-credential design must assume the **degraded** path on hosts without a secret service (0600 key file), not the keyring path, unless the target host is confirmed to run one |
| C7 | `ENGINE_READY.md` says "No Electron integration yet" (its "Honest limits" section) | Stale within its own document's lifecycle — Electron integration (Phase C/D) is done. Do not quote that section as current; the README Phase C/D sections supersede it |
| C8 | `docs/CRATE_REVIEW.md` resolved versions (e.g. uuid 1.29.3, serde 1.0.229) vs `Cargo.toml` caret ranges (uuid 1.18, serde 1.0) | Not a real conflict — ranges + `Cargo.lock` pinning — but ITSM docs must cite the **resolved** versions from `Cargo.lock`/`CRATE_REVIEW.md`, not the ranges, when claiming what is installed |
| C9 | The ITSM spec's "audit + architecture only" rule vs the repo's lack of any ITSM code | No conflict in practice — there is nothing ITSM to modify yet. The rule's practical meaning here is: this audit + the 37 architecture docs only; the first code change after approval should still be the git-init commit (§16) |

---

## 21. Recommended continuity plan

Ordered; items 1–3 should happen before any ITSM implementation work, items 4–8 are decisions the user/coordinator must make, and items 9–12 are the ITSM architecture preconditions this audit establishes.

1. **Initialise version control immediately.** `git init` in `~/workspace/molecule/`, commit the exact Phase D tree as the baseline, then tag/branch it (e.g. `phase-d-baseline`). Without this, the ITSM "audit + architecture only" rule cannot be enforced or verified. (Also confirm: the `.gitignore` already exists, so the commit will exclude `node_modules/`, `dist/`, `target/` as intended.)
2. **Record the baseline commit in this audit's successor note** (or amend this doc's §2) so the 38-doc set can cite a commit hash instead of "no commit determinable".
3. **Fix the cheap load-bearing AAA gaps before building ITSM UI on them** (each is small; each is a decision, not a large build): implement `auth.me` in the engine (or remove it from the contract — pick one, do not leave the `-32601` + silent best-effort); add the last-admin guard to the `roles` branch of `users.update` (the A-D1 adjacent hazard); decide `users.delete` (implement with a last-admin guard, or explicitly wont-do); decide `aaa.policies.delete` and security-event acknowledge.
4. **Decide the two NOT-IMPLEMENTED auth states** (password-change-required; secure recovery flow) — implement, or explicitly defer with the honest UI copy kept. ITSM's approval/CAB and admin flows will otherwise inherit an auth model with two dead states.
5. **Decide MFA-required hard block vs flag** (Phase C decision 2, still open) — ITSM's Approver/CAB flows need to know whether an Approver without MFA can approve.
6. **Decide packaging** (tool still unchosen) — the ITSM phase will otherwise design a distribution story for an app with no installer. At minimum, record the decision as "unchosen, out of scope for ITSM architecture" so the docs do not assume one.
7. **Decide PyO3** (deferred pending user approval) — the ITSM Python story (SDK surface for incidents/changes/events) depends on whether the SDK stays stdio-JSON-RPC-only.
8. **Decide the migration strategy** (§7) before the first ITSM table is added — the current `CREATE TABLE IF NOT EXISTS` pattern cannot alter tables; ITSM needs either a version table + migrations or an explicit "wipe-and-recreate in dev, migrate in prod" rule.
9. **Treat the ITSM foundations as greenfield, with AAA as the platform** (§12–§14): outbox, search (FTS5), and ML/Laya are all **Missing** — design them as new subsystems on top of the verified AAA core (SQLite idiom, hash-chained audit, AES-256-GCM secret store, `not-implemented`/`degraded` honesty states, versioned IPC). Do not assume any of them partially exists.
10. **Preserve the honesty invariants in every ITSM design:** no simulated protocol/service behaviour; unsupported operations labelled and their buttons disabled; `not-implemented`/`degraded`/`not-configured` states reported, never faked as `running`; no fake data, no demo users, no hardcoded credentials; the renderer never touches the DB or secrets directly; every ITSM method permission-gated in the engine, not just hidden in the UI.
11. **Reconcile the two count questions** (24 vs 25 screens; 10 vs 13 permissions) in the ITSM architecture docs before numbering new screens/permissions — cite §11 of this audit as the open question.
12. **Verification discipline for ITSM (carried over from Phases C/D):** every new engine method gets an integration test over real stdio (the `tests/engine_tests.rs` pattern); every new dependency goes through the crate-review process with user approval (`docs/CRATE_REVIEW.md` pattern — this explicitly covers any Kafka/Elasticsearch/ML client); `cargo test --release`, clippy, `cargo fmt --check`, and `npm run typecheck` stay green; no claim of "verified" without a named command and its output. Note the sandbox gaps this audit hit: `cargo` is not on default `PATH` (`$HOME/.cargo/bin`), and `pytest` is not installed — the ITSM verification commands must state their full paths/prerequisites.

---

## 22. Assumptions, unresolved decisions, and what this audit did not do

**Assumptions (stated, with basis):**
- A1. The 154 phase-d screenshots are evidence of the Phase D walkthrough having happened; this audit counted the files and read the README record but did not view them or re-run the walkthrough. Basis: file count matches the handoff; README per-item results are internally consistent with the source (e.g. the A-D1 fix is in `handlers.rs`).
- A2. The keyring path works on a host with a secret service. Basis: `keyring` 4.2 is a maintained crate and the code path exists; it could not be exercised here.
- A3. `cargo fmt --check` is clean (per `ENGINE_READY.md`) — not re-run by this audit.
- A4. The Python SDK's "23 tests pass" claim is taken from README; not re-run (no pytest in sandbox).

**Unresolved decisions (for the user/coordinator — not decided by this audit):**
- U1. Packaging tool (unchosen).
- U2. PyO3 vs stdio-only Python SDK.
- U3. MFA-required roles: hard block vs flag.
- U4. `auth.me`: implement in engine vs remove from contract.
- U5. `users.delete`: implement vs wont-do.
- U6. Password-change-required + secure recovery flow: implement vs defer.
- U7. Proposed-defaults vs blank fields (policy/config forms).
- U8. 24 vs 25 screens; 10 vs 13 permissions (count reconciliation).
- U9. Migration strategy for ITSM tables.
- U10. A-D5 engine wedge: no action possible until/unless it reproduces; keep as a known open item.

**What this audit did not do (per its rules):** it did not modify any source, config, `package.json`, `Cargo.toml`, migration, or database; it did not install or download anything; it did not re-run the Phase D UI walkthrough, the Python SDK test suite, `npm run build`, or `cargo fmt --check`; it did not view the 154 screenshots; it did not run the Electron app (no display interaction in this track); it did not test on the user's Fedora host (unreachable from here) or with a real secret service, real device, or real ITSM system. Anything marked **Unverified** above is unverified for one of these stated reasons, not because it is believed false.

---

## Appendix A — Index of the 38 planned `docs/itsm/` documents

**Status note:** this audit is document **01** of the 38. The other 37 are being written by parallel tracks. **The exact spec §21 titles for all 38 were not included in this track's handoff, and no §21 text exists in this repo** (searched `~/workspace/molecule` for "§21" — no hits), so this audit cannot certify that any filename below is the §21 name — filenames are recorded as observed on disk. At the time this audit was finished (2026-12-01 ~03:20 IST), **21 of the 38 files existed** in `docs/itsm/` (this audit + 20 parallel-track files, all timestamped 2026-11-30 21:48–21:51 UTC, i.e. written concurrently with this audit). They are listed exactly as found; the remaining 17 slots are not yet present on disk and are described only by the workstreams named in the commissioning brief. The coordinator should reconcile this list against spec §21 before treating it as final — in particular, no Jira SM / ManageEngine / OpenText SMAX / SolarWinds adapter dossier, no Kafka doc, no FTS5/Elasticsearch search doc, and no final architecture/implementation-plan approval doc were present yet, although the brief names them.

| # | Document (filename as observed on disk) | Status at audit finish |
|---|---|---|
| 01 | `MOLECULE_CONTINUITY_AND_REPOSITORY_AUDIT.md` — **this document** | **Done (this audit)** |
| 02 | `MOLECULE_ITSM_ARCHITECTURE.md` | Present (parallel track, 2026-11-30 21:48 UTC) — not reviewed by this audit |
| 03 | `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` | Present (parallel track) — not reviewed by this audit |
| 04 | `MOLECULE_ITSM_EVENT_CATALOGUE.md` | Present (parallel track) — not reviewed by this audit |
| 05 | `MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md` | Present (parallel track) — not reviewed by this audit |
| 06 | `MOLECULE_ITSM_SECURITY_AND_THREAT_MODEL.md` | Present (parallel track) — not reviewed by this audit |
| 07 | `MOLECULE_ITSM_UI_UX_SPECIFICATION.md` | Present (parallel track) — not reviewed by this audit |
| 08 | `MOLECULE_ITSM_SERVICENOW_API_DOSSIER.md` | Present (parallel track) — not reviewed by this audit |
| 09 | `MOLECULE_ITSM_BMC_HELIX_API_DOSSIER.md` | Present (parallel track) — not reviewed by this audit |
| 10 | `MOLECULE_ITSM_IVANTI_API_DOSSIER.md` | Present (parallel track) — not reviewed by this audit |
| 11 | `MOLECULE_ITSM_FRESHSERVICE_API_DOSSIER.md` | Present (parallel track) — not reviewed by this audit |
| 12 | `MOLECULE_ITSM_CANONICAL_NORMALIZATION.md` | Present (parallel track) — not reviewed by this audit |
| 13 | `MOLECULE_ITSM_SYNCHRONIZATION_ENGINE.md` | Present (parallel track) — not reviewed by this audit |
| 14 | `MOLECULE_ITSM_IMPLEMENTATION_ROADMAP.md` | Present (parallel track) — not reviewed by this audit |
| 15 | `MOLECULE_ITSM_OPEN_DECISIONS.md` | Present (parallel track) — not reviewed by this audit |
| 16 | `MOLECULE_ITSM_TEST_STRATEGY.md` | Present (parallel track) — not reviewed by this audit |
| 17 | `MOLECULE_INTELLIGENCE_ARCHITECTURE.md` | Present (parallel track) — not reviewed by this audit |
| 18 | `MOLECULE_DECISION_INTELLIGENCE_CONTRACTS.md` | Present (parallel track) — not reviewed by this audit |
| 19 | `MOLECULE_DECISION_INTELLIGENCE_SECURITY.md` | Present (parallel track) — not reviewed by this audit |
| 20 | `MOLECULE_LAYA_COMPATIBILITY_AND_INTEGRATION_DOSSIER.md` | Present (parallel track) — not reviewed by this audit |
| 21 | `MOLECULE_ML_MODEL_GOVERNANCE.md` | Present (parallel track) — not reviewed by this audit |
| 22–38 | **17 slots not yet present on disk at audit finish.** Expected per the commissioning brief (filenames per §21, to be confirmed): remaining adapter dossiers (Jira Service Management, ManageEngine, OpenText SMAX, SolarWinds, generic REST/OpenAPI), SQLite outbox / optional Kafka event-infrastructure doc(s), SQLite FTS5 / optional Elasticsearch search doc(s), and the final architecture + implementation plan for user approval. | **Not yet present** |

**Baseline documents this audit builds on (outside `docs/itsm/`, already in the repo):** `README.md` (incl. Phase B/C/D verification records), `docs/phase-c-contract.md` (frozen Phase C contract), `docs/CRATE_REVIEW.md` (approved crate list + resolved versions), `rust/ENGINE_READY.md` (engine verification record — note its "No Electron integration yet" section is stale, §20 C7), `src/shared/ipc.ts` (the v1 contract as code).

---

## Appendix B — Verification log (this audit session)

| Check | Command / method | Outcome |
|---|---|---|
| Git status/log/branch | `git -C ~/workspace/molecule status`, `log --oneline -5`, `branch --show-current` | All fail: not a git repository |
| Tree | `find . -maxdepth 3` (excluding node_modules/.git/target/dist) | Structure as §3 |
| Method counts | Python regex counts over `ipc.ts`, `handlers.rs` (`is_known_method` + `dispatch`), `preload.ts` | Engine 64 incl. `app.ping`; bridge/preload 65; diff `auth.me`, `app.restartEngine` (bridge-only), `app.ping` (engine-only) |
| Schema | Read `engine.rs:210–344` | 15 tables, WAL, 0600/0700 (§7) |
| Event/search/ML search | `grep -rni outbox\|kafka\|elasticsearch\|fts5\|laya\|nats\|rabbitmq\|embedding\|neural` over `src rust python-sdk README.md docs` | No project-source matches (§12–§14) |
| `cargo test --release` | `PATH=$HOME/.cargo/bin:$PATH cargo test --release` in `rust/` | 5 unit + 14 integration pass |
| `cargo clippy --release --all-targets` | same PATH | Clean |
| `npm run typecheck` | `npm run typecheck` | Exit 0 |
| Smoke #1 | Engine binary vs throwaway `MOLECULE_DATA_DIR`: ping/status/health/unknown method | Pass (§16.1) |
| Smoke #2 | Same binary: setupFirstAdmin → login → `auth.me` → `users.delete` | Pass as negative test: both `-32601` (§16.1) |
| Screenshots | `ls docs/screenshots/phase-d/ \| wc -l` | 154 |
| SDK tests | `python3 -m pytest python-sdk/tests/test_client.py` | Could not run: pytest not installed |
| `aaa.policies.delete` / security-event acknowledge | grep across `handlers.rs`, `ipc.ts`, `bridge.ts`, `preload.ts`, pages | 0 hits — missing |
| Last-admin role-removal guard | Read `users_update` roles branch, `handlers.rs:887–906` | No guard call — confirmed missing |
| Packaging tool | grep `electron-builder\|electron-packager\|forge` in `package.json` + `package-lock.json` | 0 hits — missing |

## Coordinator addendum — final Step 0/Step 1 state (2026-12-01, after all tracks completed)

Appendix A above was written when only 21 of the 38 documents existed. Final verification by the coordinator (2026-12-01): **all 38 documents from spec §21 are present** in `docs/itsm/` (16,033 lines total, smallest document 223 lines), including the API research matrix (`MOLECULE_ITSM_API_RESEARCH_MATRIX.md`), which was written after this audit. Two corrections were applied after the parallel tracks landed and are reflected in the final set: (1) `MOLECULE_ITSM_OPEN_DECISIONS.md` was rewritten to cover spec §22 verbatim (S-01–S-20, recommended defaults, none decided; the previous D-01–D-22 list is preserved as an appendix); (2) `MOLECULE_ITSM_EVENT_CATALOGUE.md` was corrected to full §10.3 conformance (all 65 events present, §15 conformance table) and `MOLECULE_ITSM_ADAPTER_FRAMEWORK.md` §3 was aligned to the spec §6.2 capability states verbatim. Restriction check: no file outside `docs/itsm/` was modified during Step 0/Step 1 (verified by mtime scan against the phase start); the repository still has no `.git` (see §20 item 1 — git-init plus baseline commit remains the first continuity action before any ITSM code).
