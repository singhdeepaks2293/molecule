# Gate 3 — Parallel Execution and Failure Semantics

> **Gate 3 — Parallel Execution and Failure Semantics (issue #26)**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5")
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Verified vs proposed:** every claim about current code in this document was verified against
> `8542131` before writing (see §0.3). Anything labelled **NEW** / **PROPOSED** / **DESIGN** does
> not exist in code today. Nothing in this document authorizes implementation; Phase 2
> implementation needs its own explicit authorization after Gates 1–4 are approved.

## 0. How to read this document

### 0.1 What Gate 3 is

Gate 3 is the Phase 2 design gate for **parallel execution**: what it means for a workflow to run
several branches "at the same time" inside an engine that is — by approved architecture —
single-threaded, synchronous, and transactional. It defines the execution model (interleaved,
not concurrent), branch identity and persistence, join semantics for both `failFast` modes, the
output contract, and recovery.

Gate 3 depends on Gate 1 (container-state model, node rows, fencing, terminal-state protection)
and Gate 2 (logical operation identity per branch, `uncertain` handling for crashed branches).
It depends on Gate 4 for one rule only: the aggregated output map is secret-scanned as a single
JSON value before persistence.

### 0.2 Evidence classes

| Class | Meaning |
|---|---|
| **CODE TODAY** | Verified in `rust/src/` or `relay/` at `8542131` |
| **GATE 1 DESIGN** | Specified in the five Gate 1 documents, not yet built |
| **GATE 2 DESIGN** | Specified in `gate-2-idempotency-reconciliation.md`, not yet built |
| **GATE 3 DESIGN** | Specified here, not yet built |

Gate 3 is written against the **Gate 1 + Gate 2 designed model** (the Phase 2 target state), not
against code today.

### 0.3 Corrections to the brief

1. **No parallel, loop, branch, or container execution exists in code.** Verified: grep for
   `parallel|for_each|forEach|branches|failFast|fail_fast` in `rust/src/workflow.rs` and
   `rust/src/relay.rs` returns zero hits. The only `parallel` hits in the repo are ITSM approval
   policies (`type: single|sequential|parallel`, `rust/src/itsm.rs:5794-5817`) — unrelated to
   workflow execution. `execute_step_action` (`workflow.rs:1769-`) is a flat `match` on exactly
   13 action types; anything else falls through to `failed_unsupported`. `advance_instance`
   executes steps strictly in declaration order, one at a time. The catalogue's `controlSteps`
   are only the three waits (`wait.signal`, `wait.timer`, `wait.window`). Parallel execution is
   therefore **entirely new design**, not an extension of an existing mechanism — the brief's
   phrase "extension of the existing … interpreter" is correct only in the sense that the
   interpreter stays single-threaded; there is no existing branch machinery to extend.
2. **The 8-branch cap is a plan value, not an enforced limit.** Gate 1's caps audit found it
   **not enforced anywhere** in code (no container type exists to enforce it against). Gate 3
   specifies enforcement at validation **and** at runtime re-check (§1.4).
3. **The brief's §3.1 and §4 are in tension, and this document resolves the tension
   explicitly (§4.3).** §3.1 says a late branch's output is "discarded from the parent's
   aggregated output"; §4 says "no branch result may disappear because another branch failed".
   Both hold under the resolution in §4.3: the branch's *entry* never disappears from the
   aggregated map, but its *output value* is excluded and marked discarded — the result is
   recorded, the value is not propagated.

### 0.4 Scope

In scope: interleaved execution model, branch identity/persistence, join semantics, output
contract, crash/recovery semantics for parallel nodes, interaction with Gate 2 uncertainty and
Gate 4 secret scanning, acceptance tests.

Out of scope: true concurrent execution (threads — rejected, §1.1); loop semantics beyond
identity and nesting (§6 — loops are Gate 1/OD-2 territory, Gate 3 covers only how parallel
nodes behave inside loops and vice versa); expression evaluation (Gate 4); simulation
(Phase 4); the ack-protocol defect (issue #23) and nonce-replay defect (issue #24), which
Gate 2's dedup contract mitigates at the effect level.

## 1. Execution model

### 1.1 Interleaved, not concurrent — a deliberate architectural decision

Parallel execution is an extension of the existing synchronous, single-threaded workflow
interpreter. **It does not introduce threads, async runtimes, or a separate execution engine.**
This is not a limitation to be worked around later; it follows from the approved architecture:
one engine process, one SQLite database, one transaction per state transition, fenced
conditional writes. True concurrent execution would require a second executor, a second
ownership/fencing domain, and a new answer to "which executor's write wins" — none of which
Gate 1 designed. (Gate 1 OD-1 records the same recommendation: interleaved in v1.)

**Interleaved round-robin.** Within a single `advance_instance` call, the interpreter iterates
over all non-terminal branches of a `control.parallel` node, advancing each by **at most one
step per pass**. A pass is one round over all branches; passes repeat until every branch is
terminal, the advance guard is exhausted, or a branch yields (§1.2). The parallel node records
`executionMode: "interleaved-v1"` on its node row, so a future concurrent executor can
distinguish v1 histories from its own.

**Determinism.** Given the same definition, the same branch order (declaration order), and the
same external outcomes, the interleaved schedule is deterministic: branch order is fixed,
one-step-per-pass is fixed, and the guard is fixed. Non-determinism enters only through
external outcomes (which branch fails first, which timer fires first) — and those are recorded
durably per branch, so a replay of the *recorded* history is deterministic even when the
*execution* was not.

### 1.2 Yielding

If a branch hits a waiting state (e.g. `wait.timer`, `wait.signal`), it **yields its turn**:
the interpreter does not block on it and does not spin on it — it moves to the next branch in
the same pass, and on the next pass it checks the yielded branch again (a fired timer or a
delivered signal will have moved it to `completed` via `processTimers` / `signal_instance`,
which run outside `advance_instance`). A branch that is `waiting` consumes no step execution
and no external dispatch while yielded; it consumes only a status check per pass.

A branch that is `uncertain` (Gate 2) also yields — and unlike a waiting branch, it does not
become runnable again on its own: only reconciliation (§5.2) can move it. The join evaluation
(§3) suspends while any branch is `uncertain` (§3.3).

### 1.3 Advance guard interaction

The Gate 1 advance guard — **100 steps per `advance_instance` call** (enforced in code today,
`workflow.rs:2307-2312`) — applies across all containers: one `advance_instance` call may
execute at most 100 steps in total, counting every branch's steps together. A single pass over
8 branches executes at most 8 steps. When the guard is exhausted mid-parallel-node, the call
returns with the parallel node still `running`; the remaining branches continue on the next
authorized invocation (`advance_instance`, timer firing, signal, or `checkStep` resolution —
never automatically at startup, never automatically by the maintenance tick; Gate 1 OD-5).
The guard is a liveness bound, not a correctness bound: exhausting it changes *when* branches
finish, never *whether* their results are recorded.

### 1.4 Concurrency limit: maximum 8 branches

**Maximum 8 branches per `control.parallel` node**, enforced twice:

- **At definition validation.** A `control.parallel` node with more than 8 children is refused
  with `VALIDATION_FAILED` (naming the node path and the count). The definition is not saved.
- **At runtime (re-check).** Before the parallel node first executes, the interpreter
  re-checks the branch count against the stored definition; a definition that somehow carries
  more than 8 branches (e.g. validated under an older catalogue) fails the node with
  `PARALLEL_BRANCH_LIMIT_EXCEEDED` instead of executing. Validation is the primary enforcement;
  the runtime check is defence in depth (the pattern Gate 1 uses for relay capabilities).

The limit counts **direct children** of the parallel node. Nested parallel nodes have their
own 8-branch budget; the nesting depth cap (12, Gate 1 — design-only, enforced by validation
tree walk + runtime node-path depth check) bounds total nesting.

## 2. Branch identity and persistence

### 2.1 Stable identity

Each branch is defined by a **stable key** in the definition JSON — a string matching the strict
step-key rule (`^[A-Za-z][A-Za-z0-9_]{0,63}$`, Gate 1 / Phase 1) — e.g. `"backup"`,
`"precheck"`. The key is author-controlled and immutable for the life of the definition version:
renaming a branch in a new definition version creates a *different* branch identity (a new
version is a new definition; in-flight instances keep running the version they started with).

### 2.2 Persistence: one row per branch, one row per step

Each branch is represented as a **distinct child node row** in the Gate 1-designed
`workflow_exec_nodes` table, under the path:

```
steps.<parent_key>.branches.<branch_key>
```

The branch row is a *container* node row: it carries the branch's own `status`, `attempt`,
`output_ref` (the branch's aggregated output reference, §4), and Gate 2's
`logical_operation_id` (the branch container itself performs no external effect, so its id is
used only for identity/correlation, never for dispatch). Steps inside a branch are rows under:

```
steps.<parent_key>.branches.<branch_key>.steps.<step_key>
```

Each step row is independent: its own `status`, `attempt`, `output_ref`, `error_code`,
`logical_operation_id` (Gate 2 — one per (instance_id, parent_path, branch_name, step_key)),
lease, and fence generation. A branch's steps never share a row with a sibling branch's steps,
and no branch ever writes to another branch's rows. The parent parallel node row
(`steps.<parent_key>`) carries the join state: `branch_count`, `terminal_branch_count`,
`cancellation_requested_at` (nullable, §3.1), `fail_fast` (boolean, from the definition),
`executionMode: "interleaved-v1"`.

### 2.3 Branch lifecycle

| Branch status | Meaning |
|---|---|
| `pending` | Not started; no lock acquired |
| `running` | At least one step executed or in progress; lease live on the current step |
| `waiting` | Current step is `waiting` (timer/signal); yields (§1.2) |
| `completed` | All steps completed |
| `failed` | A step failed terminally (attempts exhausted or non-retryable) |
| `uncertain` | A step is `uncertain` (Gate 2); the branch cannot proceed until it resolves |
| `cancelled` | Cancelled by a `failFast` cancellation request (§3.1) or parent cancellation (§5.3); terminal |
| `skipped` | Never selected (reserved; a branch is never skipped by the join — every declared branch runs) |

Branch status is **derived, not stored independently**: it is computed from the branch's step
rows (and, for `cancelled`, from `cancellation_requested_at`) in the same transaction that
updates a step row. The branch row stores the derived status so recovery can read it without
recomputing, but the step rows are authoritative — on snapshot rebuild (Gate 1), branch
statuses are recomputed from step rows, never trusted over them.

## 3. Join semantics and failure propagation

The join is evaluated when a branch reaches a terminal state, and re-evaluated after every
branch transition. The parent `control.parallel` node transitions only when the join rule for
its `failFast` mode is satisfied. The join never re-evaluates a branch condition and never
re-runs a branch.

### 3.1 `failFast: true` (default)

**Trigger.** Any branch transitions to `failed`.

**Action.** The interpreter **immediately** sets `cancellationRequested: true` with a timestamp
(`cancellation_requested_at = now`, one field write on the parent node row, same transaction
as the failing branch's outcome) on **all other running or pending branches**. The request is
a *request*, not a kill (see below). Branches already terminal (`completed` / `failed` /
`cancelled`) are untouched.

**In-flight actions are not killed.** There is no async cancellation in this engine. A branch
currently `running` (a step dispatched, outcome not yet recorded) is allowed to complete: its
step runs to its outcome, and the outcome is recorded on its step row normally. But its
**output is discarded from the parent's aggregated output** (§4.3): the branch entry remains
in the map (the result does not disappear), while its `output_ref` is excluded and the entry
is marked `"output_discarded": true`. The audit row of the late branch is preserved in full —
discarding an output value is not discarding the record that the branch ran.

**Uncertain branches are not cancelled.** A branch in status `uncertain` (Gate 2) is excluded
from the cancellation request: its effect is unknown, and "cancelling" a request for an effect
that may already have landed is meaningless. The branch must reconcile first (§3.3); only
after it resolves to `completed` or `failed` does the join re-evaluate. (This is the
`failFast`-suspension rule from the cross-gate consistency report.)

**Parent state.** The `control.parallel` node transitions to `failed` with
`error_code: "PARALLEL_BRANCH_FAILED"` once all non-`uncertain` branches are terminal
(completed branches keep their status; pending branches that never started become `cancelled`
when the request is applied at their first selection — a `pending` branch with a cancellation
request transitions directly to `cancelled` without executing any step). The parent node does
**not** wait for `uncertain` branches: the parent's failure is already determined by the
failed branch, so waiting would only delay a known failure for information that cannot change
it. **But the instance does not proceed to compensation while any branch is `uncertain`.**
(CORRECTED — consolidated correction pass, 2026-12-04; the previous revision let the parent fail
*and* instance failure start compensation while an external side effect was still uncertain, so
compensation could run against an assumed outcome. That is withdrawn.) The instance failure
transition (Gate 1 I-6, failed-first, OD-12 — unchanged) sets `compensation_phase =
'needs_intervention'` instead of `'running'`/`'not_started'` whenever one or more nodes are
`uncertain` or `state-check` at failure time, and compensation does not start until every such
node is resolved through the resolution-only exception (Gate 1 §8 rule 2b): `workflow.reconcile`
or `checkStep` may move the node to `completed` or `failed` (verdict with evidence); `retry` is
refused on a terminal instance. When the last `uncertain`/`state-check` node resolves, the phase
moves `needs_intervention → pending` in the same transaction (audit +
`molecule.workflow.compensation.unblocked` event), and the operator resumes compensation via
`workflow.resume_compensation` or abandons it. The uncertain branch's resolution is recorded on
its own rows; it cannot reopen the parent, per Gate 1 terminal-state protection. This is the
precise form of the suspension rule: `failFast` is suspended for the uncertain branch *as a
branch* (it is not cancelled, it reconciles on its own timeline), not for the parent join — and
the *instance* waits in `needs_intervention` for the branch's outcome before compensating. The
full lifecycle is `phase-2-to-final-contract-matrix.md` §6. The cross-gate report records this
clarification (§2, and contradiction C-4 in §5, of the consistency report).

### 3.2 `failFast: false`

**Trigger.** A branch fails.

**Action.** Nothing is cancelled. All eligible branches continue to run to a terminal state
(`completed`, `failed`, or `cancelled` — `cancelled` only via parent cancellation, §5.3).

**Parent state.** The `control.parallel` node transitions to `completed` **if and only if**
all branches are `completed`. If any branch is `failed`, the parent transitions to `failed`
(with `error_code: "PARALLEL_BRANCH_FAILED"`), **but all branch outputs are retained** in the
aggregated result — including the failed branches' error codes and the completed branches'
output refs (§4). The parent waits for every branch, including `uncertain` ones: the join does
not evaluate while any branch is `uncertain` (§3.3), because a branch that resolves to
`completed` vs `failed` changes the parent's outcome under `failFast: false`.

### 3.3 Join suspension on `uncertain`

| `failFast` | Uncertain branch present | Join behaviour |
|---|---|---|
| `true` | Yes | Parent node fails once all *other* branches are terminal; the uncertain branch reconciles independently afterwards and cannot reopen the parent — but the *instance* does not proceed to compensation: `compensation_phase` is `needs_intervention` until the branch resolves (corrected — see §3.1) |
| `false` | Yes | Join suspended: parent stays `running` until the uncertain branch resolves to `completed` or `failed`, then the join evaluates |

The asymmetry is deliberate: under `failFast: true` the parent outcome is already determined
by the failed branch, so waiting would only delay a known failure; under `failFast: false`
the uncertain branch's outcome *is* the parent outcome, so waiting is required.

### 3.4 Cancellation request vs cancellation

`cancellationRequested` is a *request* recorded on the parent row with a timestamp. Its
effects, applied at the next point each branch is touched:

- A `pending` branch with a live request transitions to `cancelled` without executing.
- A `waiting` branch with a live request transitions to `cancelled` (its timer/signal is left
  to expire harmlessly; `processTimers` / `signal_instance` skip `cancelled` branches — a
  timer firing for a cancelled branch marks the timer fired and does nothing else).
- A `running` branch is **not** interrupted; the request applies when its current step
  reaches an outcome (§3.1). If the step completes, the branch becomes `completed` and its
  output is discarded per §4.3; if the step fails, the branch becomes `failed`.
- An `uncertain` branch ignores the request until it resolves (§3.1).

A cancellation request is never withdrawn. Once `cancellation_requested_at` is set, it stays
set for the life of the parallel node.

## 4. Output contract

### 4.1 The aggregated map

The output of a `control.parallel` node is a **strictly keyed JSON map**, serialized with keys
sorted alphabetically to ensure deterministic hashing:

```json
{
  "executionMode": "interleaved-v1",
  "branches": {
    "backup": { "status": "completed", "output_ref": "sha256:..." },
    "precheck": { "status": "failed", "error_code": "PRECHECK_FAILED" }
  }
}
```

Rules:

- **Keys are branch keys**, sorted alphabetically (byte order) at serialization. The map is
  built from branch rows in key order every time; there is no stored ordering to drift.
- **Every declared branch appears**, exactly once, with its terminal status. No branch entry
  may be added, removed, or renamed after the map is first written — the map is append-only
  in the sense that entries transition from a placeholder (`{"status": "running"}`) to their
  terminal form, but the key set is fixed at branch creation.
- **`output_ref` is present only for `completed` branches** whose output was not discarded.
  Failed branches carry `error_code` (never a free-text message — Gate 4 §1.4). Cancelled
  branches carry `{"status": "cancelled"}` with no `output_ref` and no `error_code`.
- **The map is the parent node's `output_ref`.** It is written in the same transaction as the
  parent's transition to `completed`/`failed` (Gate 1 one-tx model), and it is scanned as a
  single JSON value before persistence (§4.4).

### 4.2 Deterministic hashing

Because keys are sorted and the value shapes are fixed, the serialized map hashes
deterministically: the same branch outcomes always produce the same bytes, hence the same
SHA-256. The hash is what downstream consumers (evidence references, branch-decision records,
audit rows) carry — never the map itself where a hash suffices (Gate 1: branch-decision
records store paths + SHA-256 hash, never values). The map itself is stored once, on the
parent node row.

### 4.3 The discard rule (resolving the brief's §3.1/§4 tension)

Under `failFast: true`, a branch that completes **after** another branch has failed has its
output **discarded from the aggregated output** — but its *result* does not disappear:

- The branch entry **remains** in the map with its true status:
  `{"status": "completed", "output_discarded": true}` — no `output_ref`, no value.
- The branch's `output_ref` **remains on its own node row** (durable, queryable via
  `workflow.describe`) and its audit rows are preserved in full. "Discarded from the
  aggregated output" means exactly: excluded from the parent's map. It never means deleted
  from the node's own record.
- A consumer reading the parent map sees that the branch completed but that its output was
  not propagated. A consumer needing the value must read the branch row directly — and must
  understand that the value was produced *after* the parallel node had already failed, so it
  is evidence, not an input to anything downstream.

Under `failFast: false`, no output is ever discarded: every branch's output is retained in
the map (§3.2).

### 4.4 Secret safety of the aggregated map (Gate 4)

The keyed map is **scanned as a single JSON value before persistence** (Gate 4 §1.3:
`secret_scan::scan_json` at every persistence boundary). If any branch's output is
secret-shaped, the **whole map write is refused** with `OUTPUT_REJECTED`: the parent node
fails (error code `OUTPUT_REJECTED`, no value persisted), the offending branch's output is
not persisted anywhere, and the failure is audited with the field path only — never the value.
No branch can leak a secret into the parent's `output_ref`, and no branch can leak a secret
into a *sibling's* entry either, because the scan covers the map as one value before any of
it is written. (The branch's own node row is subject to the same rule at its own write time —
§4.4 is the second, parent-level check, not the only one.)

## 5. Recovery and crash semantics

### 5.1 Crash mid-parallel

Each branch row is evaluated **independently** during recovery (`recover_instances`, Gate 1):

| Branch state at crash | Recovery action |
|---|---|
| `completed` (step rows terminal) | Untouched — remains `completed` with its output intact |
| `running` with a live lease | Untouched — the owning process may still deliver the outcome |
| `running` with an expired lease | Classified per Gate 2 §5: `uncertain` if the step's action has an external effect and the adapter declares `reconciliationSupport`; otherwise `state-check` |
| `waiting` | Untouched — its timer/signal still exists; it resumes on the next timer firing / signal delivery |
| `pending` | Untouched — re-selected normally |
| `cancelled` | Untouched — terminal |

The parallel node itself **remains `running`** until all branches are terminal (subject to
§3.1's fail-fast rule and §3.3's suspension rule). Recovery never completes a parallel node,
never synthesises a branch outcome, and never re-runs a branch.

**On restart, only the non-terminal branches are advanced.** Completed branches are never
re-executed — their step rows are `completed`, and `advance_instance` skips completed rows.
This is the same guarantee as the sequential interpreter, applied per branch: the branch is
the unit of "already done", not the instance.

### 5.2 Uncertain branches and the join (see also §3.3)

If a branch becomes `uncertain` due to a crash, `failFast` semantics are **suspended for
that branch**: it is not cancelled, it is not failed, and its steps are not re-executed. It
requires reconciliation (Gate 2 §4) before the parent join can evaluate — under
`failFast: false` the join waits for it; under `failFast: true` the parent may fail on the
other branches' account while the uncertain branch reconciles independently afterwards (§3.1).
In neither mode does an uncertain branch's unresolved effect leak into the parent's output:
its map entry stays in placeholder form (`{"status": "uncertain"}`) until it resolves, and if
the parent fails first (fail-fast), the entry is finalised as `{"status": "uncertain",
"output_discarded": true}` — recorded, not hidden. Resolution on a `failed` instance follows Gate 1
§8 rule 2b (completed/failed verdicts only, never `retry`); when the last `uncertain` node on the
instance resolves, `compensation_phase` moves `needs_intervention → pending` in the same transaction
and the operator resumes or abandons compensation (contract matrix §6).

### 5.3 Parent cancellation

If the parent instance is cancelled (`cancel_instance`, Gate 1 I-7 — same-tx cancel of the
instance + all non-terminal nodes), **all running or pending branches are immediately marked
`cancelled`** in that transaction. Completed branches retain their `completed` status and
outputs. `waiting` branches become `cancelled` (their timers/signals are left to expire
harmlessly, §3.4). `uncertain` branches become `cancelled` only after they resolve — a
cancelled instance with an `uncertain` branch keeps the branch row `uncertain` (with the
instance `cancelled`) until reconciliation resolves it, because cancelling an unknown effect
does not make it known; the branch's resolution is recorded for audit, and cannot reopen the
cancelled instance (Gate 1 terminal-state protection). Resolution on a `cancelled` instance follows
the same resolution-only exception (Gate 1 §8 rule 2b: completed/failed verdicts only, never
`retry`, never re-execution — evidence only).

### 5.4 Crash matrix additions (parallel rows)

These rows extend Gate 1 D §9 (33 rows). Each names the durable state, the recovery action,
and the expected result.

| # | Crash point | Durable state | Recovery / next step | Expected result |
|---|---|---|---|---|
| P-1 | Mid-pass, branch A completed a step, branch B mid-step | A step rows `completed`; B step `running`, live lease | None (live lease) | B's outcome tx records normally; A is never re-executed |
| P-2 | Mid-pass, engine dies; B's step lease expired | B step `running`, stale lease | Gate 2 classification | B → `uncertain` (reconcilable) or `state-check`; A untouched; parent stays `running` |
| P-3 | Branch A failed, cancellation requested, engine dies before B sees it | Parent `cancellation_requested_at` set; B `pending` | None (request is durable) | On next advance, B transitions to `cancelled` without executing |
| P-4 | Branch A failed, B in-flight, engine dies; B completes after restart | B step `running`, stale lease → `uncertain` → reconciled `completed` | Reconciliation (§5.2) | B's output discarded from the parent map (`output_discarded: true`); B's row + audit preserved; parent `failed` |
| P-5 | Parent cancelled mid-parallel | Instance `cancelled` (same tx as branch cancels) | None | Running/pending branches `cancelled`; completed branches keep outputs |
| P-6 | Crash while writing the aggregated map | Parent still `running`; map not written | None | Map is written (or refused with `OUTPUT_REJECTED`) only in the parent's transition tx; a partial map never exists |
| P-7 | `uncertain` branch + `failFast: false`, engine dies | Branch `uncertain`; parent `running` | Reconciliation on next invocation | Join stays suspended until the branch resolves; then evaluates |

## 6. Loops and nesting

Parallel nodes and loops compose under the same identity scheme (Gate 2 §2.1):

- **Parallel inside a loop:** each iteration gets its own parallel node row
  (`steps.<loop>.iterations.<n>.steps.<parallel_key>`) with its own branch rows and its own
  8-branch budget. Iterations are independent: iteration *n*'s branches never share rows with
  iteration *m*'s.
- **Loop inside a parallel branch:** each branch gets its own loop node row with its own
  iteration rows. A branch's loop failing fails the branch (and via §3, the join).
- **Nesting depth:** the Gate 1 depth cap (12) applies to the node path: a node path deeper
  than 12 segments is refused at validation and re-checked at runtime. Parallel-in-loop and
  loop-in-parallel both consume depth; a definition that nests beyond 12 is refused, not
  truncated.

Loop failure policy itself is OD-2 (Gate 1: recommendation A fail-fast; continue-on-error is
a Phase 2.1 extension). Gate 3 does not re-decide it: a loop that fails fails its containing
branch (if inside a branch) or its containing step sequence, exactly as a failed step would.

## 7. Acceptance criteria

### 7.1 A1 — `failFast: true` discards late output, preserves the audit row

**Setup:** a `control.parallel` node, `failFast: true`, branches `backup` (slow) and
`precheck` (fast, fails). **Expected:** `precheck` fails → `cancellation_requested_at` is set
on the parent; `backup` completes afterwards; the parent is `failed` with
`PARALLEL_BRANCH_FAILED`; the aggregated map contains `backup: {"status": "completed",
"output_discarded": true}` with **no** `output_ref`; `backup`'s own node row still carries its
`output_ref`, and its audit rows are intact.

### 7.2 A2 — Crash leaves completed branches intact

**Setup:** a parallel node with three branches; crash after branch A completes and while B
and C are mid-step. **Expected on restart:** A remains `completed` with its output; B and C
are classified per Gate 2 §5 (uncertain or state-check); on the next advance, only B and C
are advanced — A is never re-executed, and its output is never re-fetched.

### 7.3 A3 — Aggregated output is deterministic and secret-safe

**Setup:** a parallel node whose branches complete in varying order across runs (timers with
different delays), one branch returning a value containing a simulated secret pattern.
**Expected:** the serialized map is byte-identical across runs (keys sorted); the secret
pattern is refused at the parent's map write with `OUTPUT_REJECTED`; the parent node fails
without persisting the map; no secret value appears in any node row, audit row, or event.

### 7.4 A4 — `failFast: false` retains all outputs

**Setup:** a parallel node, `failFast: false`, branches `a` (completes), `b` (fails), `c`
(completes). **Expected:** the parent is `failed` with `PARALLEL_BRANCH_FAILED`; the map
contains all three branches with `a` and `c` carrying their `output_ref`s and `b` carrying its
`error_code`.

### 7.5 A5 — Uncertain branch suspends the join (`failFast: false`)

**Setup:** a parallel node, `failFast: false`, branch A completes, branch B becomes
`uncertain` (crash after external success, before outcome tx). **Expected:** the parent stays
`running` (join suspended); after B reconciles to `completed`, the join evaluates and the
parent becomes `completed` with both outputs in the map.

### 7.6 A6 — Branch limit enforced twice

**Setup:** a definition with a `control.parallel` node carrying 9 branches. **Expected:**
validation refuses with `VALIDATION_FAILED` (branch count named); the definition is not saved.
Separately, a stored definition carrying 9 branches (crafted under an older catalogue) fails
its parallel node at runtime with `PARALLEL_BRANCH_LIMIT_EXCEEDED` instead of executing.

### 7.7 A7 — Parent cancellation cancels branches atomically

**Setup:** a parallel node with one completed branch, one running branch, one pending branch;
cancel the instance. **Expected:** one transaction marks the instance `cancelled` and the
running + pending branches `cancelled`; the completed branch keeps its status and output.

## 8. Open decisions

### G3-OD-1 — `failFast: true` + `uncertain`: parent waits, or fails without the branch? — RECOMMENDATION A (REVISED — consolidated correction pass, 2026-12-04; §3.1, §3.3)

- **A (recommended, revised):** the parent *node* transitions to `failed` once all *other*
  branches are terminal; the uncertain branch reconciles afterwards and cannot reopen the parent;
  **but the instance does not proceed to compensation while the branch is `uncertain`** — the
  instance failure sets `compensation_phase = 'needs_intervention'` until the branch resolves, and
  only then does compensation start (operator-resumed). Rationale: the parent outcome is already
  determined, so the join need not wait; but compensation must never run against an assumed outcome,
  so the *instance* waits in a non-executing phase for the unknown effect to be established. The
  previous form of this recommendation (parent fails *and* compensation starts) is withdrawn: it
  violated the invariant that compensation never runs against an assumed outcome.
- **B:** the parent waits for the uncertain branch before failing. Rejected: it delays a
  known failure and conflates "the branch's effect is unknown" with "the parent's outcome is
  unknown" — they are different unknowns.
- **Blocks Phase 2** if undecided: determines the join evaluation rule and the compensation gate.

### G3-OD-2 — Discarded output: excluded from the map, or included with a marker? — RECOMMENDATION A (entry kept, value excluded, marker set; §4.3)

- **A (recommended):** `{"status": "completed", "output_discarded": true}`, no `output_ref`.
  Rationale: satisfies both the brief's §3.1 (output discarded) and §4 (no result disappears).
- **B:** omit the branch entry entirely. Rejected: contradicts §4 and hides that the branch ran.
- **Blocks Phase 2** if undecided: determines the map schema.

### G3-OD-3 — Should a `waiting` branch count against the advance guard? — RECOMMENDATION A (no)

- **A (recommended):** a yielded branch consumes a status check per pass, not a guard step.
  Only executed steps consume the guard. Rationale: the guard bounds *work*, and a yielded
  branch performs none.
- **B:** each pass over a waiting branch consumes a guard step. Rejected: a parallel node
  with several long-waiting branches would exhaust the guard doing nothing, starving other
  instances.
- **Does not block Phase 2** (either choice is implementable); record the owner's preference.

### G3-OD-4 — Nested parallel nodes: one shared 8-branch budget, or 8 per node? — RECOMMENDATION A (8 per node, §1.4)

- **A (recommended):** each parallel node has its own budget of 8; depth cap 12 bounds total
  nesting. Rationale: per-node budgets are enforceable locally at validation; a shared budget
  would need a whole-definition branch count with unclear semantics for loops (per-iteration
  budgets multiply it anyway).
- **Does not block Phase 2**; record the owner's preference.

## 9. Dependencies and consistency with Gate 1 and Gate 2

| Item | Gate 3 use |
|---|---|
| Gate 1 node rows + node paths (`steps.<key>`) | Branch rows extend the path scheme (`steps.<parent>.branches.<branch>`, `.steps.<key>` inside branches) |
| Gate 1 one-tx-per-transition + fencing | Branch outcome writes and the parent transition are fenced conditional writes; a stale-fence outcome classifies the branch `uncertain` (Gate 2 §3.5) |
| Gate 1 terminal-state protection (B §8 rules 2/2a/2b/3) | A failed parent never reopens; an uncertain branch reconciling afterwards cannot reopen it (§3.1); compensation does not start while an uncertain node is outstanding — the instance waits in phase `needs_intervention` (contract matrix §6), which is not a waiting compensation step and does not violate OD-20 (waiting *compensation steps* remain prohibited) |
| Gate 1 recovery: classify/quarantine only (D §8) | Recovery classifies branches independently (§5.1); never completes a parallel node |
| Gate 1 OD-1 (parallel mode) | Recommendation A interleaved — adopted here as the v1 model (§1.1) |
| Gate 1 caps (advance guard 100/call, depth 12, steps 500, definition 256 KiB) | Guard shared across branches (§1.3); depth cap applies to node paths (§6); steps cap counts all branch steps |
| Gate 2 `logical_operation_id` | One per branch step (§2.2); branch containers carry one for identity only |
| Gate 2 `uncertain` + reconciliation | Branch-level uncertainty suspends the join per §3.3; recovery classification per §5.1 |
| Gate 2 refusal rule (§2.4) | A non-idempotent action inside a parallel branch body is refused at validation (a branch is a re-execution scope) |
| Gate 4 secret scanning (§1.3) | Aggregated map scanned as a single JSON value; `OUTPUT_REJECTED` on detection (§4.4) |
| OD-20 (waiting compensation prohibited) | Untouched: parallel branches never appear in compensation; compensation never waits |

## 10. Revision record

| Revision | Date | Inspection HEAD | Change |
|---|---|---|---|
| Gate 3 (initial) | 2026-12-04 | `8542131` | First design: interleaved round-robin model, branch identity/persistence, join semantics for both `failFast` modes, output contract with discard-rule resolution, crash semantics, acceptance tests A1–A7, open decisions G3-OD-1–G3-OD-4. Brief corrections recorded in §0.3 (no parallel/loop/branch code exists; 8-branch cap unenforced in code; §3.1/§4 tension resolved in §4.3). |
| Gate 3 (consolidated correction) | 2026-12-04 | `e580460` | B5: failFast/uncertain/compensation contract corrected — parent node still fails without waiting, but the instance waits in `compensation_phase = 'needs_intervention'` while any branch is `uncertain` and compensation does not start until resolution (Gate 1 §8 rule 2b, added by the same pass; contract matrix §6). G3-OD-1 recommendation revised accordingly (still open). §5.2/§5.3 resolution-on-terminal-instance rules added. Design only; not approved. |

**Status: GATE 3 READY FOR ARCHITECTURE REVIEW** (pending the parent verification and the
project owner's review; ready for review ≠ approved). Corrected in the consolidated correction pass
(2026-12-04, HEAD `e580460`); the corrections above are part of the review, not a new approval.
