# Gate 1 — Container-State and Recovery Contract

> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> Scope: design and research only. No implementation is authorized by this document.
> Baseline: repo `~/workspace/molecule`, branch `main`, HEAD `229db2f`
> ("Automation Studio Phase 1 (issue #26)"), schema v24, tree clean at inspection time.
> This document was written read-only against the repo tree: no source file,
> migration, database, or dependency was modified. The five Gate 1 documents are
> uncommitted working-tree files.
>
> Conventions: field names are quoted exactly as they appear in code or stored
> JSON. The engine's JSON-RPC surface uses camelCase (`definitionId`,
> `triggerEventId`, `maxAttempts`); stored JSON (`trigger_json`, `steps_json`,
> `state_json`) uses the same camelCase step/trigger keys, while the event
> envelope itself is snake_case (`event_id`, `event_type`, `correlation_id`).
> Where a shape is only partially determined by the code, that is said
> explicitly rather than guessed. Every claim in §2 is a **verified fact**
> (file:line evidence); everything in §3 onward is **proposed design**, clearly
> marked as such.
>
> Companion documents: [B — State machines](gate-1-state-machine.md) ·
> [C — Execution-state schema](gate-1-execution-state-schema.md) ·
> [D — Recovery algorithm](gate-1-recovery-algorithm.md) ·
> [E — Open decisions](gate-1-open-decisions.md).
>
> Sources: `~/workspace/mol-studio-plan-authoritative.md` (the authoritative plan,
> incl. §23/§23.6 decision record), `~/workspace/mol-studio-decision-record-approved.md`
> (approved record), `~/workspace/mol-studio-readiness-report.md` (2026-12-04 snapshot,
> historical — several of its claims are corrected in §2.6 below),
> `~/workspace/mol-studio-p1-verification-report.md` (Phase 1 evidence).
> Documentation convention: `docs/` holds topical subdirectories (`docs/schema/`,
> `docs/itsm/`); `docs/architecture/` did not exist before this gate, so
> `docs/architecture/automation-studio/` is a new topical area following the
> same convention, not a duplicate structure.

## 1. Mission and authorization

This is Gate 1 of the four mandatory design gates that must be completed and
reviewed before Phase 2 (interpreter) implementation may begin (authoritative
plan §15). It designs the complete execution-state and recovery architecture
for the Studio's workflow interpreter: versioned execution state, nested
containers, conditional branches, loops and iterations, checkpoints, step and
container lifecycle, persistent state, recovery after interruption, engine
restart behaviour, lease and ownership semantics, deterministic resumption, and
compatibility with existing workflow instances.

Rust remains the authoritative execution engine. The design extends the
existing synchronous, outbox-driven engine (plan §4.1); it does not introduce
a second runtime, a background thread, a distributed lock service, or any
mandatory external infrastructure. Kafka remains an optional outbound event
transport, never on a workflow's critical path.

**Authorization boundary (approved record §11, user prompt §2):** inspect the
repository, read the implementation, research patterns, write design documents.
No source-code change, migration, database change, dependency, interpreter
scaffolding, commit, or push is authorized by this gate. Phase 2 requires
separate explicit project-owner authorization after all four gate contracts
are approved.

## 2. Verified current state — what the engine actually does today

This section is evidence, not design. Every statement was verified against
HEAD `229db2f` (schema v24). Line numbers are for that HEAD; Phase 1 moved
many of them relative to the December 4 readiness snapshot.

### 2.1 Repository state at inspection

| Item | Value |
|---|---|
| Branch / HEAD | `main` / `229db2f` "Automation Studio Phase 1 (issue #26)" |
| Parent | `d078154` (#15 seed-workflow fix) |
| Working tree | Clean before and after inspection (only the five new Gate 1 `.md` files added) |
| Schema version | v24 (`MIGRATIONS` max; `latest_version()`, `rust/src/migrations.rs:4266`); v23 has no migration (reserved for issue #9) |
| Workflow engine | `rust/src/workflow.rs`, 5,084 lines; `rust/src/secret_scan.rs`, 394 lines (new in Phase 1) |
| Methods / events / tables | 416 JSON-RPC methods, 424 event types, 122 tables |
| Tests (baseline) | cargo 367/0, worker pytest 166/3 (per Phase 1 verification report; not re-run in this gate — this gate changes no code) |

Nothing has changed in the repo since Phase 1: HEAD, tree, and migration
sequence are exactly as the Phase 1 verification report recorded them.

### 2.2 The execution model today: flat, linear, three transactions per step

The current interpreter is a **flat sequential stepper** (`advance_instance`,
`rust/src/workflow.rs:2304`). There are no containers, no branches, no loops,
no parallel execution. The next step is the first declared step with no
`completed`/`skipped` workflow_steps row (`workflow.rs:2331-2369`). A `waiting`
row stops the loop; a `state-check` row aborts with a validation error; a
`failed` row retries only if attempts remain and the backoff has elapsed.

Each step runs as three **separate** SQLite transactions (via `in_tx`,
`rust/src/itsm.rs:488-502`):

1. **Lock** (`workflow.rs:2377-2419`): INSERT the step row as `pending` if new,
   then UPDATE it to `running` with `attempt = attempt_no`,
   `idempotency_key = "wf-step:{instance}:{step}:{attempt_no}"`,
   `locked_by = "system:workflow"`, `lease_expires_at = now + 300 s`
   (`STEP_LEASE_SECS = 300`, `workflow.rs:120`), plus instance status
   `running` and a `molecule.workflow.step_started` outbox event — one tx.
2. **Execute** (`workflow.rs:2420-2423`): `execute_step_action` runs **outside**
   any workflow transaction ("its own transaction, via the existing engine
   operation"). For `relay.job.submit` the Relay job runs **synchronously to
   completion inside this call** (`workflow.rs:1966-2050`); the step completes
   with the job's final status.
3. **Record outcome** (`workflow.rs:2424-2575`): `Completed` → step row
   `completed` + `step_completed` event; `Waiting` → timer row (if
   timer/window) + step row `waiting` + instance `waiting` + `waiting` event;
   `Failed` → step row `failed` (+ `next_attempt_at` if retryable) +
   `step_failed`/`step_retried` events. Each outcome is its own tx.

The module header comment and `docs/schema/05-workflow.md` describe this as
"one transaction per step". That is true **per phase**, not per whole step:
lock, execution, and outcome-recording are three transactions, and on
`Completed` the instance row itself is not even touched in the outcome tx
(status stays `running`, `current_step` stays the just-finished step until
the next step's lock tx or the terminal transition). A crash between execute
and record therefore leaves a `running` step with a stale lease — which is
exactly the window restart recovery handles (§2.4). Gate 1 closes the
remaining gap by putting the **container position advance in the same
transaction as the step-completion write** (§5.3).

The advance loop has a guard of **100 iterations per call**
(`workflow.rs:2307-2312`) — the plan §6 "Interpreter advance guard: existing
100 per call". A step that waits, fails retryably, or completes ends or
continues the loop as described; `advance_instance` is invoked from
`workflow.start` (`:3544`), the outbox consumer `apply_event` (`:2942`),
`start_from_eca` (`:3010`), `workflow.signal` (`:3647`), `workflow.advance`
(`:3808`, the manual RPC), `workflow.processTimers` (`:3100`), and
`workflow.checkStep` (`:3939`). All non-RPC callers ignore its error
(`let _ =`).

### 2.3 The actual execution-state representation — the readiness claim verified

The readiness report's description of `state_json` is **accurate**. It is
constructed identically at the two instance-creation sites:

- Event-triggered start, `start_from_event` (`workflow.rs:2806-2811`):
  `{input, triggerEvent: <full outbox envelope>, stepResults: {}, delegation: null, chainDepth: <causation-chain length>}`.
- Manual start, `start_instance` (`workflow.rs:3491-3495`):
  `{input, triggerEvent: null, stepResults: {}, delegation: <delegation_json>, uncertainSteps: [], chainDepth: 0}`.

Verified findings (§3.2 answers, code evidence only):

| Question | Answer (evidence) |
|---|---|
| Which fields are persisted? | The six keys above, in `workflow_instances.state_json` (`migrations.rs:2202-2219`). `current_step` is a separate column, not in the JSON. |
| Which fields are read during recovery? | Only `uncertainSteps` (`restart_recovery`, `workflow.rs:2662-2674`). `input`/`triggerEvent` are read during param resolution (`resolve_value`, `:1523-1600`); `delegation` by `load_delegation` (`:1360-1370`). |
| Are `stepResults` ever written? | **No.** The only occurrences in `workflow.rs` are the two initialisers. Nothing reads `stepResults` either. |
| Is state versioned? | **No.** No `version`/`schemaVersion` key inside `state_json`. `schema_version` exists only on `workflow_definitions` (Phase 1: 0 legacy / 1 canonical `molecule-flow/1`); never on instances or state. |
| Is step execution transactional? | Per phase, not per step (§2.2). Three transactions per step. |
| Can a restart resume an interrupted workflow? | **Only via human intervention.** `restart_recovery` quarantines; it never advances (§2.4). |
| Can completed steps execute twice? | Not through `advance_instance`: the next-step scan skips `completed`/`skipped` rows. But there is **no uniqueness constraint** on `(instance_id, step_key)` in `workflow_steps` (only a non-unique index, `migrations.rs:2236`) — the single-writer property rests entirely on serialized RPC, not on the schema. |
| Can a partially executed action be distinguished from an unstarted one? | **Only coarsely.** `running` + expired lease ⇒ "started, outcome unknown" (`state-check` + `uncertainSteps`). There is no per-attempt external-acknowledgement record: `relay.job.submit` is synchronous, so "partially executed" means "the job may have completed on the device while the outcome write never landed". No `uncertain` outcome exists in `StepOutcome` (`Completed | Waiting | Failed`, `workflow.rs:1727-1741`). |

Step results survive only as the `output_ref` **detail string** on the
`workflow_steps` row (e.g. `"sla.evaluate: 2 target(s)"`, `"timer fired at …"`,
`"signal 'x' received"`). `output_ref` is **write-only**: it is never read
back into execution — only surfaced in `step_json` (`workflow.rs:1271`) for
display. `input_ref` is never written at all (always NULL). Parameter
resolution (`resolve_value`, `workflow.rs:1523-1600`) resolves only
`$input.*` paths and six fixed `{{…}}` substitutions (`entity.id`,
`entity.type`, `trigger.event_id`, `correlation_id`, `aggregate.id`,
`instance.id`). `{{steps.<key>.output}}` references are **validated at save
time** (`step_reference_keys`, `:806-844`) but **never resolved at dispatch**
— they pass through unresolved. A `wait.signal` step's payload is stored in
`workflow_signals` (`consumed = 1` immediately) and never copied into step
output or state: signal payloads do not flow into subsequent steps today.

Instance and step statuses are **plain TEXT strings**; no status enum exists
in `workflow.rs`. Terminal instance statuses are `completed | failed |
cancelled` (`is_terminal_status`, `workflow.rs:344-346`). Observed step
statuses: `pending`, `running`, `waiting`, `completed`, `failed`,
`state-check`. `skipped` is **checked** (`workflow.rs:2334`) but **never
assigned anywhere** — a dead status value the new design must either adopt
(for untaken branches) or remove.

### 2.4 Restart recovery today — quarantine, never resume

`restart_recovery` (`workflow.rs:2621-2734`) runs at `Engine::open`
(`rust/src/engine.rs:380`), after migrations and after the instance id is
known, before the DEK is loaded. A recovery failure aborts startup ("a
half-recovered workflow store must not serve requests").

Behaviour, verified:

1. Scans instances with `status IN ('running', 'waiting')`, oldest first.
2. For each, finds steps with `status = 'running'` and
   `(lease_expires_at IS NULL OR lease_expires_at < now)` — a stale lease.
   An instance with no stale step is left **exactly as-is** (`continue`):
   a cleanly waiting instance survives a restart untouched (status `waiting`,
   step row `waiting`, timer row intact).
3. For a stale step: in one `SAVEPOINT wf_recovery` transaction it flips the
   step to `state-check` (lease cleared), appends the step key to
   `state_json.uncertainSteps` (deduplicated), emits
   `molecule.workflow.resumed_after_restart`, and audits. A second recovery
   run is a no-op.
4. It **never advances** the instance. `advance_instance` then refuses to
   proceed past a `state-check` step until a human resolves it with
   `workflow.checkStep` (`:3826-3940`): outcome `completed` (operator
   confirms the effect landed), `failed` (fails the instance, runs
   compensation), or `retry` (resets the row to `pending`, `attempt = 0` —
   a full attempt-budget reset, not a resume).

The only recovery test is
`restart_recovery_expires_stale_lease_and_marks_state_check`
(`workflow.rs:4822-4897`). No test covers retry/backoff timing, timer firing,
`workflow.cancel`, compensation execution, or multi-step advance-to-completion
in the happy path (see §2.8).

### 2.5 Timers, signals, outbox, cancellation, compensation — verified behaviour

- **Timers** (`workflow_timers`, `migrations.rs:2237-2244`; `processTimers`,
  `workflow.rs:3028-3110`): a **manual** Admin RPC (`workflow:manage`),
  limit default 100 clamped 1–1000. It marks due timers `fired = 1`,
  completes the waiting step in the same tx, emits `timer_fired`, then calls
  `advance_instance` (error ignored). A `wait.timer`/`wait.window` step
  creates its timer row in the same tx as the waiting transition
  (`purpose = "timer:<stepKey>"` / `"window-open:<stepKey>"`).
  There is **no sweep**: `processTimers` and `itsm.outbox.dispatch`
  (`rust/src/events.rs:1442`) are manual RPCs invoked only from UI buttons
  (`src/renderer/pages/WorkflowInstances.tsx`, `src/renderer/pages/Outbox.tsx`).
  The engine main loop is a stdin NDJSON poll loop (`rust/src/main.rs:152`)
  with no background thread; SIGTERM/SIGINT set a shutdown flag and the
  process exits — there is no shutdown hook that touches workflow state.
  A step mid-execution at SIGTERM dies mid-transaction; SQLite rolls the
  transaction back and the step is left `running` with its lease.
- **Signals** (`workflow_signals`, `migrations.rs:2245-2252`;
  `signal_instance`, `workflow.rs:3553-3647`): `workflow.signal`
  (`workflow:signal`) refuses terminal instances and non-`waiting`
  instances, finds the waiting `wait.signal` step by `signalName`, then in
  one tx inserts the signal row (`consumed = 1`), completes the waiting step
  (`output_ref = "signal '<name>' received"`), emits `signal_received`,
  and advances. Signals for a step that is not currently waiting are
  refused — there is no signal buffering for future steps.
- **Outbox**: one writer (`enqueue_event_for_actor_with_envelope`,
  `rust/src/itsm.rs:601-647`): fail-closed registry check, `validate_payload`,
  insert into `itsm_outbox` as `pending`, one `event_deliveries` row per
  consumer (`ensure_deliveries`, `events.rs:1310-1323`). Consumers include
  `workflow` (`CONSUMER_WORKFLOW`, `workflow.rs:108`);
  `process_delivery` (`events.rs:1347`) drives `apply_event`. Delivery
  backoff is exponential with deterministic jitter, capped at 60 s
  (`events.rs:1330-1345`); `MAX_DELIVERY_ATTEMPTS = 10` (`events.rs:60`);
  terminal errors dead-letter immediately. Workflow events are emitted
  **inside the caller's transaction** (`emit_workflow_event`,
  `workflow.rs:403-427`), so a rollback removes the event. Audit rows are
  written **outside** the tx (`let _ = engine.audit(…)`) and are silently
  dropped on refusal — 177 such call sites (Phase 1 report §3 item 10).
- **Cancellation** (`cancel_instance`, `workflow.rs:3654-3695`):
  `workflow.cancel` (`workflow:manage`) requires a reason of 1–500 chars,
  refuses terminal instances, and in one tx sets the instance `cancelled`
  (+ event + audit). **Gap (verified):** cancel touches only the instance
  row. A step left `running` with a lease at cancel time stays `running`
  forever, because `restart_recovery` only scans `running`/`waiting`
  instances — a cancelled instance's stale step is never moved to
  `state-check`. There is no `terminate`/`abort` API.
- **Compensation** (`run_compensation`, `workflow.rs:2181-2229`;
  `fail_instance`, `:2234-2267`): **compensation does auto-run** — it is a
  real execution path, not just a declared field (this corrects the readiness
  report, §2.6). On instance failure, the definition's `compensation` steps
  run through the same `execute_step_action` (same permission/NEVER checks),
  bracketed by `compensation_started` / `compensation_completed` events
  (`outcome: "completed" | "partial"`, `failedSteps` count). **Gap
  (verified):** compensation steps get **no `workflow_steps` rows** — outcomes
  are only collected into the event payload. A crash mid-compensation loses
  which compensation steps ran; compensation is not resumable. The only seed
  with non-empty compensation is `wf-failed-verification-recovery`, whose
  compensation contains a `human.task` step that always refuses
  (`UNSUPPORTED_CAPABILITY`), so its compensation can only ever be
  `partial`. `human.task` has no queue; it fails the instance (after
  compensation) rather than waiting. There is no `wait_approval` action type
  anywhere in the engine.
- **Retry**: per-step, lazy, exponential backoff (`retry_delay_secs`,
  `workflow.rs:2128-2131`: `2^(attempt-1)` seconds, capped at
  `RETRY_BACKOFF_CAP_SECS = 60`, `:124`). `maxAttempts` default 3, validated
  1–10 at save (`:572-580`), stored on the step row. Only transient/infra
  failures are retryable (`failed_from_api`, `:1746-1765`: `ValidationFailed |
  PermissionDenied | UnsupportedCapability | Conflict` are not retryable).
  On retryable failure with attempts left, the row stays `failed` with
  `next_attempt_at`, events are emitted, and `advance_instance` **returns
  immediately** — nothing re-invokes it automatically. The retry happens only
  on the next explicit `advance_instance` call. There is no automatic
  retry sweeper.

### 2.6 Corrections to earlier documents (evidence-based)

| Earlier claim | Correction (evidence) |
|---|---|
| Readiness report: "compensation is declared in the definition schema but never auto-run" | **Wrong.** `fail_instance` calls `run_compensation` (`workflow.rs:2250`); compensation steps execute through `execute_step_action`. What is true is that compensation outcomes are not persisted as rows (§2.5). |
| Readiness report Gate 1 line numbers (`workflow.rs:2254-2263` for state construction, `:2472` for `processTimers`, `:1845` for the idempotency key) | Stale after Phase 1 (+997 lines in `workflow.rs`). Current: state construction `:2806-2811` / `:3491-3495`; `processTimers` `:3028`; idempotency key `:2402`. |
| Phase 1 report §3 D-7: caps "depth 12 (inherited), 1,000 loop iterations (inherited), 5,000 steps/instance (inherited), 2,000 log entries (inherited), 4,000-char outputs (inherited)" | **Not enforced in code.** No nesting-depth, loop-iteration, per-instance-step-count, log-entry, or log-size constant exists anywhere in `workflow.rs` or `events.rs` (verified by grep). The only depth constant is `events::MAX_CHAIN_DEPTH = 5` (`events.rs:64`) — a causation-chain limit, not a definition-nesting limit. These caps are plan values awaiting Phase 2 enforcement (§8). |
| Phase 1 report §11 / `secret_scan.rs:40-43`: "dispatch refuses `$secretRef` fail-closed (see `workflow::validate_steps`)" | **Not implemented.** `validate_steps` → `scan_json` *allows* the sanctioned `{"$secretRef": "<name>"}` form, and a repo-wide grep finds `$secretRef`/`SECRET_REF` only in `secret_scan.rs` and two tests (`workflow.rs:4591`, `:4605`). No dispatch-time check exists; `resolve_value` passes objects through unchanged, so a `$secretRef` object would reach the action handler as a literal object. No resolver exists in Phase 1. Gate 1 records this as open decision OD-6 (doc E) and the state design treats references as unresolvable names until Gate 2/Phase 2. |
| `docs/schema/05-workflow.md` (and the `workflow.rs` header): "state transition + event + audit row in one transaction per step" | True per **phase**, not per whole step (§2.2). Audit is outside the tx. |
| Readiness report Gate 2: "Relay retry mints a new job" | True, and unchanged; the per-attempt key is `wf-step:{instance}:{step}:{attempt}` (`workflow.rs:2402`). Gate 2 owns the stable logical-operation identity. |

### 2.7 Definition validation and catalogue (Phase 1) — what Gate 1 inherits

- Catalogue: `workflow_catalogue` table, one deterministic seed row, version 1
  (`MIGRATION_V24_SQL`, `migrations.rs:3433-3440`); `workflow.catalog.get`
  (`workflow.rs:1040-1045`, `workflow:read`) returns it verbatim. Contents:
  13 actions (each `version: "1.0.0"`), 13 NEVER entries, **3 control steps**
  (`wait.signal`, `wait.timer`, `wait.window` — the *wait* actions, not
  containers), 4 trigger types (`event`/`manual` supported,
  `schedule`/`webhook` `supported: false`), 9 expression operators
  (`== != contains in exists > >= < <=`), 4 Relay capabilities.
- Validation entry points: `validate_step` (`:540`), `validate_steps`
  (`:655`), `parse_steps_json` (`:892`), `build_stored_definition`
  (`:1057`); there is **no `validate_definition` function**. Enforced:
  canonical envelope (`molecule-flow/1`, schemaVersion 1), strict step keys
  for canonical saves, NEVER list (save + dispatch, defence in depth),
  unknown action types refused, `maxAttempts` 1–10, params must be an object
  and are secret-scanned (keys AND values, recursive), `relay.job.submit`
  must name a Relay capability, `actionVersion` pins checked against the
  catalogue **at save time only** (dispatch does not re-check pins),
  duplicate keys refused across steps + compensation, `{{steps.<key>.output}}`
  / `{{steps.<key>.item}}` references must name existing keys. Caps enforced:
  256 KiB definition (`MAX_DEFINITION_BYTES`, `:531`, enforced `:659-663`),
  500 steps (`MAX_DEFINITION_STEPS`, `:533`, enforced `:758-761`).
  **Not scanned:** `trigger_json` (shape/registry/condition only) and the
  definition `name`. **No nesting-depth cap exists** — there is no container
  type to nest.
- **Control steps are catalogue data only.** `validate_step` refuses any
  action type not in the 13 `SUPPORTED_ACTION_TYPES` (`workflow.rs:128-144`);
  `control.condition`, `control.loop`, `control.parallel`,
  `control.set_variable` are not members. A definition containing one is
  refused at save time as "unknown action type". The plan (§4.2) requires
  `control.condition`, `control.loop`, `control.parallel`,
  `control.set_variable`, `control.wait_signal`, `control.wait_approval`,
  `control.wait_timer`, `control.wait_window`. Gate 1 must therefore define
  how control steps become valid definition content (§4) — they cannot
  simply be added to `SUPPORTED_ACTION_TYPES`, because they are not actions
  executed through an engine operation; they need a distinct step kind.
- Expression evaluator: `eval_condition` (`rust/src/events.rs:2051-2110`)
  supports 9 operators (`==`, `!=`, `<`, `<=`, `>`, `>=`, `in`, `contains`,
  `exists`) plus `all`/`any`/`not` combinators. The plan (§5.2) wants 18:
  `starts_with`, `ends_with`, `matches`, `not_in`, `missing`, `is_empty`,
  `is_true`, `is_false`, `changed` are all missing. This is Gate 4's
  conformance fixture; Gate 1 needs only the branch-decision persistence
  contract (§4.2), not the operator set.
- Seeds: 9 workflows (`MIGRATION_V16_SQL`, `migrations.rs:2280-2288`), all
  version 1, plus v22 version-2 rows for the two relay seeds
  (`:3409-3414`, `capability: config.backup`). After v24 every seed row
  carries `schema_version = 0` (legacy, grandfathered). Both relay seeds use
  kebab-case keys. `wf-approval-escalation` already uses a `wait.timer` step
  (`durationSeconds: 3600`) — the only seed that waits on a timer.
- JSON-RPC surface (16 `workflow.*` methods, `rust/src/handlers.rs:318-334`,
  `:950-1047`): `definition.create/update/list/get/enable/disable`,
  `catalog.get`, `start`, `signal`, `cancel`, `describe`, `getInstance`,
  `listInstances`, `advance`, `processTimers`, `checkStep`. Permissions:
  `workflow:read`, `workflow:manage`, `workflow:signal`
  (`workflow.rs:95-97`). `workflow.start` is the only entry point that
  advances synchronously in the same call; event-triggered starts advance
  from the outbox consumer afterwards.

### 2.8 Test coverage relevant to this gate

`mod tests` in `workflow.rs` (`:3967-5084`): 24 tests. The only
restart/recovery unit test is
`restart_recovery_expires_stale_lease_and_marks_state_check`
(`:4822-4897`). The 8 workflow integration tests
(`rust/tests/workflow_step14_tests.rs`, real engine binary over stdio) cover
more than the unit tests: `workflow_start_signal_cancel_happy_path` (:420),
`workflow_timer_fires_via_process_timers` (:484),
`workflow_restart_recovery_marks_state_check_not_blind_retry` (:711),
`workflow_idempotent_start_and_replay_safety` (:362), plus seed/permission/
NEVER-list/relay/definition-versioning tests. `scripts/step14-verify.mjs`
covers the signal happy path and wrong-signal refusal (:205-229), timer
firing (:253), and restart recovery including second-restart idempotence.
**Still no test covers:** retry/backoff timing or attempt exhaustion,
compensation execution (success or partial), multi-step
advance-to-completion in the happy path, duplicate `workflow.advance`
calls, a second engine open over the same database, a timer firing across a
restart (a due timer surviving shutdown is untested; only the stale-lease
path is), or relay-job recovery after a mid-flight engine restart. Gate 1's
acceptance criteria (§11) therefore require new tests; they are specified
here, not written (no implementation is authorized).

## 3. Architectural objectives — how this design meets them

| Objective (prompt §4) | Design answer (where specified) |
|---|---|
| Durable execution (§4.1) | Every execution transition is a durable row transition + outbox event in one SQLite tx (§5.3). Containers, loops, branches, waits, and compensation all have rows; nothing execution-critical lives only in memory or in a JSON blob. |
| Deterministic recovery (§4.2) | Explicit node statuses (§5.1, doc B) distinguish completed / not-started / started-unfinished / uncertain / retryable / needs-human. Recovery is a fixed algorithm (doc D), never "restart from step zero". |
| Explicit state transitions (§4.3) | One state machine per node kind with a transition table each (doc B). No status is inferred from a missing field. |
| Backward compatibility (§4.4) | Four versions kept separate and recorded per instance (§6): definition `schemaVersion`, catalogue version, execution-state schema version (`execStateVersion`), interpreter version. Legacy v0 state is recognized and lazily converted (§8). |
| Local-first (§4.5) | SQLite only; no new process, thread, lock service, or mandatory transport. Kafka stays optional outbound; recovery never depends on it. |

## 4. Container execution model (proposed)

### 4.1 The canonical definition tree (what Phase 2 will validate)

A canonical `molecule-flow/1` definition's `steps` array becomes a **tree**,
not a flat list. Each node has a stable `key` (strict charset for new
definitions, Phase 1 rule unchanged) and a `type`. Two disjoint node kinds:

- **Action nodes**: the 13 existing action types plus the two Phase 6 actions
  (`cmdb.ci.list`, `itsm.incident.create`). Executed through existing engine
  operations, exactly as today.
- **Control nodes**: `control.condition`, `control.loop`, `control.parallel`,
  `control.set_variable`, `control.wait_signal`, `control.wait_approval`,
  `control.wait_timer`, `control.wait_window` (plan §4.2). These are **not**
  action types and must not be added to `SUPPORTED_ACTION_TYPES`: they name
  no engine operation and hold no permission. They are a distinct step kind,
  validated by a separate control-node validator (new code in Phase 2) that
  checks child structure, branch labels, loop bounds, and reference
  namespaces. The catalogue must list them in a `controlSteps` section
  distinct from `actions` (it already lists the three wait actions there —
  those three are both actions *and* control nodes today; the design keeps
  them as actions for backward compatibility and adds the five new control
  types as control-only).

A control node carries its children **inline** in the definition JSON:

```json
{"key": "check_region", "type": "control.condition",
 "condition": {"field": "trigger.payload.region", "op": "==", "value": "eu"},
 "then": [ {"key": "eu_backup", "type": "relay.job.submit", "params": {"capability": "config.backup"}} ],
 "else": [ {"key": "skip_note", "type": "notification.send", "params": {}} ]}
```

**Why inline children, not references:** the definition is a versioned,
self-contained document; inline children make the tree addressable by a
stable **node path** (`steps.check_region.then[0]`), make validation a single
tree walk, and make the execution state a mirror of the same tree (§5.1).
Rejected alternative: children as separate top-level steps with `parent`
pointers — it duplicates the flat-list problems (ordering ambiguity, dangling
references) and makes the 500-step cap count children inconsistently. The
tree is the plan's own requirement ("Containers must have a clearly defined
canonical tree representation", plan §4.2).

**Minimum v1 container set.** The plan lists eight control types, but Gate 1
does not require all eight in Phase 2. The minimum state model that safely
supports the approved v1 capabilities is: `control.condition`,
`control.loop`, `control.set_variable`, and the three existing waits
(`wait.signal`/`wait.timer`/`wait.window`, already implemented as actions).
`control.parallel` and `control.wait_approval` are designed here (§4.4, §4.6)
but their *implementation* may be deferred within Phase 2 if the review
decides: the state model already accommodates them, so deferring execution
costs no redesign. `control.wait_approval` additionally depends on the
Phase 3 `workflow_approvals` table (OD-1) and must not be implemented as a
bare `wait.signal` alias.

### 4.2 Sequential and conditional execution

**Sequential.** The execution position inside any container is a persisted
**child index** (`nextChildIndex`) on the container's runtime node — the
"program counter". The next executable node is `children[nextChildIndex]`.
Completion of a child advances the index **in the same transaction** as the
child's completion write (§5.3), so the position can never disagree with the
child records. A crash between action completion and outcome recording is
handled exactly as today: the child stays `running` with a stale lease and
goes to `state-check` (§2.4, extended to container children in doc D).
Duplicate execution is prevented by the same rule as today (a `completed`
child is never re-selected) **plus** the schema-level guard the current code
lacks: a `UNIQUE (instance_id, node_path)` constraint on the execution-node
table (doc C §3), so even a double-invoked advance cannot insert a second
row for the same node.

**Conditional.** A `control.condition` node evaluates its condition **once**,
at first execution, using the Gate 4 evaluator (plan §5) over the instance's
inputs and already-completed step outputs. The decision is committed as a
**branch-decision record** in the same transaction as the condition node's
transition to `running`: the condition expression, the selected branch
(`then`/`else`), and a **snapshot descriptor** of the values the decision
depended on — the referenced paths plus a SHA-256 hash of their resolved
values, not the values themselves (doc C §4.3). Rationale: persisting full
values would duplicate potentially large inputs and could smuggle
secret-adjacent data into state; a hash lets a later audit prove *what* was
decided on without re-storing it, and the values themselves remain available
from the (immutable) instance input and step-output records. Recovery **never
re-evaluates** the condition: it reads the persisted decision and resumes
inside the selected branch. If referenced values are missing or invalid at
evaluation time, the condition node fails closed with
`CONDITION_EVAL_FAILED` (retryable: false) — there is no default branch, and
a missing value never silently selects `else`. The untaken branch's nodes are
recorded as `skipped` (adopting the currently dead `skipped` status, §2.3)
so the execution history shows the whole tree, not just the taken path.

### 4.3 Loop execution

A `control.loop` node iterates over a **materialised item list**. The list is
resolved once at loop entry (from `inputs.*`, a step output, or a literal
array) and stored as an **item-key list** — the stable identity of each item
(e.g. a device id, a change id), not the item payloads. Item payloads stay
where they came from (instance input / step output records); the loop record
holds keys only. Rationale: payloads can be large (a 1,000-item CMDB list)
and may contain secret-adjacent fields; keys are small, stable, and
sufficient for resume and audit.

Loop runtime node fields (full schema in doc C): `iterationIndex` (next
iteration to start, 0-based), `completedIterations`, `currentItemKey`,
per-iteration outputs keyed by `(stepKey, iterationIndex)` (plan §4.3) as
**iteration rows** in the execution-node table — never as a growing JSON map
inside one row. Each iteration is a child execution scope: the loop body's
nodes execute under the path
`steps.<loopKey>.iterations[<n>].steps.<childKey>`, so nested loops and
same-key children in different iterations are distinct nodes with distinct
rows.

- **Iteration identity:** `(instanceId, loopNodePath, iterationIndex)`.
- **Checkpoint:** after each iteration completes, the loop node's
  `iterationIndex` increments and `completedIterations` increments in the
  same transaction as the last body-child completion. A crash mid-iteration
  leaves the current iteration's nodes in their own states; recovery resumes
  inside that iteration at its persisted child index (§5.3, doc D).
- **Crash after an iteration completed but before the next began:** impossible
  to observe as a distinct state — the iteration-completion write *is* the
  "next began" marker, because `iterationIndex` advances in the same tx.
- **Maximum iterations:** 1,000 (plan §6), enforced at runtime: before
  starting iteration `n`, the interpreter checks `n < 1000` and the
  per-instance executed-step counter (§8.1); exceeding either fails the loop
  with `LIMIT_EXCEEDED` (retryable: false). The item list itself is capped by
  the definition-size cap at authoring time and by a runtime check that the
  materialised key list does not exceed 1,000 entries.
- **Empty loops:** an empty item list completes the loop immediately with
  zero iterations; the loop node records `completedIterations: 0`,
  `emptyInput: true`, so the history distinguishes "loop ran over nothing"
  from "loop never ran".
- **Large loop inputs:** keys only (§4.3 intro); a runtime cap on the
  materialised key list (1,000) bounds memory; the interpreter must not hold
  the full item payloads in memory — it re-resolves the current item's
  payload from its source record on demand.
- **Nested loops:** supported to the nesting-depth cap of 12 (§8.1); inner
  loops are ordinary child nodes of the outer iteration scope.
- **Failure handling:** default policy is **fail-fast** (recommendation, open
  decision OD-2 in doc E): a failed iteration fails the loop, which fails
  the instance (after compensation). A per-loop `continueOnError: true`
  flag is *not* in v1 — it is deferred because it complicates the
  keyed-output contract (failed iterations would need a defined output
  shape). A failed iteration's completed sibling iterations keep their
  outputs.
- **Cancellation:** cancelling the instance marks the loop and its current
  iteration `cancelled`; completed iterations keep their records; the loop
  never resumes after cancellation (§7, doc B).

### 4.4 Parallel execution

Branches are sibling container nodes under `control.parallel`, each with a
stable branch name (`key`). Outputs are a **keyed map by branch name**
(plan §4.4), never an array; branch results are stored as branch rows, one
per branch, each with its own status and output reference. `failFast`
defaults to `true` (plan §6).

**Execution mode (recommendation): interleaved, single-threaded.**
The engine is synchronous with serialized RPC and no background thread
(§2.5). True concurrent branch execution would require threads or a second
runtime — both out of scope for v1 and contrary to the approved
single-engine model. Phase 2 therefore executes branches **interleaved**:
within one `advance_instance` call, the interpreter advances each
non-terminal branch by at most one step per round-robin pass, respecting the
100-step advance guard; a branch that waits yields its turn; the parallel
node completes when all branches are terminal. This preserves the full
§4.4 output contract (keyed map, partial results, `failFast`, cancellation)
with the existing execution machinery, and keeps every branch transition
durable per §5.3. The design records `executionMode: "interleaved-v1"` on
the parallel node so a future concurrent executor can distinguish v1
histories. Rejected alternative: sequential branch-by-branch — simpler, but
a waiting branch (timer/signal) would stall all later branches for the whole
wait, and a long branch would starve the rest; interleaving costs one
round-robin loop and no new machinery. Rejected alternative: threads inside
the engine — contradicts the approved architecture (single SQLite connection,
serialized RPC) and would need a locking design this gate does not attempt.

**`failFast: true`:** a branch failure records a cancellation *request* on
each remaining eligible branch (`cancellationRequested: true` with
timestamp); branches already terminal are untouched; branches in-flight are
**not** assumed cancelled — their side effects are uncertain and go through
the same state-check/reconciliation path as any interrupted step (Gate 2).
Completed branch outputs remain available. The parent reports failure.
**`failFast: false`:** all eligible branches run to a terminal state; every
branch result is retained; the parent status follows the documented
aggregation policy: `completed` iff all branches completed, otherwise
`failed` with `failedBranches: [<names>]`. **No branch result may disappear
because another branch failed** — this is enforced by storing branch outputs
as rows, not by overwriting a single parent output.

**Maximum 8 parallel branches** (plan §6), enforced at definition validation
(children count of a `control.parallel` node) and re-checked at runtime.

### 4.5 Nested containers

Stable identity is the **node path**: the definition tree address of a node
(`steps.<key>` for top-level nodes, `steps.<loopKey>.iterations[17].steps.<childKey>`
for loop-body nodes, `steps.<condKey>.then[0]` for branch nodes). Node paths
are stable across restarts because the definition version is immutable and
pinned per instance. Parent-child relationships are derived from the path —
no separate parent pointer is stored, so a path can never disagree with the
tree.

**Representation comparison (prompt §5.4):**

| Model | Verdict |
|---|---|
| Recursive JSON state (one versioned `state_json` holding the whole container tree) | Rejected as the authority. One corrupt or oversized blob loses everything; every step rewrites the whole blob (write amplification); no indexed recovery queries; the 256 KiB definition cap has no analogue for state, so a 1,000-iteration loop's state grows without bound inside one row. It is acceptable only as a *derived snapshot* (§6). |
| Flat normalized execution records (one row per runtime node) | **Recommended as the authority** (§6). One row per node; per-row atomic transitions; indexed queries for recovery (stale leases, waiting nodes, uncertain nodes); bounded writes (one row per transition); corrupt rows are detected per-row and quarantined without losing siblings. Cost: more tables and join-heavy reads — acceptable at this scale (≤5,000 nodes per instance). |
| Hybrid (normalized rows authoritative + versioned JSON snapshot as a derived cache) | **Recommended overall.** The snapshot gives O(1) resume load and preserves the existing `state` API shape; rows are the authority and the snapshot is rebuildable from them. The dual-write cost is one extra UPDATE per checkpoint inside the same tx. |

**Completion propagation:** a container completes when its `nextChildIndex`
reaches its child count (sequential/condition) or all children are terminal
(loop: iterations exhausted; parallel: all branches terminal). Completion is
recorded bottom-up: the child's completion tx advances the parent's position
(§5.3), and the parent's own completion is a separate row transition in the
same advance pass. **Error propagation:** a child failure fails its container
(fail-fast default), which fails its parent, up to the instance — unless a
containing `control.condition`/`loop` node defines an error boundary (see
§4.6). **Restart behaviour:** the interpreter reloads the node tree from
rows, finds the deepest non-terminal leaf position, and resumes there (doc D).
**Maximum nesting depth 12** (plan §6), enforced at definition validation
(tree walk) and re-checked at runtime (path depth of any node).

### 4.6 Error-handling containers and compensation boundaries

There is no separate `control.try` type in the plan's v1 set. Error handling
is expressed with the existing primitives plus one rule:

- A `control.condition` node whose `condition` is an **error predicate**
  (`onError` branch) is *not* in v1; instead, error handling uses the
  instance-level compensation list (existing, §2.5) and the per-step retry
  policy. This is deliberate: inventing a try/catch container before the
  basic container model is proven would double the state machine for a
  feature no seed workflow needs.
- **Compensation boundaries:** compensation is a **separate execution phase**,
  not a container. It runs after the instance fails (existing behaviour) and
  is recorded with the same durable node rows as normal execution — fixing
  the current gap (§2.5) where compensation outcomes exist only in an event
  payload. The compensation phase has its own lifecycle
  (`not_started → running → completed | partial | failed`, doc B) and its
  own position pointer, so a crash mid-compensation resumes from the first
  uncompleted compensation step. Compensation steps are ordinary action
  nodes; each one's outcome is `completed` / `failed` / `state-check`
  exactly like a normal step. **Compensation cannot be assumed to reverse an
  external side effect:** a compensation step is an action that *requests* a
  compensating change (e.g. restore a backup, send a notification); whether
  the external system applied it is subject to the same uncertainty as any
  action (§7, Gate 2). The instance's terminal status after compensation is
  `failed` regardless of compensation outcome; the compensation outcome
  (`completed`/`partial`/`failed`) is recorded alongside it, never as a
  substitute for it. A compensation step that refuses (e.g. `human.task`)
  ends the phase as `partial` — recorded, never silent (existing behaviour,
  now durable).

## 5. Execution-state schema (summary — full schema in doc C)

### 5.1 Recommended storage: hybrid — normalized rows authoritative, versioned JSON snapshot derived

**Authoritative persistent state** (new tables, migration in Phase 2 —
*not* authorized by this gate; the migration number is rechecked at
implementation start per OD-8, v23 is reserved for issue #9):

- `workflow_instances` (existing, extended): adds `exec_state_version`
  (INTEGER, 0 = legacy flat state, 1 = Gate 1 model), `engine_version`
  (TEXT, the interpreter build that wrote the state), `owner_token` +
  `lease_expires_at` (instance-level lease, §7), `executed_steps` (counter
  for the 5,000 cap), `compensation_phase` (TEXT) + `compensation_position`
  (INTEGER). Existing columns unchanged.
- `workflow_exec_nodes` (new): one row per runtime node — instance, node
  path, kind (`action` / `condition` / `loop` / `parallel` / `set_variable` /
  `wait`), status, attempt, max_attempts, next_attempt_at, idempotency key
  (per-attempt, existing scheme), lock owner + lease expiry, input ref,
  output ref (detail string, scanned — §9), error code, iteration index,
  branch decision (FK to branch-decision record, null for non-conditions),
  parent path (denormalised for indexed queries), `state_version` per row.
  `UNIQUE (instance_id, node_path)` — the schema-level duplicate guard §4.2
  calls for. This table **absorbs and extends** `workflow_steps`: the
  existing `workflow_steps` rows remain readable for history, and Phase 2
  migrates their content into `workflow_exec_nodes` lazily (§8) rather than
  rewriting history. (Whether to extend `workflow_steps` in place or create
  the new table is open decision OD-4 in doc E; the recommendation is a new
  table, because `workflow_steps` has no container/iteration/branch columns
  and its `step_key` uniqueness assumption does not hold for iteration
  scopes.)
- `workflow_branch_decisions` (new): one row per condition evaluation —
  instance, node path, condition expression (as authored), selected branch,
  referenced paths, input hash (SHA-256), evaluated-at timestamp.
- `workflow_loop_items` (new, or columns on the loop node row — see doc C):
  the materialised item-key list per loop node, one row per item key with
  its iteration index and status, so a 1,000-item loop does not inflate a
  single row.

**Derived state:** `state_json` gains `execStateVersion: 1` and becomes a
**rebuilt snapshot** (instance input, trigger event, delegation, uncertain
nodes, current position summary, checkpoint marker). It is rewritten from
the rows inside the same tx as each checkpoint, and is *never* read as the
authority during recovery: if the snapshot disagrees with the rows, the rows
win and the snapshot is rebuilt. If the snapshot JSON is corrupt, recovery
rebuilds it from rows and continues. This keeps the existing
`instance_json().state` API shape working while removing the blob as a
single point of failure.

**Ephemeral in-memory data:** the resolved item payload for the current
iteration, the in-flight action call's local variables, and the evaluator's
working set. None of it is needed for recovery; all of it is re-derivable
from rows + definition + input records.

**External operation state:** Relay job ids, change ids, approval ids, and
their final statuses live in their own tables (`relay_jobs`, ITSM tables),
referenced by id from node rows — never copied into execution state beyond
the id and a status code. Reconciliation (Gate 2) queries the source system
by id.

**Audit history:** the hash-chained audit table and the outbox remain the
append-only history. Execution rows are *current* state, not history; the
event stream (`molecule.workflow.*`) is the durable log of transitions.

**Binding to the exact definition version:** unchanged from today — the
instance pins `definition_id` + `definition_version` (immutable rows), and
every node path is resolved against that version's `steps_json` at load
time. A definition update mints a new version; running instances are never
re-pointed.

### 5.2 What the snapshot contains (v1 shape)

`state_json` v1 (full JSON in doc C §2): `execStateVersion: 1`,
`format: "molecule-flow/1"`, `definitionVersion`, `catalogueVersion`,
`input`, `triggerEvent`, `delegation`, `uncertainNodes: []` (replaces
`uncertainSteps`, which becomes a legacy alias),
`currentPosition: {"nodePath": …, "kind": …}`,
`checkpoint: {"seq": n, "at": "…", "reason": "step_completed"}`,
`executedSteps: n`, `compensation: {"phase": …, "position": n}`.
`stepResults` is **removed** (it was never written; doc C records the
removal as a breaking-but-safe change to a field no reader used).
`chainDepth` is kept (existing semantics).

### 5.3 Checkpointing and transactional correctness

**Checkpoint:** a checkpoint is created at every durable execution
transition: step lock, step completion/failure/wait, branch-decision commit,
iteration completion, loop entry/exit, container entry/exit, compensation
phase transition, and instance terminal transition. The checkpoint record is
the updated node row(s) + the instance position/counter update + the
snapshot rewrite + the outbox event row — all in **one** `in_tx` transaction
(the existing `in_tx` wrapper, `itsm.rs:488-502`).

**Atomic unit:** one node transition + its parent position advance + its
event. The parent position advance in the same tx as the child completion is
the change that closes the §2.2 gap: after the tx commits, "child completed"
and "parent advanced past the child" are simultaneously true; after a crash
before commit, both are false and the child is re-examined by recovery.

**Crash cases:**

| Crash point | Durable state afterwards | Recovery |
|---|---|---|
| Before lock tx commits | No step row (or `pending` row); nothing ran | Next advance re-selects the node |
| After lock, before/during action | Step row `running`, lease live then stale | `state-check` → human `checkStep` (Gate 2 reconciliation where verifiable) |
| After action completed, before outcome tx | Same as above — the external effect may have landed | Same as above; this is the irreducible uncertainty window (§7) |
| After outcome tx commits | Step `completed`, parent advanced, event in outbox | Next advance continues from the persisted position |
| Mid-compensation | Compensation position points at the first uncompleted compensation step | Compensation resumes there (§4.6) |
| During recovery itself | Recovery txs are atomic per instance (SAVEPOINT pattern, existing `restart_recovery`); a crash mid-recovery re-runs recovery idempotently | Recovery is idempotent by construction (doc D §3) |

**Duplicate invocations:** serialized RPC gives a single writer in-process.
Defence in depth: `UNIQUE (instance_id, node_path)` on the node table makes
a double-insert fail; the lock tx claims a node with
`UPDATE … WHERE status IN ('pending','failed') AND (lease expired or
unowned)` so a second advance racing the first cannot claim the same node;
`workflow.advance` is idempotent for a terminal instance (returns current
state). Outbox delivery dedup is unchanged (`UNIQUE (definition_id,
trigger_event_id)` on instances; `ensure_deliveries` INSERT OR IGNORE).

**Local vs external atomicity (stated plainly):** no SQLite transaction can
atomically commit an external Relay, ITSM, or network-device operation.
The design therefore never claims it. What the transaction guarantees is
*local* atomicity: the record of what was attempted, what was observed, and
where execution stands. The external effect's uncertainty is carried
explicitly as node status `state-check` / `uncertain` plus the Gate 2
reconciliation contract — never papered over by re-execution.

## 6. Versioning — four versions, never conflated

| Version | Where | Values | Who bumps it |
|---|---|---|---|
| Definition schema version | `workflow_definitions.schema_version` + `definition_json.schemaVersion` | 0 legacy, 1 canonical `molecule-flow/1` (Phase 1) | Definition authoring (Phase 1) |
| Catalogue version | `workflow_catalogue.version`, `definition.catalogueVersion` | 1 (Phase 1) | Catalogue seeding (future migration) |
| Execution-state schema version | `workflow_instances.exec_state_version` + `state_json.execStateVersion` | 0 legacy flat state, 1 Gate 1 model | The Phase 2 migration (lazy conversion, §8) |
| Interpreter/runtime version | `workflow_instances.engine_version` (new column) | Engine schema version at instance start (e.g. `24`); a semver may replace it when releases are versioned | Engine startup records it; resume refuses a state written by a *newer* interpreter (`engine_version > current`) with `UNSUPPORTED_STATE_VERSION` |

A fifth identifier, the **node-row `state_version`**, versions the per-row
shape (1 in v1) so a future row-shape change can be detected per row without
a whole-table migration. Definition, catalogue, execution-state, and
interpreter versions are independent: a v0 definition can run under the v1
interpreter (legacy execution path, §8), and a v1 definition can never run
under a pre-Phase-2 interpreter (its control nodes would fail validation —
they already do today, §2.7).

## 7. Concurrency and ownership

Approved model (unchanged): Electron main coordinates invocation, RPC
invocations are serialized, Rust is authoritative. The engine has one SQLite
connection and no background thread; there is no second writer in-process.
Ownership therefore protects against **restarts, stale processes, and future
multi-process/web deployments** — not against in-process races, which do not
exist.

- **Instance-level ownership:** each engine process mints an `owner_token`
  (UUID) at `Engine::open` and records it in the `settings` table. When an
  advance claims an instance, it writes `owner_token` + `lease_expires_at =
  now + 300 s` on the instance row (same tx as the first step lock). The
  lease is renewed on every advance call that touches the instance. Only the
  owner may advance; a non-owner advance attempt fails with
  `INSTANCE_LEASED` (and the caller may retry after expiry). This is new:
  today there is no instance-level lease at all.
- **Step/container-level ownership:** unchanged — `locked_by =
  "system:workflow"`, `lease_expires_at = now + 300 s` per node lock
  (`STEP_LEASE_SECS`). A node's lease is held only for the duration of its
  action call; it is cleared on outcome recording.
- **Stale leases:** a lease is stale when `lease_expires_at < now` (or NULL
  on a `running` node — a crashed lock, as today). Only stale leases may be
  reclaimed, and only by recovery (§5.3, doc D). A live lease is never
  pre-empted: a second engine process that finds a live lease must wait.
- **Duplicate RPC requests:** idempotent by construction — `start` dedups on
  `(definition_id, trigger_event_id)`; `advance`/`signal`/`processTimers`
  re-read the node rows and act only on the current status; the
  `UNIQUE (instance_id, node_path)` constraint rejects double-inserts.
- **Database contention:** single connection + WAL mode (`engine.rs:333`:
  `PRAGMA journal_mode=WAL`); `SQLITE_BUSY` on the single writer is a
  retryable transient, not a state error. No distributed lock service is
  introduced; SQLite is the ownership store, as required.
- **Multiple windows / processes:** multiple Electron windows share one
  engine process (one owner token); a second engine process over the same
  database file finds the first owner's live lease and refuses to advance
  instances (it may still serve reads). This is specified, not implemented,
  in Phase 2 — the lease columns and the refusal error are the whole
  mechanism.
- **Future web deployment:** the same lease columns apply; the web
  deployment's invoker (BLOCKER-4 decision, approved record §3.2) becomes
  another lease holder, not a second authority. No lease design change is
  needed for it.

## 8. Limits and pathological cases

### 8.1 Caps — plan values vs code (verified)

| Limit (plan §6) | Plan max | Code today | Enforcement point in this design |
|---|---|---|---|
| Workflow steps | 500 | ✅ Enforced (`MAX_DEFINITION_STEPS`, steps + compensation) | Validation (unchanged) |
| Nesting depth | 12 | ❌ Not enforced (no container type) | **Validation** (tree walk) + **runtime** (node-path depth check) |
| Loop iterations | 1,000 | ❌ Not enforced | **Runtime** (iteration counter, checked before starting iteration n) + validation (item-list cap) |
| Executed steps per instance | 5,000 | ❌ Not enforced | **Runtime** (persisted `executed_steps` counter on the instance row, incremented in the completion tx; checked before each node execution) |
| Parallel branches | 8 | ❌ Not enforced | **Validation** (children count) + runtime re-check |
| Maximum attempts | 10 | ✅ Enforced 1–10 | Validation (unchanged) |
| Default attempts | 3 | ✅ | Unchanged |
| Default action timeout | 300 s | ❌ No per-action timeout constant (only the 300 s step lease) | **Runtime** — open decision OD-3 (doc E): the step lease *is* the timeout in v1; a distinct action-timeout mechanism is deferred to Gate 2 |
| Step lease | 300 s | ✅ `STEP_LEASE_SECS` | Unchanged |
| Log output | 4,000 chars | ❌ Not enforced | **Persistence** (output detail truncated to 4,000 chars before write, scanned per §9) |
| Log entries per run | 2,000 | ❌ Not enforced | **Persistence** (event count per instance is bounded by the 5,000-step cap; a separate 2,000-entry log cap is deferred — see OD-8) |
| Definition size | 256 KiB | ✅ Enforced | Validation (unchanged) |
| Interpreter advance guard | 100/call | ✅ Enforced | Unchanged; applies per advance call across all containers (a 100-step pass may span several containers) |
| Regex length / template input | 500 chars / 200,000 chars (plan §5.5) | ❌ No regex support | Gate 4 (expression conformance fixture) |

**Where each limit is enforced** is the point of the table: validation
catches what can be known from the definition alone (steps, depth,
branches, size); runtime catches what depends on execution (iterations,
executed steps); persistence catches what depends on output volume. No cap
is enforced in the renderer — the engine enforces caps even if a malicious
client bypasses the renderer (plan §6).

**Discrepancy documented:** the Phase 1 report's D-7 claim that depth 12,
1,000 loop iterations, 5,000 steps/instance, 2,000 log entries, and 4,000-char
outputs are "inherited" is not backed by code (§2.6). This gate does not
rely on that claim; the caps above are specified here as new enforcement.

### 8.2 Pathological cases

| Case | Design response |
|---|---|
| Deeply nested containers (12 levels) | Validation refuses depth 13 at save; runtime re-checks node-path depth; Gate 5 structural test builds a 12-level definition |
| Nested loops | Each loop is an independent runtime node with its own iteration counters; inner-loop state is namespaced by the outer iteration path; depth cap applies to the combined path |
| Empty loops | Complete immediately with `completedIterations: 0`, `emptyInput: true` (§4.3) |
| Large loop inputs | Item keys only; 1,000-key cap; payloads re-resolved on demand, never held in memory (§4.3) |
| Repeated branch failures | Branch decision is persisted once; the condition is never re-evaluated, so a flapping external value cannot flip the branch on retry |
| Crash during every lifecycle transition | Each transition is one tx (§5.3 table); every crash point has a defined post-crash state (doc D §4) |
| Repeated restart | Recovery is idempotent: re-running it over already-recovered rows is a no-op (§2.4 pattern, extended in doc D §3) |
| Stale ownership | Only expired leases are reclaimable; live leases are never pre-empted (§7) |
| Large execution-state JSON | State is rows, not one blob; the snapshot is bounded (it holds a position summary, not iteration outputs); iteration outputs are rows (§5.1) |
| Corrupt checkpoints | Snapshot corruption → rebuild from rows; row corruption → quarantine that node (`state-check`) without losing siblings (doc D §5) |
| Missing historical definitions | Instances pin a definition version; if the row is absent (should be impossible — append-only), recovery quarantines the instance with `DEFINITION_UNAVAILABLE`, never deletes it (doc D §5) |
| Duplicate RPC requests | Idempotent handlers + unique constraints (§7) |
| Long-running actions | Step lease (300 s) bounds the lock; a long action that exceeds it is *not* killed (no async runtime) — it completes, and the outcome tx still records it; if the process died meanwhile, the node is `state-check` (§7, OD-3) |
| Interrupted approval waits | `wait_approval` nodes persist like `wait.signal` (waiting node + approval row in Phase 3); interruption leaves the node `waiting` with its approval row intact (doc D §4) |
| Uncertain external execution | Never blindly retried; `state-check` + human `checkStep`, with Gate 2 reconciliation where the external system can confirm the outcome (§7) |

## 9. Compatibility and migration strategy

- **Existing v16 tables** (`workflow_definitions`, `workflow_instances`,
  `workflow_steps`, `workflow_timers`, `workflow_signals`): unchanged by
  this design document. Phase 2 adds new tables; it does not alter v16
  columns. `workflow_steps` rows remain the historical record for
  pre-Phase-2 instances.
- **Existing definitions**: readable unchanged. Legacy (`schema_version 0`)
  definitions contain only flat action steps; they validate and execute
  under the new interpreter through the **legacy execution path**: the
  interpreter treats a flat step list as a single implicit sequential
  container, so no definition rewrite is needed.
- **Existing instances and `state_json`**: recognized by
  `exec_state_version = 0` (absent = 0). **Lazy conversion** is the
  recommendation over eager migration: on the first advance of a v0 instance
  after upgrade, the interpreter builds the v1 node rows from the existing
  `workflow_steps` rows (one node per step row, same statuses) and writes
  `exec_state_version = 1` in the same tx. Instances that never advance
  again (terminal, or abandoned) are never converted — no bulk rewrite of
  historical instances, ever. Rationale: a migration that rewrites every
  historical instance risks data loss at scale and cannot be tested against
  every historical shape; lazy conversion converts only what executes, and
  each conversion is verified by the same code path that then runs it.
  Rejected alternative: eager migration in the Phase 2 migration — it would
  need to interpret every historical `state_json` (including corrupt ones)
  inside a migration transaction, with no operator present to resolve
  ambiguity.
- **Timers, signals, seeds**: unchanged. The 9 seeds stay `schema_version 0`
  until an operator republishes them; the two v2 relay seeds keep
  `capability: config.backup`. Timer rows reference step keys; under the new
  model they reference node paths (the timer's `purpose` becomes
  `"timer:<nodePath>"` — the existing `"timer:<stepKey>"` form is the
  top-level special case, since a top-level step's path *is* its key).
- **Migration v24 / reserved v23**: untouched by this gate. The Phase 2
  migration takes the next free number rechecked at implementation start
  (OD-8); v23 stays reserved for issue #9.
- **Versioned deserialization**: `instance_from_row` gains an
  `exec_state_version` branch: v0 → legacy shape (six keys, `stepResults`
  ignored as today); v1 → the new shape (doc C §2). Unknown version → the
  instance is quarantined (`UNSUPPORTED_STATE_VERSION`, doc D §5) — never
  silently reset, never restarted from step zero.
- **Upgrade/downgrade policy**: forward-only migrations (existing rule).
  An engine must refuse to open a database whose `exec_state_version` is
  newer than it understands. Downgrade is unsupported; operators restore
  from backup. **Database backup before migration is a required operator
  step** in the Phase 2 runbook (not designed here — the runbook is Phase 7
  work; this gate only states the requirement).
- **Unsupported-state behaviour**: quarantine + audit + a `workflow:manage`
  visible reason; the instance remains inspectable via `describe`/`getInstance`.

## 10. Security requirements (secret-safe state)

The Phase 1 secret-safety foundation (values-inclusive scanning,
`rust/src/secret_scan.rs`; fail-closed `Engine::audit` boundary) is the
floor; this design adds the execution-state rules on top of it (approved
record §3.3, §4 BLOCKER-1/2; plan §5.6). **No secret value may enter a
persistent workflow record, audit record, event, outbox payload, simulation
result, or user-visible response** — including via containers or loops.

| Surface | Rule in this design |
|---|---|
| Secret references in definitions | Stored by name only, in the sanctioned `{"$secretRef": "<name>"}` form. Names are shape-checked (Phase 1). References are **never resolved** inside state construction, branch evaluation, or loop materialisation. Resolution happens only inside the authorized action-execution boundary (Gate 2) — and until that boundary exists, a definition carrying a reference is refused at dispatch (this closes the §2.6 gap: the refusal must actually be implemented, not merely documented). |
| Secret values in action outputs | Step output details (`output_ref`) are capped at 4,000 chars **and secret-scanned before the write** (new; today they are unscanned, §2.6). A secret-shaped output is refused with a safe error and the node goes to `failed` with `OUTPUT_REJECTED` — the value is never persisted. |
| Secret values in loop inputs/outputs | Loop item *keys* are stored, never payloads (§4.3). Per-iteration outputs go through the same output scan as step outputs. A loop whose item keys are secret-shaped is refused at loop entry. |
| Secret values in branch conditions | Conditions evaluate over values already in state (input / step outputs), which were scanned at entry. The branch-decision record stores the referenced **paths + value hash**, never values (§4.2). |
| Secret values in errors | Error *messages* are never copied into state rows; only `error_code` (a controlled enum string) is stored. Free-text messages go to audit, where the Phase 1 boundary rejects them if secret-shaped (and the row is dropped — the 177 `let _ =` sites mean the audit row is lost, not the state; the state keeps only the code). |
| Secret values in checkpoints / persisted state | The checkpoint snapshot is built from rows that have already passed the output scan; the snapshot writer re-scans the assembled JSON before the write (defence in depth, cheap at checkpoint frequency). |
| Secret values in recovery diagnostics | Recovery emits step keys, node paths, and error codes only — never values, payloads, or inputs. `resumed_after_restart` payloads carry counts and ids (existing pattern). |
| Secret values in audit and events | Unchanged Phase 1 rules: events carry ids/states/codes/counts only; audit goes through `validate_audit_content`. |

**Why recovery does not depend on plaintext credentials:** a node's
resumability depends on its status, its lease, its position, and its
referenced ids — never on a credential value. A `$secretRef` that has not
been resolved is a name; the node that needs it cannot execute until the
Gate 2 resolution boundary exists, and its *waiting* for resolution is a
durable state (`waiting` on a `secret_resolution` condition), not a
plaintext dependency. A secret must not become visible merely because it
passes through a nested container or loop: containers and loops store keys,
paths, and hashes — the three non-value representations — and the scan runs
at every persistence boundary (definition save, output write, snapshot
write, audit write).

## 11. Acceptance criteria (testable)

Gate 1 is ready for review when every item in the user prompt §17 is met;
the testable criteria for the *design* (to be executed in Phase 2 / Gate 5)
are:

1. A 12-level nested definition validates; a 13-level one is refused at
   save with a named error.
2. A 1,000-iteration loop completes with 1,000 iteration rows keyed
   `(stepKey, iterationIndex)`; a 1,001-item list is refused.
3. A crash injected between action completion and outcome recording (test
   harness kills the engine at that point) leaves the node `running` with a
   stale lease; the next startup marks it `state-check` and never
   re-executes it without a human decision.
4. A crash mid-loop leaves completed iterations intact; resume continues
   from the next iteration, never re-runs a completed one.
5. A branch decision made before a crash is the branch resumed after the
   crash, even if the external value the condition read has since changed.
6. A `state-check` node resolved `completed` by an operator advances the
   instance; resolved `retry` resets the attempt budget; resolved `failed`
   fails the instance and runs compensation.
7. Compensation interrupted by a crash resumes from the first uncompleted
   compensation step; its phase ends `partial` if a step refuses.
8. A cancelled instance's `running` step row does not remain `running`
   forever (the §2.5 orphan gap is closed).
9. Duplicate `workflow.advance` calls cannot create a second node row for
   the same path (unique constraint) and cannot double-execute a completed
   step.
10. A definition containing a secret-shaped value in a loop item, a branch
    input, or a step output is refused at the relevant boundary with a safe
    error naming the path, never the value.
11. A v0 legacy instance advances after upgrade without conversion errors,
    and its history remains inspectable; a v0 instance that never advances
    is never rewritten.
12. An instance whose `exec_state_version` is newer than the engine
    understands is quarantined, never reset, never restarted from step zero.
13. The Gate 5 structural stress test (12 nesting / 500 steps / 1,000-iteration
    loop / 8 branches / max-size definition) validates and serializes
    correctly; the bounded execution stress test proves the engine stops at
    the configured limits and preserves durable state.

## 12. Dependencies on Gates 2–4

- **Gate 2 (idempotency & reconciliation):** Gate 1 defines *where*
  uncertainty is recorded (`state-check`, `uncertainNodes`, per-node
  idempotency keys) and *that* uncertain nodes are never blindly retried.
  Gate 2 defines *how* an uncertain node is resolved: stable logical
  operation identities, per-side-effect idempotency keys (vs the current
  per-attempt key), result persistence, and the reconciliation procedure
  (including querying the Relay by job id). Gate 1's recovery algorithm
  (doc D) calls Gate 2's reconciliation as a step; without Gate 2, recovery
  can only quarantine and wait for a human. The `$secretRef` dispatch-time
  refusal (§2.6) is also a Gate 2 boundary concern (resolution happens
  there), though the refusal itself should land before Phase 2 (doc E OD-6).
- **Gate 3 (parallel output contract):** Gate 1 defines the parallel
  *state* model (branch rows, keyed outputs, `failFast` recording,
  interleaved execution). Gate 3 defines the *output* contract precisely:
  the branch result schema, the aggregation policy for `failFast: false`,
  deterministic serialization, and the cancellation semantics per branch.
  If Gate 3 changes the output shape, only the branch-row output
  serialization changes — the state model is unaffected.
- **Gate 4 (secrets & expression conformance):** Gate 1 depends on Gate 4
  for the condition evaluator (the 18-operator set, the shared conformance
  fixture with `events::eval_condition`) and for the output-scan rules'
  final form. Gate 1 specifies *where* evaluation happens and *what* is
  persisted (decision + hash); Gate 4 specifies *how* evaluation works and
  proves the two evaluators agree. The secret-scan rules for outputs (§10)
  are refined by Gate 4's threat model.

## 13. What this gate deliberately does not decide

The open decisions — with recommendations, alternatives, risks, and approval
requirements — are in [doc E](gate-1-open-decisions.md) (OD-1–OD-10). The
most consequential: the parallel execution mode (interleaved is recommended,
§4.4), the loop failure policy (fail-fast, §4.3), the instance-lease
mechanism (§7), whether to extend `workflow_steps` or create
`workflow_exec_nodes` (new table recommended, §5.1), and the `$secretRef`
dispatch-time refusal (§2.6). None of these blocks the architecture's
coherence: each is a bounded choice inside the model defined here.
