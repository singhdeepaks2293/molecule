# Gate 1 — State Machines

> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> Companion to [A — Container-State and Recovery Contract](gate-1-container-state-and-recovery.md),
> [C — Execution-State Schema](gate-1-execution-state-schema.md),
> [D — Recovery Algorithm](gate-1-recovery-algorithm.md),
> [E — Open Decisions](gate-1-open-decisions.md).
>
> Baseline: repo `~/workspace/molecule`, branch `main`, HEAD `229db2f`, schema v24.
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
  transaction together with the transition's outbox event (doc A §5.3).
  Audit rows are written outside the transaction (existing pattern) and may
  be silently dropped on refusal — the state transition itself never
  depends on the audit write succeeding.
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
    running --> failed : step failed, attempts exhausted (compensation runs first)
    running --> completed : root container completed
    waiting --> failed : waiting node failed / approval rejected or timed out
    running --> cancelled : workflow.cancel
    waiting --> cancelled : workflow.cancel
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

### 1.2 Transition table

| # | From → To | Trigger | Preconditions | Persistent writes (one tx) | Audit / event | Recovery behaviour | Invalid transition |
|---|---|---|---|---|---|---|---|
| I-1 | — → `running` | `workflow.start`, outbox consumer `apply_event`, ECA `workflow.start` | Definition enabled, latest version loadable; trigger dedup `(definition_id, trigger_event_id)` not already present; delegation valid if supplied | Instance row INSERT (`status='running'`, `exec_state_version`, `engine_version`, owner lease); root container node row `pending`; `trigger_matched` + `started` events | Audit `workflow.instance.started` | If the INSERT tx rolls back, nothing exists; a redelivered trigger returns the existing instance (`trigger_skipped_duplicate`) | Duplicate trigger returns existing instance, not an error; disabled definition → `VALIDATION_FAILED` |
| I-2 | `running` → `waiting` | Leaf node enters `Waiting` (§3) | Node transition W-1/W-2/W-3 valid | Instance `status='waiting'`, `current_step=<nodePath>`; node row `waiting`; timer row if timer/window; `waiting` event | Audit `workflow.step.waiting` (via step outcome) | Cleanly waiting instances survive restart untouched (no stale lease) | — |
| I-3 | `waiting` → `running` | `workflow.signal`, `workflow.processTimers`, approval decision (Phase 3) | Waiting node exists and matches the signal/timer/decision; instance not terminal | Node row `completed` (or next branch); instance `status='running'`; `signal_received` / `timer_fired` event; advance resumes | Audit per signal/timer/decision | A signal for a non-waiting instance is refused; a timer for a terminal instance is silently marked fired and skipped (existing behaviour, `workflow.rs:3060-3066`) | Signal for terminal/non-waiting instance → `VALIDATION_FAILED` |
| I-4 | `running` → `running` (position advanced) | Step/container completion | Child completed; parent position advance valid | Child node `completed` + parent `nextChildIndex` + `executed_steps` + snapshot + `step_completed` event, one tx | Audit `workflow.step.completed` | Crash before commit → child stays `running` → `state-check` (§7) | — |
| I-5 | `running`/`waiting` → `completed` | Root container completed | All root children terminal `completed`/`skipped`; no uncertain nodes | Instance `status='completed'`, `completed_at`; `completed` event | Audit `workflow.instance.completed` | A completed instance is never re-advanced; a second `advance` returns current state | `advance` on terminal instance returns current state, not an error (existing behaviour) |
| I-6 | `running`/`waiting` → `failed` | Step failed, attempts exhausted; or `checkStep` failed; or condition/loop limit exceeded | Instance not already terminal | Compensation phase runs first (§6); then instance `status='failed'`, `completed_at`; `failed` event | Audit `workflow.instance.failed` with error code | Failure is terminal and durable; recovery never retries a failed instance | — |
| I-7 | `running`/`waiting` → `cancelled` | `workflow.cancel` (`workflow:manage`, reason 1–500 chars) | Instance not terminal | Instance `status='cancelled'`, `completed_at`; **all non-terminal node rows → `cancelled`** (NEW — closes the §A2.5 orphan gap); in-flight Relay jobs are *not* cancelled (their side effects are uncertain — see §7); `cancelled` event | Audit `workflow.instance.cancelled` with reason | Cancelled instances are excluded from recovery scans; their nodes are already terminal, so no stale lease can arise | Cancel on terminal instance → `VALIDATION_FAILED` |
| I-8 | `running`/`waiting` → (state-check condition) | Engine startup recovery | One or more nodes `running` with expired/absent lease | Affected nodes → `state-check`; `uncertainNodes` appended; `resumed_after_restart` event; audit | Audit `workflow.instance.resumed_after_restart` | Recovery is idempotent; a second run is a no-op | Recovery failure aborts engine startup (existing rule, `engine.rs:380`) |
| I-9 | (state-check) → `running` | `workflow.checkStep` outcome `completed` or `retry` | Operator (`workflow:manage`); node is `state-check`; outcome valid | Node → `completed` (with operator note in `output_ref`) or `pending` with `attempt=0`; `uncertainNodes` entry removed; `step_completed` / `step_retried` event; advance resumes | Audit `workflow.step.check` with operator + outcome + note | `retry` resets the attempt budget (existing behaviour) — the operator, not the engine, asserts re-execution is safe | `checkStep` on a non-`state-check` node → `VALIDATION_FAILED`; on a terminal instance → `VALIDATION_FAILED` |
| I-10 | (state-check) → `failed` | `workflow.checkStep` outcome `failed` | As I-9 | Node → `failed` (`STATE_CHECK_FAILED`); then I-6 (compensation + terminal) | Audit as I-9 + `workflow.instance.failed` | — | As I-9 |

## 2. Step (action node) lifecycle

### 2.1 Diagram

```mermaid
stateDiagram-v2
    [*] --> pending : node row created (advance selects it)
    pending --> running : lock tx (attempt++, lease 300s, step_started)
    running --> completed : action completed (outcome tx)
    running --> waiting : action waits (timer/signal/window/approval)
    running --> failed : action failed (retryable? attempts left?)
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
| S-2 | `pending`/`failed` → `running` | Advance locks the node | Node is next; if `failed`, `attempt < max_attempts` and `now >= next_attempt_at`; lease unheld or expired | UPDATE row: `status='running'`, `attempt=attempt+1`, `idempotency_key="wf-step:{instance}:{step}:{attempt}"` (per-attempt, existing scheme; Gate 2 adds a stable logical-operation key), `locked_by="system:workflow"`, `lease_expires_at=now+300s`, `error_code=NULL`; instance `status='running'`; `step_started` event | Audit on failure paths only | A crash after this tx leaves `running` + lease → §7 | Locking a `waiting`/`completed`/`state-check` node → refused by the next-step scan (advance never selects them) |
| S-3 | `running` → `completed` | Action returns `Completed` | Action executed without error | UPDATE row: `status='completed'`, lease cleared, `output_ref=<detail ≤4000 chars, secret-scanned>` (NEW: scan + cap); parent position advanced; `executed_steps` incremented; snapshot; `step_completed` event — one tx | Audit `workflow.step.completed` | Crash before this tx → node stays `running` → `state-check` | — |
| S-4 | `running` → `waiting` | Action returns `Waiting` | Kind is `timer`/`signal`/`window`/`approval` | Timer row if timer/window (same tx); node `waiting`, lease cleared; instance `waiting`; `waiting` event | Audit as S-3 | Waiting nodes have no lease, so recovery leaves them untouched | — |
| S-5 | `running` → `failed` (retryable) | Action returns `Failed{retryable:true}` | `attempt < max_attempts` | UPDATE row: `status='failed'`, `next_attempt_at=now+2^(attempt-1)s` (cap 60 s), `error_code`; `step_failed` + `step_retried` events | Audit `workflow.step.failed` with code + message (message gated by the audit boundary) | Retry happens only on a later explicit advance; no auto-drive | Non-retryable error codes (`ValidationFailed`, `PermissionDenied`, `UnsupportedCapability`, `Conflict`) never take this transition |
| S-6 | `running` → `failed` (terminal) | Action returns `Failed{retryable:false}` or attempts exhausted | — | UPDATE row: `status='failed'`, `error_code`; `step_failed` event; then §1 I-6 | Audit as S-5 | Terminal for the node; the instance fails (compensation first) | — |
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

## 6. Compensation lifecycle

Compensation is a separate execution phase with its own position pointer
(doc A §4.6), recorded on the instance row (`compensation_phase`,
`compensation_position`) and executed with ordinary node rows namespaced
under the path `compensation.<key>`.

| State | Meaning | Transitions |
|---|---|---|
| `not_started` | Instance has not failed, or failed with an empty compensation list | → `running` (instance fails with non-empty compensation) |
| `running` | Compensation steps executing in order | → `completed` (all steps `completed`), → `partial` (a step `failed` or refused — recorded, never silent), → `cancelled` (instance cancelled mid-compensation — terminal, phase ends `partial`) |
| `completed` | Every compensation step completed | Terminal; instance status is still `failed` |
| `partial` | ≥1 compensation step failed/refused; the rest completed | Terminal; instance status is still `failed`; `failedSteps` recorded |
| `failed` | The compensation phase itself could not run (e.g. definition version unavailable) | Terminal; instance status is still `failed` |

Rules: compensation steps are ordinary action nodes with node rows (NEW —
today they have none, §A2.5). A crash mid-compensation resumes from
`compensation_position` (the first uncompleted compensation step). A
compensation step that is `state-check` after a crash is resolved by the
same `checkStep` path. Compensation never changes the instance's terminal
status: the instance is `failed` regardless of compensation outcome.

## 7. Recovery lifecycle (summary — full algorithm in doc D)

| State | Meaning | Transitions |
|---|---|---|
| `idle` | Engine running normally; no recovery in progress | → `scanning` (engine startup, after migrations) |
| `scanning` | Reading non-terminal instances and their nodes | → `quarantining` (stale leases found) or → `idle` (nothing to do) |
| `quarantining` | Marking stale nodes `state-check`, appending `uncertainNodes`, emitting `resumed_after_restart` — one tx per instance | → `awaiting_operator` (uncertain nodes exist) or → `resuming` (no uncertain nodes) |
| `awaiting_operator` | Uncertain nodes wait for `checkStep` (or Gate 2 reconciliation) | → `resuming` (all uncertain nodes resolved) |
| `resuming` | Safe instances re-driven via `advance_instance` (on the next authorized invocation — NOT automatically at startup, doc D §2) | → `idle` |
| `failed` | Recovery itself failed | Engine startup aborts (existing rule); operator intervention required; no instance is advanced |

## 8. Invalid transitions — general rules

1. Any transition not listed in the tables above is refused with a
   validation error and **no write**. The refusal names the node path, the
   current status, and the attempted transition — never a secret value.
2. Transitions on a terminal instance (`completed`/`failed`/`cancelled`)
   are refused, except reads (`describe`/`getInstance`/`listInstances`).
3. Transitions on a node whose instance is terminal are refused.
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
