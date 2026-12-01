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

## ITSM Step 2 — native incident management (Track C, 2026-12-01)

Engine-only step (no UI). Implementation in `rust/src/itsm.rs`
(~5,200 lines incl. tests), schema migration v2 in
`rust/src/migrations.rs` (8 new tables: `itsm_incidents`,
`itsm_incident_activities`, `itsm_incident_watchers`,
`itsm_incident_links`, `itsm_incident_attachments`,
`itsm_custom_field_defs`, `itsm_custom_field_values`, `itsm_outbox`),
32 new JSON-RPC methods (64 → 96 total), `apiVersion` stays "1".
Contract: `docs/phase-c-contract.md` ("ITSM Step 2" section);
TypeScript types in `src/shared/ipc.ts`, preload pass-throughs in
`src/preload/preload.ts` (renderer wrappers in
`src/renderer/lib/api.ts` are UI-track work, not done here).

### What was built

- Domain types + state machine per the native domain model §1:
  `new → triaged → in-progress → pending → in-progress → resolved →
  closed`, `cancelled` from any non-terminal state, reopen from
  `resolved` (→ `in-progress`) and from `closed` (→ `new`, per the
  Step 2 commission — differs from the domain model's recommendation
  of spawning a new incident; audited, SLA history preserved in audit
  + activities, never rewritten). Priority derived from the impact ×
  urgency matrix; override only with an audited reason. Approval /
  execution / verification are separate states; execution and
  verification stay `not-applicable` and no Step 2 method advances
  them. Escalation raises priority only, never lifecycle state.
- SQLite persistence (migration v2, single file, FKs, indexes,
  optimistic-concurrency `version` column, `INC-000001` numbering):
  incidents (all field-dictionary fields; SLA data stored only, no
  evaluation engine), activities, watchers, links, attachment
  metadata (remote references only, S-05), custom-field definitions
  + values, outbox. Provenance columns (S-01) on every record from
  the start; external-owned mirrors are refused any write, naming
  the owner system + instance.
- AAA reuse: 4 new permissions (`itsm.incident:read/write`,
  `itsm.custom-fields:manage`, `itsm.record:delete`); Admin 17,
  Operator 6, Read-Only 4, Approver 4 with no ITSM permission in
  Step 2 (D-01: `itsm.change:approve` only, Step 3). Existing DBs
  pick up the new built-in grants automatically at startup.
  `CONFLICT` error code added (additive) for version mismatches.
- Audit reuse: every ITSM mutation writes the existing hash-chained
  audit; no second audit framework.
- Custom-field engine (D-06): text/number/date/enum/boolean,
  Admin-only definitions, versioned (key/type immutable), deprecate
  preserves values, explicit migration report (never rewrites).
- Transactional outbox: domain row + outbox event + audit row in one
  SAVEPOINT (handlers hold `&Engine`, so a `Transaction` guard is
  unavailable — SAVEPOINT is the equivalent mechanism, and the
  atomicity test forces a failure mid-transaction and asserts both
  rows vanish). Versioned envelope per the event architecture doc
  §4; 15 incident event types emitted; local dispatcher
  (`itsm.outbox.dispatch`) marks events dispatched; no Kafka. No
  local consumers are registered in Step 2 — dispatch is an honest
  sweep to an empty consumer set; rows are retained for replay.
  `health.list` gains an `itsm-outbox` entry.

### Verification results (exact commands, all run in `~/workspace/molecule/rust`)

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --release
# running 27 tests (unit: crypto, migrations incl. v2, itsm — state
#   machine, priority matrix, lifecycle walk, permissions per role,
#   optimistic concurrency, outbox atomicity, custom-field engine,
#   links/duplicates/parent-child, escalate/major, comments/watchers/
#   attachments, external-owned mirror, soft delete, outbox dispatch,
#   list filters)
# test result: ok. 27 passed; 0 failed
# running 14 tests (integration: tests/engine_tests.rs — unchanged,
#   all Phase C flows still pass)
# test result: ok. 14 passed; 0 failed

cargo clippy --release --all-targets
# Finished `release` profile — no warnings, no errors

cargo fmt --check
# clean (FMT_OK)

cargo build --release
# Finished `release` profile — binary target/release/molecule-engine
# (9,373,384 bytes, ~8.9 MiB)
```

Stdio smoke test (`python3 /tmp/step2_smoke.py`, fresh temp data
dir): `app.ping` ok; first-admin + login (Admin, 17 permissions);
create `INC-000001` (P2, `executionState: not-applicable`);
assign → triage → in-progress → resolve → close; illegal
`closed → triaged` refused with `VALIDATION_FAILED`; reopen
`closed → new` (`reopenCount: 1`); outbox 7 pending events with
gapless `aggregate_sequence` 1–7; dispatch delivered 7, 0 remaining;
`health.list` shows `itsm-outbox: running`; audit actions include
all `itsm.incident.*`; `audit.verifyChain` valid (10 checked);
custom-field create + set value round-trips; clean exit 0 on stdin
EOF (0.40 s).

Legacy-DB upgrade check (real binary): a database built with the
Phase C v1 DDL only (user row + settings, no `schema_migrations`)
starts cleanly, records migrations `[1, 2]` (`schema_version: 2`),
gains all 8 `itsm_*` tables, and keeps the legacy user + settings
rows intact.

TypeScript: `npm run typecheck` clean; `npm run build` clean
(renderer 358.53 kB; engine copied to `dist/engine/`).

### Defects found and fixed during Step 2

1. `refuse_derived_state_fields` rejected `id`/`number` on every
   call, but those are the lookup keys for update/transition
   methods — 3 tests failed (`CONFLICT` never reached, mirror test
   got `VALIDATION_FAILED` instead of `PERMISSION_DENIED`).
   Fixed: `id`/`number` are refused only at create (engine-assigned);
   update paths keep refusing `approvalState`/`executionState`/
   `verificationState`/`priority`/due dates.
2. `create_custom_field_def` ran numeric min/max parsing before the
   type dispatch, so date bounds (strings) were rejected. Fixed:
   bounds are parsed per type (numbers for `number`, YYYY-MM-DD
   strings for `date`, none for the rest).
3. Transition assignee-clear (`assigneeId: null`) was silently
   ignored. Fixed: `Some(null)` clears on transitions.
4. A giant `json!` literal in `incident_json` exceeded the serde_json
   macro recursion limit. Fixed by building the object incrementally
   with a `Map`.
5. The `health.list` edit broke `cargo fmt` indentation. Fixed with
   `cargo fmt` (no logic change).

### What could NOT be verified

- Absolute session expiry (8 h) and lockout expiry (15 min)
  wall-clock behaviour — unchanged from Phase D (same limitation).
- Live-device / real-network behaviour: none exists in Step 2 by
  design (no adapters, no CMDB, no SLA engine, no Kafka).
- UI: no ITSM screens exist yet — the UI track builds them against
  this contract; renderer wrappers in `src/renderer/lib/api.ts` are
  still to be added by that track.
- Outbox delivery to real consumers: none are registered in Step 2;
  the dispatcher sweep + bookkeeping are verified, fan-out is not.

### Open items / decisions needing the user (new in Step 2)

1. **Approver cannot read incidents in Step 2** (D-01 literal:
   Approver gets `itsm.change:approve` only). If approvers should
   see incidents before Step 3, that needs a decision (the
   permission-matrix note already flags the analogous
   `itsm.change:read`-for-Approver question).
2. **Closed-incident reopen is in place** (`closed → new`,
   `reopenCount++`), per the Step 2 commission — not the domain
   model's recommended "new incident linked to the old one". If the
   user prefers the recommendation, it is a behaviour change to the
   `reopen` method only.
3. **No dead-letter producer in Step 2**: `dead_letter` is a real
   status with a count in `itsm.outbox.status`, but nothing can move
   an event there until consumers exist that can fail (Step 5+).
4. **Built-in role grants seed automatically** on upgrade
   (`INSERT OR IGNORE`, no audit row — auditing every startup would
   grow the chain on every launch). The permission-matrix note left
   this open; automatic seeding was chosen.
5. **Event payloads exclude free-text bodies** (description, comment
   bodies, resolution notes) — a deliberate tightening vs the event
   catalogue's proposed payloads (which list them). Content is
   fetched via an authorized `itsm.incident.get`.
6. **Python SDK**: `python-sdk/` uses a generic `_call(method,
   params)` client with no method enumeration, so no SDK change was
   needed for the 32 new methods.

## ITSM Step 3 — native change management (Tracks A + B, 2026-12-01)

Engine + UI step. Implementation in `rust/src/itsm.rs` (Step 3
section), schema migration v3 in `rust/src/migrations.rs`
(`itsm_changes`, `itsm_change_approvals`, `itsm_change_links`,
`itsm_change_activities`, `itsm_change_attachments`,
`itsm_change_calendar`, `itsm_change_conflicts`,
`itsm_change_execution_log`, `itsm_change_templates`),
36 new JSON-RPC methods (96 → 132 total), `apiVersion` stays "1".
Contract: `docs/phase-c-contract.md` ("ITSM Step 3" section);
TypeScript types in `src/shared/ipc.ts`, preload pass-throughs in
`src/preload/preload.ts`, renderer wrappers in
`src/renderer/lib/api.ts`, UI in `src/renderer/pages/Changes.tsx`,
`ChangeDetail.tsx`, `PendingApprovals.tsx`, `ChangeCalendar.tsx`,
`ChangeTemplates.tsx`. (This section supersedes the Step 2 note
"UI: no ITSM screens exist yet" — the ITSM screens now exist.)

### What was built

- Change lifecycle `draft → pending-approval → approved →
  scheduled → in-execution → executed → verified → closed`;
  `rejected` (approval only), `cancelled` (any non-terminal state,
  reason required), `failed` (never auto-closed/retried).
  Approval, execution, verification are separate fields, each
  advanced only by its own operation. Numbers `CHG-000001`,
  sequential, never reused. Optimistic concurrency (`version`).
- Approval service: inline policies (single / sequential /
  parallel; `quorum` refused), request / decide / revoke / lazy
  expiry, delegation on `decideApproval`, material-field
  revalidation, pre-approved standard templates recorded as a
  `pre-approved-template` instance. SoD R1/R2 (high-risk only)/R3/
  R5/R6 engine-enforced, denials audited with the rule named.
- Execution gate (evaluated at execution time): approval valid,
  window open, conflict re-check passed, dry-run/backup where
  applicable, precheck not failed, executor holds
  `itsm.change:execute`. Execution/verification are interfaces
  recording real reports only — never simulated success.
- Conflicts (overlapping windows on shared CIs, maintenance /
  blackout / freeze overlap, approval deadlines) block scheduling
  and execution unless overridden with a reason; freeze/blackout
  overlap is a hard refusal. Calendar data via
  `itsm.change.listCalendar`.
- Five new permissions (`itsm.change:read/write/approve/execute/
  verify`); Admin holds all 22 permissions, Operator
  read/write/execute/verify (NOT approve), Approver holds
  `itsm.change:approve` AND `itsm.change:read` (companion read —
  needs the user's confirmation), Read-Only reads. Approver does
  NOT get `itsm.incident:read` in Step 3 (matrix OPEN-8, open item).
- UI: Changes list + create form, change detail (all actions),
  Pending Approvals queue, Change Calendar (month/week/day),
  Templates. Incident `awaiting-change` / `fixed-by-change` are
  wired since Step 3 (CHG number required; the change must exist,
  and for `fixed-by-change` must have run); `known-error` stays
  disabled (problems are Step 4).

### Verification results (exact commands, all run in `~/workspace/molecule/rust`)

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --release
# running 32 tests (unit)
# test result: ok. 32 passed; 0 failed
# running 14 tests (integration: tests/engine_tests.rs — unchanged,
#   all Phase C flows still pass)
# test result: ok. 14 passed; 0 failed
# running 23 tests (integration: tests/itsm_change_tests.rs —
#   lifecycle, approvals incl. sequential + delegation, SoD R1/R2/R3,
#   conflicts + freeze hard refusal, execution gate + failure kinds,
#   rollback, templates + pre-approval, cancel revokes approval and
#   sets approvalState 'revoked', attachments listed, incident
#   pending awaiting-change / resolve fixed-by-change with linked
#   change, permission matrix per role)
# test result: ok. 23 passed; 0 failed

cargo clippy --release --all-targets
# Finished `release` profile — no warnings, no errors

cargo fmt --check
# clean (FMT_OK)
```

Renderer: `npm run typecheck` (exit 0), `npm run build`
(exit 0). Stdio smoke test against the real binary (throwaway data
dir): full lifecycle create → approve → schedule → dry-run →
backup → execute → recordExecution → verify (different user) →
close; createFromIncident; Read-Only create refused
(`PERMISSION_DENIED`).

### Defects found and fixed during Step 3 verification

- `itsm.change.listAttachments` did not exist — attachments were
  write-only from the UI. Added (engine + handlers + ipc +
  preload + api + ChangeDetail list) with a test.
- Cancelling an approved change left `approvalState` as `approved`
  while the approval instance was `revoked`. Cancel now sets
  `approvalState` to `revoked` when it revokes the instance
  (consistent with change doc §5.6); draft cancel keeps
  `not-required`.
- ChangeDetail showed engine-created fixed-by-change links as raw
  incident UUIDs. The detail page now resolves them to INC numbers
  via `itsm.incident.get` (stored value unchanged; raw id shown on
  lookup failure).
- The Step 2 engine still refused `awaiting-change` /
  `fixed-by-change` with "no change records exist". Both now accept
  a linked change (`changeId`/`changeNumber`) and record the link
  on the change side; `fixed-by-change` requires an
  executed/verified/closed change, `awaiting-change` requires a
  non-terminal one. UI dialogs wired with a CHG-number field.
- Track A recorded "37 change methods, 133 total" — the dispatch
  implements 35 (96 → 131); with `listAttachments` it is 36
  (96 → 132). Contract and README corrected.
- The phase-c-contract Step 3 section exists (Track B's claim that
  it was missing was wrong); only the method count and the two
  verification notes above were added to it.

### What could NOT be verified

- Absolute session expiry (8 h) and lockout expiry (15 min)
  wall-clock behaviour — unchanged from Phase D (same limitation).
- Live-device / real-network behaviour: none exists in Step 3 by
  design (no adapters, no CMDB, no live execution).
- UI: headless Electron screenshots only (`docs/screenshots/step3/`,
  11 screenshots); no real-display click-through was done.
- Outbox delivery to real consumers: none are registered in Step 3;
  the dispatcher sweep + bookkeeping are verified, fan-out is not.

### Open items / decisions needing the user (new in Step 3)

1. **Approver `itsm.change:read` companion grant** (D-01 literal
   is "approve only") — implemented as a minimal change, needs the
   user's confirmation.
2. **Approver cannot read incidents in Step 3** (matrix OPEN-8) —
   incident links on a change resolve to INC numbers only where the
   reader holds `itsm.incident:read`.
3. **`change:approve` (AAA) vs `itsm.change:approve` are distinct
   permissions** (matrix OPEN-6 recommendation, implemented) —
   needs user confirmation.
4. **High-risk definition** (high/critical vs any change, SoD R2) —
   recorded choice, needs user confirmation; the stricter "any
   change" reading is deliberately not implemented.
5. **Emergency freeze override; retrospective-approval deadline
   default (24 h); ECAB expiry** — unresolved decisions, not
   guessed.
