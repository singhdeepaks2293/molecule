# Gate 1 — Open Decisions

> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> Companion to [A — Container-State and Recovery Contract](gate-1-container-state-and-recovery.md),
> [B — State Machines](gate-1-state-machine.md),
> [C — Execution-State Schema](gate-1-execution-state-schema.md),
> [D — Recovery Algorithm](gate-1-recovery-algorithm.md).
>
> Baseline: repo `~/workspace/molecule`, branch `main`, HEAD `229db2f`, schema v24.
> Design only — no implementation is authorized by this document.
>
> How to use this document: each decision states the question, the options
> with their trade-offs, the recommendation made in this gate (and why), the
> risk if decided the other way, and what approval it needs. A recommendation
> is not an approval: the project owner decides each OD, and Phase 2 must not
> start until the ODs marked **blocking** are decided. Decisions marked
> **deferrable** may be taken during Phase 2 design review without blocking
> the Phase 2 start, because the architecture accommodates either outcome.

## 1. Decision register

### OD-1 — Parallel execution mode in v1 [BLOCKING]

**Question:** How does `control.parallel` execute branches in Phase 2, given
the engine is single-threaded with serialized RPC and no background thread?

| Option | Pros | Cons |
|---|---|---|
| **A. Interleaved (recommended)** — round-robin one step per branch per advance pass, within the 100-step guard; a waiting branch yields | Preserves the full §A4.4 output contract with existing machinery; a waiting branch does not stall the others; no threads, no second runtime; per-branch rows already support it | Not true concurrency — branches do not run simultaneously; a branch's step still blocks the advance call while it runs (same as today for any step) |
| B. Sequential branch-by-branch | Simplest; trivially correct ordering | A waiting branch stalls all later branches for the whole wait; a long branch starves the rest; poor fit for the "parallel" name the UI will show |
| C. True concurrent execution (threads) | Real parallelism | Contradicts the approved single-engine model (one SQLite connection, serialized RPC); needs a locking design, thread-safe SQLite access, and a new failure model — a project of its own, not a Phase 2 feature |
| D. Defer `control.parallel` execution to a later phase (state model only now) | Zero execution risk in Phase 2 | The plan §4.4 contract goes unproven; the graph editor (Phase 6) would offer a control it cannot run |

**Recommendation: A.** It is the only option that delivers the approved
contract inside the approved architecture. The node records
`executionMode: "interleaved-v1"` so a future concurrent executor can
distinguish v1 histories.

**Risk if decided otherwise:** B ships a misleading "parallel" that behaves
sequentially under waits; C reopens the architecture (single-writer SQLite,
serialized RPC) and invalidates the BLOCKER-4 decision; D leaves the most
complex container unproven until Phase 6.

**Approval needed:** Project owner confirms A (or picks B/D with the
consequences above). Blocks Phase 2: the interpreter's advance loop shape
depends on it.

### OD-2 — Loop failure policy [BLOCKING]

**Question:** When one iteration of a `control.loop` fails, what happens to
the loop?

| Option | Pros | Cons |
|---|---|---|
| **A. Fail-fast (recommended)** — the loop fails, the instance fails (after compensation) | Matches the plan's `failFast = true` default; simplest to reason about and to test; completed iterations keep their outputs | One bad device out of 1,000 fails the whole run; operators must re-run or split the list |
| B. Continue-on-error flag (`continueOnError: true` per loop) | Tolerant of single-device failures — the realistic network-ops case | Needs a defined output shape for failed iterations (what does `(stepKey, n)` hold when iteration `n` failed?); complicates the keyed-output contract and Gate 5 tests; the flag's interaction with retry budgets is unspecified |

**Recommendation: A for v1**, with B recorded as a Phase 2.1 extension once
the keyed-output contract for failed iterations is defined (Gate 3 owns
that shape). The state model already records per-iteration statuses, so
adding B later costs no redesign.

**Risk if decided otherwise:** B without a defined failed-iteration output
shape produces ambiguous state (is iteration `n`'s output missing, an
error object, or a partial?) that recovery cannot interpret.

**Approval needed:** Project owner confirms fail-fast for v1. Blocks Phase 2:
the loop's failure transition is in the interpreter's core path.

### OD-3 — Per-action timeout vs the step lease [DEFERRABLE]

**Question:** The plan §6 lists "Default action timeout: 300 seconds" as a
cap, but no per-action timeout exists in code — only the 300 s step lease
(`STEP_LEASE_SECS`, `workflow.rs:120`). Is the lease the timeout, or is a
distinct timeout needed?

| Option | Pros | Cons |
|---|---|---|
| **A. Lease-as-timeout in v1 (recommended)** — the 300 s lease bounds the lock; a long action is not killed (no async runtime exists to kill it), it completes and its outcome is recorded; if the process died meanwhile, the node is `state-check` | No new mechanism; honest about what the engine can do (it cannot interrupt a synchronous call); matches today's behaviour | A hung Relay call can hold an advance call indefinitely; the lease expiry does not stop the call, only the *next* recovery's classification of it |
| B. Distinct action timeout with cancellation | A hung action is actually stopped | Requires interrupting a synchronous engine operation — needs threads or async, i.e. a runtime change far beyond Gate 1; the "cancellation" of an in-flight device operation is itself uncertain (Gate 2) |

**Recommendation: A**, and record the plan §6 "Default action timeout"
row as *implemented by the step lease* in v1, with B deferred to a future
gate if a cancellable execution model is ever adopted.

**Risk if decided otherwise:** B without a runtime model is unimplementable
and would be silently dropped — the worst outcome for a safety-relevant cap.

**Approval needed:** Project owner confirms the lease-as-timeout reading
(and the plan's §6 row is annotated accordingly). Deferrable: the
interpreter works identically under A while the decision is pending, as long
as no code claims a distinct timeout exists.

### OD-4 — Node storage: extend `workflow_steps` or create `workflow_exec_nodes` [BLOCKING]

**Question:** Where do container/loop/branch runtime nodes live?

| Option | Pros | Cons |
|---|---|---|
| **A. New table `workflow_exec_nodes` (recommended)** — `workflow_steps` stays as untouched history; lazy conversion builds new rows (§C6.2) | Clean schema: container/iteration/branch columns live where they belong; `UNIQUE (instance_id, node_path)` from day one; old rows are never rewritten | Two tables to consult for history views; one more table in an already large schema (122 tables) |
| B. Extend `workflow_steps` in place | One table; no union queries | `step_key` cannot address iteration scopes (same key recurs per iteration); the table has no `created_at`/`updated_at`; overloading it with container columns leaves ambiguous uniqueness and a decade of mixed shapes |

**Recommendation: A.** The cost (a union in `describe`/`getInstance`) is
confined to read paths; the benefit (unambiguous node identity) is on the
write path, where correctness matters.

**Risk if decided otherwise:** B makes node identity ambiguous inside loops
— the exact class of bug this gate exists to prevent — and any future
uniqueness fix would need a data migration over live rows.

**Approval needed:** Project owner confirms A. Blocks Phase 2: the
migration is written against this choice.

### OD-5 — Resume timing: auto-resume at startup vs resume on next invocation [BLOCKING]

**Question:** After startup recovery quarantines uncertain nodes, when do
safe instances resume execution?

| Option | Pros | Cons |
|---|---|---|
| **A. Resume on the next authorized invocation (recommended for v1)** — manual `workflow.advance`, timer firing, signal, outbox delivery, or `checkStep` resolution | Matches the existing architecture exactly (restart recovery never advances today); no new invoker, no behaviour change at startup; every resumed action is attributable to an authorized call | An instance with no uncertain nodes still waits for someone/something to advance it — same as today, and same as the BLOCKER-4 limitation |
| B. Auto-resume safe instances during startup recovery | Instances self-heal after a restart without operator action | Requires an execution trigger at startup — i.e. the BLOCKER-4 invoker decision, which is reserved for Phase 6; auto-executing actions at startup with no authorized caller is a behaviour change with audit-attribution problems (who is the actor?) |

**Recommendation: A for v1.** B becomes available automatically once the
Phase 6 invoker exists: the resume step is the same `advance_instance`
call, just invoked by the invoker instead of a human. Nothing in this
design prevents B later.

**Risk if decided otherwise:** B without an invoker decision smuggles a
background execution trigger into startup — the exact thing the approved
record's BLOCKER-4 resolution forbids ("no uncontrolled loop").

**Approval needed:** Project owner confirms A for v1. Blocks Phase 2: the
interpreter's startup contract depends on it.

### OD-6 — The `$secretRef` dispatch-time refusal that does not exist [BLOCKING — fix before Phase 2]

**Question:** The Phase 1 report §11 and `secret_scan.rs:40-43` claim
"dispatch refuses `$secretRef` fail-closed", but no dispatch-time check
exists (§A2.6): `scan_json` *allows* the reference form, and
`resolve_value` passes objects through unchanged, so a `{"$secretRef":
"<name>"}` object would reach the action handler as a literal object. What
is done about it?

| Option | Pros | Cons |
|---|---|---|
| **A. Implement the refusal before Phase 2 (recommended)** — a small, separately authorized fix: dispatch refuses any step whose params contain a `$secretRef` object, with a safe error, until the Gate 2 resolution boundary exists | Closes a documented-but-unimplemented security behaviour before the interpreter gives it more ways to be reached (loops, branches, and variables would all multiply the exposure); the fix is small and testable | Needs a separate authorization (it is a code change, and this gate authorizes none) |
| B. Leave it for Phase 2 | No separate authorization round-trip | The interpreter is built on a security premise that is false; every new execution path (loop items, branch inputs, variable bindings) must independently remember to refuse references — the exact diffusion the approved record's layered protection is meant to prevent |
| C. Implement resolution now (resolve references at dispatch) | References become usable | Resolution is Gate 2's boundary by design (approved record §3.3); implementing it inside Gate 1's window would be Phase 2 work without Phase 2 authorization, and without the Gate 2 identity/reconciliation contract it cannot be done safely |

**Recommendation: A.** It is the only option that keeps the security
premises true while the interpreter is built. The refusal is a one-function
check at the dispatch boundary plus tests; it is *not* Phase 2 work.

**Risk if decided otherwise:** B lets a `$secretRef` object flow into
action handlers as a literal, where a handler may log it, echo it in an
output detail, or treat it as data — and C builds the resolution boundary
without its design contract.

**Approval needed:** Project owner authorizes the small pre-Phase-2 fix
(A) as a separate piece of work. Blocks Phase 2: the interpreter's
dispatch boundary must refuse references before it executes anything that
could carry one.

### OD-7 — Branch-decision snapshot: value hash vs full values [DEFERRABLE]

**Question:** What does a branch-decision record store about the values the
condition read?

| Option | Pros | Cons |
|---|---|---|
| **A. Referenced paths + SHA-256 hash of the resolved values (recommended)** | Proves what was decided on without duplicating inputs; cannot smuggle secret-adjacent values into state; bounded size | The values themselves are not in the record — an auditor must re-derive them from the immutable input / step-output records |
| B. Full resolved values | Self-contained audit: the decision record alone explains the branch | Duplicates potentially large inputs; risks persisting secret-adjacent data; unbounded size for large payloads |

**Recommendation: A.** The values remain recoverable (input is immutable,
step outputs are records), so nothing is lost — only duplicated storage is
avoided.

**Risk if decided otherwise:** B stores a second copy of every value any
condition ever read, including values that were secret-scanned at entry but
are secret-*adjacent* (e.g. a device list containing hostnames) — widening
the blast radius of any state leak.

**Approval needed:** Project owner confirms A. Deferrable: the decision
row's columns differ, but the state machine and recovery algorithm are the
same either way.

### OD-8 — The 2,000 log-entries-per-run cap [DEFERRABLE]

**Question:** The plan §6 lists "Log entries per run: 2,000". No such
enforcement exists, and "log entries" is not defined against any current
counter (events per instance? audit rows per instance? step-output lines?).

| Option | Pros | Cons |
|---|---|---|
| **A. Defer with a bounded substitute (recommended)** — the 5,000-executed-steps cap bounds the events an instance can emit (one `step_completed`/`step_failed` per step, plus a bounded number of lifecycle events); define "log entries" precisely in Gate 5 and enforce it there | No invented counter; the real bound (5,000 steps) already limits the volume | The plan's 2,000 number is not literally enforced in v1 |
| B. Enforce a literal 2,000-entry counter (events + audit rows per instance) | The plan number is literally met | Requires defining which rows count, a new counter, and a failure mode when it trips mid-run (fail the instance? stop emitting events? — stopping event emission would break the outbox audit trail) |

**Recommendation: A.** The 5,000-step cap is the operative bound; the
2,000-entry figure needs a definition before it can be enforced honestly,
and that definition belongs with Gate 5's stress tests.

**Risk if decided otherwise:** B enforced without a definition creates a
tripwire that can fail a healthy instance for emitting its own audit trail.

**Approval needed:** Project owner confirms the deferral and the
substitute bound. Deferrable: it affects a counter, not the state model.

### OD-9 — Instance lease duration and renewal [DEFERRABLE]

**Question:** How long is the instance-level lease (§A7), and who renews it?

| Option | Pros | Cons |
|---|---|---|
| **A. 300 s, renewed on every advance touching the instance (recommended)** | Matches the step lease (one number to reason about); renewal is piggybacked on existing calls, so no heartbeat mechanism is needed | An instance that waits for a long time (a `wait.timer` of hours) holds a lease that expires while it waits — harmless (waiting instances need no lease: nothing executes), but the lease then does not prove "an owner is alive" during waits |
| B. Separate heartbeat (e.g. 60 s renewal by the invoker) | A live lease always means a live owner | Needs a heartbeat writer — i.e. the BLOCKER-4 invoker, which does not exist in v1 |

**Recommendation: A.** The lease's job is to serialize *execution*, not to
prove liveness during waits; a waiting instance needs no owner. Revisit
when the Phase 6 invoker exists.

**Risk if decided otherwise:** B without an invoker is unimplementable in v1.

**Approval needed:** Project owner confirms A (300 s, advance-renewed).
Deferrable: the lease columns exist either way; only the renewal call
sites differ.

### OD-10 — `control.wait_approval` in Phase 2 or Phase 3 [BLOCKING]

**Question:** The plan §4.2 lists `control.wait_approval` among the control
steps, but approvals need the Phase 3 `workflow_approvals` table (OD-1 in
the approved record: dedicated table) and the approval service integration.
Does Phase 2 implement it?

| Option | Pros | Cons |
|---|---|---|
| **A. Phase 3 (recommended)** — Phase 2 implements `control.condition`, `control.loop`, `control.set_variable`, and the three existing waits; `control.wait_approval` is designed here (its node shape, waiting semantics, and timeout behaviour) but implemented with the approvals table in Phase 3 | No approval logic is built before its table and SoD rules exist; `wait.signal` already covers the "wait for a human" shape in v1 | The control-step set is incomplete in Phase 2; the graph editor (Phase 6) must not offer `wait_approval` until Phase 3 lands |
| B. Phase 2 with a `wait.signal` alias | The control exists early | An alias is a lie: approval timeout, SoD, and decision recording would be missing, and a workflow that "waits for approval" would actually wait for an arbitrary signal with no approval semantics — a safety-relevant misrepresentation |

**Recommendation: A.** The state model already accommodates the node (it
is a wait node with an approval-row reference); implementing it early as an
alias would create a workflow that claims approval semantics it does not
have.

**Risk if decided otherwise:** B ships approval-*looking* workflows with no
approval enforcement — the exact failure the NEVER list and SoD rules exist
to prevent.

**Approval needed:** Project owner confirms A. Blocks Phase 2: the
interpreter's control-step set depends on it.

## 2. Risks

| # | Risk | Likelihood / impact | Mitigation in this design | Residual owner |
|---|---|---|---|---|
| R-1 | A crash between action completion and outcome recording double-executes a network change on retry | Medium / **High** — the irreducible window (§D4.1) | `state-check` quarantine + human `checkStep`; Gate 2 reconciliation for verifiable actions; never blindly retry | Gate 2 (reconciliation); operator discipline |
| R-2 | The `state_json` snapshot and the rows disagree silently | Low / Medium | Rows win; snapshot rebuilt; disagreement audited (`workflow.state.snapshot_rebuilt`); Gate 5 test asserts agreement after every transition | Phase 2 implementation + Gate 5 tests |
| R-3 | A `$secretRef` reaches an action handler before OD-6 is fixed | Medium / **High** | OD-6 (fix before Phase 2); until then, no interpreter path exists that could carry it further than today's flat steps | Project owner (authorize the fix) |
| R-4 | Loop iteration outputs grow state without bound | Low / Medium | Item keys only; per-iteration rows; 1,000-iteration and 5,000-step caps; snapshot excludes outputs | Gate 5 bounded-execution test |
| R-5 | Recovery is run against a database written by a newer engine | Low / High | Version check quarantines (`UNSUPPORTED_STATE_VERSION`); engine refuses to advance; never resets | Operator (restore from backup) |
| R-6 | The instance lease is mistaken for a liveness proof during long waits | Low / Low | Documented: the lease serializes execution, not liveness (§A7, OD-9) | Documentation |
| R-7 | Branch decisions become un-auditable (hash without values) | Low / Low | Values remain in immutable input / step-output records; the hash binds the decision to them | Gate 4 (evaluator conformance) |
| R-8 | Compensation is assumed to reverse a device change | Medium / **High** | Stated explicitly (§A4.6, §B6): compensation requests a compensating change; reversal is never claimed; partial compensation is a durable, visible state | Operator training; UI must label it honestly |
| R-9 | Interleaved parallel execution is mistaken for true concurrency | Medium / Medium | `executionMode: "interleaved-v1"` recorded on the node; UI must not claim simultaneous execution | Phase 5/6 UI copy |
| R-10 | Lazy conversion of a v0 instance fails mid-advance (corrupt historical row) | Low / Medium | Conversion is one tx with the first transition: on failure the tx rolls back, the instance stays v0, and the operator investigates — the instance is never half-converted | Phase 2 implementation + Gate 5 tests |

## 3. What blocks Phase 2

Phase 2 must not start until **all four gate contracts are approved** (plan
§15) and the **blocking** ODs in §1 are decided: OD-1 (parallel mode), OD-2
(loop failure policy), OD-4 (node table), OD-5 (resume timing), OD-6
(`$secretRef` refusal — fix authorized and landed), OD-10 (`wait_approval`
in Phase 3). Deferrable ODs (OD-3, OD-7, OD-8, OD-9) may be decided during
Phase 2 design review.

In addition, Phase 2 entry requires (from the approved record and the plan):
Gates 2–4 contracts approved; the Gate 5 test plan (structural + bounded
stress) written; the Phase 2 migration number rechecked (OD-8 in the
approved record — v23 is reserved for issue #9); and the BLOCKER-4 invoker
decision recorded for Phase 6 (it constrains timer/schedule semantics, doc
D §8).

## 4. Approval requirements (per decision)

| Decision | Decided by | Evidence required before approval |
|---|---|---|
| OD-1 – OD-10 | Project owner (single decision per OD, or a batch approval of the recommendations) | This document + docs A–D; no code needs to exist |
| OD-6 fix (the `$secretRef` refusal) | Project owner (separate authorization — it is a code change) | A one-function fix + tests; the fix itself is *not* part of this gate |
| Gate 1 as a whole | Project owner / architecture review | This document set + the §5 checklist below |

## 5. Gate 1 acceptance checklist (prompt §17)

| Item | Status |
|---|---|
| Current repository state has been inspected | ✅ — HEAD `229db2f`, tree clean, schema v24 (§A2.1); nothing changed since Phase 1 |
| Phase 1 implementation has been traced | ✅ — catalogue, validation, secret scan, `workflow.catalog.get` (§A2.7) |
| Existing execution-state behaviour is verified | ✅ — `state_json` six keys, `stepResults` never written, unversioned (§A2.3) |
| Container state model is defined | ✅ — §A4.5, §C3.2, §B3 |
| Loop and iteration state model is defined | ✅ — §A4.3, §C3.4, §B4 |
| Branch state model is defined | ✅ — §A4.2, §C3.3, §B5 |
| Checkpointing model is defined | ✅ — §A5.3, §D3 |
| Transactional boundaries are defined | ✅ — §A5.3, §D4 (one tx per node transition + parent advance + event) |
| Recovery algorithm is specified | ✅ — doc D (pseudocode §3, crash scenarios §4, corrupt-state §5) |
| Ownership and lease semantics are defined | ✅ — §A7, §D6 |
| State versioning is defined | ✅ — §A6, §C6 (four versions, never conflated) |
| Legacy compatibility is defined | ✅ — §A9, §C6.2 (lazy conversion, v0 recognition, downgrade policy) |
| Secret-safe state handling is defined | ✅ — §A10, §C7, §D7 |
| Execution limits are accounted for | ✅ — §A8 (caps table with enforcement points; discrepancies documented) |
| Crash scenarios are documented | ✅ — §D4 (per-window, per-container, per-action, recovery/shutdown) |
| State-transition diagrams are complete | ✅ — doc B (instance, step, container, loop, iteration, branch, compensation, recovery) |
| JSON examples are internally consistent | ✅ — §C8 (worked example with consistency checks; illustrative fields marked) |
| Gate 2 dependencies are identified | ✅ — §A12, §D3 step 6, §D4.3 |
| Gate 3 dependencies are identified | ✅ — §A12, §A4.4 |
| Gate 4 dependencies are identified | ✅ — §A12, §A4.2, §C5 |
| Unresolved decisions are explicitly listed | ✅ — this document (OD-1–OD-10) |
| No source code was modified | ✅ — verified by `git status` (§6) |
| No migration was created or modified | ✅ — verified by `git status` (§6) |
| No package or dependency was installed | ✅ — nothing installed |
| No database was modified | ✅ — no database opened for writing; inspection was read-only SQL/grep |
| No Git commit or push was made | ✅ — the five `.md` files are uncommitted working-tree files |

## 6. Verification performed for this gate

- `git branch --show-current` → `main`; `git log --oneline -3` → `229db2f`
  (Phase 1) on `d078154` on `235af36`; `git status --short` → clean before
  writing, and clean except the five new Gate 1 `.md` files after writing.
- `latest_version()` → 24; 48 `MIGRATION_V*` references; v23 has no
  migration (reserved for issue #9).
- Inspection covered `rust/src/workflow.rs` (5,084 lines),
  `rust/src/secret_scan.rs` (394), `rust/src/engine.rs` (relevant sections),
  `rust/src/events.rs` (outbox, `eval_condition`), `rust/src/relay.rs`
  (correlation, signal path), `rust/src/handlers.rs` (dispatch table),
  `rust/src/main.rs` (211 lines), `rust/src/migrations.rs` (v16/v22/v24
  DDL and seeds), plus `docs/schema/05-workflow.md` and the four reference
  documents in `~/workspace/`. Three read-only inspection subagents covered
  the 18 areas of prompt §3.1 in parallel; their evidence was independently
  re-verified by the parent against the code before being used (two of their
  claims were corrected in §A2.6/§A2.8: the readiness report's compensation
  claim and the test-coverage claim).
- No test suite was re-run in this gate: the gate changes no code, so
  re-running suites would prove nothing about the design. The test baseline
  cited is the Phase 1 verification report's (cargo 367/0, pytest 166/3).

## 7. Corrections log (where this gate disagrees with earlier documents)

| Earlier document | Claim | Correction (evidence) |
|---|---|---|
| Readiness report (§Gate 1, §Gate 2) | "compensation is declared but never auto-run" | Wrong — `run_compensation` is called by `fail_instance` (`workflow.rs:2250`). What is true: compensation outcomes are not persisted as rows (§A2.5). |
| Readiness report (Gate 1) | Line numbers `workflow.rs:2254-2263` (state), `:2472` (timers), `:1845` (idempotency key) | Stale after Phase 1. Current: state `:2806-2811`/`:3491-3495`; timers `:3028`; key `:2402`. |
| Phase 1 report §3 D-7 | Caps "depth 12 (inherited), 1,000 loop iterations (inherited), 5,000 steps/instance (inherited), 2,000 log entries (inherited), 4,000-char outputs (inherited)" | Not enforced in code — no such constants exist (§A2.6, §A8.1). These are plan values awaiting Phase 2 enforcement. |
| Phase 1 report §11; `secret_scan.rs:40-43` | "dispatch refuses `$secretRef` fail-closed" | Not implemented — no dispatch-time check exists (§A2.6). Recorded as OD-6. |
| `docs/schema/05-workflow.md` + `workflow.rs` header | "state transition + event + audit in one transaction per step" | True per phase, not per whole step; audit is outside the tx (§A2.2). |
| This gate's own draft (§A2.8, first version) | "No test covers timer firing or `workflow.cancel`" | Wrong — corrected before delivery: `workflow_timer_fires_via_process_timers` (`rust/tests/workflow_step14_tests.rs:484`) and `workflow_start_signal_cancel_happy_path` (`:420`) cover them. |
