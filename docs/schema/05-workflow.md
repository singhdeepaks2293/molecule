# Workflow engine and seed workflows — Molecule schema reference

> Scope: the workflow engine (`rust/src/workflow.rs`, 3,933 lines), its
> migration-v16 tables and seeds (`rust/src/migrations.rs`,
> `MIGRATION_V16_SQL`), the `workflow.*` JSON-RPC dispatch
> (`rust/src/handlers.rs`), the outbox consumer and ECA `workflow.start`
> (`rust/src/events.rs`), and the Step 14 design doc plus the
> event-driven-architecture doc (`docs/itsm/`).
>
> Repo: `~/workspace/molecule`, HEAD `3675af7`.
> This file was written read-only against the repo tree: no file under
> `~/workspace/molecule` was modified. At refresh time the tree is
> clean at HEAD `3675af7` (the #13/#17/#21 work is committed); the
> working-tree files noted in the first draft are all committed now.
> `docs/itsm/MOLECULE_ITSM_STEP14_WORKFLOW.md` and
> `docs/itsm/MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md` were clean,
> so every quotation below is the committed state at HEAD.
>
> Conventions: field names are quoted exactly as they appear in code /
> stored JSON. The engine's JSON-RPC surface uses camelCase
> (`definitionId`, `triggerEventId`, `maxAttempts`); stored JSON
> (`trigger_json`, `steps_json`) and the outbox envelope use the same
> camelCase step/trigger keys, while the event envelope itself is
> snake_case (`event_id`, `event_type`, `correlation_id`).
> Where a shape is only partially determined by the code, that is said
> explicitly in § "Not documented" rather than guessed.

## 1. Engine overview

- File: `rust/src/workflow.rs`. Synchronous engine, no async runtime
  (no `tokio`), no listener. Definitions are versioned **data, never
  code**; instances pin the definition version they started with.
- Steps execute through the **same engine operations the UI/API call**
  (one code path, permissions enforced once). There is no back door.
- Three entry points that can start a workflow:
  1. the outbox consumer `"workflow"` (`workflow::apply_event`,
     `rust/src/events.rs` `process_delivery` arm `CONSUMER_WORKFLOW`);
  2. an ECA rule action `workflow.start`
     (`workflow::start_from_eca`, called from `events.rs`
     `execute_action`);
  3. an explicit `workflow.start` JSON-RPC call
     (`workflow::start_instance` via the `WorkflowEngine` trait).
- Kafka mirrors `molecule.workflow.*` events outward and is **never**
  on a workflow's critical path (workflow.rs module docs; Step 14
  doc §6; `health_entry` detail string).
- Invariants enforced engine-side, never UI-only (workflow.rs module
  docs, lines 13–72):
  - state transition + `molecule.workflow.*` event + audit row in
    **one transaction per step** (outbox pattern); a rollback removes
    the event. Payloads carry ids/states/codes/counts only — no
    configs, command text, device output, credentials, or free text
    (existing secret scan + 256 KiB cap apply).
  - Idempotent start by `(definition_id, trigger_event_id)`.
  - Causation chains: max chain depth 5 (shared with ECA), loop guard,
    self-triggering loops refused. Definitions immutable once instances
    exist — an update always mints a new version; old versions retained.
  - Permission checked **per step at run time**, not definition time.
  - Restart recovery: stale step leases expire, uncertain steps go to
    `state-check`, never a blind re-execute.
  - `wait.window` reuses the existing calendar/DST machinery; no
    second time model. Windows are UTC instants with a named IANA
    timezone validated by `itsm::valid_timezone`.
- Constants (`workflow.rs`):
  - `WORKFLOW_ACTOR_ID = "system:workflow"`,
    `CONSUMER_WORKFLOW = "workflow"`,
    `STEP_LEASE_SECS = 300`, `DEFAULT_MAX_ATTEMPTS = 3`,
    `RETRY_BACKOFF_CAP_SECS = 60`.
  - Permissions: `workflow:read`, `workflow:manage`,
    `workflow:signal` (`PERM_WORKFLOW_READ` / `PERM_WORKFLOW_MANAGE` /
    `PERM_WORKFLOW_SIGNAL`). Role grants (engine.rs `BUILTIN_ROLES`
    and the v16 `role_permissions` seeds, identical): Admin holds all
    three (via `ALL_PERMISSIONS`); `Network Engineer-Operator` holds
    `workflow:read` + `workflow:signal`; `Read-Only` holds
    `workflow:read`; Approver holds none of the three.

## 2. Tables (migration v16, `MIGRATION_V16_SQL`)

Exact DDL from `rust/src/migrations.rs` lines 2191–2253 (verbatim
column lists; `IF NOT EXISTS` omitted here for brevity only in the
surrounding prose — the column definitions below are copied verbatim):

### `workflow_definitions` — PK `(id, version)`

```sql
CREATE TABLE IF NOT EXISTS workflow_definitions (
    id TEXT NOT NULL,
    version INTEGER NOT NULL,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    trigger_json TEXT NOT NULL DEFAULT '{}',
    steps_json TEXT NOT NULL DEFAULT '{"steps":[]}',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (id, version)
);
```

Row type in code (`WorkflowDefinition`, workflow.rs lines 221–231):
`id: String, version: i64, name: String, enabled: bool,
trigger_json: String, steps_json: String, created_by: String,
created_at: String`. Column order in `DEFINITION_COLS`:
`id, version, name, enabled, trigger_json, steps_json, created_by, created_at`.

### `workflow_instances` — one row per run

```sql
CREATE TABLE IF NOT EXISTS workflow_instances (
    id TEXT PRIMARY KEY,
    definition_id TEXT NOT NULL,
    definition_version INTEGER NOT NULL,
    status TEXT NOT NULL,
    trigger_event_id TEXT NOT NULL,
    correlation_id TEXT,
    aggregate_type TEXT,
    aggregate_id TEXT,
    state_json TEXT NOT NULL DEFAULT '{}',
    current_step TEXT,
    started_by TEXT NOT NULL,
    authorized_by TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    completed_at TEXT,
    UNIQUE (definition_id, trigger_event_id)
);
CREATE INDEX IF NOT EXISTS idx_workflow_instances_status
  ON workflow_instances(status, updated_at);
```

The `UNIQUE (definition_id, trigger_event_id)` pair is the
idempotency key — a redelivered trigger can never create a second
instance. Row type (`WorkflowInstance`): `id, definition_id,
definition_version: i64, status, trigger_event_id,
correlation_id: Option<String>, aggregate_type: Option<String>,
aggregate_id: Option<String>, state_json, current_step: Option<String>,
started_by, authorized_by: Option<String>, created_at, updated_at,
completed_at: Option<String>`.

### `workflow_steps` — one row per step execution

```sql
CREATE TABLE IF NOT EXISTS workflow_steps (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    step_key TEXT NOT NULL,
    status TEXT NOT NULL,
    attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    next_attempt_at TEXT,
    idempotency_key TEXT UNIQUE,
    locked_by TEXT,
    lease_expires_at TEXT,
    input_ref TEXT,
    output_ref TEXT,
    error_code TEXT
);
CREATE INDEX IF NOT EXISTS idx_workflow_steps_instance
  ON workflow_steps(instance_id, step_key);
```

Row type (`WorkflowStep`): `id, instance_id, step_key, status,
attempt: i64, max_attempts: i64, next_attempt_at: Option<String>,
idempotency_key: Option<String>, locked_by: Option<String>,
lease_expires_at: Option<String>, input_ref: Option<String>,
output_ref: Option<String>, error_code: Option<String>`.
Note: `input_ref` is never written by any code path read here (step
rows are inserted with only `id, instance_id, step_key, status,
attempt, max_attempts`; see §7.3) — see "Not documented".

### `workflow_timers` — owned timers

```sql
CREATE TABLE IF NOT EXISTS workflow_timers (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    fire_at TEXT NOT NULL,
    purpose TEXT NOT NULL,
    fired INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_workflow_timers_due
  ON workflow_timers(fired, fire_at);
```

`purpose` is `"timer:<stepKey>"` for `wait.timer` and
`"window-open:<stepKey>"` for `wait.window` (workflow.rs
`advance_instance`). `id` values are minted as `wf-timer-<uuid>`.

### `workflow_signals` — delivered signals

```sql
CREATE TABLE IF NOT EXISTS workflow_signals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    instance_id TEXT NOT NULL,
    name TEXT NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}',
    consumed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_workflow_signals_instance
  ON workflow_signals(instance_id, consumed);
```

`workflow.signal` inserts with `consumed = 1`; the Relay's
`signal_workflow_instance` inserts with `consumed = 0` (see §10.3).

### v16 registry / grants seeded alongside the tables

- 20 `molecule.workflow.*` event types at v1 in `event_schemas`
  (listed in §6).
- `role_permissions` rows: `workflow:read` for `Admin`,
  `Network Engineer-Operator`, `Read-Only`; `workflow:manage` for
  `Admin`; `workflow:signal` for `Admin` and
  `Network Engineer-Operator`.
- 9 seed definitions, version 1, `enabled = 1`,
  `created_by = 'migration-v16'`, `created_at = '2026-12-02T00:00:00Z'`
  (see §9).

## 3. Definition schema

### 3.1 Stored shape

A definition row stores two JSON blobs plus a schema-version column
(migration v24, Automation Studio Phase 1):

- `trigger_json`: a trigger object (see §3.2).
- `steps_json`: either a bare JSON array of steps, or an object
  `{"steps": [...], "compensation": [...]}`. All 9 seeds use the
  object form. `validate_steps` accepts both; a bare array means
  `compensation = []`.
- `schema_version INTEGER NOT NULL DEFAULT 0`: `0` = legacy
  old-shape row, `1` = canonical `molecule-flow/1` definition.
  Canonical rows store the full envelope in `steps_json` (see §14):
  `{"format": "molecule-flow/1", "schemaVersion": 1,
  "catalogueVersion": <current>, "description"?, "inputs"?,
  "variables"?, "steps": [...], "outputs"?,
  "compensation": [...]}`. Legacy rows keep the old shape and are
  never rewritten by the migration (all historical rows are `0`).

### 3.2 Trigger schema

```jsonc
{
  "eventType": "<registered event type, 1-128 chars, required>",
  "condition": null | { /* ECA condition, see below */ }
}
```

Validation (`validate_trigger`, `validate_trigger_for_conn`,
workflow.rs lines 470–500):

- The trigger must be a JSON object; `eventType` is required,
  non-empty, ≤ 128 chars.
- If `condition` is present and non-null it is validated by
  `events::validate_condition` (the shared ECA condition validator).
- `validate_trigger_for_conn` additionally requires the event type
  to be **registered** in `event_schemas` at version 1
  (`events::validate_trigger_registered`); an unregistered type is
  refused with `ECA trigger event type '…' is not registered in the
  event schema registry`. (Consequence: a definition whose trigger
  is e.g. `"manual"` cannot be saved; RPC `workflow.start` ignores
  the trigger — see §8.1.)
- No other trigger fields exist in code. There is no schedule/cron
  trigger, no manual-trigger flag, and no per-definition
  `maxChainDepth` / concurrency field in the trigger object.

### 3.3 Condition language (shared with ECA, `events.rs`)

A condition is a JSON object, one of:

- Group: `{"all": [<condition>, …]}`, `{"any": [<condition>, …]}`,
  `{"not": <condition>}` — nestable, validated recursively.
- Leaf clause: `{"field": "<dot path>", "op": "<operator>",
  "value": <literal>}` ( `value` optional for `exists`).
  - Allowed fields: any `payload.*` path, plus `event_type`,
    `entity.type`, `entity.id`, `entity.aggregate_id`, `actor.id`,
    `actor.type`, `aggregate_sequence`, `occurred_at`,
    `correlation_id`. Anything else is refused at save time.
  - Allowed operators: `==`, `!=`, `<`, `<=`, `>`, `>=`, `in`,
    `contains`, `exists`.
  - `in` requires `value` to be an array; `exists` takes an
    optional boolean `value` (default `true`).
  - Evaluation (`eval_condition`): `==`/`!=` use numeric-aware
    equality (`json_eq`: numbers compared as f64); `<`/`<=`/`>`/`>=`
    compare numbers as f64 or strings lexicographically, anything
    else is false; `contains` is substring for strings, membership
    for arrays; `exists` is true when the resolved field is not
    JSON null (a missing field resolves to `Null`, so missing counts
    as not-existing). A malformed condition object evaluates to
    `false` (not an error) at run time; save-time validation is the
    guard.
  - **Time-window / correlation conditions are refused** at save
    time with `UNSUPPORTED_CAPABILITY`
    (`condition_uses_time_window` in `validate_condition`): e.g.
    "N events of type T within W" or "event B within W after event
    A" are not supported — the engine evaluates one event at a time
    with no windowed state.
- The only seed that uses a condition is `wf-emergency-change`
  (§9.2): `{"field": "payload.changeType", "op": "==", "value": "emergency"}`.
  All other seeds have `"condition": null`.

### 3.4 Step schema (`StepDef`, workflow.rs lines 328–334)

```jsonc
{
  "key": "<1-128 chars, required, unique across steps AND compensation; canonical definitions require ^[A-Za-z][A-Za-z0-9_]{0,63}$>",
  "type": "<action type, required — see §4>",
  "params": { /* JSON object, default {} — secret-scanned, see §14 */ },
  "maxAttempts": <integer 1-10, default 3>,
  "actionVersion": "<pinned catalogue action version, e.g. \"1.0.0\" — required on canonical definitions, optional on legacy>"
}
```

Validation (`validate_step`, `validate_steps`):

- `key` required, non-empty, ≤ 128 chars. Canonical
  `molecule-flow/1` definitions require strict keys
  (`^[A-Za-z][A-Za-z0-9_]{0,63}$`); legacy definitions keep the
  1–128 rule and existing keys (including the seeds' kebab-case
  keys) are grandfathered, never rewritten.
- `type` required. A NEVER-list type is refused with
  `PERMISSION_DENIED` naming rule `workflow.never-list` (§5). An
  unknown (not in `SUPPORTED_ACTION_TYPES`) type is refused with
  `UNSUPPORTED_CAPABILITY`, listing the supported types.
- `maxAttempts` defaults to `DEFAULT_MAX_ATTEMPTS` (3) when absent;
  must be 1–10.
- `params` defaults to `{}`; must be a JSON object. Params are
  secret-scanned (keys AND values, recursively) before persistence
  (§14): suspected secret material is refused with the field path
  named and the value never echoed. The sanctioned reference form
  `{"$secretRef": "<name>"}` passes validation; dispatch refuses it
  fail-closed until resolution exists (Phase 2+).
- `actionVersion` (Phase 1): a string when present, 1–32 chars. The
  pin is checked against the Rust-owned catalogue at save time
  (`validate_action_versions`): an unknown version is refused, and a
  canonical step without a pin is refused. Legacy steps may omit it.
- Duplicate step keys across `steps` + `compensation` are refused.
- `{{steps.<key>.output}}` / `{{steps.<key>.item}}` references in
  params must name a step key that exists in the definition
  (reference compatibility, §14). NOTE: the v1 resolver does not yet
  substitute step-output references at dispatch — they are validated
  now so v1-saved definitions are already Phase 2 compatible.
- Definition caps (Phase 1, D-7): serialized definition ≤ 256 KiB;
  steps + compensation ≤ 500.
- Note the field name is `"type"`, not `"action"` (Step 14 doc §11
  records this as a found test-expectation mismatch).

### 3.5 Compensation / rollback shape

Compensation is a second list of steps in the same `StepDef` shape,
stored under `steps_json.compensation`. Semantics
(`run_compensation`, lines 1599–1651; `fail_instance`, lines
1652–1686):

- Compensation runs **only on instance failure** (`fail_instance`),
  via the same step executor — same permission checks, same NEVER
  list. It is not run on cancel.
- It runs **after** the terminal `failed` transition is decided but
  the `compensation_started` / `compensation_completed` events are
  emitted around it. Outcome is recorded in the
  `molecule.workflow.compensation_completed` event payload as
  `{"instanceId", "definitionId", "definitionVersion",
  "outcome": "completed" | "partial", "failedSteps": <count>}`.
  `outcome` is `"completed"` when no compensation step failed,
  `"partial"` otherwise. A compensation step that refuses (e.g.
  `human.task`, which is `UNSUPPORTED_CAPABILITY`) ends the
  compensation as partial — recorded, never silent. A compensation
  step that returns `Waiting` is recorded with status `"waiting"` in
  the internal outcomes list; the code does not wait for it (see
  "Not documented").
- Compensation steps are **not** written to `workflow_steps` rows
  (no step row is created for them; outcomes live only in the event
  payload and the `workflow.compensation` audit row).
- There is no `itsm.change.rollback` compensation action in the
  Step 14 action set (Step 14 doc OPEN-14-4); the only seed with a
  non-empty compensation is `wf-failed-verification-recovery` (§9.7),
  whose compensation is notify + `human.task` (the latter refuses
  honestly, so that compensation always ends `partial` in practice).
- No compensation timeout, ordering guarantee beyond list order, or
  retry policy is defined in code beyond each step's own
  `maxAttempts` — and note `run_compensation` executes each
  compensation step **once** via `execute_step_action` directly; it
  does not loop on retryable failures (see "Not documented").

### 3.6 Definition JSON as returned by the API (`definition_json`)

`workflow.definition.create/update/get/list` return a **reshaped**
definition, not the stored blobs:

```jsonc
{
  "id": "<id>",
  "version": <int>,
  "name": "<name>",
  "enabled": <bool>,
  "schemaVersion": <0 legacy | 1 canonical>,
  "format": "<\"molecule-flow/1\" — canonical rows only>",
  "catalogueVersion": <int — canonical rows only>,
  "description": "<string — canonical rows only, when authored>",
  "inputs": { /* canonical rows only, when authored */ },
  "variables": { /* canonical rows only, when authored */ },
  "outputs": { /* canonical rows only, when authored */ },
  "authoredBy": "<created_by — canonical rows only>",
  "triggerEventType": "<eventType from trigger_json, or \"\">",
  "condition": null | { /* condition object from trigger_json */ },
  "steps": [ {"key":…, "type":…, "params":…, "maxAttempts":…, "actionVersion":… /* when pinned */}, … ],
  "compensation": [ /* same shape */ ],
  "createdBy": "<created_by>",
  "createdAt": "<RFC 3339>"
}
```

`workflow.definition.get` additionally adds `"versions": [
{"version", "enabled", "createdBy", "createdAt", "schemaVersion"}, … ]` (all versions,
ascending). If a stored `steps_json` fails validation at read time,
`definition_json` falls back to empty steps/compensation
(`validate_steps(...).unwrap_or_default()`) — a corrupt stored row is
rendered as having no steps rather than erroring.

## 4. Supported action types (`SUPPORTED_ACTION_TYPES`, workflow.rs lines 131–143)

Exactly 13, each mapping to exactly one existing engine operation —
never a back door:

| Action type | Engine operation it calls | Notes |
|---|---|---|
| `sla.evaluate` | `itsm_step4::evaluate_sla_internal` | Needs `itsm.sla:read` (held). Params `entityType`/`entityId` optional; defaults to instance `aggregate_type`/`aggregate_id`; `entityType` defaults to `"incident"` if neither is set. Fails `VALIDATION_FAILED` when no entity id can be resolved. |
| `notification.send` | Enqueues `itsm.notification.sent` per recipient via `itsm::enqueue_event_for_actor` | Params: `to` (array, required — see §4.1), `subjectRef` (optional, defaults to the trigger event id). |
| `itsm.change.requestApproval` | `itsm::request_approval_as` | Needs `itsm.change:write`. Params get `id` + `version` (from `change_execution_facts`) injected. `policyFrom` indirection supported (§4.2). |
| `itsm.change.schedule` | `itsm::schedule_change_as` | Needs `itsm.change:write`. Same `id`/`version` injection. |
| `itsm.change.checkConflicts` | `itsm::check_conflicts_as` | Needs `itsm.change:read`. Same injection. |
| `itsm.change.startPrecheck` | `itsm::start_precheck_as` | **Delegation-gated** (§8.2). Params `checks` (array of `{"name", "required"}`) passed through. |
| `itsm.change.completePrecheck` | `itsm::complete_precheck_as` | **Delegation-gated**. `resultsFrom` indirection supported (§4.2). |
| `automation.render` | — (none) | Always fails `UNSUPPORTED_CAPABILITY`: "no template renderer exists yet (renderers land in Step 17)". See Discrepancies. |
| `relay.job.submit` | `relay::submit_for_workflow` (Step 16, real Relay) | **Delegation-gated + change-state-gated** (§8.2, §10.3). Params: `capability` (required — see §10.3), `ciId` / `targetCiIds` / `groupId` / `stepRef` / `idempotencyKey` / `expiresAt`. |
| `wait.signal` | — (state machine only) | Params: `signalName` (required, non-empty). Returns `Waiting{kind:"signal"}`. |
| `wait.timer` | — (state machine + `workflow_timers` row) | Params: `durationSeconds` (int) or `fireAt` (RFC 3339). See §7.4. |
| `wait.window` | — (state machine + `workflow_timers` row) | Params: `notBefore` / `notAfter` (RFC 3339), `timezone` (IANA name, default `"UTC"`, validated by `itsm::valid_timezone`). See §7.4. |
| `human.task` | — (none) | Always fails `UNSUPPORTED_CAPABILITY`: "no human-task queue exists yet". |

Step-outcome type (`StepOutcome`, lines 1145–1153):
`Completed { detail: String }`, `Waiting { kind: String, detail: String }`,
`Failed { error_code: String, message: String, retryable: bool }`.
`failed_from_api` maps an `ApiError` to retryable = **false** for
`ValidationFailed`, `PermissionDenied`, `UnsupportedCapability`,
`Conflict`; **true** for any other error code. `failed_unsupported`
is always non-retryable. For `relay.job.submit`, a failed job is
retryable only for failure codes `NETMIKO_TIMEOUT`, `WORKER_ERROR`,
`ACK_TIMEOUT`, `WORKER_DIED`.

### 4.1 `notification.send` recipients (`resolve_recipients`)

- `params.to` must be an array; each entry is a string: either a
  `payload.*` path (resolved against the trigger event envelope via
  `events::resolve_field`) or a literal id (treated as type `"user"`).
- A `payload.*` path resolving to a string yields one recipient; to
  an array, one recipient per string element; to anything else
  (including missing → `Null`), none.
- Recipient type is derived from the path: `payload.assignmentGroup`
  → `"assignment-group"`, `payload.managerId` → `"manager"`,
  `payload.linkedRecordIds` → `"record"`, anything else → `"user"`.
  Results are sorted and deduplicated.
- If no recipient resolves, the step fails `VALIDATION_FAILED`
  ("no recipients resolved from the triggering event payload …
  see Step 14 doc OPEN-14-1"). Recipients are references, never
  expanded to individuals (ECA OPEN-10 applies equally); there is no
  record-based recipient resolution and no group fan-out in code.
- Per recipient, one `itsm.notification.sent` event is enqueued with
  payload `{"recipientType", "recipientId", "subjectRef",
  "triggerEventType", "triggerEventId"}`; `subjectRef` defaults to
  the instance's trigger event id. Aggregate for the event is the
  instance's `aggregate_type`/`aggregate_id`, defaulting to
  `"workflow"` / the instance id.

### 4.2 Parameter resolution (`resolve_value`, `resolve_step_params`)

Applied to every step's params before execution, recursively over
objects and arrays:

- `"$input.<dotted path>"` — a whole string value starting with
  `$input.` is replaced by the value at that path inside
  `state_json.input`; a missing path resolves to JSON `Null`.
- `"{{…}}"` placeholders inside strings (substring replacement):
  `{{entity.id}}`, `{{entity.type}}` (from
  `state_json.triggerEvent.entity.*`), `{{trigger.event_id}}`,
  `{{correlation_id}}`, `{{aggregate.id}}`, `{{instance.id}}`.
  Unknown placeholders are left unchanged (no error). Anything else
  passes through unchanged.
- `policyFrom`: if `params` contains `"policyFrom": "input.<path>"`,
  that key is **removed** and `"policy"` is inserted with the value
  found at that path inside `state_json.input` (missing → `Null`).
  Used by `itsm.change.requestApproval` (seed `wf-emergency-change`).
- `resultsFrom`: same pattern; `"resultsFrom": "input.<path>"` is
  removed and `"results"` inserted with the resolved value (missing
  → `Null`). Used by `itsm.change.completePrecheck` (seed
  `wf-standard-change-execution`). A static `"passed"` result in a
  definition is deliberately not supported — results must come from
  input.
- The change id a change action targets (`change_id_for_step`):
  explicit `params.changeId` first, then the instance's aggregate
  when `aggregate_type == "change"`, then the delegation's change.
  None means the step cannot run (`VALIDATION_FAILED` naming the
  three sources).

## 5. Service identity `system:workflow` and the NEVER list

### 5.1 The identity

- `WORKFLOW_ACTOR_ID = "system:workflow"`, modelled on
  `system:eca`. Not a user/role; no session/password/TOTP.
- Fixed permission set (`WORKFLOW_PERMISSIONS`, workflow.rs
  lines 120–121): exactly
  `["itsm.change:read", "itsm.change:write", "itsm.sla:read"]`.
  It can request an approval, schedule a change, check conflicts,
  and evaluate SLA — planning actions. It does **not** hold
  `itsm.change:execute`, `itsm.change:approve`,
  `itsm.change:verify`, any `aaa.*` write, or any secret
  permission. `workflow_can(permission)` checks against this fixed
  list, never against a role row an Admin could widen.
- Actor JSON (`workflow_actor_json`):
  `{"type": "service", "id": "system:workflow", "roles": ["workflow"]}`.
- Session context (`workflow_session_ctx`): `SessionCtx { id:
  "system:workflow", username: "system:workflow", roles:
  ["workflow"], permissions: <the fixed set above>,
  mfa_verified: true }`. Engine functions called under it do not
  re-check permissions; the step dispatcher checks this identity's
  permissions explicitly before each call.
- It acts only on a delivered event, an owned timer, or a signal.

### 5.2 The NEVER list — exact contents

`NEVER_ACTION_TYPES` (workflow.rs lines 149–163), verbatim:

```rust
pub const NEVER_ACTION_TYPES: &[&str] = &[
    "itsm.change.approve",
    "itsm.change.decideApproval",
    "itsm.approval.decide",
    "itsm.change.verify",
    "itsm.change.recordExecution",
    "itsm.change.execute",
    "aaa.secrets.read",
    "aaa.secrets.rotate",
    "secret.read",
    "secret:reference:read",
    "secret:reference:manage",
    "aaa.apply:request",
    "aaa.intent:write",
];
```

Plus the pattern rules in `is_never_action_type` (lines 174–179),
which make the list fail-closed for future action types:

```rust
pub fn is_never_action_type(t: &str) -> bool {
    NEVER_ACTION_TYPES.contains(&t)
        || t.starts_with("aaa.")
        || t.starts_with("secret")
        || t.contains("secret")
}
```

So: any action type starting with `aaa.` (any AAA write — and, by
the prefix rule, any future `aaa.*` operation), anything starting
with `secret`, and anything containing the substring `secret` is
never-allowed by construction, even if not listed explicitly.

In prose, the NEVER list forbids `system:workflow` from ever:
approving a change (`itsm.change.approve`,
`itsm.change.decideApproval`, `itsm.approval.decide`); verifying a
change or recording execution (`itsm.change.verify`,
`itsm.change.recordExecution`); executing a change
(`itsm.change.execute`); reading or rotating secrets
(`aaa.secrets.read`, `aaa.secrets.rotate`, `secret.read`,
`secret:reference:read`, and anything `*secret*`); and writing AAA
objects (`secret:reference:manage`, `aaa.apply:request`,
`aaa.intent:write`, and any `aaa.*` operation).

### 5.3 Enforcement points (defense in depth)

1. **Save time** — `validate_step` refuses a NEVER-list step type
   with `PERMISSION_DENIED` and the message:
   `"Workflow step '<key>' uses action type '<type>', which is on
   the workflow NEVER list (rule workflow.never-list):
   system:workflow must never approve, verify its own execution,
   read secrets, or write AAA objects"`.
2. **Dispatch time** — `check_never_list` (lines 719–737) re-checks
   every step before execution, so a hand-edited definition row
   cannot bypass the save-time check. A denial is audited
   (`engine.audit`, actor `system:workflow`, action
   `workflow.never-list.denied`, result `denied`, reason naming the
   action/instance/definition) and the step fails closed with
   `PERMISSION_DENIED` (`workflow.never-list: system:workflow must
   never perform '<type>' (approve, verify-as-executor, read
   secrets, and AAA writes are denied + audited)`).
3. **Contextual NEVER rules R2/R3** — `check_contextual_never`
   (lines 746–770): executing a change the workflow approved (R2),
   or verifying a change it executed (R3). In Step 14 no action
   type approves or verifies anything, so the check is structural:
   it refuses exactly `itsm.change.approve`,
   `itsm.change.decideApproval`, `itsm.approval.decide`,
   `itsm.change.verify` with
   `"workflow.never-list (R2/R3): system:workflow must never
   approve a change it may execute or verify a change it executed;
   action '<type>' is refused for instance <id>"`.
   The code comment states this helper is the recorded enforcement
   point any future approve/verify-capable action type must call
   first. (Note: because those four types are already on the
   explicit NEVER list, `check_never_list` fires first in practice;
   the contextual check is a second, named gate.)
4. Tests: `never_list_refused_at_save_time_and_at_dispatch`
   (workflow.rs lines 3451–3510) asserts save-time refusal plus
   dispatch-time refusal for 5 forbidden types and ≥ 5
   `workflow.never-list.denied` audit rows.

## 6. Workflow events (`molecule.workflow.*`)

v16 registers exactly 20 types at v1 in `event_schemas` (migration
lines 2254–2273), all with `created_at '2026-12-02T00:00:00Z'` and
`schema_id '<type>/v1'`:

`definition_created`, `definition_updated`, `enabled`, `disabled`,
`trigger_matched`, `trigger_skipped_duplicate`, `started`,
`step_started`, `step_completed`, `step_failed`, `step_retried`,
`waiting`, `signal_received`, `timer_fired`,
`compensation_started`, `compensation_completed`, `completed`,
`failed`, `cancelled`, `resumed_after_restart`.

Emission (workflow.rs `emit_workflow_event` /
`emit_workflow_event_for`): via `itsm::enqueue_event_for_actor` /
`enqueue_event_for`, aggregate = the instance id (per-instance
`aggregate_sequence` ordering), actor `system:workflow` for
instance events or the human caller for definition administration.
Payloads observed in code are ids/states/codes/counts only; the
`failed` event payload deliberately omits the free-text reason
(`{"instanceId", "definitionId", "definitionVersion", "errorCode",
"status": "failed"}` — the message lives in the audit row).
Kafka topic: `molecule.workflow.events.v1`, keyed by instance id
(Step 14 doc §6; not re-verified in `kafka.rs` here).

Note: migration v17 (Kafka expansion) registers 14 further
`molecule.workflow.*` types — `definition_published`,
`definition_archived`, `definition_validation_failed`,
`version_activated`, `instance_paused`, `instance_resumed`,
`instance_timed_out`, `step_timed_out`, `step_skipped`,
`step_compensated`, `manual_intervention_required`,
`manual_intervention_completed`, `concurrency_limit_reached`,
`dead_lettered` — bringing the registry total to 34 (migrations.rs
test at line 3711 asserts 34). Those 14 are **registry rows only**;
no workflow.rs code path in this inventory emits them, and no
pause/resume/timeout/concurrency-limit behaviour exists in the
engine. Do not treat them as implemented workflow features.

## 7. Run / execution records, states, idempotency, restart recovery

### 7.1 Instance JSON as returned by the API (`instance_json`)

```jsonc
{
  "id": "<wf-inst-<uuid>>",
  "definitionId": "<definition id>",
  "definitionVersion": <int>,
  "status": "<see §7.2>",
  "triggerEventId": "<event id, or manual-<uuid> for RPC starts>",
  "correlationId": "<string|null>",
  "aggregateType": "<string|null>",
  "aggregateId": "<string|null>",
  "currentStep": "<step key|null>",
  "startedBy": "<username or system:workflow>",
  "authorizedBy": "<delegation executor username|null>",
  "createdAt": "<RFC 3339>",
  "updatedAt": "<RFC 3339>",
  "completedAt": "<RFC 3339|null>",
  "state": { /* parsed state_json — see §7.5 */ }
}
```

Instance ids are minted as `wf-inst-<uuid>`; step-row ids as
`wf-step-<uuid>`; timer ids as `wf-timer-<uuid>`.

### 7.2 Instance statuses

Terminal (`is_terminal_status`): `completed`, `failed`,
`cancelled`. Non-terminal values written by the engine: `running`
(on start, and while a step executes), `waiting` (a step is waiting
on a signal/timer/window). No other instance status is written by
workflow.rs. `completed_at` is set only on a terminal transition
(`set_instance_status(..., completed = true)`).

### 7.3 Step statuses and the advance loop (`advance_instance`, workflow.rs:7335; interpreter `advance_instance_interp`, :7242)

Step-row statuses written by the engine: `pending` (inserted),
`running` (locked, with `locked_by = "system:workflow"`,
`lease_expires_at = now + 300s`, `attempt` incremented,
`idempotency_key = "wf-step:<instance_id>:<step_key>:<attempt>"`),
`waiting`, `completed`, `failed`, `state-check` (restart recovery
only). `advance_instance` also treats a row with status `skipped`
as done (`Some(r) if r.status == "completed" || r.status == "skipped"
=> continue`), but **no code path in workflow.rs writes
`skipped`** — it is a dead branch as far as this inventory could
establish (see "Not documented").

Advance loop (guard: max 100 iterations per `advance_instance`
call, else error `"Workflow advance loop exceeded 100 steps …"`):

1. Load instance; return it unchanged if terminal.
2. Load the pinned definition version; parse steps. Empty steps →
   complete the instance.
3. Next step = the first declared step with no `completed` row:
   - `waiting` row → stop, return the instance unchanged.
   - `state-check` row → **error** (validation): the instance
     cannot advance until `workflow.checkStep` resolves it.
   - `failed` row with `attempt < max_attempts` and backoff elapsed
     (`next_attempt_at` passed) → retry it (next attempt number);
     backoff not yet elapsed → return the instance unchanged.
   - `failed` row with attempts exhausted → return the instance
     unchanged (it was already failed by the step that exhausted
     them).
   - no row / `pending` row → run it.
4. Lock the step in its own transaction (status `running` + lease +
   `molecule.workflow.step_started` event with `{"instanceId",
   "definitionId", "definitionVersion", "stepKey", "actionType",
   "attempt", "maxAttempts"}`; instance status → `running`,
   `current_step` = step key).
5. Execute the action in its own transaction (via the existing
   engine operation).
6. Record the outcome in its own transaction:
   - `Completed` → step row `completed` (`locked_by`/`lease`
     cleared, `output_ref` = the outcome detail string),
     `step_completed` event, audit `workflow.step.completed`,
     continue to the next step.
   - `Waiting` → step row `waiting` (`output_ref` = detail),
     instance status `waiting`, `waiting` event; for
     `wait.timer`/`wait.window` an owned `workflow_timers` row is
     inserted **in the same transaction** as the waiting transition;
     return.
   - `Failed`, retryable and attempts remain → step row stays
     `failed` with `next_attempt_at = now + retry_delay_secs(attempt)`
     and `error_code`, `step_failed` **and** `step_retried` events,
     audit `workflow.step.failed`, return (retry happens on a later
     `advance` call, not immediately).
   - `Failed`, non-retryable or attempts exhausted → step row
     `failed` with `error_code`, `step_failed` event, audit, then
     `fail_instance` (compensation + terminal `failed` transition),
     return.
- Retry delay: `retry_delay_secs(attempt) = min(2^(attempt-1), 60)`
  seconds (the exponent uses `min(attempt-1, 6)`; cap 60 s).
  `output_ref` holds the outcome **detail string** (e.g.
  `"notification.send: 2 notification event(s)"`), not a JSON
  document; `input_ref` is never populated by this code.

### 7.4 Signals, timers, windows

- `wait.signal`: `params.signalName` (required, non-empty) is the
  signal name the instance waits for. No timer row is created.
  Resolution is by `workflow.signal` (§8.1): the waiting
  `wait.signal` step whose `signalName` matches completes and the
  instance advances. A signal delivered to a non-waiting instance,
  or with a name no waiting step expects, is refused with
  `VALIDATION_FAILED`.
- `wait.timer`: fire-at is `now + durationSeconds` when
  `durationSeconds > 0`; else the explicit RFC 3339 `fireAt` when
  parseable; else `now` (fires immediately). `durationSeconds <= 0`
  also resolves to `now`. `params_fire_at_timer` never returns
  `None` — the fallback in `advance_instance` is `now_str()`.
- `wait.window`: fire-at is the `notBefore` value when parseable,
  else `now`. Evaluation at step time: if `now < notBefore` →
  `Waiting{kind: "window"}`; if `now > notAfter` → `Failed
  VALIDATION_FAILED "wait.window missed: window closed at … (fail-
  closed, never executed late)"`, non-retryable; otherwise
  `Completed "inside window (<timezone>)"`. `timezone` defaults to
  `"UTC"` and is validated with `itsm::valid_timezone`. Full
  tz-aware window evaluation awaits the chrono-tz decision
  (Step 14 doc OPEN-14-3).
- `workflow.processTimers` (§8.1): fires due timers (`fired = 0`
  and `fire_at <= now`, ordered by `fire_at`, `limit` default 100,
  clamped 1–1000). For each due timer on a non-terminal instance it
  marks the timer `fired = 1`, marks the waiting step (derived from
  `purpose` after the `:`) `completed` with
  `output_ref = "timer fired at <fire_at>"`, emits
  `timer_fired`, and advances the instance. A due timer on a
  terminal instance is just marked fired and skipped. Returns
  `{"fired": [<timer ids>], "firedCount": <n>}`.

### 7.5 Instance state (`state_json`)

Initial state written at start (`start_from_event` for
event/ECA starts; `start_instance` for RPC starts):

```jsonc
{
  "input": { /* event/ECA: {"triggerEventType","entityType","entityId","aggregateId"[,"viaEcaRule":true]};
               RPC: the caller-supplied "input" object (default {}) */ },
  "triggerEvent": { /* full outbox envelope (event/ECA starts); null for RPC starts */ },
  "stepResults": {},
  "delegation": null | {"executor": "<username>", "changeId": "<change id>", "expiresAt": "<RFC 3339>"},
  "uncertainSteps": [],
  "chainDepth": <int>  // event/ECA: causation-chain length; RPC: 0
}
```

- `stepResults` is initialised to `{}` in both start paths and is
  **never written to again** by any code path read here — step
  outcomes are recorded on `workflow_steps.output_ref` and in
  events, not in `state_json.stepResults` (see "Not documented").
- `uncertainSteps` is appended to by restart recovery (§7.6).
- `delegation` is set only from the RPC `workflow.start`
  `delegation` param; event/ECA starts always set it to `Null`
  (there is no delegation-granting method or `delegation_granted`
  event — Step 14 doc OPEN-14-2).
- `authorized_by` (instance column) mirrors the delegation executor
  when a delegation was supplied at RPC start; otherwise `NULL`.

### 7.6 Restart recovery (`restart_recovery`, workflow.rs:8115)

Called from `Engine::open` after migrations and after the engine
instance id is known; a recovery failure aborts startup ("a
half-recovered workflow store must not serve requests").
`restart_recovery(conn, instance_id)` — the `instance_id` argument
is ignored (`let _ = instance_id;`).

- Scans instances with status `running` or `waiting`, ordered by
  `created_at`.
- A step is stale when it is `running` and its lease expired or is
  missing (`lease_expires_at IS NULL OR lease_expires_at < now`).
  Instances with no stale step are untouched.
- Per affected instance, in one transaction (SAVEPOINT
  `wf_recovery`): each stale step → status `state-check`
  (`locked_by`/`lease_expires_at` cleared); the step keys are
  appended to `state_json.uncertainSteps` (deduplicated);
  `molecule.workflow.resumed_after_restart` is emitted with
  `{"instanceId", "definitionId", "definitionVersion",
  "expiredLeases": <n>, "uncertainStepCount": <n>}`; audit row
  `workflow.instance.resumed_after_restart` (actor
  `system:workflow`, result `success`).
- Returns the resumed instance ids. Idempotent: a second run finds
  no stale leases and emits nothing.
- The only way past `state-check` is `workflow.checkStep` (§8.1):
  outcome `completed` (step marked completed, `output_ref =
  "state-check: operator confirmed completed (<note>)"`,
  `step_completed` event with `actionType: "state-check"`, then
  advance), `failed` (step marked `failed` with error code
  `STATE_CHECK_FAILED`, `step_failed` event, then `fail_instance`),
  or `retry` (step reset to `pending`, `attempt = 0`,
  `next_attempt_at`/`error_code` cleared, `step_retried` event,
  then advance). There is **no `skip` outcome** (Step 14 doc
  OPEN-14-5 records the brief/UI mismatch). `workflow.advance`
  refuses while any step is in `state-check`.

### 7.7 Step JSON as returned by the API (`step_json`, `describe`)

```jsonc
{
  "id": "<wf-step-<uuid>>", "instanceId": "<instance id>",
  "stepKey": "<key>", "status": "<see §7.3>",
  "attempt": <int>, "maxAttempts": <int>,
  "nextAttemptAt": "<RFC 3339|null>", "idempotencyKey": "<string|null>",
  "lockedBy": "<string|null>", "leaseExpiresAt": "<RFC 3339|null>",
  "inputRef": null, "outputRef": "<detail string|null>",
  "errorCode": "<code|null>"
}
```

`workflow.describe` returns the instance JSON (§7.1) plus
`"definition"` (the §3.6 definition JSON), `"steps"` (array of the
above, `workflow_steps` order by `rowid`), `"timers"` (array of
`{"id", "fireAt", "purpose", "fired"}` ordered by `fire_at`), and
`"signals"` (array of `{"id", "name", "payload", "consumed",
"createdAt"}`, all signals for the instance, ordered by id —
**not** only unconsumed ones, despite the docstring saying
"unconsumed signals"). Phase 2 W7 adds `"execNodes"` (the §7.3
interpreter nodes, each now carrying `reconciliationVerdict`,
`nextReconcileAt`, `reconciliationRequired`, and `verdicts` — see
§7.8) and `"variables"` / `"inputs"` (W2).

### 7.8 Reconciliation (Phase 2 W7 — Gate 2 §3.4/§4, contract matrix §5/§6, Gate 1 §8 rule 2b)

An `uncertain` exec node (classified by restart recovery, §7.6,
when a relay dispatch reached the adapter and its effect is
unknown) is resolved only by a **reconciliation verdict** — never
by re-execution, never by the engine assuming the effect did or
did not happen. The verdict vocabulary is Gate 2 §3.4's six:
`external_succeeded` / `external_failed` /
`external_in_progress` (adapter-sourced, `evidence_source:
adapter`) and `operator_completed` / `operator_failed` /
`operator_retry` (operator-attested, `evidence_source:
operator`). `source` (the recording operation:
`auto-reconciler` | `workflow.reconcile` |
`workflow.checkStep`) and `evidence_source` are two distinct
fields (NB-2). Each verdict is an append-only row in
`workflow_reconciliation_verdicts` (v25) — a wrong verdict is
corrected by a new verdict, never rewritten — and the node row
keeps only the latest `reconciliation_verdict` +
`next_reconcile_at`.

- **`workflow.reconcile`** (`workflow:manage`, G2-OD-2/G2-OD-5):
  `{sessionId, instanceId, nodePath, verdict, evidenceRef?,
  note?}`. Accepts only `uncertain` exec nodes (`state-check`
  nodes go through `workflow.checkStep`). `external_*` verdicts
  REQUIRE `evidenceRef` (an outcome ref for `external_succeeded`,
  an error code for `external_failed` — "anything less is not
  evidence"; an "unknown operation id" answer records NO verdict,
  R-5). `operator_retry` on a non-idempotent action requires a
  non-empty `note` (4C attestation). One tx (OD-19): verdict row +
  node transition + Relay-slot release + compensation unblock +
  `molecule.workflow.node.reconciled` event + audit. After a
  resolving verdict on a non-terminal instance the instance
  advances; a terminal instance is never reopened.
- **`workflow.resume_compensation`** (`workflow:manage`, OD-12):
  `{sessionId, instanceId}`. Re-invokes W5's `run_compensation`
  (node rows authoritative; `compensation_position` a hint).
  `pending` → `running` then the driver; `running` → the driver
  re-runs (re-entrant). `needs_intervention` (or a `running`
  phase with an uncertain compensation node) →
  `COMPENSATION_BLOCKED_NEEDS_INTERVENTION`. Terminal phases and
  non-`failed` instances → `COMPENSATION_NOT_RESUMABLE`.
- **`workflow.releaseRelaySlot`** (`workflow:manage`, G2-OD-4):
  `{instanceId, stepKey, reason}`. Frees a Relay concurrency slot
  held by an `uncertain` `relay.job.submit` node WITHOUT resolving
  it: the job leaves the active-status set (`status =
  'released'`, `reconciliation_status = 'uncertain'`); the node
  stays `uncertain` and still requires reconciliation. Audited
  with actor + job + reason + the explicit acknowledgement that
  the external operation may still be running. A later resolution
  still records `reconciliation_status = reconciled_*` on the
  released job row (its `status` stays `released`).
- **`workflow.abandon_compensation`** (`workflow:manage`, Gate 1
  I-12; W5 handoff addition): the escape hatch for a stalled
  compensation run. `running`/`pending`/`needs_intervention` →
  `abandoned` (terminal, audited); node rows are left as they are.
- **`workflow.checkStep` exec-node path** (Gate 2 §4.2): an
  `uncertain`/`state-check` exec node for the step key resolves
  via the same verdict machinery (outcome `completed` →
  `operator_completed`, `failed` → `operator_failed`, `retry` →
  `operator_retry`); several matching nodes → refused as
  ambiguous (resolve by node path via `workflow.reconcile`); no
  match → the flat path (§7.6) unchanged.
- **Terminal rules (Gate 1 §8 rule 2b):** on a `failed` instance
  with phase `needs_intervention`, or a `cancelled` instance,
  only `completed`/`failed` verdicts are permitted — `retry` and
  `external_in_progress` are refused, and the instance is never
  advanced. A verdict for a node on an instance whose
  compensation phase is already terminal
  (`completed`/`partial`/`failed`/`abandoned`) is a late
  reconciliation — refused with
  `LATE_RECONCILIATION_REFUSED_TERMINAL`, audited, no verdict row
  written (contract matrix §6 step 7).
- **Unblock (contract matrix §6 steps 4–5):** after a resolution,
  a `failed` instance whose phase is `needs_intervention` (or
  `running` with an uncertain compensation node) moves to
  `pending` — for the operator to resume — once NO unresolved
  node remains (any exec node or flat step `uncertain` /
  `state-check`), in the same tx as the verdict, audited as
  `workflow.compensation.unblocked`. **Deviation (W7):** the
  contract also names a `molecule.workflow.compensation.unblocked`
  event for this transition, but that event type has NO v1 row in
  `event_schemas` (emission is fail-closed) and no W7 migration
  registers it — the audit row is the durable record until a
  future migration registers the event (W8 or W11 to own it).
- **`reconciliation_required` (contract matrix §5 R-7):** a
  DERIVED flag in `describe`, never a stored status — an
  `uncertain` node whose last successful reconciliation query
  (`next_reconcile_at`, else `updated_at`) is more than the 1 h
  backoff cap in the past. `external_in_progress` advances
  `next_reconcile_at` by the fixed 300 s backoff step (Gate 2
  §4.1: 60 s → 5 min → 1 h range; no backoff-counter column
  exists). Resolution releases the Relay slot in the same tx
  (contract matrix §8.4); a retry or an in-progress verdict
  keeps it.
- **B5 step 5:** a compensation step classified `uncertain` /
  `state-check` moves the phase `running` →
  `needs_intervention` (audited) — compensation pauses until the
  node resolves. (Near-unreachable live: only W4 recovery
  classifies uncertain, and it skips failed instances; the guard
  makes the phase machine truthful if a compensation node ever
  becomes uncertain.)

## 8. Delegated execution authorization (fail-closed)

### 8.1 Delegation record

A delegation is `state_json.delegation =
{"executor": "<username>", "changeId": "<change id>",
"expiresAt": "<RFC 3339>"}`. It authorises the execution phase for
**one specific change only**; the workflow acts as that human's
agent for that change only. It is supplied only as the `delegation`
object of an RPC `workflow.start` call (executor/changeId/expiresAt
all required; `expiresAt` must parse as RFC 3339 and not be in the
past). There is no separate delegate/rotate method and no
`delegation_granted` event.

### 8.2 Dispatch-time validation (`validate_delegation`, workflow.rs:2726)

Called at dispatch time by `itsm.change.startPrecheck`,
`itsm.change.completePrecheck`, and `relay.job.submit` (precheck
steps run under the delegation context, re-validated at dispatch).
It returns a `SessionCtx` for the executor (live roles/permissions
read now — a revocation between grant and dispatch is honoured),
with `id = "delegation:<executor>"`, `mfa_verified: true`.
**Fails closed** on every check; each refusal is audited
(`workflow.delegation.refused`, actor `system:workflow`, result
`denied`) and returned as `PERMISSION_DENIED` ("Delegation
refused: …"):

1. No delegation recorded on the instance → refused ("an eligible
   human executor (itsm.change:execute + aaa.apply:request) must
   authorize the execution phase for the change before
   relay.job.submit or a precheck step can run").
2. Delegation `changeId` ≠ the step's target change → refused
   ("a delegation authorizes one specific change only").
3. Delegation expired (`now > expiresAt`, or `expiresAt`
   unparseable) → refused.
4. Executor does not exist → refused.
5. Executor not `active` (suspended/revoked) → refused.
6. Executor no longer holds `itsm.change:execute` → refused.
7. Executor no longer holds `aaa.apply:request` → refused.
8. SoD R2: executor is an approver of the change (from
   `itsm::change_execution_facts`) → refused ("an approver cannot
   execute the change they approved").

A delegation supplied at `workflow.start` is **also** validated at
start time (fail fast): executor must exist, be `active`, and hold
both permissions — otherwise start is refused (`VALIDATION_FAILED`
except the missing-permissions case, which is
`PERMISSION_DENIED`). An absent delegation does **not** fail the
start; it fails closed later, at the first delegated step.
Note the asymmetry: start-time validation does **not** check SoD
R2 or change state — those are dispatch-time only.

### 8.3 Change-state validation for relay (`validate_relay_change_state`, lines 884–940)

Read-only (must never mutate the change). Fails closed, audited as
`workflow.relay.refused` (result `denied`):

- Executable lifecycle state required: `approved` or `scheduled`,
  **or** an emergency retrospective: `change_type == "emergency"`
  and lifecycle `draft` or `pending-approval` and
  `allows_retrospective` true. Otherwise refused with
  `VALIDATION_FAILED` naming the lifecycle and approval states.
- Approval state must still be `approved` (same emergency-
  retrospective exception). Otherwise refused with
  `VALIDATION_FAILED`.

## 9. The 9 seed workflows (migration v16, verbatim)

All version 1, `enabled = 1`, `created_by = 'migration-v16'`,
`created_at = '2026-12-02T00:00:00Z'`. Two of these rows have since
been superseded: migration v22 (issue #15) minted version-2 rows for
`wf-standard-change-execution` and `wf-emergency-change` whose
`submit-relay-job` step carries `"capability": "config.backup"` —
see §12 item 5. The definitions below are the v1 rows as v16
seeded them. Trigger and steps are quoted
exactly as stored (JSON re-serialised here with the same keys and
values; key order preserved from the INSERTs). `steps_json` for
every seed is `{"steps": […], "compensation": […]}`.

### 9.1 `wf-standard-change-execution` — "Standard change execution"

Trigger:

```json
{"eventType": "itsm.change.approved", "condition": null}
```

Steps:

```json
{"steps": [
  {"key": "check-conflicts", "type": "itsm.change.checkConflicts", "params": {}, "maxAttempts": 3},
  {"key": "start-precheck", "type": "itsm.change.startPrecheck", "params": {"checks": [{"name": "reachability", "required": true}, {"name": "backup-present", "required": true}]}, "maxAttempts": 3},
  {"key": "complete-precheck", "type": "itsm.change.completePrecheck", "params": {"resultsFrom": "input.precheckResults"}, "maxAttempts": 3},
  {"key": "submit-relay-job", "type": "relay.job.submit", "params": {}, "maxAttempts": 1}
], "compensation": []}
```

Notes: `complete-precheck` takes its results from
`input.precheckResults` (§4.2). The relay step has empty params —
see Discrepancies (it cannot succeed as seeded: `relay.job.submit`
requires a `capability` param, §10.3; and it is delegation-gated).

### 9.2 `wf-emergency-change` — "Emergency change"

Trigger:

```json
{"eventType": "itsm.change.created", "condition": {"field": "payload.changeType", "op": "==", "value": "emergency"}}
```

Steps:

```json
{"steps": [
  {"key": "notify-requester", "type": "notification.send", "params": {"to": ["payload.requesterId"]}, "maxAttempts": 3},
  {"key": "request-approval", "type": "itsm.change.requestApproval", "params": {"policyFrom": "input.approvalPolicy"}, "maxAttempts": 1},
  {"key": "wait-ecab", "type": "wait.signal", "params": {"signalName": "ecab-decision"}, "maxAttempts": 1},
  {"key": "submit-relay-job", "type": "relay.job.submit", "params": {}, "maxAttempts": 1}
], "compensation": []}
```

Notes: the only seed with a non-null condition. `request-approval`
takes its policy from `input.approvalPolicy`. Same relay-step caveat
as §9.1.

### 9.3 `wf-approval-escalation` — "Approval escalation"

Trigger:

```json
{"eventType": "itsm.change.approval_requested", "condition": null}
```

Steps:

```json
{"steps": [
  {"key": "wait-one-hour", "type": "wait.timer", "params": {"durationSeconds": 3600}, "maxAttempts": 1},
  {"key": "notify-approvers", "type": "notification.send", "params": {"to": ["payload.approvers"]}, "maxAttempts": 3}
], "compensation": []}
```

### 9.4 `wf-scheduled-config-backup` — "Scheduled config backup"

Trigger:

```json
{"eventType": "itsm.change.scheduled", "condition": null}
```

Steps:

```json
{"steps": [
  {"key": "notify-owner", "type": "notification.send", "params": {"to": ["payload.requesterId"]}, "maxAttempts": 3}
], "compensation": []}
```

Notes: despite the name, the seed performs no backup — its only
step is a notification. A manual `workflow.start` of this seed
fails honestly (`VALIDATION_FAILED`, no recipients resolve) unless
the supplied input/trigger carries `payload.requesterId` — Step 14
doc §9 / OPEN-14-1.

### 9.5 `wf-discovery-run-per-relay-group` — "Discovery run per Relay Group"

Trigger:

```json
{"eventType": "itsm.cmdb.reconciliation_completed", "condition": null}
```

Steps:

```json
{"steps": [
  {"key": "render-scan", "type": "automation.render", "params": {"templateRef": "discovery/scan"}, "maxAttempts": 1},
  {"key": "notify-complete", "type": "notification.send", "params": {"to": ["payload.discoverySource"]}, "maxAttempts": 3}
], "compensation": []}
```

Notes: `render-scan` always fails `UNSUPPORTED_CAPABILITY`
(`automation.render` has no renderer; §4). The workflow therefore
cannot complete as seeded; the failure is honest, never silent.

### 9.6 `wf-relay-enrollment-approval` — "Relay enrollment approval"

Trigger:

```json
{"eventType": "molecule.network.server_group_changed", "condition": null}
```

Steps:

```json
{"steps": [
  {"key": "notify-members", "type": "notification.send", "params": {"to": ["payload.members"]}, "maxAttempts": 3},
  {"key": "wait-enrollment-decision", "type": "wait.signal", "params": {"signalName": "enrollment-approved"}, "maxAttempts": 1}
], "compensation": []}
```

### 9.7 `wf-failed-verification-recovery` — "Failed-verification recovery"

Trigger:

```json
{"eventType": "itsm.change.verification_failed", "condition": null}
```

Steps:

```json
{"steps": [
  {"key": "notify-executor", "type": "notification.send", "params": {"to": ["payload.executedBy"]}, "maxAttempts": 3}
], "compensation": [
  {"key": "notify-oncall", "type": "notification.send", "params": {"to": ["payload.executedBy"]}, "maxAttempts": 3},
  {"key": "human-decision", "type": "human.task", "params": {"title": "Decide rollback or re-plan for the failed verification"}, "maxAttempts": 1}
]}
```

Notes: the **only** seed with a non-empty `compensation`. The
compensation's `human.task` step always fails
`UNSUPPORTED_CAPABILITY`, so this compensation always ends
`partial` when it runs (§3.5).

### 9.8 `wf-sla-breach-followup` — "SLA breach follow-up"

Trigger:

```json
{"eventType": "itsm.sla.breached", "condition": null}
```

Steps:

```json
{"steps": [
  {"key": "evaluate-sla", "type": "sla.evaluate", "params": {}, "maxAttempts": 3},
  {"key": "notify-group", "type": "notification.send", "params": {"to": ["payload.assignmentGroup", "payload.managerId"]}, "maxAttempts": 3}
], "compensation": []}
```

Notes: fires on the same `itsm.sla.breached` event as ECA seed rule
2 (`itsm.sla.breach-notify`), so one breach produces two
notifications — one from `system:eca` (`subjectRef: "sla-breach"`)
and one from `system:workflow` (`subjectRef` = trigger event id).
Step 14 doc §7 records this; the Step 5 ECA test was scoped to the
ECA actor for that reason.

### 9.9 `wf-drift-remediation-proposal` — "Drift remediation proposal"

Trigger:

```json
{"eventType": "itsm.cmdb.ci_conflict_detected", "condition": null}
```

Steps:

```json
{"steps": [
  {"key": "notify-owner", "type": "notification.send", "params": {"to": ["payload.ownerId"]}, "maxAttempts": 3}
], "compensation": []}
```

Notes: notification only; it **never auto-applies** a remediation —
there is no apply/remediation action type in the engine. (The
Step 14 doc §7 table misprints this trigger as
`itsm.change.ci_conflict_detected`; the seed says `itsm.cmdb.…` —
see Discrepancies.)

## 10. RPC methods — `workflow.*` (21 methods)

Dispatch in `rust/src/handlers.rs`: 21 names in `is_known_method`
(Step 14 block plus `workflow.catalog.get` Phase 1, `workflow.recover`
Phase 2 W6, and `workflow.reconcile` / `workflow.resume_compensation` /
`workflow.releaseRelaySlot` / `workflow.abandon_compensation` Phase 2 W7). `workflow.start` / `.signal` / `.cancel` / `.describe`
run through the synchronous `WorkflowEngine` trait
(`WorkflowService::new(engine)`); the definition/instance admin
methods are free functions in workflow.rs. Every method requires a
session (`engine.require_session(params, <method>, <permission>)`) — except `workflow.recover`, which also accepts the per-launch maintenance token (no session; see its row);
each method's permission is listed below. Response shapes are the
§3.6 definition JSON, the §7.1 instance JSON, or a JSON array of
those, unless stated otherwise. Errors are `ApiError`s with codes
`VALIDATION_FAILED` / `PERMISSION_DENIED` /
`UNSUPPORTED_CAPABILITY` / `CONFLICT` / `UNKNOWN` (see
`error_code_name`); the Step 14 doc §11 notes save-time NEVER-list
refusals are `PERMISSION_DENIED`, not `UNSUPPORTED_CAPABILITY`.

| # | Method | Permission | Request params (all params objects also carry the session, e.g. `sessionId`) | Response |
|---|---|---|---|---|
| 1 | `workflow.definition.create` | `workflow:manage` | `id?` (1–128 chars; default `wf-def-<uuid>`), `name` (required, 1–256), `trigger` (object `{eventType, condition?}`, default `{}`), `steps` (array or `{steps, compensation}`, default `{"steps":[]}`), `enabled?` (bool, default `true`); canonical envelope fields `format` (`"molecule-flow/1"`), `schemaVersion`, `catalogueVersion`, `description`, `inputs`, `variables`, `outputs` (§14) | Definition JSON (§3.6), version 1. Refuses if the id already exists ("use workflow.definition.update for a new version"). Emits `definition_created`; audit `workflow.definition.create`. |
| 2 | `workflow.definition.update` | `workflow:manage` | `id` (required), `expectedVersion` (required positive integer — the current/latest version reviewed; missing/invalid refused, mismatch → `CONFLICT`, checked inside the mint transaction), `name?`, `trigger?`, `steps?`, `enabled?` (each defaults to the current latest version's value); `keyRenames?` (`{oldKey: newKey}` — renames step keys and rewrites `{{steps.<old>.output}}` references, §14); canonical envelope fields as for create | Definition JSON, **new version** (`current.version + 1`). Old version rows are never mutated. Emits `definition_updated`; audit notes the new version. |
| 3 | `workflow.catalog.get` | `workflow:read` | (none) | The versioned Rust-owned workflow catalogue (§14): `format`, `catalogueVersion`, `actions`, `neverList`, `controlSteps`, `triggerTypes`, `expressionOperators`, `relayCapabilities`, `notes`. |
| 3 | `workflow.definition.list` | `workflow:read` | `enabled?` (bool filter) | Array of definition JSON, latest version per id, ordered by `id`. |
| 4 | `workflow.definition.get` | `workflow:read` | `id` (required), `version?` (positive int; absent = latest, present-but-invalid refused — never served as latest) | Definition JSON + `"versions"` array (all versions ascending: `version`, `enabled`, `createdBy`, `createdAt`). |
| 5 | `workflow.definition.enable` | `workflow:manage` | `id`, `expectedVersion` (both required; `expectedVersion` = reviewed version, mismatch → `CONFLICT`) | Definition JSON (latest version, now enabled). Updates only the latest version's `enabled` flag. Emits `molecule.workflow.enabled`. |
| 6 | `workflow.definition.disable` | `workflow:manage` | `id`, `expectedVersion` (both required; `expectedVersion` = reviewed version, mismatch → `CONFLICT`) | As enable, with `enabled=false`; emits `molecule.workflow.disabled`. A disabled definition never starts. |
| 7 | `workflow.start` | `workflow:manage` | `definitionId` (required), `triggerEventId?` (default `manual-<uuid>`), `input?` (object, default `{}`), `delegation?` (`{executor, changeId, expiresAt}`, §8.1), `correlationId?`, `aggregateType?`, `aggregateId?`, `chainDepth?` (refused if > 5) | Instance JSON (§7.1), after synchronously advancing the instance (steps run until wait/fail/complete). On re-start with the same `(definitionId, triggerEventId)` returns the existing instance with `"duplicate": true` and emits `trigger_skipped_duplicate` (event type `"manual"` in that payload). Refuses when the definition is disabled. |
| 8 | `workflow.signal` | `workflow:signal` | `instanceId` (required), `name` (required, non-empty), `payload?` (object, default `{}`) | Instance JSON after advancing. Refuses terminal instances and non-`waiting` instances; requires a waiting `wait.signal` step with matching `signalName`. Inserts a `workflow_signals` row (`consumed=1`), marks the step `completed` (`output_ref = "signal '<name>' received"`), emits `signal_received`, audit `workflow.signal.received`, all in one transaction with the step completion. |
| 9 | `workflow.cancel` | `workflow:manage` | `instanceId` (required), `reason` (required, 1–500 chars) | Instance JSON (`status: "cancelled"`, `completedAt` set). Refuses terminal instances. Emits `cancelled`; audit `workflow.instance.cancelled` with the reason. No compensation runs on cancel. |
| 10 | `workflow.describe` | `workflow:read` | `instanceId` | Instance JSON + `definition` + `steps` + `timers` + `signals` (§7.7). |
| 11 | `workflow.getInstance` | `workflow:read` | `instanceId` | Instance JSON only. |
| 12 | `workflow.listInstances` | `workflow:read` | `definitionId?`, `status?` (filters), `limit?` (default 50, clamp 1–200), `offset?` (default 0, ≥ 0) | Array of instance JSON, `created_at DESC`. |
| 13 | `workflow.advance` | `workflow:manage` | `instanceId` | Instance JSON after `advance_instance`. Refuses (validation error) while a step is in `state-check`. Audit `workflow.advance`. |
| 14 | `workflow.processTimers` | `workflow:manage` | `limit?` (default 100, clamp 1–1000) | `{"fired": [<timer ids>], "firedCount": <n>}` (§7.4). Audit `workflow.processTimers` with the count. |
| 15 | `workflow.checkStep` | `workflow:manage` | `instanceId`, `stepKey`, `outcome` (`completed` \| `failed` \| `retry` — only these three), `note?` (≤ 500 chars) | Instance JSON after resolving the check (and advancing, except the `failed` outcome, which fails the instance and returns it). Refuses terminal instances and steps not in `state-check`. Audit `workflow.step.check`. |
| 16 | `workflow.recover` | `workflow:recover` (Admin on-demand path) — or the per-launch maintenance token (no session; actor `system:maintenance`) | `maintenanceToken?` (64-hex; when present it must match the token held by the engine, else `PERMISSION_DENIED` — the token is checked first and never falls through to a session) | `{"recovered": <bool>, "recoveredCount": <n>, "actor": <"system:maintenance" \| admin user id>}` — the W4 restart-recovery pass (per-instance savepoints, live-owned instances skipped, limbo → failed with phase `pending`, no compensation run, `needs_intervention` left fenced). Idempotent: a second pass is a no-op. Audit `workflow.recover` (pass-level row, actor = caller). |
| 17 | `workflow.reconcile` | `workflow:manage` | `instanceId`, `stepKey`/node path, verdict fields (Gate 2 §3.4) | Instance JSON after recording the reconciliation verdict (§7.8). |
| 18 | `workflow.resume_compensation` | `workflow:manage` | `instanceId` | Instance JSON; resumes a compensation phase waiting on resolution (B5). |
| 19 | `workflow.releaseRelaySlot` | `workflow:manage` | relay job / slot identifiers (G2-OD-4) | Releases a Relay slot held while a node was `uncertain`. |
| 20 | `workflow.abandon_compensation` | `workflow:manage` | `instanceId`, reason | Instance JSON; operator abandonment of a compensation phase (audited). |

Additional notes:

- `health.list` gains a `workflow-engine` entry
  (`workflow::health_entry`, workflow.rs:10791):
  `{"service": "workflow-engine", "state": "running", "detail":
  "Workflow engine (Step 14): <total> instances (<running> running,
  <waiting> waiting). Consumer 'workflow' delivers triggers from the
  outbox; Kafka mirrors workflow events outward and is never on the
  critical path.", "lastCheckedAt": "<now>"}`. `state` is hardcoded
  `"running"` when the store is readable; counts come from live
  queries (a query failure counts as 0, not an error).
- The Step 14 doc §3 table lists the same 15 methods and
  permissions; the count 343 → 358 total JSON-RPC methods was
  measured in handlers.rs at that time (see Discrepancies for the
  stale parts of that doc, not the method list).
- `workflow.start`'s duplicate path emits
  `trigger_skipped_duplicate` with `triggerEventType: "manual"` even
  when the original start was event-triggered (the duplicate branch
  in `start_instance` hardcodes `"manual"`); the event-triggered
  duplicate path in `start_from_event` uses the real trigger event
  type.

## 11. Outbox consumer `"workflow"` and ECA `workflow.start`

### 11.1 The consumer

- `events.rs`: `CONSUMER_WORKFLOW = "workflow"` is in
  `consumers_for` unconditionally (alongside `eca`,
  `local-sweep`, `search-indexer`, `intel`, plus `kafka` only when
  configured). Every outbox event gets an `event_deliveries` row
  per consumer (`ensure_deliveries`, `INSERT OR IGNORE`, status
  `pending`).
- `process_delivery` dispatches consumer `"workflow"` to
  `workflow::apply_event(engine, row)`; `Ok(())` → delivery `Ok`,
  `Err` → `Retryable` (dispatcher backoff: exponential with jitter,
  60 s cap — `backoff_delay_secs`).
- `apply_event` (workflow.rs lines 2316–2379):
  1. Loads **enabled latest-version** definitions only
     (`enabled = 1 AND version = (SELECT MAX(version) …)`), and
     keeps those whose `trigger_json.eventType` equals the
     delivered event's type.
  2. Per matching definition: `guard_chain` (§11.2); a refusal is
     audited as `workflow.trigger.skipped` (actor
     `system:workflow`, result `denied`) and the definition is
     skipped — the delivery itself still succeeds (no retry).
  3. `start_from_event` with `started_by = "system:workflow"` and
     input `{"triggerEventType", "entityType", "entityId",
     "aggregateId"}` (from the outbox row). A condition mismatch
     is a skip, audited the same way — not a failure.
  4. On success, `advance_instance` runs **synchronously**: the
     consumer runs the workflow's steps (each in its own
     transaction) rather than leaving a runnable instance behind. A
     step that waits or fails stops the advance honestly; the
     instance stays visible with its recorded state.
  5. Returns `Ok` for every non-infrastructure outcome — a refused
     start (depth, loop guard, disabled definition) is a deliberate
     decline, not a delivery failure, so it must not retry and spam.
     Only a DB failure is `Err`.
- Per-aggregate ordering comes from the single-threaded sweep
  (creation order); a gap pauses delivery per the existing consumer
  contract (workflow.rs `apply_event` doc comment).

### 11.2 Chain guard (`guard_chain`, workflow.rs:8416)

- `events::causation_chain(conn, trigger_event_id)` returns the
  event itself, then each `causation_id` hop, oldest last, bounded
  at 20 hops. `MAX_CHAIN_DEPTH = 5` (`events.rs` line 64).
- Depth check: `chain.len() > 5` → refuse with
  `"max-chain-depth: causation chain has depth <n> (max 5); the
  workflow does not fire on this event"`.
- Loop guard: refuse when this definition already has an instance
  whose `trigger_event_id` is in the **ancestors** of the triggering
  event's causation chain (`chain[1..]`) — i.e. an event the
  definition's own earlier instance caused. The trigger event
  itself is deliberately **excluded**: a redelivery of the exact
  same trigger event is not a loop, it is an idempotent duplicate
  handled by `start_from_event`. (Defect found and fixed during
  Step 14 verification: the guard used to include the trigger event,
  so a redelivery was swallowed as a loop-guard skip and
  `trigger_skipped_duplicate` was never emitted.)
- Refusal reason is returned as a string to the caller, which
  records it (audit `workflow.trigger.skipped` / ECA rule run) and
  never retries it.

### 11.3 Idempotent start from an event (`start_from_event`, workflow.rs:8469)

Shared by the outbox consumer and ECA `workflow.start`. Returns
`(instance_id, duplicate: bool)`.

- Re-evaluates the definition's trigger `condition` against the
  full outbox envelope (`events::outbox_envelope`) via
  `events::eval_condition`; a mismatch returns a validation error
  ("Workflow trigger condition did not match the delivered event"),
  treated as a skip by the caller.
- Idempotency first: an explicit lookup for an existing instance
  with the same `(definition_id, trigger_event_id)`; if found, it
  emits `molecule.workflow.trigger_skipped_duplicate` in a
  transaction and returns `(existing_id, true)`. The
  `UNIQUE (definition_id, trigger_event_id)` constraint is the
  backstop.
- Otherwise inserts the instance (`status: 'running'`,
  `started_by` as passed, `authorized_by: NULL`) and emits
  `trigger_matched` then `started` in the same transaction, plus
  audit `workflow.instance.started`.
- State written: `input` as passed by the caller, `triggerEvent`
  = the full outbox envelope, `stepResults: {}`, `delegation:
  null`, `uncertainSteps: []`, `chainDepth` = causation-chain
  length. `correlation_id` / `aggregate_type` / `aggregate_id`
  copied from the outbox row.

### 11.4 ECA `workflow.start`

- Rule-save time (`events::validate_actions`, lines 2139–2153):
  an ECA action `{"type": "workflow.start", "definitionId": "<id>"}`
  is valid only with a non-empty `definitionId`. ECA supports only
  three action types in this phase: `sla.evaluate`,
  `notification.send`, `workflow.start` — anything else is refused
  at rule-save time.
- Fire time (`events::execute_action` → `workflow::start_from_eca`,
  workflow.rs lines 2381–2445):
  - Empty `definitionId` → `(false, "workflow.start refused:
    action needs a 'definitionId'")`.
  - Definition does not exist → `(false, "workflow.start refused:
    workflow definition '<id>' does not exist")`.
  - Definition disabled → `(false, "workflow.start refused:
    workflow definition '<id>' is disabled")`.
  - `guard_chain` refusal → `(false, "workflow.start refused:
    <reason>")`.
  - Otherwise `start_from_event` with input
    `{"triggerEventType", "entityType", "entityId", "aggregateId",
    "viaEcaRule": true}` and `started_by = "system:workflow"`;
    duplicate → `(true, "workflow.start: duplicate trigger,
    existing instance <id>")`; new → advances synchronously and
    returns `(true, "workflow.start: instance <id> started")`;
    a condition mismatch / other start error → `(false,
    "workflow.start failed: <message>")`.
  - The `(ok, detail)` pair is recorded in the ECA rule run
    (`eca_rule_runs`); an unknown/disabled definition is refused
    with a clear error, **never silently skipped**. Note the
    asymmetry with the outbox consumer: ECA `workflow.start` starts
    the definition named in the action regardless of that
    definition's own trigger (the definition's trigger condition is
    still evaluated inside `start_from_event`, but its `eventType`
    is not required to match the ECA event — the ECA rule's own
    trigger already matched).
- ECA's own loop guard also applies: `run_eca_rules` refuses to
  fire a rule whose chain is deeper than 5, and skips a rule whose
  id already appears in the event's causation chain.

### 11.5 The outbox envelope the trigger condition sees

`events::outbox_envelope(row, instance_id)` builds (from
`OutboxRow`: `event_id, event_type, event_version, occurred_at,
producer, source, workspace, schema_id, entity_type, entity_id,
aggregate_id, actor_json, correlation_id, causation_id,
aggregate_sequence, payload_json, status, attempts, dispatched_at,
last_error`, plus v17 `trace_id, idempotency_key,
data_classification`):

```jsonc
{
  "event_id": "…", "event_type": "…", "event_version": 1,
  "occurred_at": "<RFC 3339 UTC>", "producer": "…", "source": "…",
  "workspace": "…",
  "entity": {"type": "…", "id": "…", "aggregate_id": "…"},
  "actor": { /* parsed actor_json */ },
  "correlation_id": "…|null", "causation_id": "…|null",
  "aggregate_sequence": <int>,
  "payload": { /* parsed payload_json */ },
  "trace_id": "…|null", "idempotency_key": "…|null",
  "data_classification": "…|null",
  "metadata": {"schema_id": "…", "instance_id": "…", "api_version": "1"},
  "status": "…", "attempts": <int>, "dispatched_at": "…|null",
  "last_error": "…|null"
}
```

This is the object condition fields (`payload.*`, `event_type`,
`entity.*`, `actor.*`, …) resolve against.

## 12. Relay interaction (Step 16 update to the Step 14 design)

The Step 14 design said `relay.job.submit` validates and then
refuses with `RELAY_NOT_IMPLEMENTED` and no simulated Relay exists
in production. That paragraph is superseded in code (workflow.rs
module docs, "Step 16 supersedes the paragraph above", and the
`relay.job.submit` arm, lines ~1400–1480):

- `relay.job.submit` now submits a **real** job via
  `relay::submit_for_workflow(engine, instance, change_id, params,
  exec_ctx)` after the same delegation + change-state validation.
  The submit is synchronous: the job runs to completion inside the
  call and the step completes with the job's final status.
- `submit_for_workflow` (`relay.rs` lines 3691+):
  - `params.capability` is **required** and must be non-empty
    (error otherwise: `"relay.job.submit step needs a capability
    in the step params (inventory.collect, config.fetch, or
    config.backup)"`). Targets: `params.ciId` (single) and/or
    `params.targetCiIds` (array); if neither is given, targets are
    derived from the change's steps (`itsm_change_steps.ci_id`,
    distinct, non-empty). No target → `VALIDATION_FAILED`.
    Optional passthrough: `groupId`, `stepRef`, `idempotencyKey`,
    `expiresAt`. `endpoint_id` is always `None`, `plan_ref` and
    `precheck` are always `None` in this path.
  - The job is submitted with `change_id` and
    `workflow_instance_id` set, so the Relay can link the result
    back to the instance.
- Step outcome mapping: finished-row status `"closed"` with no
  failure code → `Completed` ("relay.job.submit: job <id> completed
  for change <change_id>"). Otherwise `Failed` with the job's
  failure code (or `JOB_CANCELLED` / `JOB_FAILED` fallback);
  retryable only for `NETMIKO_TIMEOUT`, `WORKER_ERROR`,
  `ACK_TIMEOUT`, `WORKER_DIED`. Note the code comment: the finished
  row's status is `"closed"` for **both** outcomes (finish_job
  always closes) — success is "closed" with no failure code, not
  `"completed"`.
- The job result is **also** delivered as a `relay-job-result`
  signal to a waiting workflow instance (`relay.rs`
  `signal_workflow_instance`, called from `finish_job`) — never as
  a trigger hop. `JOB_RESULT_SIGNAL = "relay-job-result"`.
  `signal_workflow_instance` only acts when the instance status is
  `waiting` and the pinned definition has a `wait.signal` step with
  `signalName == "relay-job-result"`; it inserts a
  `workflow_signals` row (`consumed = 0`) with payload
  `{"jobId", "status", "failureKind", "failureCode", "capability",
  "ciId"}` and emits `molecule.workflow.signal_received` with ids
  only (`{"instanceId", "signalName": "relay-job-result"}` — the
  outcome lives in the signal row's `payload_json`). See
  "Not documented" for what this function does **not** do to the
  waiting step row.
- The simulated relay module is deleted; no simulated success exists
  anywhere, in production or in tests (workflow.rs module docs).

## 13. Audit actions emitted by the workflow engine

(Actor is `system:workflow` unless noted; all are hash-chained
audit rows via `Engine::audit` or the local `audit_row` helper.)

| Audit action | When |
|---|---|
| `workflow.never-list.denied` | NEVER-list refusal at dispatch (§5.3), result `denied`. |
| `workflow.delegation.refused` | Any delegation validation failure (§8.2), result `denied`. |
| `workflow.relay.refused` | Change-state validation failure for `relay.job.submit` (§8.3), result `denied`. |
| `workflow.trigger.skipped` | Outbox consumer skips a definition (guard refusal or condition mismatch), result `denied`. |
| `workflow.instance.started` | Instance started (actor = the starter: human username or `system:workflow`). |
| `workflow.instance.failed` | Instance failed (result `failed`, reason `"<errorCode>: <reason>"`). |
| `workflow.instance.completed` | Instance completed (result `success`). |
| `workflow.instance.cancelled` | `workflow.cancel` (actor = human caller, reason = the cancel reason). |
| `workflow.instance.resumed_after_restart` | Restart recovery (§7.6), result `success`. |
| `workflow.step.completed` | A step completed (result `success`). |
| `workflow.step.failed` | A step failed (result `failed`, reason includes step key, attempt, error code, message). |
| `workflow.step.check` | `workflow.checkStep` decision (result `success`, or `failed` for the `failed` outcome). |
| `workflow.compensation` | Compensation finished (result `success` if `completed`, `failed` if `partial`). |
| `workflow.definition.create` / `.update` | Definition admin (actor = human caller). |
| `workflow.definition.enable` / `.disable` | Via `set_definition_enabled` the audit action is the method name (`workflow.definition.enable` / `workflow.definition.disable`). |
| `workflow.signal.received` | `workflow.signal` (actor = human caller). |
| `workflow.advance` | `workflow.advance` (actor = human caller). |
| `workflow.processTimers` | `workflow.processTimers` (actor = human caller, reason = fired count). |

## 14. Automation Studio Phase 1 — Rust-owned catalogue, canonical definitions, secret safety (issue #26, migration v24)

Phase 1 implements the approved decision record §9 only: the
definition format, the Rust-owned catalogue, definition validation,
the secret-safety foundation, and the minimal renderer client. No
interpreter, no loops/parallel/containers, no approvals/human.task,
no simulation, no publishing gates, no graph editor, no webhooks, no
new actions, no rollback action, no Temporal, no new crates, no
background processing subsystem.

### 14.1 Canonical definition format (`molecule-flow/1`)

Combined definition fields: `format`, `schemaVersion`, `name`,
`description`, `trigger`, `inputs`, `variables`, `steps`,
`outputs`, `compensation`, `catalogueVersion`, `authoredBy`,
`createdAt`. Storage is the existing `trigger_json`/`steps_json`
model plus the `schema_version` column (§3.1): `name`, `authoredBy`
(`created_by`) and `createdAt` (`created_at`) live on the row; the
rest lives in the `steps_json` envelope. A save is canonical when
the incoming steps object carries `format: "molecule-flow/1"` or
the RPC params carry a top-level `format`; otherwise it is legacy.
Top-level RPC fields (`description`, `inputs`, `variables`,
`outputs`, `catalogueVersion`) fill envelope fields the steps
object does not already carry; steps-object fields win. Legacy
saves keep the old `{steps, compensation}` shape (`schemaVersion`
0) and are never force-migrated. Canonical saves store the envelope
verbatim as validated (not normalised through `StepDef`), so a
canonical row round-trips exactly what was authored.

### 14.2 Step keys

Strict `^[A-Za-z][A-Za-z0-9_]{0,63}$` for NEW (canonical)
definitions and keys. Existing keys — including the 9 seeds'
kebab-case keys — are grandfathered: legacy saves and
dispatch-time validation of historical definitions use the old
1–128-character rule and never rewrite a key. A legacy definition
can only become canonical by renaming its keys to the strict form
(first via `keyRenames`, §14.5, or by authoring new steps).

### 14.3 Rust-owned catalogue (`workflow_catalogue`, `workflow.catalog.get`)

The catalogue is versioned data seeded in SQLite (migration v24),
not a Rust constant: table `workflow_catalogue (version INTEGER
PRIMARY KEY, catalogue_json TEXT NOT NULL, created_at TEXT NOT
NULL)`, seeded deterministically with catalogue v1 (`created_at`
fixed `2026-12-04T00:00:00Z`). `workflow.catalog.get`
(`workflow:read`, `get_catalog`) returns the latest row verbatim.
Catalogue v1 contents:

- `format: "molecule-catalogue/1"`, `catalogueVersion: 1`.
- `actions`: the 13 engine `SUPPORTED_ACTION_TYPES`, each with
  `version` / `versions: ["1.0.0"]`, `displayName`, `category`,
  `description`, `inputSchema`, `outputSchema`,
  `requiredPermissions` (the workflow identity's permissions, or
  `[]` where authority comes from a human delegation),
  `requiresDelegation`, `supported`, `supportNote`, `simulation`
  (`supported: false` for every action in v1 — simulation arrives
  in Phase 4). `automation.render` and `human.task` are
  `supported: false` with honest notes; they fail with
  `UNSUPPORTED_CAPABILITY` at dispatch. `relay.job.submit` runs for
  real (its `inputSchema` requires `capability`, one of the 4
  read-only Relay capabilities).
- `neverList`: the 13 engine `NEVER_ACTION_TYPES` with a reason
  each.
- `controlSteps`: `wait.signal`, `wait.timer`, `wait.window`.
- `triggerTypes`: `event` / `manual` supported; `schedule`
  unsupported (Phase 6); `webhook` unsupported (deferred from v1).
- `expressionOperators`: the 9 operators `eval_condition` actually
  supports (`==`, `!=`, `contains`, `in`, `exists`, `>`, `>=`, `<`,
  `<=`).
- `relayCapabilities`: `inventory.collect`, `config.fetch`,
  `config.backup`, `precheck.run`.
- `notes`: Phase 1 caveats (renderer must consume, never
  duplicate; step outputs not yet persisted as structured data;
  `automation.render`/`human.task` unsupported; no simulation in
  v1).

Action versions are pinned per step (`actionVersion`, §3.4) and
checked against the catalogue at save time
(`validate_action_versions`): an unknown pinned version is refused,
and a canonical step without a pin is refused. An unknown
`catalogueVersion` on a canonical save is refused. The catalogue
and the engine's `SUPPORTED_ACTION_TYPES` / `NEVER_ACTION_TYPES`
are cross-checked by tests (catalogue vs engine lists must match
exactly) so a future drift is caught, not silently served.

### 14.4 Definition validation in Rust

`validate_steps(steps_json, strict_keys)` — `strict_keys` is true
only for canonical saves; dispatch-time validation
(`parse_steps_json`) and legacy saves pass false. Enforced:
structure (steps/compensation arrays), format + schema version
(canonical envelope required when strict), required fields,
step keys (§14.2), catalogue references (action type must be
supported; pin checked in `validate_action_versions`),
parameter structure (params must be an object; `relay.job.submit`
must name a supported capability), secret safety (§14.6),
reference compatibility (`{{steps.<key>.output}}` /
`{{steps.<key>.item}}` must name an existing step key), definition
size limits (≤ 256 KiB serialized; ≤ 500 steps + compensation),
safe errors (field path named, suspected values never echoed).
`definition_json` (§3.6) renders the stored envelope for canonical
rows.

### 14.5 Reference rewriting (`keyRenames`)

`workflow.definition.update` accepts optional `keyRenames`
(`{oldKey: newKey}`): step keys in `steps`/`compensation` are
renamed and every `{{steps.<old>.output}}` / `{{steps.<old>.item}}`
reference is rewritten through the single chokepoint
`rewrite_step_references` (pure function, D-2) before validation.
A rename naming a key that does not exist is refused; a rename
that would duplicate a key is refused by the uniqueness check.
`keyRenames` on create is refused (a new definition has no existing
keys to rename).

### 14.6 Secret safety foundation (`rust/src/secret_scan.rs`)

Values-inclusive scanning (keys AND values, nested JSON
objects/arrays recursively) in `scan_json` / `value_looks_secret`:
PEM private-key block, JWT (`eyJ` + 3 base64url segments), AWS
access key (`AKIA` + 16 alphanumerics), credential assignment
(keyword `[=:]` value ≥ 8 chars — a value containing `:` is a
namespaced identifier like `secret:reference:read`, not an
assignment), long opaque token (≥ 40 chars, no whitespace, mixed
case + digit — the mixed-case requirement is what keeps instance
ids, UUIDs and hex hashes out). The scan reuses the outbox key
rule (`events::is_secret_key`, now `pub(crate)`). Applied at:
step params (save + dispatch time), envelope fields
(`inputs`/`variables`/`outputs`/`description`), and the audit
boundary (below). Innocent values pass by design: hostnames, UUIDs,
hex hashes, "token expired" prose, "password reset requested",
namespaced action-type names.

Sanctioned reference form: exactly `{"$secretRef": "<name>"}` (name
1–128 chars, `[A-Za-z0-9_.-]`) under an innocent key. It passes
validation but dispatch refuses it fail-closed until resolution
exists (Phase 2+). A secret-named key holding a reference is still
refused (the key name itself declares the field holds a secret).

BLOCKER-2 — fail-closed validation inside `Engine::audit`
(`engine.rs`) and the two `audit_row` helpers (`workflow.rs`,
`relay.rs` — the second and third audit write paths, which must
not bypass the boundary): `validate_audit_content` checks reason
(≤ 4096 chars), actor/action/resource/result (≤ 1024 chars each),
keys and values, before persistence. Unsafe content is REJECTED
(never redacted — hash-chained rows cannot be rewritten). Callers
that ignore the `Result` (`let _ = engine.audit(...)`, 177 sites)
silently drop the row; the secret is still never persisted, which
is the security property. Existing hash-chain records are
untouched; no other AAA/RBAC/audit behaviour changed. Known
limitation: a base64-encoded hash in an audit field would match
the long-token rule (the engine stores hashes as hex, so this is a
defensible fail-closed trade-off).

### 14.7 Minimal renderer client

Plumbing for `workflow.catalog.get` through `src/shared/ipc.ts`
(`MoleculeMethod`, `MoleculeApi`, `WorkflowCatalog` types),
`src/preload/preload.ts`, `src/renderer/lib/webBridge.ts`
(`METHOD_MAP`), `src/renderer/lib/api.ts` (`RendererApi`,
`buildApi`). The Workflows page fetches the catalogue on load and
drives the action-type picker, NEVER refusal, labels and capability
notes from it; the Workflow Instances page fetches it for labels
and notes. `src/renderer/lib/step14.ts` no longer duplicates the
action/NEVER lists (removed in Phase 1 after the catalogue fetch
was verified): the helpers take an optional catalogue and fall back
to the engine's fail-closed rules (NEVER: `aaa.*` / secret-named)
and the raw type string (labels). When the catalogue has not
loaded, the action-type picker falls back to free text and the
engine remains authoritative at save time. The renderer never
authorizes or validates execution. No graph editor.


## 15. Automation Studio Phase 2 — interpreter, limits, Gate 1–4 traceability (issue #26, W1–W10; W11 refresh)

Phase 2 is implemented in `rust/src/workflow.rs` (interpreter, limits,
recovery, reconciliation) on schema v25–v28. W12 (Gate 5 verification)
is still to run; nothing below claims Gate 5 has passed.

| Work item | What landed | Implementing code |
|---|---|---|
| W1 migration v25 | 7 tables, catalogue v2, `workflow:recover` grant, 5 event types | `MIGRATION_V25_SQL` (migrations.rs) |
| W2 interpreter | `control.condition/loop/parallel/set_variable`, waits; `control.wait_approval` refused at validation (OD-10) | `advance_instance_interp` (workflow.rs:7242), `advance_instance` (:7335) |
| W3 retries/idempotency | `maxAttempts` default 3 max 10, same `logical_operation_id`, non-idempotent dispatch refusal | workflow.rs retry/dispatch paths; `relay_jobs.logical_operation_id` (v25) |
| W4 resume/leases | checkpoint resume, one tx per transition, owner-token + `owner_generation` fencing | workflow.rs advance/recovery paths |
| W5 compensation | failed-first ordering, `compensation_phase`, waiting compensation refused | workflow.rs compensation paths |
| W6 maintenance | 60 s tick → `workflow.recover`, per-launch fd-3 token, actor `system:maintenance`, classify/quarantine only | `read_maintenance_token` (main.rs:75), `workflow::recover` |
| W7 RPCs | `workflow.recover/reconcile/resume_compensation/releaseRelaySlot/abandon_compensation` (21 workflow methods total) | handlers.rs dispatch; workflow.rs |
| W8 events | `node.uncertain`, `node.reconciled`, `compensation.started/.completed/.unblocked`, `recovered` (registry 430) | migrations v25/v26; workflow.rs emission |
| W9 expressions | catalogue v3, 18 operators, shared conformance fixture; `matches`/`changed` deferred v1.1 | `workflow_eval_condition` (workflow.rs:5277), `events::eval_condition` (events.rs:2093) |
| W10 limits | 5,000 executed-steps cap (`EXECUTED_STEP_LIMIT_EXCEEDED`, compensation exempt from the check), OD-13 payload caps (input 64 KiB, delegation 16 KiB, envelope 64 KiB inline + archive, variable 4 KiB / total 64 KiB), output detail 4,000 chars truncate-then-secret-scan (`OUTPUT_REJECTED`) | workflow.rs limit checks; `executed_steps` column (v25) |

**Gate traceability.** Gate 1 (state/recovery): node rows + leases +
recovery in workflow.rs (`restart_recovery`, maintenance tick above);
the Gate 1 doc D name `maintenance_recovery` was **not** implemented —
the shipped events are `molecule.workflow.recovered` (maintenance /
on-demand) and `molecule.workflow.resumed_after_restart` (startup).
Gate 2 (idempotency/reconciliation): `logical_operation_id`, verdicts
table, `workflow.reconcile`/`checkStep` resolution. Gate 3 (parallel):
interleaved branches, 8-branch cap, `failFast` default true, waiting
branches exempt from the advance guard (G3-OD-3). Gate 4
(secrets/expressions): `$secretRef` refused in branch conditions/loop
items, dispatch-time resolution only for bound consumers, conformance
fixture over the shared operators (W9).

**Honest gaps (recorded, not fixed in W11).** (1) The OD-13 derived
snapshot was never adopted: `snapshot_hash` is unwritten and
`state_json` is the legacy start-state record, so the 128 KiB snapshot
assert is **deferred** (W10) — growth is bounded by the payload caps.
(2) The W7 unregistered defect stands: a crash between the leaf-lock tx
and the outcome tx can leave a `running` compensation node with an
expired lease on a `failed` instance, with no operator resolution path.
(3) `state_json.triggerEvent` holds the full envelope unbounded (the
archive rule bounds only the inputs row). (4) Pre-W10 instances have
`executed_steps = 0` (no backfill; the cap counts from deployment).
(5) Gate 1 formal approval (#28) remains the owner's separate action;
implementation proceeded under the three-reviewer agreement.

## Discrepancies

Code (HEAD `3675af7`) vs existing docs. "Doc" below means
`docs/itsm/MOLECULE_ITSM_STEP14_WORKFLOW.md` unless stated otherwise.

1. **Relay: Step 14 doc §§5, 7, 9, 13 are stale (superseded by
   Step 16).** The doc says `relay.job.submit` validates then
   REFUSES with `RELAY_NOT_IMPLEMENTED` (job status
   `"simulator-refused"`), that "there is no real Relay in Step 14",
   and that the simulated Relay lives only under `#[cfg(test)]`.
   The code at HEAD does the opposite: workflow.rs's own module
   docs carry an explicit "Step 16 supersedes the paragraph above"
   note, `execute_step_action` calls the real
   `relay::submit_for_workflow` synchronously, and the simulated
   relay module is deleted. The doc's §7 seed table ("relay.job.
   submit (refuses `RELAY_NOT_IMPLEMENTED`)") and §13 UI honest
   state ("Relay not implemented — no real Relay yet (Step 15+)")
   describe behaviour that no longer exists. The delegation and
   change-state validation the doc describes are unchanged.
2. **NEVER list paraphrase (§4) does not match the code.**
   The doc lists the NEVER list as "`itsm.change:approve`,
   `itsm.approval:decide`, secrets read/rotate, AAA writes" — those
   first two strings do not exist in code. The actual explicit
   entries are `itsm.change.approve`, `itsm.change.decideApproval`,
   `itsm.approval.decide` (§5.2), plus nine further entries the doc
   does not name (`itsm.change.verify`,
   `itsm.change.recordExecution`, `itsm.change.execute`,
   `aaa.secrets.read`, `aaa.secrets.rotate`, `secret.read`,
   `secret:reference:read`, `secret:reference:manage`,
   `aaa.apply:request`, `aaa.intent:write`). The doc also omits the
   pattern rules (any `aaa.*`, any `*secret*` is never-allowed by
   construction). The doc's statement that R2/R3 are "structural"
   is accurate.
3. **`wf-drift-remediation-proposal` trigger misprinted in the doc
   (§7 table).** The doc table says
   `itsm.change.ci_conflict_detected`; the v16 seed INSERT says
   `itsm.cmdb.ci_conflict_detected` (§9.9). The seed is the
   authority; the doc's trigger would not match the registered
   event type.
4. **`automation.render` "lands in Step 17" has not landed in the
   workflow engine.** The doc (§§4, 7, 12) and the code's own
   refusal message both say renderers land in Step 17. Step 17
   exists in the repo (checks packs + TextFSM templates,
   migration v19, `rust/src/checks.rs`), but `workflow.rs` at HEAD
   still returns `UNSUPPORTED_CAPABILITY` for `automation.render`
   with the Step 14 message, and no other `automation.render`
   implementation was found in the workflow path. Seed
   `wf-discovery-run-per-relay-group` therefore still cannot
   complete. (Whether Step 17's check/template machinery counts as
   the "renderer" is a scope question for the coordinator — the
   workflow step itself is unchanged.)
5. **Seed relay steps cannot succeed as seeded — FIXED in migration
   v22 (issue #15).** The doc (§7) presents
   `wf-standard-change-execution` and `wf-emergency-change` as ending
   in `relay.job.submit` without noting a parameter gap. Both seeds
   passed `"params": {}` for that step, but
   `relay::submit_for_workflow` requires a non-empty `capability`
   param (§12) and (failing that check) the step fails
   `VALIDATION_FAILED`; before that, the step also fails closed on
   the missing delegation (§8.2). Migration v22 mints version-2 rows
   for both seeds with the relay step carrying
   `"capability": "config.backup"` (backup-before-apply: the
   workflow's own precheck demands a backup be present, and the
   execution step records a fresh backup of the affected device
   config); the v1 rows are kept (definitions are append-only).
   `validate_step` now also refuses a `relay.job.submit` step
   without a supported capability at authoring time, so no workflow
   can be saved in a shape dispatch will refuse. Targets still come
   from the change's steps at dispatch, so the seeds name no
   `ciId`/`targetCiIds`, and no seed supplies a delegation (that is
   still supplied per execution). The doc's §9 verification used a
   hand-supplied delegation on an approved+scheduled change, not the
   seed as stored.
6. **Doc §6 says the outbox consumer is "always registered" and
   §3 says the method total is 343 → 358.** The method list itself
   matches the code (15 methods, same names/permissions). The 358
   total was measured at the Step 14 baseline commit; the current
   total was re-derived at HEAD `3675af7` as **415** (see 01), so 358
   is stale as a current total; it is retained in this file only as
   the Step 14 figure.
7. **`MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md` is pre-
   implementation research, not a description of the built engine.**
   Its header states "RESEARCH AND DOCUMENTATION ONLY — NOT
   IMPLEMENTED" and §1 says "No event outbox exists yet, no
   search, no ML". All of that is now false: the outbox, the
   `workflow` consumer, ECA `workflow.start`, and the 20 v16
   `molecule.workflow.*` types exist. Its §7.1 condition language
   (time-window/correlation conditions, threshold conditions) and
   §7.3 (max-actions-per-trigger, depth 5 as a recommendation) are
   proposals: the built condition language is the single-event ECA
   language of §3.3, time-window conditions are explicitly refused,
   and there is no max-actions-per-trigger in code. Its §7.2 worked
   example (assign to on-call group, create a linked task) has no
   corresponding workflow action types — there is no assign/create-
   task action in `SUPPORTED_ACTION_TYPES`. Do not use the EDA doc
   as the source for workflow behaviour; use `workflow.rs` and
   this file.
8. **`workflow.describe` docstring vs code (§7.7).** The function
   docstring says it returns "steps + timers + unconsumed signals";
   the code returns **all** signals for the instance (no
   `consumed` filter). Minor; the Step 14 doc §13 describes the
   detail view as "steps + timers + signals" without the
   "unconsumed" qualifier, which matches the code.
9. **Handlers comment staleness.** The `handlers.rs` comment above
   the workflow dispatch arms says "the renderer bridge gains
   these methods in the Step 15 UI pass", while the Step 14 doc
   (§1, §13) records the UI pass as part of Step 14 itself
   (2026-12-02). Cosmetic only; the dispatch arms are correct.
10. **Step 14 doc §8 vs code on `wait.window`.** The doc says
    "`wait.window` reuses the existing `valid_timezone` + UTC
    instants (`notBefore` / `notAfter`)". The code additionally
    treats a missing/unparseable `notBefore` as "fire now" and a
    missing `notAfter` as "no deadline" (§7.4) — the doc does not
    state those defaults. Not a contradiction, but the defaults are
    only in code.

## Not documented

Things this inventory could not establish from the sources read,
and why. Nothing here is guessed.

- **Whether a `relay-job-result` signal advances a waiting
  instance.** `relay::signal_workflow_instance` inserts the signal
  row (`consumed = 0`) and emits `signal_received`, but the function
  as read does not update the waiting `workflow_steps` row or call
  `advance_instance`. No caller in `relay.rs`'s `finish_job` path
  beyond that function was traced in this inventory, and no test or
  doc states the full sequence. The RPC `workflow.signal` path does
  complete the step; the Relay path's completion step was not
  established. (Candidate follow-up: trace `finish_job` callers and
  any sweep that consumes `consumed = 0` signals.)
- **Step-row `input_ref`: never populated, purpose unstated.**
  The column exists in `workflow_steps` and in `step_json`, but no
  code path read here writes it (step rows are inserted with only
  id/instance/step_key/status/attempt/max_attempts; later updates
  touch status/attempt/idempotency_key/locked_by/lease/
  next_attempt_at/error_code/output_ref). Its intended content
  (a reference to the step input?) is not stated in code or docs.
- **`state_json.stepResults`: written never, read never.**
  Initialised to `{}` at every start; no code path read here writes
  step results into it or reads it back. Whether a future step is
  meant to populate it (e.g. so a later step's `$input.…` or a
  `resultsFrom` could reference a prior step's output) is not
  stated. Step outputs currently live only in
  `workflow_steps.output_ref` (a detail string) and in events.
- **Step status `skipped`: read but never written.** `advance_instance`
  treats a `skipped` step row as done, and v17 registers a
  `molecule.workflow.step_skipped` event type, but no workflow.rs
  code path writes status `skipped` or emits `step_skipped`. There
  is no skip outcome in `workflow.checkStep` either (OPEN-14-5).
  How a step could ever become `skipped` is therefore undocumented.
- **Compensation `Waiting` outcome.** `run_compensation` records a
  compensation step that returns `Waiting` with status `"waiting"`
  in its internal outcomes list, but does not wait for it, does not
  create a timer/signal row for it, and does not revisit it; the
  compensation outcome (`completed`/`partial`) is computed from
  failed steps only, so a waiting compensation step counts as
  neither. The intended semantics (is a waiting compensation step
  an error? is it resumed?) are not stated in code or docs.
- **Compensation retries.** `run_compensation` executes each
  compensation step once via `execute_step_action`; a retryable
  failure is not retried (no `maxAttempts` loop, no
  `next_attempt_at`). Whether that is intentional (compensation is
  best-effort) is not stated.
- **Notification delivery channel.** `notification.send` only
  enqueues `itsm.notification.sent` events; there is no inbox,
  email, or other delivery channel in the workflow code, and no
  record of whether any consumer delivers those events to a user.
  (ECA OPEN-10/OPEN-11 and Step 14 OPEN-14-1 note this as open.)
- **Human-task queue.** `human.task` has no queue, no assignee
  model beyond the free-form `title` param seen in the seed, and no
  completion signal defined. The seed param `title` is the only
  `human.task` param shape in the repo.
- **`automation.render` params beyond the seed.** The only
  `automation.render` params in the repo are
  `{"templateRef": "discovery/scan"}` (seed §9.5). No renderer
  exists, so no other param shape (variables, output target) is
  defined anywhere.
- **Exact `change_execution_facts` shape.** Delegation and
  relay-state validation depend on `itsm::change_execution_facts`
  (fields used: `version`, `number`, `lifecycle_state`,
  `approval_state`, `change_type`, `allows_retrospective`,
  `approvers`), but that function's full return contract lives in
  `itsm.rs` and was not inventoried here; only the fields the
  workflow code reads are listed.
- **Kafka topic/consumer details for workflow events.** The Step 14
  doc names topic `molecule.workflow.events.v1` (keyed by instance
  id); `kafka.rs` was not read for this inventory, so the topic's
  current configuration, retention, and whether the 14 v17 workflow
  event types are published were not verified.
- **UI contract details.** The Step 14 doc §13 describes the
  renderer pages (`Workflows.tsx`, `WorkflowInstances.tsx`) and the
  IPC bridge; the frontend source was not read for this inventory,
  so no UI field mapping is asserted here beyond what the doc says.
- **Live behaviour.** Nothing in this file was verified by running
  the engine: no live start/signal/cancel, timer firing, restart
  recovery, or Relay end-to-end run was performed (read-only task,
  sandbox). All statements are derived from the code as read at
  HEAD `3675af7`.

---
*Sources: `rust/src/workflow.rs` (3,933 lines), `rust/src/migrations.rs`
`MIGRATION_V16_SQL` + v17 workflow event rows, `rust/src/handlers.rs`
(workflow dispatch arms + `is_known_method`), `rust/src/events.rs`
(condition language, consumer, ECA `workflow.start`, envelope),
`rust/src/engine.rs` (role grants, restart-recovery hook),
`rust/src/relay.rs` (`submit_for_workflow`, `signal_workflow_instance`,
`JOB_RESULT_SIGNAL` — read-only spot checks), `docs/itsm/MOLECULE_ITSM_STEP14_WORKFLOW.md`
(550 lines), `docs/itsm/MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md`
(495 lines). Repo HEAD `3675af7`.*
