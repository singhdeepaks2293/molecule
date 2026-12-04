# Gate 1 — State Machines

> **Gate 1 Revision 3 (R3) — documentation correction only, 2026-12-04.**
> Scope: design and research only. No implementation is authorized by this
> document. No source code, migration, database, or other file was modified
> by this revision.
> Phase 1 baseline commit: `229db2f` ("Automation Studio Phase 1", issue #26).
> R0 Gate 1 documentation commit: `e4f0f99` ("Automation Studio Gate 1 design",
> committed and pushed 2026-12-04).
> R1 revision commit: `f9aa7d1` ("Automation Studio Gate 1 Revision 1",
> committed and pushed 2026-12-04).
> R2 revision commit: `ef6ca6e` ("Automation Studio Gate 1 Revision 2",
> committed and pushed 2026-12-04).
> Current inspection HEAD: `ef6ca6e`, branch `main`, schema v24, working
> tree verified clean at R3 start (`git status --short` empty).
> **Code-inspection baseline:** the engine code verified in §1 was inspected
> at `e4f0f99`; no engine code changed between `e4f0f99` and `ef6ca6e` — the
> range contains only the two documentation commits `f9aa7d1` and `ef6ca6e`
> (verified by `git log e4f0f99..ef6ca6e`), so the file:line evidence stands.
> The R2 claim that the five documents were "uncommitted working-tree
> changes" with "no commit or push" is corrected here: R2 was committed as
> `ef6ca6e` and pushed 2026-12-04. The R3 revisions in this file are
> uncommitted working-tree changes; no commit or push was made by R3.
>
> Verified-vs-proposed: behaviour marked "Today" was verified in the code
> at `e4f0f99` (no engine code changed between `e4f0f99` and `ef6ca6e` —
> those two commits contain only these five documents); everything marked "NEW"
> or "proposed" is design, not built behaviour. Where R0 contradicted the
> verified code or itself, R1 corrects it — notably compensation ordering
> (§1 I-6, §6) and the withdrawn `engine_version INTEGER DEFAULT 24`
> proposal (see §1 I-1; the R0 column is replaced by `interpreter_version`
> TEXT and `engine_build` TEXT). Where R2 contradicted itself or the code,
> R3 corrects it — notably the terminal-state rules (§8 rules 2/2a/3), the
> maintenance trust boundary (doc A §7, doc E OD-18), and the audit
> durability contract (OD-19, §0, doc D §7).

> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> Companion to [A — Container-State and Recovery Contract](gate-1-container-state-and-recovery.md),
> [C — Execution-State Schema](gate-1-execution-state-schema.md),
> [D — Recovery Algorithm](gate-1-recovery-algorithm.md),
> [E — Open Decisions](gate-1-open-decisions.md).
>
> Baseline: repo `~/workspace/molecule`, branch `main`, HEAD `ef6ca6e` (R0 baseline `229db2f`; R1 `f9aa7d1`; R2 `ef6ca6e`; code-inspection baseline `e4f0f99` — no engine code changed between `e4f0f99` and `ef6ca6e`), schema v24.
> Design only — no implementation is authorized by this document.
>
> Conventions: statuses are exact TEXT values as stored in SQLite. "Today"
> marks behaviour verified in the current code; "NEW" marks a state or
> transition introduced by this design. Every transition lists its trigger,
> preconditions, persistent writes, audit/event behaviour, recovery behaviour,
> and invalid-transition behaviour, per prompt §10. Mermaid diagrams are
> illustrative views of the same tables — where a diagram and a table
> disagree, the table wins.

## 0. Reading guide

- A **node** is one runtime execution unit: an action node, a control node
  (condition / loop / parallel / set_variable / wait), or a compensation
  step. Nodes are addressed by **node path** (doc A §4.5, doc C §3).
- A **container** is a node with children (condition, loop, parallel, and
  the implicit top-level sequential container). Leaf action nodes have no
  children.
- Instance status is derived from, but not identical to, node statuses: the
  instance is `running` while any node is non-terminal, `waiting` while its
  current leaf is waiting, and terminal when its root container is terminal.
- All persistent writes in a transition happen in **one** `in_tx`
  transaction together with the transition's outbox event (doc A §5.3) —
  the event intent IS atomic with the state change for workflow/ITSM/relay
  (enqueue inside `in_tx`; test `outbox_emission_is_atomic_with_rollback`,
  workflow.rs:4928-5000). Audit rows are a different story — **two paths,
  not one (R3, verified at `ef6ca6e`)**. The general pattern is
  `Engine::audit` (engine.rs:567-603), which has no transaction of its own:
  its write joins whatever transaction the caller happens to be in, and
  every production caller discards the result (`let _ = ...audit(`, 177
  sites repo-wide; 23 in workflow.rs; zero propagate with `?`). In
  practice all 23 workflow.rs audit sites sit OUTSIDE any `in_tx` closure
  (post-commit autocommit INSERTs), so an audit write that is refused
  writes nothing and returns no error — the audit chain may have silent
  gaps, and a state transition can commit while its audit row is dropped,
  with no retry or reconciliation. The second path is
  `workflow.rs::audit_row` (442-480), which runs INSIDE the `wf_recovery`
  savepoint of `restart_recovery` with `?` (workflow.rs:2698) — a failed
  audit row there aborts startup — and the relay's `audit_row` inside
  `in_tx` with `?` (7 of 9 sites). **Target (OD-19, Phase 2):** every
  workflow audit row is written inside the same transaction as its state
  transition (the `audit_row` pattern), so a failed audit rolls the
  transition back and fails the operation visibly. Until OD-19 lands, the
  two paths above are the actual behaviour; §A2.6 / doc D §7 carry the
  single durability contract and the failure matrix. Do not quote "audit
  is inside the transaction" as current behaviour — it is true only for
  the restart-recovery and relay paths.
- Invalid transitions are **refused with a validation error and no write**,
  never silently coerced. The refusal is audited where a session actor
  exists.

## 1. Workflow instance lifecycle

### 1.1 Diagram

```mermaid
stateDiagram-v2
    [*] --> running : start (manual / event / ECA)
    running --> waiting : leaf node waits (signal/timer/window/approval)
    waiting --> running : wait resolved (signal / timer fired / approval decided)
    running --> running : step completed (position advanced)
    running --> failed : step failed, attempts exhausted (failed FIRST, then compensation — see I-6)
    running --> completed : root container completed
    waiting --> failed : waiting node failed / approval rejected or timed out
    running --> cancelled : workflow.cancel
    waiting --> cancelled : workflow.cancel
    running --> failed : recovery completes interrupted failure handling (I-11)
    failed --> failed : workflow.abandon_compensation (phase → abandoned, I-12)
    failed --> failed : workflow.resume_compensation (phase → running, §6; compensation exception, §8 rule 2a)
    failed --> failed : checkStep on compensation nodes (state-check resolution, §6; compensation exception, §8 rule 2a)
    running --> statecheck : restart recovery (stale lease) — see §7
    waiting --> statecheck : restart recovery (stale lease on a running child)
    statecheck --> running : checkStep retry / completed (operator decision)
    statecheck --> failed : checkStep failed
    completed --> [*]
    failed --> [*]
    cancelled --> [*]
```

Note: `statecheck` is not an instance status value — it is a *condition* of
an instance that has one or more nodes in `state-check`. The instance row
stays `running` or `waiting`; the condition is visible via
`uncertainNodes` in the state snapshot and blocks `advance_instance`. This
matches today's behaviour (instance stays `running`, step goes
`state-check`, `workflow.rs:2621-2734`) and is kept deliberately: adding a
new instance status would break the existing `is_terminal_status` checks
and the `idx_workflow_instances_status` queries for no benefit.

### 1.1a `failed` instances split by `compensation_phase` (R1)

A `failed` instance is not one undifferentiated state: its
`compensation_phase` column (§6) records where post-terminal compensation
stands. The instance status stays `failed` in every row; the phase is
what an operator (or recovery) acts on.

| `compensation_phase` | Meaning for a `failed` instance |
|---|---|
| `not_started` | Not failed, or failed with an empty compensation list — nothing to compensate |
| `pending` | The failure handling has completed (instance already `failed`, `compensation_phase='pending'`) but compensation has not yet begun. Next: operator resumes (`workflow.resume_compensation`) or abandons (`workflow.abandon_compensation`) it. **Not** the pre-transition limbo state (instance still `running` with an exhausted failed step and no `failed` transition — see I-11): limbo is not `pending`, and recovery completes it INTO `pending` in one tx (doc D §3 step 5). |
| `running` | Compensation executing (post-terminal phase) |
| `completed` | All compensation steps completed |
| `partial` | ≥1 compensation step failed/refused; the rest completed |
| `failed` | The compensation phase itself could not run (definition unavailable — `DEFINITION_UNAVAILABLE`) |
| `needs_intervention` | Recovery found an inconsistency it cannot resume automatically (e.g. a compensation node is `state-check`, or the definition is missing) |
| `abandoned` | Operator abandoned compensation via `workflow.abandon_compensation` (I-12) or via cancel of a limbo instance (I-7) |

### 1.2 Transition table

| # | From → To | Trigger | Preconditions | Persistent writes (one tx) | Audit / event | Recovery behaviour | Invalid transition |
|---|---|---|---|---|---|---|---|
| I-1 | — → `running` | `workflow.start`, outbox consumer `apply_event`, ECA `workflow.start` | Definition enabled, latest version loadable; trigger dedup `(definition_id, trigger_event_id)` not already present; delegation valid if supplied | Instance row INSERT (`status='running'`, `exec_state_version`, `interpreter_version` TEXT e.g. `1.0`, `engine_build` TEXT e.g. `0.1.0+ef6ca6e`, owner lease); root container node row `pending`; `trigger_matched` + `started` events | Audit `workflow.instance.started` | If the INSERT tx rolls back, nothing exists; a redelivered trigger returns the existing instance (`trigger_skipped_duplicate`) | Duplicate trigger returns existing instance, not an error; disabled definition → `VALIDATION_FAILED` |
| I-2 | `running` → `waiting` | Leaf node enters `Waiting` (§3) | Node transition W-1/W-2/W-3 valid | Instance `status='waiting'`, `current_step=<nodePath>`; node row `waiting`; timer row if timer/window; `waiting` event | Audit `workflow.step.waiting` (via step outcome) | Cleanly waiting instances survive restart untouched (no stale lease) | — |
| I-3 | `waiting` → `running` | `workflow.signal`, `workflow.processTimers`, approval decision (Phase 3) | Waiting node exists and matches the signal/timer/decision; instance not terminal | Node row `completed` (or next branch); instance `status='running'`; `signal_received` / `timer_fired` event; advance resumes | Audit per signal/timer/decision | A signal for a non-waiting instance is refused; a timer for a terminal instance is silently marked fired and skipped (existing behaviour, `workflow.rs:3060-3066`) | Signal for terminal/non-waiting instance → `VALIDATION_FAILED` |
| I-4 | `running` → `running` (position advanced) | Step/container completion | Child completed; parent position advance valid | Child node `completed` + parent `nextChildIndex` + `executed_steps` + snapshot + `step_completed` event, one tx | Audit `workflow.step.completed` | Crash before commit → child stays `running` → `state-check` (§7) | — |
| I-5 | `running`/`waiting` → `completed` | Root container completed | All root children terminal `completed`/`skipped`; no uncertain nodes | Instance `status='completed'`, `completed_at`; `completed` event | Audit `workflow.instance.completed` | A completed instance is never re-advanced; a second `advance` returns current state | `advance` on terminal instance returns current state, not an error (existing behaviour) |
| I-6 | `running`/`waiting` → `failed` | Step failed, attempts exhausted; or `checkStep` failed; or condition/loop limit exceeded | Instance not already terminal | **Failed FIRST, then compensation (R1 — deliberate change from today, and correction of the R0 self-contradiction: doc A §4.6 said compensation "runs after the instance fails" while R0 I-6 said it "runs first").** One tx: instance `status='failed'`, `completed_at`, `compensation_phase='running'` (or `'not_started'` if the compensation list is empty) + `failed` event. Compensation then executes as a POST-TERMINAL phase (§6) with durable node rows under `compensation.<key>`, in compensation-list declaration order (author-controlled). A compensation step returning `Waiting` is NOT counted as completed: its node goes `waiting`, the phase stays `running`, and the normal wait mechanism applies. Corrupt/unparseable definition at fail time → phase `failed` with `DEFINITION_UNAVAILABLE`, never silent empty compensation. `molecule.workflow.step_compensated` is emitted per compensation step completion | Audit `workflow.instance.failed` with error code | Failure is terminal and durable; recovery never retries a failed instance; recovery may complete an *interrupted* failure handling via I-11, and may resume interrupted compensation via `workflow.resume_compensation` (§6) | — |
| I-7 | `running`/`waiting` → `cancelled` | `workflow.cancel` (`workflow:manage`, reason 1–500 chars) | Instance not terminal | Instance `status='cancelled'`, `completed_at`; **all non-terminal node rows → `cancelled`** (NEW — closes the §A2.5 orphan gap); in-flight Relay jobs are *not* cancelled (their side effects are uncertain — see §7); `cancelled` event. **Limbo (R1): cancelling a limbo instance (`running` + exhausted failed step, compensation never ran — see I-11) sets `compensation_phase='abandoned'`.** Cancel refuses terminal instances, so it can never interrupt post-terminal compensation (§6); abandonment of a `failed` instance's compensation is via I-12, not cancel | Audit `workflow.instance.cancelled` with reason | Cancelled instances are excluded from recovery scans; their nodes are already terminal, so no stale lease can arise | Cancel on terminal instance → `VALIDATION_FAILED` |
| I-8 | `running`/`waiting` → (state-check condition) | Engine startup recovery | One or more nodes `running` with expired/absent lease | Affected nodes → `state-check`; `uncertainNodes` appended; `resumed_after_restart` event; audit | Audit `workflow.instance.resumed_after_restart` | Recovery is idempotent; a second run is a no-op | Recovery failure aborts engine startup (existing rule, `engine.rs:380`) |
| I-9 | (state-check) → `running` | `workflow.checkStep` outcome `completed` or `retry` | Operator (`workflow:manage`); node is `state-check`; outcome valid | Node → `completed` (with operator note in `output_ref`) or `pending` with `attempt=0`; `uncertainNodes` entry removed; `step_completed` / `step_retried` event; advance resumes | Audit `workflow.step.check` with operator + outcome + note | `retry` resets the attempt budget (existing behaviour) — the operator, not the engine, asserts re-execution is safe | `checkStep` on a non-`state-check` node → `VALIDATION_FAILED`; on a terminal instance's FORWARD node → `VALIDATION_FAILED` (compensation nodes excepted — §6, §8 rule 2a) |
| I-10 | (state-check) → `failed` | `workflow.checkStep` outcome `failed` | As I-9 | Node → `failed` (`STATE_CHECK_FAILED`); then I-6 (failed-first transition, then post-terminal compensation) | Audit as I-9 + `workflow.instance.failed` | — | As I-9 |
| I-11 | `running` → `failed` (recovery completes interrupted failure handling) | `recover_instances` (startup, maintenance tick, or `workflow.recover` RPC — §7) discovers a limbo instance: `running` + exhausted failed step + no failed transition | Instance `running`; a failed step has no attempts left (or the failure was otherwise terminal); no `failed` event/transition has been recorded | **One tx, local transition only — recovery executes nothing:** instance `status='failed'`, `completed_at`, `compensation_phase='pending'` + `failed` event. Compensation itself is NOT run by recovery; it is started afterwards by `workflow.resume_compensation` (§6) or abandoned via I-12 | Audit `workflow.instance.failed` (recovery-completed) + `failed` event | This is the ONLY failure transition recovery may perform; it closes the verified R0 limbo (today a crash mid-compensation leaves the instance `running` with an exhausted failed step, no compensation record, and `advance_instance` returning early — stuck forever). Idempotent: a second recovery pass sees a `failed` instance and does nothing | Recovery never advances, never fires timers, never dispatches the outbox (doc D) |
| I-12 | `failed` → `failed` (phase → `abandoned`) | `workflow.abandon_compensation` (NEW proposed RPC, `workflow:manage`) | Instance `failed`; `compensation_phase` in (`pending`, `running`, `needs_intervention`) | `compensation_phase='abandoned'` (+ `compensation_abandoned` event + audit); instance stays `failed`; any non-terminal compensation node rows → `cancelled` | Audit `workflow.compensation.abandoned` with operator + reason | Abandonment is terminal for the phase; recovery leaves `abandoned` phases untouched | On a non-`failed` instance, or a phase already terminal (`completed`/`partial`/`failed`/`abandoned`/`not_started`) → `VALIDATION_FAILED` |

## 2. Step (action node) lifecycle

### 2.1 Diagram

```mermaid
stateDiagram-v2
    [*] --> pending : node row created (advance selects it)
    pending --> running : lock tx — conditional claim, fence_generation + owner token (S-2, R1)
    running --> completed : action completed (conditional outcome write, S-3, R1)
    running --> waiting : action waits (timer/signal/window/approval)
    running --> failed : action failed (retryable? attempts left?) — conditional write (S-5/S-6, R1)
    failed --> pending : retry (next advance, backoff elapsed) / checkStep retry (attempt reset)
    failed --> failed : attempts exhausted → instance fails (see §1 I-6)
    running --> statecheck : restart recovery (stale lease)
    statecheck --> completed : checkStep completed
    statecheck --> failed : checkStep failed
    statecheck --> pending : checkStep retry
    waiting --> completed : wait resolved
    waiting --> cancelled : instance cancelled
    pending --> cancelled : instance cancelled
    running --> cancelled : instance cancelled (lease released; see §7)
    completed --> [*]
    failed --> [*]
    cancelled --> [*]
```

### 2.2 Transition table

| # | From → To | Trigger | Preconditions | Persistent writes (one tx) | Audit / event | Recovery behaviour | Invalid transition |
|---|---|---|---|---|---|---|---|
| S-1 | — → `pending` | Advance selects the node | Node is the next executable child; no row exists yet for its path | INSERT node row (`status='pending'`, `attempt=0`, `max_attempts` from definition) | — (no event for row creation) | `UNIQUE (instance_id, node_path)` rejects a double insert | Second insert for the same path → constraint error, no duplicate execution |
| S-2 | `pending`/`failed` → `running` | Advance locks the node | Node is next; if `failed`, `attempt < max_attempts` and `now >= next_attempt_at`; lease unheld or expired | **Conditional claim (R1 — replaces the R0 unconditional lock UPDATE, which had no `WHERE` status guard, `workflow.rs:2403-2420`; fence CORRECTED in R2, doc D §6.3):** `UPDATE workflow_exec_nodes SET status='running', locked_by=:owner_token, lease_expires_at=:now+300s, fence_generation=(SELECT owner_generation FROM workflow_instances WHERE id=:instance_id) WHERE id=:node AND status IN ('pending','failed') AND (locked_by IS NULL OR lease_expires_at < :now) AND (SELECT owner_token FROM workflow_instances WHERE id=:instance_id) = :owner_token`; `attempt=attempt+1`, `idempotency_key="wf-step:{instance}:{step}:{attempt}"` (per-attempt, existing scheme; Gate 2 adds a stable logical-operation key), `error_code=NULL`; instance `status='running'`; `step_started` event. `locked_by` is the engine's owner token (UUID minted per `Engine::open`, persisted in settings) — NOT the static string `"system:workflow"`. **0 rows matched → the node is owned by another live process → abort the advance (do not force the lock).** Generation bumps if and only if a claim commits while the previous lease was lapsed or absent (R2 definition of "ownership change" — a same-token reclaim after expiry DOES bump), NEVER on renewal | Audit on failure paths only | A crash after this tx leaves `running` + lease → §7 | Locking a `waiting`/`completed`/`state-check` node → refused by the next-step scan (advance never selects them); a claim matching 0 rows → abort, never forced |
| S-3 | `running` → `completed` | Action returns `Completed` | Action executed without error | **Conditional outcome write (R1; fence CORRECTED in R2 — doc D §6.3):** `UPDATE workflow_exec_nodes SET status='completed', locked_by=NULL, lease_expires_at=NULL, output_ref=<detail ≤4000 chars, secret-scanned> (NEW: scan + cap) ... WHERE id=:node AND locked_by=:mine AND fence_generation=(SELECT owner_generation FROM workflow_instances WHERE id=:instance_id)`; parent position advanced; `executed_steps` incremented; snapshot; `step_completed` event — one tx. **0 rows matched → `STALE_FENCE_REJECTED`: do NOT retry the write, do NOT re-execute the action; audit; return an error** (the lock was reclaimed meanwhile — the effect is uncertain → `state-check` + Gate 2 reconciliation) | Audit `workflow.step.completed` | Crash before this tx → node stays `running` → `state-check` | Stale fence (0 rows) → `STALE_FENCE_REJECTED`, never retried or forced (§8) |
| S-4 | `running` → `waiting` | Action returns `Waiting` | Kind is `timer`/`signal`/`window`/`approval` | Timer row if timer/window (same tx); node `waiting`, lease cleared; instance `waiting`; `waiting` event. **Conditional write (R2 — doc D §6.3):** same parent-generation pattern as S-3 — 0 rows → `STALE_FENCE_REJECTED`, no retry, no re-execution | Audit as S-3 | Waiting nodes have no lease, so recovery leaves them untouched | — |
| S-5 | `running` → `failed` (retryable) | Action returns `Failed{retryable:true}` | `attempt < max_attempts` | **Conditional outcome write (R1; fence CORRECTED in R2 — doc D §6.3), same pattern as S-3:** `UPDATE ... SET status='failed', locked_by=NULL, lease_expires_at=NULL, next_attempt_at=now+2^(attempt-1)s` (cap 60 s), `error_code` ... `WHERE id=:node AND locked_by=:mine AND fence_generation=(SELECT owner_generation FROM workflow_instances WHERE id=:instance_id)`; `step_failed` + `step_retried` events. **0 rows → `STALE_FENCE_REJECTED` (no retry, no re-execution, audit, error)** | Audit `workflow.step.failed` with code + message (message gated by the audit boundary) | Retry happens only on a later explicit advance; no auto-drive | Non-retryable error codes (`ValidationFailed`, `PermissionDenied`, `UnsupportedCapability`, `Conflict`) never take this transition; stale fence → `STALE_FENCE_REJECTED` |
| S-6 | `running` → `failed` (terminal) | Action returns `Failed{retryable:false}` or attempts exhausted | — | **Conditional outcome write (R1; fence CORRECTED in R2 — doc D §6.3), same pattern as S-3:** `UPDATE ... SET status='failed', locked_by=NULL, lease_expires_at=NULL, error_code` ... `WHERE id=:node AND locked_by=:mine AND fence_generation=(SELECT owner_generation FROM workflow_instances WHERE id=:instance_id)`; `step_failed` event; then §1 I-6 (failed FIRST, then post-terminal compensation). **0 rows → `STALE_FENCE_REJECTED` (no retry, no re-execution, audit, error); the instance does NOT fail on a stale fence** | Audit as S-5 | Terminal for the node; the instance fails (failed-first, then compensation — §1 I-6) | Stale fence → `STALE_FENCE_REJECTED`; the instance must not be failed by an executor that no longer owns the node |
| S-7 | `running` → `state-check` | Startup recovery | Lease expired or absent | UPDATE row: `status='state-check'`, lease cleared; `uncertainNodes` appended; `resumed_after_restart` event | Audit `workflow.instance.resumed_after_restart` | Never auto-retried; only `checkStep` resolves it | A live lease is never pre-empted |
| S-8 | `state-check` → `completed` / `failed` / `pending` | `workflow.checkStep` | See §1 I-9/I-10 | As §1 I-9/I-10 | Audit `workflow.step.check` | `completed` asserts the effect landed (operator's assertion, recorded with the operator's id); `retry` asserts re-execution is safe | Outcome outside {`completed`,`failed`,`retry`} → `VALIDATION_FAILED` |
| S-9 | `waiting` → `completed` | Wait resolved (§1 I-3) | Signal name / timer / decision matches the waiting node | Node `completed` with `output_ref` detail; `signal_received` / `timer_fired` event; advance resumes | Audit per resolver | A wait resolved after its instance was cancelled is ignored (node already `cancelled`) | Resolving a node that is not `waiting` → `VALIDATION_FAILED` |
| S-10 | any non-terminal → `cancelled` | `workflow.cancel` | Instance cancelled (§1 I-7) | Node `cancelled`, lease cleared (NEW — today the row is left `running`) | Via `cancelled` event | No stale lease can survive cancellation | — |

**Unstarted vs partially executed (prompt §3.2):** `pending` = never locked
(unstarted). `running` + live lease = started, outcome unknown while the
call is in flight. `running` + expired lease = started, outcome unknown
after the fact → `state-check`. There is no finer distinction available
from local state alone: whether the external effect landed is knowable only
by asking the external system (Gate 2 reconciliation) or the operator
(`checkStep`). The state machine makes that ignorance explicit instead of
guessing.

**Fencing (R1):** every lock claim and every outcome write is conditional
on ownership (S-2/S-3/S-5/S-6). A completion write matching 0 rows is
`STALE_FENCE_REJECTED` — an invalid transition, never retried, never
forced, never re-executed; it is audited and returns an error. The 300 s
lease bounds the *lock*, not the call: a long-running action is never
killed; the post-call conditional write decides, and if the lock was
reclaimed meanwhile the write is rejected and the effect is uncertain →
`state-check` + Gate 2 reconciliation. Lease renewal is owner-only and
never bumps the generation (generation bumps only on ownership change —
see §8). Leases are NOT released on clean shutdown (single expiry
mechanism). Verified gap (not resolved by this revision): `checkStep`
never removes the key from `uncertainSteps` in the current code, so the
I-9/S-8 "entry removed" write is a design requirement, not verified
behaviour.

## 3. Container lifecycle (condition / loop / parallel / sequential root)

Containers are nodes with children. Their lifecycle reuses the step states
plus container-specific positions.

### 3.1 Diagram (shared by all container kinds)

```mermaid
stateDiagram-v2
    [*] --> pending : parent selects the container node
    pending --> running : container entered (entry tx: position initialised)
    running --> running : child completed (position advanced, same tx as child completion)
    running --> waiting : current child waits
    waiting --> running : child wait resolved
    running --> completed : all children terminal (sequential/condition: position == child count; loop: iterations exhausted; parallel: all branches terminal)
    running --> failed : child failed (fail-fast) / limit exceeded / condition eval failed
    running --> statecheck : a descendant is state-check (container shows the condition)
    statecheck --> running : descendant resolved via checkStep
    running --> cancelled : instance cancelled (all descendants cancelled)
    completed --> [*]
    failed --> [*]
    cancelled --> [*]
```

### 3.2 Transition table (common) + per-kind rules

| # | From → To | Trigger | Preconditions | Persistent writes (one tx) | Notes |
|---|---|---|---|---|---|
| C-1 | — → `pending` | Parent selects the container | Container is the next executable child | Container node row INSERT (`pending`, `nextChildIndex=0` / `iterationIndex=0`) | Same as S-1 |
| C-2 | `pending` → `running` | Container entered | — | Container row `running`; entry checkpoint (snapshot position); no event of its own (the first child's `step_started` is the visible event) | Entry is a checkpoint: a crash after entry but before any child leaves the container `running` with position 0 — recovery re-enters it |
| C-3 | `running` → `running` | Child completed | Child's completion tx also advances the container's position (§A5.3) | Child `completed` + container position + `executed_steps` + snapshot + event, one tx | The position advance and the child completion are atomic — this is the core Gate 1 invariant |
| C-4 | `running` → `waiting` | Current child waits | Child transition S-4 | Container stays `running` internally; the *instance* is `waiting` (the container's own status does not become `waiting` — waiting is a leaf property; the container records `waitingChildPath`) | Rationale: a container with a waiting child is still "in progress", and its position already points at that child, so resume is unambiguous |
| C-5 | `waiting` → `running` | Child wait resolved | Child transition S-9 | Container resumes; no separate container write needed (position already correct) | — |
| C-6 | `running` → `completed` | Completion predicate met (§3.3) | No uncertain descendants | Container row `completed`; parent position advanced in the same tx as the container's own completion (containers complete like children) | Completion propagates bottom-up, one tx per level per advance pass |
| C-7 | `running` → `failed` | Child failed (fail-fast) / limit exceeded / condition eval failed | — | Container row `failed` + `error_code`; parent fails in turn (up to the instance) | Error propagation is fail-fast by default (§A4.3, OD-2) |
| C-8 | `running` → (state-check condition) | A descendant is `state-check` | — | Container row unchanged (`running`); `uncertainNodes` lists the descendant path(s); advance refuses past it | The container does not duplicate the descendant's status; the condition is visible from the snapshot |
| C-9 | any non-terminal → `cancelled` | Instance cancelled | — | Container + all descendant rows `cancelled` (one tx per container subtree, bottom-up) | Cancellation is recursive; completed descendants keep `completed` |

### 3.3 Per-kind completion predicates

| Kind | Completes when | Position fields |
|---|---|---|
| Sequential (incl. implicit root) | `nextChildIndex == childCount` | `nextChildIndex` |
| `control.condition` | The selected branch's container completed (or the branch was empty) | `selectedBranch` (`then`/`else`), `decisionId` (FK to branch-decision row) |
| `control.loop` | `iterationIndex == itemCount` (all iterations terminal) | `iterationIndex`, `completedIterations`, `currentItemKey` |
| `control.parallel` | All branch rows terminal | Per-branch rows; `completedBranches`, `failedBranches` counts (derived, not stored — counted from rows) |
| `control.set_variable` | Its single assignment applied (a leaf transition, not a container — see §5) | — |

## 4. Loop lifecycle

### 4.1 Diagram

```mermaid
stateDiagram-v2
    [*] --> pending : loop node selected
    pending --> running : loop entered — item list materialised (keys only), iterationIndex=0
    running --> running : iteration completed (iterationIndex++, completedIterations++)
    running --> waiting : body node waits (iteration suspended, position kept)
    waiting --> running : body wait resolved, iteration resumes
    running --> completed : iterationIndex == itemCount (incl. empty list: 0 iterations)
    running --> failed : iteration failed (fail-fast) / iteration cap (1000) / executed-step cap (5000)
    running --> cancelled : instance cancelled
    completed --> [*]
    failed --> [*]
    cancelled --> [*]
```

### 4.2 Transition table

| # | From → To | Trigger | Preconditions | Persistent writes (one tx) | Notes |
|---|---|---|---|---|---|
| L-1 | — → `pending` | Parent selects the loop | Loop is next child | Loop node row INSERT | — |
| L-2 | `pending` → `running` (entry) | Loop entered | Item source resolvable; item-key list materialised (≤1,000 keys) | Loop row `running`, `iterationIndex=0`, `completedIterations=0`; item-key rows INSERTed (one per key, with `iterationIndex` and status `pending`); entry checkpoint | Item *payloads* are never stored (§A4.3). An unresolvable item source fails the loop with `LOOP_INPUT_FAILED` (retryable: false) |
| L-3 | `running` → `running` (iteration completed) | Last body child of iteration `n` completed | — | Iteration row `completed`; loop `iterationIndex=n+1`, `completedIterations=n+1`; per-iteration outputs keyed `(stepKey, n)` as iteration rows; snapshot — one tx with the last body-child completion | The iteration-completion write *is* the "next iteration began" marker (§A4.3): there is no observable state between iterations |
| L-4 | `running` → `waiting` | Body node waits mid-iteration | — | Body node `waiting`; loop row unchanged except `currentItemKey` (already set); instance `waiting` | Resume re-enters the iteration at its persisted child index |
| L-5 | `running` → `completed` | `iterationIndex == itemCount` | All iteration rows terminal | Loop row `completed`; parent position advanced (same tx) | Empty list: entry (L-2) immediately satisfies this; `emptyInput: true` recorded |
| L-6 | `running` → `failed` | Iteration failed / caps | Iteration `n` failed and fail-fast applies; or `n == 1000`; or `executed_steps == 5000` | Loop row `failed` + `error_code` (`ITERATION_FAILED` / `LIMIT_EXCEEDED`); completed iterations keep their rows and outputs | Sibling iterations after the failure are never started; their item rows stay `pending` (visible as "not run") |
| L-7 | `running` → `cancelled` | Instance cancelled | — | Loop + current iteration + all descendant rows `cancelled`; completed iterations keep `completed` | — |

### 4.3 Iteration lifecycle (per iteration `n` of loop `L`)

| State | Meaning | Transitions |
|---|---|---|
| `pending` | Not started | → `running` when the loop advances to it (loop `iterationIndex == n`) |
| `running` | Body executing | → `completed` (last body child completed), → `waiting` (body waits), → `failed` (body failed), → `cancelled` |
| `waiting` | Body suspended on a wait | → `running` (wait resolved) |
| `completed` | All body children terminal `completed`/`skipped`; outputs recorded under `(stepKey, n)` | Terminal; never re-executed |
| `failed` | Body failed (fail-fast) | Terminal; fails the loop (L-6) |
| `cancelled` | Instance cancelled mid-iteration | Terminal |

Iteration identity is `(instanceId, loopNodePath, iterationIndex)` (doc A
§4.3). Iteration rows are the unit that makes "don't restart completed loop
iterations" a data property rather than a hope.

## 5. Branch (condition) lifecycle

| State | Meaning | Transitions |
|---|---|---|
| `pending` | Condition not evaluated | → `evaluating` (transient, in-memory only — never persisted) |
| `evaluating` | Evaluating (in-memory only) | → `decided` (decision committed) or → `failed` (`CONDITION_EVAL_FAILED`) |
| `decided` | Branch-decision row committed (`selectedBranch`, paths + input hash, timestamp); executing inside the selected branch | → `completed` (selected branch completed), → `failed` (branch failed), → `cancelled` |
| `completed` | Selected branch completed | Terminal |
| `failed` | Evaluation failed, or selected branch failed | Terminal (fails the parent) |
| `cancelled` | Instance cancelled | Terminal |

Rules (doc A §4.2): the decision is evaluated **once** and committed in the
same tx as the condition node's transition to `running`; recovery never
re-evaluates. Missing/invalid referenced values fail the node closed — there
is no default branch. The untaken branch's nodes are recorded as `skipped`
(adopting the currently dead status). `control.set_variable` is a leaf node,
not a container: `pending → running → completed` in one advance step, with
the assignment recorded as a variable binding in the instance's variable
scope (doc C §5) — it has no children and no waiting state.

## 6. Compensation lifecycle (REWRITTEN — R1)

Compensation is a **post-terminal** execution phase with its own position
pointer (doc A §4.6), recorded on the instance row (`compensation_phase`,
`compensation_position`) and executed with ordinary node rows namespaced
under the path `compensation.<key>`. **Order (R1, deliberate change from
today's code and correction of the R0 self-contradiction): the instance
transitions to `failed` FIRST — one tx setting `status='failed'` +
`compensation_phase='running'` + the `failed` event (§1 I-6) — and
compensation then executes afterwards.** Today `fail_instance`
(`workflow.rs:2234-2267`) runs compensation first and only then sets the
instance `failed`, with no node rows for compensation steps, so a crash
mid-compensation leaves the instance `running` with an exhausted failed
step and no record of which compensation steps ran — the limbo that I-11
closes. Cancel never runs compensation today, and that stays true: cancel
refuses terminal instances, so it can never interrupt post-terminal
compensation.

| State | Meaning | Transitions |
|---|---|---|
| `not_started` | Instance has not failed, or failed with an empty compensation list | → `running` (instance fails with a non-empty compensation list — the I-6 tx sets the phase directly) |
| `pending` | The failure handling has completed (instance already `failed`, `compensation_phase='pending'`) but compensation has not yet begun — e.g. recovery completed an interrupted failure handling into this phase via I-11 (doc D §3 step 5), or the instance failed with compensation outstanding and no operator has resumed it yet | → `running` (via `workflow.resume_compensation`); → `abandoned` (via `workflow.abandon_compensation`, I-12) |
| `running` | Compensation steps executing in compensation-list declaration order (author-controlled) | → `completed` (all steps `completed`), → `partial` (≥1 step `failed`/refused — recorded, never silent), → `failed` (the phase itself could not run — definition unavailable, `DEFINITION_UNAVAILABLE`), → `needs_intervention` (recovery found an inconsistency it cannot resume automatically, e.g. a compensation node is `state-check` or the definition is missing), → `abandoned` (via `workflow.abandon_compensation`, I-12) |
| `completed` | Every compensation step completed | Terminal; instance status is still `failed` |
| `partial` | ≥1 compensation step failed/refused; the rest completed | Terminal; instance status is still `failed`; `failedSteps` recorded |
| `failed` | The compensation phase itself could not run (e.g. definition version unavailable) | Terminal; instance status is still `failed` |
| `needs_intervention` | Recovery found an inconsistency it cannot resume automatically | → `running` (via `workflow.resume_compensation` after the operator resolves the blocker), → `abandoned` (via `workflow.abandon_compensation`, I-12) |
| `abandoned` | Operator abandoned compensation via `workflow.abandon_compensation` (I-12) or via cancel of a limbo instance (I-7) | Terminal; instance status is still `failed` |

Rules: compensation steps are ordinary action nodes with node rows (NEW —
today they have none, §A2.5), one row per step under
`compensation.<key>`, executed in declaration order. `describe` shows the
phase + position + per-step rows. A crash mid-compensation resumes from
`compensation_position` (the first uncompleted compensation step) via
`workflow.resume_compensation` (NEW proposed RPC, `workflow:manage`).
A compensation step that is `state-check` after a crash is resolved by
the same `checkStep` path. **A compensation step returning `Waiting` is
NOT counted as completed: its node goes `waiting`, the phase stays
`running`, and the normal wait mechanism applies** — correcting today's
behaviour, where a `Waiting` return is counted as completed and the wait
is never honoured. Corrupt/unparseable definition at fail time → phase
`failed` with `DEFINITION_UNAVAILABLE`, never silent empty compensation
(today `parse_steps_json(...).unwrap_or_default()` silently yields an
empty list). `molecule.workflow.step_compensated` is emitted per
compensation step completion (the event type is registered today but
never emitted). Compensation never changes the instance's terminal
status: the instance is `failed` regardless of compensation outcome.

**Terminal-state exception (R3 — the two-lifecycle model, §8 rules 2/2a/3).**
The forward workflow lifecycle and the compensation lifecycle are
SEPARATE. The forward lifecycle (`running`/`waiting`/`completed`/`failed`/
`cancelled`) becomes terminal at `failed` and never reopens: no `advance`,
no timer firing, no signal consumption, no `checkStep` on a forward node,
no re-execution of a forward step. The compensation lifecycle
(`not_started`/`pending`/`running`/`completed`/`partial`/`failed`/
`needs_intervention`/`abandoned` — these 8 phase values, and no others, are
used in all five documents) runs ON a terminal forward instance: the
instance status stays `failed` while compensation progresses, and the
phase is what moves. Compensation has its own independent status
(`compensation_phase` + `compensation_position` on the instance row) and
its own node rows under `compensation.<key>`, separate from ordinary
execution nodes — a compensation node row is never a forward node row, and
no forward node row is ever written after the instance becomes terminal.
The permitted transitions on a terminal forward instance are EXACTLY the
enumerated set in §8 rule 2a — nothing else: phase `pending → running`
(`workflow.resume_compensation`, `workflow:manage`); compensation node
`pending → running → completed / failed / waiting / skipped` under
`compensation.<key>` (engine-executed during `resume_compensation`);
`checkStep` on a `state-check` compensation node (`workflow:manage`);
phase `running → completed / partial / failed` on completion of the
compensation list; phase `* → needs_intervention` when recovery finds an
inconsistency it cannot resume automatically; phase `pending / running /
needs_intervention → abandoned` (`workflow.abandon_compensation`,
`workflow:manage`, or cancel of a limbo instance, I-7). Compensation
progress commits one transaction per compensation step (node completion +
`compensation_position` advance + `step_compensated` event; audit row per
OD-19 — inside the same tx once OD-19 lands, best-effort outside it
today, §0). Interrupted compensation is discovered after restart by the
recovery discovery query (instance `failed` AND `compensation_phase` IN
(`pending`, `running`, `needs_intervention`); doc D §2, §3 step 6) —
recovery classifies and does NOT execute; the operator resumes via
`workflow.resume_compensation` from `compensation_position` or abandons
via `workflow.abandon_compensation`. Compensation failure is represented
as phase `partial` (≥1 step failed/refused, the rest completed, `failedSteps`
recorded) or phase `failed` (the phase itself could not run —
`DEFINITION_UNAVAILABLE`). The final instance result is displayed as
`status='failed'` with `compensation_phase` and per-step rows (doc A §4.6):
`failed` + `completed` = failure fully compensated; `failed` + `partial`
= failure partially compensated; `failed` + `abandoned` = compensation
abandoned by operator decision. Audit and events represent the two
lifecycles separately: `workflow.instance.failed` records the forward
failure; `workflow.compensation.started` / `workflow.compensation.
completed` / `workflow.compensation.abandoned` (proposed, doc D §7) and
`molecule.workflow.step_compensated` record compensation progress; no
audit row or event ever implies the forward workflow reopened.

**Removed (R1):** the R0 transition `running → cancelled` ("instance
cancelled mid-compensation — terminal, phase ends `partial`") is
**unreachable and deleted**. Cancel refuses terminal instances, and
compensation now runs post-terminal, so no cancel can ever land
mid-compensation. Abandonment of compensation is via
`workflow.abandon_compensation` (I-12), not via cancel.

## 7. Recovery lifecycle (summary — full algorithm in doc D)

| State | Meaning | Transitions |
|---|---|---|
| `idle` | Engine running normally; no recovery in progress | → `scanning` (engine startup, after migrations) or → `maintaining` (maintenance tick, or `workflow.recover` RPC) |
| `maintaining` | **Maintenance tick pass (NEW, R1; authorization R2 — OD-17, refined R3 — OD-18):** the Electron-main lifecycle coordinator ticks every 60 s while the app is open and the engine is healthy, with an in-flight guard (skip if the previous tick has not returned), stopped on before-quit, calling the NEW proposed RPC `workflow.recover` (new narrow permission `workflow:recover`, Admin role only; tick path actor `system:maintenance`). **The local-process trust boundary is NOT an engine-side caller check** (R3, verified: `main.rs` performs no authentication and dispatch receives no caller identity — the engine cannot distinguish an Electron caller from any other stdio caller). The boundary is enforced by (a) Electron main as sole holder of the engine's stdio handles, (b) a per-launch maintenance token (OD-18) that the engine verifies in memory and that the renderer/preload/HTTP paths never receive, and (c) the HTTP proxy refusing `workflow.recover` (and any maintenance method) by method name. Also entered by an on-demand `workflow.recover` RPC (logged-in Admin session; audit actor is the Admin's user id). Runs the SAME `recover_instances` algorithm as startup recovery (quarantine + classify only, never advance — see below) | → `idle` (pass complete) or → `failed` (pass failure — logged + audited, retried next tick, engine keeps running) |
| `scanning` | Reading non-terminal instances and their nodes | → `quarantining` (stale leases found) or → `idle` (nothing to do) |
| `quarantining` | Marking stale nodes `state-check`, appending `uncertainNodes`, emitting `resumed_after_restart` — one tx per instance | → `awaiting_operator` (uncertain nodes exist) or → `resuming` (no uncertain nodes) |
| `awaiting_operator` | Uncertain nodes wait for `checkStep` (or Gate 2 reconciliation) | → `resuming` (all uncertain nodes resolved) |
| `resuming` | Safe instances re-driven via `advance_instance` (on the next authorized invocation — NOT automatically at startup, doc D §2) | → `idle` |
| `failed` | Recovery itself failed | Startup recovery: engine startup aborts (existing rule); operator intervention required; no instance is advanced. Maintenance recovery: logged + audited, retried next tick, engine keeps running |

**One algorithm, three invocation paths (R1):** startup recovery inside
`Engine::open`, maintenance recovery (60 s tick / `workflow.recover`
RPC), and on-demand `workflow.recover` all run the SAME
`recover_instances` algorithm — quarantine + classify only, never
advance, never fire timers, never dispatch the outbox — with different
failure handling: a startup failure aborts startup; a maintenance failure
is logged + audited and retried next tick. While the app is closed
nothing runs; startup recovery catches it at next start. (Today there is
no `wait_approval` concept, no lease renewal anywhere, and the only
lease-expiry comparison is `restart_recovery` at startup — `processTimers`
and outbox dispatch are manual UI-button RPCs only, and the only periodic
code is Electron's 30 s `app.ping` heartbeat, which never calls
`processTimers`. The maintenance tick is therefore NEW, not a description
of current behaviour.)

## 8. Invalid transitions — general rules

1. Any transition not listed in the tables above is refused with a
   validation error and **no write**. The refusal names the node path, the
   current status, and the attempted transition — never a secret value.
2. **Terminal FORWARD instances are inert.** Transitions on a terminal
   instance (`completed`/`failed`/`cancelled`) are refused, except reads
   (`describe`/`getInstance`/`listInstances`) and the compensation
   exception in rule 2a. Forward execution cannot be restarted or advanced
   as ordinary workflow execution on a terminal instance: no `advance`, no
   timer firing, no signal consumption, no `checkStep` on a forward node.
   A `failed` instance may still have compensation work outstanding (§6),
   but the instance status stays `failed` while compensation runs —
   compensation never reopens the forward lifecycle.
2a. **Compensation exception — the ONLY exception to rule 2.** On a
   `failed` instance, and only while `compensation_phase` is `pending`,
   `running`, or `needs_intervention`, the following compensation
   transitions are permitted — and no others: (i) `compensation_phase`
   `pending → running` (operator `workflow.resume_compensation`,
   `workflow:manage`); (ii) compensation node `pending → running →
   completed / failed / waiting / skipped` under path
   `compensation.<key>` (executed by the engine during
   `resume_compensation`; a `waiting` compensation node is resolved by
   `checkStep` on that compensation node, `workflow:manage`); (iii)
   `compensation_phase` `running → completed / partial / failed` on
   completion of the compensation list; (iv) `compensation_phase` `* →
   needs_intervention` when recovery finds an inconsistency it cannot
   resume automatically; (v) `compensation_phase` `pending / running /
   needs_intervention → abandoned` (operator
   `workflow.abandon_compensation`, `workflow:manage`, or cancel of a
   limbo instance, I-7). These transitions never touch a forward node,
   never change `status` away from `failed`, and never re-execute a
   forward step. Any node write on a terminal instance that is not a
   compensation transition above is refused (`VALIDATION_FAILED`, or
   `STALE_FENCE_REJECTED` if the generation has changed). There is no
   general "terminal instances may be written by compensation" rule — the
   enumerated set above is exhaustive.
3. **No FORWARD node transitions on a terminal instance.** Transitions on
   a forward node whose instance is terminal are refused. This prevents a
   stale executor from writing a late outcome into a closed instance; its
   write is refused with `STALE_FENCE_REJECTED` if the generation has
   changed, or `VALIDATION_FAILED` otherwise. Compensation nodes are the
   sole exception (rule 2a).
4. A node may never move backwards along `completed → running` or
   `failed → running` except through the explicit `checkStep` `retry`
   path (`state-check → pending`, attempt reset), which is an operator
   decision, not an engine transition.
5. A `state-check` node blocks `advance_instance` for its whole instance
   (existing behaviour, `workflow.rs:2340-2346`) — the block is at the
   instance level, not just the node, so no later sibling can run while an
   earlier node is uncertain.
6. Concurrent modification is impossible by construction (serialized RPC);
   the `UNIQUE (instance_id, node_path)` constraint and the lock-claim
   predicate (`WHERE status IN ('pending','failed') AND lease expired or
   unowned`) are defence in depth for a future multi-process deployment.
   **Fencing (R2 — corrected):** the owner token is a UUID minted per `Engine::open`
   and persisted in settings; node `locked_by` is that token, never the
   static `"system:workflow"`. Instance rows carry `owner_token`,
   `owner_generation` (`INTEGER NOT NULL DEFAULT 0`) and
   `instance_lease_expires_at`; node rows carry `fence_generation`
   (`INTEGER NOT NULL DEFAULT 0`, the instance generation under which the
   node was locked). **Generation bumps if and only if a claim commits
   while the previous lease was lapsed or absent** (R2 definition of
   "ownership change" — a same-token reclaim after expiry DOES bump),
   NEVER on renewal. Renewal first (owner only, live lease only, no bump):
   `UPDATE ... SET instance_lease_expires_at=:now+300 WHERE id=:id AND
   owner_token=:mine AND instance_lease_expires_at >= :now`. Claim
   (always bumps when it commits; the `owner_token=:new` disjunct is
   REMOVED — a live lease held by the same token is a renewal, never a
   claim): `UPDATE workflow_instances SET owner_token=:new,
   owner_generation=owner_generation+1,
   instance_lease_expires_at=:now+300 WHERE id=:id AND (owner_token IS
   NULL OR instance_lease_expires_at < :now)`; 0 rows
   → owned by another live process → skip. Node claim and every outcome write
   are conditional on `locked_by` + the parent instance's CURRENT
   generation (doc D §6.3, R2 — `fence_generation = (SELECT
   owner_generation FROM workflow_instances WHERE id = :instance_id)`);
   the node claim additionally requires the claimant to own the parent
   instance. A stale executor cannot commit after any reclaim: the claim
   bumped the parent generation, so the stale write matches 0 rows
   whether or not the node row was touched (proof, doc D §6.3).
7. **A stale executor cannot commit.** A completion (or waiting/failed)
   write matching 0 rows is `STALE_FENCE_REJECTED`: it is refused with an
   error, audited, and is **never retried, never forced, and never
   re-executed** — the effect is uncertain and goes to `state-check` +
   Gate 2 reconciliation. A stale fence is an invalid transition, not a
   retryable failure.
8. The 300 s lease bounds the lock, not the call; a long-running action is
   never killed. Leases are NOT released on clean shutdown (single expiry
   mechanism).
