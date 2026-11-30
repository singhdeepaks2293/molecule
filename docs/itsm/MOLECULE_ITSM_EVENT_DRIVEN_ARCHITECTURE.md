# Molecule ITSM — Event-Driven Architecture (Track E)

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> This document is architecture for a future, separately approved implementation
> phase. Nothing in it describes behaviour that exists today. Do not treat any
> event, topic, table, method, or workflow in this document as built, tested,
> or available in the product.
>
> **How to read this document.** Every claim is labelled:
> - **[VERIFIED]** — checked against the current repo (Phases A–D, see §1).
> - **[ASSUMPTION]** — a design premise adopted for this document; may be wrong.
> - **[RECOMMENDATION]** — what this track proposes the future phase do.
> - **[UNRESOLVED]** — a decision the user / approving authority must still make.
>
> Companion documents (same directory, `docs/itsm/`):
> `MOLECULE_ITSM_EVENT_CATALOGUE.md`, `MOLECULE_ITSM_CANONICAL_NORMALIZATION.md`,
> `MOLECULE_ITSM_SYNCHRONIZATION_ENGINE.md`, `MOLECULE_ITSM_ADAPTER_FRAMEWORK.md`,
> `MOLECULE_ITSM_GENERIC_REST_OPENAPI_ADAPTER.md`.

## 1. Baseline — what exists today [VERIFIED]

- **Rust engine is authoritative** for auth, authz, policy, and accounting.
  Single binary `molecule-engine` (`rust/`, crates: `argon2`, `totp-lite`,
  `rusqlite` 0.43 bundled, `serde`/`serde_json`, `keyring`, `aes-gcm`,
  `rand`, `sha2`, `uuid`, `chrono`, `thiserror`, `tracing`, `base32`,
  `zeroize`, `data-encoding`, `libc`). No HTTP server, no Kafka client,
  no Elasticsearch client, no async runtime (`tokio` evaluated and NOT
  adopted in Phase C).
- **SQLite is the system of record**: single file `molecule.db`, WAL mode,
  file `0600`, directory `0700`, prepared statements only, in
  `MOLECULE_DATA_DIR`. Audit is an append-only, hash-chained table
  (`SHA-256(prev_hash || canonical_row)`), verifiable via
  `audit.verifyChain`.
- **Transport is stdio NDJSON JSON-RPC 2.0**, `apiVersion: "1"`, Electron
  main spawns the engine as a sidecar (5 s startup budget, 15 s request
  timeout, restart-on-crash once, then honest `AUTH_SERVICE_UNAVAILABLE`).
  Renderer never touches the DB or secrets directly; every privileged call
  goes through the preload bridge (`src/shared/ipc.ts`, ~70 methods).
- **13 engine-enforced permissions** (`aaa.intent:read/write`,
  `aaa.apply:request`, `change:approve`, `device:backup:read`,
  `audit:read`, `user:admin`, `role:admin`, `secret:reference:read/manage`,
  `session:revoke`, `policy:admin`, `service:admin`); roles Admin (13),
  Operator (4), Read-Only (3), Approver (4). Self-approval is refused by
  the engine. Approval ≠ execution (see §7).
- **No event outbox exists yet, no search, no ML** [VERIFIED]. There is no
  `itsm_*` table, no outbox table, no dispatcher, no Kafka/Elasticsearch
  dependency, and no event-emission code in `rust/src/handlers.rs`.
- **TACACS+/RADIUS protocol servers are NOT implemented** [VERIFIED]:
  config + client registry + server groups + health + accounting records
  only; health reports `not-implemented`. Any event design that assumes a
  live protocol server emitting AAA events is wrong until that scope is
  separately approved and built.
- **No `users.delete`, no `auth.me`, no password-recovery endpoint, no
  per-user MFA enroll/reset, no security-event acknowledge** [VERIFIED,
  Phase D open items]. Event consumers must not assume these operations
  exist.

## 2. Design principles [RECOMMENDATION]

1. **Rust decides; everything else presents.** Domain state changes,
   permission checks, approval decisions, and event emission are engine
   decisions. The Electron renderer, adapters, and Kafka consumers may
   *react* to events; they may never *originate* a trusted domain fact.
2. **SQLite first, Kafka optional.** The local, offline, single-file
   deployment must work fully with no network, no broker, and no external
   service. Kafka is a transport *option* for multi-instance / enterprise
   deployments, never a workflow engine, never required, never the system
   of record. If Kafka is down, local operation continues and outbound
   events accumulate in the outbox (bounded — see §5.4).
3. **Transactional outbox, not dual-write.** A domain transaction and its
   event record commit or roll back together in one SQLite transaction.
   No code path writes the domain row and then "also" publishes an event
   as a separate step.
4. **At-least-once delivery + idempotent consumers.** Exactly-once
   end-to-end delivery is not promised. Every consumer must tolerate
   duplicates (unique `event_id`, idempotency keys, per-aggregate
   sequence checks — §4, §5).
5. **No fake success.** An operation a capability does not support is
   reported as a structured `UnsupportedCapability` (capability, reason,
   what *is* supported), never as a silent success, never as simulated
   data. This extends the Phase C honesty rule (protocol servers shown
   `not-implemented`, never running).
6. **No secrets in events.** No tokens, passwords, shared secrets, TOTP
   secrets, recovery codes, API keys, or DEK material in any event
   payload, log line, or dead-letter record. Secret *references* (IDs,
   names, rotation timestamps) are permissible; values never are.
   Events are audit-adjacent data: assume any consumer, log sink, or
   Kafka topic reader can see them.
7. **Separate state axes, always.** Lifecycle, approval, execution,
   verification, and synchronization states are independent fields on
   their own state machines. An event about one axis never implies a
   value on another. `unknown` approval never maps to `approved`.
8. **Ordering per aggregate, not global.** Consumers get total order
   within one aggregate (one incident, one change, one CI); across
   aggregates only causal order via `correlation_id` / `causation_id`.
   No global last-write-wins anywhere (see Synchronization Engine doc).

## 3. Pipeline — domain transaction to consumer

```
[VERIFIED today]                [PROPOSED — future phase]
 Rust domain handler
   │  (permission check, validation, state machine)
   ▼
 SQLite transaction {
   domain row INSERT/UPDATE      ──►  outbox row INSERT (same txn)
   audit row (hash-chained)           event envelope (JSON, §4)
 } COMMIT or ROLLBACK (atomic)
   │
   ▼
 Local dispatcher (in-engine, proposed)
   ├─► local consumers (in-process / stdio JSON-RPC notifications)
   │     • workflow engine (§7)   • search indexer (FTS5, optional)
   │     • sync engine (§9 doc)   • audit projection / UI feed
   └─► optional Kafka producer (only if configured + healthy)
         topics molecule.itsm.*.v1 etc. (see Catalogue doc)
           │
           ▼
       External consumers (adapters, SIEM, analytics)
       — all idempotent, all at-least-once
```

### 3.1 Why the dispatcher lives in (or beside) the engine [RECOMMENDATION]

- The engine already owns the transaction, the audit chain, and the
  permission model; only it can guarantee "row + event commit together".
- **[ASSUMPTION]** The dispatcher is a Rust component inside the engine
  process (same binary, separate module), not a second daemon — consistent
  with the Electron/local-first constraint (no extra services/daemons
  without approval) and with "no unnecessary microservices".
- **[UNRESOLVED]** Whether the dispatcher runs on its own thread inside
  the engine or as a short-lived sweep on a timer / on each mutation.
  Threading matters because Phase C has no async runtime; a blocking
  dispatcher must never stall JSON-RPC handling. Options: (a) a dedicated
  OS thread with a bounded channel; (b) a poll-on-demand sweep after each
  mutating call. Recommend (a) with a bounded queue and back-pressure
  (drop to persisted outbox, never drop the event), but this needs a
  Phase-0 decision on threading/async (std threads vs. adopting `tokio` —
  `tokio` was evaluated and NOT adopted in Phase C, so re-adoption needs
  explicit approval).
- Electron main stays a *transport* for engine↔renderer traffic; it must
  not become a second event authority. Renderer-visible event feeds
  (e.g. a live activity feed) arrive via the existing bridge pattern —
  new `ApiResult`-wrapped methods, `apiVersion` bumped additively — not
  by the renderer reading SQLite or Kafka directly.

### 3.2 Local mode — fully offline [RECOMMENDATION]

- With no Kafka configured, the pipeline ends at the local dispatcher.
  All local consumers (workflows, sync engine, search index, UI feed)
  work identically; only external publication is absent.
- Outbox rows are retained per the retention policy (§5.4) even in local
  mode, so a later Kafka enablement can replay from a chosen point
  (controlled replay, §5.5) rather than losing history — subject to the
  retention window.
- Health reporting follows the existing `health.list` pattern: a new
  `event-dispatcher` / `event-outbox` health entry with states from the
  existing `ServiceState` vocabulary (`running` / `degraded` /
  `unavailable` / `not-configured`; `not-implemented` only if a
  capability is genuinely unbuilt). Kafka health is a separate entry and
  must read `not-configured` when Kafka is not configured — never
  `unavailable` in a way that alarms a local-only user.

## 4. Versioned event envelope [RECOMMENDATION]

One envelope for every domain event, local or Kafka. Serialized as JSON
(`serde`, versioned structs — cf. §15.1 Rust requirements in the Adapter
Framework doc). Field names are `snake_case` on the wire (matching the
engine's existing serde conventions where applicable; the IPC layer's
camelCase is a renderer-facing translation and does not govern events).

```jsonc
// ILLUSTRATIVE — not a wire contract yet; field names/shapes are proposed.
{
  "event_id": "evt_01J…",            // globally unique (UUID v7 recommended), idempotency key
  "event_type": "itsm.incident.created",   // <domain>.<aggregate>.<past-tense verb>
  "event_version": 1,                // schema version of THIS event type (int, starts at 1)
  "occurred_at": "2026-12-01T03:16:22.123Z", // RFC 3339 UTC, engine clock at commit
  "producer": "molecule-engine",     // emitting component
  "source": "molecule",              // logical source system; "servicenow" etc. for inbound
  "workspace": "default",            // tenant/workspace scope (single-workspace today; see below)
  "entity": { "type": "incident", "id": "INC-000123", "aggregate_id": "…" },
  "actor": { "type": "user", "id": "deepak", "roles": ["admin"] },
  "correlation_id": "corr_…",        // end-to-end trace across events (one business operation)
  "causation_id": "evt_…",           // event_id of the event that directly caused this one, if any
  "aggregate_sequence": 42,          // monotonic per aggregate; gap = missed event
  "payload": { /* event-type-specific, versioned; NO secrets (§2.6) */ },
  "metadata": {
    "schema_id": "itsm.incident.created/v1",
    "instance_id": "…",              // engine instance id (cf. app.getStatus.instanceId)
    "api_version": "1"
  }
}
```

Rules:

- `event_id` uniqueness is enforced (unique index in the outbox;
  producers/consumers dedupe on it). Regenerating an `event_id` on retry
  is a bug, not a recovery strategy.
- `event_version` is per event *type*, not global. Adding an optional
  field → minor bump handled by additive compatibility; removing or
  retyping a field → new major version and a new `schema_id`; old
  consumers keep receiving the old version until they upgrade (see
  Catalogue doc, schema-compatibility notes).
- `aggregate_sequence` starts at 1 per aggregate, increments by exactly
  1 per emitted event for that aggregate, and is assigned inside the
  same SQLite transaction as the domain write (so a gap can only mean a
  lost/undelivered event, never a race in assignment).
- `occurred_at` is the commit time, not the dispatch time; dispatch lag
  is measured separately (`dispatched_at` lives in outbox bookkeeping,
  not in the envelope — consumers must not confuse the two).
- `workspace`: **[ASSUMPTION]** a single default workspace exists today;
  the field is reserved now so multi-workspace does not require an
  envelope change later. **[UNRESOLVED]** whether workspaces are a real
  future scope or the field stays a constant.
- Payloads carry *state after the change* plus the minimal *before*
  values needed for diff/merge decisions (old vs. new for changed
  fields); full snapshots belong in the sync/normalization layer, not
  in every event. Payload size bound: **[RECOMMENDATION]** 256 KiB soft
  cap per event; larger content (attachments, full config snapshots)
  travels by reference (ID + fetch via an authorized call), never inline.
- Unknown fields in a payload must be ignored by consumers (forward
  compatibility), never rejected.

## 5. Delivery guarantees

### 5.1 Transactional outbox [RECOMMENDATION]

- Proposed tables (names illustrative; no migration is authorized by
  this document): `event_outbox` (one row per event: envelope JSON,
  `status` ∈ `pending|dispatched|failed|dead_letter`, `attempts`,
  `next_attempt_at`, `created_at`, `dispatched_at`) and
  `event_consumer_offsets` / `event_deliveries` (per-consumer delivery
  state for local consumers that need at-least-once tracking).
- The outbox insert and the domain write share one SQLite transaction.
  If the transaction rolls back, no event exists. If it commits, the
  event exists and will eventually be dispatched — this is the whole
  point of the outbox.
- Outbox rows are never mutated in place by consumers; dispatch updates
  only bookkeeping columns (`status`, `attempts`, `next_attempt_at`).
  The envelope JSON is immutable once written (tamper-evidence aligns
  with the hash-chained audit approach; whether outbox rows join the
  audit hash chain is **[UNRESOLVED]** — recommendation: no, keep the
  audit chain for security decisions only, and give the outbox its own
  integrity check via `event_id` + `aggregate_sequence` continuity).

### 5.2 At-least-once, idempotent consumers [RECOMMENDATION]

- Delivery is at-least-once: a crash between dispatch and consumer ack
  redelivers. Consumers must be idempotent: dedupe on `event_id`
  (persist processed IDs, or use a natural idempotency key derived from
  `entity.id + aggregate_sequence`), and apply state transitions as
  state-machine moves (re-applying the same transition is a no-op),
  never as blind increments.
- Per-aggregate ordering: a consumer processes events for one aggregate
  in `aggregate_sequence` order; on a gap it pauses that aggregate
  (buffers, alerts after a threshold) rather than applying later events
  out of order. Cross-aggregate order is not guaranteed.
- Consumer lag is a first-class metric: `oldest pending event age` and
  `pending count` per consumer, surfaced in health/status and logs.
  **[UNRESOLVED]** alerting thresholds (recommendation: warn at 5 min /
  1,000 pending; page-equivalent at 30 min / 10,000 — but Molecule has
  no paging integration yet, so "alert" initially means a visible
  health state + audit/security event).

### 5.3 Bounded retry [RECOMMENDATION]

- Exponential backoff with full jitter, bounded: e.g. 1 s, 2 s, 4 s,
  8 s, 16 s, 32 s, 60 s (cap), max ~10 attempts or 24 h, whichever
  first — exact numbers are **[UNRESOLVED]** and should be configurable
  per consumer/integration, with defaults in the table in §5.6.
- Retryable vs. terminal failures are distinguished by typed errors
  (cf. Adapter Framework §15.1 error taxonomy): transient network /
  rate-limit / broker-unavailable → retry; validation / unsupported
  capability / permanently rejected payload → dead-letter immediately,
  no retry storm.
- Rate-limit responses (`429`, `Retry-After`) are honoured: the
  dispatcher's next attempt is no earlier than the header demands.
  A consumer that ignores `Retry-After` can get an integration disabled.

### 5.4 Dead-letter [RECOMMENDATION]

- After retries exhaust (or on a terminal error), the event moves to
  `dead_letter` status with the last error, attempt count, and payload
  preserved (still no secrets — if a payload ever contained one, that
  is a separate security incident, not a DLQ feature).
- DLQ is inspectable (list + filter by consumer/event type), replayable
  one-by-one or in bulk by an authorized user (`service:admin` or a
  future `integration:admin` permission — **[UNRESOLVED]** whether a new
  permission is introduced or `service:admin` covers it), and
  discardable only with a reason, recorded in the audit log.
- DLQ entries never auto-delete silently; retention and manual purge
  follow the same retention rules as audit (configurable, default
  **[RECOMMENDATION]** 90 days, matching the existing
  `auditRetentionDays` setting pattern).

### 5.5 Controlled replay [RECOMMENDATION]

- Replay is an explicit, authorized, audited operation: replay events
  for (aggregate | event type | time window | consumer) from the outbox
  or Kafka (subject to retention). Replay re-emits the *same*
  `event_id`s so idempotent consumers dedupe naturally; it never mints
  new IDs for old facts.
- Replay requires a reason and is rate-limited (bounded batch size,
  pause/resume). There is no "replay everything since the beginning"
  button without a confirmation + reason.
- Kafka replay relies on topic retention/compaction (Catalogue doc);
  replay beyond retention is honestly reported as unavailable, not
  silently partial.

### 5.6 Defaults table (proposed — [UNRESOLVED] numbers)

| Parameter | Proposed default | Notes |
|---|---|---|
| Outbox retention (dispatched) | 30 days | Then purge; Kafka retention governs external replay |
| DLQ retention | 90 days | Aligned with audit retention pattern |
| Max delivery attempts | 10 | Then DLQ |
| Backoff | exp + jitter, 60 s cap | Honour `Retry-After` over computed delay |
| Max event payload | 256 KiB | Larger content by reference |
| Dispatcher batch size | 100 events / poll | Bounded; tune per deployment |
| Consumer lag warn / critical | 5 min / 30 min | Health states, not paging (no pager yet) |
| Replay batch size | 100 events | Pause/resume supported |

## 6. Kafka transport (optional) [RECOMMENDATION]

- Kafka is a *transport*, never a workflow engine and never storage of
  record. Local SQLite remains authoritative; Kafka holds a (retained,
  compacted where appropriate) copy of the event stream.
- Producer: the local dispatcher publishes outbox events to Kafka only
  when a broker is configured and reachable. Publish failures keep the
  event `pending` in the outbox (retry per §5.3); they never fail the
  domain transaction (which already committed) and never block local
  consumers.
- Topics, retention, compaction, encryption, ACLs, and schema
  compatibility are specified in the Catalogue doc. Summary of the
  position taken here: one topic per domain family
  (`molecule.itsm.*.v1`, `molecule.network.events.v1`,
  `molecule.security.events.v1`), keyed by aggregate ID (preserves
  per-aggregate order within a partition), TLS + SASL/ACLs, schema
  registry (or `schema_id` in the envelope + a local schema store if no
  registry is deployed — **[UNRESOLVED]**), backward-compatible schema
  evolution only.
- **[UNRESOLVED]** Kafka client choice for Rust (`rdkafka` vs. a pure-Rust
  client) and whether the producer lives in the engine process or in a
  separate (optional, approved) sidecar. Recommendation: in-engine
  producer behind a trait, so local builds can compile it out entirely
  (feature flag), keeping the default binary Kafka-free and lightweight.
- Consumer groups: one group per logical consumer (not per instance),
  so scaling a consumer does not duplicate processing. Group IDs are
  versioned with the consumer (`molecule-sync-v1`) so a breaking
  consumer change can start a fresh group deliberately, not accidentally.

## 7. Workflow execution — separate from transport

Workflows (rules that react to events) are **consumers**, not part of
the transport. The transport's job ends at delivery; what a workflow
*does* with an event is a separate, permission-checked, audited domain
operation.

### 7.1 Condition language [RECOMMENDATION]

Conditions evaluate over nested payload values, with:

- Field paths (dot notation, e.g. `payload.priority`, `payload.ci.id`),
  comparison operators (`==`, `!=`, `<`, `<=`, `>`, `>=`, `in`, `contains`,
  `exists`), string/numeric/boolean/enum literals.
- `AND` / `OR` groups, nestable; `NOT` on a group or clause.
- Time-window / correlation conditions: "N events of type T for the same
  aggregate/correlation within window W" (e.g. 3 critical alerts for one
  CI in 15 min), and "event B within W after event A for the same
  correlation_id".
- Threshold conditions on aggregates: counts, and (where the payload
  carries them) numeric thresholds such as SLA breach risk.
- Conditions are data (stored, versioned rules), not code. No embedded
  scripts. A condition that cannot be parsed/validated is rejected at
  rule-save time with a typed error, never evaluated leniently at runtime.

### 7.2 Worked example [RECOMMENDATION — illustrative]

> **WHEN** `itsm.incident.created`
> **IF** `payload.priority == "critical" AND payload.category == "network"`
> **THEN** assign to the network on-call group, notify (in-app + configured
> channel), and create a linked task.

Mechanics that must hold for this example (and every workflow):

1. The workflow triggers on the *delivered event*, not on a DB poll.
2. Each THEN action is a separate domain operation, executed through the
   engine with the workflow's own authorization (a service identity with
   only the permissions its actions need — **[UNRESOLVED]** service-identity
   model), not with the triggering user's session.
3. Each action emits its own event (`itsm.incident.assigned`,
   `itsm.notification.sent`, `itsm.task.created`) with `causation_id`
   set to the triggering event and the same `correlation_id` — so the
   chain is traceable and loop detection works (an action's own event
   must not re-trigger the same rule: rules match on event type +
   conditions, and a guard excludes events whose `causation_id` chain
   already contains this rule's execution — see Synchronization doc §6
   for the loop-prevention family).
4. **Approval ≠ execution.** If an action requires approval (e.g. a
   change execution), the workflow creates an *approval request*
   (`itsm.approval.requested`), and stops. Execution happens only after
   a separate, human (or separately authorized) approval decision
   (`itsm.approval.approved`), and execution success/failure is a third
   fact (`itsm.change.executed` / `itsm.change.execution_failed`),
   verified separately (`itsm.change.verified`). A workflow never
   executes a high-risk change on its own authority.
5. Workflow runs are recorded (rule id, triggering event, condition
   result, each action's outcome, duration) and auditable; a failed
   action does not silently vanish — it retries per §5.3 or dead-letters.
6. A workflow rule can be disabled without deleting it; disabling takes
   effect for events arriving after the disable (in-flight runs finish
   or are cancelled per policy — **[UNRESOLVED]**).

### 7.3 What workflows must NOT do

- Execute device changes, apply AAA intent, or touch production devices
  directly. Those go through the existing approval → execution →
  verification pipeline (which this architecture must integrate with,
  not bypass or duplicate).
- Send credentials, tokens, or secrets in notifications (see §2.6).
- Loop unboundedly: every rule has a max-actions-per-trigger and a
  max-chain-depth (recommendation: depth 5, **[UNRESOLVED]**).

## 8. Security and privacy [RECOMMENDATION]

- Events contain no secrets (§2.6); enforcement is at emission time
  (a payload allow-list per event type — only declared fields are
  emitted — is recommended over a deny-list, because deny-lists miss
  new fields). A test must assert this per event type (fixture tests,
  cf. Adapter Framework §15.1).
- Actor identity in events is the authenticated user / service identity;
  actor *permissions at emission time* are not embedded (they change;
  the audit log is the record of what was permitted when).
- Kafka topics are ACL'd per consumer group; a consumer reads only the
  topics it needs. TLS in transit; encryption at rest is a broker /
  deployment concern, documented in the Catalogue doc.
- Event payloads may contain personal data (requester names, emails in
  ITSM records). Retention, export, and deletion follow the same policy
  as the underlying records; deleting a record should tombstone its
  events (a `*.deleted` event + payload redaction on replay — detail
  **[UNRESOLVED]**, to be decided with the data-retention track).
- The renderer receives events only through authorized bridge methods;
  it never subscribes to Kafka or reads the outbox.

## 9. Observability [RECOMMENDATION]

- Structured logs (existing `tracing`): one line per dispatch outcome
  (event_id, consumer, outcome, latency, attempt), never payloads or
  secrets. Metrics (names illustrative): `outbox_pending`,
  `outbox_oldest_age_seconds`, `dispatch_latency_seconds`,
  `consumer_lag_seconds`, `dlq_count`, `replay_count`. No metrics
  backend is chosen here — **[UNRESOLVED]** (local log + health page
  first; Prometheus only if a later phase approves it — note CloudForge
  precedent is not Molecule precedent).
- Health entries (via existing `health.list`): `event-dispatcher`,
  `event-outbox`, `kafka-producer` (when configured), per-consumer lag
  as detail text. States reuse `ServiceState`.

## 10. Extension points for the future phase [RECOMMENDATION]

| Extension | Where it lands | Notes |
|---|---|---|
| New event types | Catalogue doc + engine emission site | Additive; new `event_version: 1` |
| New local consumer | Dispatcher registry | Must declare idempotency + ordering needs |
| Kafka enablement | Config + producer trait impl | Feature-flagged; local build unaffected |
| Workflow rules | Workflow store + condition evaluator | Data, not code; versioned |
| Search index (FTS5) | Consumer of events | SQLite FTS5 default (per master spec); never authoritative |
| ML / decision intelligence | Consumer only | No fake predictions; model outputs are advisory events, labelled as such |

## 11. Unresolved decisions (consolidated)

1. Dispatcher threading/async: dedicated thread vs. poll sweep; `tokio`
   re-adoption needs approval (Phase C declined it).
2. Kafka client crate and in-engine vs. sidecar producer; feature-flag shape.
3. Schema registry vs. local schema store for Kafka.
4. Whether outbox rows join the audit hash chain (recommendation: no).
5. Exact retry/backoff/retention numbers (§5.6 table).
6. Consumer-lag alerting thresholds and channel (no pager exists yet).
7. Workflow service-identity / authorization model; max chain depth.
8. `workspace` field: real multi-workspace scope or permanent constant.
9. DLQ replay / purge permission: new `integration:admin` vs. `service:admin`.
10. Event payload redaction / tombstoning on record deletion.
11. Metrics backend (logs + health first, or Prometheus).

## 12. Sources

- **[VERIFIED]** `README.md`, `docs/phase-c-contract.md`,
  `src/shared/ipc.ts`, `rust/Cargo.toml`, `rust/src/{main,engine,handlers,error,crypto}.rs`
  (read 2026-12-01 for this track).
- Master spec §§10, 15.1 as summarized in the commissioning task
  (the full spec text was not present in the repo; where the task
  summary and this document differ, the task summary governs and the
  difference should be flagged to the coordinator).
