# Gate 1 — Execution-State Schema

> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> Companion to [A — Container-State and Recovery Contract](gate-1-container-state-and-recovery.md),
> [B — State Machines](gate-1-state-machine.md),
> [D — Recovery Algorithm](gate-1-recovery-algorithm.md),
> [E — Open Decisions](gate-1-open-decisions.md).
>
> Baseline: repo `~/workspace/molecule`, branch `main`, HEAD `229db2f`, schema v24.
> Design only — no implementation is authorized by this document. The DDL in
> §3 is a **proposed** schema for the Phase 2 migration; no migration is
> created or modified by this gate (the migration number is rechecked at
> implementation start per OD-8; v23 is reserved for issue #9).
>
> Conventions: SQL types are SQLite types as used in `rust/src/migrations.rs`.
> JSON field names are camelCase, matching the existing stored JSON. Fields
> marked **[ILLUSTRATIVE — NOT YET IMPLEMENTED]** do not exist in any table
> or row today; everything else in §1–§2 is verified current state.

## 1. What exists today (verified)

### 1.1 Tables (migration v16, `rust/src/migrations.rs:2202-2252`)

```sql
CREATE TABLE IF NOT EXISTS workflow_definitions (
    id TEXT NOT NULL, version INTEGER NOT NULL, name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    trigger_json TEXT NOT NULL DEFAULT '{}',
    steps_json TEXT NOT NULL DEFAULT '{"steps":[]}',
    created_by TEXT NOT NULL, created_at TEXT NOT NULL,
    PRIMARY KEY (id, version)
);
-- Phase 1 (v24): + schema_version INTEGER NOT NULL DEFAULT 0 (0 legacy / 1 canonical)

CREATE TABLE IF NOT EXISTS workflow_instances (
    id TEXT PRIMARY KEY, definition_id TEXT NOT NULL,
    definition_version INTEGER NOT NULL, status TEXT NOT NULL,
    trigger_event_id TEXT NOT NULL, correlation_id TEXT,
    aggregate_type TEXT, aggregate_id TEXT,
    state_json TEXT NOT NULL DEFAULT '{}', current_step TEXT,
    started_by TEXT NOT NULL, authorized_by TEXT,
    created_at TEXT NOT NULL, updated_at TEXT NOT NULL, completed_at TEXT,
    UNIQUE (definition_id, trigger_event_id)
);
CREATE INDEX IF NOT EXISTS idx_workflow_instances_status ON workflow_instances(status, updated_at);

CREATE TABLE IF NOT EXISTS workflow_steps (
    id TEXT PRIMARY KEY, instance_id TEXT NOT NULL, step_key TEXT NOT NULL,
    status TEXT NOT NULL, attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3, next_attempt_at TEXT,
    idempotency_key TEXT UNIQUE, locked_by TEXT, lease_expires_at TEXT,
    input_ref TEXT, output_ref TEXT, error_code TEXT
);
CREATE INDEX IF NOT EXISTS idx_workflow_steps_instance ON workflow_steps(instance_id, step_key);

CREATE TABLE IF NOT EXISTS workflow_timers (
    id TEXT PRIMARY KEY, instance_id TEXT NOT NULL,
    fire_at TEXT NOT NULL, purpose TEXT NOT NULL, fired INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_workflow_timers_due ON workflow_timers(fired, fire_at);

CREATE TABLE IF NOT EXISTS workflow_signals (
    id INTEGER PRIMARY KEY AUTOINCREMENT, instance_id TEXT NOT NULL,
    name TEXT NOT NULL, payload_json TEXT NOT NULL DEFAULT '{}',
    consumed INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_workflow_signals_instance ON workflow_signals(instance_id, consumed);
```

Notable absences (verified): no foreign keys anywhere; no `created_at` /
`updated_at` on `workflow_steps`; no `UNIQUE (instance_id, step_key)` —
only a non-unique index; `input_ref` is never written; `output_ref` is a
free-text detail string, never read back into execution.

### 1.2 `state_json` today (verified, unversioned)

```json
{
  "input": {},
  "triggerEvent": {},
  "stepResults": {},
  "delegation": {},
  "uncertainSteps": [],
  "chainDepth": 0
}
```

`stepResults` is initialised `{}` and never written or read (§A2.3). The
object has no version key. It is written at exactly three sites: the two
instance-creation INSERTs and `restart_recovery`'s `uncertainSteps` append.

## 2. Proposed state: `state_json` v1 (the derived snapshot)

The snapshot is **derived, not authoritative** (doc A §5.1). It is rewritten
from the node rows inside the same transaction as each checkpoint, and
recovery never trusts it over the rows. Its purpose is O(1) resume load and
preserving the existing `instance_json().state` API shape.

```jsonc
{
  "execStateVersion": 1,              // NEW: execution-state schema version (0 = legacy flat state)
  "format": "molecule-flow/1",        // definition format of the pinned definition version
  "definitionId": "wf-governed-change",
  "definitionVersion": 3,
  "catalogueVersion": 1,
  "engineVersion": 24,                // interpreter/schema version that wrote this state
  "input": { "changeId": "chg-1042" },
  "triggerEvent": { "event_id": "evt-…", "event_type": "itsm.change.approved" },
  "delegation": { "executor": "op-7", "changeId": "chg-1042", "expiresAt": "2026-12-04T18:00:00Z" },
  "variables": { "region": "eu" },    // set_variable bindings (doc C §5)
  "uncertainNodes": ["steps.deploy_loop.iterations[2].steps.apply_config"],
  "currentPosition": { "nodePath": "steps.deploy_loop.iterations[2].steps.apply_config", "kind": "action" },
  "checkpoint": { "seq": 41, "at": "2026-12-04T17:31:02Z", "reason": "step_completed" },
  "executedSteps": 41,
  "compensation": { "phase": "not_started", "position": 0 },
  "chainDepth": 1
}
```

Changes from v0 (deliberate, recorded): `stepResults` is **removed** (never
written, no reader — removing it cannot break a reader; `definition_json`
already renders invalid stored definitions as empty steps, Phase 1 report
§3 item 10). `uncertainSteps` is renamed to `uncertainNodes` (node paths,
not step keys — a step key is ambiguous inside a loop iteration; the legacy
key is still accepted on read for v0 rows). `current_step` remains a column
as well as appearing here as `currentPosition.nodePath` — the column is the
indexed query path, the snapshot is the human-readable one; they are written
in the same tx and must agree (a disagreement is a bug, detected by the
Gate 5 tests, not papered over at read time).

**Size bound:** the snapshot holds a position summary, not iteration
outputs or item payloads. Its size is O(definition size + path length),
bounded by the 256 KiB definition cap plus a small constant. Iteration
outputs live in rows (§3), never in the snapshot.

## 3. Proposed tables (Phase 2 migration — NOT created by this gate)

### 3.1 `workflow_instances` — added columns

```sql
ALTER TABLE workflow_instances
  ADD COLUMN exec_state_version INTEGER NOT NULL DEFAULT 0;
-- 0 = legacy flat state (v0, all rows today); 1 = Gate 1 model.
ALTER TABLE workflow_instances
  ADD COLUMN engine_version INTEGER NOT NULL DEFAULT 24;
-- Interpreter/schema version that wrote the state; resume refuses a state
-- written by a NEWER interpreter (UNSUPPORTED_STATE_VERSION).
ALTER TABLE workflow_instances
  ADD COLUMN owner_token TEXT;
-- UUID minted per engine process at Engine::open; NULL = unclaimed.
ALTER TABLE workflow_instances
  ADD COLUMN instance_lease_expires_at TEXT;
-- Owner lease, renewed on every advance touching the instance (doc A §7).
ALTER TABLE workflow_instances
  ADD COLUMN executed_steps INTEGER NOT NULL DEFAULT 0;
-- Persisted counter for the 5,000-steps-per-instance cap (doc A §8.1).
ALTER TABLE workflow_instances
  ADD COLUMN compensation_phase TEXT NOT NULL DEFAULT 'not_started';
-- not_started | running | completed | partial | failed (doc B §6).
ALTER TABLE workflow_instances
  ADD COLUMN compensation_position INTEGER NOT NULL DEFAULT 0;
-- Index of the next compensation step to run.
```

No existing column changes. `state_json` keeps its column; its content
becomes the §2 snapshot for v1 rows.

### 3.2 `workflow_exec_nodes` (new — the authoritative execution record)

One row per runtime node. This table **absorbs and extends**
`workflow_steps`: pre-Phase-2 instances keep their `workflow_steps` rows as
history; lazy conversion (§6) builds `workflow_exec_nodes` rows from them.

```sql
CREATE TABLE IF NOT EXISTS workflow_exec_nodes (
    id TEXT PRIMARY KEY,                  -- wf-node-<uuid>
    instance_id TEXT NOT NULL,            -- FK (logical) -> workflow_instances.id
    node_path TEXT NOT NULL,              -- stable definition-tree address, e.g.
                                          -- steps.deploy_loop.iterations[2].steps.apply_config
    parent_path TEXT,                     -- denormalised parent path (NULL at root); indexed
    kind TEXT NOT NULL,                   -- action | condition | loop | parallel | set_variable | wait
    action_type TEXT,                     -- for kind='action'/'wait': the action type; NULL for containers
    status TEXT NOT NULL,                 -- pending | running | waiting | completed | failed | skipped | state-check | cancelled
    attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    next_attempt_at TEXT,
    idempotency_key TEXT UNIQUE,          -- per-attempt: wf-step:{instance}:{step}:{attempt} (existing scheme)
    logical_operation_id TEXT,            -- [ILLUSTRATIVE — Gate 2] stable across attempts; NULL in v1
    locked_by TEXT,
    lease_expires_at TEXT,
    input_ref TEXT,                       -- [ILLUSTRATIVE] reference to the resolved input record, not the input itself
    output_ref TEXT,                      -- detail string, <=4000 chars, secret-scanned before write (doc A §10)
    error_code TEXT,                      -- controlled code string only; never free text
    -- container position (NULL for leaf nodes):
    next_child_index INTEGER,             -- sequential/condition: index of next child
    iteration_index INTEGER,              -- loop: next iteration to start (0-based)
    completed_iterations INTEGER,         -- loop: count of completed iterations
    current_item_key TEXT,                -- loop: stable identity of the current item (never the payload)
    item_count INTEGER,                   -- loop: materialised item-key count (0 = empty loop)
    empty_input INTEGER NOT NULL DEFAULT 0, -- loop: 1 when the item list was empty
    selected_branch TEXT,                 -- condition: 'then' | 'else'
    decision_id TEXT,                     -- condition: FK (logical) -> workflow_branch_decisions.id
    waiting_child_path TEXT,              -- container: node path of the currently waiting child, if any
    state_version INTEGER NOT NULL DEFAULT 1, -- per-row shape version
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (instance_id, node_path)       -- the schema-level duplicate guard (doc A §4.2)
);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_instance ON workflow_exec_nodes(instance_id, node_path);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_status ON workflow_exec_nodes(instance_id, status);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_lease ON workflow_exec_nodes(status, lease_expires_at);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_parent ON workflow_exec_nodes(instance_id, parent_path);
```

**Why a new table instead of extending `workflow_steps`** (open decision
OD-4, doc E — recommendation: new table): `workflow_steps` has no
container/iteration/branch columns, its `step_key` cannot address iteration
scopes (the same key recurs in every iteration), and it has no
`created_at`/`updated_at`. Extending it in place would leave a decade of
overloaded columns and ambiguous uniqueness. A new table lets the old one
stand as untouched history. The cost — two tables to consult for history —
is confined to `describe`/`getInstance`, which union them.

**Status values:** the union of today's step statuses plus `skipped`
(adopted for untaken branches — §A2.3) and `cancelled`. `pending` is the
initial state for every node row, including containers.

### 3.3 `workflow_branch_decisions` (new)

```sql
CREATE TABLE IF NOT EXISTS workflow_branch_decisions (
    id TEXT PRIMARY KEY,                  -- wf-decision-<uuid>
    instance_id TEXT NOT NULL,
    node_path TEXT NOT NULL,              -- the control.condition node's path
    condition_json TEXT NOT NULL,         -- the condition expression as authored
    selected_branch TEXT NOT NULL,        -- 'then' | 'else'
    referenced_paths_json TEXT NOT NULL DEFAULT '[]', -- JSON array of paths the decision read
    input_hash TEXT NOT NULL,             -- SHA-256 hex of the canonical JSON of the resolved values
    evaluated_at TEXT NOT NULL,
    UNIQUE (instance_id, node_path)       -- one decision per condition node per instance
);
CREATE INDEX IF NOT EXISTS idx_branch_decisions_instance ON workflow_branch_decisions(instance_id);
```

The hash (not the values) is the deliberate choice (§A4.2): it proves what
was decided on without duplicating inputs or risking secret-adjacent data
in state. The values themselves remain recoverable from the immutable
instance input and the completed step-output records.

### 3.4 `workflow_loop_items` (new)

```sql
CREATE TABLE IF NOT EXISTS workflow_loop_items (
    id TEXT PRIMARY KEY,                  -- wf-item-<uuid>
    instance_id TEXT NOT NULL,
    loop_path TEXT NOT NULL,              -- the control.loop node's path
    iteration_index INTEGER NOT NULL,     -- 0-based
    item_key TEXT NOT NULL,               -- stable identity of the item (device id, change id, ...)
    status TEXT NOT NULL,                 -- pending | running | waiting | completed | failed | skipped | cancelled
    UNIQUE (instance_id, loop_path, iteration_index)
);
CREATE INDEX IF NOT EXISTS idx_loop_items_loop ON workflow_loop_items(instance_id, loop_path, iteration_index);
```

One row per item key. A 1,000-item loop is 1,000 small rows — never one
ballooning JSON array. Per-iteration *outputs* are stored as the iteration
scope's node rows (path `steps.<loop>.iterations[<n>].steps.<child>`),
keyed by `(stepKey, iterationIndex)` as the plan requires (§4.3).

### 3.5 `workflow_timers` / `workflow_signals` — reference change (no DDL change)

- `workflow_timers.purpose` becomes `"timer:<nodePath>"` /
  `"window-open:<nodePath>"`. A top-level step's path *is* its key, so
  existing `"timer:<stepKey>"` rows remain valid without migration.
- `workflow_signals` is unchanged. (The relay `consumed=0` rows that are
  never auto-consumed are a Gate 2 / invoker concern, not a schema concern
  for this gate.)

### 3.6 What is deliberately NOT a table

- **Step outputs as structured data:** outputs are detail strings
  (`output_ref`) in v1, as today. Structured output persistence (a
  `workflow_step_outputs` table with typed values) is deferred: it needs the
  Gate 2 result-persistence contract and the Gate 4 output-scan rules, and
  no current step produces a structured output a later step can consume
  (`resolve_value` cannot read step outputs today, §A2.3). Storing them now
  would create an unreadable, unscanned data pile.
- **A separate container-state table:** container position lives on the
  container's own node row (§3.2). A separate table would split one
  transition across two rows and two writes for no benefit.
- **`workflow_schedules` / `workflow_approvals` / `workflow_simulations`:**
  Phase 3/4/6 tables (plan §14). Not in this gate.

## 4. Persistence boundaries

| Data | Authoritative store | Derived / cached copy | Ephemeral |
|---|---|---|---|
| Node statuses, positions, counters | `workflow_exec_nodes` rows (+ `workflow_instances` counters) | `state_json` snapshot (§2) | — |
| Branch decisions | `workflow_branch_decisions` rows | `selected_branch` on the condition node row | — |
| Loop items + iteration outputs | `workflow_loop_items` + iteration-scope node rows | `iterationIndex`/`completedIterations` on the loop node row | Current item payload (re-resolved on demand) |
| Instance input / trigger event | `state_json.input` / `triggerEvent` (written once at creation, immutable) | — | Resolved `$input.*` values during a step call |
| Delegation | `state_json.delegation` (written once at creation, immutable) | — | Validated live at dispatch (`validate_delegation`) |
| Variables (`set_variable`) | `state_json.variables` (see §5) | — | — |
| Step output details | `workflow_exec_nodes.output_ref` (≤4,000 chars, scanned) | Snapshot (position summary only — never outputs) | Full handler return value during the call |
| Events (transition log) | `itsm_outbox` rows (+ `event_deliveries`) | — | — |
| Audit history | Hash-chained `audit` table | — | — |
| External operation state | Source tables (`relay_jobs`, ITSM) by id | Node row holds the id + a status code only | In-flight call locals |

**Write rules (invariants):**

1. A node transition, its parent position advance, its counter updates, its
   snapshot rewrite, and its outbox event commit in **one** transaction.
2. The snapshot is written from the rows, never the reverse. On any
   disagreement the rows win; the snapshot is rebuilt.
3. No write path stores a secret value (§7). Every persistence boundary
   re-scans what it writes (definition save, output write, snapshot write,
   audit write).
4. No write path stores an item payload, a signal payload, or a full
   condition input — only keys, paths, hashes, and ids.
5. `workflow_steps` is append-only history after Phase 2; new executions
   write `workflow_exec_nodes`. Reads union both for history views.

## 5. Variables and references

`control.set_variable` writes a binding into the instance's variable scope,
stored in `state_json.variables` (a flat JSON object, keys strict
`^[A-Za-z][A-Za-z0-9_]{0,63}$`, values JSON scalars or small objects — the
same shape rules as canonical definition `variables`). Variable bindings are
**versioned by checkpoint**: each `set_variable` transition writes the
binding in the same tx as the node's completion, so a crash before the tx
leaves the old binding and a crash after it leaves the new one — never a
half-written scope.

Reference namespaces (plan §2.4, unchanged): `trigger.*`, `inputs.*`,
`vars.*`, `steps.<key>.output`, `steps.<key>.item`, `run.*`, `error.*`.
Resolution order at dispatch: `steps.<key>.output` reads the completed
node's `output_ref` detail (v1: detail string only — structured output
resolution arrives with the Gate 2 output contract); `steps.<key>.item`
reads the current iteration's item key; `vars.*` reads `state_json.variables`;
`run.*` reads instance metadata (`run.id`, `run.status`); `error.*` reads
the current node's `error_code` inside failure handling. Unknown paths
resolve to an explicit `REFERENCE_MISSING` failure at evaluation time (never
silent null — the plan §5.4 rule; today's `resolve_value` silently returns
Null for missing `$input.*` paths, which this design replaces for the new
resolver while keeping the legacy resolver's behaviour for v0 definitions).

## 6. Versioning and compatibility

### 6.1 The four versions (doc A §6)

| Version | Location | Values |
|---|---|---|
| Definition schema | `workflow_definitions.schema_version` | 0 legacy, 1 canonical |
| Catalogue | `workflow_catalogue.version` | 1 |
| Execution state | `workflow_instances.exec_state_version` + `state_json.execStateVersion` | 0 legacy flat, 1 Gate 1 model |
| Interpreter | `workflow_instances.engine_version` | Engine schema version at start |

### 6.2 Legacy-state recognition and lazy conversion

- `exec_state_version` absent (NULL, pre-Phase-2 rows) is treated as 0.
- **Recognition:** v0 rows are readable by the existing code paths
  (`instance_json`, `describe`, `getInstance`) unchanged — the six-key
  shape, `stepResults` ignored as today.
- **Lazy conversion (recommended, doc A §9):** on the first `advance` of a
  v0 instance after upgrade, the interpreter builds `workflow_exec_nodes`
  rows from the existing `workflow_steps` rows (one node per step row, same
  statuses, `node_path = "steps.<step_key>"`, container fields NULL) and
  sets `exec_state_version = 1` — all in the same tx as that advance's
  first transition. Terminal v0 instances are never converted.
- **Unsupported versions:** `exec_state_version > 1` (a newer engine's
  state) → the instance is quarantined: readable, never advanced, error
  `UNSUPPORTED_STATE_VERSION` (doc D §5). `exec_state_version` values
  other than 0/1 → same treatment.
- **Definition binding:** unchanged — the instance pins
  `definition_id` + `definition_version`; node paths resolve against that
  version's `steps_json`. A v0 instance's flat steps map to the implicit
  root container; no definition rewrite is needed or performed.
- **Downgrade:** unsupported. An engine refuses to open a database whose
  rows carry an `exec_state_version` it does not understand; operators
  restore from backup (backup-before-migration is a required Phase 2
  runbook step).

### 6.3 Compatibility adapter

One function owns the version dispatch (proposed name
`load_execution_state`, Phase 2 code): it reads `exec_state_version` and
returns either the legacy view (v0) or the node-tree view (v1). All readers
(`advance`, `describe`, `checkStep`, recovery) go through it — there is no
second reader that guesses the version from the JSON shape. The adapter is
the only place that knows v0 exists.

## 7. Secret safety in the schema

- No column stores a secret value. `output_ref` is scanned before write;
  `input_ref` holds a *reference* (a path/id), never a value.
- `$secretRef` names may appear in definition params (Phase 1 form) and in
  `state_json.variables` only as the reference object
  `{"$secretRef": "<name>"}` — never a resolved value. Until the Gate 2
  resolution boundary exists, a node whose params contain a reference is
  refused at dispatch (closes the §A2.6 gap).
- `workflow_branch_decisions.input_hash` is a SHA-256 of canonical JSON —
  a hash is not a value, and the hash input is the already-scanned state.
- `workflow_loop_items.item_key` holds stable identities (device ids,
  change ids). An item key that is secret-shaped is refused at loop entry.
- `workflow_signals.payload_json` is unchanged (it already stores signal
  payloads as supplied; signal senders are responsible for not putting
  secrets in payloads, and the outbox scan applies to the emitted event).
- The snapshot writer re-scans the assembled JSON with `secret_scan::scan_json`
  before the write (defence in depth at checkpoint frequency).
- Recovery diagnostics name node paths and error codes only (doc D §6).

## 8. Worked example — internally consistent execution state

A governed change workflow, mid-execution, after a crash during the second
loop iteration. All fields marked **[ILLUSTRATIVE — NOT YET IMPLEMENTED]**
do not exist today; unmarked fields exist in the current schema. The example
is consistent: every node path resolves against the definition tree, every
status is reachable per doc B, counters agree (`executedSteps` = completed
nodes + current attempt), and the snapshot agrees with the rows.

**Definition (canonical `molecule-flow/1`, abbreviated):**

```json
{
  "format": "molecule-flow/1", "schemaVersion": 1, "catalogueVersion": 1,
  "name": "Governed device change",
  "trigger": {"eventType": "itsm.change.approved"},
  "inputs": {"changeId": {"type": "string"}},
  "steps": [
    {"key": "check_region", "type": "control.condition",
     "condition": {"field": "trigger.payload.region", "op": "==", "value": "eu"},
     "then": [{"key": "eu_note", "type": "notification.send", "params": {}}],
     "else": [{"key": "skip_note", "type": "notification.send", "params": {}}]},
    {"key": "deploy_loop", "type": "control.loop",
     "items": "{{inputs.devices}}",
     "body": [
       {"key": "apply_config", "type": "relay.job.submit",
        "params": {"capability": "config.backup"}, "maxAttempts": 3},
       {"key": "verify", "type": "itsm.change.checkConflicts", "params": {}, "maxAttempts": 2}
     ]},
    {"key": "close_out", "type": "notification.send", "params": {}, "maxAttempts": 3}
  ],
  "compensation": [{"key": "notify_oncall", "type": "notification.send", "params": {}, "maxAttempts": 3}]
}
```

**Snapshot (`state_json`, `execStateVersion: 1`) — [ILLUSTRATIVE]:**

```json
{
  "execStateVersion": 1,
  "format": "molecule-flow/1",
  "definitionId": "wf-governed-change",
  "definitionVersion": 3,
  "catalogueVersion": 1,
  "engineVersion": 24,
  "input": {"changeId": "chg-1042", "devices": ["core-sw-01", "edge-fw-01", "leaf-sw-02"]},
  "triggerEvent": {"event_id": "evt-9f31", "event_type": "itsm.change.approved"},
  "delegation": {"executor": "op-7", "changeId": "chg-1042", "expiresAt": "2026-12-04T18:00:00Z"},
  "variables": {"region": "eu"},
  "uncertainNodes": ["steps.deploy_loop.iterations[1].steps.apply_config"],
  "currentPosition": {"nodePath": "steps.deploy_loop.iterations[1].steps.apply_config", "kind": "action"},
  "checkpoint": {"seq": 41, "at": "2026-12-04T17:31:02Z", "reason": "step_completed"},
  "executedSteps": 41,
  "compensation": {"phase": "not_started", "position": 0},
  "chainDepth": 1
}
```

**Node rows (`workflow_exec_nodes`, abbreviated) — [ILLUSTRATIVE]:**

| node_path | kind | status | attempt | iteration_index | completed_iterations | next_child_index | selected_branch | output_ref |
|---|---|---|---|---|---|---|---|---|
| `steps.check_region` | condition | completed | 1 | — | — | 1 | `then` | `condition decided: then` |
| `steps.check_region.then[0]` (eu_note) | action | completed | 1 | — | — | — | — | `notification.send: 1 recipient(s)` |
| `steps.check_region.else[0]` (skip_note) | action | skipped | 0 | — | — | — | — | — |
| `steps.deploy_loop` | loop | running | 1 | 1 | 1 | — | — | — |
| `steps.deploy_loop.iterations[0].steps.apply_config` | action | completed | 1 | — | — | — | — | `relay.job.submit: job job-881 completed for change chg-1042` |
| `steps.deploy_loop.iterations[0].steps.verify` | action | completed | 1 | — | — | — | — | `itsm.change.checkConflicts: 0 conflict(s)` |
| `steps.deploy_loop.iterations[1].steps.apply_config` | action | **state-check** | 2 | — | — | — | — | — |
| `steps.close_out` | action | pending | 0 | — | — | — | — | — |

**Branch decision row — [ILLUSTRATIVE]:**

| field | value |
|---|---|
| node_path | `steps.check_region` |
| condition_json | `{"field": "trigger.payload.region", "op": "==", "value": "eu"}` |
| selected_branch | `then` |
| referenced_paths_json | `["trigger.payload.region"]` |
| input_hash | `sha256("eu")` = `6d…` (hash of the canonical JSON of the resolved value) |
| evaluated_at | `2026-12-04T17:28:44Z` |

**Loop item rows — [ILLUSTRATIVE]:**

| loop_path | iteration_index | item_key | status |
|---|---|---|---|
| `steps.deploy_loop` | 0 | `core-sw-01` | completed |
| `steps.deploy_loop` | 1 | `edge-fw-01` | running |
| `steps.deploy_loop` | 2 | `leaf-sw-02` | pending |

**Consistency checks on the example:** the loop has `iteration_index: 1`
(next iteration to start is 1 — the in-flight one) and
`completed_iterations: 1` (iteration 0 done); the `state-check` node is
iteration 1's `apply_config` at attempt 2 (attempt 1 ran, the crash left it
`running` with a stale lease, recovery marked it `state-check`); the
instance's `uncertainNodes` lists exactly that path; `close_out` is
`pending` because the loop has not finished; `skip_note` is `skipped`
(the untaken branch); the compensation phase is `not_started` because the
instance has not failed. Recovery from this state: the operator resolves
the `state-check` node via `checkStep`; on `completed` or `retry` the loop
continues at iteration 1 (iteration 0 is never re-run); on `failed` the
instance fails and compensation runs from position 0.

## 9. Storage alternatives — comparison and recommendation

Evaluated per prompt §6.2 and §14 (full reasoning in doc A §4.5/§5.1;
this section is the decision record for the schema):

| Criterion | (1) Single versioned `state_json` | (2) Normalized execution tables | (3) Hybrid (recommended) |
|---|---|---|---|
| Transactional correctness | One row per instance: a transition is one UPDATE — but the whole blob must be rewritten and re-validated each time; a torn write corrupts all state | One row per node: each transition touches only its rows; torn writes affect one row, detected per-row | Same as (2) for authority; the snapshot rewrite rides in the same tx |
| Recovery complexity | Simple load (one row), but recovery must parse and trust a blob it cannot partially validate | Recovery is indexed queries (stale leases, waiting nodes, uncertain nodes) | Same as (2); snapshot gives O(1) load for the common case |
| Query performance | No indexed queries into the blob; finding "all waiting nodes" is a full scan + JSON parse | Indexed by instance, status, lease, parent | Same as (2) |
| SQLite write amplification | Whole blob (grows with iterations) rewritten per step | One small row per transition | One row + one snapshot rewrite per checkpoint (bounded: snapshot is O(definition), not O(iterations)) |
| Migration complexity | One column, but every future shape change is a data migration over blobs | New tables; lazy conversion of v0 rows (§6.2) | Same as (2) |
| Debugging | One JSON blob is human-readable; but a corrupt blob hides which node broke | Rows are inspectable with plain SQL; per-node history is queryable | Both: rows for precision, snapshot for a quick read |
| Historical compatibility | v0 blob stays as-is; v1 blob is a new shape in the same column — readers must branch on a version key that v0 lacks | v0 rows stay in `workflow_steps`; v1 rows in the new table; readers union them | Same as (2) |
| Concurrent execution safety | Single-writer only; two writers would clobber each other's blobs (last-write-wins) | Row-level claims + `UNIQUE (instance_id, node_path)` make double-execution structurally impossible | Same as (2) |
| Security | One blob concentrates all values — a scanner must parse the whole thing per write; a secret in any corner taints the row | Per-row scans at each write; keys/paths/hashes only, by construction | Same as (2), plus a snapshot re-scan |
| Future parallel execution | A blob cannot represent per-branch leases or independent progress without nested locking | Branch rows are independent; a future concurrent executor can claim branches separately | Same as (2) |

**Recommendation: (3) Hybrid — normalized `workflow_exec_nodes` rows
authoritative, versioned `state_json` snapshot derived.** It is not the
simplest design; it is the one that survives the failure modes in doc D §4
(corrupt snapshot → rebuild; corrupt row → quarantine one node; crash
mid-transition → atomic per-row state). The single-blob design (1) was
rejected because it concentrates every failure mode the gate exists to
prevent into one row. Pure normalized (2) was rejected only as a *complete*
answer because it discards the existing `state` API shape and the O(1)
resume load for no durability benefit — the hybrid keeps both at the cost
of one extra UPDATE per checkpoint inside the same transaction.
