# Molecule

Molecule is a local-first, offline-capable network orchestrator. An Electron
app (React/TypeScript, restricted preload) talks to a real Rust engine over
stdio JSON-RPC; the engine is the ONLY authority for auth, authz, policy,
accounting and ITSM domain logic, backed by a single local SQLite file.
A supervised Python Relay worker executes read-only jobs against lab devices
over SSH/Netmiko. No cloud service, no external database, no hosted AI and
no broker is required to run it.

> **Status — 2026-12-09: Per-tab GUI redesign (#38–#77) complete and
> live: every tab/subtab redesigned macOS-clean with collapsible panels
> and focus mode, ChatGPT UI/UX-reviewed (AGREE, P0s fixed), promoted
> via GUI Update to `32d71e1`, schema v33, gate cleared, tailErrors
> empty, Admin verified; tab issues closed. Automation Studio Phase 2
> (W1–W12, Gate 5) done; Gate 1
> (#28) approved and closed; vault Phase 1 (#36) integrated (Phase 2
> gated); verification loop (#1 + #22) integrated; Docker self-update
> (#35) GUI promotion **proven live 2026-12-08** (`7b384d2` →
> `d182c25`, final-steady-state ok, gate cleared); new GUI live.
> #37 closed; #35 stays open for drills.** Schema v33 deployed
> (v34 Script #31 in source, awaiting GUI promotion), 479 JSON-RPC methods,
> 439 registered event types, 21 Kafka topics, 564-entry catalogue,
> 60 permissions. Current-state detail: `docs/STATUS.md`.

## Architecture

Five layers; each one is real or honestly labelled not-implemented — nothing
is simulated and presented as real. Full detail:
`docs/itsm/MOLECULE_ITSM_ARCHITECTURE.md`; an interactive diagram is in
the Molecule Architecture page (artifact `molecule-architecture`).

1. **Clients** — Electron desktop app (React/TS, restricted preload,
   sessions held in memory only) and Docker web serving (same frontend,
   JSON-RPC proxied to the engine, loopback-only on port 8080).
2. **Rust engine** (`rust/`) — the sole authority for AAA (Argon2id, TOTP,
   sessions, RBAC, hash-chained audit, AES-256-GCM secrets), ITSM
   (incidents, changes with SoD + execution gate, problems, requests,
   catalog, CMDB, SLA, knowledge, approvals), the in-engine workflow
   engine (Step 14: `system:workflow` + NEVER list, delegated
   authorization fail-closed), shared events (versioned envelope,
   transactional outbox + DLQ, in-engine ECA rules), FTS5 search, and
   the Relay supervisor. stdio JSON-RPC 2.0 (NDJSON), `apiVersion: "1"`.
   Schema migrations through v33 deployed (inventory v31, SLA v32, approvals v33;
   v34 Script in source), applied in place on startup.
   Also in-engine: Automation Studio (catalogue v6), inventory (#30), Scripts (#31,
   sandboxed propose-only Python analysis), lightweight vault
   module (Phase 1), checks + verification loop.
3. **Persistence** — one SQLite file: domain tables, outbox, hash-chained
   audit log, FTS5 index, SHA-256 evidence store. No Postgres/Redis/
   Keycloak/Vault/Temporal/Docker as mandatory dependencies.
4. **Relay worker** (`relay/`, Python: Nornir/Netmiko/TextFSM, hash-locked
   pins) — supervised by the engine; LAB-ONLY device execution. Jobs:
   `inventory.collect`, `config.fetch`, `config.backup`, `precheck.run`,
   `verify.run` (TextFSM templates; IOS-XE + EOS + FortiOS experimental).
   No Relay restore capability yet — rollback execution refuses honestly. AWX + Ansible remains the
   designated production device-access layer; no parallel production
   Nornir engine.
5. **Optional side integrations** — Kafka transport (operator-managed
   broker only; producer NOT built, no broker bundled ever),
   Elasticsearch provider (Model B, gated), 7 platform ITSM adapters
   (polling-only; SMAX gated, no live tenant tested), Laya suggestions
   (prototype/evaluation only, no live inference).

Design rules: local-first/offline; dry-run default; backup before apply;
diff + review; lockout-risk detection; REAL or NOT-IMPLEMENTED, never
simulated.

## How to run

```bash
npm install && npm run build && npm start
```

Docker (web): first create the four external volumes once
(adoption normally creates/seeds them; see the
`docker-compose.web.yml` header for the exact `docker volume
create` commands), then
`docker compose -f docker-compose.web.yml up --build` →
http://localhost:8080 (loopback-only, named volume `molecule-data`).
First run is first-admin setup; login supports MFA (TOTP + recovery codes).

## How to verify

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --release          # engine (run in rust/)
cargo clippy --release --all-targets
npm run build                 # frontend + typecheck
pytest relay/tests/           # Relay worker (venv)
```

Verify the exact artifact before claiming anything complete: fresh extract,
cold build, real entry point (never a test double), real startup handshake
vs the supervisor timeout.

## Honest limits

- TACACS+/RADIUS are config/registry only — the protocol servers are
  honestly not-implemented.
- Kafka producer not built; with a broker configured but no client crate,
  status is honestly `not-configured` / `configured-no-client`.
- Laya is a prototype for evaluation; no live inference. Elasticsearch is
  `not-configured` (Model B gated).
- No live-device execution outside the Relay lab worker; execution /
  verification in ITSM record real reports only, never simulated success.
- Docker self-update (#35): GUI promotion proven live 2026-12-08
  (latest promotion `32d71e1`, schema v33, Admin verified). Still owed: rollback drill, fake-listener verify,
  bundle passphrase into temporary vault. Gap: update log pane
  (23 lines live) does not persist after refresh/sign-in. Linux-only;
  Windows transport is contract/documentation only, never run.
- Per-tab redesign #38–#77 live in `32d71e1`; collapsible nav/panels,
  focus mode, honest unknown/stale states verified live.
- Vault Phase 2 gated: no real credentials until target-host runbook
  + restore drill pass.
- EOS live test re-run 2026-12-03: 14/14 PASS (arista_eos connect +
  config.fetch/backup with real evidence). `inventory.collect` still
  closes COMMAND_REJECTED — Drones has no `show inventory` yet; the
  user chose Drones implements it (both flavours), implementation
  commissioned 2026-12-03 — see issue #11.

## Open items — living register

Update this section when an item is decided, built, or verified. Detail
lives in the referenced doc; this table is the index, not the decision.

| ID | Item | Status | Detail / reference | Issue |
|----|------|--------|--------------------|-------|
| Verify loop | `verify.run` + pre/post | Integrated, not closed | Parent 610/0, v30. Owed: Relay restore, live FortiOS post-check. | [#1](https://github.com/singhdeepaks2293/molecule/issues/1) [#22](https://github.com/singhdeepaks2293/molecule/issues/22) |
| OPEN-C-1–C-8 | Checks design §15 | Undecided | Do not guess. `docs/itsm/MOLECULE_ITSM_STEP17_CHECKS_DESIGN.md` §15 | [#2](https://github.com/singhdeepaks2293/molecule/issues/2) |
| OPEN-D22-1–5, R-13-1–R-13-5 | Packaging | Open | electron-builder recommended; D22-1 bridge `resourcesPath` fix still open. `docs/itsm/MOLECULE_ITSM_STEP15_PACKAGING.md` | [#3](https://github.com/singhdeepaks2293/molecule/issues/3) |
| OPEN-14-1–6 | Workflow engine | Open | `docs/itsm/MOLECULE_ITSM_STEP14_WORKFLOW.md` | [#4](https://github.com/singhdeepaks2293/molecule/issues/4) |
| OPEN-9-1 | Live Laya | Gated | Production wiring needs a second approval. | [#5](https://github.com/singhdeepaks2293/molecule/issues/5) |
| OPEN-11-1 | Live Elasticsearch | Gated | Model B gated on licence sign-off + OpenSearch evaluation. | [#6](https://github.com/singhdeepaks2293/molecule/issues/6) |
| Kafka | Producer | Not built | rdkafka 0.39.0 conditional approval only; no broker bundled ever. `docs/itsm/MOLECULE_ITSM_KAFKA_EVALUATION.md` | [#7](https://github.com/singhdeepaks2293/molecule/issues/7) |
| Step 15-C | W3/W4/W5, A1 intent, A4, R1/R3/R4/R6/R7, P4 | Docs only | Relay/pipeline/device-model/evidence/threat-model/dependency-review/packaging follow-ups. | [#8](https://github.com/singhdeepaks2293/molecule/issues/8) |
| Step 16 gaps | compareBaseline UI, evidence-delete event, job status, node capabilities | Open | No UI trigger for `compareBaseline`; evidence delete emits no event; job status `closed` for both outcomes; node capabilities always `[]`. | [#9](https://github.com/singhdeepaks2293/molecule/issues/9) |
| Unverified legs | Linux SSH host, lab IOS-XE, Docker image, DB upgrades v16→v19, live Kafka, live-tenant adapters | Unverified | Live verification still owed on a real host. | [#10](https://github.com/singhdeepaks2293/molecule/issues/10) |
| EOS re-test | Molecule EOS live test | Decision: Drones implements it | User chose option 2 (2026-12-03): Drones implements `show inventory` in both flavours; implementation commissioned in the Drones tree. Re-test 14/14 PASS for connect + config jobs; `inventory.collect` still COMMAND_REJECTED until the command lands. | [#11](https://github.com/singhdeepaks2293/molecule/issues/11) |
| FortiGate | Drones FortiGate target | In progress | Third Drones flavour being built; Molecule-side live test to follow once ready. | [#12](https://github.com/singhdeepaks2293/molecule/issues/12) |

| Studio | Phase 2 W1–W12 + UI rebuild | Done; live; acceptance pending | Gate 5 pass (591/0); Gate 1 #28 closed; per-tab redesign live in 32d71e1. | [#26](https://github.com/singhdeepaks2293/molecule/issues/26) |
| Vault | Phase 1 | Integrated; Phase 2 gated | 541/0, v29, 28 methods. Runbook + restore drill gate Phase 2. | [#36](https://github.com/singhdeepaks2293/molecule/issues/36) |
| Self-update | Docker adapter | Promotion proven; drills owed | GUI promotions proven live, latest 32d71e1 schema v33; rollback drill/fake-listener/passphrase owed; log pane persistence gap. #37 closed. | [#35](https://github.com/singhdeepaks2293/molecule/issues/35) |
| Post-Studio | #30–#34 | Plans drafted / spec signed | #30/#31/#32/#34 plans; #33 CMDB v0.10 gated. Reviewer rounds in order. | [#30](https://github.com/singhdeepaks2293/molecule/issues/30) |

### Recently resolved (2026-12-03)

- Credential rotation — explicit `relay.device.rotateCredential`, atomic
  switchover, jobs pin their credential (`9a0ce92`, schema v20).
- Evidence-id duplication — unique evidence references per target
  (`1a15828`).
- `compareBaseline` eligibility — failed/incomplete inventory no longer
  qualifies (`6a254e9`).

---

## Build history (per-step record, kept as written)

# Molecule

Molecule is a lightweight, local-first, Electron-based network orchestrator.
This repository is the Phase C build: **Electron integration with the real
Rust AAA engine** — first-admin setup, login + MFA, and all 24 AAA
management screens wired to the engine over stdio JSON-RPC.

> **Status: Phase C (Electron integration, C2 + C3-UI-side).** The Rust AAA
> engine (`rust/`, built by the engine agent — see
> `rust/ENGINE_READY.md`) is spawned as a sidecar by the Electron main
> process and is the authority for auth, authz, policy, and accounting.
> The UI shows real users, sessions, audit records, and service health.
> Nothing here fakes a login, a session, a user, an audit event, or a
> TACACS+/RADIUS service. Where the engine reports a capability as
> not-implemented (TACACS+/RADIUS protocol servers), the UI shows it
> disabled with an explanation — never as running, never simulated.

## What Phase C changed (over Phase B)

- **Real bridge (`src/main/bridge.ts`)** — the stub is replaced by a
  JSON-RPC 2.0 client over the engine's stdio (NDJSON, one
  request/response per line, `apiVersion: "1"` envelope). Electron
  spawns `molecule-engine` on app ready (`MOLECULE_DATA_DIR` =
  `app.getPath('userData')`, overridable by env), health-checks it via
  `app.ping` with a 5 s startup budget, stops it cleanly on quit
  (stdin EOF, then SIGTERM), and on unexpected exit retries once, then
  reports honest `AUTH_SERVICE_UNAVAILABLE` with a "Restart engine"
  offer in the UI. Requests time out after 15 s; pending calls are
  matched by id; non-JSON stdout lines are ignored; JSON-RPC errors
  map to `ApiResult` failures. Binary resolution:
  `MOLECULE_ENGINE_PATH` env override → `dist/engine/molecule-engine`
  (production, copied there by `scripts/copy-engine.mjs` during
  `npm run build`) → `rust/target/release/molecule-engine` (dev).
- **IPC contracts (`src/shared/ipc.ts`, additive)** — all v1 method
  names/shapes intact; added the full contract method list (~70
  methods) and types for users CRUD, roles, sessions revoke, audit
  filters + chain verification, auth policies, AAA policies, approvals,
  TACACS+/RADIUS config/clients/groups/accounting, accounting, access
  decisions, security events, secrets metadata, and settings. The
  preload (`src/preload/preload.ts`) and renderer API
  (`src/renderer/lib/api.ts`) expose every method. Sessions are held in
  memory only (never localStorage); the session id is injected
  automatically; any `SESSION_EXPIRED` answer signs the user out.
- **MFA handoff fixed (Phase A/B gap closed)** — login returns
  `pendingSessionId` when MFA is required; `MfaPage` uses it (the old
  `sessionId ""` hack is gone). `auth.mfaChallenge` takes the pending
  id; TOTP and single-use recovery codes both work as MFA methods.
- **First-admin routing fixed (found by the Phase C E2E)** — on a fresh
  instance the app previously landed on the sign-in form with no way to
  reach setup (the engine returns plain `INVALID_CREDENTIALS` for
  unknown users, so the login-error path to setup never fired). The
  Login page now checks `app.getStatus` on mount and routes to
  `/first-admin` when `firstAdminRequired` is true. The bridge also
  now surfaces the engine's stable instance id instead of a per-launch
  local fallback.
- **Every management page wired to real methods** — Users (create with
  required password / update / suspend / reactivate / revoke-sessions;
  no delete — the contract has no `users.delete`), Roles (matrix from
  engine data, custom-role create/update/duplicate/delete, built-ins
  protected), Sessions (revoke, revoke-all; revoking your own session
  logs you out), Audit Logs (server-side filters + hash-chain
  verification + CSV export), Auth Policies (real policy load/save),
  AAA Policy Editor, Approvals (request/approve/reject with required
  reason; self-approval refused by the engine and disabled in the UI),
  TACACS+/RADIUS config + clients + groups + accounting, Accounting,
  Access Decisions, Security Events (acknowledgeable —
  `aaa.securityEvents.acknowledge`), Secrets metadata (values never displayed after save; rotate
  is engine-generated and shown exactly once), Settings, Health (real
  engine state), Overview (real values, resilient per-section loading —
  a section the current role cannot read shows Unavailable instead of
  failing the whole page).
- **Wire-shape translations** — the engine's actual wire shapes differ
  from the contract in a few places; the bridge translates so the
  renderer contract stays clean (verified against the real engine, see
  Verification below):
  - `policies.getAuth` returns **camelCase** (not the snake_case the
    contract draft assumed); `policies.setAuth` reads camelCase. The
    bridge tolerates both on read.
  - `settings.get` returns a key/value **map** (not an object);
    `settings.set` is **single-key** — the bridge translates
    whole-object get/set into per-key calls and refuses the
    `auth_policy` / `instance_id` keys, as the engine does.
  - `sessions.revoke` takes param **`id`** (session id or token hash).
  - `audit.verifyChain` returns `firstBadId` (not `brokenAt`).
  - `aaa.tacacs.addClient` / `aaa.radius.addClient` take **`secret`**
    (not `sharedSecret`) and return it exactly once at creation;
    `rotateClientSecret` generates the secret itself and returns it
    exactly once.
  - Bare `{changed|revoked|deleted|disabled|rotated: true}` engine
    payloads are normalised to `ok(null)` for the affected methods.
  - `auth.me` is **not implemented** in the engine (JSON-RPC
    `-32601`); permission refresh is best-effort — role changes revoke
    sessions, which surfaces as `SESSION_EXPIRED` → sign-out.
- **No new runtime dependencies** in Phase C. The Electron side is
  still Electron + React + Vite + TypeScript only. (Rust crates are the
  engine agent's scope; see `docs/CRATE_REVIEW.md`.)

## What ITSM Step 2 changed (Rust engine + UI)

Step 2 adds native incident management to the Rust engine
(`rust/src/itsm.rs`, schema migration v2), still under
`apiVersion: "1"` — the method count grows from 64 to 96 — and the
renderer UI for it (this section). The UI track builds screens
against the contract in `docs/phase-c-contract.md` (Step 2 section)
and the typed bridge in `src/shared/ipc.ts` /
`src/preload/preload.ts`; renderer wrappers live in
`src/renderer/lib/api.ts` and shared ITSM rules in
`src/renderer/lib/itsm.ts`.

- **Incidents:** full CRUD + state machine (`new → triaged →
  in-progress → pending → in-progress → resolved → closed`,
  `cancelled` from any non-terminal state, reopen from `resolved` and
  from `closed` with `reopenCount`), assign/reassign, escalate
  (raises priority, does not change lifecycle state), resolve/close/
  reopen/cancel, major-incident declare/clear, duplicate/related
  links + parent/child links, activity timeline (comments, private
  work notes, state changes, assignments), watchers, tags,
  categories. Numbers are `INC-000001` sequential, never reused.
  Priority is engine-derived from impact × urgency; override only
  with an audited reason. Approval, execution, and verification stay
  separate states — execution/verification are `not-applicable` in
  Step 2 and no method advances them.
- **Permissions (D-01):** four new engine-enforced permissions —
  `itsm.incident:read`, `itsm.incident:write`,
  `itsm.custom-fields:manage` (Admin-only), `itsm.record:delete`
  (Admin-only, soft-delete). Admin holds all 17 permissions;
  Operator reads/writes incidents; Read-Only reads; Approver holds
  no ITSM permission in Step 2 (D-01 grants it
  `itsm.change:approve` only, and changes are Step 3). Every method
  requires a valid session; denials are audited. A new `CONFLICT`
  error code covers optimistic-concurrency version mismatches.
- **Custom fields (D-06):** Admin-only definitions, types
  `text`/`number`/`date`/`enum`/`boolean`, versioned definitions
  (key/type immutable), deprecation preserves values, explicit
  migration report via `itsm.customField.migrateValues` (never
  rewrites, deletes, or coerces).
- **Outbox:** every mutation writes its versioned event in the same
  SQLite transaction as the domain row and the audit row (atomic —
  tested). Events: `itsm.incident.created/updated/assigned/
  priority_changed/status_changed/escalated/major_declared/
  major_cleared/resolved/closed/reopened/cancelled/comment_added/
  linked/deleted`. Local dispatcher (`itsm.outbox.dispatch`) marks
  events delivered; no Kafka. No local consumers are registered in
  Step 2 — dispatch is an honest sweep to an empty consumer set and
  outbox rows are retained for replay. `health.list` gains an
  `itsm-outbox` entry.
- **Honest limits in Step 2:** no SLA evaluation (targets/due/breach
  stored as data only; `slaPolicyId` must be null); no CMDB
  (`configurationItemId` must be null); no problems/changes, so
  `known-error` / `fixed-by-change` resolutions and
  `awaiting-change` pending are refused with explanations, not
  faked; attachments are remote references only, never file contents;
  no secrets in events, logs, or audit.

How to verify (in `rust/`):

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --release        # 27 unit + 14 integration tests
cargo clippy --release --all-targets
cargo fmt --check
cargo build --release       # binary: target/release/molecule-engine
```

A legacy Phase C database (v1 schema, no migration history) upgrades
in place at startup: v1 is adopted, v2 applied, existing data intact
(verified against the real binary, not just unit tests).

## What ITSM Step 3 changed (Rust engine + UI)

Step 3 adds native change management to the Rust engine
(`rust/src/itsm.rs`, schema migration v3), still under
`apiVersion: "1"` — the method count grows from 96 to 132 (36
change methods; the Step 3 verification added
`itsm.change.listAttachments` as the 36th) — and the renderer UI
for it. The UI track builds screens against the contract in
`docs/phase-c-contract.md`
(Step 3 section) and the typed bridge in `src/shared/ipc.ts` /
`src/preload/preload.ts`; renderer wrappers live in
`src/renderer/lib/api.ts` and shared ITSM rules in
`src/renderer/lib/itsm.ts`.

- **Changes:** full lifecycle (`draft → pending-approval →
  approved → scheduled → in-execution → executed → verified →
  closed`; `rejected` terminal via approval only; `cancelled`
  from any non-terminal state with reason (cancelling an
  approved/scheduled change revokes the approval instance and sets
  approvalState to `revoked`); `failed` never
  auto-closed/retried; `failed → draft` re-plan and
  `executed → in-execution` rework with reason), three creation
  paths (standalone, from incident with pre-fill + link,
  problem-driven with the reference stored, never resolved),
  types Standard / Normal / Emergency, standard-change templates
  with versions, ordered implementation steps, pre-change and
  verification checks, dry-run / backup / execution / rollback /
  verification as interfaces recording real reports only. Numbers
  are `CHG-000001` sequential, never reused. Approval, execution,
  and verification are separate fields, each advanced only by its
  own operation; `executed` means "steps ran", not "it worked".
  (Step 4 update: the problem-driven path now RESOLVES the
  problem reference against a real problem — a nonexistent
  problem is refused; the Step 3 "stored, never resolved"
  behaviour is superseded.)
- **Approval service:** inline policies (single / sequential /
  parallel; `quorum` refused with explanation), request / decide /
  revoke / expiry (expired → draft, not rejected), delegation on
  `decideApproval`, material-field revalidation, pre-approved
  standard templates recorded as a `pre-approved-template`
  approval instance so no instance is indistinguishable from a
  bypass. Emergency retrospective approval only where the policy
  explicitly allows it; executing without approval and without a
  covering policy is recorded as a policy violation, audited,
  flagged — never pretended approved.
- **SoD (engine-enforced, denials audited with the rule named):**
  R1 requester ≠ approver always; R2 approver ≠ executor for
  high-risk changes (high-risk = `riskLevel` high/critical —
  recorded choice, needs user confirmation; the stricter "any
  change" reading is deliberately not implemented); R3 executor ≠
  verifier always (no eligible verifier → honestly
  "executed-but-unverified", never auto-verified); R5 delegation
  never defeats SoD; R6 revocation/revalidation audited.
  Zero-eligible-approver and zero-eligible-executor checks return
  `VALIDATION_FAILED`.
- **Execution gate:** evaluated at execution time — approval still
  valid, window open, conflict re-check passed, dry-run passed
  where applicable, backup taken where applicable, precheck not
  failed, SoD R2 satisfied. Failure kinds are separate codes
  (`connectivity` / `protocol-response` / `authentication` /
  `authorization` / `command-acceptance` / `resulting-state`).
  Conflicts (overlapping windows on shared CIs, maintenance /
  blackout / freeze overlap, approval deadlines) block scheduling
  and execution unless overridden with a reason; freeze/blackout
  overlap is a hard refusal. Calendar data via
  `itsm.change.listCalendar`.
- **Permissions (D-01, extended):** five new engine-enforced
  permissions — `itsm.change:read`, `itsm.change:write`,
  `itsm.change:approve`, `itsm.change:execute`,
  `itsm.change:verify`. Admin holds all 22 permissions; Operator
  reads/writes/executes/verifies (NOT approve); Approver holds
  `itsm.change:approve` AND `itsm.change:read` (companion read —
  minimal change, recorded in the permission matrix as a Step 3
  decision, **needs the user's confirmation**); Read-Only reads.
  `change:approve` (AAA) and `itsm.change:approve` are DISTINCT
  permissions (matrix OPEN-6 recommendation, implemented; needs
  user confirmation). Approver does NOT get
  `itsm.incident:read` in Step 3 (matrix OPEN-8, open item).
- **Outbox:** every mutation writes its versioned event in the same
  SQLite transaction as the domain row and the audit row (atomic —
  tested). Events: `itsm.change.created/updated/
  assessment_completed/approval_requested/approved/rejected/
  approval_revoked/approval_expired/scheduled/precheck_started/
  precheck_completed/execution_started/execution_completed/
  execution_failed/rollback_started/rollback_completed/
  verification_passed/verification_failed/closed/cancelled/
  deleted`. `itsm.change.imported` is NOT emitted — no adapter
  writes changes in Step 3. Custom-field definitions now accept
  recordType `incident` or `change`.
- **Honest limits in Step 3:** no live-device execution
  (execution/verification are interfaces recording real reports
  only — never simulated success); rollback is honestly
  `not-supported` where declared; no Kafka, no Elasticsearch, no
  Laya/ML; `windowTimezone` is shape-validated only, no DST math.
  (Step 4 update: CMDB, problems, and requests now exist — CI
  ids are real CMDB records, CI-dependency conflicts are
  computed, and problem references resolve; see the Step 4
  section above.) Incident `configurationItemId` / `slaPolicyId`
  also now resolve against real CMDB CIs / SLA policies (a
  smoke-test fix — the Step 2 guards refused any value even
  after Step 4 shipped both; dangling, inactive, or wrong-type
  references are refused). Unresolved decisions (open items, not guessed):
  emergency freeze override; retrospective-approval deadline
  default (24 h); ECAB expiry; Approver `itsm.change:read`
  companion grant; high-risk definition; `change:approve` vs
  `itsm.change:approve` distinct.

How to verify (in `rust/`):

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --release        # 32 unit + 14 engine + 23 change integration tests
# (Step 4 totals: 40 unit + 14 engine + 23 change + 22 step4 = 99 — see the Step 4 section)
cargo clippy --release --all-targets
cargo fmt --check
cargo build --release       # binary: target/release/molecule-engine
```

A Step 2 database (v2 schema) upgrades in place at startup: v3
applied, existing incident data intact (verified by the
`v2_db_upgrades_to_v3_with_incident_data_intact` test and by the
real binary).

## What ITSM Step 4 changed (Rust engine + UI)

Step 4 adds the remaining native ITSM modules to the Rust engine
(`rust/src/itsm_step4.rs` plus Step 4 edits to `rust/src/itsm.rs`,
schema migrations v4–v6), still under `apiVersion: "1"` — the method
count grows from 132 to 234 (102 new methods) — and the renderer
UI for them (Track B). The UI track builds screens against the
contract in `docs/phase-c-contract.md` (Step 4 section) and the
typed bridge in `src/shared/ipc.ts`; renderer wrappers live in
`src/renderer/lib/step4Api.ts` and `src/renderer/lib/itsmStep4.ts`.

- **Problems:** full lifecycle (`new → investigating →
  root-cause-identified → known-error → fix-in-progress →
  resolved → closed`; `cancelled` from any non-terminal state;
  reopen → `investigating`), root-cause categories, workaround,
  known-error flag, affected services/CIs, linked incidents +
  changes, investigation team, evidence (references only),
  action items, review dates, resolution/closure codes.
  Creation paths: manual, from incident(s), trend/monitoring
  (record `source`). `recordRootCause` itself moves the problem
  to `root-cause-identified`. Known-error creation can feed
  knowledge (`itsm.problem.createKnowledgeDraft` builds a
  pre-filled draft; nothing auto-publishes). Recurrence analysis
  counts + lists repeated incidents linked to a problem.
  Numbers are `PRB-000001` sequential, never reused.
- **Service requests:** `REQ-` numbering, lifecycle
  (`submitted → triaged → awaiting-approval → approved →
  in-fulfilment → fulfilled → closed`; `rejected` / `cancelled`),
  fulfilment tasks with dependencies (order enforced, `skipped`
  needs a reason, `done` needs evidence), comments, attachments
  (metadata only), cancellation/rejection/fulfilment/closure.
  No generic update method (deliberate) and no priority field
  (the domain model defines none; SLA evaluation for requests
  uses P3). Request → change path: `itsm.request.createChange`
  creates the change through the normal change-create path
  (normal approval path, never bypassed) and links request ↔
  change both ways.
- **Service catalog:** categories, items, typed forms (field
  definitions reusing the custom-field engine), approval rules,
  fulfilment workflows, entitlements, audience visibility,
  versioned items (in-flight requests keep their version),
  ownership. The 10 network request types from Domain Model
  §3.3 are seeded in migration v4 (VLAN creation, firewall
  rule, VPN access, DNS/DHCP change, port activation, IP
  allocation, wireless access, circuit provisioning, device
  onboarding, network maintenance). `itsm.catalog.order`
  creates a REQ through the normal request path, links both
  ways; visibility is role-gated (an item cannot be ordered by
  guessing its id).
- **CMDB:** typed CIs with inheritance (24 classes seeded — the
  five D-04 classes device / server / service / network /
  application with the CMDB Model's children under them; the
  Endpoint / OperatingSystem / Location / Organisation /
  Document-Policy branches are deferred, recorded in the CMDB
  scope note with the exact list and the reasons). CI fields:
  ownership, support group, lifecycle state, criticality, typed
  attributes, discovery source, confidence. Relationships:
  depends-on, hosted-on, connected-to, member-of (the D-04 four
  only; `runs` is a derived inverse view; `located-in`,
  `managed-by`, `provides`, `uses`, `redundant-with` deferred).
  Duplicate detection is exact rules only (serial+class,
  asset-tag, management-ip+class, name+site+class — no fuzzy
  matching); reconciliation never silently overwrites and never
  auto-merges (disagreements become open conflicts for review;
  `verified` confidence needs a human). Topology is bounded
  BFS list data only (depth default 3, max 10; blast-radius
  default 10) — no graph rendering, graph deferred.
- **SLA:** policies (response / resolution / fulfilment targets
  per priority, priority- and service-based scope), business
  calendars + holidays + time zones + DST, pause/resume that
  stops the clock honestly (paused time excluded from elapsed;
  resume shifts due dates by the pause duration), breach
  detection with `itsm.sla.warning` / `itsm.sla.breached`
  events on the outbox, milestones, history. DST is honest
  without a new crate: a calendar carries a fixed UTC offset
  plus an explicit admin-supplied `dstTransitions` list; with
  transitions the arithmetic is DST-correct across them,
  without them the calendar is fixed-offset and says so
  (`dst: "fixed-offset"`). Adding chrono-tz is an open item
  for user approval, never a silent crate change.
- **Knowledge:** `KB-` numbering, categories/templates/
  revisions, states draft → review → published → expired /
  archived, approvals (shared service), version history (every
  edit creates a new revision, old revisions retained), tags,
  linked records, internal/customer visibility, feedback
  (helpful/not counts), attachments, permission-gated read.
  Publish requires a reviewer ≠ author (SoD, engine-enforced);
  nothing auto-publishes. Articles are plain-text columns so
  Step 6 FTS5 can index them later; there is no search in
  Step 4.
- **Generic approval service:** one shared service for
  non-change records (single / sequential / parallel / quorum;
  delegation; expiry; requester-can-never-approve SoD), gated
  by the single `itsm.approval:decide` permission. It is a
  separate implementation from the change approval service
  (D-02 keeps the ITSM/AAA approval lists separate).
- **Permissions (D-01, extended):** 13 new engine-enforced
  permissions — `itsm.problem:read/write`,
  `itsm.request:read/write`, `itsm.cmdb:read/write`,
  `itsm.catalog:read/write`, `itsm.sla:read`,
  `itsm.sla:manage`, `itsm.knowledge:read/write`,
  `itsm.approval:decide`. Admin holds all 35 permissions;
  Operator holds 20 (gains problem / request / CMDB / knowledge
  write; catalog write and SLA management stay Admin-only);
  Approver holds 9 (gains `itsm.approval:decide` plus
  `itsm.request:read` and `itsm.knowledge:read` as companions);
  Read-Only holds 11 (all Step 4 `:read`s). These are the
  permission matrix's recommendations (OPEN-2 option (a),
  OPEN-3) implemented as Step 4 decisions — **needs the user's
  confirmation**. Approver still holds NO `itsm.incident:read`
  (matrix OPEN-8, still open).
- **Custom fields (D-06, implemented):** the engine now ships
  20 types, including `ip-address`, `subnet`, `mac-address`,
  `hostname`, `ci-reference`, `user-reference`,
  `record-reference`, `duration`, `url`, `email`. Still
  deferred: `computed` (no formula language agreed),
  `attachment` (per-record metadata stores already exist),
  `secret-reference` (needs secret-store read integration).
- **Step 3 unblocks (verified):** a change created with a
  problem reference now resolves it against a real problem —
  a nonexistent problem is refused, and the stored link carries
  the problem's canonical id (supersedes the Step 3 "stored,
  never resolved" behaviour). `itsm.change.checkConflicts` now
  ALSO computes CI-dependency conflicts from real CMDB
  relationships (transitive depends-on/hosted-on) — a change on
  CI-A conflicts with an overlapping change on CI-B where B
  depends-on A (verified by test). Incident `known-error`
  resolution now requires a linked problem that exists and has
  `known_error=1`.
- **Outbox:** every mutation writes its versioned event in the
  same SQLite transaction as the domain row and the audit row
  (atomic — tested). Step 4 events: problems
  `created/updated/assigned/root_cause_identified/
  known_error_created/workaround_added/resolved/closed/
  reopened/deleted`; requests `created/updated/
  approval_requested/approved/rejected/fulfilment_started/
  fulfilled/closed/cancelled/deleted`; CMDB `ci.created/updated/
  retired/ci_deleted`, `relationship.created/deleted`,
  `reconciliation_completed`, `ci_conflict_detected`; catalog
  `created/updated`; approval `requested`; SLA
  `defined/warning/breached/met`; knowledge
  `created/updated/published/deleted`. Payloads carry
  ids/states/codes only — no free text, no secrets (verified
  by test).
- **Honest limits in Step 4:** no Kafka, no Elasticsearch, no
  Laya/ML (outbox only — Step 5+); no live-device execution;
  no search (Step 6 FTS5); no chrono-tz (open item); knowledge
  publish has no approval-policy gate wired (matrix OPEN-7,
  still open); `triage` takes `uncatalogued` as a string
  description, not a boolean (a wart, recorded in the
  contract); approval-expiry behaviour is implemented but not
  covered by a wall-clock test (3-day default expiry). SLA
  pause accounting is whole-minute truncated per target and
  the record's `totalPausedMinutes` sums across targets
  (a 65 s pause shifts due dates by 60 s and adds 2 on a
  two-target record — minute granularity by schema, recorded
  in the contract; whether the total should be wall-clock
  minutes is still open). Three
  defects found AFTER the first Step 4 verification and fixed
  in the same session: incident CI/SLA assignment (above) and
  SLA policy/calendar update — both `updatePolicy` and
  `updateCalendar` returned UNKNOWN on every call because the
  v4 SLA tables lacked the `updated_by` column the UPDATEs
  write; fixed by forward-only migration v5 (Track B found it
  by probing the live binary) — and the fulfilment-task skip
  reason, which `updateTask` required and then discarded;
  fixed by migration v6. The same pass corrected `ipc.ts`
  types that over-claimed against the engine serializers. A
  fourth defect was found by the coordinator's verification
  pass: `updatePolicy`/`updateCalendar` accepted creation-only
  fields (`calendarId`/`pauseOnPendingRequester`/`recordType`/
  `scope` on policies; `name`/`timezone`/`offsetMinutes` on
  calendars), returned `ok`, and silently dropped them — a
  calendar name update "succeeded" and the name reverted.
  Both updates now refuse those fields with
  `VALIDATION_FAILED`; whether they should become editable
  after creation is an open item for the user (covered by the
  `sla_update_refuses_immutable_fields` test).
- **UI (Track B, verified headless against the real engine):**
  Problems, Requests, CMDB (list-first browser + CI detail
  with relationship lists and traversal results as lists — no
  graph, deferred by D-04), Catalog (category browser, item
  detail with typed forms, order flow → REQ), SLA (policy +
  calendar management, per-record SLA status), Knowledge
  (list/detail, revision history, review/publish/expire/
  archive, feedback). Request portal + engineer-created
  requests; incident known-error resolve flow links the
  problem first; problem↔change and request↔change links
  resolve UUIDs to PRB-/CHG-/REQ- numbers. Shared patterns
  throughout (DataTable, useForm, type-to-confirm dialogs,
  only legal next states offered, permission-denied states
  naming the missing permission). Verified: seed 22/22, headless
  Electron CDP driver 34/34 checks, 0 console errors, dark +
  light themes, 1024/1440px no overflow. 19 screenshots in
  `docs/screenshots/step4/`. Not verified: Approver-role UI
  flow end to end in the browser; CMDB reconciliation-conflict
  UI is wired but not surfaced in pages (follow-up).

How to verify (in `rust/`):

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --release        # 40 unit + 14 engine + 23 change + 22 step4 integration tests = 99
cargo clippy --release --all-targets
cargo fmt --check
cargo build --release       # binary: target/release/molecule-engine
```

A Step 3 database (v3 schema) upgrades in place at startup: v4
+ v5 + v6 applied, existing incident/change data intact (verified
by the `v3_db_upgrades_to_v4_with_change_data_intact` test — which
now also applies v5/v6 — and by the real binary; a v4 database
upgrades to v5 alone, verified by
`v4_db_upgrades_to_v5_with_sla_data_intact`, and a v5 database to
v6, verified by `v5_db_upgrades_to_v6_with_task_data_intact`).

## What ITSM Step 5 changed (Rust engine + UI)

Step 5 adds shared events to the Rust engine (`rust/src/events.rs`
+ `rust/src/kafka.rs`, schema migration v7), still under
`apiVersion: "1"` — the method count grows from 234 to 251 (17 new
methods; the brief listed 20, but 3 were extensions of existing
outbox methods, not new names) — and the renderer UI for them
(Track C). The UI track builds screens against the contract in
`docs/phase-c-contract.md` (Step 5 section) and the typed bridge
in `src/shared/ipc.ts`; renderer wrappers live in
`src/renderer/lib/step5.ts`.

- **Universal event envelope + schema registry:** one versioned
  envelope for every module's events — event type + schema
  version, aggregate type/ID, actor, timestamp,
  `causation_id`/`correlation_id`, redacted payload (ids/states/
  codes only — never secrets, never Layer-3 snapshots,
  attachments by reference only). Migration v7 seeds 141 event
  types at v1 in `event_schemas` (additive changes only; unknown
  or future schema versions are refused, never silently
  accepted). Event types are namespaced per module (`molecule.*`
  for AAA/security/network/secrets, `itsm.*` for ITSM).
- **Mandatory emission for every module (the Kafka mandate):**
  every domain operation writes a versioned event to the SQLite
  outbox in the same transaction as the state change. AAA
  operations (auth, users, roles, sessions, policies,
  TACACS+/RADIUS config, secrets) were retrofitted to emit
  through the universal envelope, and the Step 2–4 ITSM modules
  emit through one shared enqueue path with a per-family
  allow-list + substring secret scan (fail-closed, 256 KiB cap).
  The per-module emission checklist is
  `docs/itsm/MOLECULE_ITSM_EMISSION_CHECKLIST.md` (mechanical
  audit of all 164 enqueue/emit call sites). Step 2–4 events
  were migrated to the new envelope with the same semantics;
  `itsm.sla.breached` is the emitted breach event and
  `itsm.incident.sla_breached` is a registered-but-never-emitted
  alias (mark it superseded in the registry/catalogue as a
  follow-up).
- **Transactional outbox as the single source:** the dispatcher
  reads from the SQLite outbox only (never a second queue).
  At-least-once delivery to consumers, dedupe by event id,
  ordering per aggregate, per-consumer delivery tracking in
  `event_deliveries` (`eca` / `local-sweep` / `kafka` only when
  configured), exponential backoff with jitter (60 s cap, max
  10 attempts), terminal errors dead-letter at once. The Step 2
  "no dead-letter producer" open item is CLOSED: poison events
  land in the DLQ with the failure recorded, and can be retried
  or discarded only by an explicit, permission-gated (`events:
  manage`), audited action with a required reason. Replay
  re-emits dispatched/failed/dead-lettered events with the SAME
  event ids, bounded to 100 per call.
- **In-engine ECA rules engine:** stored, versioned condition
  language over event type + aggregate + redacted payload fields
  only (operators `== != < <= > >= in contains exists`, AND/OR/
  NOT groups; time-window/correlation conditions refused with
  `UNSUPPORTED_CAPABILITY`). Actions are separate engine domain
  operations that emit their own events with `causation_id`
  pointing at the triggering event. Only two action types exist:
  `sla.evaluate` and `notification.send` (an outbox event per
  recipient, never an in-app-only toast). Max chain depth 5 +
  already-in-chain loop guard; service identity `system:eca`
  (can never do device execution, approvals on its own authority,
  or secrets access). The 4 shipped ITSM seed rules, all enabled
  by default: incident created → SLA evaluation; SLA breach →
  notify assignment group + manager; change approved without a
  scheduled start → notify requester; knowledge published →
  notify author + linked records. Cross-module rules, scheduled
  triggers, multi-step human-task orchestration, and
  device-change execution are NOT built here (later shared
  phase). Kafka is NEVER the workflow engine.
- **Optional Kafka transport (operator-managed broker only):**
  in-engine producer behind a trait (`rust/src/kafka.rs`,
  `KafkaProducer` + `NoopProducer`), feature-flagged, disabled
  by default; no broker is ever bundled, installed, or operated
  by Molecule. When configured (operator-supplied broker + TLS +
  SASL/ACLs), the dispatcher publishes to topic families per
  module, keyed by aggregate ID. The broker pick is evaluated in
  `docs/itsm/MOLECULE_ITSM_KAFKA_EVALUATION.md` — rdkafka 0.39.0
  is the RECOMMENDATION (only candidate with full SASL + TLS and
  no tokio requirement), recorded as OPEN-13 for user approval;
  no Kafka client crate has been added to Cargo.toml. With no
  client crate, Kafka status is honestly `not-configured` or
  `configured-no-client`, never faked as connected; connection
  health, publish failures, and DLQ behaviour are observable
  (health entries + audit).
- **Consumer contract:** the Elasticsearch indexer (Steps 6/11)
  and Laya suggestion consumer (Steps 9/10) do NOT exist yet;
  their contract is defined in
  `docs/itsm/MOLECULE_ITSM_CONSUMER_CONTRACT.md` (envelope
  rules, at-least-once + `event_id` dedupe, per-aggregate
  ordering with gap = pause, retry/DLQ taxonomy, redaction
  table, replay rules). The ECA design note is
  `docs/itsm/MOLECULE_ITSM_ECA_DESIGN_NOTE.md`. The local
  consumers in this phase are the ECA engine, the outbox
  dispatch sweep / bookkeeping, and health + audit.
- **Permissions:** two new additive permissions, `events:read`
  (all four roles) and `events:manage` (Admin only). Totals:
  Admin 37, Operator 21, Read-Only 12, Approver 10. The choice
  of `events:manage` over `integration:admin` / `service:admin`
  is recorded as OPEN-9, needing user confirmation.
- **UI (Track C, verified headless against the real engine):**
  Event Stream (`/app/events`, ITSM nav) with module / event-type
  / aggregate / actor / time-range filters, paginated table,
  detail dialog with full envelope JSON; Outbox & DLQ (extended
  `/app/outbox`) — status cards, per-consumer delivery card, DLQ
  browser with type-to-confirm Retry/Discard (reason required,
  audit-consequence notice, `events:manage`), replay with
  filters + required reason + 100-event bounded-batch notice,
  honest not-configured Kafka card (no configure form — out of
  scope, open item); Automation Rules (`/app/eca-rules`, ITSM
  nav) — list, detail (readable condition + actions + recent
  runs), structured condition builder (AND/OR/NOT, depth 3, JSON
  preview secondary), create/edit, enable/disable, Test
  (matched/not-matched + actions that would fire, no execution).
  Verified: engine stdio smoke ALL PASS, headless Electron CDP
  driver 12/12 (real UI login, populated Event Stream / Rules /
  Outbox, 0 console errors, 1440x872 viewport), 11 screenshots
  in `docs/screenshots/step5/` (8 design-preview empty states +
  3 populated-state captures). Accepted deviations from the
  brief, recorded in `docs/phase-c-contract.md`: `events.rules.
  test` gates on `events:read` (a dry run executes nothing);
  `events.rules.update` takes no `version` and cannot rename
  (the engine bumps the version); method total 251, not 255.
  Known behaviours (not defects): with a Kafka broker configured
  but no client crate, dispatch reports `dispatchedCount` 0 even
  though local consumers succeeded (Kafka deliveries fail
  retryably with NoClient and hold the event in `failed`);
  `itsm.notification.*` has no Kafka topic, so notification
  deliveries dead-letter terminally when Kafka is configured
  (topic decision is an open item).

How to verify (in `rust/`):

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo test --release        # 54 unit + 14 engine + 23 change + 22 step4 + 16 step5 + 12 step6 + 9 step7 integration tests = 150
cargo clippy --release --all-targets
cargo fmt --check
cargo build --release       # binary: target/release/molecule-engine
```

A Step 4 database (v6 schema) upgrades in place at startup: v7
applied, existing incident/change/problem/request/CMDB/SLA/
knowledge data intact and existing events preserved under the new
envelope (verified by the `v6_db_upgrades_to_v7_with_outbox_intact`
test and by the real binary; a fresh DB migrates to v7, verified
by the smoke test and by `fresh_db_migrates_to_latest`).

## What ITSM Step 6 changed (Rust engine + UI)

Step 6 adds full-text search to the Rust engine (Track A, commit
`662a43f`: `rust/src/search.rs`, schema migration v8, a
search-indexer consumer on the Step 5 event stream) and the
renderer UI for it (Track B), still under `apiVersion: "1"` — six
new methods, 251 → 257. The UI track builds screens against the
contract in `docs/phase-c-contract.md` (Step 6 section) and the
typed bridge in `src/shared/ipc.ts`; renderer wrappers live in
`src/renderer/lib/api.ts` (+ `src/renderer/lib/search.ts` for the
search normalizers/labels).

- **SQLite FTS5 provider, BM25 ranking:** one search index over
  11 record types — incident, change, problem, request, CMDB,
  knowledge, audit, user, device, secret, **role** (the brief
  listed 10; the engine indexes roles too, so the UI includes
  them). Title weight 10, body weight 1, phrase + prefix search,
  no fuzzy matching. The index is fed by the Step 5 event stream
  (synchronous bounded catch-up, cap 200, on every query) plus a
  backfill for pre-Step-6 records; `search.status` reports the
  backfill state, pending events and lag. Elasticsearch is
  honestly `not-configured` with its Step 11 note — nothing is
  sent to an external cluster. Snippets come from re-fetched
  permitted fields only, plain text, max 200 chars; failed
  candidates are dropped silently.
- **Permission-aware, no `search:read`:** there is no blanket
  search permission. `search.query` enforces per-record-class
  reads (user/device/role use any-of gates, e.g. `user:admin` /
  `service:admin` / `role:admin` or `aaa.intent:read`), so a
  result set never contains a record the caller cannot read.
  `search:admin` (Admin only, seeded onto existing Admin roles
  on upgrade) gates `search.reindex`, `search.reconcile` and
  `search.mappings.update`; `search.status` and
  `search.mappings.list` are session-readable by any signed-in
  user (counts are null for types the caller cannot read).
- **UI (Track B, verified headless against the real engine):**
  global search box in the shell header (`/app/search?q=…` on
  submit) — plain submit-on-Enter, NO as-you-type suggestions
  (recorded decision: one engine call per submitted query, no
  debounce needed); it shows the FTS5 provider badge from one
  `search.status` read per shell mount and a "Degraded — N
  behind" badge while lag > 0, no badge if the status read
  fails. Search results page (`/app/search`, ITSM nav) — ranked
  cross-type results (icon, type label, title link to the
  record's detail page, number, state badge, plain-text snippet
  — React-escaped, never HTML), type filters for all 11 types
  plus state / assignee / owner / category / date-range filters
  (draft + Apply/Clear, Step 5 pattern), engine pagination
  (25/page), a lag banner ("Index is N events behind — results
  may be slightly stale") when lag > 0 and a provider line
  ("Search: SQLite FTS5 · Elasticsearch not configured"),
  honest empty states (empty query vs no matches), and a
  permission-denied state naming the missing permission. Search
  Index page (`/app/search/status`, Admin-visible, ITSM nav,
  hidden without `search:admin`) — provider + Elasticsearch
  state, per-type counts, last indexed event, pending/lag,
  integrity, schema + mapping versions, read-only mappings
  table, and Admin-only Rebuild index (optionally per record
  type) and Run reconciliation behind type-to-confirm dialogs
  (`REBUILD` / `RECONCILE`), with progress/result toasts and
  engine errors surfaced honestly. Every number shown comes
  from `search.status`; a failed call shows the error, never
  cached or placeholder numbers. No search history is built in
  this step and query strings go to the engine only.
- **Reconciliation notes (engine is authority):** the brief's
  wire shapes match the landed engine exactly (camelCase;
  `search.query` returns `degraded`/`lag`/`provider` plus
  `total`; `search.status` carries extra fields — `backfill`,
  `capabilities`, `redactionVersion`, `schemaCurrent`,
  `sqliteVersion`, `staleMappingRows` — which the UI ignores).
  One extra engine method exists that the UI deliberately does
  not call: `search.mappings.update` (`search:admin`, bumps a
  mapping version) — the brief specifies a read-only mappings
  view, so mappings are listed only. `search.status` is treated
  as Admin-visible by the UI (the brief lists the page as
  Admin-visible but does not name its gate explicitly).
- **Verified (Track B, live engine, throwaway seeded data dir):**
  `npm run typecheck` and `npm run build` clean; headless
  Electron CDP driver 50/50 (real engine: populated ranked
  results for "uplink" — 4 hits across problem/change/incident/
  knowledge in BM25 order, snippets, state badges, result link
  to incident detail; type filter narrows to 1 incident and
  Clear restores 4; empty-query honest empty state; status page
  shows real counts/integrity/ES note/mappings; real Rebuild
  and Reconcile through type-to-confirm to engine success;
  reader sees permission-aware results and a status denial
  naming `search:admin`; header box shows the FTS5 badge and
  keeps the submitted query visible; 0 console errors, 0 page
  exceptions; no overflow at 1440/1024, dark + light) and design
  -preview driver 23/23. Screenshots in
  `docs/screenshots/step6/` (populated results + empty state +
  populated status, dark + light, 1440/1024; preview status +
  rebuild dialog + empty results).
- **Defects found and fixed in Track B:** (1) the header search
  input collapsed to ~27px wide — `width: 100%` from
  `.field-input` became the flex-basis, and the input was the
  only shrinkable item in a 360px form whose badges + button
  take ~340px, so typed text was invisible even though the
  value synced correctly (form widened to 520px, input
  `flex: 1 1 0; width: auto`); (2) the results page showed "0
  results match" alongside an engine-error state (count line
  now hidden when an error is set).
- **Engine behaviour observed (Track A, fixed in commit
  `97694fa`):** an early (04:12) dev binary failed `search.reindex`
  and `search.reconcile` with "database error: Invalid column type
  Integer at index: 4, name: known_error" and its backfill
  stalled at 13/32 with the problem unindexed — `build_problem`
  read `known_error` as TEXT, but it is an INTEGER flag in
  `itsm_problems`. The committed engine indexes `root_cause` /
  `workaround` text instead; the backfill completes (32/32) and
  problems are covered by the integration suite.
  Reconcile consistently reports `missing: 1` (drift 0) — that is
  reconcile doing its job, not a defect: `missing` counts records
  found missing and re-indexed, `drift` is the *remaining* drift
  after repair, so `missing: 1, drift: 0` means the index is
  consistent after repair. The UI reports the numbers verbatim.
- **Coordinator verification fix (2026-12-01):** one poison record
  (an incident whose description holds an unterminated PEM block)
  aborted the whole `search.reindex` and `search.reconcile` with
  `UNKNOWN` — the post-rebuild check and the drift verification
  propagated a single record's `build_document` error with `?`.
  Fixed in `rust/src/search.rs`: unbuildable records are now
  counted in a new `failed` field (reconcile) / `skipped` (reindex),
  left unindexed, and reported as remaining `drift`; the run
  completes with status `completed-with-drift` and the other
  records are still indexed. Regression test
  `poison_record_does_not_abort_reindex_or_reconcile` added; the
  coordinator's own stdio smoke test passes 25/25 including the
  poison-record path (reindex `skipped: 1, drift: 1`,
  reconcile `failed: 1, drift: 1`).
- **Not verified / open items:** the `search.query`
  permission-denied state cannot be triggered until a user with
  no per-class `:read` exists (all seeded roles hold reads);
  per-record-type Rebuild was exercised only as "all types" in
  the CDP run (the dialog's per-type scope is wired but
  untested); the lag banner was verified live at lag 1 in an
  earlier run and is absent at lag 0 (correct), but no run has
  caught a lag > 0 banner since the backfill completed.

### ITSM Step 2 UI (renderer only)

A new **ITSM** section appears in the sidebar (after Administration),
with three screens; the AAA section is untouched. All screens reuse
the Phase A/B patterns (DataTable, `useForm`/`useUnsavedChanges`,
focus-trapped dialogs, toasts, design tokens, dark/light/system
themes) and talk to the engine only through the preload bridge —
the renderer never touches the database or the engine process.

- **Incidents** (`/app/incidents`, `src/renderer/pages/Incidents.tsx`):
  DataTable over `itsm.incident.list` — number, title, state,
  priority, category, assignee, created/updated; sort, search,
  pagination, selection, column visibility; filters for
  state/priority/category/assignee; honest empty ("No incidents
  yet"), loading, error with Try again, and permission-denied states
  naming `itsm.incident:read`. **New incident** opens a validated
  form (title, description, category, impact, urgency, optional
  subcategory/service/assignee/group/reported-for/tags) with inline
  errors, a validation summary, and an unsaved-changes guard.
  Priority is derived by the engine from impact × urgency — the form
  shows the derived priority live but never lets it be typed in.
  Creating navigates to the new incident.
- **Incident detail** (`/app/incidents/INC-000001`,
  `src/renderer/pages/IncidentDetail.tsx`): full record (fields,
  state, priority + override, impact/urgency, category,
  assignee/group, SLA targets/due/breach as stored values only,
  tags, major-incident flag, duplicate/related/parent-child links,
  watchers, attachment references, custom-field values), activity
  timeline (comments vs private work notes clearly distinguished,
  plus state changes, assignments, system entries), and actions
  wired to the real engine methods. Only the legal next states from
  the current state are offered (triage requires an assignee/group;
  pending requires a reason; resolve requires code + notes, with
  `duplicate` needing a target; close/reopen/cancel require a
  reason). The `known-error` resolution code is shown disabled with
  the reason — the engine refuses it because no problems exist yet
  (Step 4). `fixed-by-change` and the `awaiting-change` pending
  reason were disabled the same way in Step 2; since Step 3 they are
  wired to the engine with a CHG number (the change must exist, and
  for `fixed-by-change` must have run). Execution/verification stay
  `not-applicable` and cannot be
  advanced. Delete is Admin-only (`itsm.record:delete`), soft-delete
  with a reason and type-to-confirm. Version conflicts (`CONFLICT`)
  reload the record and ask the user to retry.
- **Custom Fields** (`/app/custom-fields`,
  `src/renderer/pages/CustomFields.tsx`): Admin-only management of
  `itsm.customField.*` definitions (list/create/update/deprecate,
  value check via `migrateValues`). Key/type are immutable;
  deprecation preserves stored values and refuses new ones; the value
  check reports (never rewrites, deletes, or coerces).
- **Event Outbox** (`/app/outbox`, `src/renderer/pages/Outbox.tsx`):
  pending/dispatched/failed/dead-letter counts, oldest pending event
  with age, event list with status filter, and a dispatch action.
  Honest about Step 2: no Kafka exists, no local consumers are
  registered, dispatch is a sweep to an empty consumer set, and rows
  are retained for replay.
- **Per-role behaviour (engine-enforced, UI reflects it):** Admin can
  do everything; Operator reads/writes incidents; Read-Only sees a
  read-only UI and engine refusals on write attempts; Approver holds
  no ITSM permission in Step 2 and sees an honest permission-denied
  state naming `itsm.incident:read` (recorded open item — see below).
- **Open items from the Step 2 UI:** Approver cannot read incidents
  (D-01, needs a user decision); closed-incident reopen reopens the
  same record (`closed → new`, `reopenCount++`) per the Step 2
  commission, not the domain model's recommended new-linked-incident
  behaviour; no dead-letter producer exists yet. Screenshots of the
  new screens: `docs/screenshots/step2/`.

### ITSM Step 3 UI (renderer only)

A new **Changes** section appears in the sidebar (ITSM area), with
four screens plus the change detail page; the Step 2 screens are
unchanged except that `fixed-by-change` / `awaiting-change` are now
wired (see above). All screens reuse the Phase A/B patterns and
talk to the engine only through the preload bridge.

- **Changes** (`/app/changes`, `src/renderer/pages/Changes.tsx`):
  DataTable over `itsm.change.list` — number, title, type, state,
  approval/execution/verification states, risk, window; sort, search,
  pagination, selection, column visibility; filters for state/type/
  risk. **New change** opens a validated form (title, type Standard /
  Normal / Emergency, risk, assessments, plans, steps, CIs, window)
  with inline errors, a validation summary, and an unsaved-changes
  guard; creating from an incident pre-fills title/description/link
  from it. Standard changes require an existing active template.
  Creating navigates to the new change.
- **Change detail** (`/app/changes/CHG-000001`,
  `src/renderer/pages/ChangeDetail.tsx`): full record (fields,
  lifecycle/approval/execution/verification/rollback states, policy,
  steps with per-step state, precheck/dry-run/backup evidence,
  execution log, conflicts, linked records, attachment references,
  custom-field values), activity timeline, and actions wired to the
  real engine methods — request approval (inline single/sequential/
  parallel policy), decide (approve/reject, with delegation),
  revoke, schedule, precheck, backup, dry-run, execute, record
  execution, rollback, verify, close, cancel (reason required),
  comments/work notes, links, attachments, custom fields. Linked
  incident targets are stored as UUIDs and shown as INC numbers
  (resolved via `itsm.incident.get`; the stored value is unchanged).
  Attachment references are listed via
  `itsm.change.listAttachments`. Cancelling an approved/scheduled
  change shows approvalState `revoked`. Version conflicts
  (`CONFLICT`) reload the record and ask the user to retry.
- **Pending Approvals** (`/app/pending-approvals`,
  `src/renderer/pages/PendingApprovals.tsx`): the approver's queue
  over `itsm.change.list` with `approvalState: "pending"` — approve /
  reject with a reason, delegate a decider slot (SoD R5), and the
  SoD blocks named (requester cannot approve their own change).
  Approvers see only what `itsm.change:approve` + the companion
  `itsm.change:read` grant allows.
- **Change Calendar** (`/app/changes/calendar`,
  `src/renderer/pages/ChangeCalendar.tsx`): month/week/day views over
  `itsm.change.listCalendar` — scheduled changes, maintenance /
  blackout / freeze windows, open conflicts; data only, no
  rescheduling from the calendar.
- **Change Templates** (`/app/change-templates`,
  `src/renderer/pages/ChangeTemplates.tsx`): list/create/deactivate
  standard-change templates with versions, steps, verification /
  backout plans, allowed CI scope and windows. Creating a new version
  duplicates as a new template (the engine has no updateTemplate).
- **Per-role behaviour (engine-enforced, UI reflects it):** Admin can
  do everything; Operator reads/writes/executes/verifies (NOT
  approve); Approver approves from the queue and reads changes (the
  companion `itsm.change:read` grant — needs the user's
  confirmation); Read-Only sees a read-only UI and engine refusals on
  write attempts. Approver still holds no `itsm.incident:read` in
  Step 3 (matrix OPEN-8, open item), so incident links from a change
  resolve to INC numbers only where the reader holds incident read —
  otherwise the raw id is shown.
- **Open items from the Step 3 UI:** the calendar is read-only (no
  drag-to-reschedule); template versions are duplicate-as-new;
  `itsm.change:read`-for-Approver and Approver incident read are user
  decisions (see the permission matrix). Screenshots of the new
  screens: `docs/screenshots/step3/` (11 screenshots).

## What ITSM Step 7 changed (Rust engine + UI)

Step 7 adds the adapter framework to the Rust engine (commits
`412db46` + `1dd4b20`: `rust/src/itsm_step7.rs`, schema migration
v9) and the renderer UI for it (commit `f0d0d34`), still under
`apiVersion: "1"` — 28 new methods, 257 → 285. The UI track builds
screens against the contract in `docs/phase-c-contract.md` (Step 7
section) and the typed bridge in `src/shared/ipc.ts`; renderer
wrappers live in `src/renderer/lib/api.ts` (+
`src/renderer/lib/step7.ts` for the capability-state / error-taxonomy
labels and permission constants).

- **Adapter interface + registry:** one versioned adapter interface;
  10 adapters registered in a stored, versioned, audited registry
  (name, version, platform, supported API versions, capabilities,
  event types consumed/emitted). Only `generic-rest` is `implemented`
  in Step 7 (v1.0.0, floor `3.x`); the 8 platform adapters are
  registered `not-implemented` (Step 8, D-12 order: ServiceNow,
  Helix, Jira, ManageEngine, Ivanti, Freshservice, SMAX, SolarWinds);
  custom SDK is post-v1 (S-09). No adapter runs without
  registration. All writes go through the engine's domain operations
  with their own authorization — an adapter can never bypass
  ownership, approval, or audit, and never writes SQL directly.
- **Connections + credentials:** per-instance connections (named
  instance, platform, base URL, API version, auth method) with
  credentials as engine secrets (AES-256-GCM, reference-only,
  once-only display, never in config/logs/events/renderer).
  Connection test returns a typed report (reachable / auth /
  version / latency / typed error code), recorded, never faked as
  verified. Unsupported API versions are refused at connect time
  (S-08; SMAX has no floor). Plaintext HTTP only to loopback
  (127.0.0.1/::1) behind an explicit permission-gated setting naming
  the endpoint (D-18). Standard CA validation, no TLS pinning
  (D-14). This build has no TLS client crate, so `https:` is refused
  as typed `unsupported_capability` (OPEN-7-1) — only loopback stubs
  are verifiable in Step 7. Nothing connects to a real platform; no
  live tenant exists.
- **Canonical normalization + mapping:** versioned per-instance field
  mappings (external field ↔ canonical field, value transforms,
  required/optional, read-only vs writable). The mapper REJECTS at
  validation time any declaration routing writes into a field the
  target does not own (S-01), and any inbound write into approval /
  execution / verification / audit state (S-03). Mapping versions are
  stored and audited; a mapping change is a versioned operation,
  never silent. Unknown/unmapped external fields are quarantined
  (visible, never silently dropped, never auto-imported).
- **Synchronization (polling/outbound-only, D-13):** the poller reads
  external records, normalizes, and applies them per the
  ownership/conflict rules — pagination, 100-page/10k-record caps,
  dedup/echo skip, loop circuit breaker (3), 429 + Retry-After
  backoff with an instance-level gate. No inbound webhook listener
  ships in v1 (security design only:
  `docs/itsm/MOLECULE_ITSM_STEP7_WEBHOOK_DESIGN.md`). Conflict
  resolution is owner-wins per field (S-04); global last-write-wins
  is forbidden; contested same-field with no ownership rule goes to
  the manual-review queue (old / incoming / current / ownership /
  proposed resolution, all five, always), never auto-resolved. 1:1
  correlation per instance (external id ↔ Molecule id, stored); no
  relay sync. Sync state per record (synced/pending/conflict/
  manual-review), sync runs (started/finished, counts, errors), and
  the manual-review queue. Attachments by reference only (S-05).
  Imported records are external-owned read-only mirrors — Molecule
  edits are refused with the owner named. The poller imports
  incidents only; other aggregates' mappings can be defined and
  validated, but sync refuses non-incident aggregates with typed
  `unsupported`.
- **Error taxonomy + rate limiting + health:** typed adapter errors
  (connection/auth/version/validation/rate-limit/not-found/conflict/
  unsupported/timeout/unknown — never string-matched) with
  `retryable`; no numeric quota is coded against any platform. Per-
  adapter health (connection, last sync, error counts, DLQ linkage
  via the Step 5 outbox — the DLQ is global, so health reports it as
  a global total with its scope named, OPEN-7-3). Capability states
  are spec §6.2 verbatim (7 states); `unknown` never renders as
  supported and never permits a write.
- **Generic REST/OpenAPI adapter (the S-09 escape hatch):** driven by
  an OpenAPI document + mapping. Paste-only import, OpenAPI 3.x only,
  5 MiB / 50-depth / 100k-node bounds, remote `$ref` refused,
  explicit endpoint selection (default none), host allowlist with no
  wildcards, allowWrite/allowDelete default false, dry-run preview
  including the reverse transformation. No outbound send path in
  Step 7 (inbound poller only); OpenAPI URL fetch not implemented
  (OPEN-7-5).
- **Events:** adapter lifecycle + sync events on the Step 5 outbox
  (connection tested/failed, sync started/completed/failed, record
  imported/updated/conflict-detected/manual-review-required, mapping
  changed) using the universal envelope (ids/states/codes only, no
  secrets, no free text). 3 new types registered in migration v9
  (`itsm.integration.connection_tested`,
  `itsm.integration.mapping_changed`,
  `itsm.integration.review_required`).
- **Permissions (D-01 minimal additive set, Step 7 decision — needs
  user confirmation):** `integration:admin` (Admin only —
  instance/credential administration, connection tests, OpenAPI
  import, trusted auto-import opt-in, Layer-3 snapshot reads) and
  `itsm.sync:manage` (Admin + Operator — mapping configuration,
  capability discovery, sync runs, review resolution, correlation
  linking). Approver and Read-Only hold neither and are refused even
  read access (only the adapter registry is session-readable).
  Existing databases do NOT auto-seed the new grants on upgrade
  (Step 2 precedent — OPEN-7-2); an Admin must grant them via
  `roles.update`.
- **UI (`/app/integrations`, ITSM nav):** instances list (health,
  trusted auto-import) + detail (test connection with the typed
  report, discover capabilities, run sync, mappings, sync runs,
  correlations, generic definitions), new-instance dialog (D-18
  loopback checkbox with the warning, secret *reference* field only),
  mapping editor (field rows with direction/owner, validate-only +
  create-draft, S-01/S-03 errors shown), OpenAPI import dialog
  (paste-only), manual link dialog, manual-review queue with audited
  resolutions (reason required; import/discard for held imports,
  keep-local/take-incoming/merged for conflicts), health tab, and
  the adapter-registry tab. Honest empty/error/permission-denied
  states throughout; no fake connections, no fake sync success.
- **Verified:** `cargo test --release` (54 unit + 14 + 23 + 22 + 16
  + 12 + 9 = 150 tests, all pass), `cargo clippy --release
  --all-targets` clean, `cargo fmt --check` clean, `npm run
  typecheck` and `npm run build` clean; `scripts/step7-verify.mjs`
  (36 engine checks against the built binary over stdio with a
  loopback stub + 7 headless-Electron CDP checks, 0 failures) —
  registry, connection CRUD + test outcomes (success / auth-failure
  / version-refusal / plaintext-non-loopback / https refusal),
  mapping validation, poller (untrusted held → trusted mirror
  import, read-only mirror, external refresh, correlation,
  rate-limit backoff), health, snapshot Admin-only. Screenshots in
  `docs/screenshots/step7/` (instances, instance detail, review
  queue, health, registry — dark, 1440). Migration tests cover
  fresh DB → v9 and Step 6 DB → v9 without data loss.
- **Defects found by the Step 7 tests and fixed:** (1) S-03 refusal
  mislabelled `approvalState` as unknown instead of never-inbound;
  (2) generic connection tests did not record the instance-level
  result, so trusted auto-import could never be enabled; (3) manual
  links seeded no ancestor, so every field looked contested on
  first poll; (4) P-code vs canonical priority compared in different
  vocabularies; (5) conflict resolution did not advance
  `last_external_version`, so the same conflict re-triggered on the
  next poll. The verify script itself caught two of its own wrong
  expectations first (engine errors arrive as `result.ok: false`,
  not JSON-RPC `error`; connection-test codes are `auth_failed` /
  `version_unsupported`) — script fixed, engine unchanged.
- **Open items from Step 7:** OPEN-7-1 no TLS client crate
  (`https:` refused; real platform connections need an approved
  TLS-capable HTTP client crate); OPEN-7-2 grants do not auto-seed
  on upgrade; OPEN-7-3 DLQ is global in health; OPEN-7-4 no
  outbound send path; OPEN-7-5 no OpenAPI URL fetch. The Step 7
  permission split needs user confirmation (matrix §3.9).

## What ITSM Step 8 changed (Rust engine + UI)

Step 8 implements the 8 platform adapters in D-12 order on top of the
Step 7 framework (new `rust/src/itsm_step8.rs`, schema migration
v10, 2 new read-only IPC methods) — 7 implemented at their S-08
floors, SMAX gated. Full per-adapter detail lives in
`docs/itsm/MOLECULE_ITSM_STEP8_ADAPTERS.md`. Still under
`apiVersion: "1"` — no new permissions.

- **Registry (migration v10):** ServiceNow (`servicenow`, Table API
  v2), BMC Helix (`helix`, 26.2), Jira Service Management (`jira`,
  Cloud platform v3 + JSM Cloud REST), ManageEngine ServiceDesk Plus
  (`manageengine`, v3), Ivanti Neurons (`ivanti`, OData v2),
  Freshservice (`freshservice`, v2), SolarWinds Service Desk
  (`solarwinds`, v2.1) flip to `implemented`/`1.0.0`; OpenText SMAX
  stays `not-implemented`, gated (S-08) — no version could be pinned
  from verified docs (the API is versioned by product release, not
  by URI, and has no version endpoint), so the gate is a correct
  outcome, not a hidden failure. `generic-rest` and the custom-SDK
  entry are untouched.
- **Per-adapter profiles (`integration.adapter.profile`, read-only,
  any signed-in user):** auth methods (header shape + secret form,
  never values), list/test paths, pagination kind + page size,
  envelope keys, Accept override, default 429 retry, error and
  rate-limit notes, capability declarations (state + dossier basis +
  limits), conditions, dossier basis, confidence. SMAX's profile
  carries its dossier capabilities for display only.
- **Auth per dossier:** ServiceNow basic + bearer; Helix AR-JWT
  only (operator-obtained token, 1 h default — in-engine login +
  refresh NOT built, OPEN-8-1); Jira basic (email:api-token) +
  bearer; ManageEngine api-key (`authtoken`) + bearer (Zoho OAuth);
  Ivanti `rest-api-key`; Freshservice basic only (`apikey:X`);
  SolarWinds `samanage` (`X-Samanage-Authorization: Bearer`).
  Instance create refuses auth methods the adapter does not
  support; the engine additionally refuses them at header-build
  time (defence in depth).
- **Default incident mappings
  (`integration.adapter.defaultMapping`, read-only):** starting
  templates, not verified schemas — field names, choice values, and
  statuses are per-tenant; unmapped enum values are flagged, never
  guessed. All fields inbound + external-owned (S-01/S-03); the
  poller stays incidents-only. The Integrations mapping dialog
  offers "Load \<adapter\> default incident mapping" to fill the
  draft, which still goes through validate + activate.
- **Poller / connection test / discovery (Step 7 framework,
  platform branches):** per-platform list URLs, pagination
  (Jira `isLastPage`, ManageEngine `list_info.has_more_rows`,
  short-page heuristic elsewhere), envelope extraction + record
  flattening per dossier shape, per-platform error mapping
  (SolarWinds 406 → `version_unsupported`, never retried; 429
  honours `Retry-After`, else the profile default — 300 s for
  ManageEngine, 60 s elsewhere). No numeric quota is coded against
  any platform. Discovery probes the profile test path and promotes
  only `incidents.read` to `supported_verified` on success.
  Conditionals recorded plainly: Helix SaaS 26.2 (S-06) and Jira
  Cloud-only (S-07) depend on the user's actual estate.
- **UI (`/app/integrations`):** registry tab shows each adapter's
  state honestly (`implemented` vs `not-implemented` with the SMAX
  gate reason) with a per-adapter "View profile" panel (auth,
  paths, pagination, capabilities with states, conditions, basis);
  the create-instance dialog offers only the selected adapter's
  auth methods; the page intro no longer claims no platform adapter
  is implemented.
- **Verified:** `cargo test --release` (66 unit + 14 + 23 + 22 + 16
  + 12 + 9 + 5 = 167 tests, all pass), `cargo clippy --release
  --all-targets` clean, `cargo fmt --check` clean, `npm run
  typecheck` and `npm run build` clean; `scripts/step8-verify.mjs`
  (108 engine checks per adapter over stdio against the built
  binary with a loopback stub mimicking each platform's auth/list
  shapes + headless-Electron CDP checks, 0 failures) — registry +
  floors, create guards, connection test success / auth-failure /
  SolarWinds 406 → version_unsupported, discovery promotion,
  poller (untrusted held → trusted mirror import with dossier
  record shapes, read-only mirror), SMAX gate. Screenshots in
  `docs/screenshots/step8/` (instances, registry, ServiceNow
  profile, instance detail, review queue — dark, 1440). Migration
  tests cover fresh DB → v10 and Step 7 DB → v10 without data loss.
  Nothing is verified against a live tenant; dossier findings are
  `supported_untested` until a probe against your instance
  promotes them.
- **Defects found by the Step 8 tests and fixed:** (1) Step 7
  latent bug — `capabilities_discover` wrote `verified_at` (NULL
  for unprobed capabilities) into the NOT NULL `updated_at`
  column, so discovery failed with an internal error for any
  instance with unprobed capabilities; the generic path never hit
  it because it only ever inserted the single probed capability —
  fixed to write `now`; (2) the connection test mapped every
  non-2xx status through the generic mapper, so SolarWinds 406
  reported `validation_failed` instead of `version_unsupported` —
  platform instances now map through their profile first, with
  the health state following the error kind; (3) Jira flatten
  never lifted `reporter.displayName` because the raw record
  already contains a `reporter` key; (4) `platform_auth_header`
  accepted methods outside the profile — now refused; (5) the
  mapping dialog's canonical dropdown offered invalid `status`
  and lacked `lifecycleState` (the incident lifecycle field) —
  fixed to the engine's canonical incident fields; (6) the
  Integrations intro still claimed no platform adapter is
  implemented; (7) the registry offered "View profile" for
  generic-rest/custom-sdk, which have no Step 8 profile — the
  button now shows only for the eight platform adapters. The
  verify script and the Rust tests each caught wrong expectations
  of their own first (derive_priority maps high→P1, medium→P2;
  unknown-adapter profile is `VALIDATION_FAILED`; trusted
  auto-import needs the latest connection test to have passed) —
  expectations fixed, engine unchanged.
- **Open items from Step 8:** OPEN-8-1 Helix AR-JWT in-engine
  login + refresh not built (needs a user decision; Simplified
  REST v2 / RSSO OAuth not in v1); SMAX version pin still gated
  (S-08); S-06/S-07 conditionals await a tenant test;
  ManageEngine Cloud `authtoken` acceptance unverified
  (contradictory dossiers); Jira approvals decision payload
  shape to confirm; Ivanti field names are a starting template
  (confirm against `$metadata`); SolarWinds pagination params
  unverified in official docs. OPEN-7-1 (no TLS client crate)
  still stands — real platform connections cannot work yet.

## What ITSM Step 9 changed (Rust engine + UI)

Step 9 builds the intelligence foundation that Step 10's Laya
prototype will plug into (new `rust/src/itsm_step9.rs`, ~3,700
lines, schema migration v11, 26 new IPC methods, 1 new
permission `intel:admin`) — decision-intelligence contracts,
allow-list-only redacted feature extraction, the evaluation
harness + model governance, feedback storage, and the provider
interface with an honest `not-configured` stub. Still under
`apiVersion: "1"`. Full detail lives in
`docs/itsm/MOLECULE_ITSM_STEP9_INTELLIGENCE.md`. No new crates;
no new mandatory infrastructure; no Elasticsearch (Step 11,
gated); no Laya runtime wiring (Step 10); no cloud inference
path (D-08: local-only, allow-list starts empty).

- **Providers (migration v11 seed):** `rules` is `implemented` /
  `1.0.0` — in-process deterministic rules, no model, no network,
  no confidence (evidence is rule id + matched facts).
  `laya-onnx` and `onnx-local` are honest `not-configured` stubs
  (`0.0.0`, disabled): no ONNX Runtime is bundled and no model
  checkpoint is loaded in Step 9. Health is computed live from
  the provider object, not the stored seed columns.
- **Use cases:** `incident.duplicate_detection` and
  `incident.classification` are `active` on the rules provider;
  `change.risk` is `gated` (S-14) and never produces a score —
  requesting it stores an abstention with the gate reason.
  Thresholds set in Step 9 (S-14 deliverable, user confirmation
  welcome — OPEN-9-2): duplicate minSimilarity 0.35,
  maxCandidates 5; evaluation defaults minPrecision 0.70,
  minRecall 0.60, minF1 0.65, maxFPR 0.25, maxAbstention 0.50.
- **Feature extraction (v1):** allow-list-only per record type
  (incidents/changes/problems/requests/knowledge + AAA display
  fields), free text redacted fail-closed through Step 6's
  redaction (an unredactable record fails the decision, never
  leaks), identifiers SHA-256-hashed. Non-allow-listed fields
  (resolution notes, sync state, plan texts, root cause,
  passwords/MFA/recovery) never appear in features.
- **Duplicate detection (rules):** token-overlap Jaccard × 0.7 +
  0.2 same category + 0.1 same service, threshold 0.35, top 5,
  deterministic tie-break by record number. **Classification
  (rules):** keyword stems per category with a rule-priority
  tie-break; abstains with `insufficient_data` when no stem
  matches. Suggestions only — never auto-merge, never
  auto-apply; the low-risk auto-acceptance list starts empty
  (contracts §5.2), so every decision needs human review.
- **Feedback loop:** one append-only record per decision
  (accepted / edited / rejected + coded reason required on
  edit/reject; second feedback is a CONFLICT). Feedback never
  auto-applies — no code path exists from a decision to a record
  mutation. The decision JSON carries the latest feedback and
  the audit record id.
- **Model governance:** register (`proposed`) → approve (needs a
  passed evaluation for that exact version, passed in as
  `evaluationId`, + separation of duties: approver ≠
  owner/registrant) → activate (supersedes the current active
  version) → deprecate / quarantine (reason required) → rollback
  (re-activates an approved/deprecated version). Two seeded
  rule-pack cards are active (`rules-duplicate-detection` and
  `rules-classification`, v1.0.0, review due 2027-03-01).
- **Datasets (S-20):** splits `train` / `calibration` /
  `held-out`, disjoint per use case (a record lives in at most
  one split; same-dataset dup is a CONFLICT). A secret-shaped
  label is a data incident: the row is refused, the dataset is
  quarantined, the quarantine is audited
  (`intel.dataset.secret_found`). Label string values that
  exactly equal an existing record id are foreign-key
  references, not secrets, and are neutralised before the scan
  (otherwise the high-entropy rule would flag every UUID); the
  stored label keeps the real id.
- **Evaluation harness (v1.0.0):** held-out datasets only (a
  train split is refused); thresholds fixed before the run;
  per-class precision/recall/F1 (macro over supported classes
  only), confusion matrix, abstention rate, false-positive
  rate, coverage, latency p50/p95; duplicate metrics add MRR.
  Baseline is the rules provider itself — margin 0 by
  construction, recorded with the note. The evaluation summary
  is written back onto the model card.
- **Events:** the `intel` consumer runs on the Step 5 outbox:
  a new-incident event triggers duplicate detection and stores
  a `proposed` decision only when candidates exist, idempotent
  by `trigger_event_id`. A gone record is a no-op; an
  unredactable record dead-letters (like Step 6's poison
  record). Events already dispatched before the Step 9 upgrade
  have no `intel` delivery; still-pending events pick it up.
- **UI (`/app/intelligence`, new "Intelligence & Search" nav
  section per D-07):** providers (rules available, Laya/ONNX
  stubs not-configured), D-08 local-only indicator, use cases
  with gate notes, review queue with a decision-detail dialog
  (candidates with similarity + evidence, classification choice
  + rule scores, abstention/failure reasons) and the feedback
  form, request-a-suggestion (shows the extracted features
  first, so the caller sees exactly what the provider sees),
  and Admin-only model registry / datasets / evaluations
  (`intel:admin`) with register/approve/activate/deprecate/
  quarantine/rollback, dataset create + quarantine, and
  held-out evaluation runs. Search and Search Index moved out
  of the ITSM section into Intelligence & Search. The page
  never shows a confidence score — the rules provider has none.
- **Verified:** `cargo test --release` (76 unit incl. 8 new
  Step 9 unit tests + 14 + 23 + 22 + 16 + 12 + 9 + 5 = 186
  tests, all pass), `cargo clippy --release --all-targets`
  clean, `cargo fmt --check` clean, `npm run typecheck` and
  `npm run build` clean; `scripts/step9-verify.mjs` (48 engine
  checks over stdio against the built binary + headless-
  Electron CDP checks, 0 failures) — status honesty, feature
  allow-list + redaction, duplicate suggestion + feedback
  never auto-applying, classification abstention + version
  conflict, change-risk gate, dataset disjointness + secret
  quarantine, held-out evaluation (macroF1 ≈ 0.857,
  abstention 1/7) + model lifecycle with SoD, event-consumer
  idempotency, `intel:admin` gating, audit chain valid.
  Screenshots in `docs/screenshots/step9/` (overview, review
  dialog, model registry, request-a-suggestion — dark, 1440).
  Migration tests cover fresh DB → v11 and Step 8 DB → v11
  without data loss.
- **Defects found by the Step 9 tests and fixed:** (1) the S-20
  secret scan on dataset labels flagged UUID record references
  as secret-shaped (the search high-entropy rule redacts any
  ≥20-char mixed-class token) — a duplicate label legitimately
  holds a record id, so the scan now neutralises string values
  that exactly equal an existing record id, and a `duplicateOf`
  that references no existing record is a validation error;
  (2) the neutralised scan copy was stored as the label, so
  the stored `duplicateOf` was `"RECORD_REF"` and evaluation
  MRR could never match — the original label is now stored and
  the scan copy is used only for the check; (3) the contract
  for `intel.model.approve` had it backwards (reason required,
  no `evaluationId`) — the engine requires `evaluationId` and
  never reads a reason; the typed contract (ipc.ts, preload,
  api.ts) and the approve dialog now take the evaluation id.
  The verify script and the Rust tests each caught wrong
  expectations of their own first (duplicate fixture tie:
  two candidates scored 0.55 and the tie-break by record
  number ranked the earlier incident first — the check now
  asserts the twin is found, ranking is covered by the Rust
  tests' MRR 1.0 on a tie-free fixture; the event consumer
  evaluates the record's current state at dispatch time, so
  both twins get a suggestion, not one; the built-in Admin
  role is named `Admin`, not `Administrator`) — expectations
  fixed, engine unchanged except for (1)–(3).
- **Open items from Step 9:** OPEN-9-1 no `ort`/ONNX/tokenizer
  crate added — Step 10 needs the exact crate + version
  approved (as the Phase C crate list was) plus the
  supply-chain choice (vendored load-dynamic vs
  build-from-source; default CDN download-binaries NOT
  acceptable); OPEN-9-2 per-use-case evaluation thresholds are
  Step 9 defaults, user confirmation welcome; OPEN-9-3 model
  approval reuses the approvals *pattern* (SoD, reason) via
  dedicated `intel.model.approve`, not the `aaa.approvals.*`
  table (which has no resource link) — full reuse is a possible
  Step 10/12 refinement. Step 9 decision recorded in the
  permission matrix (§3.11): the implemented admin permission
  is `intel:admin`, not the design doc's `ml:configure`
  (unseeded); whether to split provider configuration from
  data governance later is still open. OPEN-7-1 (no TLS client
  crate), OPEN-8-1 (Helix AR-JWT), OPEN-13 (Kafka client crate
  pick) still stand.

## What ITSM Step 10 changed (Laya prototype, evaluation-only)

Step 10 builds the Laya prototype on the Step 9 foundation
(new `rust/src/itsm_step10.rs`, ~1,200 lines, schema migration
v12, 7 new IPC methods, no new permission — `intel:admin`
covers it) — the prototype harness, the checkpoint registry,
and the prototype-run evaluation pipeline behind the Step 9
provider interface, with the `laya-onnx` provider still honestly
`not-configured` because **no `ort` / ONNX Runtime / tokenizer /
`laya-onnx` crate is approved (OPEN-9-1, still open)**. Live
Laya inference cannot run until the user approves the exact
crates + versions + supply-chain choice in the proposal below.
Still under `apiVersion: "1"`. Full detail lives in
`docs/itsm/MOLECULE_ITSM_STEP10_LAYA_PROTOTYPE.md`. No new
crates (`Cargo.toml` / `Cargo.lock` untouched); no new mandatory
infrastructure; no Elasticsearch (Step 11, gated); no cloud
inference path (D-08: local-only, allow-list starts empty).

- **Prototype harness (`intel.prototype.*`, 7 methods):**
  `intel.prototype.status` (any session: evaluation-only, rules
  stays active, runtime `not-configured` with the blocked reason,
  the 5 ordered load checks, the missing crates, production wiring
  blocked, cloud inference not allowed, checkpoint identity, run
  counts), `intel.prototype.checkpoint.register` / `.list` /
  `.get` (admin registers a checkpoint *identity only* — only
  Apache 2.0 + opset 18 accepted, https source URL required,
  SHA-256 64-hex or omitted; no artifact is downloaded, bundled,
  or loaded), `intel.prototype.run` / `.run.list` / `.run.get`
  (admin; held-out datasets only, `change.risk` refused with the
  S-14 gate message, named checkpoint must exist in the registry).
  `intel.status` counts gained `prototypeCheckpoints` and
  `prototypeRuns`.
- **Blocked `laya-onnx` provider:** `LayaPrototypeProvider`
  implements the Step 9 `IntelProvider` trait — health
  `unavailable`, `infer` returns a `provider_unavailable`
  abstention, and `load_checkpoint` returns the ordered load
  checklist (crate_approval blocked, runtime_binary blocked,
  checkpoint_artifact blocked/not-verified, production_wiring
  blocked, calibration not-verified) instead of loading anything.
  A run against `laya-onnx` / `onnx-local` is stored as `blocked`
  with the blocked reason and metrics / calibration / abstention /
  passed all NULL — a blocked run is not an evaluation, and no
  scores are invented.
- **Prototype runs (`rules` provider — real runs):** reuses Step
  9's feature extraction + rules provider + metric code, so the
  run computes Step 9-identical metrics on the same held-out rows,
  plus calibration analysis (duplicate: computed, 5 bins, ECE-style
  error; classification: honestly `not-applicable` — the rules
  provider carries no confidence), abstention analysis (rate, by
  reason, by actual class), and a baseline comparison against the
  latest Step 9 evaluation for the same use case + dataset (margin
  = this F1 minus baseline F1; NULL with a "run
  `intel.evaluation.run` first" note when none exists). Pass/fail
  vs the Step 9 default thresholds. Every run is audited.
- **Checkpoint identity (verified 2026-12-01):**
  `convaiinnovations/laya-multilingual` (classic encoder,
  mmBERT-base 322M), revision
  `44240c3b14f06c5559c20adeb61eb6aa89fa2007` (2026-11-30), Apache
  2.0, safetensors 643,835,514 bytes, opset 18. SHA-256 not
  recorded (no artifact downloaded — identity only, per the gate).
  **No upstream ONNX export exists yet** (upstream: "exporting it
  yourself is the only way to get the artifacts today") — the
  artifact must be produced by running upstream
  `tools/export_onnx.py` and hash-verified; community mirrors are
  NOT upstream artifacts. No evidence the Rust SDK supports the
  vega engine — classic checkpoints only.
- **Calibration / abstention findings:** classification fixture
  reproduces the Step 9 baseline exactly (macroF1 0.857,
  abstention 1/7, baseline margin 0.0; calibration
  not-applicable). Duplicate fixture: precision/recall/MRR 1.0,
  calibration computed, ECE 0.1 — the twin scores 0.9, not 1.0,
  because neither record has a service so the +0.1 same-service
  bonus does not apply (the similarity scale's 0.9 ceiling for
  service-less records).
- **UI (`/app/intelligence`):** a "Laya prototype
  (evaluation-only)" Card after Providers — Prototype +
  Evaluation-only badges, blocked runtime + missing crates +
  load checklist + production wiring, run counts, checkpoint
  identities table + admin register form, admin prototype runs
  table + run form — and a run-details dialog (metrics with
  latency as p50/p95 ms, calibration bins, abstention analysis,
  blocked reason with no metrics for blocked runs, baseline
  margin). The page never presents the prototype as production
  inference.
- **Verified:** `cargo test --release` (79 unit incl. 3 new Step
  10 unit tests + 14 + 23 + 22 + 16 + 12 + 9 + 5 + 9 = 189 tests,
  all pass, incl. 5 new Step 10 stdio tests),
  `cargo clippy --release --all-targets` clean,
  `cargo fmt --check` clean, `npm run typecheck` and `npm run
  build` clean; `scripts/step10-verify.mjs` (engine checklist +
  headless-Electron CDP checks, 0 failures) — status honesty,
  checkpoint registry validation + gating, rules prototype runs
  vs the Step 9 baseline, duplicate calibration, blocked Laya
  runs, change.risk + train-split refusals, `intel:admin` gating,
  audit chain valid. Screenshots in `docs/screenshots/step10/`
  (prototype overview, completed-run details, blocked-run details
  — dark, 1440). Migration tests cover fresh DB → v12 and Step 9
  DB → v12. `scripts/step9-verify.mjs` re-run in full after the
  Step 10 UI changes: 0 failures (no Step 9 regression).
- **Defects found and fixed:** (1) the run-details dialog never
  opened — its JSX was nested inside the dataset-quarantine
  dialog's children instead of after it, so it could only render
  when that dialog was also open (caught by the verify script's
  dialog checks, 2/2 failing before the fix); (2) the metrics
  list rendered `latencyMs` as `[object Object]` — now p50/p95 ms
  with a JSON fallback; (3) a blocked run's reason dumped the
  whole checklist JSON — now a human-readable `check=status`
  summary (full JSON stays in `intel.prototype.status`); (4) the
  7 prototype methods were missing from the `MoleculeApi`
  interface in `src/shared/ipc.ts` (8 typecheck errors) and the
  preload imports lacked the `IntelPrototype*` types; (5) two
  missing parens and a bad dereference in the engine; (6) the
  duplicate ECE expectation 0.0 → 0.1 (the honest 0.9-score
  ceiling, above).
- **OPEN-9-1 approval proposal (needs the user — the headline
  item):** `ort =2.0.0-rc.15` (crates.io, MIT OR Apache-2.0, wraps
  ONNX Runtime 1.31.0; no stable 2.0 exists — pin the exact RC);
  `laya-onnx 0.1.0` (NOT on crates.io — pinned git dependency
  `github.com/NandhaKishorM/laya`, `laya-rust/`, commit
  `e799f059b37deb8ea58a9f3232d0047cbb8915a8`, Apache-2.0);
  `tokenizers 0.23` (crates.io, Apache-2.0, default-features off,
  onig backend). Transitive closure: 125 unique packages, zero
  non-permissive licences (`vegaml-learn`, PolyForm Noncommercial
  1.0.0, is nowhere in it). **Supply chain:** vendored
  `load-dynamic` (ort `load-dynamic` feature, `ORT_DYLIB_PATH` at
  runtime) with a hash-verified vendored `libonnxruntime`; NOT
  the default `download-binaries` CDN fetch — evidence: the
  default-features build FAILS in this sandbox (cdn.pyke.io 403,
  via cargo and direct curl), while the load-dynamic build
  SUCCEEDS and runs, and `laya-onnx 0.1.0` itself compiled and
  linked in a throwaway crate in 4m 28s and runs. The runtime
  binary sourcing decision (vendored 1.31.0 from the PyPI wheel /
  Microsoft release vs build-from-source) still needs a decision
  at approval time. Approving this unlocks wiring
  `LayaPrototypeProvider` to a real `LayaEngine` and running the
  prototype harness against `laya-onnx` on held-out data;
  production wiring still needs the SECOND explicit approval
  after prototype evaluation (standing gate 2026-12-01 04:23 IST).
  What could NOT be verified: live Laya inference (no crate in
  the build), the runtime binary, opset 18 of the exported
  artifact, and the artifact SHA-256.
- **Open items from Step 10:** OPEN-9-1 still open (proposal
  above); OPEN-9-2 and OPEN-9-3 unchanged; new: the vendored
  `libonnxruntime` sourcing decision, to be settled alongside the
  OPEN-9-1 approval.

## What ITSM Step 11 changed (Elasticsearch, Model B first)

Step 11 adds the Elasticsearch provider behind the Step 6
provider interface (new `rust/src/elasticsearch.rs`, ~2,000
lines, schema migration v13, 6 new IPC methods, no new
permission — existing `search:admin` covers all six methods),
for platform-wide "search anything", with the SQLite FTS5
provider always maintained in parallel. Still under
`apiVersion: "1"`. Full detail lives in
`docs/itsm/MOLECULE_ITSM_ELASTICSEARCH_PROVIDER_STEP11.md`,
the OpenSearch evaluation in
`docs/itsm/MOLECULE_OPENSEARCH_EVALUATION.md`, and the licence
analysis in
`docs/itsm/MOLECULE_ELASTICSEARCH_LICENCE_ANALYSIS.md`.
**Model B cannot ship until licence sign-off + the OpenSearch
evaluation are settled (OPEN-11-1, still open)** — nothing here
presents it as shipped or approved.

- **HTTP client — conditional approval met:** the user approved
  `ureq + rustls` conditionally on dependency verification with
  proper cert validation. Verified FIRST in a throwaway crate
  (`/tmp/ureq-verify`, outside the repo) before anything was
  added: `ureq 3.5.2` (MIT OR Apache-2.0) + `rustls 0.23.46`
  (Apache-2.0 OR ISC OR MIT) + `rustls-webpki 0.103.17` (ISC) +
  `webpki-roots 1.0.12` (CDLA-Permissive-2.0) + `ring 0.17.14`
  (Apache-2.0 AND ISC) — all permissive, no copyleft, 53
  packages in the closure. Behaviour: plain HTTP GET works
  against a loopback stub; HTTPS to a plain-HTTP endpoint is
  refused (no plaintext fallback); a self-signed certificate is
  refused by standard CA validation (`invalid peer certificate`).
  No TLS pinning (D-14), no insecure defaults. Only then was
  `ureq = "=3.5.2"` (features `["rustls"]`, pinned exactly)
  added to `rust/Cargo.toml` / `Cargo.lock`. No other crate was
  added.
- **Provider (`search.elasticsearch.*`, 6 methods):**
  `search.elasticsearch.configure` (model `a`/`b`, base URL,
  API-key secret id — the secret value lives only in the engine
  secret store, AES-256-GCM; the config stores a reference and
  live-probes on save, reporting `available` / `unavailable`
  honestly), `search.elasticsearch.getConfig` (never returns the
  API-key value), `search.elasticsearch.disable` (ES index left
  intact on the cluster), `search.elasticsearch.probe` (live GET
  `/` + cluster health + per-type counts), `.rebuild` (full or
  per-type scope; poison records skipped + audited, never abort)
  and `.reconcile` (missing → re-index, stale version →
  re-index, orphaned → delete from ES; returns checked /
  missing / stale / removed / drift). All six are
  `search:admin`-gated and audited.
- **Event-driven indexing (Step 5 outbox):** writes mirror to
  ES from the outbox stream with idempotency by event id
  (deterministic doc id `<record_type>:<molecule_id>`,
  e.g. `incident:INC-000001`), per-aggregate ordering, and a
  per-document version guard (older upserts never overwrite
  newer; deletes win over earlier upserts; stale deletes
  skipped). A mirror failure never fails the FTS5 write — the
  record goes on the durable `search_es_pending` retry queue
  (exponential backoff, cap 300 s, never silently dropped) and
  is drained by the next query's catch-up (bounded, 50 per
  catch-up). Replay from the outbox rebuilds identically
  (verified: same doc set, drift 0). Freshness is observable:
  health entry `search-elasticsearch` + per-type ES counts +
  last-indexed event id in `search.status`.
- **D-10 degradation, for real:** ES configured → ES primary,
  FTS5 maintained in parallel; ES down → visible notice
  `search degraded — Elasticsearch unavailable`, FTS5 serves,
  never stale ES results as current; a 30 s circuit breaker
  stops hammering a dead cluster; probe after recovery reports
  `degraded` (not `available`) while the pending queue is
  non-empty, and the next query drains it back to ES primary.
- **Mappings + redaction + permissions:** ES mappings extend
  the Step 6 mappings v1 allow-list (same 11 types, index
  `molecule_itsm_v1`, schema v1, `dynamic: strict`, 1 shard /
  0 replicas, title^10 / body BM25). The S-19 rules hold:
  secrets/tokens/passwords/keys are never indexed under any
  setting — Step 6 redaction reused, fail-closed (an
  AKIA-style key pasted into a ticket never reaches the index
  and is not searchable; the API key is sent only as an
  `Authorization: ApiKey` header, never stored or logged).
  Permissions are enforced in Rust, not in ES (field/document
  security is a paid ES tier): ES candidates are re-fetched
  from the authoritative record and re-validated, and snippets
  are rebuilt from the permitted record — an Approver sees no
  incident results via ES, a Read-Only user sees no secret
  documents. Honest parity differences: no ES v1 equivalent of
  FTS5 prefix search (enforced by a unit test); ES fuzzy
  matching is ES-only and was only stub-approximated here;
  phrase, filters, and snippets match FTS5 behaviour.
- **Model B one-command local setup:**
  `deploy/elasticsearch/docker-compose.yml` pins
  `docker.elastic.co/elasticsearch/elasticsearch:9.5.7`
  (single node, security on, loopback-only `127.0.0.1:9200`,
  dedicated volume `molecule-elasticsearch-data`, 2 g heap,
  `mem_limit: 4g` per S-18), explicit enable, never default-on;
  an OpenSearch alternative compose file pins
  `opensearchproject/opensearch:3.10.1` in the same shape.
  Model A (operator-managed external cluster) is still
  supported: any `https://` URL, plaintext HTTP refused to
  non-loopback hosts, Model B refuses non-loopback URLs.
- **OpenSearch evaluation + recommendation:** OpenSearch 3.10.1
  (2026-11-24, Apache 2.0 throughout, Linux Foundation project
  since 2024-09-16, forked from ES 7.10.2, Lucene 10 since 3.0)
  is the licence-clean alternative and is API-compatible with
  everything the provider needs (index/search/mappings/health —
  the provider speaks only that compatible REST subset, so
  switching is a compose-file + base-URL change, not a
  rewrite). Recommendation: keep ES 9.5.7 pinned as the
  confirmed choice, with OpenSearch 3.10.1 as the alternative —
  **the final call needs the user (OPEN-11-1)**.
- **Licence analysis (Elasticsearch path):** the Model B setup
  pins the default distribution `elasticsearch:9.5.7` under
  Elastic Licence 2.0 (not OSI-approved); the last Apache 2.0
  release is the unsupported 7.10.2; the free source is
  triple-licensed ELv2/SSPL/AGPLv3. A local, single-node,
  loopback-only teaching deployment is within what ELv2
  permits — analysis, not sign-off. Field/document-level
  security and audit logging are paid tiers, which is why
  permissions are enforced in Rust (verified above).
- **UI:** `/app/search` shows the provider
  (Elasticsearch/FTS5) and the verbatim D-10 banner when
  degraded; the global search box surfaces the degraded badge
  with the D-10 notice as its title; `/app/search/status`
  (Search Index) gains a full Elasticsearch card (state + note,
  deployment model, base URL, index, API-key configured
  yes/no — never the value, last indexed event id, pending
  documents, last error, last probe, consecutive failures,
  schema version, pinned version, per-type ES counts, bundling
  gate note) plus an Elasticsearch administration card
  (Configure / Probe / ES rebuild with scope / ES reconcile /
  Disable, with last rebuild/reconcile results and the ES
  `deferred` note on FTS5 rebuilds).
- **Verified:** `cargo test --release` (210 tests, 0 failed:
  85 unit incl. 6 new ES unit tests + 125 integration incl.
  10 new Step 11 stdio tests against a loopback stub mimicking
  the ES REST API), `cargo clippy --release --all-targets`
  clean, `cargo fmt --check` clean, `npm run typecheck` and
  `npm run build` clean; `scripts/step11-verify.mjs` (engine
  checklist + headless-Electron CDP checks, 0 failures) —
  status honesty, configure/probe, index on create/update/
  delete incl. soft-delete removal, both indexes maintained,
  rebuild identical, permission-aware results via ES, redaction
  fail-closed, ranking (title outranks body), degrade + recover
  with the pending queue, configure validation + `search:admin`
  gating, audit chain valid. Screenshots in
  `docs/screenshots/step11/` (search via ES, status page ES
  card, degraded search with the D-10 banner — dark, 1440).
  Migration tests cover fresh DB → v13 and Step 10 DB → v13.
- **Defects found and fixed:** (1) `reconcile_es` counted
  numbered records (e.g. `INC-000001`) as missing but never
  re-indexed them — it stored the UUID where `build_document`
  looks records up by source id (caught by the reconcile
  test); (2) after recovery the pending queue stalled on a
  backoff computed while the cluster was down — probe success
  now resets pending rows to due immediately; (3) cached
  per-type ES counts went stale after ordinary mirroring — now
  recomputed from the ES version table after every successful
  mirror upsert/delete; (4) the mapping unit test asserted the
  wrong JSON path (`mapping["dynamic"]` instead of
  `mapping["mappings"]["dynamic"]` — a test bug, not an engine
  bug); (5) clippy `type_complexity` ×2 (type aliases),
  `for_kv_map`, dead-code `results` helper and a
  `while_let_loop` in the Step 11 tests; (6) the 6 ES methods
  were missing from the `MoleculeApi` interface in
  `src/shared/ipc.ts` (8 typecheck errors); (7) ureq 3's typed
  request builders (GET/DELETE `WithoutBody` vs PUT/POST
  `WithBody`) and `StatusCode` vs `u16` handling.
- **What could NOT be verified:** any live-cluster behaviour —
  Docker is not available in this sandbox, so no real
  Elasticsearch/OpenSearch cluster ran here; the provider was
  tested only against loopback stub HTTP servers (same approach
  as Steps 7/8). Live-cluster verification (Model B `docker
  compose up`, real indexing, real degrade behaviour, real
  cold-start/RSS/index-size measurements for the S-18
  ceilings) is pending on the user's Fedora host — the exact
  host steps are in the Step 11 doc §7. Real-ES fuzzy matching
  and phrase scoring are likewise unverified (stub-approximated
  only). No S-18 figure is published as fact; all ceilings
  remain unmeasured.
- **Open items from Step 11 (not decided here):** OPEN-11-1 —
  licence sign-off: (a) ship Model B with Elasticsearch 9.5.7
  under Elastic Licence 2.0, or (b) switch Model B to
  OpenSearch 3.10.1 under Apache 2.0; OPEN-11-2 — live-cluster
  verification on the host (compose up, real indexing, real
  degrade, S-18 measurements). OPEN-9-1 unchanged.

## What ITSM Step 12 changed (advanced intelligence)

Step 12 builds advanced intelligence on the Step 9
foundation + Step 10 prototype harness (new
`rust/src/itsm_step12.rs`, ~1,400 lines, schema migration
v14, 12 new IPC methods, no new permission — existing
`intel:admin` covers all privileged Step 12 operations, and
no new crates were added), still under `apiVersion: "1"`.
Full detail lives in
`docs/itsm/MOLECULE_ITSM_STEP12_ADVANCED_INTELLIGENCE.md`.
**No live Laya inference ran in Step 12** (OPEN-9-1 still
open): no ONNX graph loaded, no `LayaEngine` constructed,
no ONNX/Laya crate added. The rules provider stays the
active provider; Laya/ONNX comparisons and calibrations are
verified as honestly `blocked`, never faked.

- **Triage classification (S-14 second use case):**
  `incident.classification` is live on the rules provider
  with the same read-only, never-auto-apply,
  abstention-first rules as duplicate detection. The held-out
  Step 9 fixture reproduces the baseline (macroF1 ≈ 0.857,
  abstention 1/7). Feedback never auto-applies: the source
  record is unchanged by a review.
- **Feedback-driven improvement (`intel.feedback.summary`):**
  per-use-case and per-model aggregates, new-feedback-since-
  last-evaluation counts, and advisory recommendation text
  only — it changes nothing. Verified: feedback before an
  evaluation shows 0 new since; feedback after it shows 1
  new since with a recommendation to re-run evaluation.
- **Model comparison (`intel.compare.run/.list/.get`):** every
  provider runs over the same held-out dataset through the
  shared Step 9 harness, with identical metrics and margins
  against the rules baseline (rules margin 0 by
  construction). Not-configured providers are recorded
  `blocked` with NULL metrics/margin. Verified: CM-000001 —
  rules completed, headline F1 0.857, margin 0.000, passed,
  7 rows; `laya-onnx` and `onnx-local` blocked.
- **Calibration fitting (`intel.calibration.fit/.list/.get`):**
  temperature scaling over a grid (T ∈ {0.25…4.0})
  minimising 5-bin ECE, fitted only on calibration-split
  datasets (S-20), never held-out. Classification is
  `not-applicable` (rules carry no confidence); a
  not-configured provider is `blocked`. A fitted
  calibration is a recorded analysis artifact only — it is
  never applied to live decisions. Verified: CAL-000001 —
  temperature 2, ECE 0.175 → 0.079, 6 rows, 5 bins.
- **Change-risk gate verdict
  (`intel.changerisk.gate/.list/.get`):** evaluates the S-14
  gate against real data and records the verdict. On a fresh
  database the verdict is `refused` (GV-000001): all three
  conditions unmet — 0 closed changes (30 required), 0 passed
  evaluations, 0 fitted calibrations / 0 abstained decisions.
  Recording a verdict never un-gates the use case
  (OPEN-12-1).
- **Per-use-case thresholds
  (`intel.usecase.thresholds.get/.set`):** stored on the
  use-case row (source of truth); evaluations default to
  them; the rules provider reads `minSimilarity` /
  `maxCandidates` / `minKeywordHits` from the row. Verified:
  `minKeywordHits` 2 makes a single-stem classification
  abstain; back to 1 it proposes again.
- **Wiring:** the `intel` event consumer now generates BOTH
  use cases per new incident (one `proposed` decision per
  event + use case, idempotent; abstentions store nothing) —
  a BGP twin gets 2 decisions, re-dispatch still 2, a
  dissimilar incident 0. The IncidentDetail contextual
  intelligence panel (UI spec §4) surfaces both suggestion
  types read-only. The Decision Intelligence page gains the
  "Advanced intelligence (Step 12)" card (Admin-only).
  Model rollback is exercised end to end
  (v1.1.0 → activate → rollback to v1.0.0).
- **Verification:** `cargo test --release` 226 passed, 0
  failed; clippy / fmt / typecheck / build clean.
  `node scripts/step12-verify.mjs` — 82 checks, 0 failures
  (61 engine + 21 headless-Electron CDP), 4 screenshots in
  `docs/screenshots/step12/`, all visually checked.
  `step9/10/11-verify.mjs` re-run with 0 failures.
- **Open items from Step 12 (not decided here):**
  OPEN-12-1 — un-gating is a separate future approved step
  (a `met` verdict does not un-gate; the gate's evaluation
  condition cannot currently be satisfied because
  evaluation refuses gated use cases); OPEN-12-2 — Step 12
  defaults await user confirmation (`minHistoryPerClass`
  30, threshold defaults). OPEN-9-1, OPEN-9-2, OPEN-9-3,
  OPEN-11-1, OPEN-11-2 unchanged.

## What ITSM Step 13 changed (hardening + packaging evaluation — FINAL step)

Step 13 hardens the whole build (Phases A–D + Steps 2–12) and
evaluates packaging (D-22). Schema migration v15, 5 new IPC
methods (`auth.me`, `auth.adminResetPassword`,
`auth.adminResetMfa`, `users.delete`,
`aaa.securityEvents.acknowledge`), no new crates, no new
permission — existing `user:admin` / `audit:read` /
`aaa.intent:read` cover the new operations. Full detail lives
in `docs/itsm/MOLECULE_ITSM_STEP13_HARDENING.md`; the
packaging evaluation lives in
`docs/itsm/MOLECULE_ITSM_PACKAGING_EVALUATION.md`.

- **DEK fail-closed (D-17):** `load_dek` no longer silently
  mints a fresh key when stored key material is corrupt or
  unreadable — that destroyed access to every encrypted
  secret. Startup now refuses with a clear error; a fresh key
  is minted only when no key material exists anywhere. DEK
  rotation itself stays deferred by user decision (D-17).
- **Last-admin role-removal guard (A-D1-adjacent):**
  `users.update` now refuses removing the Admin role from
  the last active admin (status changes were already
  guarded); the same guard covers suspend/disable and
  delete.
- **`auth.me` implemented:** session refresh is now a real
  re-fetch (username/roles/permissions/MFA/status), not
  best-effort.
- **`users.delete` implemented:** self-delete and
  last-admin delete refused; hard delete with sessions
  revoked; audit rows survive (the deleted username stays
  readable in the trail).
- **Password-change-required + secure recovery:** login with
  a temporary password returns `passwordChangeRequired`
  with a single-use pending session (no session, no
  `login_succeeded` event); the change completes sign-in,
  or a fresh MFA pending session when MFA is enabled. A
  flagged live session may only change its password or log
  out. Admin-assisted reset IS the recovery flow (no mail
  channel): `auth.adminResetPassword` (audited,
  session-revoking, forces change on next login) and
  `auth.adminResetMfa` (clears enrolment; the user
  re-enrols). The Recovery page no longer simulates a
  code-based reset that does not exist. New
  Change Password page (`/change-password`).
- **Security-event acknowledge:** triage marker with who /
  when; the gate mirrors the list gate (`audit:read` or
  `aaa.intent:read`), so a read-only user can acknowledge
  and a user with neither permission cannot.
- **Heartbeat / watchdog (A-D5):** `app.ping` every 30 s
  while ready (5 s timeout); a missed heartbeat kills the
  wedged child first, then one automatic restart, then the
  honest down state.
- **Log rotation (D-20):** engine log rotates at 10 MiB,
  keep 5 files (`src/main/log-rotation.ts`); rotation never
  touches the audit chain.
- **Verified live:** lockout expiry wall-clock (1-minute
  lockout, ~61 s wait); log-redaction adversarial test
  (fake token / `Authorization:` header /
  recovery-code-shaped string in an incident description
  appears in no stderr line, outbox payload, or audit row);
  1000-incident performance smoke (creates in 653 ms,
  full list paged in 207 ms); deleted incident leaves the
  search index; deleted user's audit rows retained.
- **Packaging evaluation (D-22): RECOMMENDATION — adopt
  electron-builder v26, Linux-first (`dir` + `AppImage`,
  `rpm` secondary).** Trial `--linux dir` build succeeded
  (305 MB unpacked; engine binary real +x at
  `resources/engine/`, answers `app.ping`; packaged app
  boots and renders the login page). Two follow-ups are
  required before any release: a bridge change (engine
  lookup in `process.resourcesPath` — the packaged app
  currently starts with the engine down) and a config
  refinement (stop duplicating the engine inside
  `app.asar`). No packaging dependency was added and no
  release was cut.
- **Verification:** `cargo test --release` 240 passed, 0
  failed; clippy / fmt / typecheck / build clean.
  `node scripts/step13-verify.mjs` — 95 checks, 0 failures
  (engine + log rotation + headless-Electron CDP + wedge
  test), 3 screenshots in `docs/screenshots/step13/`, all
  visually checked. Step 7–12 verify scripts re-run
  engine-only with 0 failures (37 + 108 + 51 + 39 + 47 +
  61).
- **Open items from Step 13 (not decided here):**
  OPEN-D22-1 release wiring (bridge `resourcesPath`
  change + config + Fedora host trial); OPEN-D22-2
  `AppImage`/`rpm` not trial-built on Fedora;
  OPEN-D22-3 signing (unsigned initially);
  OPEN-D22-4 builder dependency weight;
  OPEN-D22-5 auto-update not enabled. Residual risks
  R-13-1–R-13-5 (audit truncation undetectability,
  audit-outside-transaction pattern, no DEK rotation,
  no live-tenant/host verification, OPEN-12-1 un-gating).
  See the consolidated register below.

## What ITSM Step 14 changed (workflow engine foundation + UI)

Step 14 adds the workflow engine: versioned, event-triggered
multi-step workflows that drive the *existing* engine
operations (one code path, permissions enforced once). Schema
migration v16, 15 new `workflow.*` methods, 3 new permissions,
20 new `molecule.workflow.*` event types, 9 seed definitions.
No new crate, no listener, no Python. The renderer UI landed
with the engine in the same step (Step 14 UI pass, 2026-12-02):
`src/shared/ipc.ts` + `src/preload/preload.ts` +
`src/renderer/lib/webBridge.ts` carry all 15 methods (358 total),
`src/renderer/lib/step14.ts` holds the labels/NEVER-list/honesty
helpers, and two pages (`/app/workflows`, `/app/workflow-instances`)
wire them. Full detail lives in
`docs/itsm/MOLECULE_ITSM_STEP14_WORKFLOW.md`.

- **Engine:** synchronous `WorkflowEngine` trait
  (`start`/`signal`/`cancel`/`describe`) in
  `rust/src/workflow.rs`; instances pin their definition
  version; definitions are immutable once instances exist
  (update mints a new version); permission checked per step
  at run time; unsupported constructs return
  `UNSUPPORTED_CAPABILITY`.
- **Outbox consumer `"workflow"`:** workflows trigger from
  the outbox with per-aggregate ordering; Kafka mirrors
  workflow events outward (`molecule.workflow.events.v1`,
  keyed by instance id) and is never on a workflow's
  critical path. Idempotent start by
  `(definition_id, trigger_event_id)` — a redelivered trigger
  returns the existing instance and emits
  `trigger_skipped_duplicate`, never a second instance.
  ECA action `workflow.start` launches workflows from
  existing rules (unknown/disabled definition = refused with
  a clear error, recorded in `eca_rule_runs`).
- **Service identity `system:workflow`** (modelled on
  `system:eca`): fixed permission set
  (`itsm.change:read`, `itsm.change:write`, `itsm.sla:read`
  only). NEVER list enforced at save time AND dispatch time
  (audited as rule `workflow.never-list`): approve,
  decideApproval, verify, recordExecution, secrets
  read/rotate, AAA writes — R2/R3 are structural (no approve
  or verify action exists).
- **Delegated execution (DECIDED W2):** device execution is
  NOT granted to `system:workflow`. Execution runs under a
  delegation recorded on the instance (eligible human
  executor: `itsm.change:execute` + `aaa.apply:request`,
  specific change, expiry); `relay.job.submit` validates the
  delegation at dispatch time and FAILS CLOSED (refuse the
  step, audit `workflow.delegation.refused`) if any check
  fails. There is no real Relay in Step 14: the step
  validates and then REFUSES with `RELAY_NOT_IMPLEMENTED`
  and never writes execution evidence. The simulated Relay
  lives only under `#[cfg(test)]`, labelled SIMULATED in
  every result, unreachable from production RPC. No simulated
  success anywhere in production.
- **Restart recovery:** on startup, non-terminal instances
  are scanned, stale step leases expired, uncertain steps
  marked `state-check`, `resumed_after_restart` emitted (same
  transaction, idempotent). `workflow.checkStep` is the only
  way past `state-check`; `workflow.advance` refuses while a
  step is in `state-check` — never a blind re-execute.
- **Seed workflows (9):** standard change execution,
  emergency change, approval escalation, scheduled config
  backup, discovery run per Relay Group, Relay enrollment
  approval, failed-verification recovery, SLA breach
  follow-up, drift remediation proposal (never auto-applies).
  Steps referencing not-yet-built capabilities (render, relay
  execution, discovery) refuse honestly at run time, never
  silently skipped. Note: `wf-sla-breach-followup` fires on
  the same `itsm.sla.breached` event as ECA seed rule 2, so a
  breach now produces two legitimate notifications — one
  from `system:eca`, one from `system:workflow` (the Step 5
  test was scoped to the ECA actor for that reason).
- **Method-count correction:** the recorded "201 JSON-RPC
  methods" for the Steps 2–13 engine was wrong — it was the
  lowercase-only subset of a case-sensitive count, dropping
  every camelCase name. Re-counted at baseline commit
  `8800c6d`: 343 methods. Step 14 adds 15 → **358 total**.
- **UI (Step 14 UI pass, 2026-12-02):** Workflows page
  (`/app/workflows`, ITSM nav section, `workflow:read`): definitions
  list (id, name, version, enabled, trigger event type, step count,
  created by/at) with enable/disable, create-definition dialog (id,
  name, trigger event type from the registered-event list, condition
  JSON, steps editor with key/type/params/maxAttempts — only the
  engine's supported action types are offered; NEVER-list types are
  refused with rule `workflow.never-list` named), edit (always mints
  a new version), start-instance dialog (optional trigger event id,
  input JSON, delegation trio), and detail (steps, compensation,
  versions, instances of the definition). Workflow Instances page
  (`/app/workflow-instances`): instances list with status filter and
  search, detail with steps/timers/signals, delegation card
  (executor, change, expiry, fail-closed meaning), and the timeline
  built from `molecule.workflow.*` events for that instance.
  Instance actions: signal (name + payload), cancel (reason +
  type-the-instance-id to confirm), processTimers, advance (disabled
  with the reason while a step is in `state-check`), checkStep
  (`completed` / `failed` / `retry` — the engine has no "skip", so
  the UI offers none — with the "never a blind re-execute"
  explanation). Honest states throughout: `relay.job.submit` shows
  "Relay not implemented — no real Relay yet (Step 15+)" and never
  renders execution evidence; `automation.render` shows "not
  supported until Step 17"; `human.task` shows "deferred"; an
  instance failed on a relay step shows `RELAY_NOT_IMPLEMENTED`,
  not a success. Approver holds no workflow permission, so both
  pages show the honest "no permission" state for that role, not an
  empty list; engine `PERMISSION_DENIED` answers surface via the
  error toast. Verification: `npm run typecheck` clean, `npm run
  build` clean — renderer bundle 1,075.73 kB (263.73 kB gzip), up
  from the 1,031.35 kB (253.13 kB gzip) baseline at `4d5dac8`
  (+44.38 kB, +10.60 kB gzip for the two pages + lib); `node
  scripts/step14-verify.mjs` 57/57; `bash scripts/docker-check.sh`
  2 passed, 0 failed; web-bridge smoke (14 checks over the real
  `/api/rpc` path: list/get/create/start/timer/duplicate/describe/
  processTimers/health) all passed. No logged-in click-through of
  the new pages in Electron yet — same standing note as Steps 2–13.
- **Verification:** `cargo test --release` 259 passed, 0
  failed (106 unit + 153 integration, incl. 9 new workflow
  unit tests and 8 new stdio integration tests); clippy 0
  warnings; fmt clean. `node scripts/step14-verify.mjs` —
  57 checks, 0 failures. UI verification is in the UI bullet above.
  Defects found and fixed during verification: the loop guard swallowed
  redeliveries as loops (guard now checks causation-chain
  ancestors only); a refactor edit leaked into
  `decide_approval`/`revoke_approval` (reverted, diff
  re-checked).
- **Open items from Step 14 (not decided here):**
  OPEN-14-1 payload-only notification recipient resolution;
  OPEN-14-2 no delegate/rotate-delegation method;
  OPEN-14-3 tz-aware `wait.window` awaits the chrono-tz
  decision; OPEN-14-4 no `itsm.change.rollback` compensation
  action. Live end-to-end relay execution awaits a real
  Relay (Step 15+). See the consolidated register below.

## Consolidated open-items register (end of the Steps 3–14 roadmap)

Everything still open when the roadmap ends. Each item was
checked against its source before being carried forward;
nothing was closed without evidence. Phase C items that
Step 13 closed are struck through in the "Known Phase C
open items" section below, not deleted.

- **OPEN-9-1** — no `ort`/ONNX/tokenizer crate; no live Laya
  inference. Laya production wiring needs the second explicit
  approval after prototype evaluation.
- **OPEN-9-2** — per-use-case evaluation thresholds are Step 9
  defaults; user confirmation welcome.
- **OPEN-9-3** — model approval reuses the approvals *pattern*
  via `intel.model.approve`, not the `aaa.approvals.*` table.
- **OPEN-11-1** — ES licence sign-off: ship Model B with
  Elasticsearch 9.5.7 under ELv2, or switch Model B to
  OpenSearch 3.10.1 under Apache 2.0. Model B is not
  shipped/approved.
- **OPEN-11-2** — live-cluster verification pending on the
  host (Model B `docker compose up`, real indexing, degrade
  behaviour, S-18 measurements — no S-18 figure is published
  as fact).
- **OPEN-12-1** — un-gating is a separate future approved step
  (a `met` verdict does not un-gate; the gate's evaluation
  condition cannot currently be satisfied because evaluation
  refuses gated use cases).
- **OPEN-12-2** — Step 12 defaults await user confirmation
  (`minHistoryPerClass` 30, eval/behavioural thresholds).
- **OPEN-7-1** — no TLS client crate; `https:` refused; real
  (non-loopback) platform connections need an approved
  TLS-capable HTTP client crate (e.g. ureq + rustls).
- **OPEN-7-2** — built-in role grants do not auto-seed on
  upgrade.
- **OPEN-7-3** — outbox DLQ has no per-instance column; health
  reports DLQ as a global total with scope named.
- **OPEN-7-4** — no outbound send path in Step 7 (inbound
  poller only; reverse transformation exists as dry-run
  preview).
- **OPEN-7-5** — OpenAPI URL fetch not implemented
  (paste-only).
- **OPEN-8-1** — Helix AR-JWT in-engine login + refresh not
  built (operator-obtained token stored as an engine secret);
  SMAX version pin still gated (S-08); S-06/S-07 conditionals
  await a tenant test; ManageEngine Cloud `authtoken`
  acceptance unverified; Jira approvals decision payload
  shape to confirm; Ivanti field names are a starting
  template; SolarWinds pagination params unverified.
- **OPEN-13** — Kafka client crate pick (rdkafka 0.39.0,
  needs approval); Kafka producer is a separate scope.
- **OPEN-9** — `events:manage` choice (separate if
  implemented; replay/destructive never implicit).
- **Step 2 / matrix items (direction resolved 2026-12-01,
  implementation still open):** Approver has no
  `itsm.incident:read` (matrix OPEN-8); Approver
  `itsm.change:read` companion grant needs confirmation;
  `change:approve` vs `itsm.change:approve` distinct;
  high-risk for R2 = high/critical; emergency freeze
  override; 24 h retrospective-approval default; ECA expiry;
  closed-reopen semantics; chrono-tz approval; catalog
  conditional fields do not round-trip; CMDB scope note;
  pause accounting whole-minute truncation;
  same-transaction kill-mid-write crash test not performed;
  Kafka 10-attempt exhaustion not wall-clock driven;
  notification Kafka topic decision.
- **Phase D / Step 2–6 items still open:** policy/config
  "proposed defaults" vs blank fields preference;
  engine ignores per-user email and per-user MFA policy
  (MFA by role via the auth policy); MFA-required roles are
  flagged, not hard-blocked at login; client secret rotation
  is engine-generated (secret returned/shown exactly once).
- **Step 13 items:** OPEN-D22-1–OPEN-D22-5 and R-13-1–R-13-5
  (above).
- **Step 14 items:** OPEN-14-1 — notification recipients
  resolve from the triggering event payload only; no
  record-based recipient resolution yet. OPEN-14-2 — no
  dedicated delegate/rotate-delegation method or
  `delegation_granted` event; delegation is supplied at
  `workflow.start` time only. OPEN-14-3 — full tz-aware
  `wait.window` evaluation awaits the chrono-tz decision.
  OPEN-14-4 — `itsm.change.rollback` is not a Step 14
  compensation action; live end-to-end relay execution
  awaits a real Relay (Step 15+).
- **Step 14 UI items:** OPEN-14-5 — the brief described checkStep
  outcomes as "retry/skip" but the engine accepts only
  `completed` / `failed` / `retry` (no skip exists); the UI offers
  the engine's three and no skip — a "skip" outcome would need an
  engine change and a user decision. OPEN-14-6 — no logged-in
  Electron click-through of the new pages yet (typecheck + build +
  docker-check headless start + web-bridge smoke only).
- **Step 15 items (design only, 2026-12-02 — no code, no
  migration, no dependency, no worker):** the Relay design
  (one agent contract, two deployments; signed job envelope;
  11 capabilities; inventory-per-job; job lifecycle; offline
  policy; redaction; failure mapping with Netmiko class names
  NOT VERIFIED; render whitelist schema), the Relay threat
  model (MUST-NOT list; credential-in-Python-memory is an
  accepted residual risk, T5), the device model (OPEN-A3 —
  verified against the actual schema; v17 tables PROPOSED),
  the evidence design (OPEN-R5 — content-addressed,
  hash-referenced, append-only; files under the data dir
  recommended), the Python dependency review (versions checked
  live 2026-12-02; nothing approved), and the Python
  packaging analysis (OPEN-P2 — bundled interpreter
  recommended, user decides). Open items: W3 (scheduler), W4
  (notification topic), W5 (`sla_breached` alias), A1 (first
  platform/intent), A4 (drift baseline), R1 (gateway shape),
  R2 (where Core runs), R3 (async stance for the gateway), R4
  (credential delivery), R6 (PKI/rotation/revocation), R7
  (Windows/gNMI/Redfish), P2 (packaging), P3/P4 (per-package
  approvals). Step 16 (local Relay implementation) is blocked
  on P1/P2/P3 approvals + the A1 pick. The `relay.job.submit`
  refusal (`RELAY_NOT_IMPLEMENTED`) still stands — there is
  still no real Relay.
- **Kafka event catalogue expansion (2026-12-02, migration v17
  taken):** registry 168 → 349 (181 new §4 registrations; 4
  audit drops not registered), topics 11 → 17 (sync, catalog,
  knowledge, customfields, notifications, webhooks), 9 newly
  wired emissions, 153 §5 entries catalogue-only in
  `rust/event_catalogue.json` (502 entries total). Relay Step
  16's migration becomes v18. Still open: the §5 domain gate
  (state-machine approval before any §5 domain is built),
  retention classes as approved policy (catalogue values are
  recommendations), and the Kafka producer itself (OPEN-13
  unchanged — no producer, no broker, no rdkafka).

## What is implemented vs explicitly not-implemented

Implemented (real, against the Rust engine): first-admin setup with
MFA + recovery codes shown once; login (wrong/right, lockout after 5
failures); TOTP MFA + recovery-code MFA; users/roles/sessions CRUD and
revocation; auth policy; AAA policies; approvals with separation of
duties; TACACS+/RADIUS configuration, client registry (secrets
encrypted, returned once, never in lists), server groups, accounting
records; audit log with hash-chain verification; access decisions;
security events; secrets metadata; settings; health; engine lifecycle
(start/health-check/stop/restart-on-crash with honest UI state).
ITSM Steps 2–13 (incidents, changes, problems, requests, CMDB,
catalog, SLA, knowledge, approvals, shared events, search, adapters,
intelligence, hardening) and Step 14 (workflow engine foundation:
versioned definitions, outbox consumer, `system:workflow` identity,
delegated execution, restart recovery, 9 seed workflows, plus the
Workflows and Workflow Instances pages). Step 15 (2026-12-02) is
design docs only: the Relay design, Relay threat model, device
model (OPEN-A3), evidence design (OPEN-R5), Python dependency
review, and Python packaging analysis — no code, no migration,
no dependency, no worker; see
`docs/itsm/MOLECULE_ITSM_STEP15_RELAY_DESIGN.md` and the
roadmap's Step 15 entry.

Explicitly NOT implemented (shown disabled with an explanation, never
simulated): the **TACACS+ and RADIUS protocol servers** — health
reports both as `not-implemented`; the config pages store configuration
and the client registry only, and say so. The secret store reports
`degraded` on hosts without an OS keyring/secret service (the DEK
then lives in a `0600` key file) — that is the engine's honest
fallback, not a failure. Also not implemented in this phase (engine
has no methods for them): user deletion, per-user MFA enroll/reset,
security-event acknowledgement, password recovery via recovery code
(recovery codes work as an MFA method at sign-in, but cannot reset a
password), per-user email / per-user MFA policy fields, and
`auth.me` session refresh. Also not implemented: a real Relay —
`relay.job.submit` refuses honestly (`RELAY_NOT_IMPLEMENTED`)
and writes no execution evidence; the workflow UI (Step 15);
`automation.render` (until Step 17) and `human.task`
(UNSUPPORTED_CAPABILITY at run time).

## What Phase B changed (over Phase A)

- **Navigation** — all 24 routes reachable with active highlighting and
  working back/forward; unknown routes show an honest "Page not found"
  with a safe action back to Overview; sidebar collapse persisted, with
  a transient narrow mode at ≤1100px that never overwrites the preference;
  arrow-key navigation in the sidebar; `color-scheme` set per theme so
  native controls render correctly in both themes.
- **Reusable components** (`src/renderer/components/`, API reference in
  `src/renderer/components/README.md`) — themed `Select`/`Textarea`,
  `SearchField`, `FilterBar`/`FilterSelect`, focus-trapped `Dialog`,
  `ConfirmDialog` (incl. type-to-confirm), `ValidationSummary`,
  `Pagination`, toast actions/dismiss, keyboard-navigable `Tabs`,
  loading `Button` state. `DataTable` now supports filters, column
  visibility, row selection with contextual actions, a loading state,
  and a "No matching results" state with a clear action — without
  breaking its Phase A props.
- **Forms and validation presentation** (`src/renderer/lib/forms.ts`) —
  `useForm` (validate-on-blur/submit/live re-validation), validators,
  `useUnsavedChanges` (dirty tracking + discard confirm + `beforeunload`
  prompt). Every form (login, MFA, recovery, first-admin, user/role
  create-edit, policy forms, TACACS+/RADIUS config, client/group forms,
  secret forms, settings) uses it: inline errors, required indicators,
  field explanations, validation summaries that focus the failing field,
  ConfirmDialog for destructive actions. Validation is presentation only;
  the Rust engine remains the enforcer (Phase C).
- **Tables, filtering, search** — every data table has working
  client-side sorting, filtering, search, pagination, column visibility
  where useful, and row selection where safe. In the default build the
  tables show honest empty states (the stub bridge returns empty lists);
  in design-preview mode each table shows small labelled synthetic rows
  ("Design preview data — not real operational data") so the interactions
  are demonstrably working.
- **Loading and error states** — every page wires loading (skeleton),
  empty, error (bridge message verbatim + Try again), unavailable
  (backend not installed, with a safe recovery action), and
  permission-denied states to bridge results.
- **Responsive layouts** — verified at 1024/1280/1440/1920px: no
  horizontal overflow of the workspace at any size; tables scroll inside
  their cards with sticky headers; long forms are grouped into
  tabs/sections.

## What Phase A contains

- **Design system** (`src/renderer/styles/tokens.css`) — the spec §3 tokens
  exactly as specified: dark navy `#111C2D` shell, `#1B2A3E` secondary,
  `#26374C` elevated, primary action `#3686D8`, light workspace `#E8EDF3`,
  white `#FFFFFF`, primary text `#192B40`, secondary text `#8495A9`,
  healthy muted green `#183C35`. Accessible muted amber `#9A6B0F` and muted
  red `#B3261E` were chosen for warning/critical (lightened to `#D9A441` /
  `#E57373` in the dark theme). Dark, light, and system themes — real,
  separate token sets, not colour inversion.
- **Login (UI-01)** — two-section layout (branding + topology graphic /
  sign-in form), all 14 login states as real UI states.
- **MFA verification (UI-02)** — separate screen, TOTP + recovery code.
- **First-run administrator setup (UI-03)** — password strength, optional
  MFA, recovery codes shown once.
- **Secure recovery flow** — request → code → reset, with an honest
  "not configured" state while there is no backend.
- **Main shell (UI-04)** — collapsible sidebar with the spec's AAA
  navigation, top bar, theme selector, notifications, user/session menu.
- **AAA overview (UI-05)** — summary cards, auth activity, service health,
  security alerts, recent audit activity. Values come from the bridge; with
  no backend they show "Unavailable", never invented numbers.
- **Management screens (UI-06–UI-24)** — Users, Roles & Permissions,
  Authentication Policies, Sessions, MFA Management, TACACS+ and RADIUS
  dashboards/configuration, Server Groups, AAA Policies, Network Device
  Clients, Accounting, Audit Logs, Security Events, Access Decisions,
  Secret References, Service Health, Approvals, Settings. All are designed
  screens wired to the same bridge, showing honest empty/unavailable
  states. No fake users, sessions, or audit events.

## Architecture (spec §2)

| Component | Responsibility |
|---|---|
| Electron main process (`src/main/`) | App lifecycle, engine sidecar management, IPC handlers |
| React + TypeScript renderer (`src/renderer/`) | User interface only |
| Preload bridge (`src/preload/preload.ts`) | Only explicitly exposed operations (`window.molecule`) |
| Rust AAA engine (`rust/`) | Authority for auth, authz, policy, accounting (see `rust/ENGINE_READY.md`) |
| SQLite / OS credential store | Owned by the engine: single `molecule.db` (WAL, `0600`, dir `0700`); DEK via OS keyring or an honestly-reported `0600` key-file fallback |
| Python SDK | **Not built yet** |

Typed, versioned IPC contracts live in `src/shared/ipc.ts` (JSON-RPC-shaped,
`apiVersion: "1"`). The renderer never touches a database or secrets
directly, and contains no auth/authz logic: every privileged call goes
through the bridge to the engine, which enforces all 13 permissions.
The login response carries `permissions[]`, which drives what the UI
enables/disables — presentation only, never the authorization mechanism.

## Run

Requires Node ≥ 20 and the built engine (`rust/target/release/molecule-engine`,
built with `cargo build --release` in `rust/`).

```bash
npm install
npm run dev        # Vite renderer + Electron (dev; engine from rust/target/release/)
npm run build      # typecheck + production build into dist/ + copy engine to dist/engine/
npm start          # run the production build (spawns the sidecar engine)
npm run typecheck  # tsc for renderer + main/preload
```

Engine data directory: `MOLECULE_DATA_DIR` env var, else
`app.getPath('userData')` (e.g. `~/.config/molecule` on Linux). The
engine binary path can be overridden with `MOLECULE_ENGINE_PATH`.
On first launch with an empty data directory the app routes to
first-admin setup — there is no default administrator and no public
self-registration.

## Design preview mode (visual review only)

Preview is a **build-time** flag for the renderer and a runtime flag
for the main process — both must be set, so build and run with it:

```bash
VITE_DESIGN_PREVIEW=1 npm run build
VITE_DESIGN_PREVIEW=1 npm start
```

In preview mode the engine is **not spawned**; the bridge answers the
honest stub (`AUTH_SERVICE_UNAVAILABLE` for auth, empty lists, service
health `not-configured`), the login page offers an "Enter design
preview" button and a state switcher for all 14 login states, and
every screen carries a visible banner: **"Design preview — no backend,
not authentication."** Preview mode creates no users, sessions, or
services and shows no fake operational data — management screens show
labelled preview rows solely so table interactions can be demonstrated.

**The default build (no flag) never shows authenticated content without
a backend**: shell routes redirect to the login page, and a fresh
instance routes to first-admin setup.

## What is NOT built yet

- TACACS+/RADIUS protocol servers (config + client registry only, by
  design for this phase — see above)
- Vendor device adapters (explicitly out of scope for this phase)
- Python SDK (PyO3 / JSON-RPC over IPC)
- Packaging/installer (electron-builder or similar — not yet chosen)

## Dependencies

Deliberately minimal, all bundled, all with permissive licences:

| Dependency | Licence | Why |
|---|---|---|
| Electron `^37` | MIT | The application shell (spec-mandated) |
| React + React DOM `^18.3` | MIT | Renderer UI (spec-mandated) |
| Vite `^6` + `@vitejs/plugin-react` | MIT | Renderer build/dev server |
| TypeScript `^5.7` (+ `@types/*`) | Apache-2.0 | Type safety across main/preload/renderer |

No Postgres, Redis, Keycloak, Vault Server, Temporal, Docker, UI
framework, router, or state library. Routing is a small hash router in
`src/renderer/lib/router.ts`; tables, dialogs, toasts, and forms are
hand-built components in `src/renderer/components/`. No new runtime
dependencies were added in Phase C (Electron side). Rust crates are
listed in `docs/CRATE_REVIEW.md`.

## Verification (Phase D, in this sandbox)

Phase D verified the Phase C app against the real Rust engine in four
parallel tracks (navigation/forms/themes; auth/sessions/RBAC; service
status/error states/keyboard; leak audit + audit chain + baselines),
then a fix pass for the defects found. All tracks used fresh throwaway
data dirs and headless Electron under Xvfb (CDP-driven); evidence
screenshots are in `docs/screenshots/phase-d/` (`a-*`, `b-*`, `c-*`,
`d-*` from the tracks, `fix-*` from the fix pass). Full track reports
were kept in the coordinator's working notes; the summary below is the
record in this repo.

Per-item results (spec §29 Phase D):

1. **Navigation — PASS.** All 21 shell routes + login/MFA/first-admin/
   recovery reachable via sidebar and direct hash, correct active nav
   and titles, back/forward work, unknown route shows an honest "Page
   not found", sidebar collapse persists across reload + relogin, zero
   full-page reloads (`Page.frameNavigated`/`loadEventFired` = 0).
2. **Forms — PASS (4 defects found, all fixed).** Every form tested
   empty/invalid/valid against the real engine; inline errors and
   validation summaries confirmed; destructive confirmations (incl.
   type-to-confirm for server groups) and unsaved-change warnings work.
3. **Authentication states — 12 PASS, 2 NOT IMPLEMENTED.** All 14
   states were attempted for real: initial, empty-field, invalid
   credentials, account locked (5 failures → `ACCOUNT_LOCKED`),
   account disabled, auth service unavailable (engine killed twice),
   MFA required/verification/invalid code, recovery-code verification
   (first use ok, second use refused), session expired (idle expiry
   verified for real with a 1-min policy), first-admin setup. NOT
   IMPLEMENTED: password-change-required (no engine path returns it)
   and the secure recovery flow (no engine endpoint; `/recovery`
   honestly says "not configured"). Recovery codes work as an MFA
   method at sign-in.
4. **Role and permission restrictions — PASS.** Permission sets from
   real logins match the spec exactly (Admin 13, Operator 4,
   Read-Only 3, Approver 4). Restricted actions were attempted via the
   UI **and** via direct stdio JSON-RPC with each role's session —
   the engine refuses (`PERMISSION_DENIED`), not just hidden buttons.
   Self-approval refused by the engine and disabled in the UI;
   role-change revokes the user's old session (`SESSION_EXPIRED`).
5. **Session management — PASS (absolute expiry not verified).**
   Login/logout round-trip, real sessions list, revoke-one and
   revoke-all verified; MFA handoff returns a non-empty
   `pendingSessionId`, never `""`. Idle expiry verified for real
   (1-min policy, 70 s idle → `SESSION_EXPIRED`). Absolute (8 h)
   expiry and lockout expiry (15 min) could not be wall-clock tested
   in-session and are recorded as not verified, not claimed.
6. **Service status — PASS.** Health shows engine/database running,
   secret-store degraded (never running; 0600 key-file detail shown),
   TACACS+/RADIUS honestly Not implemented. Engine kill ×2 → honest
   down banner on every route; "Restart engine" recovers the sidecar.
7. **Error and empty states — PASS.** Loading (code-verified only —
   IPC completes within ~1 frame headlessly, so the skeleton was never
   captured on screen), empty, error (with Try again), unavailable,
   and permission-denied states (naming the exact missing permission)
   on every page. Zero backend internals in UI text (no `jsonrpc`,
   `-32601`, stack traces, `AUTH_SERVICE_UNAVAILABLE`).
8. **Keyboard accessibility — PASS (headless only).** Tab order
   verified via CDP on login, a multi-field form, and a table; every
   focused element has a visible 2px outline (0 stops without one);
   Esc closes dialogs; Enter submits; sidebar arrow keys move focus
   without navigating; focus trap holds; ARIA audit clean (0/45
   buttons without a name, 0/9 inputs without a label). No
   real-display keyboard walkthrough or screen reader was available —
   stated plainly, not claimed.
9. **Both themes — PASS.** Dark/light/system on all screens;
   system follows emulated `prefers-color-scheme` both ways; zero
   horizontal overflow on all 21 routes at 1024/1280/1440/1920px.
10. **No sensitive data leaks — PASS.** Static greps: no `console.*`
    in `src/`, localStorage holds only `molecule-theme` and
    `molecule-nav-collapsed`, session held in memory only. Runtime
    (32/32 checks): no password/secret/token/recovery-code in any
    engine response, stderr, toast, error, DOM, or storage; TOTP
    secret + recovery codes appear in exactly one response
    (`setupFirstAdmin`, once-only by design). Audit records contain
    no secrets; denials are recorded. Audit hash chain verifies
    (`valid: true`); after a live SQLite tamper of one audit row,
    `verifyChain` reports `valid: false` with the correct
    `firstBadId`. Baseline regression: `cargo test --release` 5 unit
    + 14 integration pass, clippy clean, `cargo fmt --check` clean,
    `npm run typecheck` clean, Python SDK 23 tests pass; the approved
    crate list is unchanged (all 17 pinned versions match).

Defects found in Phase D and fixed (fix pass re-verified each one;
`npm run typecheck`, `npm run build` (renderer 358.53 kB), `cargo
test --release`, clippy, fmt all clean after fixes):

- **A-D1 (severe)** — sole admin could self-suspend and brick the
  instance. Engine now refuses suspend/disable that would leave zero
  active Admins (`VALIDATION_FAILED`); UI disables Suspend for the
  last active admin. Verified via UI and direct JSON-RPC.
- **A-D2** — no unsaved-change warning on sidebar navigation away
  from a dirty page form. Nav guard wired into sidebar navigation.
- **A-D3** — AuthPolicies/TACACS forms dirty on load; discarding
  reverted real values to proposed defaults. Forms now re-baseline
  after seeding engine values; Reset restores seeded values.
- **A-D4** — client address validator accepted `999.999.999.999`
  and duplicate client names were allowed. IPv4 validation + duplicate
  rejection now enforced in UI and engine.
- **B-D-01** — MFA-required roles could work with no MFA enrolled
  (the `mfaSetupRequired` flag was never read). Shell now shows a
  prominent MFA-enrollment prompt until enrolled (login is still not
  hard-blocked, per the Phase C decision).
- **B-D-02** — expired sessions returned to a bare login form. The
  "Your session has expired" notice is now shown.
- **B-D-03** — engine returned `sessionId: ""` on MFA-required login.
  The field is now omitted entirely (per contract).
- **C-D-C1** — "not installed" wording used when the engine was down
  or running. Copy now distinguishes unavailable/stopped from not
  installed.
- **C-D-C2** — stale data after engine state changes. Pages now
  reload on engine recovery and show the down state on death.
- **C-D-C3** — Overview rendered a permission denial as "No backend
  connected". Denied sections now say "Unavailable — missing
  permission".
- **OBS-1** — bridge never drained engine stderr (latent pipe stall).
  Stderr is now drained to `<userData>/logs/engine.log`.
- **OBS-2** — `audit.verifyChain` appended a row per call. It no
  longer writes an audit row (`checked` is stable across calls).

Could NOT be verified in Phase D: absolute session expiry, lockout
expiry (wall-clock); loading-skeleton appearance (code only);
real-display keyboard walkthrough / screen reader; engine-wedge
trigger (observed once in Track A, never reproduced — see open
items); no live-device or real-host testing.

Open items after Phase D (decisions for the user): A-D5 engine wedge
(single observation, trigger unknown); password-change-required state
and password-recovery flow (no engine endpoint — features needing
design decisions); A-D1 adjacent hazard — removing the Admin *role*
from the last admin via `users.update` is not guarded (only status
changes are); `auth.me` still not implemented; no `users.delete`;
no per-user MFA enroll/reset; no security-event acknowledge (Step 13,
2026-12-01: CLOSED — `aaa.securityEvents.acknowledge` implemented);
policy/
config "proposed defaults" vs blank fields; packaging tool still
unchosen; PyO3 deferred (stdio JSON-RPC Python client instead).

## Verification (Phase C, in this sandbox)

Engine readiness gate: `rust/ENGINE_READY.md` exists (engine agent:
`cargo test --release` 5 unit + 14 integration tests pass, clippy
warning-free, `cargo fmt --check` clean, binary answers `app.ping`).

- `npm run typecheck` — clean (renderer + main/preload), exit 0.
- `npm run build` — clean; renderer bundle 355.78 kB (96.93 kB gzip),
  CSS 20.42 kB; copy-engine step copied the real Rust binary to
  `dist/engine/molecule-engine`.
- **Direct engine smoke test** (Node script over stdio NDJSON against a
  throwaway data dir, `/tmp/molecule-engine-smoke.cjs`, driving the
  exact params the bridge sends): **65/67 checks passed**. The 2
  "failures" were wrong assertions in the script itself, not engine
  bugs — `policies.getAuth` returns camelCase (the script asserted
  snake_case), and `policies.setAuth` with camelCase *did* work
  (`minPasswordLength: 14` in the response). Covered: ping/status,
  `auth.me` → `-32601`, first-admin (10 recovery codes + TOTP),
  wrong/unknown-user → same generic `INVALID_CREDENTIALS`, login →
  `pendingSessionId` + MFA challenge (wrong TOTP refused, real TOTP
  accepted, recovery code accepted once), `users.create` requiring
  `password`, auth-policy get/set, settings map + per-key set (+
  `auth_policy` refused), health states (`engine`/`database`
  `running`, `secret-store` `degraded`, both protocol servers
  `not-implemented`), audit list + `verifyChain` (`firstBadId: null`),
  roles (displayName, builtin-permission change refused, custom
  create/delete), sessions revoke by `id` + revoked session →
  `SESSION_EXPIRED`, TACACS/RADIUS config defaults + set, client
  add (secret returned once) / list (no secret) / rotate (new secret),
  server groups, AAA policies, approvals round-trip (self-approval
  refused `PERMISSION_DENIED`; operator requests, admin approves;
  audit shows the decision), MFA setup/verify/regenerate (password
  required), change-password revoking other sessions only, secrets
  metadata-only create/list/rotate/delete, accounting/decisions/events
  lists, user suspend/reactivate/revoke-sessions, logout revokes,
  lockout after 5 failures (`ACCOUNT_LOCKED`).
- **Headless Electron E2E against the REAL engine** (built app under
  `xvfb-run`, CDP-driven, fresh data dir `/tmp/molecule-e2e-electron`,
  `/tmp/molecule-electron-e2e.cjs`): **26/26 checks passed**.
  First-admin screen auto-shown on a fresh instance; admin created,
  10 recovery codes + TOTP secret shown once; setup completes to the
  login screen; wrong password shows the incorrect-credentials error;
  MFA screen appears; wrong TOTP refused; real TOTP signs in to
  Overview (real user count 1); engine process killed (`kill -9`) →
  honest engine-down banner → "Restart engine" recovers the sidecar;
  Users page lists admin; operator created through the UI dialog;
  Health shows TACACS+/RADIUS "Not implemented", secret-store
  "Degraded", engine "Running"; approval requested through the UI;
  self-approve button disabled for the own request; Audit shows real
  `auth.login` records; "Verify chain" reports valid; Sessions lists
  the active session; TACACS config shows real port 49; sign-out
  returns to login; a recovery code works as the MFA method at
  sign-in. Screenshots in `docs/screenshots/` (`01-first-admin.png`
  … `14-logged-out.png`).
- **Design-preview smoke** (`/tmp/molecule-preview-smoke.cjs`,
  preview build under `xvfb-run`): banner shown, login renders, **no
  engine process spawned**. Note: the renderer's preview flag is
  build-time, so the preview build must be built with
  `VITE_DESIGN_PREVIEW=1`; the real `dist/` was rebuilt afterwards
  and the full E2E re-run against it (26/26).
- Greps: no `console.log` in `src/`; no `console.*` at all in `src/`;
  no hardcoded credentials/secrets in `src/`.

**Bugs found and fixed during Phase C verification:** (1) fresh
instances landed on the sign-in form with no path to first-admin
setup — Login now routes on `firstAdminRequired` (see above); (2) the
bridge returned a per-launch local instance id even when the engine
answered — it now surfaces the engine's stable instance id. Three
E2E-driver issues were harness-only (wrong expected error strings,
dialog-button matching, sign-out behind the Account dialog) — the app
behaviour was correct in each case.

**Could not be verified in this sandbox:** the OS-keyring path for
the secret store (no libsecret/dbus secret service here, so the engine
reports `degraded` with the `0600` key-file fallback — the `keyring`
path will be used automatically on a host with a secret service, e.g.
GNOME Keyring / KWallet, but was not exercised); no packaged
installer was produced; the app was exercised headlessly only (no
interactive click-through on a real display); session expiry by
wall-clock (30 min idle / 8 h absolute) is enforced in the engine and
unit-covered there, but no test waits 30 minutes; no live-device
testing and no TACACS+/RADIUS protocol interop (out of scope by
design).

## Verification (Phase B, in this sandbox)

- `npm run typecheck` — clean (renderer + main/preload), exit 0.
- `npm run build` — clean; renderer bundle 323 kB (88 kB gzip), CSS 20 kB.
- Headless Electron run under Xvfb (`ELECTRON_DISABLE_SANDBOX=1`, as
  root) against a preview build (`VITE_DESIGN_PREVIEW=1`, built to
  `/tmp`, real `dist/` untouched): 16 interaction checks, all passing —
  Users table preview rows (6), search narrowing to exactly 1 row,
  sort ascending/descending, row selection toolbar, New-user dialog
  opening, empty-submit validation (3 errors), Esc closing the dialog,
  login empty-submit validation (3 errors), login with values reporting
  the service unavailable honestly, theme select switching to dark,
  sidebar collapse persisting across reload, audit preview rows (7),
  no horizontal overflow at 1024px (1009/1024) or 1920px (1905/1920).
  Screenshots inspected: Users, Overview (dark, 1920), login validation,
  Roles, Audit, Settings. Representative shots are in
  `docs/screenshots/` (`users-light-1280.png`, `overview-dark-1920.png`,
  `login-validation-1280.png`, `roles-light-1440.png`,
  `audit-light-1280.png`).
- Greps: no `console.log` in `src/`; no hardcoded secrets/credentials;
  no raw `<select className="field-input">` one-offs left in pages (the
  only raw `<select>` is the shell's theme picker, verified readable in
  both themes via `color-scheme`).
- Two interaction checks initially failed in the verification harness
  itself (wrong search term, wrong table cell) and passed on re-check
  with the correct inputs — the app behaviour was correct both times.

**Could not be verified in this sandbox:** no Rust toolchain
(`rustc`/`cargo` absent), so no Rust engine work was attempted; no
packaged installer was produced; the app was exercised headlessly only
(no interactive click-through or physical keyboard walkthrough on a
real display — focus styles and semantic labels are in place, tab order
not live-tested); the error/permission-denied branches are wired to the
typed `ApiError` contract but cannot trigger against the stub bridge
(list calls return `ok([])`), so they are defensive code paths
untested at runtime; sticky table headers with real rows could not be
exercised (preview tables have 6–8 rows, no scrolling content).

**Known Phase B observations (not defects):** at 1280px the Users
table's Actions column sits at the right edge of its horizontal scroll
area (reachable by scrolling, as designed); Roles Delete buttons look
red in screenshots but are disabled with the title "Built-in roles
cannot be deleted." (verified live); policy/config forms are pre-filled
with sensible defaults labelled as proposed/not-active, since there is
no backend to load real values from.

## Verification (Phase A, in this sandbox)

- `npm run typecheck` — clean (renderer + main/preload).
- `npm run build` — clean; renderer bundle 239 kB (68 kB gzip).
- Ran the production build headlessly under Xvfb
  (`ELECTRON_DISABLE_SANDBOX=1`, as root) and captured screenshots of
  13 routes in light and dark themes plus 2 login states; representative
  shots are in `docs/screenshots/`. Verified visually: login (both
  themes), account-locked and auth-unavailable login states, MFA,
  first-admin, overview (both themes), users, roles, health.
- Default-build check: with no preview flag, `/app/overview` redirects
  to login, and no preview banner, preview button, or state switcher
  appears.
- Greps: no Ansible files remain; no Postgres/Redis/Keycloak/Vault/
  Temporal/Docker in `package.json`; no hardcoded credentials, demo
  users, or fake data; no secrets or `console.log` in source;
  `localStorage` holds only the theme preference and sidebar-collapsed
  state — sessions/tokens are held in memory only.

**Could not be verified in this sandbox:** no Rust toolchain
(`rustc`/`cargo` absent), so no Rust engine work was attempted; no
packaged installer was produced; the app was exercised headlessly only
(no interactive click-through on a real display). The two UI defects
found during screenshot review (footer link overlap from a reused
`field-toggle` class, native `<select>` unreadable in dark theme) were
fixed and re-verified by screenshot.

## Known Phase A gaps (for Phase C) — resolved in Phase C

- ~~`MfaPage` has no pending-session handoff~~ — **fixed**: login
  returns `pendingSessionId`; `MfaPage` uses it; no empty session id.
- ~~`OverviewPage` fetches `listUsers`/`listSessions` in addition to
  `getStatus`/`listHealth`/`listAudit`~~ — **resolved**: Overview loads
  per-section and tolerates sections the current role cannot read
  (shows Unavailable instead of failing the page).

## Known Phase B open items (decisions for the user / Phase C)

- **MFA pending-session handoff gap — fixed in Phase C** (see above).
- **Roles delete — done for custom roles in Phase C**: built-in roles
  cannot be deleted (button disabled); custom roles can be deleted
  (engine refuses deletion of roles assigned to users).
- **Policy/config "proposed defaults" — still open**: AuthPolicies,
  TacacsConfig, RadiusConfig, and Settings forms are pre-filled with
  sensible defaults labelled as proposed/not-active. Blank fields
  instead is a one-line change per tab if preferred.
- **`DataTable` result count:** implemented as the toolbar count always
  reflecting filtered rows, plus an `onResultCountChange` callback —
  deliberately no `resultCount` prop that could display a number
  different from the actual filtered rows.
- **`ConfirmDialog` defaults:** `danger` defaults to `true`; it renders
  only when `open` is true. Nested dialogs are not supported (two
  capture-phase Esc handlers would close both).
- **No bridge methods exist yet** for clients, server groups,
  TACACS+/RADIUS metrics, or MFA details — **resolved in Phase C**:
  all of these are wired to real engine methods.
- **No new runtime dependencies** were added in Phase B. Dependency
  table is unchanged from Phase A.

## Known Phase C open items (decisions for the user)

- **No `users.delete` in the contract** — should user deletion exist?
  (Users page Delete action was removed; suspend/disable +
  revoke-sessions are the available lifecycle actions.)
  **Step 13 (2026-12-01): CLOSED — `users.delete` implemented**
  (self-delete and last-admin delete refused; audit rows survive).
- **No per-user MFA enroll/reset and no security-event acknowledge
  methods** — accept as Phase C gaps? (MFA per-user actions removed;
  SecurityEvents is read-only.)
  **Step 13 (2026-12-01): CLOSED — `auth.adminResetMfa` and
  `aaa.securityEvents.acknowledge` implemented** (per-user enrolment
  via `auth.setupMfa` already existed).
- **No password-recovery endpoint in the engine** — the Recovery page
  stays as an honest "not configured" state in real mode (recovery
  codes work as an MFA method at sign-in, but cannot reset a
  password).
  **Step 13 (2026-12-01): CLOSED as admin-assisted recovery —
  `auth.adminResetPassword` is the recovery flow** (audited,
  session-revoking, forces change on next login); the Recovery page
  now says so honestly. No self-service email/SMS recovery exists
  by design.
- **`auth.me` not implemented in the engine** — accept best-effort
  permission refresh (cached permissions; role changes revoke
  sessions, which triggers `SESSION_EXPIRED` → sign-out)?
  **Step 13 (2026-12-01): CLOSED — `auth.me` implemented**;
  `refreshSession` is a real re-fetch.
- **Policy/config "proposed defaults" vs blank fields** preference
  still open (from Phase B).
- **Packaging tool** still unchosen (electron-builder or similar).
  **Step 13 (2026-12-01): EVALUATED — recommendation is
  electron-builder v26, Linux-first** (see
  `docs/itsm/MOLECULE_ITSM_PACKAGING_EVALUATION.md`); adoption
  (dependency + bridge `resourcesPath` change + Fedora host trial)
  still needs a user-approved step before any release.
- **Client secret rotation is engine-generated** — the UI no longer
  accepts a typed secret for rotation; the secret is returned exactly
  once and shown once.
- **Engine ignores per-user email and per-user MFA policy** (removed
  from the Users form); MFA requirement is by role via the auth
  policy.
- **`settings.set` is single-key in the engine** — resolved in the
  bridge by translating whole-object get/set into per-key calls (no
  user decision needed, recorded here).
- **MFA-required roles are flagged, not hard-blocked at login**
  (`mfaSetupRequired: true` in the login response) — see
  `rust/ENGINE_READY.md`; a hard block would lock out any
  Admin/Approver created without MFA.

## Contributors

- **Deepak Singh** — owner, creator
- **Muse (Meta AI)** — contributor

See [CONTRIBUTORS.md](CONTRIBUTORS.md).
