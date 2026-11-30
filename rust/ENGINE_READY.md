# Molecule Rust AAA Engine — ENGINE_READY (Phase C: C0 + C1 + C3-engine)

Date: 2026-12-01. Toolchain: rustc/cargo 1.100.0 stable.
Binary: `rust/target/release/molecule-engine` (8,813,808 bytes, ~8.4 MiB).

The engine builds, all tests pass, clippy is warning-free, `cargo fmt --check`
is clean, and the binary answers `app.ping` over stdio. Electron and Python
SDK agents may now do their final end-to-end verification against the real
engine, per the coordination protocol in `docs/phase-c-contract.md`.

## How to run it

```bash
# Build
cd ~/workspace/molecule/rust
cargo build --release          # binary: target/release/molecule-engine

# Run (Electron spawns it as a sidecar with MOLECULE_DATA_DIR set)
MOLECULE_DATA_DIR=~/.local/share/molecule ./target/release/molecule-engine
# Speak NDJSON JSON-RPC 2.0 on stdin, one request per line:
# {"jsonrpc":"2.0","id":1,"method":"app.ping","params":{}}
# Log level: MOLECULE_LOG=info|warn|error (default info; logs go to stderr only)
```

Startup is well under 5 s (first `app.ping` answered in ~0.00 s in the smoke
test below — process spawn dominates, not engine init). Clean shutdown on
stdin EOF and on SIGTERM/SIGINT (exit code 0, verified).

## Verification results (exact commands, all run in `~/workspace/molecule/rust`)

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --release
# running 11 tests  (unit: src/crypto.rs — AES-GCM roundtrip + tamper detection,
#   TOTP ±1-step window, recovery-code hash/lookup, Argon2id hash/verify,
#   token-hash stability; src/migrations.rs — 6 migration tests, see
#   "Schema migrations" section below)
# test result: ok. 11 passed; 0 failed; finished in 0.72s
# running 14 tests (integration: tests/engine_tests.rs — fresh engine process
#   + fresh temp data dir per test, over real stdio NDJSON)
# test result: ok. 14 passed; 0 failed; finished in 9.54s

cargo clippy --release --all-targets
# Finished `release` profile — no warnings, no errors

cargo fmt --check
# clean (FMT_OK)

cargo build --release
# Finished `release` profile — binary target/release/molecule-engine
```

Integration tests cover: ping/status + first-admin-required flag;
first-admin once-only; login success + logout revokes; wrong-password and
unknown-user returning the SAME generic `INVALID_CREDENTIALS` message;
lockout after 5 failures (correct password then refused with
`ACCOUNT_LOCKED`); RBAC (operator cannot create users or delete built-in
roles; admin cannot delete built-in roles either); MFA TOTP success +
wrong-code refusal + recovery-code single-use (second use refused);
self-approval refused by the engine + a different approver approving;
approval without a reason refused; audit hash-chain verify + tamper
detection (direct SQLite edit detected, `valid: false` with `firstBadId`);
unknown method → JSON-RPC error `-32601`; session revoke + change-password
revoking other sessions; TACACS+/RADIUS config/clients/health (protocol
servers `not-implemented`, secret-store `degraded`, client secret returned
once and never in list); secrets metadata-only (no value in list);
policy enforcement (min password length 16 blocks a short-password create).

## Smoke test (scripted stdio session, `python3 /tmp/smoke.py`)

```text
startup to first ping response: 0.00s -> app.ping ok
getStatus firstAdminRequired: True | backendAvailable: True
setupFirstAdmin ok: True | recoveryCodes: 10
login ok: True | mfaRequired: False | roles: ['Admin']
users.list: [('admin', ['Admin'], 'active')]
audit.list actions: ['auth.login', 'auth.setupFirstAdmin']
audit.verifyChain: {'checked': 2, 'firstBadId': None, 'valid': True}
health: [('engine', 'running'), ('database', 'running'), ('secret-store', 'degraded'),
         ('tacacs-server', 'not-implemented'), ('radius-server', 'not-implemented')]
unknown method -> JSON-RPC error: {'code': -32601, 'message': 'Method not found: bogus.method'}
SIGTERM shutdown: exit code 0 (clean)
```

Stdin-EOF shutdown also verified separately: `app.ping` answered, then
exit code 0 on EOF.

On-disk permissions verified: data dir `0700`, `molecule.db` `0600`,
`dek.key` `0600`.

## What is implemented

- **Transport:** stdio NDJSON JSON-RPC 2.0, `apiVersion: "1"` ApiResult
  envelope on every result; unknown method / malformed request are JSON-RPC
  errors (`-32601` / `-32700` / `-32600` / `-32602`); never a panic.
  All 9 existing v1 methods plus all additive extensions from the contract
  (64 methods total — see `src/handlers.rs::is_known_method`).
- **Storage:** single SQLite file `molecule.db` in `$MOLECULE_DATA_DIR`
  (default `~/.local/share/molecule`), WAL mode, prepared statements only,
  file `0600`, dir `0700`. Tables: users, roles, role_permissions,
  sessions, settings, audit, secrets, approvals, aaa_policies,
  service_config, clients, server_groups, accounting, security_events,
  access_decisions.
- **Auth:** Argon2id m=19 MiB, t=2, p=1; first-admin-once-only, no default
  admin, no hardcoded credentials; dummy Argon2 verify for unknown users;
  lockout 5 failures / 15 min (configurable); TOTP (SHA-1, 6 digits, 30 s,
  ±1 step) + single-use Argon2-hashed recovery codes (10, shown once);
  opaque 256-bit session tokens (only SHA-256 hash stored), idle 30 min /
  absolute 8 h (configurable), revocation on logout / password change /
  role change / explicit revoke. Login returns `pendingSessionId` when MFA
  is required (fixes the Phase A/B MFA gap); `auth.mfaChallenge` takes the
  pending session id. Roles whose policy requires MFA but who have none
  enrolled get `mfaSetupRequired: true` in the login response (flagged, not
  a hard block — a hard block would lock out a first admin created without
  MFA).
- **RBAC:** all 13 contract permissions, engine-enforced on every method;
  built-in roles Admin / Network Engineer-Operator / Read-Only / Approver
  with the contract's separation of duties; no-self-approval enforced by
  the engine (approving or rejecting your own request → `PERMISSION_DENIED`).
  Note: Approvers cannot *request* approvals (`aaa.apply:request` is not an
  Approver permission) — only Admins and Operators can request.
- **Secrets:** AES-256-GCM; DEK via the `keyring` crate where supported,
  else the contract's key-file fallback.
- **Audit:** append-only, SHA-256 hash-chained, verifiable via
  `audit.verifyChain`; no secrets in any record; denials also recorded in
  `access_decisions`; lockouts and failed MFA challenges recorded as
  security events.
- **TACACS+/RADIUS (C3-engine):** config + client registry (secrets
  encrypted, returned once at creation/rotation, never in lists) + server
  groups + health + accounting records ONLY. No protocol server is
  implemented; health reports both protocol servers as `not-implemented`.
- **Logging:** `tracing` to stderr only; logs carry method names, never
  passwords, tokens, codes, or secret values.

## Honest limits / what could NOT be verified here

- **Secret store is `degraded` on this host** (and will be on the user's
  Fedora host unless a Secret Service is running): no libsecret/dbus secret
  service exists in this sandbox (`pkg-config libsecret-1` not found, no
  `secret-tool`), so the DEK lives in a `0600` key file
  (`$MOLECULE_DATA_DIR/dek.key`) and `health.list` reports secret-store as
  `degraded` with that detail — never `running`. The `keyring` crate path is
  implemented and will be used automatically on a host with a secret
  service (e.g. GNOME Keyring / KWallet); that path could not be exercised
  here.
- **No Electron integration yet** (owned by the Electron agent): the engine
  has not been spawned by Electron, copied to `dist/engine/`, or driven
  through the real preload bridge / renderer. `ENGINE_READY.md` existing is
  the agreed gate for that work.
- **No packaged installer, no live-device testing, no TACACS+/RADIUS
  protocol interop** — all out of scope for this phase by design.
- **Session expiry by wall-clock** (idle 30 min / absolute 8 h) is enforced
  in code and unit-covered by the expiry branches, but no test waits 30
  minutes; expiry was verified logically (expired sessions report
  `expired` in `sessions.list`, MFA pending sessions expire).

## Schema migrations (Step 2, Track A — 2026-12-01)

Implemented in `rust/src/migrations.rs`; no new crates. The engine applies
migrations at startup (`Engine::open`, before any RPC is answered) and
records them in a runner-owned `schema_migrations` table
(`version INTEGER PRIMARY KEY, description, checksum, applied_at`).

- **Version numbering:** strictly increasing integers, starting at v1.
  `latest_version()` is the highest version in `MIGRATIONS`. There is no
  downgrade path: an applied migration is never edited or reordered — a
  fix is a new, later migration.
- **How to add a new migration:** append a `Migration { version: N+1,
  description, sql }` to `MIGRATIONS` in `src/migrations.rs`. The SQL runs
  inside one transaction; on failure it rolls back, nothing is recorded
  for that version, and startup aborts with a clear `migration vN …
  failed, rolled back, startup aborted: <sqlite error>` message on
  stderr (exit 1). Fix the cause and restart — the run resumes from the
  failed version. Each migration's SHA-256 checksum is recorded; if the
  code's checksum for an applied version ever differs, startup aborts
  with a checksum-mismatch error instead of silently re-applying.
- **v1 baseline rule:** Phase C created the schema with plain
  `CREATE TABLE IF NOT EXISTS` and no version table. v1 is that exact
  Phase C DDL, moved verbatim into `MIGRATION_V1_SQL`. A database with
  no `schema_migrations` rows but an existing `users` table adopts v1
  without re-running its SQL, so pre-existing databases migrate forward
  with zero data loss. A fresh database runs v1 normally. Verified
  end-to-end through the real binary on a legacy DB built with the old
  DDL (user row + settings intact, `migrations_applied=[1]` on first
  start, `[]` on the second).
- **Tests:** 6 migration unit tests in `src/migrations.rs` (fresh DB to
  latest; legacy Phase C DB adopts v1 with data intact; re-run is a
  no-op and preserves `applied_at`; failing migration aborts cleanly and
  the fixed version then applies; checksum mismatch aborts; out-of-order
  list rejected). Full suite: 11 unit + 14 integration tests pass
  (`cargo test --release`), clippy clean, `cargo fmt --check` clean.

## Decisions needing the user's approval

1. **Crate list** (full list in `docs/CRATE_REVIEW.md`): argon2 0.6.0,
   totp-lite 2.0.1, rusqlite 0.43.0 (bundled), serde 1.0.229,
   serde_json 1.0.154, keyring 4.2.0, aes-gcm 0.10.3, rand 0.10.4,
   sha2 0.11.3, uuid 1.29.3, chrono 0.4.45, thiserror 2.0.21,
   tracing 0.1.44, tracing-subscriber 0.3.23, base32 0.5.1, zeroize 1.9.2,
   data-encoding 2.11.1, libc 0.2. `jsonwebtoken` evaluated and NOT adopted
   (no distributed verifier; opaque revocable tokens instead); `tokio` NOT
   adopted (single-threaded stdio loop needs no async runtime). No
   Postgres/Redis/Keycloak/Vault/Temporal/Docker.
2. **MFA-required roles are flagged, not hard-blocked at login**
   (`mfaSetupRequired: true` in the login response) — see above. If the
   user wants a hard block instead, that is a one-line policy change, but
   it would lock out any Admin/Approver created without MFA.
3. **Built-in roles' permissions cannot be changed** (description only);
   custom roles are fully editable. Deleting a role assigned to users is
   refused.
4. **`health.list` is callable without a session** (status info only, no
   sensitive data) so the shell can show service health pre-login.
