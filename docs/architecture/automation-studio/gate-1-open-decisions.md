# Gate 1 — Open Decisions

> **Gate 1 Revision 12 (R12) — connection/handle ordering fix,
> 2026-12-07 (issue #28).** ChatGPT exact-text R11 review: AGREE
> WITH CHANGES — R11's "confirm both connections before the first
> read" was circular: the engine cannot call `ConnectNamedPipe` on
> the token pipe until it knows `hRead`'s value, which arrives in
> the `HANDLE:` stdin line it was told not to consume first. Qwen
> R11 review: AGREE. R12 fixes the ordering only (doc A §7.1;
> summaries aligned): (1) confirm stdin connection on the known
> standard-input handle, (2) read/validate the `HANDLE:` line,
> (3) confirm token-pipe connection via `ConnectNamedPipe` on that
> handle, (4) read 32-byte token + EOF — all inside the same single
> 5 s monotonic deadline, no RPC or maintenance authority until the
> complete handshake succeeds. Deadline comparison is `>=`
> (equality is expired) with a boundary test. [Withdrawn in R12:
> "the engine confirms both connections before its first read" and
> "the `HANDLE:` line is not consumed until both connections are
> confirmed" — superseded by the sequence above.] OD approvals
> unchanged. Windows remains contract-only, not compiled or run; no
> Windows verification claimed. R12 is documentation only; closure
> of #28 follows the reviewers' agreement on this R12 text.
> Base: R11 `7bcd344`.

> **Gate 1 Revision 11 (R11) — deadline revalidation, ConnectNamedPipe
> lifecycle, cross-platform table correction, 2026-12-07 (issue #28).**
> ChatGPT R10 review: AGREE WITH CHANGES, unconditional AGREE promised
> after three fixes; Qwen R10 review: AGREE. R11 makes exactly those
> fixes in doc A §7.1 (summaries in docs B–E aligned): (1) the 5 s
> deadline is revalidated at EVERY completion — immediate `ReadFile`
> completion consumes its returned byte count directly,
> `GetOverlappedResult` is used only for operations that were pending,
> and any completion observed after the deadline is discarded as
> `TOKEN_READ_TIMEOUT`, never accepted late; tests cover immediate
> completion after the deadline and a pending operation signalled after
> it. (2) The `ConnectNamedPipe` lifecycle for both named pipes is
> specified: main opens both client ends after spawn before writing
> anything; the engine confirms both connections (overlapped
> `ConnectNamedPipe`, `ERROR_IO_PENDING` waited inside the same
> deadline, `ERROR_PIPE_CONNECTED` as already-connected completion)
> before its first read, with the same cancellation/grace/timeout
> contract. (3) The stale cross-platform table's Windows column now
> says named pipe (`CreateNamedPipeW`, `FILE_FLAG_OVERLAPPED`), not
> anonymous pipe / `CreatePipe`. OD approvals unchanged. Windows
> remains contract-only, not compiled or run; no Windows verification
> claimed. R11 is documentation only; closure of #28 follows the
> reviewers' agreement on this R11 text. Base: R10 `5d085f4`.

> **Gate 1 Revision 10 (R10) — Windows overlapped-I/O cancellation,
> 2026-12-07 (issue #28).** ChatGPT R9 review: AGREE WITH CHANGES — one
> TOCTOU remained: an atomic-flag check does not prevent a synchronous
> `ReadFile` issued after the check. Qwen R9 review: AGREE. R10 replaces
> the synchronous reader-thread cancellation claim with the overlapped-I/O
> design in doc A §7.1 steps 1 and 4 (named pipe created
> `FILE_FLAG_OVERLAPPED` — `CreatePipe` cannot request overlapped
> operation — targeted `CancelIoEx`, completion waited before freeing,
> bounded grace, defined non-continuable termination). [Withdrawn in
> R10: "the cancellation state already prevents any next blocking read"
> and every equivalent flag-prevents-read claim.] OD-18/OD-19/OD-22
> approvals are unchanged. Windows remains contract-only, not compiled
> or run; no Windows verification claimed. R10 is documentation only;
> closure of #28 follows the reviewers' agreement on this R10 text.
> Base: R9 `260e325`.


> **Gate 1 Revision 9 (R9) — final-review reconciliation, 2026-12-07
> (issue #28).** Owner instruction (2026-12-07): "Whatever qwen chatgpt n
> you agree together" — recorded as the owner delegating/approving the
> three-reviewer agreed resolution. ChatGPT final review: AGREE WITH
> CHANGES (both original #28 blockers resolved; OD-18/OD-21 register
> contradiction, OD-22 and OD-19 approvals unrecorded, Windows
> cancellation bound unproven, Windows native evidence to state
> honestly). Qwen final review: AGREE. R9 records OD-18, OD-19 and
> OD-22 (option A) as APPROVED, reconciles OD-21's scope, specifies the
> bounded Windows cancellation protocol (doc A §7.1 step 4), and states
> Windows evidence honestly: Linux-only today, Windows transport is
> contract-only, not compiled or run, native-addon/helper prerequisite
> outstanding, no Windows verification claimed. R9 is documentation
> only; it does not itself close #28 — closure follows the reviewers'
> agreement on this R9 text. Base: `521752c` (W12 verified, 591 tests).


> **Gate 1 Revision 8 (R8) — Windows transport correction completion (reader-thread token read, complete stdio/token allowlist, whole-handshake 5 s bound, NB-1 decided, OD-22 detection) + metadata corrections, 2026-12-05
> (issue #26).** Scope: design and research only. No implementation is
> authorized by this document. No source code, migration, database, or
> other file was modified by this revision. R8 was committed as `240a3bd` and pushed 2026-12-05 (the R8 work itself made no commit or push).
>
> Baseline commit `229db2f` (Phase 1); R0 Gate 1 documentation commit
> `e4f0f99` (committed and pushed 2026-12-04); R1 revision commit
> `f9aa7d1` (committed and pushed 2026-12-04); R2 revision commit
> `ef6ca6e` (committed and pushed 2026-12-04); R3 revision commit
> `1598b64` (committed and pushed 2026-12-04); R4 revision commit
> `08435a3` (committed and pushed 2026-12-04); R5 revision commit
> `8542131` (committed and pushed 2026-12-04); R6 revision commit
> `3a504c0` (committed and pushed 2026-12-04; full SHA
> `3a504c0934f72753f4ea57a216de85a79770e21a`); R7 revision commit
> `54239a9` (committed and pushed 2026-12-04; full SHA
> `54239a9bc387a70941d867f2380d947ead18dd29`); current inspection HEAD
> `54239a9`, branch `main`, schema v24, working tree at R8 start: clean
> (`git status --short` empty at R8 start, verified 2026-12-05; full
> breakdown in §6 R8 verification).
> **Code-inspection baseline:** the engine code verified in §6 was
> inspected at `e4f0f99`; no engine code changed between `e4f0f99` and
> `54239a9` — the range contains only documentation commits (verified by
> `git log e4f0f99..54239a9`: `f9aa7d1`, `ef6ca6e`, `1598b64`, `08435a3`,
> `8542131`, `f15d1f9`, `e580460`, `38b00d6`, `3a504c0`, `54239a9`), so the file:line evidence stands. The
> R4 claim that the five documents were "uncommitted working-tree
> changes" with "no commit or push" is corrected here: R4 was committed
> as `08435a3` and pushed 2026-12-04. The R5 claim that the five
> documents were "uncommitted working-tree changes" with "no commit or
> push" is likewise corrected here: R5 was committed as `8542131` and
> pushed 2026-12-04. The R5 revisions in this file are committed at
> `8542131`. The R7 claim that the five documents were "uncommitted working-tree changes"
> with "no commit or push" is likewise corrected here: R7 was committed as
> `54239a9` and pushed 2026-12-04. The R7 revisions in this file are committed at
> `54239a9`.
>
> Verified-vs-proposed behaviour: statements about the current codebase in
> this revision rest on read-only inspection at `e4f0f99` (see §6, and the
> R3 re-inspection in doc A §2.11); anything labelled *proposed* — the
> `workflow.recover`, `workflow.resume_compensation` and
> `workflow.abandon_compensation` RPCs, the `workflow_instance_inputs` /
> `workflow_variables` tables, the maintenance tick, owner tokens, fence
> generations, `interpreter_version` / `engine_build` columns, the
> per-launch maintenance token (OD-18), the in-transaction audit target
> (OD-19), and the compensation-phase values — does **not** exist in code
> yet and is part of the Phase 2 design this gate prepares.

> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> Companion to [A — Container-State and Recovery Contract](gate-1-container-state-and-recovery.md),
> [B — State Machines](gate-1-state-machine.md),
> [C — Execution-State Schema](gate-1-execution-state-schema.md),
> [D — Recovery Algorithm](gate-1-recovery-algorithm.md).
>
> Baseline: repo `~/workspace/molecule`, branch `main`, HEAD `3a504c0` (R0 baseline `229db2f`; R1 `f9aa7d1`; R2 `ef6ca6e`; R3 `1598b64`; R4 `08435a3`; R5 `8542131`; R6 `3a504c0`; code-inspection baseline `e4f0f99` — no engine code changed between `e4f0f99` and `3a504c0`), schema v24.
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
| B. Auto-resume safe instances during startup recovery | Instances self-heal after a restart without operator action | Requires an execution trigger at startup — i.e. the BLOCKER-4 *execution* invoker decision, which is reserved for Phase 6 (not the Phase 2 maintenance tick, OD-16 — the tick classifies/quarantines only and never advances); auto-executing actions at startup with no authorized caller is a behaviour change with audit-attribution problems (who is the actor?) |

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
| B. Separate heartbeat (e.g. 60 s renewal by the invoker) | A live lease always means a live owner | Needs a heartbeat writer — i.e. the BLOCKER-4 invoker, which does not exist in v1. Note the Phase 2 maintenance tick (OD-16) does NOT renew leases: renewal happens only on advance calls that touch the instance (doc A §7); the tick classifies/quarantines only |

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
| **A. 60 s Electron-main tick + `workflow.recover` RPC (recommended)** — Electron main ticks every 60 s while the app is open and the engine is healthy, in-flight guard, stopped on before-quit, via a NEW proposed RPC `workflow.recover` (new narrow permission `workflow:recover`, Admin role only — OD-17, R2); the RPC runs `recover_instances` with maintenance semantics (classify/quarantine only — never advances, never fires timers, never dispatches the outbox); failure is logged and retried on the next tick | Closes the post-start expiry gap with the same bounded pattern as the existing 30 s heartbeat (in-flight guard, stopped on quit); startup and maintenance share ONE algorithm, `recover_instances`, with different semantics per path; recovery stays attributable and bounded | Needs the new RPC and the tick — both are Phase 2 work, not present today |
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
| **A. Failed-first (recommended)** — one tx sets `status=failed` + `compensation_phase=running` + emits the `failed` event, then compensation executes as a POST-TERMINAL phase with durable node rows under `compensation.<key>`; declaration order kept; waiting compensation steps are REFUSED — waiting compensation is prohibited in v1 (OD-20, R4: validation-time `WAITING_COMPENSATION_PROHIBITED`; no compensation node ever enters `waiting`); corrupt definition → phase `failed` with `DEFINITION_UNAVAILABLE`; emit `molecule.workflow.step_compensated` per step | Discovery is a trivial query (`failed` + phase in `pending`/`running`/`needs_intervention`); the terminal status is durable before any post-failure work; every compensation step has a durable row, so a crash mid-compensation is recoverable instead of limbo | Deliberate behaviour change from current code: the `failed` event now precedes `compensation_completed`, and consumers must check `compensation_phase` after `failed` — this must be communicated to consumers |
| B. Keep current order (compensation first, then failed) + recovery join | No event-order change | Rejected: discovery needs a join across instance + step rows + outbox events (`compensation_started` without `compensation_completed`), the outbox is a log not state, and the crash window still strands the instance in `running` with no terminal transition |

**Recommendation: A.** Compensation phase values:
`not_started | pending | running | completed | partial | failed |
needs_intervention | abandoned`. Compensation node states are
`pending | running | completed | failed | skipped` — there is NO
`waiting` compensation node: waiting compensation is prohibited in v1
(OD-20, R4 — validation-time `WAITING_COMPENSATION_PROHIBITED`,
dispatch-time `WAITING_COMPENSATION_UNSUPPORTED`). New proposed RPCs
`workflow.resume_compensation` and `workflow.abandon_compensation` (both
`workflow:manage`).

**Risk if decided otherwise:** B keeps the mid-compensation limbo: an
instance that crashed during compensation is indistinguishable from a
healthy `running` instance, and no recovery pass can complete or resume it.

**Approval needed:** Project owner confirms the behaviour change (A) —
this is an explicit approval of changed event ordering and terminal-status
timing, not just a design choice. The waiting-compensation prohibition
itself is decided separately in OD-20 (APPROVED — PROJECT OWNER DECISION, R5). Blocks Phase 2.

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
| **A. New tables `workflow_instance_inputs` + `workflow_variables` + `workflow_trigger_archive`, with payload caps (recommended, CORRECTED in R2)** — `workflow_instance_inputs` (immutable) and `workflow_variables` (versioned bindings, `checkpoint_seq` + instance `variables_version` counter); oversized trigger envelopes live in the content-addressed `workflow_trigger_archive` (same tx as instance creation; terminal instances retain the envelope for the life of the instance row — R2 retention contract, doc C §3.5); snapshot PURELY DERIVED (refs/hashes/counters, no values); instance column `snapshot_hash TEXT`; caps: input 64 KiB, trigger envelope 64 KiB inline (overflow → archive + hash), delegation 16 KiB, variable value 4 KiB, variables total 64 KiB, output detail 4,000 chars, snapshot 128 KiB assert | No blob holds the only copy of anything; sizes are bounded independently of the definition cap; a corrupt snapshot loses nothing authoritative — it is rebuilt from the tables; no instance input depends on outbox retention | Three new tables and a migration; snapshot readers must go through the derived-view contract |
| B. Keep the snapshot as the authority for input/trigger/variables with a size bound | No new tables | Rejected: it is exactly the defect the review found (a corrupt snapshot loses the input; the 256 KiB definition cap never bounded payloads) |
| C. Trigger-envelope-by-outbox-reference only (no inline copy) | No inline duplication | Rejected as the sole store: it makes instance recovery depend on outbox retention policy — and R2 showed the policy gap is unfixable by a promise alone (terminal instances had no protection). The R2 resolution replaces the outbox reference with the content-addressed `workflow_trigger_archive`, so no instance input depends on the outbox at all |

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
| **A. Per-instance generation + conditional writes against the live parent generation (recommended, CORRECTED in R2)** — owner token UUID per `Engine::open`; instance `owner_token` + `owner_generation INTEGER`; node `locked_by` = owner token + `fence_generation`. **Renewal and claim are two statements with disjoint predicates (R2):** renewal — same token, live lease only, never bumps (`... WHERE owner_token = :mine AND instance_lease_expires_at >= :now`); claim — lease lapsed or absent only, always bumps when it commits (`... WHERE owner_token IS NULL OR instance_lease_expires_at < :now`; the `owner_token = :new` disjunct is REMOVED — a live lease held by the same token is a renewal, never a claim). Generation rule (R2, exact): bumps if and only if a claim commits while the previous lease was lapsed or absent; a same-token reclaim after expiry DOES bump. **Every outcome write compares against the parent instance's CURRENT generation** (`... AND fence_generation = (SELECT owner_generation FROM workflow_instances WHERE id = :instance_id)`), so a stale write is rejected after any reclaim whether or not the node row was touched (proof, doc D §6.3). `STALE_FENCE_REJECTED` on 0 rows (no retry, no re-execution); `checkStep` writes establish ownership first, then write conditional on the node still being `state-check` | A stale executor's write is rejected by the row itself, not by a check-then-write race; the parent-generation comparison closes the R1 window (claim without quarantine yet) that the node-only fence left open | Needs the new columns and conditional-write discipline on every completion path |
| B. Owner token only, no generation | Simpler columns | Rejected: a token comparison at claim time cannot stop an executor that already holds a node lock from writing after reclaim; the generation on the node row is what makes the write conditional |
| C. Distributed lock service | Familiar pattern | Rejected: contradicts the approved local-first model (SQLite is the authority; no Redis) |

**Recommendation: A (R2-corrected).** Leases are NOT released on clean shutdown.
Fencing prevents double-WRITE, not double-EFFECT (Gate 2 owns the latter
via stable logical operation ids). The R1 defect — one claim statement
serving both renewal and reclaim via the `owner_token = :new` disjunct,
and completion compared only against the node's own stamped fence — is
corrected in R2 (doc D §6.3): two statements with disjoint predicates,
and completion compared against the live parent generation, with the
proof that a stale executor cannot commit after any reclaim.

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

### OD-16 — Phase 2 vs Phase 6 maintenance ownership [BLOCKING — R2]

**Question:** Which phase implements the 60 s maintenance tick +
`workflow.recover`, and which implements the Electron-main lifecycle
coordinator / scheduled execution? R1 described the tick as Phase 2 work
(OD-11) in some places and the "maintenance invoker" as a Phase 6 concern
(doc A §7, §12) in others, while the approved record §3.2 reserves the
lifecycle coordinator for Phase 6 — without saying whether the recovery
guarantee exists before Phase 6.

| Option | Pros | Cons |
|---|---|---|
| **A. Split by work type (recommended)** — **Phase 2** implements the 60 s Electron-main maintenance tick + `workflow.recover` RPC: scheduled *maintenance* (classify/quarantine only, never advance, never fire timers, never dispatch the outbox). **Phase 6** implements the full 14-point lifecycle coordinator (approved record §3.2) and scheduled *execution* (timers, schedules, outbox dispatch, web invoker review). The recovery guarantee exists from Phase 2; Phase 6 adds execution, not recovery | The post-start expiry gap (R-11) is closed in Phase 2, the phase that introduces leases; no execution invoker is smuggled into Phase 2 without its contract; the approved record's "lifecycle contract before scheduled execution" is honoured exactly — the tick is not scheduled execution | Two maintenance-related pieces land in different phases; the Phase 2 tick must be explicitly limited so it cannot grow into an execution invoker |
| B. Defer the tick to Phase 6 with the coordinator | One phase owns all background work | Rejected: leaves R-11 open through Phase 2 — a lease expiring while the app is open is never noticed until next startup — while the documents claim recovery is guaranteed. Deferring an essential recovery mechanism while claiming the guarantee is the exact failure the R2 prompt forbids |
| C. Phase 2 tick also fires timers / dispatches the outbox | Fewer idle instances waiting for an advance | Rejected: that IS scheduled execution, which needs the full 14-point lifecycle contract the approved record reserves for Phase 6; it would smuggle an execution invoker into Phase 2 without the shutdown / recovery / concurrency contract |

**Behaviour by state (option A):** **Idle app** — the tick runs every 60 s
while the app is open and the engine is healthy (in-flight guard; a tick
is skipped if the previous one has not returned). **Engine unhealthy** —
the tick skips the call, logs the skip, retries on the next tick; startup
recovery is the backstop (a failed startup recovery aborts startup, doc D
§1). **Shutdown** — the tick stops on before-quit; an in-flight recovery
pass completes or is abandoned mid-tx (rollback; the next pass re-runs it
idempotently); leases are NOT released on clean shutdown, so a restarting
engine reclaims them through the normal claim path. **Restart** — a new
owner token is minted; startup recovery claims every lapsed lease
(bumping `owner_generation`), classifies, and quarantines; the first
authorized advance resumes safe instances.

**Recommendation: A.** The R1 sentences calling the "maintenance invoker"
a Phase 6 concern are corrected to mean the *execution* invoker + full
coordinator (doc A §7, §12; doc D §1).

**Risk if decided otherwise:** B leaves recovery unguaranteed in Phase 2
(the phase that introduces leases); C builds an execution invoker without
its contract.

**Approval needed:** Project owner confirms A. Blocks Phase 2 because the
tick is Phase 2 work and its scope boundary is part of the Phase 2
deliverable.

### OD-17 — Maintenance authorization: who may call `workflow.recover` [BLOCKING — R2]

**Question:** Under what authority does the 60 s tick call
`workflow.recover`, which requires `workflow:manage`? R1 specified the
permission but never defined the actor — and the verified RBAC facts
(fork `f9aa7d1`) rule out every obvious answer.

**Verified facts (read-only inspection at `f9aa7d1`):** `workflow:manage`
is Admin-only (`migrations.rs:2275`); Operator has `workflow:read` +
`workflow:signal` only; `system:workflow` holds ONLY `itsm.change:read`,
`itsm.change:write`, `itsm.sla:read` (`workflow.rs`
`WORKFLOW_PERMISSIONS`) — NOT `workflow:manage`, and it has no session;
`require_session` (`engine.rs:775`) requires a non-empty `sessionId` in
params, empty → `SessionExpired` ("No session supplied"); `app.ping`
requires NO session (`handlers.rs:633`); Electron main forwards the
renderer's `sessionId` (`bridge.ts:660, 667`) and has **no session of its
own**. Consequence: Electron main **cannot** call a `workflow:manage` RPC
by itself — it would need a logged-in Admin's session, which may not
exist and would misattribute system work to a user. Do NOT assume
`system:workflow` (or any existing service identity) possesses
permissions it does not currently have.

| Option | Pros | Cons |
|---|---|---|
| **A. Narrow permission + dedicated actor (recommended)** — new permission `workflow:recover` (Admin role only) + new dedicated actor `system:maintenance`. Two invocation paths: (1) **tick path** — Electron main presents the per-launch maintenance token (OD-18, R4 — inherited-pipe transport, POSIX fd 3 / Windows inherited handle, doc A §7.1; env-var transport rejected); the engine verifies it in memory with a constant-time comparison BEFORE any permission check — a marker supplied by a caller is NOT proof the caller is trusted, and NO engine-side caller check exists (verified: `main.rs` performs no authentication; dispatch receives no caller identity). Main's IPC handler denies `workflow.recover` by method name; the HTTP proxy denies it by method name (403, no engine call); (2) **on-demand path** — a logged-in Admin session (with `workflow:manage` or `workflow:recover`) calls `workflow.recover` explicitly. **Audit:** tick-path rows recorded with actor `system:maintenance` (never a user); on-demand rows with the Admin's user id. **Scope limit:** `workflow.recover` may classify/quarantine only — it cannot advance, fire timers, dispatch the outbox, or execute actions; any attempt is refused | Least privilege: one narrow permission for one narrow job; maintenance works with no Admin logged in; attribution is honest (system actor vs user); the HTTP proxy cannot be used to reach it | Needs a new permission + actor + the token mechanism (OD-18) + the proxy/IPC method denials — all Phase 2 implementation work; the boundary must be enforced, not assumed |
| B. Reuse `workflow:manage` with the Admin's session for the tick | No new permission | Rejected: requires a logged-in Admin at all times — no Admin logged in → maintenance silently stops — and misattributes system work to a user |
| C. Grant `workflow:manage` to `system:workflow` | One-line change | Rejected: grants broad workflow-management authority to a service identity for one narrow job; violates least privilege and the approved record §6 rule (no new permissions/roles without explicit mapping to existing RBAC conventions) |
| D. No-session maintenance endpoint | Simplest tick | Rejected: an unauthenticated RPC that mutates instance state is a privilege-escalation surface, including via the HTTP proxy |

**Recommendation: A.** The tick path is a dedicated system capability
(`workflow:recover` + `system:maintenance`), NOT a user-authorized
invocation; the on-demand path IS user-authorized (Admin session). The
two paths are auditable separately. (R4: the tick path's trust mechanism
is the per-launch maintenance token, OD-18, delivered over an inherited
file descriptor / pipe — the R3 env-var transport is withdrawn; the R2
"local-process trust boundary" wording is withdrawn as an engine-side
check that does not exist; see OD-18 and doc A §7.1.)

**Risk if decided otherwise:** B silently stops maintenance when no Admin
is logged in; C grants broad authority; D creates an unauthenticated
mutation path.

**Approval needed:** Project owner confirms A + the new permission/actor
(new RBAC entries need explicit mapping to existing conventions per
approved record §6). Blocks Phase 2 because `workflow.recover`'s
authorization is part of its contract.

### OD-18 — Maintenance IPC authentication mechanism: how does the engine know a `workflow.recover` call comes from Electron main? [APPROVED — R9, 2026-12-07; formerly BLOCKING — R3, transport corrected R4]

**Question:** The engine cannot distinguish an Electron caller from any
other stdio caller (verified: `main.rs` performs no authentication;
dispatch receives only engine/method/params; `require_session` accepts
only a `sessionId` resolving to a sessions/users row). The R2
"local-process trust boundary" named a check the code does not implement.
What mechanism authenticates the maintenance tick, without an external
identity service, in the local-first Electron deployment?

**Verified facts (read-only inspection at `ef6ca6e`, doc A §2.11):**
Electron main registers exactly ONE IPC handler (`molecule:invoke`,
main.ts:42-46) and performs NO session/permission check of its own
(`handleMethod`, bridge.ts:697-813, forwards verbatim by default).
Preload is a fixed literal allow-list (preload.ts:1123,
`window.molecule`); 415 distinct method strings in the `MoleculeMethod`
union (ipc.ts:621-1080); NO generic/escape-hatch invoke method — a
renderer can call any allow-listed method with arbitrary params
(including any `sessionId`), but cannot call outside the allow-list or
reach stdio directly. The HTTP proxy (scripts/web-server.mjs) has no auth
of its own, no allow-list/deny-list, no header inspection; POST /api/rpc
forwards any method verbatim (body > 10 MiB → 413); the engine validates
`sessionId` against its sessions table and trusts NO caller-supplied
actor/principal field. `app.restartEngine` is handled entirely in main
(bridge.ts:599-614) with NO authorization — reachable by any renderer via
preload; the engine has NO such method, so over HTTP it fails `-32601
Method not found`.

**Verified facts (R4, added):** `/proc/<pid>/environ` is mode 0400 owned
by the process owner — any same-UID process can read another process's
full environment with a plain read (verified live). The engine spawns
Python relay workers without env clearing, so an env-var token would also
be readable in every relay child's environ. This is what kills the R3
env-var transport (option F below).

| Option | Pros | Cons |
|---|---|---|
| **A. Per-launch maintenance token over an inherited file descriptor / pipe (recommended, CORRECTED in R4)** — main generates a random 32-byte token (CSPRNG) at engine spawn, creates a pipe, passes the read end to the child as an extra stdio fd (fd 3 on POSIX; on Windows the read end is passed as an inherited named-pipe server handle (R13) — full POSIX/Windows transport contract and cross-platform comparison table in doc A §7.1, R5 Correction A, exact Windows contract specified in R6), writes the token once, closes its write end; the engine reads the descriptor/handle at startup (exactly 32 bytes, short reads retried, close immediately after reading), holds the token in memory only (never persisted, never logged, never returned). Main sets CLOEXEC / closes fds (POSIX) or uses an explicit inherit list (Windows) so relay children do not inherit the token descriptor/handle; the engine must close it before spawning relay workers. Startup fails closed on a missing, malformed, truncated, or unreadable descriptor/handle. The token is NEVER in any process environment. Main presents it on every tick `workflow.recover` call (dedicated field, distinct from `sessionId`); the engine verifies with a constant-time comparison BEFORE any permission check. Token valid for exactly one engine lifetime; rotation = revocation (engine restart re-establishes authority: main mints a fresh token at spawn; the old token is refused after restart). Main's IPC handler denies `workflow.recover` by method name; the HTTP proxy denies it by method name (403, no engine call). Token is NOT a session: it authorizes exactly one method (`workflow.recover`) with exactly one permission (`workflow:recover`). Principal: `system:maintenance`, exactly one permission `workflow:recover` (Admin role only, OD-17); tick-path audit actor `system:maintenance` (+ `maintenance_tick` marker); on-demand path audit actor = the Admin user's id. No `workflow:manage` for maintenance. Missing/invalid/expired token → refused, no recovery side effect, denial audited | No external identity service; no new dependency; no `/proc/<pid>/environ` or `ps eww` exposure; no child-process inheritance; rotation is revocation; renderer/HTTP forgery requires the 32-byte token, not a forged field; defence in depth (token + IPC deny + proxy deny) | Needs Phase 2 implementation in main (token minting, pipe + fd/handle passing, CLOEXEC discipline on POSIX / explicit inherit list on Windows), the engine (POSIX fd 3 / Windows inherited-handle read at startup, in-memory verification, close-before-spawn), the IPC handler (deny-list), and the proxy (deny-list); if main restarts while the engine keeps running, main must re-spawn the engine (token cannot be re-established to a live engine — by design) |
| B. Trust the stdio channel (status quo ante) — "Electron main is trusted because it holds the stdio handles" | Zero implementation | Rejected: the engine cannot distinguish stdio callers — any local process able to write to the engine's stdin can submit any method today. The "trust boundary" is an assertion, not a mechanism |
| C. Session-based tick (borrow an Admin session) | Reuses existing auth | Rejected (same as OD-17 option B): requires a logged-in Admin at all times; misattributes system work to a user |
| D. Pre-shared secret in a file / in SQLite | Persistent across restarts | Rejected: a secret on disk is readable by any local process with file access — strictly weaker than the in-memory token, and it creates a credential-management problem (rotation, revocation, backup exposure) the token avoids |
| E. Separate Unix-socket / named-pipe maintenance channel with OS credentials | Strong OS-level caller identification | Rejected for v1: new transport, platform-specific (Windows named pipes vs Unix sockets), and the engine's stdio loop is the only existing channel; revisit if the token mechanism proves insufficient |
| F. Env-var transport (R3, WITHDRAWN in R4) — token passed in the child process environment | Same as A in the happy path | Rejected: `/proc/<pid>/environ` is mode 0400 owned by the process owner — any same-UID process can read another process's full environment with a plain read (verified live); `ps eww` exposes it the same way; the engine spawns Python relay workers without env clearing, so an env-var token would also be readable in every relay child's environ. The R3 claims "token never leaves main's and the engine's memory" and disk/log exfiltration "impossible by construction" are WITHDRAWN as stated for env transport |

**Threat model (R4, 8 actors):** (1) renderer-controlled JS — cannot
obtain the token (no env, no fd, no IPC path; IPC deny-list refuses
`workflow.recover` by method name). (2) preload-exposed API callers —
same, not in the preload allow-list, no token. (3) local HTTP clients —
proxy denies `workflow.recover` by method name → 403, no engine call;
forged actor/token fields ignored, denial audited. (4) other local
processes under the same OS account — EXCLUDED from protection against
ACTIVE attack (ptrace, `/proc/<pid>/mem` memory reads); PROTECTED against
PASSIVE observation (no `/proc/<pid>/environ` exposure, no `ps eww`
exposure, no child-process inheritance). (5) other local OS users —
protected. (6) privileged OS administrators / root / CAP_SYS_PTRACE —
EXCLUDED. (7) malicious/compromised plugins/extensions running as the
same user — same as (4): excluded against active attack. (8) remote
network attackers — OUT OF SCOPE (local-first app; the web server binding
0.0.0.0:8080 in Docker is a separate deployment concern). **Residual
risks (stated explicitly):** core dumps may capture heap memory including
the token — deployment should disable/restrict core dumps for the engine
(documented, not guaranteed); a token holder within a launch can replay
it (bearer within one launch) — replay protection is launch scoping +
invalidation on restart, not per-call nonces (HMAC challenge/response
deferred as future hardening, not v1).

**Recommendation: A.** It is the only option that gives the engine
something verifiable to check, without an external identity service and
without weakening the existing trust root (the stdio channel, which any
local process able to write to can already use for no-auth methods —
OD-18 does not make that worse, and it is recorded in doc A §7.1 rather
than hidden). The R3 env-var transport is withdrawn in R4 (option F);
the R3 claims "token never leaves main's and the engine's memory" and
disk/log exfiltration "impossible by construction" are withdrawn as
stated for env transport and replaced by the precise threat model above.

**Risk if decided otherwise:** B leaves maintenance authorization as an
unenforceable assertion — a renderer or HTTP client that reaches the
engine can invoke `workflow.recover`; C silently stops maintenance when
no Admin is logged in; D puts a long-lived credential on disk; F leaves
the token readable by any same-UID process via `/proc/<pid>/environ`,
`ps eww`, and every relay child's environ.

[Superseded in R9: "**Approval needed:** Project owner confirms A + the
token mechanism … Blocks Phase 2 because OD-18 itself is still
undecided. **R8 (2026-12-05):** … OD-18 is the complete authentication
mechanism … and remains OPEN."]

**Status: `APPROVED` (R9, 2026-12-07).** One accurate history, reconciling
OD-18 and OD-21: OD-21 (R5) approved the transport (inherited fd/pipe,
never environment) and, in its status text, also described lifecycle,
constant-time verification, narrow authority, exclusions and residual
risks; OD-18 is the complete authentication mechanism (minting,
transport, verification, rotation, invalidation, IPC/proxy denials,
principal/permission scope, threat model). The owner instruction of
2026-12-07 ("Whatever qwen chatgpt n you agree together"), delegating/
approving the three-reviewer agreed resolution, approves OD-18 option A
in full. OD-21's approval is therefore read as the transport component
of OD-18, not a competing or partial approval of the whole mechanism,
and no OPEN contradiction remains. Implemented and exercised in
Phase 2 W1–W12 (591 tests, Gate 5 A+B pass) on Linux; the Windows
transport remains contract-only (see R9 Windows evidence note, doc A
§7.1). OD-18 no longer blocks anything.

### OD-19 — Audit durability: must a workflow audit row commit in the same transaction as its state transition? [APPROVED — R9, 2026-12-07; formerly BLOCKING — R3]

**Question:** Today `Engine::audit` writes outside the state transaction
and is silently dropped on refusal (177 call sites, result discarded),
while `audit_row` in `restart_recovery` and the relay writes inside the
tx with `?`. The R0/R1/R2 sentence "audit is inside the transaction" is
true only for the recovery/relay paths. What is the single durability
contract for workflow state changes, and what happens when audit
persistence fails?

**Verified facts (read-only inspection at `ef6ca6e`, doc A §2.11):**
`Engine::audit` (engine.rs:567-603) has no `BEGIN`/`COMMIT` of its own;
on failure it returns `Err`, never retries/logs/falls back; every
production caller discards the result (177 `let _ = ….audit(` sites
repo-wide; 23 in workflow.rs; zero propagate with `?`); all 23
workflow.rs audit sites are OUTSIDE any `in_tx` closure.
`workflow.rs::audit_row` (442-480) runs INSIDE the `wf_recovery`
savepoint of `restart_recovery` with `?` (workflow.rs:2698 — a failed
audit row aborts startup); the relay's `audit_row` is inside `in_tx`
with `?` (7 of 9 sites). Outbox event intent IS atomic with state for
workflow/ITSM/relay (enqueue inside `in_tx`; test
`outbox_emission_is_atomic_with_rollback`, workflow.rs:4928-5000),
EXCEPT ECA `notification.sent` (events.rs:2318), check-run emits
(checks.rs:3195, 3324, 3449, 3484), and login-failure/MFA paths
(handlers.rs:1445, 1464, 1487, 1763 — acknowledged best-effort). Failure
combinations verified: state commits + audit fails = routine (row
dropped, success returned); audit commits + state rolls back CAN happen
across separate steps; crash between = state+event durable, no audit
row; retried advance can produce duplicate audit rows (fresh UUIDs, no
idempotency). No fail-closed durability policy for `Engine::audit`
exists today.

| Option | Pros | Cons |
|---|---|---|
| **A. Audit inside the state tx, fail-closed (recommended)** — every workflow audit row is written inside the same `in_tx` transaction as its state transition (the `audit_row` pattern, proven in `restart_recovery` and the relay). A failed audit rolls the transition back and fails the operation visibly and retryably. Per-class fail-closed policy (doc D §7): authorization changes fail closed always; execution progress / recovery / compensation fail closed once OD-19 lands; read-only inspection never fails closed on audit. Recovery audit reasons carry a stable `recovery_run_id` (one UUID per pass) so repeated passes are correlatable and emit nothing new | One contract, no silent gaps; a failed audit cannot leave a committed-but-unaudited transition; the pattern is already proven in code for the recovery/relay paths; the failure matrix (doc D §7) is fully specified | Needs Phase 2 implementation: the 23 post-commit workflow.rs audit sites must move inside their txs; the engine's audit API needs a transactional entry point; callers must propagate the error instead of discarding it |
| B. Keep audit best-effort outside the tx (status quo) | Zero implementation | Rejected: state can commit while its audit row is dropped, with no retry or reconciliation — the audit chain has silent gaps by design, and a crash between state commit and audit persistence leaves an unauditable transition |
| C. Audit in a separate tx, retried | Audit eventually lands | Rejected: a separate tx cannot be atomic with the state change — audit-commits-but-state-rolls-back and state-commits-but-audit-fails both remain possible; retry logic adds a new failure mode (duplicate rows) without closing either gap |
| D. Audit to a separate durable log (file / second DB) | Independent of the SQLite tx | Rejected for v1: a second store needs its own crash/rotation/reconciliation design and breaks the single-file local-first model; revisit only if the in-tx pattern proves unworkable |

**Recommendation: A.** It closes the documented gap with a pattern
already proven in the codebase, and it makes the failure behaviour
visible (rollback + error) instead of silent.

**Risk if decided otherwise:** B leaves the audit chain with silent gaps
— a transition can be durable and unaudited, and no reconciliation can
reconstruct it; C keeps both failure combinations possible.

[Superseded in R9: "**Approval needed:** Project owner confirms A + the
per-class fail-closed policy (doc D §7) … Blocks Phase 2 …"]

**Status: `APPROVED` (R9, 2026-12-07).** Option A is approved under the
owner's 2026-12-07 three-reviewer delegation: every workflow audit row
commits inside the same transaction as its state transition; a failed
audit rolls the transition back and fails the operation visibly and
retryably; per-class policy — authorization changes fail closed always,
execution progress / recovery / compensation fail closed, read-only
inspection never fails closed on audit; recovery audit reasons carry a
stable `recovery_run_id`. Implemented in Phase 2 W1–W12 and verified
(591 tests, Gate 5 A+B pass). OD-19 no longer blocks anything.

### OD-20 — Waiting compensation prohibited in v1 [APPROVED — PROJECT OWNER DECISION]

**Question:** May a compensation step wait (`wait.signal`, `wait.timer`,
`wait.window`)? R3 said waiting compensation steps "wait properly" (OD-12
option A). That is withdrawn in R4: the wait machinery cannot serve a
compensation step, because every wait consumer assumes a non-terminal,
forward-waiting instance.

**Evidence (verified):** the wait *producer* exists
(`StepOutcome::Waiting`; `wait.signal` / `wait.timer` / `wait.window`;
`workflow_timers` / `workflow_signals` tables) but every wait *consumer*
assumes a non-terminal forward-waiting instance — `advance_instance`
early-returns on terminal instances (`workflow.rs:2314-2316`),
`processTimers` silently marks timers fired and skips terminal instances
(`:3060-3066`), `signal_instance` refuses terminal instances
(`:3569-3577`), `checkStep` refuses terminal instances and resolves only
state-check nodes (`:3843-3862`). Supporting waiting compensation would
require carving a compensation exception through all four guards plus a
failed-instance wait/resume loop with no analogue in code.

| Option | Pros | Cons |
|---|---|---|
| **A. Prohibit waiting compensation in v1 (recommended)** — explicit v1 policy `WAITING_COMPENSATION_PROHIBITED`, enforced twice: (1) `validate_steps` refuses `wait.signal`, `wait.timer`, `wait.window` in the compensation list at validation time (`VALIDATION_FAILED` naming the step key; the definition is not saved). (2) Defence in depth at dispatch: `run_compensation` treats a `Waiting` return from a compensation step as a step failure with error code `WAITING_COMPENSATION_UNSUPPORTED` (covers grandfathered/legacy definitions); the step is recorded failed in `failedSteps`, compensation continues with the remaining steps, and the phase outcome follows the existing rule (no failed steps → `completed`; otherwise `partial`). No compensation timer rows, no compensation signal consumption, no waiting compensation nodes exist. Compensation node states: `pending | running | completed | failed | skipped` | Honest about what the engine can do; a refused wait fails loudly at authoring time, not silently at run time; the dispatch-time rule covers legacy definitions the validator never saw; no new wait/resume loop, no new guard exceptions | A workflow whose compensation genuinely needs to wait for a signal or a timer cannot express it in v1 — its compensation must be written as non-waiting steps, or the wait must happen in forward execution before failure |
| B. Support waiting compensation | Compensation can wait for a human or a timer like forward steps | Rejected: requires a compensation exception through four terminal guards (`advance_instance`, `processTimers`, `signal_instance`, `checkStep`) plus a failed-instance wait/resume loop with no analogue in code — a new execution model smuggled into the compensation phase, with no design for how a waiting compensation node is resumed, timed out, or cancelled |

**Rules (decision A, exact):** (1) validation-time refusal as above.
(2) dispatch-time refusal as above (`WAITING_COMPENSATION_UNSUPPORTED`,
step recorded failed, compensation continues, phase outcome by the
existing rule). (3) No compensation timer rows, no compensation signal
consumption, no waiting compensation nodes. Compensation node states:
`pending | running | completed | failed | skipped`. (4) `human.task`
already fails (`UNSUPPORTED_CAPABILITY` → `partial`); `wait_approval`
does not exist in the engine. (5) A compensation timer/signal must never
resume forward execution: with prohibition there is no wake-up path to
get wrong; `processTimers` / `signal_instance` terminal behaviour is
unchanged. (6) Recovery: nothing to resume for a refused wait; a crash
during compensation → recovery discovers the phase `pending`/`running`
and resumes via `resume_compensation`; no waiting node exists.

**Recommendation: A.** Prohibition is the only option that fits the
engine as verified: the wait consumers' terminal guards are load-bearing
and there is no failed-instance wait/resume loop to build on.

**Risk if decided otherwise:** B builds a second wait/resume model
inside compensation without a design for resumption, timeout, or
cancellation — and any missed guard lets a compensation timer or signal
resume forward execution on a terminal instance.

**Status: `APPROVED — PROJECT OWNER DECISION` (R5, 2026-12-04).** The project owner confirms option A as an explicit v1 policy: waiting compensation is prohibited in v1 (`WAITING_COMPENSATION_PROHIBITED`), scope v1 only. (1) Validation-time rejection: `validate_steps` refuses `wait.signal`, `wait.timer`, `wait.window` in the compensation list (`VALIDATION_FAILED` naming the step key; the definition is not saved). (2) Dispatch-time rejection: `run_compensation` treats a `Waiting` return from a compensation step as a step failure with error code `WAITING_COMPENSATION_UNSUPPORTED` (the step is recorded failed in `failedSteps`, compensation continues with the remaining steps, and the phase outcome follows the existing rule). (3) Controlled failure on unexpected Waiting: as (2) — there is no compensation waiting/resume subsystem in v1, and no compensation timer rows, signal consumption, or waiting compensation nodes exist. (4) No change to forward-workflow waiting behaviour: `processTimers` / `signal_instance` / `checkStep` terminal behaviour is unchanged, and a compensation timer/signal must never resume forward execution. Implications: the compensation interpreter's step set excludes wait steps; Phase 2 may proceed on this basis; OD-20 no longer blocks Phase 2.

### OD-21 — Maintenance token transport: inherited file descriptor / pipe [APPROVED — PROJECT OWNER DECISION]

**Question:** How does the per-launch maintenance token (OD-18) travel
from Electron main to the engine? R3 said "via environment". That is
withdrawn in R4: the environment is readable by any same-UID process.

**Evidence (verified live, R4):** `/proc/<pid>/environ` is mode 0400
owned by the process owner — any same-UID process can read another
process's full environment with a plain read. The engine spawns Python
relay workers without env clearing, so an env-var token would also be
readable in every relay child's environ.

| Option | Pros | Cons |
|---|---|---|
| **A. Inherited file descriptor / pipe (recommended)** — Electron main creates a pipe at engine spawn, passes the read end as an extra stdio fd (fd 3 on POSIX; inherited named-pipe server handle on Windows (R13) — full contracts doc A §7.1, R5 Correction A, exact Windows contract specified in R6), writes the 32-byte CSPRNG token once, closes its write end; the engine reads the descriptor/handle at startup, closes it, holds the token in memory only (never persisted/logged/returned). Main sets CLOEXEC / closes fds (POSIX) or uses an explicit inherit list (Windows) so relay children do not inherit the token descriptor/handle; the engine must close it before spawning relay workers. The token must NEVER be in any process environment | No `/proc/<pid>/environ` or `ps eww` exposure; no child-process inheritance; same bearer-token semantics as R3 (one token, one engine lifetime, rotation = revocation) with the passive-observation hole closed; no new dependency | Needs Phase 2 implementation in main (pipe + handle passing, CLOEXEC discipline on POSIX / explicit inherit list on Windows) and the engine (descriptor/handle read at startup, close-before-spawn); platform-specific in detail — POSIX: extra stdio fd 3; Windows: inherited named-pipe server handle (R13), not an extra stdio fd (full contracts: doc A §7.1, R5 Correction A, exact Windows contract specified in R6) |
| B. Environment variable (R3, rejected) | Simplest passing mechanism; what R3 specified | Rejected: `/proc/<pid>/environ` (mode 0400, owner-readable) exposes the token to any same-UID process with a plain read; `ps eww` exposes it the same way; every relay child inherits it (no env clearing on spawn). The R3 claims "token never leaves main's and the engine's memory" and disk/log exfiltration "impossible by construction" are WITHDRAWN as stated for env transport |

**Threat model (R4, 8 actors — see OD-18 for the full statement):**
(1) renderer-controlled JS — cannot obtain the token; (2) preload-exposed
API callers — same; (3) local HTTP clients — proxy denies
`workflow.recover` by method name → 403, no engine call; (4) other local
processes under the same OS account — EXCLUDED from protection against
ACTIVE attack (ptrace, `/proc/<pid>/mem`), PROTECTED against PASSIVE
observation (no environ / `ps eww` / child-inheritance exposure);
(5) other local OS users — protected; (6) privileged OS administrators /
root / CAP_SYS_PTRACE — EXCLUDED; (7) malicious/compromised
plugins/extensions running as the same user — same as (4): excluded
against active attack; (8) remote network attackers — OUT OF SCOPE
(local-first app; the 0.0.0.0:8080 Docker binding is a separate
deployment concern). **Residual risks (stated explicitly):** core dumps
may capture heap memory including the token — deployment should
disable/restrict core dumps for the engine (documented, not guaranteed);
a token holder within a launch can replay it (bearer within one launch)
— replay protection is launch scoping + invalidation on restart, not
per-call nonces (HMAC challenge/response deferred as future hardening,
not v1). Token lifetime: exactly one engine lifetime; rotation =
revocation; engine restart re-establishes authority (main mints a fresh
token at spawn; old token refused after restart). Principal:
`system:maintenance`, exactly one permission `workflow:recover` (new,
Admin role only — OD-17 as before), exactly one method
`workflow.recover`; tick-path audit actor `system:maintenance` (+
`maintenance_tick` marker); on-demand path audit actor = the Admin user's
id. No `workflow:manage` for maintenance. Failure behaviour:
missing/invalid/expired token → refused, no recovery side effect, denial
audited.

**Recommendation: A.** The fd/pipe transport keeps the R3 token design
(one 32-byte CSPRNG token, one engine lifetime, constant-time
in-memory verification, IPC + proxy method denials) and closes the only
hole the R3 transport had: passive observation by same-UID processes.

**Risk if decided otherwise:** B leaves the maintenance token readable
by any same-UID process — including via `ps eww` and every relay child's
environ — so any local process running as the user can invoke
`workflow.recover` and trigger recovery passes at will.

**Status: `APPROVED — PROJECT OWNER DECISION` (R5, 2026-12-04).** The project owner confirms option A as the maintenance token delivery mechanism: the per-launch token travels by inherited pipe / file handle (fd 3 on POSIX; the Windows equivalent extra-handle transport), never by environment variable. The approval covers: the POSIX contract and the Windows contract for passing the extra handle at spawn (doc A §7.1, doc D §1/§3); the token lifecycle — one 32-byte CSPRNG token per engine launch, held in memory only (never persisted, logged, or returned), rotation = revocation, engine restart re-establishes authority with a fresh token; token isolation — CLOEXEC / close-before-spawn so relay children never inherit the token handle, and the token is NEVER in any process environment; constant-time in-memory verification before any permission check; narrow `workflow.recover` authority — exactly one permission (`workflow:recover`, Admin role only), exactly one method, tick-path actor `system:maintenance`, on-demand path actor the Admin user's id, no `workflow:manage` for maintenance; the same-UID active attack exclusion and the privileged administrator exclusion; and the stated residual risks — core dumps may capture heap memory including the token (deployment should disable/restrict core dumps for the engine, documented not guaranteed) and in-launch replay by a token holder (bearer within one launch; replay protection is launch scoping + invalidation on restart, not per-call nonces; HMAC challenge/response deferred as future hardening, not v1). Implications: `workflow.recover`'s authorization contract is complete; Phase 2 may proceed on this basis; OD-21 no longer blocks Phase 2. **R6 (2026-12-04):** the exact Windows contract is now specified (doc A §7.1): `CreatePipe` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, handle value as the first stdin line `HANDLE:<value>`, Rust read of exactly 32 bytes + EOF check, parent closes `hWrite` immediately after writing, `Zeroizing` token, native-addon prerequisite recorded. The R5 deferral ("exact parameter spelling is a Phase 2 implementation detail") is WITHDRAWN. OD-21 remains APPROVED — PROJECT OWNER DECISION; the approval is unchanged, the contract is now complete. OD-W1 (stdin first line) and OD-W2 (`Zeroizing`) are approved in R6. **R7 (2026-12-04):** the R6 step-1 wording is corrected — `CreatePipe` with `bInheritHandle = TRUE` makes both handles inheritable initially; main must clear `HANDLE_FLAG_INHERIT` on the write handle with `SetHandleInformation` (abort on failure; the read-handle call is optional-but-explicit). The token-read sequence is bounded (5 s timeout, `TOKEN_READ_TIMEOUT`). The handle type is validated (`GetFileType` → `FILE_TYPE_PIPE`). The unexpected-inherited-handle rule stays fail-closed (abort startup); the detect-and-alert alternative is recorded as open decision OD-22. OD-21 remains APPROVED — PROJECT OWNER DECISION; the approval is unchanged, the contract is now technically complete. **R8 (2026-12-05):** the R7 transport contract is corrected — overlapped I/O withdrawn (reader thread + `WaitForSingleObject` + full cancellation contract), the allowlist completed to `{ hStdInput, hStdOutput, hStdError, hRead }` with an exact per-handle table, the 5 s bound extended to the WHOLE handshake (`HANDLE:` line + 32 bytes + EOF, one deadline, monotonic clock), the bootstrap parser must not consume NDJSON bytes, and OD-22 detection is parent-side. OD-21 remains APPROVED — PROJECT OWNER DECISION; the approval is unchanged. **R10 (2026-12-07):** the Windows read mechanism is replaced with overlapped I/O on named pipes created `FILE_FLAG_OVERLAPPED` (`CreatePipe` cannot request overlapped operation), targeted `CancelIoEx`, completion waited before freeing, bounded grace and defined non-continuable termination (doc A §7.1 steps 1/4); the synchronous reader-thread / atomic-flag cancellation claim is withdrawn. OD-18/OD-19/OD-22 approvals unchanged; OD-21 approval unchanged. **R11 (2026-12-07):** deadline revalidated at every completion (immediate completion consumes its byte count directly, `GetOverlappedResult` pending-only, late completion discarded `TOKEN_READ_TIMEOUT`), `ConnectNamedPipe` lifecycle for both pipes specified (main opens both client ends before writing; engine confirms both connections before its first read, inside the same deadline), cross-platform table Windows column corrected to named pipe (doc A §7.1). OD-21 approval unchanged. **R12 (2026-12-07):** R11's both-connections-before-first-read ordering was circular (token handle value arrives in the `HANDLE:` line); corrected sequence is stdin connection → `HANDLE:` line → token connection → token + EOF, same deadline, deadline comparison `>=` (doc A §7.1). OD-21 approval unchanged. [Superseded in R9: "**R8 distinction (2026-12-05):** OD-21 approves HOW
the token is transported … that question is OD-18, which remains OPEN
and blocking for Phase 2."] **R9 reconciliation (2026-12-07):** OD-21
is the transport component of OD-18; OD-18 (complete mechanism) is now
APPROVED (see OD-18 status). The approvals are consistent and neither
blocks.

**OD-W1 — handle-value passing mechanism (APPROVED in R6, 2026-12-04).** **Question:** how does the engine learn the value of the inherited Windows read handle? **Decision:** the parent writes the handle value as a decimal integer on the child's stdin as the very first line, `HANDLE:<value>\n`, before the JSON-RPC stream (doc A §7.1 step 3). The handle value is not secret; the 32-byte token is the secret. **Alternative considered:** a separate pipe for the handle value — rejected: it doubles the inheritance complexity for a non-secret value. **Status: `APPROVED — PROJECT OWNER DECISION` (R6).**

**OD-W2 — token zeroization (APPROVED in R6, 2026-12-04).** **Question:** how is the 32-byte maintenance token held in engine memory? **Decision:** `Zeroizing<[u8; 32]>` (`zeroize` is already an engine dependency — `rust/Cargo.toml:41`, verified — so this adds no new dependency), zeroized on drop (doc A §7.1 step 4). **Alternative considered:** manual zeroization with `std::ptr::write_volatile` — rejected: `Zeroizing` is already the engine's zeroization mechanism. **Status: `APPROVED — PROJECT OWNER DECISION` (R6).**

### OD-22 — Unexpected inherited handle at startup: abort or warn? [APPROVED — option A, R9, 2026-12-07; formerly BLOCKING — R7]

**Question:** If the engine observes an unexpected inherited handle at startup — a handle it was not told to expect, or an allowlist that names an unrelated handle — must startup abort, or may it log a warning and continue?

**Evidence:** The R7 failure table (doc A §7.1 step 8) records the fail-closed rule: an unexpected inherited handle is a security defect and startup aborts. Detection is parent-side prevention/enforcement (R8, doc A §7.1 step 2): the parent constructs the exact `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` (`{ hStdInput, hStdOutput, hStdError, hRead }`), verifies it contains exactly the approved handles, assigns the stdio handles via `STARTUPINFO` with `STARTF_USESTDHANDLES`, and aborts process creation on violation; the child validates the named token handle, including `GetFileType` returning `FILE_TYPE_PIPE`, and aborts on missing, invalid or malformed handles. `GetProcessHandleCount` may be logged but is diagnostic only — it counts handles, it does not name them, and it is not proof of handle identity or inheritance correctness. The alternative below comes from the independent review (Qwen, second round, 2026-12-04), which softens it to detect-and-alert.

| Option | Pros | Cons |
| **A. Fail-closed: abort startup (recommended, R7 documented rule)** — the engine treats an unexpected inherited handle as a security defect, aborts startup, and establishes no maintenance authority | Fail-closed: an unexpected handle means the spawn contract was violated, and continuing would run an engine whose inheritance boundary is not as designed; a violation is surfaced loudly instead of tolerated silently | A benign main-side defect aborts startup instead of warning; the token was already read and the handle is about to be closed, so the abort buys boundary integrity at the cost of a restart |
| B. Detect-and-alert only (independent review alternative) — child-side detection via `GetProcessHandleCount` vs the expected 4 (stdin/stdout/stderr/token), log a warning + audit `UNEXPECTED_INHERITED_HANDLES`, do NOT abort (the token is already read and the handle is about to be closed; prevention rests on the allowlist + `SetHandleInformation`; parent-side verification via `GetProcessInformation` is complex and may not be feasible from Node.js) — R8: a handle count is diagnostic only, it does not identify handles, so this detection cannot prove inheritance correctness; parent-side allowlist verification (step 2) is the detection that can | Startup survives a benign extra handle; detection + audit preserves visibility of the violation | An engine runs with a violated inheritance boundary; a warning is easier to ignore than an abort; the handle-count check is heuristic (handle counts vary) |

**Recommendation: A.** The R7 design rule is fail-closed (doc A §7.1 step 8), and the R7 task requires keeping the prompt's fail-closed rule as the documented rule. Option B is recorded here as the explicit alternative for the owner to choose. R8 does not change the recommendation; it clarifies where detection happens (parent-side prevention/enforcement, child-side token-handle validation).

**Risk if decided otherwise:** B lets an engine run after its spawn contract was violated; if the extra handle is a token handle leaked to the wrong child, the violation is logged but the run continues.

[Superseded in R9: "**Status: `Open — owner decision required` (R7,
2026-12-04).** … The decision itself (abort vs warn) remains OPEN; R8
does not decide it."]

**Status: `APPROVED — option A, fail-closed abort` (R9, 2026-12-07).**
Under the owner's 2026-12-07 three-reviewer delegation, an unexpected
inherited handle, a wrong allowlist, or a failed child-side token-handle
validation aborts startup / process creation and establishes no
maintenance authority. Warn-and-continue (option B) is rejected.
Detection remains parent-side prevention/enforcement plus child-side
validation; `GetProcessHandleCount` is diagnostic only. OD-22 no longer
blocks anything.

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
| R-11 | A lease expires post-startup with no recovery pass | Medium / **High** | Mitigated by the maintenance tick (OD-11: 60 s Electron-main tick + `workflow.recover`, classify/quarantine only; Phase 2 work per OD-16). The tick authenticates via the per-launch maintenance token over an inherited fd/pipe (OD-18, R4 — env-var transport withdrawn, OD-21) | Project owner (Phase 2 + Gate 5 tests) |
| R-12 | A stale executor overwrites a newer result | Medium / **High** | Mitigated by fencing + conditional writes against the parent instance's CURRENT generation (OD-14 as corrected in R2: owner token + `owner_generation`, `STALE_FENCE_REJECTED` on 0 rows; proof doc D §6.3) | Phase 2 implementation + Gate 5 tests |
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
scheme), OD-16 (Phase 2 vs Phase 6 maintenance ownership — R2),
OD-17 (maintenance authorization — R2), OD-18 (maintenance IPC
authentication mechanism — R3, transport corrected R4; APPROVED R9),
OD-19 (audit durability contract — R3; APPROVED R9), OD-22 (unexpected
inherited handle, option A fail-closed — R7; APPROVED R9), OD-20 (waiting compensation prohibited — R4; decided in R5 — APPROVED — PROJECT OWNER DECISION),
OD-21 (maintenance token transport, fd/pipe — R4; decided in R5 — APPROVED — PROJECT OWNER DECISION; exact Windows contract specified in R6). Deferrable ODs (OD-3, OD-7, OD-8, OD-9) may be decided during
Phase 2 design review. (R2 note: "the BLOCKER-4 invoker decision recorded
for Phase 6" below means the *execution* invoker + full lifecycle
coordinator; the Phase 2 maintenance tick is separate, OD-16.)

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
startup/maintenance contract are written against them. The R2 decisions
are part of it too: the `workflow_trigger_archive` table + retention
contract (OD-13), the corrected fencing contract with the parent-generation
comparison (OD-14), the Phase 2/Phase 6 maintenance split (OD-16), and
the maintenance authorization (`workflow:recover` + `system:maintenance`,
OD-17). The R3 decisions are part of it too: the per-launch maintenance
token mechanism (OD-18, doc A §7.1) and the in-transaction audit target
with its per-class fail-closed policy (OD-19, doc D §7). The R4 decisions
are part of it too: waiting compensation prohibited in v1 (OD-20) and the
inherited-fd/pipe maintenance token transport (OD-21, revising OD-18 —
the R3 env-var transport is withdrawn).

## 4. Approval requirements (per decision)

| Decision | Decided by | Evidence required before approval |
|---|---|---|
| OD-1 – OD-10 | Project owner (single decision per OD, or a batch approval of the recommendations) | This document + docs A–D; no code needs to exist |
| OD-11 – OD-15 | Project owner (single decision per OD, or a batch approval of the recommendations) | This document (R1) + docs A–D; no code needs to exist |
| OD-16 – OD-17 | Project owner (single decision per OD, or a batch approval of the recommendations) | This document (R2) + docs A–D; no code needs to exist. OD-17 additionally needs the new permission/actor mapped to existing RBAC conventions (approved record §6) |
| OD-18 – OD-19 | Project owner (single decision per OD, or a batch approval of the recommendations) | This document (R3) + docs A–D; no code needs to exist. OD-18 additionally needs the token mechanism (minting, transport, verification, rotation) specified (doc A §7.1); OD-19 additionally needs the per-class fail-closed policy (doc D §7) |
| OD-20 – OD-21 | Project owner (single decision per OD, or a batch approval of the recommendations) | This document (R5 — OD-20/OD-21 APPROVED — PROJECT OWNER DECISION) + docs A–D; no code needs to exist. OD-20 additionally needs the validation-time + dispatch-time refusal rules (doc A §4.6, doc D §3); OD-21 additionally needs the fd/pipe transport + CLOEXEC discipline specified (doc A §7.1; exact Windows contract specified in R6, technically completed in R7) |
| OD-22 | Project owner | This document (R7 — open; R8: detection framing corrected — parent-side allowlist verification, child-side token-handle validation, `GetProcessHandleCount` diagnostic only); doc A §7.1 step 2 (parent-side verification) + step 8 failure table records the fail-closed rule (option A: abort startup on an unexpected inherited handle); the detect-and-alert alternative (option B) is recorded in §1 OD-22 |
| OD-12 behaviour change | Project owner (explicit approval of the changed event ordering and terminal-status timing — `failed` before compensation completes — in addition to the design choice) | This document (OD-12, R-8, §7 R1 row (c)); consumers must be told to check `compensation_phase` after `failed` |
| OD-6 fix (the `$secretRef` refusal) | Project owner (separate authorization — it is a code change) | A one-function fix + tests; the fix itself is *not* part of this gate |
| Gate 1 as a whole | Project owner / architecture review | This document set + the §5 checklist below |

## 5. Gate 1 acceptance checklist (prompt §13 — R4)

Each item is marked ✅ with the section that satisfies it, or honestly
OPEN where this document set does not yet satisfy it. Nothing is marked
pass that is not satisfied.

| Item | Status |
|---|---|
| Recovery guaranteed invoked after lease expiry | ✅ — OD-11 (60 s maintenance tick + `workflow.recover` + startup recovery; one `recover_instances` algorithm, three paths) + OD-16 (R2: the tick is Phase 2 work, so the guarantee exists before Phase 6; idle/unhealthy/shutdown/restart behaviour specified) |
| Startup and maintenance consistent semantics | ✅ — OD-11 (same algorithm; startup quarantines/classifies only, maintenance classifies/quarantines only, neither advances) |
| Idle-app behaviour documented | ✅ — OD-11 (tick runs every 60 s while the app is open and the engine is healthy, in-flight guard, stopped on before-quit) + OD-16 (R2: engine-unhealthy skip + retry, shutdown stop + no lease release, restart reclaims via startup recovery) |
| Maintenance authorization defined | ✅ — OD-17 (R2: new narrow permission `workflow:recover` + actor `system:maintenance` for the tick path; on-demand path via logged-in Admin session) + OD-18 (R3: the trust mechanism is the per-launch maintenance token — the R2 "local-process trust boundary" wording is withdrawn as an engine-side check that does not exist; doc A §7.1: token + IPC deny + proxy method deny; five authorization rules) |
| Compensation discoverable after restart | ✅ — OD-12 (trivial query: `failed` + `compensation_phase` in `pending`/`running`/`needs_intervention`, plus limbo predicates) |
| Compensation lifecycle explicit | ✅ — OD-12 (phase values `not_started \| pending \| running \| completed \| partial \| failed \| needs_intervention \| abandoned`; `workflow.resume_compensation` / `workflow.abandon_compensation`) + R3 two-lifecycle model (doc B §8 rule 2a: forward lifecycle terminal at `failed`, compensation lifecycle runs ON the terminal instance with an enumerated transition set; `pending` is post-failure-handling, limbo is not `pending`) + R4 (OD-20: waiting compensation prohibited — compensation node states `pending \| running \| completed \| failed \| skipped`, no `waiting`) |
| Compensation not guaranteed rollback | ✅ — R-8 (compensation requests a compensating change; reversal is never claimed) |
| Immutable input has authoritative store | ✅ — OD-13 (`workflow_instance_inputs`, immutable) |
| Trigger data has authoritative store or defined immutable reference | ✅ — OD-13 as corrected in R2 (trigger envelope 64 KiB inline; overflow → `workflow_trigger_archive` + hash; terminal instances retain the envelope) |
| Variables have authoritative store | ✅ — OD-13 (`workflow_variables`, versioned bindings, `checkpoint_seq` + `variables_version`) |
| Snapshot reconstructable without losing authoritative data | ✅ — OD-13 + R-2 (snapshot purely derived — refs/hashes/counters, no values; `snapshot_hash TEXT`; hash-detected at load, rebuild automatic) |
| Payload limits explicit and independently enforced | ✅ — OD-13 (input 64 KiB, trigger envelope 64 KiB, delegation 16 KiB, variable value 4 KiB, variables total 64 KiB, output detail 4,000 chars, snapshot 128 KiB assert) |
| Unique owner identity | ✅ — OD-14 (owner token UUID per `Engine::open`) |
| Lease generation/fencing defined | ✅ — OD-14 as corrected in R2 (owner token UUID per `Engine::open`; renewal and claim are two statements with disjoint predicates; generation bumps iff a claim commits while the previous lease was lapsed or absent; every outcome write compares against the parent instance's CURRENT generation — doc D §6.3 proof) |
| Stale owners cannot commit | ✅ — OD-14 as corrected in R2 (`STALE_FENCE_REJECTED` on 0 rows, no retry, no re-execution; the parent-generation comparison closes the R1 window where a reclaim had bumped the generation but the node row was not yet quarantined) |
| Long-running actions have safe ownership policy | ✅ — OD-3 + OD-14 + §7 R1 row (f) (lease-as-timeout; outcome write conditional on the parent instance's CURRENT generation + owner, rejected if reclaimed — R2) |
| External side effects not assumed atomic with SQLite | ✅ — R-1 (crash window between action completion and outcome recording; `state-check` quarantine, never blindly retry) |
| Gate 2 reconciliation boundaries explicit | ✅ — R-1 + OD-14 (fencing prevents double-WRITE, not double-EFFECT; Gate 2 owns the latter via stable logical operation ids) |
| DB version separate from interpreter version | ✅ — OD-15 (migration/schema latest 24, DB upgrade ONLY; `interpreter_version` is a separate TEXT) |
| Engine build version separate from migration version | ✅ — OD-15 (`engine_build` TEXT, free-form, diagnostics ONLY) |
| SQL definitions and pseudocode agree | ✅ — docs A–D revised to R3; same tables/columns verified by the coordinator's grep sweep (`workflow_instance_inputs`, `workflow_variables`, `workflow_trigger_archive`, `snapshot_hash`, `owner_token`/`owner_generation`, `fence_generation`, `compensation_phase`, `workflow:recover`, `recovery_run_id` in A §5.1/§7, C §3, D §3/§6, B §2/§6) |
| State diagrams and tables agree | ✅ — doc B revised to R3 (failed-first compensation, 8 phase values; two-lifecycle model with the enumerated compensation exception, §8 rule 2a; `maintaining` state carries the OD-17/OD-18 authorization); all four Mermaid diagrams checked against their tables after editing |
| JSON examples match the proposed schema | ✅ — doc C §8 rewritten to the derived-only snapshot (`inputRef`/`triggerRef`/`delegationRef`/`variablesVersion`, no values); JSON examples and SQL checked against the new schema; `triggerRef` now points at the archive, never the outbox (R2) |
| Historical v0 instances remain inspectable | ✅ — §A9, §C6.2 (lazy conversion, v0 recognition, downgrade policy; unchanged by R1; R2 adds the archive write to the lazy-conversion tx) |
| Legacy conversion atomic and recoverable | ✅ — R-10 (one tx with the first transition; on failure rolls back, instance stays v0) |
| All crash-injection scenarios have expected outcomes | ✅ — doc D §9, 28-row matrix (22 rows R1/R2 + 6 rows R3: row 18 cancel fix specified, row 23 compensation resume, row 24 maintenance forgery, row 25 state-commits-audit-fails, row 26 repeated recovery, row 27 unauthorized operator action, row 28 crash between state and audit); every row has a transaction boundary, expected state, recovery action, operator-intervention flag, and named test, including the R1 windows (crash mid-compensation, corrupt definition → `DEFINITION_UNAVAILABLE`, stale-executor write after reclaim), the R2 corrections (row 13 renewal predicate, row 19 Phase 2 tick, row 21 parent-generation comparison), and the R3 corrections (row 18, rows 23–28) |
| All five documents mutually consistent | ✅ — coordinator's cross-document grep sweep after all five R3 revisions: `engine_version` survives only in withdrawal mentions; phase values (8, identical everywhere), `STALE_FENCE_REJECTED`, `interpreter_version`, `workflow.recover`, `workflow:recover`, `snapshot_hash`, `workflow_trigger_archive`, `recovery_run_id`, and the three new tables are named identically across docs; the R2 contradictions are corrected (terminal-state exception, two audit paths, trust boundary, fencing comment, §6 sweep claims, D §9 row 18, D §2 scope sentence, B §1.1a/§6 `pending` wording); no live contradictions found (see §6 R3 sweep) |
| Compensation terminal exception defined | ✅ — doc B §8 rule 2a (enumerated compensation transitions on a terminal forward instance) + doc A §4.6 + doc D §2/§3 step 6 + doc A §11 item 19 (10 compensation acceptance scenarios with expected durable results) |
| Maintenance token mechanism defined and approved | ✅ — OD-18 APPROVED (R9, 2026-12-07, owner three-reviewer delegation) + OD-21 transport + OD-22 option A fail-closed APPROVED (R9); Windows transport contract-only, not verified (R9 evidence note) — OD-18 (per-launch 32-byte token, inherited-fd/pipe transport — R4; env-var transport withdrawn, OD-21; in-memory verification, rotation = revocation) + doc A §7.1 (caller matrix, trust-boundary diagram, HTTP denial contract, threat scenarios; exact Windows contract specified in R6) + doc A §11 item 20 (8 maintenance authorization scenarios) |
| Audit durability contract defined and approved | ✅ — OD-19 APPROVED (R9, 2026-12-07, owner three-reviewer delegation; implemented W1–W12, 591 tests) — OD-19 (audit row inside the state tx, fail-closed per class) + doc D §7 (single durability contract, failure matrix, outbox atomicity contract, `recovery_run_id`) + doc A §11 item 21 (8 audit/transaction scenarios) |
| No source code modified | ✅ — verified by `git status` (§6 R1) |
| No migration created/modified | ✅ — verified by `git status` (§6 R1) |
| No database modified | ✅ — no database opened for writing; inspection was read-only (§6 R1) |
| No dependency installed | ✅ — nothing installed |
| No commit or push made (by this revision, R3) | ❌ (as a live claim — corrected in R4) — R3 *was* committed as `1598b64` and pushed 2026-12-04. **Corrected (R4):** the R3 text claiming "no commit or push" was wrong in the same way the R2 text was: R3 was committed as `1598b64` and pushed (the R3 revision's own work made no commit, but the revision was committed and pushed afterwards). R1 was committed as `f9aa7d1` and pushed `e4f0f99..f9aa7d1` (user approved the push 2026-12-04 17:52 IST); R2 was committed as `ef6ca6e` and pushed `f9aa7d1..ef6ca6e` (user approved the push 2026-12-04 18:15 IST). |
| No commit or push made (by this revision, R4) | ❌ (as a live claim — corrected in R5) — R4 *was* committed as `08435a3` and pushed 2026-12-04. **Corrected (R5):** the R4 text claiming "no commit or push" was wrong in the same way the R3 text was: R4 was committed as `08435a3` and pushed (the R4 revision's own work made no commit, but the revision was committed and pushed afterwards). |
| No commit or push made (by this revision, R5) | ❌ (as a live claim — corrected in R6) — R5 *was* committed as `8542131` and pushed 2026-12-04. **Corrected (R6):** the R5 text claiming "no commit or push" was wrong in the same way the R4 text was: R5 was committed as `8542131` and pushed (the R5 revision's own work made no commit, but the revision was committed and pushed afterwards). |
| No commit or push made (by this revision, R6) | ✅ — the R6 work itself made no commit or push (documentation correction only, per its authorization). Whether the R6 revision is committed and pushed afterwards is the project owner's separate decision; if it is, the next revision records it here, as R4/R5/R6 did for R3/R4/R5. |
| No commit or push made (by this revision, R7) | ❌ (as a live claim — corrected in R8) — R7 *was* committed as `54239a9` and pushed 2026-12-04. **Corrected (R8):** the R7 text claiming "no commit or push" was wrong in the same way the R6 text was: R7 was committed as `54239a9` and pushed (the R7 revision's own work made no commit, but the revision was committed and pushed afterwards). |
| No commit or push made (by this revision, R8) | ❌ (as a live claim — corrected 2026-12-05, follow-up to the R8 commit) — R8 *was* committed as `240a3bd` and pushed 2026-12-05. **Corrected:** the R8 text claiming "no commit or push" was wrong in the same way the R7 text was: R8 was committed as `240a3bd` and pushed (the R8 revision's own work made no commit, but the revision was committed and pushed afterwards by the parent, after verification). Follow-up `b65e65d` (2026-12-05, ChatGPT R8 re-review) corrected the header's 'R8 makes no commit or push' claim in this file. |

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

### R1 verification (2026-12-04) — corrected in R2

- HEAD `e4f0f99` ("Automation Studio Gate 1 design"); `git status --short`
  → clean before editing, and clean except the five revised `.md` files
  after editing. No other file touched. **Correction (R2): the R1 text
  "no commit or push" was wrong — R1 was committed as `f9aa7d1` and pushed
  `e4f0f99..f9aa7d1` (ls-remote = local HEAD; user approved the push
  2026-12-04 17:52 IST). The "no commit or push" applies to the R1
  coordinator's own work only, not to the revision.**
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

### R2 verification (2026-12-04)

- HEAD `f9aa7d1` ("Automation Studio Gate 1 Revision 1"); `git status
  --short` → clean before editing, and clean except the five revised `.md`
  files after editing. `git show --stat f9aa7d1` confirms that commit
  contains only the five Gate 1 documents — no engine code changed between
  `e4f0f99` and `f9aa7d1`, so the code file:line evidence from R0/R1
  stands. No other file touched. **Correction (R3):** "no commit or push
  made by R2" is wrong — R2 was committed as `ef6ca6e` and pushed
  2026-12-04 (user approved the push 18:15 IST).
- Inspection: three read-only subagents (RBAC/actor permissions, outbox
  retention, engine startup/leases/Electron lifecycle/RPC serialization)
  re-verified the R1 findings against the code at `f9aa7d1`; the
  coordinator re-read all five R1 documents in full before revising.
  New verified facts established in R2 are recorded in the R2 revision
  record (§7, R2 rows) and in the per-decision "Verified" notes of
  OD-16–OD-17.
- No test suite was re-run in R2 either: design-only gate, same rationale
  as R0/R1.
- Cross-document sweep after all five R2 revisions: `owner_token = :new`
  survives only in R1-defect descriptions and in the `SET` clause (where
  it assigns the new token); the claim predicate itself never contains
  it. "Bumps ONLY on ownership change (claim by a different token)"
  survives only in the §7 corrections log. `fence_generation = :gen`
  survives only as the quoted R1 check inside the §6.3 R2 explanation
  (doc D). Trigger-overflow "outbox ref" survives only in R1-defect
  descriptions. `workflow.recover` + `workflow:manage` survives only in
  the OD-17 question, its rejected options B/C, and the §7 log. "Phase 6"
  + maintenance tick survives only in OD-16 and its R2-corrected notes.
  `workflow_trigger_archive` is named in docs A, C, D, E with the same
  DDL and the same retention contract. Line counts after R2: A 1,523,
  B 445, C 863, D 1,007, E 709 (4,547 total; R1 was 4,027).
- **Correction (R3): three of the R2 sweep claims above are FALSE.**
  (1) "The claim predicate itself never contains it" is wrong: the live
  renewal/claim/completion predicates DO compare `owner_token = :mine`
  — renewal (doc A §7, doc B §8 rule 6, doc D §6.3), node-claim (doc A
  §7, doc B §2, doc D §6.3), conditional completion (doc A §5.3, doc B
  §2, doc D §6.3). The R2 sweep conflated the two parameters: `:mine`
  (the current token, in live WHERE predicates) vs `:new` (the new token,
  assigned only in the `SET` clause, doc D §6.3). (2)
  `workflow.recover` + `workflow:manage` does NOT survive only in the
  OD-17 question, its rejected options B/C, and the §7 log: it also
  appears in doc A §2.10 (the R2 verification note recording that R1
  specified `workflow.recover` as requiring `workflow:manage` without
  defining the actor). (3) "Phase 6" + maintenance tick does NOT survive
  only in OD-16 and its R2-corrected notes: it also appears in the §5
  checklist row "Recovery guaranteed invoked after lease expiry" and in
  doc A §11 item 14. The fencing DDL comment in doc C §3.1 ("bumps ONLY
  on ownership change (claim by a different token)") is likewise
  corrected in R3 to the R2 rule (doc C §3.1, O1). The corrected sweep is
  in the R3 verification below.

### R3 verification (2026-12-04)

- HEAD `ef6ca6e` ("Automation Studio Gate 1 Revision 2"); `git status
  --short` → clean before editing, and clean except the five revised `.md`
  files after editing. `git log e4f0f99..ef6ca6e` shows exactly two
  commits (`f9aa7d1`, `ef6ca6e`), both containing only the five Gate 1
  documents — no engine code changed between `e4f0f99` and `ef6ca6e`, so
  the code file:line evidence from R0/R1/R2 stands. No other file
  touched. **Correction (R4):** R3's own work made no commit or push,
  but the R3 revision was subsequently committed as `1598b64` and pushed
  2026-12-04 — see §6 R4 verification.
- Inspection: four read-only inspections (audit/transaction boundaries;
  authorization/service-principal model; Electron/HTTP boundaries;
  document-contradiction punch list) against the code at `ef6ca6e`; the
  findings are recorded in doc A §2.11 and drive the R3 corrections in
  §7 (R3 rows) and in OD-18/OD-19. New verified facts established in R3:
  two audit write paths (`Engine::audit` outside tx, 177 sites, result
  discarded; `audit_row` inside tx in `restart_recovery`/relay);
  no `workflow:recover` permission, no `workflow.recover` RPC, no
  `system:maintenance` actor in code; `main.rs` performs no
  authentication and dispatch receives no caller identity; Electron main
  performs no IPC auth and forwards verbatim; the HTTP proxy forwards any
  method verbatim and trusts no caller-supplied actor field;
  `app.restartEngine` is unauthenticated in main and is not an engine
  method.
- No test suite was re-run in R3 either: design-only gate, same rationale
  as R0/R1/R2.
- Cross-document sweep after all five R3 revisions (corrected):
  `owner_token = :mine` appears in live renewal/claim/completion
  predicates (docs A/B/D) and the `SET` clause assigns `:new`;
  "bumps ONLY on ownership change (claim by a different token)" survives
  only in the §7 corrections log (as a quoted R1 defect) and in this §6
  R3 correction note; `workflow.recover` + `workflow:manage` appears in
  the OD-17 question, its rejected options B/C, the §7 log, AND doc A
  §2.10; "Phase 6" + maintenance tick appears in OD-16, its R2-corrected
  notes, the §5 checklist, and doc A §11 item 14;
  `workflow_trigger_archive` is named in docs A, C, D, E with the same
  DDL and the same retention contract; the 8 compensation phase values
  (`not_started | pending | running | completed | partial | failed |
  needs_intervention | abandoned`) are identical in all five documents;
  `recovery_run_id` is named in docs A, D, E with the same meaning (one
  UUID per recovery pass, carried in audit reasons); `engine_version`
  survives only in withdrawal mentions. Line counts after R3: A 2,022,
  B 566, C 888, D 1,161, E 908 (5,545 total; R2 was 4,547).

### R4 verification (2026-12-04)

- HEAD `1598b64` ("Automation Studio Gate 1 Revision 3"); `git status
  --short` → clean before editing, and clean except the five revised `.md`
  files after editing. `git log e4f0f99..1598b64` shows exactly three
  commits (`f9aa7d1`, `ef6ca6e`, `1598b64`), all containing only the five
  Gate 1 documents — no engine code changed between `e4f0f99` and
  `1598b64`, so the code file:line evidence from R0/R1/R2/R3 stands. No
  other file touched; no commit or push made by R4. **Correction (R5):**
  R4's own work made no commit or push, but the R4 revision was
  subsequently committed as `08435a3` and pushed 2026-12-04 — see §6 R5
  verification.
- Inspection: documentation-only correction pass, no new code inspection
  (the R4 corrections rest on evidence already verified: the wait-consumer
  terminal guards for OD-20, and the `/proc/<pid>/environ` mode-0400
  owner-readability plus relay-worker env inheritance for OD-21, both
  verified live). New decisions in R4: OD-20 (waiting compensation
  prohibited, `WAITING_COMPENSATION_PROHIBITED` /
  `WAITING_COMPENSATION_UNSUPPORTED`) and OD-21 (maintenance token
  transport = inherited fd/pipe; env-var transport withdrawn). R4
  corrections are recorded in §7 (R4 rows) and in OD-12, OD-17, OD-18,
  OD-20, OD-21, R-11, §3, §4, §5.
- No test suite was re-run in R4 either: design-only gate, same rationale
  as R0/R1/R2/R3.
- Cross-document sweep after all five R4 revisions: the env-var token
  transport survives only in withdrawal mentions (OD-18 option F, OD-21
  option B, §7 R4 rows) and in the §7 R2 historical row recording what
  R3 specified; "waiting compensation steps wait properly" survives only
  as a quoted R3 wording in OD-20 and the §7 R4 row recording it;
  "token never leaves main's and the engine's memory" / "impossible by
  construction" survive only in withdrawal mentions (OD-18, OD-21, §7);
  the 8 compensation phase values (`not_started | pending | running |
  completed | partial | failed | needs_intervention | abandoned`) are
  identical in all five documents; compensation node states
  (`pending | running | completed | failed | skipped`, no `waiting`)
  are identical wherever named. Line counts after R4 (verified by the parent after all five documents were revised): A 2,201, B 742, C 960, D 1,309, E 1,113 (6,325 total; R3 was 5,545).

### R5 verification (2026-12-04)

- HEAD `08435a3` ("Automation Studio Gate 1 Revision 4"); `git status
  --short` → clean before editing, and clean except the five revised `.md`
  files after editing. `git log e4f0f99..08435a3` shows exactly four
  commits (`f9aa7d1`, `ef6ca6e`, `1598b64`, `08435a3`), all containing only the five
  Gate 1 documents — no engine code changed between `e4f0f99` and
  `08435a3`, so the code file:line evidence from R0/R1/R2/R3/R4 stands. No
  other file touched; no commit or push made by R5. **Correction (R6):**
  R5's own work made no commit or push, but the R5 revision was
  subsequently committed as `8542131` and pushed 2026-12-04 — see §6 R6
  verification.
- Scope: metadata + owner approvals only. No new code inspection (the R5
  corrections rest on evidence already verified: the wait-consumer
  terminal guards for OD-20, and the `/proc/<pid>/environ` mode-0400
  owner-readability plus relay-worker env inheritance for OD-21, both
  verified live in R4). OD-20 and OD-21 are APPROVED — PROJECT OWNER
  DECISION in R5 (see §1); all other ODs keep their R4 status. R5
  corrections are recorded in §7 (R5 rows) and in the §5 checklist
  (R4 row corrected, R5 row added).
- No test suite was re-run in R5 either: design-only gate, same rationale
  as R0/R1/R2/R3/R4.
- Line counts after R5: A 2,375, B 774, C 976, D 1,353, E 1,137 (6,615 total; R4 was 6,325).
- Counts above were measured at the end of this worker's R5 edits; the
  concurrent transport-contract worker's edits to docs A/B/D (and doc C §3.1) were still in flight — the parent re-verifies final counts after all revisions land.

### R6 verification (2026-12-04)

- HEAD `e580460` ("Automation Studio Phase 2–7 complete architecture design"); `git status --short` at R6 start → 16 modified files + 1 untracked file (the consolidated Phase 2–7 correction work in progress: 15 Phase 2–7 / Gates 2–4 correction files + `gate-1-state-machine.md`, modified by that correction pass; 1 untracked file `phase-2-to-final-contract-matrix.md`). R6 modifies exactly the five Gate 1 documents and nothing else; no other file touched. `git log e4f0f99..e580460` shows exactly seven commits (`f9aa7d1`, `ef6ca6e`, `1598b64`, `08435a3`, `8542131`, `f15d1f9`, `e580460`), all containing only documentation files — no engine code changed between `e4f0f99` and `e580460`, so the code file:line evidence from R0/R1/R2/R3/R4/R5 stands.
- Scope: #28 closeout only — Blocker 1 (exact Windows maintenance-token transport contract, doc A §7.1, doc E OD-21 + OD-W1/OD-W2) and Blocker 2 (metadata corrections in all five headers, doc A §2.12, doc E §5/§6/§7). No new code inspection (the R6 corrections rest on evidence already verified: the `/proc/<pid>/environ` mode-0400 owner-readability plus relay-worker env inheritance for OD-21, both verified live in R4; `zeroize` already an engine dependency, `rust/Cargo.toml:41`, verified in R6; the per-launch HMAC key pipe over inherited fd 3, `relay.rs:5`, verified in R6). #28 is resolved by R6 as a design matter — both blockers specified/corrected — but Gate 1 remains formally UNAPPROVED until the final Gate 1 review is completed and the project owner explicitly approves; R6 itself does not approve Gate 1.
- No test suite was re-run in R6: design-only gate, same rationale as R0/R1/R2/R3/R4/R5.
- Cross-document sweep after all five R6 revisions: no remaining R5-era claims that the R5 revisions were uncommitted or unpushed; no remaining text stating the parent keeps the write end open for the engine's lifetime; all five headers carry R6 with inspection HEAD `e580460`; OD-21 + OD-W1 + OD-W2 present in doc E; the exact Windows contract present in doc A §7.1 (reconstructed Rust retrieval code, failure table, corrected hWrite-close rule, Gap 1/Gap 2, OD-W1/OD-W2); the R5 "documented startup parameter" deferral survives only as a withdrawn-deferral note (doc A §7.1, doc B §7, doc E OD-21/§7); doc A §2.1 repository-state table updated to the R6 inspection. Line counts after R6: A 2,558, B 810, C 985, D 1,365, E 1,162 (6,880 total; R5 was 6,615).
- HEAD moved while R6 was in progress: the consolidated Phase 2–7 correction was committed as `38b00d6` (17 files, documentation only; the sole Gate 1 file it touches is `gate-1-state-machine.md`, the B5 rule-2b change). R6's inspection HEAD remains `e580460`, the state verified at R6 start, and the range `e4f0f99..e580460` (seven documentation-only commits) is unaffected by `38b00d6`. R6's own diff touches exactly the five Gate 1 documents; the B5 changes are committed, so R6's doc B hunks are cleanly separable from them.

### R7 verification (2026-12-04)

- HEAD `3a504c0` ("Automation Studio Gate 1 Revision 6"); `git status --short` at R7 start → clean (verified 2026-12-04). After editing: 17 modified `.md` files under `docs/architecture/automation-studio/` (the five Gate 1 documents + Gate 2 + Phase 2/4/5/6/7 + the six programme documents), nothing staged, no commit or push made by R7. `git diff --stat`: 472 insertions, 187 deletions. `git log e4f0f99..3a504c0` shows exactly nine commits (R1–R6 + `f15d1f9` + `e580460` + `38b00d6`), all containing only documentation files — no engine code changed, so the code file:line evidence from R0–R6 stands.
- Scope: Gate 1 R7 Windows-transport technical completion (doc A §7.1: `SetHandleInformation` write-handle flag clearing with abort on failure, `GetFileType` handle validation, 5 s token-read timeout `TOKEN_READ_TIMEOUT`, completed 20-row failure table, universal grandchild spawn rule; docs B–D aligned; doc E OD-21/OD-22/§5/§6/§7) + Phase 2–7 corrections (catalogue v1/v2/v3, retry taxonomy, Relay NB-1 capability honesty, Phase 6 invoker-token Windows contract with the two-line framing and one strict startup rule, decision recount 64/59/5). No new code inspection beyond evidence already verified: the `CreatePipe` inheritance semantics were validated against the Microsoft documentation by the independent review (Qwen, second round, 2026-12-04) — `CreatePipe` with `bInheritHandle = TRUE` sets `HANDLE_FLAG_INHERIT` on both handles; the R4/R6 evidence (`/proc/<pid>/environ` mode-0400, `zeroize` at `rust/Cargo.toml:41`, the per-launch HMAC key pipe at `relay.rs:5`) stands. The 5 s bound is the independent review's proposal, adopted explicitly with its rationale recorded in doc A §7.1 step 4 (the rejected 30 s alternative is noted there).
- No test suite was re-run in R7: design-only gate, same rationale as R0–R6. The Rust retrieval code in doc A §7.1 step 4 is explicitly uncompiled/unrun specification, not tested implementation; its acceptance tests are future (doc A §11 item 20).
- Cross-document sweep after all R7 revisions (greps across all 21 documents): zero live "no commit or push was made by R5" claims; zero "same as maintenance token" for the invoker transport; zero generic "failed adapter outcome permits retry" (one hit only inside the FR-2.7 correction marker quoting the old wording); zero "are confirmed here"; zero `TOKEN_EOF_TIMEOUT` / 30 s EOF bound; zero "v2 is opt-in per definition" as live text (one hit inside the §17 correction marker); zero "bInheritHandle = TRUE on the read end" (the imprecise formulation R7 replaces); `3a504c0` present in all five Gate 1 documents; `SetHandleInformation` in 9 documents; `TOKEN_READ_TIMEOUT` in 6; `OD-22` in 9; `INVOKER-HANDLE:<value>` in 3 (contract matrix §8.3a, Phase 6, dependency register); `MAINTENANCE:<value>` appears only as the explicitly rejected spelling. The two defects in the independent review are not repeated: Qwen's step-1 restatement of the imprecise pipe formulation was not relied on (the correction was verified from the actual files), and its self-contradictory invoker failure-mode proposal was replaced by the single strict startup rule with the rejected degraded mode recorded.
- Line counts after R7 (before this §6 block was appended): A 2,716, B 827, C 999, D 1,385, E 1,184 (7,111 total; R6 was 6,880). All 21 documents in `docs/architecture/automation-studio/`: 12,772 lines.
- R7 does not approve Gate 1 — #28 remains open until the final Gate 1 review is completed and the project owner explicitly approves; R7 itself makes no commit or push, and whether the R7 revision is committed and pushed afterwards is the project owner's separate decision.

### R8 verification (2026-12-05)

- HEAD `54239a9` ("Automation Studio Gate 1 Revision 7"); `git status --short` at R8 start → clean (verified 2026-12-05). After editing: 17 modified `.md` files under `docs/architecture/automation-studio/` (the five Gate 1 documents + Gate 2 + Phase 2/4/5/6/7 + the six programme documents), nothing staged; the R8 work itself made no commit or push (the revision was committed as `240a3bd` and pushed afterwards by the parent). `git log e4f0f99..54239a9` shows exactly ten commits (R1–R7 + `f15d1f9` + `e580460` + `38b00d6`), all containing only documentation files — no engine code changed, so the code file:line evidence from R0–R7 stands.
- Scope: Gate 1 R8 Windows-transport correction completion (doc A §7.1: overlapped I/O withdrawn — reader thread + `WaitForSingleObject` + full cancellation contract; allowlist completed to `{ hStdInput, hStdOutput, hStdError, hRead }` with an exact per-handle inheritance table; 5 s bound covers the WHOLE handshake — `HANDLE:` line + 32 bytes + EOF — one deadline, monotonic clock; bootstrap parser must not consume NDJSON bytes; OD-22 detection parent-side; docs B–D aligned; doc E OD-21/OD-22/§4/§5/§6/§7) + NB-1 decided (owner decision, option (b) — Relay `"none"` / `"none"`, top-level only, `maxAttempts = 1`, refused in parallel branches and loop bodies; same `logical_operation_id` retained on manual retry; Gate 2 NB-1 + contract-matrix + security-review + dependency-register + open-decisions + Phase 4/5/7 + readiness report) + metadata corrections (R7 committed as `54239a9`). No new code inspection beyond evidence already verified: the handle-list semantics (a handle list is the complete inheritance boundary; stdio must be both listed and assigned via `STARTUPINFO` with `STARTF_USESTDHANDLES`) were validated against the Microsoft documentation by the independent review (Qwen/ChatGPT convergence, 2026-12-04); the R4/R6/R7 evidence (`/proc/<pid>/environ` mode-0400, `zeroize` at `rust/Cargo.toml:41`, the per-launch HMAC key pipe at `relay.rs:5`, `CreatePipe` both-handles-inheritable) stands. The reader-thread mechanism and the whole-handshake bound are the converged review recommendations, adopted explicitly with their rationale recorded in doc A §7.1 step 4.
- No test suite was re-run in R8: design-only gate, same rationale as R0–R7. The Rust retrieval code in doc A §7.1 step 4 is explicitly uncompiled/unrun specification, not tested implementation; its acceptance tests are future (doc A §11 item 20). R8 specifies a valid mechanism and failure semantics but cannot prove the native Electron spawn/`STARTUPINFOEX` configuration — Phase 6 already recognises native-addon/helper-binary work may be needed (doc A §7.1 Gap 2).
- Cross-document sweep after all R8 revisions (greps across all 21 documents): zero live "per-attempt" as a schema value (the last one, in the security-review R7 revision-history row, was corrected to `"none"`; remaining uses are the per-attempt key/nonce scheme, e.g. `wf-step:{instance}:{step}:{attempt}`); zero live "uncommitted"/"not committed" R7 claims (remaining hits are frozen historical correction records and quoted earlier claims, each marked as historical, plus the unrelated transactional "tx not committed" rows in doc D §9); zero "overlapped I/O" as a live mechanism (all remaining hits are the R8 withdrawal mentions); zero "`{ hRead }`" as the complete Phase 2 allowlist (the one hit names it as the incomplete R7 list); `54239a9` present in all five Gate 1 documents; `hStdInput`/`hStdOutput`/`hStdError` present in docs A, B, C, D; `TOKEN_READ_TIMEOUT` in 6 documents; `ADAPTER_NOT_RETRYABLE_IN_PARALLEL` in 4 (Gate 2, open-decisions, Phase 5, Phase 7).
- Line counts after R8 (before this §6 block was appended): A 2,869, B 847, C 1,014, D 1,404, E 1,199 (7,333 total; R7 was 7,111). All 21 documents in `docs/architecture/automation-studio/`: 13,015 lines.
- R8 does not approve Gate 1 — #28 remains open until the final Gate 1 review is completed and the project owner explicitly approves; the R8 work itself made no commit or push. (Update 2026-12-05: the R8 revision was committed as `240a3bd` and pushed by the parent after verification.)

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
| R1 (all five documents) | Metadata retained references to the earlier inspection commit `e4f0f99`, to uncommitted working-tree documents, and statements that no commit or push occurred | Wrong — R1 was committed as `f9aa7d1d66ea7deddcaad76fc7de31edfab3c79c` and pushed `e4f0f99..f9aa7d1` (user approved the push 2026-12-04 17:52 IST). R2 corrects all metadata: Phase 1 baseline `229db2f`, R0 doc commit `e4f0f99`, R1 revision commit `f9aa7d1`, current inspection HEAD `f9aa7d1`, working-tree status verified from the local repo (clean at R2 start). |
| R1 (doc C §3.5, doc A §5.1) | Trigger-envelope overflow stored hash + `itsm_outbox` row id; retention "must not delete envelopes referenced by non-terminal instances" | Inadequate — terminal instances had no protection, and no outbox pruning exists (no `DELETE FROM itsm_outbox` anywhere in the repo) to anchor the rule to. R2 replaces the outbox reference with the content-addressed `workflow_trigger_archive` table (same tx as instance creation); terminal instances retain the envelope for the life of the instance row; outbox pruning is allowed once the archive exists; an archive miss means corruption, never cleanup → `INPUT_UNAVAILABLE` (OD-13, doc C §3.5). |
| R1 (doc D §6.3, doc A §7, doc B §8) | "Generation bumps ONLY on ownership change" + claim predicate including `owner_token = :new` + completion compared only against the node's own stamped fence | Contradictory and unsafe — the disjunct made a same-token live-lease "renewal" bump the generation, and the node-only fence left a window (claim without quarantine yet) in which a stale write still matched. R2: renewal and claim are two statements with disjoint predicates; the generation bumps iff a claim commits while the previous lease was lapsed or absent; every outcome write compares against the parent instance's CURRENT generation, with the proof that a stale executor cannot commit after any reclaim (OD-14, doc D §6.3). (R3 note: the R1 DDL-comment wording survived in doc C §3.1 and is corrected in R3 to the R2 rule, O1.) |
| R1 (doc A §7/§12, doc D §1) | The 60 s tick described as Phase 2 work (OD-11) and the "maintenance invoker" as a Phase 6 concern | Resolved (OD-16): the tick + `workflow.recover` are Phase 2 scheduled *maintenance*; the full 14-point lifecycle coordinator + scheduled *execution* are Phase 6. The recovery guarantee exists from Phase 2; Phase 6 adds execution, not recovery. Idle / unhealthy / shutdown / restart behaviour specified in OD-16 and doc D §1. |
| R1 (doc D §1, doc A §7, doc B §7) | `workflow.recover` "requires `workflow:manage`" with no defined actor | Unimplementable as specified — verified at `f9aa7d1`: `workflow:manage` is Admin-only, `system:workflow` holds only `itsm.change:read/write` + `itsm.sla:read`, and Electron main has no session of its own. R2 (OD-17): new narrow permission `workflow:recover` (Admin role only) + actor `system:maintenance` for the tick path (local-process trust boundary; HTTP proxy must refuse maintenance markers); on-demand path via a logged-in Admin session. |
| R2 (all five documents) | Metadata retained references to the earlier inspection commit `f9aa7d1`, to uncommitted working-tree documents, and statements that no commit or push occurred | Wrong — R2 was committed as `ef6ca6e` and pushed `f9aa7d1..ef6ca6e` (user approved the push 2026-12-04 18:15 IST). R3 corrects all metadata: Phase 1 baseline `229db2f`, R0 doc commit `e4f0f99`, R1 revision commit `f9aa7d1`, R2 revision commit `ef6ca6e`, current inspection HEAD `ef6ca6e`, working-tree status verified from the local repo (clean at R3 start). |
| R2 (doc B §8 rules 2–3) | Transitions on terminal instances refused except reads; node transitions refused when the parent is terminal | Contradicts the compensation model (doc B I-6/I-12, §6; doc A §4.6; doc D §3 step 6). Resolved (R3): two-lifecycle model — forward lifecycle terminal at `failed` and never reopens; compensation lifecycle runs ON the terminal instance with an enumerated exception set (doc B §8 rule 2a). The 8 compensation phase values are kept (terminology was already consistent across all five documents). |
| R2 (doc B §1.1a, §6) | `pending` row described pre-I-11 running limbo (instance still `running` + exhausted failed step) as `pending` | Wrong — limbo is not `pending`. `pending` means the failure handling has completed (instance already `failed`, `compensation_phase='pending'`); recovery completes limbo INTO `pending` in one tx (doc D §3 step 5). Corrected in R3 (doc B §1.1a, §6; doc A §8.2; doc D §2). |
| R2 (doc A §7, doc B §7, doc D §1/§3) | Maintenance authorization via a "local-process trust boundary" — the engine accepts maintenance-marked calls ONLY from the local Electron-main process | No engine-side caller check exists (verified at `ef6ca6e`: `main.rs` performs no authentication; dispatch receives no caller identity). A marker supplied by a caller is not proof the caller is trusted. Replaced (R3, OD-18): per-launch maintenance token (main mints 32-byte CSPRNG token at spawn, env transport, engine verifies in memory) + main's IPC handler denying `workflow.recover` by method name + HTTP proxy denying it by method name (doc A §7.1). (R4 note: the env transport in this R3 replacement is itself withdrawn in R4 — see the R3 row below; current transport is the inherited fd/pipe, OD-21.) |
| R2 (doc B §0, doc A §2.5/§2.6) | "Audit rows are written outside the transaction" (general pattern) | True only for the general `Engine::audit` path. The recovery/relay `audit_row` path writes INSIDE the tx with `?` (verified: `restart_recovery` `wf_recovery` savepoint, workflow.rs:2698; relay `audit_row` in `in_tx`). Resolved (R3, OD-19): single durability contract — state + outbox event + audit row in one tx (target); the current 23 post-commit workflow.rs audit sites are a documented gap (doc D §7, doc A §2.11). |
| R2 (doc D §7) | "Recovery audit rows are written inside the per-instance recovery transaction (existing pattern, workflow.rs:2670-2704)" | True ONLY for the `restart_recovery` path (`audit_row` inside the `wf_recovery` savepoint), not for ordinary transitions. Corrected in R3: doc D §7 rewritten as the single durability contract with the two-path distinction, failure matrix, per-class fail-closed policy, outbox atomicity contract, and `recovery_run_id`. |
| R2 (doc D §9 row 18) | Cancel-orphan fix "not specified, belongs to a later gate" | Contradicts doc B I-7 and doc A §11 item 8, which specify the fix IN this gate. Resolved (R3): the fix IS specified — cancel sets all non-terminal node rows → `cancelled` in the same tx as the instance row (doc D §9 row 18 rewritten). |
| R2 (doc D §2) | "For every non-terminal instance, recovery classifies each node…" | Excludes the `failed` instances the algorithm processes (compensation interrupted, limbo). Corrected in R3: scope is non-terminal instances PLUS `failed` instances with `compensation_phase` in `pending`/`running`/`needs_intervention`. |
| R2 (doc E §6) | Sweep claims: `owner_token = :new` survives only in R1-defect descriptions and the `SET` clause; `workflow.recover` + `workflow:manage` survives only in OD-17; "Phase 6" + maintenance tick survives only in OD-16 | All three false (see §6 R3 correction note): live predicates compare `owner_token = :mine`; `workflow.recover` + `workflow:manage` also appears in doc A §2.10; "Phase 6" + tick also appears in the §5 checklist and doc A §11 item 14. Corrected sweep in §6 R3 verification. |
| R2 (doc C §3.1) | Fencing DDL comment: "bumps ONLY on ownership change (claim by a different token), NEVER on renewal" | Stale R1 wording contradicting the R2 rule. Corrected in R3 to: bumps iff a claim commits while the previous lease was lapsed or absent (same-token reclaim after expiry DOES bump), NEVER on renewal (O1). |
| R3 (all five documents) | Metadata: current inspection HEAD `ef6ca6e`, R3 revisions described as "uncommitted working-tree changes" with "no commit or push" | Wrong in the same way the R1/R2 metadata was: R3 was committed as `1598b64` and pushed 2026-12-04. R4 corrects all metadata: Phase 1 baseline `229db2f`, R0 doc commit `e4f0f99`, R1 revision commit `f9aa7d1`, R2 revision commit `ef6ca6e`, R3 revision commit `1598b64`, current inspection HEAD `1598b64`, working-tree status verified from the local repo (clean at R4 start). R4 revisions are uncommitted working-tree changes; no commit or push was made by R4. |
| R3 (this document, OD-12) | "waiting compensation steps wait properly (node `waiting`, phase stays `running`)" | Withdrawn in R4: the wait consumers all assume a non-terminal forward-waiting instance (`advance_instance` early-returns on terminal, `workflow.rs:2314-2316`; `processTimers` skips terminal instances, `:3060-3066`; `signal_instance` refuses terminal instances, `:3569-3577`; `checkStep` refuses terminal instances, `:3843-3862`). Explicit v1 policy instead: `WAITING_COMPENSATION_PROHIBITED` — `validate_steps` refuses `wait.signal` / `wait.timer` / `wait.window` in the compensation list at validation time (`VALIDATION_FAILED`, definition not saved); defence in depth at dispatch, `run_compensation` treats a `Waiting` return as a step failure (`WAITING_COMPENSATION_UNSUPPORTED`, step recorded failed, compensation continues, phase outcome by the existing rule). No compensation timer rows, no compensation signal consumption, no waiting compensation nodes; node states `pending \| running \| completed \| failed \| skipped` (OD-20). |
| R3 (this document, OD-18; doc A §7.1) | Maintenance token passed "via environment"; "token never leaves main's and the engine's memory"; disk/log exfiltration "impossible by construction" | Withdrawn in R4: `/proc/<pid>/environ` is mode 0400 owned by the process owner — any same-UID process can read another process's full environment with a plain read (verified live); `ps eww` exposes it the same way; the engine spawns Python relay workers without env clearing, so an env-var token would also be readable in every relay child's environ. Replaced (R4, OD-18/OD-21): inherited file descriptor / pipe — main creates a pipe at spawn, passes the read end as fd 3, writes the 32-byte CSPRNG token once, closes its write end; engine reads fd 3 at startup, closes it, holds the token in memory only; CLOEXEC / close-before-spawn so relay children never inherit the token fd; the token is NEVER in any process environment. Threat model rewritten as 8 actors with explicit exclusions (same-UID active attack, root, compromised plugins, remote out of scope) and stated residual risks (core dumps; in-launch replay; HMAC challenge/response deferred). |
| R3 (doc E §5) | "No commit or push made (by this revision, R3)" as a live ✅ row | False as a live claim — R3 was committed as `1598b64` and pushed 2026-12-04. Corrected in R4 (§5): the R3 row is marked ❌-corrected and a new R4 row records that R4 made no commit or push. |
| R4 (all five documents) | Metadata: current inspection HEAD `1598b64`, R4 revisions described as "uncommitted working-tree changes" with "no commit or push" | Wrong in the same way the R1/R2/R3 metadata was: R4 was committed as `08435a3` and pushed 2026-12-04. R5 corrects all metadata: Phase 1 baseline `229db2f`, R0 doc commit `e4f0f99`, R1 revision commit `f9aa7d1`, R2 revision commit `ef6ca6e`, R3 revision commit `1598b64`, R4 revision commit `08435a3`, current inspection HEAD `08435a3`, working-tree status verified from the local repo (clean at R5 start). R5 revisions are committed at `8542131` (committed and pushed 2026-12-04). **Correction (R6):** the R5 sentence claiming "uncommitted working-tree changes" with "no commit or push" was wrong in the same way the R4 sentence was. |
| R4 (this document, OD-20/OD-21) | OD-20 and OD-21 recorded as BLOCKING open decisions awaiting project-owner approval | Decided in R5: both APPROVED — PROJECT OWNER DECISION. OD-20: waiting compensation prohibited in v1 (`WAITING_COMPENSATION_PROHIBITED`), validation-time + dispatch-time (`WAITING_COMPENSATION_UNSUPPORTED`) refusal, no compensation waiting/resume subsystem, no change to forward-workflow waiting behaviour. OD-21: inherited fd/pipe maintenance token transport, POSIX + Windows contracts, token lifecycle, token isolation, constant-time verification, narrow `workflow:recover` authority, same-UID active attack and privileged administrator exclusions, core-dump and in-launch replay residual risks. Neither OD blocks Phase 2 any longer. |
| R4 (doc E §5) | "No commit or push made (by this revision, R4)" as a live ✅ row | False as a live claim — R4 was committed as `08435a3` and pushed 2026-12-04. Corrected in R5 (§5): the R4 row is marked ❌-corrected and a new R5 row records that R5 made no commit or push. |
| R5 (all five documents) | Metadata: current inspection HEAD `08435a3`, R5 revisions described as "uncommitted working-tree changes" with "no commit or push" | Wrong in the same way the R1/R2/R3/R4 metadata was: R5 was committed as `8542131` and pushed 2026-12-04. R6 corrects all metadata: Phase 1 baseline `229db2f`, R0 doc commit `e4f0f99`, R1 revision commit `f9aa7d1`, R2 revision commit `ef6ca6e`, R3 revision commit `1598b64`, R4 revision commit `08435a3`, R5 revision commit `8542131`, current inspection HEAD `e580460`, working-tree status at R6 start: 16 modified files + 1 untracked file (consolidated Phase 2–7 correction work in progress). R5 revisions are committed at `8542131`. |
| R5 (doc A §7.1, doc E OD-21) | Windows maintenance-token transport: the exact handle-identifier mechanism deferred to implementation ("exact parameter spelling is a Phase 2 implementation detail") | #28 Blocker 1: an essential design decision may not be deferred. R6 specifies the exact contract (doc A §7.1): `CreatePipe` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, handle value as the first stdin line `HANDLE:<value>` before the JSON-RPC stream, Rust read of exactly 32 bytes + EOF check, parent closes `hWrite` immediately after writing (the EOF deadlock in the first draft is corrected), `Zeroizing` token, native-addon prerequisite recorded. The R5 deferral is withdrawn. OD-21 remains APPROVED — PROJECT OWNER DECISION; OD-W1 (stdin first line) and OD-W2 (`Zeroizing`) approved in R6. |
| R5 (doc E §5) | "No commit or push made (by this revision, R5)" as a live ✅ row | False as a live claim — R5 was committed as `8542131` and pushed 2026-12-04. Corrected in R6 (§5): the R5 row is marked ❌-corrected and a new R6 row records that the R6 work itself made no commit or push. |
| R6 (all five documents) | R6 changes (this revision, 2026-12-04) | R6 specifies the exact Windows maintenance-token transport contract (Blocker 1, #28 — doc A §7.1, doc E OD-21 + OD-W1/OD-W2) and corrects the R5 metadata (Blocker 2, #28 — all five headers, doc A §2.12, doc E §5/§6/§7). Design only: no implementation is authorized by this revision, and R6 does not approve Gate 1 — #28 remains open until the final Gate 1 review is completed and the project owner explicitly approves. |
| R7 (all five Gate 1 documents + Phase 2–7 architecture documents) | R7 changes (this revision, 2026-12-04) | R7 technically completes the Windows maintenance-token transport contract (doc A §7.1: `SetHandleInformation` write-handle flag clearing with abort on failure, `GetFileType` handle validation, 5 s token-read timeout `TOKEN_READ_TIMEOUT`, completed failure table, universal grandchild spawn rule; docs B–D aligned; new open decision OD-22) and corrects the R6 metadata (Blocker 2, #28 — all five headers, doc A §2.1/§2.12, doc E §5/§6/§7). R7 also corrects the Phase 2–7 catalogue (v1/v2/v3), retry taxonomy (only `failed_no_effect` auto-retries), Relay NB-1 capability honesty, and the Phase 6 invoker-token Windows contract (separate token, two-pipe framing, one strict startup rule). Design only: no implementation is authorized by this revision, and R7 does not approve Gate 1 — #28 remains open until the final Gate 1 review is completed and the project owner explicitly approves. |
| R8 (all five Gate 1 documents + Phase 2–7 architecture documents) | R8 changes (this revision, 2026-12-05) | R8 corrects the R7 Windows transport contract (doc A §7.1: overlapped I/O withdrawn — the token read is done on a dedicated reader thread with `WaitForSingleObject` and the full cancellation contract; the allowlist is completed to `{ hStdInput, hStdOutput, hStdError, hRead }` with an exact per-handle inheritance table; the 5 s bound covers the WHOLE handshake — `HANDLE:` line + 32 bytes + EOF — one deadline, monotonic clock; the bootstrap parser must not consume NDJSON bytes; OD-22 detection is parent-side) and corrects the R7 metadata (all five headers, doc A §2.1/§2.12, doc E §5/§6/§7 — R7 committed as `54239a9` and pushed 2026-12-04). R8 records NB-1 as DECIDED (owner decision, option (b) — Relay `"none"` / `"none"`, top-level only, `maxAttempts = 1`, refused in parallel branches and loop bodies; the same `logical_operation_id` is retained on manual retry). Design only: no implementation is authorized by this revision, and R8 does not approve Gate 1 — #28 remains open until the final Gate 1 review is completed and the project owner explicitly approves. |
| R9 (all five Gate 1 documents) | R9 changes (this revision, 2026-12-07) | Final-review reconciliation (#28): owner instruction "Whatever qwen chatgpt n you agree together" recorded as delegating/approving the three-reviewer agreed resolution. OD-18 APPROVED (complete mechanism; OD-21 reconciled as its transport component), OD-19 option A APPROVED, OD-22 option A fail-closed APPROVED. Windows cancellation protocol completed (doc A §7.1 step 4: cancellation state before every blocking read, `ERROR_NOT_FOUND` race handling, bounded 2 s grace, whole-process termination on non-termination). Windows evidence stated honestly: Linux-only today, Windows transport contract-only not compiled/run, native-addon prerequisite outstanding, no verification claimed. Documentation only; #28 closure follows reviewer agreement on R9. |