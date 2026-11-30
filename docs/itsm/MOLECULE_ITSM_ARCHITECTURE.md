# Molecule — Native ITSM Architecture

> **Status: ARCHITECTURE ONLY — NOT IMPLEMENTED.**
> This document is a design for a future, separately approved implementation
> phase. Nothing in it describes code that exists today. Where it states a
> fact about the current system, that fact is labelled **Verified**.
> **Assumption**, **Recommendation**, and **Unresolved decision** are used
> throughout and mean exactly what they say. Do not quote this document as
> evidence that any ITSM feature works.
>
> **Scope of this document:** master spec §3 — logical components,
> security boundaries, process communication, lifecycle, crash isolation,
> validation, timeouts, and compatibility for the *native* ITSM subsystem
> of Molecule. The native domain model (incidents, problems, requests,
> catalog, SLA, knowledge, approvals) is in
> `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md`; change management in
> `MOLECULE_ITSM_CHANGE_MANAGEMENT.md`; the CMDB in
> `MOLECULE_ITSM_CMDB_MODEL.md`; fields in
> `MOLECULE_ITSM_FIELD_DICTIONARY.md` and
> `MOLECULE_ITSM_CUSTOM_FIELDS_AND_EXTENSIONS.md`.
>
> **Hard rules this architecture inherits (non-negotiable):**
> the Rust engine is authoritative for security and domain decisions;
> SQLite is the default system of record; Kafka is optional and never
> required for local operation; Elasticsearch is optional and never
> authoritative; Laya (ML / decision intelligence) is optional and can
> never approve, execute, or modify an authoritative record; unsupported
> operations fail honestly as structured `UnsupportedCapability`, never as
> fake success; no fake predictions or data; approval ≠ execution;
> execution ≠ verification; lifecycle, approval, execution,
> verification, and sync states are kept separate; an unknown approval
> state never maps to "approved"; no plaintext secrets in database
> fields; the renderer never touches the database or secrets directly.

## 0. How to read this document

| Label | Meaning |
|---|---|
| **Verified** | Checked against the repository in `~/workspace/molecule/` during this track (README, `docs/phase-c-contract.md`, `src/shared/ipc.ts`, `rust/` layout). |
| **Assumption** | A premise the design relies on that has not been verified against the repo or the master spec; flagged so the implementation phase can confirm or replace it. |
| **Recommendation** | The author's preferred choice where more than one viable option exists; the approver may pick differently without invalidating the rest of the design. |
| **Unresolved decision** | A choice the implementation phase (or the user) must make before building; the document names the options and the default if no decision arrives. |

Related tracks own the audit baseline, external ITSM adapters, shared
event infrastructure detail, shared ML/Laya detail, and search detail.
This document defines the *boundaries and contracts* those tracks must
meet from the native side; it does not design their internals.

## 1. Baseline: what exists today (Verified)

- **Electron ^37 + React ^18.3 + Vite ^6 + TypeScript ^5.7.** No UI
  framework, router, or state library; routing is a small hash router,
  tables/dialogs/toasts/forms are hand-built components.
- **Real Rust AAA engine** (`rust/`, binary `molecule-engine`):
  stdio NDJSON JSON-RPC 2.0, `apiVersion: "1"`, Argon2id passwords,
  TOTP + single-use recovery codes, opaque 256-bit session tokens
  (only SHA-256 hashes stored), 8 h absolute / 30 min idle session
  lifetimes (configurable via auth policy), lockout after 5 failed
  logins for 15 min, 13 engine-enforced permissions, four built-in
  roles (Admin 13 permissions, Network Engineer/Operator 4,
  Read-Only 3, Approver 4), self-approval refused by the engine,
  hash-chained append-only audit (`SHA-256(prev_hash ||
  canonical_row)`, verifiable via `audit.verifyChain`), AES-256-GCM
  secrets with the data-encryption key in the OS credential store
  where available else an honestly-reported `0600` key-file fallback
  (health reports `degraded`), single-file SQLite `molecule.db`
  (WAL, `0600`, directory `0700`) in `MOLECULE_DATA_DIR`
  (default `app.getPath('userData')`).
- **Electron main spawns the engine as a sidecar** (`src/main/bridge.ts`):
  5 s startup budget with `app.ping` health-check, clean stop on
  stdin EOF then SIGTERM, one restart retry on unexpected exit, then
  honest `AUTH_SERVICE_UNAVAILABLE` with a "Restart engine" offer;
  15 s per-request timeout; pending calls matched by id; non-JSON
  stdout lines ignored; engine stderr drained to
  `<userData>/logs/engine.log`. JSON-RPC errors map to `ApiResult`
  failures. Binary resolution: `MOLECULE_ENGINE_PATH` → 
  `dist/engine/molecule-engine` → `rust/target/release/molecule-engine`.
- **Typed, versioned IPC contracts** in `src/shared/ipc.ts`
  (`apiVersion: "1"`, `ApiResult<T>`, `ErrorCode` set including
  `AUTH_SERVICE_UNAVAILABLE`, `PERMISSION_DENIED`,
  `VALIDATION_FAILED`, `NOT_CONFIGURED`). The preload exposes only
  explicitly listed methods on `window.molecule`; sessions are held
  in renderer memory only, never `localStorage`.
- **Wire-shape translations already exist** in the bridge (camelCase
  auth policy, settings as a key/value map with single-key set,
  `sessions.revoke` taking `id`, `audit.verifyChain` returning
  `firstBadId`, client secrets returned exactly once). Any new ITSM
  surface must expect the same class of drift and translate in the
  bridge, never by loosening the renderer contract.
- **Known gaps (Verified, from README / Phase D):** `auth.me` is not
  implemented (engine returns JSON-RPC `-32601`); there is no
  `users.delete`, no per-user MFA enroll/reset, no security-event
  acknowledgement, no password-recovery endpoint; MFA-required roles
  are flagged, not hard-blocked at login; TACACS+/RADIUS *protocol
  servers* are not implemented (config + client registry + groups +
  health + accounting records only, health `not-implemented`).
- **Python SDK skeleton** exists (`python-sdk/`, stdlib only, stdio
  JSON-RPC client). PyO3 is a deferred decision.
- **NOT present today (Verified by absence in the repo):** no event
  outbox, no search subsystem (no FTS5 usage, no Elasticsearch), no
  ML / Laya code, no ITSM tables, methods, or screens. Any document
  that implies otherwise is wrong; this architecture introduces all
  of them as new work.

## 2. Design principles

1. **Reuse, don't rebuild.** Phase A UI (24 AAA screens, design
   tokens, shared form/table/dialog components), the login/MFA/
   first-admin flow, the permission model, the audit chain, and the
   secret store are reused as-is. ITSM adds screens and engine
   methods; it does not add a second login, a second IAM, a second
   permissions framework, or a second audit framework.
2. **One authority per decision.** The Rust engine decides auth,
   authz, state transitions, SLA arithmetic, approval outcomes, and
   what may be executed. The renderer presents; the main process
   transports; adapters translate; Laya suggests. If two components
   disagree, the engine wins and the disagreement is logged.
3. **Local-first, offline by default.** Every native ITSM workflow
   must complete with no network, no Kafka, no Elasticsearch, no
   Laya, and no external ITSM system reachable. Optional components
   add capability; their absence degrades honestly (disabled with an
   explanation, or `UnsupportedCapability`), never silently.
4. **Honesty over completeness.** An operation the system cannot
   perform returns a structured unsupported result naming the
   capability, the reason, and what would be needed — it never
   returns a fabricated success, a fabricated prediction, or a
   fabricated record.
5. **States stay separate.** Lifecycle state, approval state,
   execution state, verification state, and sync state are five
   different fields on five different timelines. No workflow step
   may collapse two of them into one flag, and no UI may display one
   as if it were another.
6. **Small, reviewable dependencies.** The Electron side stays
   Electron + React + Vite + TypeScript only unless a new dependency
   is separately approved. The engine side adds crates only via the
   same crate-review discipline used in Phase C (see
   `docs/CRATE_REVIEW.md`).

## 3. Logical components

```
┌─────────────────────────────────────────────────────────────────┐
│  Renderer (React/TS) — presentation ONLY                        │
│  ITSM screens (new, Phase A patterns) · no DB · no secrets ·    │
│  no authz logic · permissions from login response (display only)│
└──────────────┬──────────────────────────────────────────────────┘
               │ contextBridge: window.molecule (explicit allow-list)
┌──────────────┴──────────────────────────────────────────────────┐
│  Electron main — lifecycle + transport                          │
│  engine sidecar mgmt · JSON-RPC client (stdio NDJSON) ·         │
│  request timeouts · crash/restart · outbox drain trigger        │
│  (no domain decisions; translates wire shapes only)             │
└──────────────┬──────────────────────────────────────────────────┘
               │ stdio NDJSON JSON-RPC 2.0, apiVersion "1"
┌──────────────┴──────────────────────────────────────────────────┐
│  Rust engine — AUTHORITY                                        │
│  ┌────────────┐ ┌──────────┐ ┌──────────┐ ┌──────────────────┐  │
│  │ ITSM core  │ │ Approval │ │ SLA      │ │ CMDB + reconc.   │  │
│  │ incidents/ │ │ service  │ │ engine   │ │ + topology       │  │
│  │ problems/  │ │ (§4.9)   │ │ (§4.7)   │ │ (§4.5)           │  │
│  │ requests/  │ └──────────┘ └──────────┘ └──────────────────┘  │
│  │ knowledge/ │ ┌──────────┐ ┌──────────┐ ┌──────────────────┐  │
│  │ catalog    │ │ Change   │ │ Search   │ │ Event outbox     │  │
│  │            │ │ (§4.2)   │ │ (FTS5)   │ │ (SQLite, §3.7)   │  │
│  └────────────┘ └──────────┘ └──────────┘ └──────────────────┘  │
│  AAA (existing) · audit hash-chain · secrets (AES-256-GCM)      │
│  SQLite (WAL, single file) — the system of record               │
└──────────────┬──────────────────────┬───────────────────────────┘
               │ optional, out-of-    │ optional, read-only
               │ process or in-proc   │ suggestions only
        ┌──────┴───────┐       ┌──────┴───────┐
        │ Kafka (opt.) │       │ Laya / ML    │
        │ outbox relay │       │ (opt.)       │
        └──────────────┘       └──────────────┘
        ┌──────────────┐       ┌──────────────┐
        │ Elastic-     │       │ External ITSM│
        │ search (opt.)│       │ adapters     │
        │ index mirror │       │ (opt.)       │
        └──────────────┘       └──────────────┘
```

### 3.1 Renderer — ITSM screens (new, same patterns)

- **Recommendation:** add ITSM as new routes under the existing
  shell and hash router, reusing `DataTable`, `Dialog`/`ConfirmDialog`
  (incl. type-to-confirm for destructive actions), `useForm`/
  `useUnsavedChanges`, `FilterBar`, `Pagination`, and the design
  tokens. No new router, no state library.
- The renderer holds sessions in memory only (existing rule) and
  injects the session id per call via `src/renderer/lib/api.ts`.
  ITSM list/detail forms follow the existing per-section loading
  pattern from Overview: a section the role cannot read shows
  "Unavailable — missing permission", never a whole-page failure.
- **Verified constraint carried forward:** the renderer contains no
  auth/authz logic. Disabling a button is presentation; the engine
  enforces. Every ITSM action attempted without permission must
  surface the engine's `PERMISSION_DENIED` with the missing
  permission named (Phase D pattern).
- **Assumption:** the existing 24-screen nav can grow an ITSM
  section without a nav redesign; if the sidebar becomes crowded,
  grouping (Incidents / Changes / Problems / Requests / Knowledge /
  CMDB / Catalog / Approvals) is a UI decision for the build phase,
  not an architecture change.

### 3.2 Electron main — lifecycle and transport only

Main owns: spawning and supervising the engine sidecar; the
JSON-RPC client; timeout and retry behaviour; translating wire
shapes; draining engine stderr; surfacing `EngineStatusEvent`s;
triggering the outbox drain (see §3.7) when a relay is configured.
Main makes **no** domain decisions: it never approves, transitions,
or re-scores a record. If main cannot reach the engine, ITSM screens
show the existing honest engine-down state.

### 3.3 Rust engine — ITSM core (new modules, same process)

**Recommendation:** implement ITSM as new modules inside the existing
`molecule-engine` binary (same process, same SQLite file), not as a
second binary or second database. Rationale: a single authority, a
single audit chain, a single transaction scope for "create incident
+ write audit row + enqueue outbox row" atomicity, and no new
deployment artefact. The cost is a larger engine binary and longer
build; that is accepted.

Engine-side ITSM modules (names are illustrative, not file mandates):

| Module | Owns |
|---|---|
| ITSM core | Incident / problem / request / knowledge / catalog records, their lifecycles, validation, custom-field values, comments, attachments metadata |
| Change | Change records, types, calendar, conflict detection, execution gating (dry-run/diff/backup), execution/verification state machines |
| Approval service | Approval definitions, instances, policies (single/sequential/parallel/quorum), CAB/ECAB, delegation, expiry, separation of duties, revocation/revalidation |
| SLA engine | Calendars, holidays, timezones/DST, targets, pause/resume, breach events, escalation computation |
| CMDB + reconciliation | CI classes, relationships, inheritance, duplicate detection, reconciliation, topology queries |
| Search (FTS5) | SQLite FTS5 index over ITSM text, kept in the same DB, rebuilt/verified on demand |
| Event outbox | Transactional outbox table; relay is a separate concern |
| Sync / adapters (interface) | The engine-side port that external adapters talk to; adapters themselves live outside the engine (see §3.8) |

**Unresolved decision:** whether SLA breach/escalation timers are
evaluated lazily (computed on read + on a periodic engine tick while
running) or via a dedicated scheduler thread. **Recommendation:**
lazy evaluation on read plus a lightweight periodic tick inside the
engine (e.g. every 60 s while the process is alive), with all
deadlines stored as absolute UTC instants so a restart recomputes
correctly. No external scheduler (no cron daemon, no Temporal)
without separate approval.

### 3.4 Python SDK

**Verified:** the skeleton is a stdlib stdio JSON-RPC client.
**Recommendation:** extend it with ITSM methods on the same
transport (same JSON-RPC methods, same `apiVersion`), keeping the
SDK a thin client — no domain logic, no local state, no direct DB
access. PyO3 is **not** justified for ITSM: the SDK needs no
in-process Rust, and a second binding would duplicate the contract.
PyO3 should only be revisited if a future requirement needs
in-process embedding (none is identified in this track).
**Unresolved decision:** whether the Python SDK is a supported
ITSM automation path in the first ITSM phase or follows later; the
architecture supports either because the method surface is shared.

### 3.5 Optional components and their boundaries

| Component | Status | Boundary rule |
|---|---|---|
| Kafka | Optional, never required | Consumes the SQLite outbox only, via a relay that is not the engine. If Kafka is down or absent, local operation is unaffected and the outbox simply accumulates (bounded — see §3.7). |
| Elasticsearch | Optional, never authoritative | A read mirror for search only. SQLite FTS5 is the default search; if ES disagrees with SQLite, SQLite wins and the discrepancy is logged. ES is never consulted for a security or domain decision. |
| Laya / ML | Optional | Suggestions only (classification, similar-record hints, summarisation drafts). Laya output is labelled as a suggestion with its provenance; it can never approve, execute, modify, or close an authoritative record, and its output is never stored as fact without a human/operator decision recorded in audit. No fake confidence: if Laya is absent or declines, the UI says so. |
| External ITSM adapters | Optional, per system | Adapters translate between Molecule's canonical model and the external system; they never write directly to Molecule's SQLite file. All writes go through the engine's JSON-RPC surface with a session, so RBAC and audit apply. |

### 3.6 Search — SQLite FTS5 default

**Recommendation:** the default search is SQLite FTS5 over ITSM
records, in the same database file, maintained by the engine. It
indexes titles, descriptions, comments, knowledge articles, and
catalog entries — never secret values, never token material, never
password hashes. FTS5 is a *derived* index: it is rebuilt from the
authoritative tables by an asynchronous job (§5.7), and if it ever
disagrees with those tables, the tables win. Search is read-only
with respect to domain state: a search never transitions, approves,
or modifies a record. Elasticsearch, if configured, is an
additional read mirror for scale/federation (§3.5); it is never
authoritative and never required. **Unresolved decision:** the
exact FTS5 tokenisation/stemming configuration and which fields are
searchable per role (e.g. whether Read-Only sees the same index);
the default is that search results are permission-filtered — a
user only sees records they have `read` permission for, enforced
in the engine, not by hiding rows in the renderer.

### 3.7 Event outbox — the shared event spine (native side)

The outbox is a table in the same SQLite file, written **in the
same transaction** as the record change it describes, so "record
changed but event lost" and "event emitted but record not saved"
are both impossible. Each outbox row carries: a monotonically
increasing sequence, the record type and id, the event type
(created/updated/transitioned/approved/executed/verified/
breach/sync-requested), a JSON payload of the *changed fields*
(never secret values), the actor, a UTC timestamp, and per-target
delivery state. The engine writes to the outbox; it does not
deliver to Kafka or to any external system itself. Delivery is a
relay's job (owned by the shared-event-infrastructure track): the
relay reads outbox rows in sequence order, publishes them, and
marks delivery per target. If no relay is configured, rows simply
accumulate — local operation is unaffected. **Bounded growth
(Recommendation):** delivered rows are pruned after a configurable
retention (default 30 days, unresolved decision), and if the
outbox exceeds a size threshold the engine reports health
`degraded` with the reason rather than silently dropping events.
Outbox payloads are *events*, not a second system of record:
replaying them recreates notifications, not authoritative state.

### 3.8 External ITSM adapters — interface, not implementation

Adapters (ServiceNow, BMC Helix, Jira SM, ManageEngine, Ivanti,
Freshservice, OpenText SMAX, SolarWinds, generic REST/OpenAPI) are
owned by a separate track; this section states only what the
native side guarantees and requires:

- Adapters run outside the engine process and never write to
  `molecule.db` directly. All Molecule-side writes go through the
  engine's JSON-RPC surface with a real session, so RBAC, audit,
  validation, and state-machine rules apply to adapter writes
  exactly as they do to UI writes.
- Adapters translate between Molecule's canonical model (field
  dictionary) and the external system's model. Fields the external
  system sends that Molecule does not recognise are preserved per
  the unknown-field rule (see the custom-fields document), with
  provenance, never silently dropped and never silently coerced.
- Each adapter target has its own **sync state** per record (§7):
  `not-configured / pending / synced / failed / conflict`. A
  conflict (both sides changed the same record) is surfaced for a
  human decision; the adapter never auto-overwrites the
  authoritative local record.
- Adapter credentials are secret references (AES-256-GCM, §4),
  never plaintext in config or in the DB.
- An adapter being down, slow, or misconfigured never blocks a
  local ITSM write and never changes a local lifecycle state.

## 4. Security boundaries

```
Trust zone 0 — Renderer (untrusted for decisions)
  May: render, collect input, display engine answers.
  May NOT: read DB/secrets, decide permissions, forge state.
  Boundary: contextBridge allow-list (window.molecule) only.

Trust zone 1 — Electron main (transport, semi-trusted)
  May: spawn/supervise engine, time out, retry once, translate
  wire shapes, drain logs.
  May NOT: decide authz, mutate records, read secret values
  (it may pass opaque values through, never log them).

Trust zone 2 — Rust engine + SQLite (trusted authority)
  Owns: auth, authz, validation, transitions, audit, secrets,
  SLA arithmetic, approvals, CMDB truth.
  Boundary: stdio only; no network listener by default (see §5.3).

Trust zone 3 — Optional externals (untrusted input)
  Kafka / ES / Laya / external ITSM adapters / devices.
  Everything they send is validated as untrusted input; nothing
  they send bypasses RBAC or audit; sync state is tracked
  separately from lifecycle state (see §7).
```

- **Secrets:** ITSM records reference secrets by id only
  (`secret reference` field type — see the custom-fields document).
  Secret *values* never appear in ITSM tables, API responses, logs,
  search indexes (FTS5 or ES), outbox payloads, or adapter payloads
  unless the specific operation is a sanctioned secret use with an
  explicit session and audit entry. **Verified existing rule:**
  secret values are returned exactly once at creation/rotation and
  never in lists; ITSM inherits it.
- **Audit:** every ITSM mutation writes to the existing hash-chained
  audit (actor, action, resource, result, reason). Approval
  decisions, execution starts/completions, verification outcomes,
  sync attempts, and SLA breaches are audit events, not just fields.
  `audit.verifyChain` covers ITSM rows because they share the table;
  the implementation phase must confirm no ITSM write path bypasses
  the audit insert (same transaction — see §3.7).
- **Permissions (Recommendation — new ITSM permissions, engine-enforced):**
  extend the existing 13-permission model additively rather than
  redefining it. Proposed new permissions (names illustrative, to be
  frozen by the implementation contract):
  `itsm.incident:read/write`, `itsm.problem:read/write`,
  `itsm.request:read/write`, `itsm.change:read/write`,
  `itsm.change:execute`, `itsm.change:verify`,
  `itsm.knowledge:read/write`, `itsm.cmdb:read/write`,
  `itsm.catalog:manage`, `itsm.sla:manage`, `itsm.approval:decide`
  (in addition to existing `change:approve` — see §4.9 note),
  `itsm.sync:manage`. **Unresolved decision:** the exact permission
  set and which built-in roles carry them; the default proposed is
  Admin = all, Operator = incident/problem/request/change write +
  execute (not verify of own work — see §7), Read-Only = read-only,
  Approver = approval decisions. Separation of duties (approver ≠
  requester, verifier ≠ executor) is enforced in the engine, not
  the UI.
- **No second audit/permissions framework:** ITSM reuses
  `audit.list`/`verifyChain`, `roles.*`, `policies.getAuth/setAuth`,
  and the session model. If ITSM needs a permission that does not
  exist, it is added to the one existing list.

## 5. Process communication

### 5.1 Primary: typed JSON-RPC over IPC (existing, extended)

**Recommendation (strong): typed JSON-RPC/IPC remains the primary
and only required transport**, extended additively under
`apiVersion: "1"` with new `itsm.*`, `change.*`, `cmdb.*`, `sla.*`,
`knowledge.*`, `catalog.*`, and `approval.*` method families.
Rationale: it already exists, is typed end-to-end in
`src/shared/ipc.ts`, carries sessions and permissions, needs no
network port, no TLS, and no new dependency; the bridge's timeout,
retry, and error-mapping behaviour is already verified.

Rules for the extension:

- **Additive only.** No v1 method name or shape changes. New
  methods take `{ sessionId, ... }` like existing privileged
  methods. A future v2 is added *alongside* v1, never by breaking
  v1, until a migration decision is made.
- **Envelope discipline.** Every response is `ApiResult<T>` with
  `apiVersion: "1"`. Errors use the existing `ErrorCode` set plus
  two proposed additions: `UNSUPPORTED_CAPABILITY` (the operation
  is known but not available in this build/configuration — with a
  machine-readable `capability` field and a human reason) and
  `CONFLICT` (optimistic-concurrency / change-calendar conflict —
  see the change document). **Unresolved decision:** exact new
  error codes; the implementation contract freezes them.
- **Idempotency (Recommendation):** mutating ITSM methods accept an
  optional client-generated idempotency key (`idempotencyKey`,
  UUID). The engine records the key with the resulting record id
  and returns the original result on retry instead of creating a
  duplicate. This matters because the bridge retries once after a
  crash and the UI retries after timeouts; without it, a retried
  "create incident" creates two incidents.
- **Pagination/filtering (Recommendation):** list methods take
  `{ sessionId, filter?, sort?, page?, pageSize? }` and return
  `{ items, total, page, pageSize }`, following the existing audit
  filter pattern (`audit.list` already filters by actor/action/
  from/to). Client-side-only filtering (the Phase B pattern) must
  not be the ITSM default once record counts grow; server-side
  filtering is the design.
- **Validation location:** the engine validates everything
  (types, ranges, state-machine legality, referential integrity,
  permission). The renderer validates for UX only (inline errors,
  required indicators) and must never be the sole validator.

### 5.2 PyO3 — evaluated, not recommended for ITSM

PyO3 (in-process Rust↔Python) was evaluated and is **not**
recommended: the Python SDK already speaks the same JSON-RPC over
stdio; ITSM needs no in-process embedding, no shared-memory
performance path, and no Python execution inside the engine
process. Adopting PyO3 would add a second contract surface, a
larger engine binary, and a new failure mode (a Python fault inside
the engine process) for no identified requirement. **Unresolved
decision:** revisit only if a concrete requirement emerges that
stdio JSON-RPC cannot satisfy (e.g. sub-millisecond embedding);
the stdio path remains the supported SDK route either way.

### 5.3 Controlled local HTTP — only where it clearly helps

**Recommendation:** do **not** add an HTTP listener to the engine
or to Electron main in the first ITSM phase. The current system has
no network listener at all, and that is a security property worth
keeping. HTTP should be considered only if a specific, named
consumer needs it — the credible candidates are (a) external ITSM
adapters running as separate processes on the same host, and
(b) webhook receivers. If either is approved later, the design is:

- Loopback-only (`127.0.0.1`), opt-in, disabled by default, with an
  explicit setting (not a silent default).
- Same session-token authentication as JSON-RPC (opaque token in a
  header, validated by the engine), same permission enforcement,
  same audit — HTTP is a *transport adapter in front of the same
  engine methods*, never a parallel authority.
- No plaintext secrets in URLs; request logging excludes tokens
  and secret values.
- **Unresolved decision:** whether any ITSM phase needs local HTTP
  at all. Default answer until decided: no.

### 5.4 Lifecycle

| Event | Behaviour (extends the existing bridge) |
|---|---|
| Startup | Main spawns engine, 5 s budget, `app.ping`; ITSM readiness is part of health (`health.list` gains ITSM entries, e.g. `itsm-core`, `sla-engine`, `search-fts5`, each `running`/`degraded`/`not-implemented`/`unavailable` — honest states only). If SQLite migration is needed (see §8), it runs inside the engine before `app.ping` answers ready; a failed migration is a startup failure with a clear message, not a silent degraded mode. |
| Normal shutdown | Main sends stdin EOF, then SIGTERM; engine flushes WAL, closes DB, exits 0. In-flight requests get a bounded drain (existing 15 s timeout bounds this). |
| Crash | One restart retry (existing behaviour), then `AUTH_SERVICE_UNAVAILABLE`. ITSM pages show the engine-down state; no ITSM write is faked or queued locally in the renderer. Outbox rows already committed in SQLite survive the crash (they are in the DB, not in memory). |
| Restart / upgrade | Engine restarts are safe to repeat: startup is idempotent, migrations are versioned and recorded, and SLA deadlines are absolute UTC instants recomputed on read (see §3.3). |

### 5.5 Crash isolation

- A fault in an optional component (Kafka relay, ES, Laya, an
  adapter) must never take down the engine or block a local ITSM
  write. Optional components run out-of-process (or as fallible
  in-process calls with timeouts) and their failure is recorded as
  a sync/health event, not an ITSM error.
- A fault in the renderer (a screen crash) must not affect the
  engine or other screens; existing Electron process separation
  already provides this.
- A fault in ITSM logic must not corrupt AAA: ITSM writes and AAA
  writes share the DB but are separate transactions unless a
  single operation genuinely spans both (e.g. "create incident +
  audit"), in which case the transaction is explicit and bounded.
- **Recommendation:** the engine should never `panic` on
  untrusted input (malformed JSON-RPC, oversized field, bad
  custom-field value). Malformed input is a `VALIDATION_FAILED`
  response, logged without the offending secret-bearing payload.

### 5.6 Validation

- **Where:** engine only (authoritative). Renderer pre-validation
  is UX. Adapter/Laya/Kafka input is re-validated on entry.
- **What:** field types and ranges (see the field dictionary);
  state-machine legality (an incident cannot jump
  `New → Resolved` without the intermediate states the lifecycle
  requires — see the domain model); referential integrity (a
  change cannot reference a non-existent CI; an approval cannot
  reference a non-existent record); permission; separation of
  duties; optimistic concurrency (see §5.7).
- **Size limits (Recommendation):** bound every free-text field
  (e.g. title ≤ 200 chars, description ≤ 64 KiB, comment ≤ 16 KiB),
  bound attachment counts/sizes at the API layer, and bound list
  page sizes (default 50, max 200). Exact limits are an
  implementation-contract decision; the principle is that no single
  record or request can exhaust memory or disk.

### 5.7 Timeouts and concurrency

- **Existing (Verified):** 5 s engine startup budget; 15 s
  per-request timeout in the bridge.
- **Recommendation — ITSM additions:** keep the 15 s default for
  interactive ITSM calls. Long operations (reconciliation runs,
  topology computation, bulk import, search-index rebuild) are
  **asynchronous jobs**, not blocking calls: the call returns a job
  id immediately, the job runs in the engine, and the UI polls a
  job-status method. A job has its own timeout, progress, and
  cancellation; a stuck job is reported, never silently retried
  into duplicate effects.
- **Optimistic concurrency (Recommendation):** every mutable ITSM
  record carries a monotonically increasing `version` (integer).
  Update calls pass the `version` they read; a mismatch returns
  `CONFLICT` with the current record, and the UI offers reload /
  merge — never a silent overwrite. This is what makes the
  change-calendar conflict detection and the approval flow safe
  under two operators editing at once.
- **Single-writer rule:** SQLite is the single writer; the engine
  serialises writes (existing rusqlite usage). Adapters, the SDK,
  and the renderer all funnel through the engine; nothing writes
  to `molecule.db` directly. **Assumption:** the existing engine
  already serialises writes adequately; the implementation phase
  should confirm and, if needed, add an explicit write lock rather
  than assuming it.

### 5.8 Compatibility

- **Contract versioning:** `apiVersion: "1"` is carried on every
  response. ITSM methods are additive under v1. Breaking changes
  require a v2 contract added alongside v1, with v1 honoured until
  a documented sunset — the same rule `src/shared/ipc.ts` already
  states.
- **Data compatibility:** new ITSM tables are additive; existing
  AAA tables are untouched by ITSM migrations. A downgrade path
  (new engine binary, old data dir) must at minimum refuse to
  start with a clear message rather than corrupt data — 
  **Recommendation:** record a schema version in the DB and refuse
  to open a newer schema with an older binary.
- **UI compatibility:** ITSM screens follow Phase A/B patterns so
  existing keyboard, theme, and responsive behaviour carries over;
  new screens must pass the same checks Phase D applied (tab
  order, visible focus, no horizontal overflow at 1024–1920 px,
  both themes).

## 6. Data architecture

- **System of record:** the existing single SQLite file
  (`molecule.db`, WAL). ITSM adds tables in the same file.
  **Recommendation:** prefix ITSM tables (`itsm_incident`,
  `itsm_change`, `itsm_problem`, `itsm_request`, `itsm_knowledge`,
  `itsm_catalog_item`, `itsm_cmdb_ci`, `itsm_cmdb_rel`,
  `itsm_approval`, `itsm_sla_*`, `itsm_custom_field_*`,
  `itsm_outbox`, `itsm_job`, …) so AAA and ITSM ownership stays
  visible in the schema. Table/column definitions themselves are
  for the implementation phase (this track writes no schemas-as-code
  or migrations, per its brief); the field dictionary defines the
  canonical fields the schema must carry.
- **Search index:** SQLite FTS5 tables in the same DB, derived from
  ITSM text. FTS5 is a *derived* index: it can be rebuilt from the
  authoritative tables, and a rebuild is a job (see §5.7). If FTS5
  and the authoritative tables disagree, the tables win.
- **Outbox:** see §3.7 below — the outbox is a table in the same
  DB, written in the same transaction as the record change.
- **No second database** for ITSM in the default deployment. No
  Postgres/Redis/Keycloak/Vault/Temporal/Docker as mandatory
  dependencies (inherited restriction from the Molecule spec).
- **Retention and export (Recommendation):** audit retention
  follows the existing `auditRetentionDays` setting; ITSM records
  need their own retention/archival policy as an **unresolved
  decision** (how long closed incidents/problems/changes are kept,
  whether archival is export-to-file or in-DB flagging). Export
  should be a defined operation (JSON/CSV) with audit, not an
  ad-hoc DB copy.

## 7. The five separate states

This is the most consequential rule in the design, so it is stated
once here and applied in every domain document:

| State | Question it answers | Example values |
|---|---|---|
| Lifecycle state | Where is this record in its own workflow? | Incident: `new → triaged → in-progress → pending → resolved → closed` (see domain model) |
| Approval state | Has the required approval been granted, and by whom? | `not-required / pending / approved / rejected / expired / revoked` — never inferred from lifecycle |
| Execution state | Has the work actually been carried out, and how did it go? | `not-started / dry-run-passed / dry-run-failed / executing / executed / failed / rolled-back / not-applicable` |
| Verification state | Has someone/something independent confirmed the outcome? | `not-verified / verified / verification-failed` — verifier ≠ executor (see below) |
| Sync state | Has this record been shared with each external system, and did it arrive? | Per-target: `not-configured / pending / synced / failed / conflict` — a sync failure never changes lifecycle |

Rules:

- **Approval ≠ execution.** An approved change is not an executed
  change. Execution requires a separate, explicit execution step
  (with its own permission, `itsm.change:execute`), and the
  execution step re-checks that approval is still valid at that
  moment (not revoked, not expired).
- **Execution ≠ verification.** The person/system that executed
  must not be the verifier of their own work. Verification is a
  separate step with its own permission (`itsm.change:verify`) and
  its own audit entry. An executed-but-unverified change is not
  "done".
- **Unknown approval never maps to approved.** If the approval
  service cannot answer (engine down, record missing, approval
  expired, approval state unknown), the answer is "not approved"
  and the gated action is refused. There is no default-allow.
- **Sync never drives lifecycle.** A failed sync to ServiceNow (or
  any external system) is a sync-state failure and an audit event;
  it does not reopen, close, or transition the local record.
  Conversely, a local transition does not claim a sync succeeded.

## 8. Migrations and rollout (architecture view)

- Migrations run inside the engine at startup, before readiness,
  versioned and recorded in the DB; each migration is transactional
  where SQLite allows, and a failed migration fails startup loudly.
- ITSM is delivered as additive tables + additive methods; AAA
  behaviour is unchanged by adding ITSM. A deployment can ship the
  ITSM engine with ITSM screens disabled (feature-flagged off in
  the UI) until the implementation is approved — but the flag must
  be explicit and visible, not a silent partial state.
- **Recommendation — phased rollout:** (1) core records + lifecycles
  + approvals + audit; (2) SLA engine + knowledge + catalog;
  (3) CMDB + reconciliation; (4) outbox + optional Kafka/ES;
  (5) external adapters; (6) Laya suggestions. Each phase is
  independently verifiable and independently shippable; no phase
  may claim the next phase's behaviour.
- **Unresolved decision:** whether ITSM ships in the same
  `molecule-engine` binary from the start (recommended, §3.3) or
  behind a build flag. Default: same binary, methods present,
  UI-gated until approved.

## 9. Observability

- **Health:** `health.list` gains honest ITSM entries (see §5.4).
  Each optional component reports `not-configured` when absent —
  never `running` when it is not, never `degraded` without a reason.
- **Logging:** engine logs (existing `tracing` setup, stderr
  drained to `<userData>/logs/engine.log`) record ITSM transitions,
  approval decisions, execution/verification outcomes, sync
  attempts, and SLA breaches — without secret values, tokens, or
  full record payloads containing secrets.
- **Audit vs logs:** audit is the authoritative, hash-chained
  record; logs are diagnostic. Nothing that must be provable later
  lives only in a log file.
- **Metrics (Recommendation):** no Prometheus/Grafana in the
  default local deployment. If operational metrics are wanted,
  they are computed from SQLite (counts by state, breach counts,
  sync failures) on demand, not from a second metrics pipeline.

## 10. What this architecture deliberately does not decide

- The exact ITSM method names and field lists — frozen by the
  implementation contract, informed by the field dictionary.
- The exact permission set and role mapping — proposed in §4,
  decision outstanding.
- Whether local HTTP is ever added — default no (§5.3).
- SLA timer mechanics — recommendation in §3.3, decision
  outstanding.
- ITSM retention/archival policy — decision outstanding (§6).
- The packaging/installer choice — already open from Phase C/D.
- Any external ITSM adapter's mapping — owned by the adapter
  track, bounded by §3.5/§3.8 and the sync-state rules in §7.

## 11. Traceability

| Master-spec area | Where it is designed |
|---|---|
| §3 architecture (this document) | §§2–10 above |
| §4.1 incident lifecycle + model | `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §1 |
| §4.2 change management | `MOLECULE_ITSM_CHANGE_MANAGEMENT.md` |
| §4.3 problem | `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §2 |
| §4.4 service requests | `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §3 |
| §4.5 CMDB | `MOLECULE_ITSM_CMDB_MODEL.md` |
| §4.6 catalog | `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §4 |
| §4.7 SLA | `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §5 |
| §4.8 knowledge | `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §6 |
| §4.9 approval service | `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §7 + change doc §5 |
| §5 custom fields | `MOLECULE_ITSM_CUSTOM_FIELDS_AND_EXTENSIONS.md` |
| Field dictionary | `MOLECULE_ITSM_FIELD_DICTIONARY.md` |

## 12. Sources consulted (this track)

- `~/workspace/molecule/README.md` — Phase A–D status, verification
  results, open items.
- `~/workspace/molecule/docs/phase-c-contract.md` — frozen v1
  contract, auth model, TACACS+/RADIUS scope.
- `~/workspace/molecule/src/shared/ipc.ts` — typed contracts,
  permission list, method surface.
- `~/workspace/molecule/rust/Cargo.toml` and `rust/` layout —
  engine crate list and module shape.
- Task brief for Track D (master-spec §3, §4.1–§4.9, §5; hard
  rules; six-document set). No other track's output was available
  to this track at writing time; where another track owns detail,
  this document states the boundary instead of inventing it.
