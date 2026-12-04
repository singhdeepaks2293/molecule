# Gate 1 — Open Decisions

> **Gate 1 Revision 1 (R1) — 2026-12-04 (issue #26).**
>
> Baseline commit `229db2f` (Phase 1); current inspection commit `e4f0f99`
> ("Automation Studio Gate 1 design"). Design-only revision — no source
> code, migration, database, or other file was modified by R1, and no commit
> or push was made.
>
> Verified-vs-proposed behaviour: statements about the current codebase in
> this revision rest on read-only inspection at `e4f0f99` (see §6); anything
> labelled *proposed* — the `workflow.recover`, `workflow.resume_compensation`
> and `workflow.abandon_compensation` RPCs, the `workflow_instance_inputs` /
> `workflow_variables` tables, the maintenance tick, owner tokens, fence
> generations, `interpreter_version` / `engine_build` columns, and the
> compensation-phase values — does **not** exist in code yet and is part of
> the Phase 2 design this gate prepares.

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

### OD-11 — Maintenance invocation model [BLOCKING]

**Question:** How is recovery invoked after startup, given leases can
expire while the app is open? Verified at `e4f0f99`: the only
lease-expiry comparison in the codebase is `restart_recovery` at startup
(`workflow.rs:2643`). `processTimers` / `outbox.dispatch` are manual
UI-button RPCs only; no periodic invocation exists. The only periodic code
is Electron's 30 s `app.ping` heartbeat (`src/main/bridge.ts:129-156`,
in-flight guard), which never calls `processTimers`. RPC serialization
exists only at the engine's single-threaded stdio loop
(`main.rs:160-207`); Electron bridge/preload have no queue/mutex. The
approved record's "Electron main owns lifecycle coordination with
serialized RPC" is **not** yet implemented.

| Option | Pros | Cons |
|---|---|---|
| **A. 60 s Electron-main tick + `workflow.recover` RPC (recommended)** — Electron main ticks every 60 s while the app is open and the engine is healthy, in-flight guard, stopped on before-quit, via a NEW proposed RPC `workflow.recover` (`workflow:manage`); the RPC runs `recover_instances` with maintenance semantics (classify/quarantine only — never advances, never fires timers, never dispatches the outbox); failure is logged and retried on the next tick | Closes the post-start expiry gap with the same bounded pattern as the existing 30 s heartbeat (in-flight guard, stopped on quit); startup and maintenance share ONE algorithm, `recover_instances`, with different semantics per path; recovery stays attributable and bounded | Needs the new RPC and the tick — both are Phase 2 work, not present today |
| B. Startup-only + on-demand RPC (no tick) | No new periodic mechanism | Leaves the gap open: a lease live at startup that expires later sits unnoticed until the next restart or manual `checkStep` — the exact window the lease exists to close |
| C. Piggyback on `processTimers` | Reuses an existing sweep | Rejected: it couples two unrelated sweeps, changes `processTimers` semantics, and still leaves instances with no due timers unexamined |

**Recommendation: A.** One algorithm (`recover_instances`), three paths:
startup recovery (`Engine::open`, quarantine/classify only, failure aborts
startup); MAINTENANCE recovery (the 60 s tick above); on-demand
`workflow.recover` RPC (returns `{scanned, quarantined,
skippedOwnedByOther, limboCompleted, snapshotRebuilt}`).

**Risk if decided otherwise:** B leaves expired leases undetected for the
whole session, so a crashed-or-stalled owner keeps its nodes locked until
someone restarts or manually intervenes; C hides recovery inside a timer
sweep whose callers do not expect it.

**Approval needed:** Project owner confirms A. Blocks Phase 2 because the
maintenance RPC and tick are part of the interpreter's startup/maintenance
contract.

### OD-12 — Compensation ordering: failed-first vs compensation-first [BLOCKING]

**Question:** Does the instance become `failed` before or after
compensation runs? Verified at `e4f0f99`: `fail_instance` (`workflow.rs:
2234-2267`) runs compensation FIRST, then sets the instance failed.
Compensation steps get NO `workflow_steps` rows; a crash mid-compensation
leaves the instance `running` with an exhausted failed step and no record
of which steps ran; `restart_recovery` cannot see it and
`advance_instance` returns early on the exhausted failed step
(`2347-2357`) — stuck in limbo. A compensation step returning Waiting is
counted as completed and the wait is never honoured.
`parse_steps_json(...).unwrap_or_default()` (`2247`) silently yields EMPTY
compensation on a corrupt definition. Event type
`molecule.workflow.step_compensated` is registered but never emitted. No
compensation column/table exists. `cancel` touches only the instance row
(orphaned running steps stay `running` forever).

| Option | Pros | Cons |
|---|---|---|
| **A. Failed-first (recommended)** — one tx sets `status=failed` + `compensation_phase=running` + emits the `failed` event, then compensation executes as a POST-TERMINAL phase with durable node rows under `compensation.<key>`; declaration order kept; waiting compensation steps wait properly (node `waiting`, phase stays `running`); corrupt definition → phase `failed` with `DEFINITION_UNAVAILABLE`; emit `molecule.workflow.step_compensated` per step | Discovery is a trivial query (`failed` + phase in `pending`/`running`/`needs_intervention`); the terminal status is durable before any post-failure work; every compensation step has a durable row, so a crash mid-compensation is recoverable instead of limbo | Deliberate behaviour change from current code: the `failed` event now precedes `compensation_completed`, and consumers must check `compensation_phase` after `failed` — this must be communicated to consumers |
| B. Keep current order (compensation first, then failed) + recovery join | No event-order change | Rejected: discovery needs a join across instance + step rows + outbox events (`compensation_started` without `compensation_completed`), the outbox is a log not state, and the crash window still strands the instance in `running` with no terminal transition |

**Recommendation: A.** Compensation phase values:
`not_started | pending | running | completed | partial | failed |
needs_intervention | abandoned`. New proposed RPCs
`workflow.resume_compensation` and `workflow.abandon_compensation` (both
`workflow:manage`).

**Risk if decided otherwise:** B keeps the mid-compensation limbo: an
instance that crashed during compensation is indistinguishable from a
healthy `running` instance, and no recovery pass can complete or resume it.

**Approval needed:** Project owner confirms the behaviour change (A) —
this is an explicit approval of changed event ordering and terminal-status
timing, not just a design choice. Blocks Phase 2.

### OD-13 — Immutable instance-input table + payload caps [BLOCKING]

**Question:** Where does immutable instance data live, and what bounds
payload sizes? Verified at `e4f0f99`: event-triggered start input is only
`{triggerEventType, entityType, entityId, aggregateId}`; the full envelope
lives in `triggerEvent`. The original input lives NOWHERE else as a
dedicated column. Delegation lives only in
`state_json.delegation`. Caps actually enforced: 500 steps + 256 KiB
definition, `maxAttempts` 1–10; nesting/loop/5000-step/parallel/
action-timeout/log caps do NOT exist.

| Option | Pros | Cons |
|---|---|---|
| **A. New tables `workflow_instance_inputs` + `workflow_variables` with payload caps (recommended)** — `workflow_instance_inputs` (immutable) and `workflow_variables` (versioned bindings, `checkpoint_seq` + instance `variables_version` counter); snapshot PURELY DERIVED (refs/hashes/counters, no values); instance column `snapshot_hash TEXT`; caps: input 64 KiB, trigger envelope 64 KiB inline (overflow → hash + outbox ref), delegation 16 KiB, variable value 4 KiB, variables total 64 KiB, output detail 4,000 chars, snapshot 128 KiB assert | No blob holds the only copy of anything; sizes are bounded independently of the definition cap; a corrupt snapshot loses nothing authoritative — it is rebuilt from the tables | Two new tables and a migration; snapshot readers must go through the derived-view contract |
| B. Keep the snapshot as the authority for input/trigger/variables with a size bound | No new tables | Rejected: it is exactly the defect the review found (a corrupt snapshot loses the input; the 256 KiB definition cap never bounded payloads) |
| C. Trigger-envelope-by-outbox-reference only (no inline copy) | No inline duplication | Rejected as the sole store: it makes instance recovery depend on outbox retention policy, which is not yet defined |

**Recommendation: A.**

**Risk if decided otherwise:** B keeps a single point of failure for the
instance's only copy of its input — one corrupt `state_json` and the run
is unrecoverable; C ties recovery to a retention policy that does not exist
yet.

**Approval needed:** Project owner confirms A. Blocks Phase 2 because the
migration is written against it.

### OD-14 — Fencing generation model [BLOCKING]

**Question:** How is a stale executor prevented from overwriting a newer
result? Verified at `e4f0f99`: the step-lock UPDATE (`workflow.rs:
2403-2420`) has NO `WHERE status` guard (unconditional overwrite). No
`locked_at` column; no lease renewal anywhere. `locked_by` is the static
`"system:workflow"`. `state_json` is UPDATEd in exactly one place
repo-wide: `restart_recovery` (`2686`, `uncertainSteps` only). No
`wait_approval` concept. `checkStep` never removes the key from
`uncertainSteps`.

| Option | Pros | Cons |
|---|---|---|
| **A. Per-instance generation + conditional writes (recommended)** — owner token UUID per `Engine::open`; instance `owner_token` + `owner_generation INTEGER` (bumps ONLY on ownership change, never on renewal); node `locked_by` = owner token + `fence_generation`; atomic claim / renewal / conditional node claim / conditional completion, with `STALE_FENCE_REJECTED` on 0 rows (no retry, no re-execution) | A stale executor's write is rejected by the row itself, not by a check-then-write race; the generation on the node row is what makes the write conditional | Needs the new columns and conditional-write discipline on every completion path |
| B. Owner token only, no generation | Simpler columns | Rejected: a token comparison at claim time cannot stop an executor that already holds a node lock from writing after reclaim; the generation on the node row is what makes the write conditional |
| C. Distributed lock service | Familiar pattern | Rejected: contradicts the approved local-first model (SQLite is the authority; no Redis) |

**Recommendation: A.** Leases are NOT released on clean shutdown.
Fencing prevents double-WRITE, not double-EFFECT (Gate 2 owns the latter
via stable logical operation ids).

**Risk if decided otherwise:** B leaves the overwrite window open: a
reclaimed executor can still commit its outcome over the new owner's,
producing a result that belongs to nobody; C reopens the architecture.

**Approval needed:** Project owner confirms A. Blocks Phase 2.

### OD-15 — Interpreter version scheme [BLOCKING]

**Question:** How are the six version concepts represented?

| Option | Pros | Cons |
|---|---|---|
| **A. `interpreter_version` TEXT (`<major>.<minor>`) + `engine_build` TEXT diagnostic (recommended)** — six versions, each controlling exactly one thing: definition schema (0/1); catalogue (1); execution-state schema (`execStateVersion` 0/1); database migration/schema (latest 24, DB upgrade ONLY); interpreter/runtime compatibility — NEW TEXT `interpreter_version` (`<major>.<minor>`, e.g. `1.0`); engine build — NEW TEXT `engine_build` (free-form, diagnostics ONLY) | Each version controls exactly one thing; the migration number can never again be mistaken for an interpreter contract | Two new TEXT columns to carry |
| B. Keep R0 `engine_version INTEGER` | No new columns | Rejected: it conflates the migration number with the interpreter contract (the value 24 IS the migration number, not an interpreter version) |

**Recommendation: A.** The R0 `engine_version INTEGER DEFAULT 24`
proposal is WITHDRAWN.

**Risk if decided otherwise:** B lets a future reader (or a future
version check) treat the migration number as the interpreter version and
quarantine or admit instances on the wrong basis.

**Approval needed:** Project owner confirms A. Blocks Phase 2 because the
migration columns depend on it.

## 2. Risks

| # | Risk | Likelihood / impact | Mitigation in this design | Residual owner |
|---|---|---|---|---|
| R-1 | A crash between action completion and outcome recording double-executes a network change on retry | Medium / **High** — the irreducible window (§D4.1) | `state-check` quarantine + human `checkStep`; Gate 2 reconciliation for verifiable actions; never blindly retry | Gate 2 (reconciliation); operator discipline |
| R-2 | The `state_json` snapshot and the rows disagree silently | Low / Medium | Rows win; snapshot rebuilt; disagreement audited (`workflow.state.snapshot_rebuilt`); Gate 5 test asserts agreement after every transition. **R1:** disagreement is now hash-detected at load (instance `snapshot_hash TEXT`), and rebuild is automatic — the snapshot is purely derived (refs/hashes/counters, no values), so a rebuild cannot lose authoritative data | Phase 2 implementation + Gate 5 tests |
| R-3 | A `$secretRef` reaches an action handler before OD-6 is fixed | Medium / **High** | OD-6 (fix before Phase 2); until then, no interpreter path exists that could carry it further than today's flat steps | Project owner (authorize the fix) |
| R-4 | Loop iteration outputs grow state without bound | Low / Medium | Item keys only; per-iteration rows; 1,000-iteration and 5,000-step caps; snapshot excludes outputs | Gate 5 bounded-execution test |
| R-5 | Recovery is run against a database written by a newer engine | Low / High | Version check quarantines (`UNSUPPORTED_STATE_VERSION`); engine refuses to advance; never resets | Operator (restore from backup) |
| R-6 | The instance lease is mistaken for a liveness proof during long waits | Low / Low | Documented: the lease serializes execution, not liveness (§A7, OD-9) | Documentation |
| R-7 | Branch decisions become un-auditable (hash without values) | Low / Low | Values remain in immutable input / step-output records; the hash binds the decision to them | Gate 4 (evaluator conformance) |
| R-8 | Compensation is assumed to reverse a device change | Medium / **High** | Stated explicitly (§A4.6, §B6): compensation requests a compensating change; reversal is never claimed; partial compensation is a durable, visible state. **R1 (compensation ordering change):** consumers must check `compensation_phase` after the `failed` event — the `failed` event now precedes `compensation_completed`, and a `failed` instance with phase `pending`/`running`/`needs_intervention` is mid-compensation, not fully settled | Operator training; UI must label it honestly |
| R-9 | Interleaved parallel execution is mistaken for true concurrency | Medium / Medium | `executionMode: "interleaved-v1"` recorded on the node; UI must not claim simultaneous execution | Phase 5/6 UI copy |
| R-10 | Lazy conversion of a v0 instance fails mid-advance (corrupt historical row) | Low / Medium | Conversion is one tx with the first transition: on failure the tx rolls back, the instance stays v0, and the operator investigates — the instance is never half-converted | Phase 2 implementation + Gate 5 tests |
| R-11 | A lease expires post-startup with no recovery pass | Medium / **High** | Mitigated by the maintenance tick (OD-11: 60 s Electron-main tick + `workflow.recover`, classify/quarantine only) | Project owner (Phase 2 + Gate 5 tests) |
| R-12 | A stale executor overwrites a newer result | Medium / **High** | Mitigated by fencing + conditional writes (OD-14: owner token + `owner_generation`, `STALE_FENCE_REJECTED` on 0 rows) | Phase 2 implementation + Gate 5 tests |
| R-13 | A crash mid-compensation strands the instance in `running` | Medium / **High** | Mitigated by failed-first ordering + limbo detection + `workflow.resume_compensation` (OD-12) | Phase 2 implementation + Gate 5 tests |
| R-14 | The snapshot is the only copy of input/trigger/variables | Medium / **High** | Mitigated by the immutable tables + `snapshot_hash` (OD-13: `workflow_instance_inputs` + `workflow_variables`, snapshot purely derived) | Phase 2 implementation + Gate 5 tests |

## 3. What blocks Phase 2

Phase 2 must not start until **all four gate contracts are approved** (plan
§15) and the **blocking** ODs in §1 are decided: OD-1 (parallel mode), OD-2
(loop failure policy), OD-4 (node table), OD-5 (resume timing), OD-6
(`$secretRef` refusal — fix authorized and landed), OD-10 (`wait_approval`
in Phase 3), OD-11 (maintenance invocation model), OD-12 (compensation
ordering: failed-first), OD-13 (immutable instance-input table + payload
caps), OD-14 (fencing generation model), OD-15 (interpreter version
scheme). Deferrable ODs (OD-3, OD-7, OD-8, OD-9) may be decided during
Phase 2 design review.

In addition, Phase 2 entry requires (from the approved record and the plan):
Gates 2–4 contracts approved; the Gate 5 test plan (structural + bounded
stress) written; the Phase 2 migration number rechecked (OD-8 in the
approved record — v23 is reserved for issue #9); and the BLOCKER-4 invoker
decision recorded for Phase 6 (it constrains timer/schedule semantics, doc
D §8). The R1 decisions — one `recover_instances` algorithm with startup /
maintenance / on-demand paths, failed-first compensation with durable
`compensation.<key>` rows, the `workflow_instance_inputs` /
`workflow_variables` tables with payload caps, owner-token + generation
fencing, and `interpreter_version` / `engine_build` columns — are part of
that entry requirement: the Phase 2 migration and the interpreter's
startup/maintenance contract are written against them.

## 4. Approval requirements (per decision)

| Decision | Decided by | Evidence required before approval |
|---|---|---|
| OD-1 – OD-10 | Project owner (single decision per OD, or a batch approval of the recommendations) | This document + docs A–D; no code needs to exist |
| OD-11 – OD-15 | Project owner (single decision per OD, or a batch approval of the recommendations) | This document (R1) + docs A–D; no code needs to exist |
| OD-12 behaviour change | Project owner (explicit approval of the changed event ordering and terminal-status timing — `failed` before compensation completes — in addition to the design choice) | This document (OD-12, R-8, §7 R1 row (c)); consumers must be told to check `compensation_phase` after `failed` |
| OD-6 fix (the `$secretRef` refusal) | Project owner (separate authorization — it is a code change) | A one-function fix + tests; the fix itself is *not* part of this gate |
| Gate 1 as a whole | Project owner / architecture review | This document set + the §5 checklist below |

## 5. Gate 1 acceptance checklist (prompt §13 — R1)

Each item is marked ✅ with the section that satisfies it, or honestly
OPEN where this document set does not yet satisfy it. Nothing is marked
pass that is not satisfied.

| Item | Status |
|---|---|
| Recovery guaranteed invoked after lease expiry | ✅ — OD-11 (60 s maintenance tick + `workflow.recover` + startup recovery; one `recover_instances` algorithm, three paths) |
| Startup and maintenance consistent semantics | ✅ — OD-11 (same algorithm; startup quarantines/classifies only, maintenance classifies/quarantines only, neither advances) |
| Idle-app behaviour documented | ✅ — OD-11 (tick runs every 60 s while the app is open and the engine is healthy, in-flight guard, stopped on before-quit) |
| Compensation discoverable after restart | ✅ — OD-12 (trivial query: `failed` + `compensation_phase` in `pending`/`running`/`needs_intervention`, plus limbo predicates) |
| Compensation lifecycle explicit | ✅ — OD-12 (phase values `not_started \| pending \| running \| completed \| partial \| failed \| needs_intervention \| abandoned`; `workflow.resume_compensation` / `workflow.abandon_compensation`) |
| Compensation not guaranteed rollback | ✅ — R-8 (compensation requests a compensating change; reversal is never claimed) |
| Immutable input has authoritative store | ✅ — OD-13 (`workflow_instance_inputs`, immutable) |
| Trigger data has authoritative store or defined immutable reference | ✅ — OD-13 (trigger envelope 64 KiB inline; overflow → hash + outbox ref) |
| Variables have authoritative store | ✅ — OD-13 (`workflow_variables`, versioned bindings, `checkpoint_seq` + `variables_version`) |
| Snapshot reconstructable without losing authoritative data | ✅ — OD-13 + R-2 (snapshot purely derived — refs/hashes/counters, no values; `snapshot_hash TEXT`; hash-detected at load, rebuild automatic) |
| Payload limits explicit and independently enforced | ✅ — OD-13 (input 64 KiB, trigger envelope 64 KiB, delegation 16 KiB, variable value 4 KiB, variables total 64 KiB, output detail 4,000 chars, snapshot 128 KiB assert) |
| Unique owner identity | ✅ — OD-14 (owner token UUID per `Engine::open`) |
| Lease generation/fencing defined | ✅ — OD-14 (`owner_token` + `owner_generation`, node `locked_by` = owner token + `fence_generation`; atomic claim/renewal/conditional claim/conditional completion) |
| Stale owners cannot commit | ✅ — OD-14 (`STALE_FENCE_REJECTED` on 0 rows, no retry, no re-execution) |
| Long-running actions have safe ownership policy | ✅ — OD-3 + OD-14 + §7 R1 row (f) (lease-as-timeout; outcome write conditional on fence + owner, rejected if reclaimed) |
| External side effects not assumed atomic with SQLite | ✅ — R-1 (crash window between action completion and outcome recording; `state-check` quarantine, never blindly retry) |
| Gate 2 reconciliation boundaries explicit | ✅ — R-1 + OD-14 (fencing prevents double-WRITE, not double-EFFECT; Gate 2 owns the latter via stable logical operation ids) |
| DB version separate from interpreter version | ✅ — OD-15 (migration/schema latest 24, DB upgrade ONLY; `interpreter_version` is a separate TEXT) |
| Engine build version separate from migration version | ✅ — OD-15 (`engine_build` TEXT, free-form, diagnostics ONLY) |
| SQL definitions and pseudocode agree | ✅ — docs A–D revised to R1; same tables/columns verified by the coordinator's grep sweep (`workflow_instance_inputs`, `workflow_variables`, `snapshot_hash`, `owner_token`/`owner_generation`, `fence_generation`, `compensation_phase` in A §5.1/§7, C §3, D §3/§6, B §2/§6) |
| State diagrams and tables agree | ✅ — doc B revised to R1 (failed-first compensation, 8 phase values); all four Mermaid diagrams checked against their tables after editing |
| JSON examples match the proposed schema | ✅ — doc C §8 rewritten to the derived-only snapshot (`inputRef`/`triggerRef`/`delegationRef`/`variablesVersion`, no values); JSON examples and SQL checked against the new schema |
| Historical v0 instances remain inspectable | ✅ — §A9, §C6.2 (lazy conversion, v0 recognition, downgrade policy; unchanged by R1) |
| Legacy conversion atomic and recoverable | ✅ — R-10 (one tx with the first transition; on failure rolls back, instance stays v0) |
| All crash-injection scenarios have expected outcomes | ✅ — doc D §9, 22-row matrix verified by the coordinator (pipe-counted); every row has a transaction boundary, expected state, recovery action, operator-intervention flag, and named test, including the R1 windows (crash mid-compensation, corrupt definition → `DEFINITION_UNAVAILABLE`, stale-executor write after reclaim) |
| All five documents mutually consistent | ✅ — coordinator's cross-document grep sweep after all five R1 revisions: `engine_version` survives only in withdrawal mentions; phase values, `STALE_FENCE_REJECTED`, `interpreter_version`, `workflow.recover`, `snapshot_hash`, and the two new tables are named identically across docs; no live contradictions found |
| No source code modified | ✅ — verified by `git status` (§6 R1) |
| No migration created/modified | ✅ — verified by `git status` (§6 R1) |
| No database modified | ✅ — no database opened for writing; inspection was read-only (§6 R1) |
| No dependency installed | ✅ — nothing installed |
| No commit or push made | ✅ — this file is an uncommitted working-tree change only (§6 R1) |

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

### R1 verification (2026-12-04)

- HEAD `e4f0f99` ("Automation Studio Gate 1 design"); `git status --short`
  → clean before editing, and clean except this one revised `.md` file
  after editing. No other file touched; no commit or push.
- Inspection at `e4f0f99` by three read-only subagents covering
  lifecycle/RPC, step lifecycle/transactions, and
  compensation/caps/secrets/schema; the parent re-verified their evidence
  against the code before it was used as the ground truth for OD-11–OD-15
  (lease-expiry comparison only in `restart_recovery`, `workflow.rs:2643`;
  `processTimers`/`outbox.dispatch` manual RPCs only; 30 s `app.ping`
  heartbeat in `src/main/bridge.ts:129-156`; engine stdio serialization in
  `main.rs:160-207`; `fail_instance` compensation-first at `2234-2267`;
  unconditional step-lock UPDATE at `2403-2420`; `state_json` written only
  by `restart_recovery` at `2686`; caps actually enforced: 500 steps,
  256 KiB definition, `maxAttempts` 1–10).
- No test suite was re-run in R1 either: design-only gate, same rationale
  as R0 — the gate changes no code, so re-running suites would prove
  nothing about the design.

## 7. Corrections log (where this gate disagrees with earlier documents)

| Earlier document | Claim | Correction (evidence) |
|---|---|---|
| Readiness report (§Gate 1, §Gate 2) | "compensation is declared but never auto-run" | Wrong — `run_compensation` is called by `fail_instance` (`workflow.rs:2250`). What is true: compensation outcomes are not persisted as rows (§A2.5). |
| Readiness report (Gate 1) | Line numbers `workflow.rs:2254-2263` (state), `:2472` (timers), `:1845` (idempotency key) | Stale after Phase 1. Current: state `:2806-2811`/`:3491-3495`; timers `:3028`; key `:2402`. |
| Phase 1 report §3 D-7 | Caps "depth 12 (inherited), 1,000 loop iterations (inherited), 5,000 steps/instance (inherited), 2,000 log entries (inherited), 4,000-char outputs (inherited)" | Not enforced in code — no such constants exist (§A2.6, §A8.1). These are plan values awaiting Phase 2 enforcement. |
| Phase 1 report §11; `secret_scan.rs:40-43` | "dispatch refuses `$secretRef` fail-closed" | Not implemented — no dispatch-time check exists (§A2.6). Recorded as OD-6. |
| `docs/schema/05-workflow.md` + `workflow.rs` header | "state transition + event + audit in one transaction per step" | True per phase, not per whole step; audit is outside the tx (§A2.2). |
| This gate's own draft (§A2.8, first version) | "No test covers timer firing or `workflow.cancel`" | Wrong — corrected before delivery: `workflow_timer_fires_via_process_timers` (`rust/tests/workflow_step14_tests.rs:484`) and `workflow_start_signal_cancel_happy_path` (`:420`) cover them. |
| R0 (this document, §1 OD-15 area) | `engine_version INTEGER DEFAULT 24` proposed as the interpreter version | Withdrawn — the value 24 IS the migration number, not an interpreter version. Replaced by `interpreter_version` TEXT (`<major>.<minor>`, e.g. `1.0`) + `engine_build` TEXT (free-form, diagnostics only). Six versions, each controlling exactly one thing (OD-15). |
| R0 (this document + docs A/C) | Snapshot as the authoritative store for input / trigger / delegation / variables | Replaced — `workflow_instance_inputs` (immutable) + `workflow_variables` (versioned) are the authoritative stores; the snapshot is purely derived (refs/hashes/counters, no values) with instance column `snapshot_hash TEXT` (OD-13). |
| R0 doc A §4.6 vs doc B I-6 | Doc A: "compensation runs after the instance fails"; doc B I-6: "compensation runs first" | Resolved to failed-first-then-compensation (OD-12) — a documented behaviour change: one tx sets `status=failed` + `compensation_phase=running`, then compensation runs post-terminal with durable rows. |
| R0 recovery discovery | Recovery discovery query covered `running`/`waiting` instances only | Extended — misses interrupted compensation and the mid-compensation limbo. Discovery now includes `failed` + `compensation_phase` in `pending`/`running`/`needs_intervention` and the limbo predicates (OD-12). |
| R0 lock claim | Lock claim described as conditional | Wrong — the actual code is an unconditional UPDATE with no `WHERE status` guard (`workflow.rs:2403-2420`). The fencing design (OD-14: owner token + generation, conditional writes, `STALE_FENCE_REJECTED`) corrects this. |
| R0 (OD-3) | "A long-running action completes and its outcome tx still records it" | Corrected — the outcome write is conditional on fence + owner, and is rejected (`STALE_FENCE_REJECTED`) if the lease was reclaimed meanwhile (OD-14, §7 R1 row (f) / OD-3). |
| R0 (recovery pass) | "A node whose lease has not yet expired is re-checked on the next recovery pass" | No such pass existed — the only lease-expiry comparison was `restart_recovery` at startup. The maintenance tick IS that pass now (OD-11: 60 s Electron-main tick + `workflow.recover`). |
