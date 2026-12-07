# Gate 1 — Container-State and Recovery Contract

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


> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> **Gate 1 Revision 8 (R8) — Windows transport correction completion (reader-thread token read, complete stdio/token allowlist, whole-handshake 5 s bound, NB-1 decided, OD-22 detection) + metadata corrections, 2026-12-05.**
> Scope: design and research only. No implementation is authorized by this
> document. No source code, migration, database, or other file was modified
> by this revision. R8 was committed as `240a3bd` and pushed 2026-12-05 (the R8 work itself made no commit or push).
> Baseline commit: `229db2f` ("Automation Studio Phase 1 (issue #26)").
> R0 Gate 1 documentation commit: `e4f0f99` ("Automation Studio Gate 1 design",
> committed and pushed 2026-12-04).
> R1 revision commit: `f9aa7d1` ("Automation Studio Gate 1 Revision 1",
> committed and pushed 2026-12-04).
> R2 revision commit: `ef6ca6e` ("Automation Studio Gate 1 Revision 2",
> committed and pushed 2026-12-04).
> R3 revision commit: `1598b64` ("Automation Studio Gate 1 Revision 3",
> committed and pushed 2026-12-04).
> R4 revision commit: `08435a3` ("Automation Studio Gate 1 Revision 4",
> committed and pushed 2026-12-04).
> R5 revision commit: `8542131` ("Automation Studio Gate 1 Revision 5",
> committed and pushed 2026-12-04).
> R6 revision commit: `3a504c0` ("Automation Studio Gate 1 Revision 6",
> committed and pushed 2026-12-04; full SHA
> `3a504c0934f72753f4ea57a216de85a79770e21a`, verified against `git log`
> and `git ls-remote origin main` at R7 start).
> R7 revision commit: `54239a9` ("Automation Studio Gate 1 Revision 7",
> committed and pushed 2026-12-04; full SHA
> `54239a9bc387a70941d867f2380d947ead18dd29`, verified against `git log`
> and `git ls-remote origin main` at R8 start).
> Current inspection HEAD: `54239a9`, branch `main`, schema v24, working
> tree at R8 start: clean (`git status --short` empty at R8 start,
> verified 2026-12-05; the R7 revisions are committed as `54239a9` and pushed 2026-12-04 —
> see the header and doc E §6 R8 verification). R8 was committed as `240a3bd` and pushed 2026-12-05 (the R8 work itself made no commit or push).
> **Code-inspection baseline:** the engine code verified in §2 was inspected
> at `e4f0f99`; no engine code changed between `e4f0f99` and `54239a9` —
> the range contains only documentation commits (verified by
> `git log e4f0f99..54239a9`: `f9aa7d1`, `ef6ca6e`, `1598b64`, `08435a3`,
> `8542131`, `f15d1f9`, `e580460`, `38b00d6`, `3a504c0`, `54239a9`), so the file:line
> evidence stands. The R1 claim that the five documents were "uncommitted
> working-tree files" with "no commit or push" is corrected here: R1 was
> committed as `f9aa7d1` and pushed. The R2 claim that the five documents
> were "uncommitted working-tree changes" with "no commit or push" is
> likewise corrected here: R2 was committed as `ef6ca6e` and pushed
> 2026-12-04. The R3 claim that the five documents were "uncommitted
> working-tree changes" with "no commit or push" is likewise corrected
> here: R3 was committed as `1598b64` and pushed 2026-12-04. The R4
> claim that the five documents were "uncommitted working-tree changes"
> with "no commit or push" is likewise corrected here: R4 was committed
> as `08435a3` and pushed 2026-12-04. The R5 claim that the five
> documents were "uncommitted working-tree changes" with "no commit or
> push" is likewise corrected here: R5 was committed as `8542131` and
> pushed 2026-12-04. The R5 revisions in this file are committed at
> `8542131`. The R7 claim that the five documents were "uncommitted working-tree changes"
> with "no commit or push" is likewise corrected here: R7 was committed as
> `54239a9` and pushed 2026-12-04. The R7 revisions in this file are committed at
> `54239a9`.
> **Verified vs proposed:** §2 (including §2.9, added in R1, §2.10, added
> in R2, and §2.11, added in R3) records behaviour **verified** against
> the code at `e4f0f99`, with file:line evidence; everything in §3 onward
> is **proposed design**, clearly marked as such. Where R1 corrects an R0
> claim, the correction is stated explicitly and the R0 wording is
> replaced, not silently left standing. R1 normative decisions are labelled
> **(R1)** where they first appear; R2 normative decisions are labelled
> **(R2)** where they first appear; R3 normative decisions are labelled
> **(R3)** where they first appear; R4 normative decisions are labelled
> **(R4)** where they first appear. R5 records the owner approval of OD-20
> and OD-21 (doc E) and corrects the R4 metadata. R6 specifies the exact
> Windows maintenance-token transport contract (§7.1, OD-21) and corrects
> the R5 metadata. §2.12, added in R4, records the R4 correction record;
> the R5 metadata correction and the R6 metadata correction are recorded
> there.
> This document was written read-only against the repo tree: no source file,
> migration, database, or dependency was modified. The R5 revisions in this
> file are committed at `8542131`; the R4 documents are committed
> at `08435a3`.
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
HEAD `229db2f` (schema v24) at R0, and the R4 re-inspection at `1598b64` and the R5 inspection at `08435a3`
confirmed no engine code changed between the two (the range contains only
the four documentation commits `f9aa7d1`, `ef6ca6e`, `1598b64`, and `08435a3` —
`git log e4f0f99..08435a3`), so the line numbers stand. Line numbers are for that
HEAD; Phase 1 moved many of them relative to the December 4 readiness
snapshot.

### 2.1 Repository state at inspection

| Item | Value |
|---|---|
| Branch / HEAD | `main` / `54239a9` "Automation Studio Gate 1 Revision 7 (issue #26)" (R0 inspection was at `229db2f`; R4 inspection at `1598b64`; R5 inspection at `08435a3`; R6 inspection at `e580460`; R7 inspection at `3a504c0`; R8 inspection at `54239a9`) |
| Parent | `3a504c0` (parent of `54239a9`; Phase 2–7 consolidated correction; the R7 revision was `54239a9`, the R6 revision was `3a504c0`, the R5 revision was `8542131`, the R4 revision was `08435a3`, the R3 revision was `1598b64`, the R2 revision was `ef6ca6e`, the R1 revision was `f9aa7d1`, the R0 revision was `e4f0f99`, Phase 1 baseline `229db2f`, #15 seed-workflow fix `d078154`) |
| Working tree | Clean at R7 start (`git status --short` empty at R7 start, verified 2026-12-04); R7 revisions committed as `54239a9` and pushed 2026-12-04 (R8 correction — the R7 "uncommitted working-tree changes" claim is corrected here, as the R1–R5 claims were corrected in R7). Clean at R8 start (`git status --short` empty at R8 start, verified 2026-12-05) |
| Schema version | v24 (`MIGRATIONS` max; `latest_version()`, `rust/src/migrations.rs:4266`); v23 has no migration (reserved for issue #9) |
| Workflow engine | `rust/src/workflow.rs`, 5,084 lines; `rust/src/secret_scan.rs`, 394 lines (new in Phase 1) |
| Methods / events / tables | 416 JSON-RPC methods, 424 event types, 122 tables |
| Tests (baseline) | cargo 367/0, worker pytest 166/3 (per Phase 1 verification report; not re-run in this gate — this gate changes no code) |

Nothing has changed in the ENGINE code since Phase 1: HEAD, tree, and
migration sequence are exactly as the Phase 1 verification report recorded
them, and the commits since Phase 1 are documentation only
(`e4f0f99`, `f9aa7d1`, `ef6ca6e`, `1598b64`, `08435a3`, `8542131` —
Gate 1; `f15d1f9` — Gates 2–4; `e580460` — Phase 2–7; no source, migration, or
database change in any of them).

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
  written through **two paths (R3, verified at `ef6ca6e`)**: the general
  path is `Engine::audit` (engine.rs:567-603), which has no transaction of
  its own and is called with its result discarded
  (`let _ = engine.audit(…)` — 177 such call sites repo-wide; 23 in
  workflow.rs, all outside any `in_tx` closure, so a refused audit write
  is silently dropped and a state transition can commit while its audit row
  is lost); the second path is `workflow.rs::audit_row` (442-480), which
  runs INSIDE the `wf_recovery` savepoint of `restart_recovery` with `?`
  (workflow.rs:2698 — a failed audit row aborts startup) and the relay's
  `audit_row` inside `in_tx` with `?` (7 of 9 sites). **Target (OD-19,
  Phase 2):** every workflow audit row inside the same transaction as its
  state transition (the `audit_row` pattern); doc D §7 carries the single
  durability contract and the failure matrix. The R0/R1/R2 sentence "audit
  rows are written outside the tx" is true only for the general
  `Engine::audit` path, not for the recovery/relay paths.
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
| `docs/schema/05-workflow.md` (and the `workflow.rs` header): "state transition + event + audit row in one transaction per step" | True per **phase**, not per whole step (§2.2). Audit: the general `Engine::audit` path writes outside the tx (result discarded, silently dropped on refusal — 177 sites); the recovery/relay `audit_row` path writes INSIDE the tx with `?` (R3, verified at `ef6ca6e`). Target (OD-19): all workflow audit rows inside the state tx. |
| Readiness report Gate 2: "Relay retry mints a new job" | True, and unchanged; the per-attempt key is `wf-step:{instance}:{step}:{attempt}` (`workflow.rs:2402`). Gate 2 owns the stable logical-operation identity. |
| R2 (OD-17, doc A §7 / doc B §7): maintenance authorization via a "local-process trust boundary" — the tick path is a dedicated system capability "accepted only from the local Electron-main process over the stdio/bridge channel" | **No engine-side caller check exists.** `main.rs` performs no authentication; dispatch receives only engine/method/params and cannot distinguish an Electron caller from any other stdio caller; `require_session` accepts only a `sessionId` resolving to a sessions/users row — no service-identity, localhost, or pre-shared-secret path. The boundary must therefore be enforced OUTSIDE the engine: Electron main as sole holder of the stdio handles + a per-launch maintenance token verified by the engine in memory + HTTP proxy refusing maintenance methods by name (R3, OD-18, §7.1). |
| R2 (all five documents): "R2 revisions are uncommitted working-tree changes" / "no commit or push made by R2" | **Wrong.** R2 was committed as `ef6ca6e` and pushed 2026-12-04 (`git log e4f0f99..ef6ca6e` shows `f9aa7d1`, `ef6ca6e`). R3 corrects the metadata in all five headers. |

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

### 2.9 R1 verification notes — re-inspection at `e4f0f99` (added in R1; FROZEN — R1-era history)

> **Frozen history (R3 note).** This section is retained verbatim as the
> R1-era verification record. Two of its items are superseded by later
> revisions and must NOT be read as current: (a) "the full trigger payload
> is recoverable from the `itsm_outbox` row via `trigger_event_id`" —
> R2 replaces the outbox reference with the content-addressed
> `workflow_trigger_archive` table (OD-13, doc C §3.5); (b) any statement
> that audit rows are written outside the transaction — R3 distinguishes
> two audit paths (general `Engine::audit` outside the tx; recovery/relay
> `audit_row` inside the tx) and sets the OD-19 target (§2.11, doc D §7).
> The current verification notes are §2.10 (R2) and §2.11 (R3).

The R0 text above was verified at `229db2f`. R1 re-inspected the tree at
`e4f0f99` (the Gate 1 design commit itself; no engine code changed between
the two). The following sharpen or correct R0; they are the evidence base
for the R1 design changes in §4–§11. Every item below is a verified fact.

- **Lease expiry is compared in exactly one place.** The only
  lease-expiry comparison in the codebase is `restart_recovery` at startup
  (`workflow.rs:2643`). `processTimers` (`workflow.rs:3028`) and
  `outbox.dispatch` (`events.rs:1442`) are manual UI-button RPCs only; no
  periodic invocation of either exists. The only periodic code anywhere is
  Electron's 30 s `app.ping` heartbeat (`src/main/bridge.ts:129-156`, with
  an in-flight guard), which never calls `processTimers`. Consequence: a
  lease that is still live at startup (crash shortly after lock) expires
  later while the app is open with no pass to notice it — the gap the R1
  maintenance tick (§7) closes.
- **RPC serialization exists in exactly one place.** Serialization is the
  engine's single-threaded stdio loop (`rust/src/main.rs:160-207`).
  Electron bridge / preload / web-server have no queue and no mutex.
  The approved record's "Electron main owns lifecycle coordination with
  serialized RPC" is **not yet implemented** — Electron main today owns
  spawn / health / restart only (§7, R1).
- **Engine shutdown has no hook.** SIGTERM / stdin EOF set a shutdown
  flag; there is no `Drop` hook and the Relay worker is not killed on exit.
  Leases are therefore never released on shutdown (§7, R1).
- **`fail_instance` order in current code is compensation FIRST, then
  `failed`.** `fail_instance` (`workflow.rs:2234-2267`) runs compensation
  first, then sets instance status `failed` (`:2253-2262`). R0 §4.6's
  "runs after the instance fails" described the *intended* R0 design, not
  the code; R1 §4.6 makes failed-first the deliberate normative change and
  records the event-order compatibility note. `fail_instance` is called
  only from `advance_instance` (`:2570`) and `check_step` (`:3905`);
  `cancel` never runs compensation.
- **Compensation today is undurable and unresumable.** Compensation steps
  run in declaration order (not reverse), get **no** `workflow_steps` rows,
  and their outcomes live only in a local `Vec`; the only durable traces
  are `compensation_started` / `compensation_completed` events plus one
  audit row. A compensation step returning `Waiting` is counted as
  completed (not failed) and the wait is never honoured. A crash
  mid-compensation leaves the instance `running` (non-terminal) with an
  exhausted failed step, `compensation_started` emitted, and no record of
  which compensation steps ran; `restart_recovery` cannot see it (no step
  rows) and `advance_instance` returns early on the exhausted failed step
  (`:2347-2357`) — the instance is stuck in limbo with no coded
  intervention path. `parse_steps_json(…).unwrap_or_default()`
  (`:2247`) silently yields **empty** compensation on a corrupt
  definition. Event type `molecule.workflow.step_compensated` is
  registered (`migrations.rs:2449`) but **never emitted anywhere**. No
  compensation column, table, or field exists anywhere in the codebase.
- **The step-lock UPDATE has no status guard.** The lock UPDATE
  (`workflow.rs:2403-2420`) is an unconditional overwrite — no `WHERE
  status = …` guard. There is no `locked_at` column and no lease renewal
  anywhere (grep for `renew` returns 0 hits). `locked_by` is the static
  string `"system:workflow"`.
- **`state_json` is UPDATEd in exactly one place repo-wide:**
  `restart_recovery` (`workflow.rs:2686`, `uncertainSteps` only).
  `checkStep` (`:3826`) never removes the key from `uncertainSteps`
  (append-only today).
- **No `BEGIN`/`COMMIT` literals exist in `rust/src`.** All mutations go
  through `in_tx` SAVEPOINTs (`itsm.rs:488-502`); the only direct
  savepoint in `workflow.rs` is `wf_recovery`.
- **Relay `relay-job-result` signals (`consumed = 0`) have no consumer.**
  There is no `wait_approval` concept anywhere (zero hits).
- **Caps actually enforced:** 500 steps + 256 KiB definition
  (`validate_steps`, at save AND dispatch), `maxAttempts` 1–10.
  Nesting / loop / 5,000-step / parallel / action-timeout / log caps do
  **not** exist in code. `eval_condition` has exactly 9 operators plus
  `all`/`any`/`not`. No `control.*` step type exists; the catalogue
  `controlSteps` are the 3 `wait.*` actions, which **are** in
  `SUPPORTED_ACTION_TYPES`.
- **Event-triggered start input is not the event payload.** The `input`
  built at event-triggered start is only the 4-field summary
  `{triggerEventType, entityType, entityId, aggregateId}`; the full
  envelope is in `triggerEvent` (§2.3). The original input lives
  **nowhere else** as a dedicated column; fragments are duplicated in the
  `trigger_event_id` / `correlation_id` / `aggregate_type` /
  `aggregate_id` columns, and the full trigger payload is recoverable
  from the `itsm_outbox` row via `trigger_event_id`. This is why R1 (§5.1)
  introduces the immutable `workflow_instance_inputs` table.
- **Delegation lives only in `state_json.delegation`** plus the executor
  username in `authorized_by`. `input_ref` is never populated. Instances
  have no row-version / optimistic-lock column.

### 2.10 R2 verification notes — re-inspection at `f9aa7d1` (added in R2)

The R1 text above was verified at `e4f0f99`. R2 re-inspected the tree at
`f9aa7d1` (the R1 revision commit itself; no engine code changed between
the two — `f9aa7d1` contains only the five Gate 1 documents). The
following are verified facts that correct R1 design assumptions; they are
the evidence base for the R2 corrections in §5.1, §7, §11 and doc E
OD-13–OD-17.

- **RBAC: `system:workflow` does NOT hold `workflow:manage`.** The
  `system:workflow` actor's fixed permission set is ONLY
  `itsm.change:read`, `itsm.change:write`, `itsm.sla:read`
  (`workflow.rs` `WORKFLOW_PERMISSIONS`). `workflow:manage` is
  Admin-only (`migrations.rs:2275`); Operator has `workflow:read` +
  `workflow:signal` only. R1 specified `workflow.recover` as requiring
  `workflow:manage` without defining the actor — Electron main cannot
  call it: it has no session of its own (`bridge.ts:660, 667` forwards the
  renderer's `sessionId`), and `require_session` (`engine.rs:775`)
  requires a non-empty `sessionId`. R2 (OD-17) introduces the narrow
  permission `workflow:recover` (Admin role only) + actor
  `system:maintenance` for the tick path, and the Admin session for the
  on-demand path.
- **Outbox: no pruning exists and no `DELETE FROM itsm_outbox` exists
  anywhere in the repo.** Outbox rows are status-updated only
  (pending → dispatched). R1's overflow policy (trigger-envelope hash +
  `itsm_outbox` row id, with a retention statement protecting references
  for non-terminal instances) therefore rested on a retention rule for a
  cleanup that does not exist — and left terminal instances unprotected
  once such a cleanup arrived. R2 (OD-13, doc C §3.5) replaces the
  outbox reference with the content-addressed `workflow_trigger_archive`
  table in the same SQLite DB, so no instance input depends on outbox
  retention at all.
- **The R1 claim predicate conflated renewal and claim.** R1's single
  claim statement included the disjunct `owner_token = :new` alongside
  the generation bump, while its prose said the generation bumps ONLY on
  ownership change — the two cannot both hold: a live lease held by the
  same token would bump the generation on "renewal". R2 (doc D §6.3)
  splits renewal and claim into two statements with disjoint predicates
  and defines the generation rule exactly (bumps iff a claim commits
  while the previous lease was lapsed or absent), and makes every outcome
  write compare against the parent instance's CURRENT generation.
- **The Phase 2 / Phase 6 split was stated both ways in R1.** OD-11
  called the tick Phase 2 work; doc A §7/§12 called the "maintenance
  invoker" a Phase 6 concern. R2 (OD-16) resolves it: the 60 s tick +
  `workflow.recover` are Phase 2 scheduled *maintenance*; the full
  14-point lifecycle coordinator + scheduled *execution* are Phase 6.
  The authoritative plan's Phase 2 scope already includes "Recovery
  implementation"; its Phase 6 scope is the graph editor + schedule /
  webhook triggers + the two new actions.

### 2.11 R3 verification notes — re-inspection at `ef6ca6e` (added in R3)

R3 re-inspected the tree at `ef6ca6e` (HEAD, branch `main`, schema v24,
tree clean at R3 start). No engine code changed between `e4f0f99` and
`ef6ca6e` (only the two documentation commits `f9aa7d1`, `ef6ca6e`), so all
R0/R1/R2 file:line evidence stands. Four read-only inspections were run
for the R3 corrections; each finding below is classified **verified
existing behaviour** / **proposed architecture** / **future implementation
requirement** / **unresolved design decision** (doc E OD-18/OD-19).

- **Audit / transactions (verified existing behaviour).** `Engine::audit`
  (engine.rs:567-603) has no `BEGIN`/`COMMIT` of its own — its write joins
  whatever transaction the caller happens to be in; on failure it returns
  `Err`, never retries/logs/falls back; every production caller discards
  the result (177 `let _ = ….audit(` sites repo-wide; 23 in workflow.rs;
  zero propagate with `?`). `in_tx` (itsm.rs:488-501) is `SAVEPOINT
  itsm_txn` on the shared connection. All 23 workflow.rs audit sites are
  OUTSIDE any `in_tx` closure (post-commit autocommit INSERTs, errors
  dropped) — e.g. `fail_instance` tx at 2249, audit at 2259;
  `advance_instance` outcome txs 2403/2427/2510/2544, audits at
  2443/2532/2560. Exceptions where audit IS atomic with state:
  `restart_recovery` (SAVEPOINT `wf_recovery`, `audit_row` with `?` at
  workflow.rs:2698, failure aborts startup via engine.rs:385) and
  `relay.rs::audit_row` (7 of 9 sites inside `in_tx` with `?`;
  `transition_job`'s `audit_row` inside the caller's tx).
  `workflow.rs::audit_row` (442-480) is called only from
  `restart_recovery`. Outbox event intent IS atomic with state for
  workflow/ITSM/relay (enqueue inside `in_tx`; test
  `outbox_emission_is_atomic_with_rollback` workflow.rs:4928-5000),
  EXCEPT: ECA `notification.sent` (events.rs:2318, no `in_tx` anywhere in
  events.rs), check-run emits (checks.rs:3195, 3324, 3449, 3484 outside
  `in_tx`), login-failure/MFA paths (handlers.rs:1445, 1464, 1487, 1763 —
  standalone, acknowledged best-effort, "the audit row above is the
  authoritative record"). Failure combinations, all verified in code:
  state commits + audit fails = routine (row dropped, success returned,
  no retry/reconciliation; `verify_audit_chain` is read-only, no replay);
  audit commits + state rolls back CAN happen across separate steps
  (`check_step` audits at 3898 then `fail_instance` fails swallowed;
  signal audits at 3640 then advance fails); crash between = state+event
  durable, no audit row, no reconstruction; retried advance can produce
  duplicate audit rows (fresh UUIDs, no idempotency). No fail-closed
  durability policy for `Engine::audit` exists today; only content
  validation (`validate_audit_content`, secret_scan.rs:268-294 — rejects,
  never redacts) and the relay/restart_recovery `?` sites. Doc comments
  overstate the code: workflow.rs:15-17 header ("ONE transaction per
  step"), `create_definition` doc (3117-3118), `fail_instance` doc
  (2233-2234). **Future implementation requirement (OD-19):** every
  workflow audit row inside the same tx as its state transition.
- **Authorization / service principals (verified existing behaviour).**
  `system:workflow` holds exactly three permissions
  (`itsm.change:read`, `itsm.change:write`, `itsm.sla:read`,
  workflow.rs:112-115, compile-time const; `workflow_session_ctx()`
  workflow.rs:379-388, roles `["workflow"]`, mfa_verified true).
  `workflow:*` permissions today: only read/manage/signal
  (engine.rs:69-71; Admin = ALL_PERMISSIONS, Operator read+signal,
  Read-Only read, Approver none). **No `workflow:recover` permission, no
  `workflow.recover` RPC, no `system:maintenance` actor anywhere in code**
  (only in the Gate 1 R2 documents). `require_session`
  (engine.rs:775-900) accepts only a `sessionId` resolving to a
  `sessions`/`users` row — no service-identity, localhost, or
  pre-shared-secret path. `main.rs` performs NO authentication — any
  process able to write to the engine's stdin can submit any method;
  authorization is per-method inside dispatch/callee; there is no central
  auth gate and no caller-type distinction (dispatch receives only
  engine/method/params). No-auth methods: app.ping, app.getStatus,
  health.list, auth.setupFirstAdmin/login/mfaChallenge. Every existing
  recovery-adjacent RPC (advance, processTimers, checkStep) requires a
  logged-in Admin session (`workflow:manage` is Admin-only). Startup
  recovery (`restart_recovery`, workflow.rs:2621) runs with no
  actor/session/permission context (raw DB connection); its event/audit
  are attributed to `system:workflow`. Other service actors that DO
  exist: `system:eca` (events.rs:88, only `itsm.sla:read`),
  `system:relay` (relay.rs:582), `system:event`. Adding a permission:
  `ALL_PERMISSIONS` const (engine.rs:31) is authoritative; Admin's list
  IS `ALL_PERMISSIONS` so a new permission auto-grants to Admin on startup
  re-seed (engine.rs:361-370); `validate_permissions`
  (handlers.rs:2674-2682) rejects any role permission not in
  `ALL_PERMISSIONS`; migration SQL seeds fresh DBs
  (e.g. migrations.rs:2274-2279). **Future implementation requirements
  (OD-17/OD-18):** the `workflow:recover` permission, the
  `workflow.recover` RPC, the `system:maintenance` principal, and the
  per-launch maintenance token mechanism — none exists today.
- **Electron / HTTP boundaries (verified existing behaviour).** Electron
  main registers exactly ONE IPC handler (`molecule:invoke`,
  main.ts:42-46) and performs NO session/permission check of its own
  (`handleMethod`, bridge.ts:697-813, forwards verbatim by default).
  `app.restartEngine` is handled entirely in main (bridge.ts:599-614)
  with NO authorization — reachable by any renderer via preload; the
  engine has NO such method, so over HTTP it fails `-32601 Method not
  found`. Preload is a fixed literal allow-list (preload.ts:1123,
  `window.molecule`); 415 distinct method strings, all in the
  `MoleculeMethod` union (ipc.ts:621-1080); NO generic/escape-hatch
  invoke method — a renderer can call any allow-listed method with
  arbitrary params (including any `sessionId`), but cannot call outside
  the allow-list or reach stdio directly. HTTP proxy
  (scripts/web-server.mjs): no auth of its own, no allow-list/deny-list,
  no header inspection; POST /api/rpc forwards any method verbatim (body
  > 10 MiB → 413); the caller controls method + params including
  `sessionId`, but the engine validates `sessionId` against its sessions
  table and trusts NO caller-supplied actor/principal field
  (`audit.list`'s `actor` param is a filter only, handlers.rs:3049, after
  an `audit:read` check). `workflow.processTimers` (`workflow:manage`)
  and `itsm.outbox.dispatch` (events:manage/incident-write) are manual,
  permission-checked UI-button RPCs with NO automatic invocation.
  `restart_recovery` is startup-only, no RPC surface. Engine stdio loop
  (main.rs:69-104) is single-threaded and serialized. **Bottom line: no
  maintenance authorization model exists today, and the engine cannot
  distinguish an Electron caller from an HTTP caller** — any future
  "Electron is trusted" rule has no existing transport signal to key off;
  the only local-only channel is main's `ipcMain` handler, which does no
  auth and forwards everything. The R3 design (§7.1, OD-18) therefore
  builds the boundary from main-held stdio handles + a per-launch token
  + proxy method denial, and labels each piece proposed vs verified.
  (R4: the token is delivered via an inherited file-descriptor pipe,
  never via environment — §7.1, OD-21.)
- **Document contradictions found in R3 (all corrected in this revision).**
  (a) All five headers said "Current inspection HEAD `f9aa7d1`" and
  described committed R2 documents as uncommitted working-tree changes —
  stale; R2 is committed at `ef6ca6e` and pushed. (b) Blanket terminal
  refusal (doc B §8 rules 2–3) contradicted the compensation model (doc B
  I-6/I-12, §6; doc A §4.6; doc D §3 step 6) — resolved by the
  two-lifecycle model with the enumerated compensation exception set
  (doc B §8 rule 2a). (c) "Audit outside the transaction" (doc B §0, doc
  A §2.5/§2.6) vs "recovery audit rows inside the per-instance recovery
  transaction" (doc D §7, §3 steps 5/6/7) — resolved by the two-path
  distinction + OD-19 target (doc D §7, §A2.6). (d) "Local-process trust
  boundary" as an engine-side caller check (doc A §7, doc B §7, doc E
  OD-17) — no such check exists in code; resolved by OD-18 (§7.1).
  (e) Stale fencing comment in doc C §3.1 (O1) and false §6 sweep claims
  in doc E (O2) — corrected. (f) Doc D §9 row 18 said the cancel-orphan
  fix was "not specified, belongs to a later gate" while doc B I-7 and doc
  A §11 said it IS specified — resolved: the fix IS specified in this
  gate (doc D §9 row 18 rewritten). (g) Doc D §2 scope sentence excluded
  the `failed` instances the algorithm processes — corrected. (h) Doc B
  §1.1a / §6 `pending` rows described pre-I-11 running limbo as
  `pending` — corrected: limbo is not `pending`; recovery completes it
  INTO `pending`.

### 2.12 R4 correction record — re-inspection at `1598b64` (added in R4)

R4 re-inspected the tree at `1598b64` (HEAD, branch `main`, schema v24,
tree clean at R4 start). No engine code changed between `ef6ca6e` and
`1598b64` (only the R3 documentation commit), so all R0/R1/R2/R3
file:line evidence stands. R4 is a documentation correction only.
**Correction A — waiting compensation prohibited in v1 (OD-20, BLOCKING in R4 — APPROVED in R5,
§4.6, §11 item 19):** `wait.signal`, `wait.timer`, and `wait.window` are
refused in the compensation list at validation time (`VALIDATION_FAILED`
naming the step key; definition not saved); at dispatch a `Waiting`
return from a compensation step is a step failure
(`WAITING_COMPENSATION_UNSUPPORTED`), the step is recorded failed,
compensation continues, and the phase outcome follows the existing rule.
No compensation timer rows, no compensation signal consumption, and no
waiting compensation nodes exist. This replaces the R1/R3 wording that a
compensation step returning `Waiting` goes `waiting` with "the normal
wait mechanism applies" — withdrawn, because every wait consumer assumes
a non-terminal forward-waiting instance (workflow.rs:2314-2316,
:3060-3066, :3569-3577, :3843-3862).
**Correction B — maintenance token transport is an inherited
file-descriptor pipe (OD-21, BLOCKING in R4 — APPROVED in R5, §7.1, §11 item 20):** env-var
transport is REJECTED for the token. Main creates a pipe at engine spawn,
passes the read end as an extra stdio fd (fd 3), writes the 32-byte
CSPRNG token once, and closes its write end; the engine reads fd 3 at
startup, closes it, and holds the token in memory only. The token is
never in any process environment. The R3 claims that the token "never
leaves main's and the engine's memory" and that disk/log exfiltration is
"impossible by construction" are WITHDRAWN as stated for env transport
and replaced with the precise 8-actor threat model in §7.1 (passive
observation via `/proc/<pid>/environ`, `ps eww`, and child-process
inheritance is prevented; active same-account memory reads, privileged
administrators, and compromised same-user plugins are excluded; core
dumps and in-launch replay are stated residual risks).
**Correction C — compensation transition table made explicit (R4, §4.6):**
the wildcard `phase * → needs_intervention` is REMOVED; the enumerated
`→ needs_intervention` sources are `pending` and `running` only; the
linear `not_started → pending → running → …` shorthand is replaced with
the actual DAG; cancel-of-limbo is an ordinary forward cancel, not a
rule-2a transition; `not_started` is initial, not terminal.
**Metadata (R4):** R3 was committed as `1598b64` and pushed 2026-12-04;
the R4 revisions in this file are uncommitted working-tree changes; no
commit or push was made by R4. **Correction (R5):** R4 was committed as
`08435a3` and pushed 2026-12-04, so the R4 revisions are no longer
uncommitted working-tree changes; the R5 revisions in this file are
committed at `8542131` (committed and pushed 2026-12-04 — see
**Metadata (R6)** below).
R5 approves OD-20 and OD-21 (doc E); it does not approve the R4 revision
as a whole.
**Metadata (R6):** R6 re-inspected the tree at `e580460` (HEAD, branch
`main`, schema v24). Working tree at R6 start: 16 modified files + 1
untracked file — the consolidated Phase 2–7 correction work in progress
(15 Phase 2–7 / Gates 2–4 correction files +
`gate-1-state-machine.md`, modified by that correction pass; 1 untracked
file `phase-2-to-final-contract-matrix.md`); no Gate 1 document other
than `gate-1-state-machine.md` was modified at R6 start.
`git log e4f0f99..e580460` shows exactly seven commits (`f9aa7d1`,
`ef6ca6e`, `1598b64`, `08435a3`, `8542131`, `f15d1f9`, `e580460`), all
containing only documentation files — no engine code changed between
`e4f0f99` and `e580460`, so all R0/R1/R2/R3/R4/R5 file:line evidence
stands. **Correction (R6):** R5 was committed as `8542131` and pushed
2026-12-04, so the R5 revisions are no longer uncommitted working-tree
changes; the R5 revisions in this file are committed at `8542131`. R6
specifies the exact Windows maintenance-token transport contract (§7.1,
OD-21 — #28 Blocker 1) and corrects the R5 metadata (#28 Blocker 2).
R6 does not approve Gate 1: #28 remains open until the final Gate 1
review is completed and the project owner explicitly approves.

**Metadata (R7):** R7 re-inspected the tree at `3a504c0` (HEAD, branch
`main`, schema v24). Working tree at R7 start: clean (`git status
--short` empty, verified 2026-12-04). `git log e4f0f99..3a504c0` shows
exactly nine commits (`f9aa7d1`, `ef6ca6e`, `1598b64`, `08435a3`,
`8542131`, `f15d1f9`, `e580460`, `38b00d6`, `3a504c0`), all containing
only documentation files — no engine code changed between `e4f0f99`
and `3a504c0`, so all R0–R6 file:line evidence stands. **Correction
(R7):** R6 was committed as `3a504c0` and pushed 2026-12-04, so the R6
revisions are no longer uncommitted working-tree changes; the R6
revisions in this file are committed at `3a504c0`. R7 corrects the R6
Windows transport contract (§7.1: `CreatePipe` makes both handles
inheritable initially — main must clear `HANDLE_FLAG_INHERIT` on the
write handle with `SetHandleInformation`, abort on failure; the
token-read sequence is bounded to 5 s, `TOKEN_READ_TIMEOUT`; the
handle type is validated with `GetFileType`; the failure table is
completed) and records the new open decision OD-22 (unexpected
inherited handle: abort vs warn). R7 does not approve Gate 1: #28
remains open until the final Gate 1 review is completed and the
project owner explicitly approves; R7 makes no commit or push unless
separately authorized.

**Metadata (R8):** R8 re-inspected the tree at `54239a9` (HEAD, branch
`main`, schema v24). Working tree at R8 start: clean (`git status
--short` empty, verified 2026-12-05). `git log e4f0f99..54239a9` shows
exactly ten commits (`f9aa7d1`, `ef6ca6e`, `1598b64`, `08435a3`,
`8542131`, `f15d1f9`, `e580460`, `38b00d6`, `3a504c0`, `54239a9`), all containing
only documentation files — no engine code changed between `e4f0f99`
and `54239a9`, so all R0–R7 file:line evidence stands. **Correction
(R8):** R7 was committed as `54239a9` and pushed 2026-12-04, so the R7
revisions are no longer uncommitted working-tree changes; the R7
revisions in this file are committed at `54239a9`. R8 corrects the R7
Windows transport contract (§7.1: overlapped I/O withdrawn — the token
read is done on a dedicated reader thread with `WaitForSingleObject`
and the full cancellation contract [superseded in R10 by overlapped I/O, §7.1 steps 1/4]; the allowlist is completed to
`{ hStdInput, hStdOutput, hStdError, hRead }` with an exact per-handle
inheritance table; the 5 s bound covers the WHOLE handshake —
`HANDLE:` line + 32 bytes + EOF — one deadline, monotonic clock; the
bootstrap parser must not consume NDJSON bytes; OD-22 detection is
parent-side). R8 does not approve Gate 1: #28
remains open until the final Gate 1 review is completed and the
project owner explicitly approves; R8 was committed as `240a3bd` and pushed 2026-12-05 (the R8 work itself made no commit or push). Follow-up `b65e65d` (2026-12-05, ChatGPT R8 re-review): the header and this section now record R8 as committed (the 'R8 makes no commit or push' claim is corrected).

## 3. Architectural objectives — how this design meets them

| Objective (prompt §4) | Design answer (where specified) |
|---|---|
| Durable execution (§4.1) | Every execution transition is a durable row transition + outbox event in one SQLite tx (§5.3). Containers, loops, branches, waits, and compensation all have rows; nothing execution-critical lives only in memory or in a JSON blob. |
| Deterministic recovery (§4.2) | Explicit node statuses (§5.1, doc B) distinguish completed / not-started / started-unfinished / uncertain / retryable / needs-human. Recovery is a fixed algorithm (doc D), never "restart from step zero". |
| Explicit state transitions (§4.3) | One state machine per node kind with a transition table each (doc B). No status is inferred from a missing field. |
| Backward compatibility (§4.4) | Six versions kept separate and recorded per instance (§6, R1): definition `schemaVersion`, catalogue version, execution-state schema version (`execStateVersion`), interpreter version, engine build version, and database migration version. Legacy v0 state is recognized and lazily converted (§8). |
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
- **Compensation boundaries (R1 — deliberate change from current code):**
  compensation is a **separate execution phase**, not a container. In
  current code `fail_instance` (`workflow.rs:2234-2267`) runs compensation
  **first** and only then sets the instance status to `failed`
  (`:2253-2262`) — see §2.9. R1 reverses that order deliberately: the
  instance transitions to `failed` **FIRST** — one transaction setting
  `status = failed` + `compensation_phase = running` + the `failed`
  event — and compensation then executes as a **POST-TERMINAL phase** with
  durable node rows. Rationale: discoverability (recovery can find
  `failed` + `phase = running` directly, instead of hunting a
  `running` instance with an exhausted failed step and no rows) and the
  terminal status must be durable before post-failure work begins.
  **Event-order compatibility note:** consumers that treat `failed` as
  "everything is done" must now check `compensation_phase`;
  `compensation_completed` still follows compensation, and the phase
  outcome is recorded alongside the terminal status, never as a
  substitute for it. This corrects the R0 self-contradiction in which
  §4.6 said compensation "runs after the instance fails" while the
  verified code did the opposite.
- **Compensation phase values (R1, instance column `compensation_phase`):**
  `not_started` | `pending` | `running` | `completed` | `partial` |
  `failed` | `needs_intervention` | `abandoned`. `not_started` = not
  failed, or failed with an empty compensation list; `pending` = failure
  occurred but compensation has not begun (instance already `failed`;
  a pre-failure limbo instance is still `running` and is NOT `pending` —
  recovery completes it INTO `pending` in one tx, doc D §3 step 5);
  `running` = executing; `completed` = all steps completed; `partial` =
  ≥1 step failed/refused; `failed` = the phase itself could not run
  (definition unavailable); `needs_intervention` = recovery found an
  inconsistency it cannot resume automatically (e.g. missing definition
  version, corrupt node rows, or phase/node mismatch — a `state-check`
  compensation node is NOT a trigger: it is operator-resolved via
  `checkStep`, doc D §3 step 6); `abandoned` = the
  operator abandoned it via the new proposed RPC
  `workflow.abandon_compensation` (`workflow:manage`) or via cancel of a
  limbo instance (an ordinary forward cancel of a still-running instance —
  see the terminal-state exception below, R4). The phase lifecycle is a
  DAG, not a linear chain (full transition table in the terminal-state
  exception below; doc B §8): `not_started` → `running` or `failed`;
  `pending` → `running` / `needs_intervention` / `abandoned`; `running`
  → `completed` / `partial` / `failed` / `needs_intervention` /
  `abandoned`; `needs_intervention` → `running` / `abandoned`;
  `completed`, `partial`, `failed`, `abandoned` are terminal (immutable,
  no outgoing transitions); `not_started` is INITIAL, not terminal.
- **Compensation node rows (R1):** compensation steps are ordinary action
  nodes recorded with the same durable node rows as normal execution —
  fixing the current gap (§2.5) where compensation outcomes exist only in
  an event payload. Compensation step rows live under node path
  `compensation.<key>` in `workflow_exec_nodes` with the same columns as
  normal nodes, and the phase has its own position pointer
  (`compensation_position`), so a crash mid-compensation resumes from the
  first uncompleted compensation step. Each compensation node's outcome
  is `completed` / `failed` / `skipped` (with `pending` / `running` as
  the in-progress states) — there is NO `waiting` compensation node
  state (waiting compensation is prohibited in v1, see below; R4,
  OD-20). `molecule.workflow.step_compensated` is emitted per
  compensation step completion — activating the event type registered at
  `migrations.rs:2449` but never emitted today (§2.9).
- **Compensation ordering and waiting prohibition (R4 — OD-20,
  APPROVED in R5 — PROJECT OWNER DECISION; replaces the R1/R3 "waits" wording):** compensation executes
  in **compensation-list declaration order** (author-controlled; current
  behaviour kept — not reverse order). **Waiting compensation is
  PROHIBITED in v1.** (1) Validation-time refusal: `validate_steps`
  refuses `wait.signal`, `wait.timer`, and `wait.window` in the
  compensation list at validation time with `VALIDATION_FAILED` naming
  the step key; the definition is not saved. (2) Defence in depth at
  dispatch: `run_compensation` treats a `Waiting` return from a
  compensation step as a step failure with error code
  `WAITING_COMPENSATION_UNSUPPORTED` (covers grandfathered/legacy
  definitions); the step is recorded `failed` in `failedSteps`,
  compensation continues with the remaining steps, and the phase
  outcome follows the existing rule (no failed steps → `completed`;
  otherwise `partial`). (3) No compensation timer rows, no compensation
  signal consumption, and no waiting compensation nodes exist.
  Compensation node states are `pending` / `running` / `completed` /
  `failed` / `skipped`. (4) `human.task` already fails
  (`UNSUPPORTED_CAPABILITY` → `partial`); `wait_approval` does not exist
  in the engine. (5) A compensation timer/signal must never resume
  forward execution: with prohibition there is no wake-up path to get
  wrong; `processTimers` / `signal_instance` terminal behaviour is
  unchanged. (6) Recovery: nothing to resume for a refused wait; a crash
  during compensation → recovery discovers the phase `pending` /
  `running` and resumes via `resume_compensation`; no waiting node
  exists. The R1/R3 wording that a compensation step returning `Waiting`
  goes `waiting` with "the normal wait mechanism applies" is WITHDRAWN:
  every wait consumer assumes a non-terminal forward-waiting instance —
  `advance_instance` early-returns on terminal (workflow.rs:2314-2316),
  `processTimers` silently marks timers fired and skips terminal
  instances (:3060-3066), `signal_instance` refuses terminal instances
  (:3569-3577), `checkStep` refuses terminal instances and resolves
  only state-check nodes (:3843-3862) — so supporting waiting
  compensation would require carving a compensation exception through
  all four guards plus a failed-instance wait/resume loop with no
  analogue in code. A corrupt / unparseable definition at fail time
  yields phase `failed` with `DEFINITION_UNAVAILABLE` — never a silent
  empty compensation (current `unwrap_or_default()` behaviour,
  `workflow.rs:2247`, is withdrawn). A compensation step that refuses
  (e.g. `human.task`) ends the phase as `partial` — recorded, never
  silent (existing behaviour, now durable).
- **Operator resolution (R1):** `describe` shows the phase + position +
  per-step rows; `checkStep` resolves `state-check` compensation nodes;
  `workflow.resume_compensation` (proposed, `workflow:manage`) resumes an
  interrupted compensation from `compensation_position`; `cancel` remains
  the escape hatch for a pre-failure limbo instance (instance still
  `running`) and sets the phase to `abandoned`.
- **Terminal-state exception (R4 — two lifecycles, doc B §8 rules 2/2a/3;
  transition table made explicit in R4, wildcard removed):**
  the forward lifecycle and the compensation lifecycle are SEPARATE. The
  instance status stays `failed` while compensation runs; compensation has
  its own independent status (`compensation_phase` +
  `compensation_position`) and its own node rows under
  `compensation.<key>`, separate from ordinary execution nodes. The
  permitted transitions on a terminal forward instance are EXACTLY the
  enumerated set below (doc B §8 rule 2a) — there is no wildcard, and no
  other transition is permitted. `checkStep` on a `state-check`
  compensation node (`workflow:manage`) is permitted alongside the table.

| From | To | Invoked by |
|---|---|---|
| `not_started` | `running` | Instance fails, non-empty compensation list; engine fail path; one tx `status=failed` + `phase=running` |
| `not_started` | `failed` | Corrupt/unparseable definition at fail time, `DEFINITION_UNAVAILABLE`; engine |
| `pending` | `running` | `workflow.resume_compensation`, `workflow:manage` |
| `pending` | `needs_intervention` | Recovery finds an unresumable structural inconsistency; recovery via the `workflow.recover` path, `workflow:recover` |
| `pending` | `abandoned` | `workflow.abandon_compensation`, `workflow:manage` |
| `running` | `completed` / `partial` / `failed` | Compensation list completes; engine during `resume_compensation`; outcome rule as R3 (no failed steps → `completed`; otherwise `partial`; phase itself unrunnable → `failed`) |
| `running` | `needs_intervention` | Recovery finds an unresumable structural inconsistency; recovery via the `workflow.recover` path, `workflow:recover` |
| `running` | `abandoned` | `workflow.abandon_compensation`, `workflow:manage` |
| `needs_intervention` | `running` | `workflow.resume_compensation` after the operator resolves the blocker, `workflow:manage` |
| `needs_intervention` | `abandoned` | `workflow.abandon_compensation`, `workflow:manage` |
| (limbo) running instance + no phase | `failed` + `pending` | `recover_instances` completes interrupted failure handling, one tx; recovery |
| (limbo) running instance | `cancelled` + phase `abandoned` | `workflow.cancel` of a limbo instance, `workflow:manage` — an ordinary FORWARD cancel, not a rule-2a transition (a limbo instance is running/non-terminal) |

  Compensation node transitions are `pending → running → completed /
  failed / skipped` (NO `waiting`). `Failed → running` is REJECTED (no
  operator retry policy defined in v1; record as a possible future
  decision). The `needs_intervention → needs_intervention` self-loop is
  prohibited; repeated recovery on an already-`needs_intervention`
  phase is an idempotent no-op (no write, no new audit row). Terminal
  compensation phases — `completed`, `partial`, `failed`, `abandoned` —
  are immutable, with no outgoing transitions. `not_started` is INITIAL,
  not terminal, and must never be listed as "already terminal". A
  repeated terminal transition (e.g. abandon on `abandoned`) is an
  idempotent no-op success: no write, no new audit row, returns current
  state. Concurrent terminal transitions are serialized by the
  single-threaded engine + one tx. The principal for the
  `needs_intervention` write is recovery via the `workflow.recover`
  path (`workflow:recover`; `system:maintenance` tick or Admin
  on-demand). Remediation after a terminal outcome uses a separate
  remediation/follow-up record (a new workflow instance or an incident);
  never rewrite `compensation_phase`; never reopen
  completed/abandoned compensation; never restart forward execution as a
  workaround. Nothing else may write to a terminal instance: no
  forward node transition, no `advance`, no timer firing, no signal
  consumption. The final instance result is displayed as `status='failed'`
  with `compensation_phase` and per-step rows: `failed` + `completed` =
  failure fully compensated; `failed` + `partial` = partially compensated;
  `failed` + `abandoned` = compensation abandoned by operator decision.
  Audit and events represent the two lifecycles separately
  (`workflow.instance.failed` for the forward failure;
  `workflow.compensation.*` and `molecule.workflow.step_compensated` for
  compensation progress); no audit row or event ever implies the forward
  workflow reopened.
- **Compensation cannot be assumed to reverse an external side effect:**
  a compensation step is an action that *requests* a compensating change
  (e.g. restore a backup, send a notification); whether the external
  system applied it is subject to the same uncertainty as any action
  (§7, Gate 2). The instance's terminal status after compensation is
  `failed` regardless of compensation outcome.

## 5. Execution-state schema (summary — full schema in doc C)

### 5.1 Recommended storage: hybrid — normalized rows authoritative, versioned JSON snapshot derived

**Authoritative persistent state** (new tables, migration in Phase 2 —
*not* authorized by this gate; the migration number is rechecked at
implementation start per OD-8, v23 is reserved for issue #9):

- `workflow_instances` (existing, extended — R1): adds `exec_state_version`
  (INTEGER, 0 = legacy flat state, 1 = Gate 1 model),
  `interpreter_version` (TEXT, `<major>.<minor>`, e.g. `1.0` for the
  Phase 2 interpreter — §6; this **replaces** the R0 proposal of an
  `engine_version` INTEGER, which is withdrawn) and `engine_build`
  (TEXT, free-form, e.g. `0.1.0+1598b64`, diagnostics only — §6),
  `owner_token` (TEXT, the owning engine's UUID) + `owner_generation`
  (INTEGER NOT NULL DEFAULT 0) + `instance_lease_expires_at` (TEXT,
  instance-level lease, §7), `executed_steps` (counter for the 5,000
  cap), `compensation_phase` (TEXT, the eight R1 values §4.6) +
  `compensation_position` (INTEGER), `snapshot_hash` (TEXT, SHA-256 of
  the canonical snapshot JSON, updated in the same tx as the snapshot
  write; NULL for v0 rows — §5.2) and `variables_version` (INTEGER NOT
  NULL DEFAULT 0, counter incremented per `set_variable`, mirrored in
  the snapshot — §5.2). Existing columns unchanged.
- `workflow_exec_nodes` (new): one row per runtime node — instance, node
  path, kind (`action` / `condition` / `loop` / `parallel` / `set_variable` /
  `wait`), status, attempt, max_attempts, next_attempt_at, idempotency key
  (per-attempt, existing scheme), lock owner + lease expiry, input ref,
  output ref (detail string, scanned — §9), error code, iteration index,
  branch decision (FK to branch-decision record, null for non-conditions),
  parent path (denormalised for indexed queries), `state_version` per row.
  `locked_by` carries the **owner token** (R1, §7 — not the static
  `"system:workflow"` of today), and each node row carries a new
  `fence_generation` (INTEGER NOT NULL DEFAULT 0, the instance generation
  under which the node was locked — §7). Compensation steps live here too,
  under node path `compensation.<key>` (§4.6).
  `UNIQUE (instance_id, node_path)` — the schema-level duplicate guard §4.2
  calls for. This table **absorbs and extends** `workflow_steps`: the
  existing `workflow_steps` rows remain readable for history, and Phase 2
  migrates their content into `workflow_exec_nodes` lazily (§8) rather than
  rewriting history. (Whether to extend `workflow_steps` in place or create
  the new table is open decision OD-4 in doc E; the recommendation is a new
  table, because `workflow_steps` has no container/iteration/branch columns
  and its `step_key` uniqueness assumption does not hold for iteration
  scopes.)
- `workflow_instance_inputs` (new, R1 — immutable, one row per instance):
  `instance_id TEXT PRIMARY KEY`, `input_json TEXT NOT NULL`,
  `trigger_event_id TEXT NOT NULL`, `trigger_envelope_json TEXT` (NULL on
  overflow), `trigger_envelope_hash TEXT NOT NULL` (SHA-256 of the
  canonical envelope, always set), `trigger_envelope_ref TEXT`
  (archive hash — `workflow_trigger_archive.envelope_hash`, only on
  overflow; R2 replaces the R1 `itsm_outbox` row id, doc C §3.5),
  `definition_id TEXT NOT NULL`,
  `definition_version INTEGER NOT NULL`, `catalogue_version INTEGER NOT NULL`,
  `started_by TEXT NOT NULL`, `authorized_by TEXT`,
  `delegation_json TEXT` (NULL when none), `chain_depth INTEGER NOT NULL
  DEFAULT 0`, `created_at TEXT NOT NULL`. This is the single durable home
  for the original input, trigger envelope, and delegation that today live
  only inside `state_json` (or nowhere — §2.9). It is written once at
  instance start and never updated. **R2:** oversized trigger envelopes
  live in the new `workflow_trigger_archive` table (content-addressed by
  hash, written in the same tx as instance creation), so no instance input
  depends on outbox retention; terminal instances retain their original
  envelope for the life of the instance row (doc C §3.5 retention contract).
- `workflow_variables` (new, R1 — versioned bindings): `instance_id TEXT
  NOT NULL`, `name TEXT NOT NULL`, `value_json TEXT NOT NULL`,
  `value_hash TEXT NOT NULL`, `set_by_node_path TEXT NOT NULL`,
  `checkpoint_seq INTEGER NOT NULL`, `updated_at TEXT NOT NULL`,
  `PRIMARY KEY (instance_id, name)`. Variable values live here, never in
  the snapshot (§5.2); the snapshot carries only the counter and count.
- `workflow_branch_decisions` (new): one row per condition evaluation —
  instance, node path, condition expression (as authored), selected branch,
  referenced paths, input hash (SHA-256), evaluated-at timestamp.
- `workflow_loop_items` (new, or columns on the loop node row — see doc C):
  the materialised item-key list per loop node, one row per item key with
  its iteration index and status, so a 1,000-item loop does not inflate a
  single row.

**Derived state (R1):** `state_json` gains `execStateVersion: 1` and becomes
a **PURELY DERIVED snapshot** — it contains only refs, hashes, counters,
and position (§5.2), and **no values**: no input object, no trigger
envelope, no delegation object, no variable values. It is rewritten from
the rows inside the same tx as each checkpoint, and is *never* read as the
authority during recovery: if the snapshot disagrees with the rows, the rows
win and the snapshot is rebuilt. If the snapshot JSON is corrupt, recovery
rebuilds it from rows and continues — and `snapshot_hash` (SHA-256 of the
canonical snapshot JSON, §5.1) gives cheap corruption detection: a hash
mismatch on read is a rebuild trigger, not a data-loss event. This keeps the
existing `instance_json().state` API shape working while removing the blob as a
single point of failure. (R0 described the snapshot as carrying the input,
trigger event, and delegation inline; R1 moves those payloads to
`workflow_instance_inputs` and the snapshot to refs/hashes only.)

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

### 5.2 What the snapshot contains (v1 shape — R1, derived-only)

`state_json` v1 (full JSON in doc C §2) is **purely derived**: it contains
only `execStateVersion: 1`, `format: "molecule-flow/1"`,
`definitionId`, `definitionVersion`, `catalogueVersion`,
`interpreterVersion`, `engineBuild` (diagnostic only), `inputRef: {hash}`,
`triggerRef: {eventId, hash, ref}`, `delegationRef: {hash or null}`,
`variablesVersion` (counter) + `variableCount`, `uncertainNodes: []`
(replaces `uncertainSteps`, which becomes a legacy alias),
`currentPosition: {"nodePath": …, "kind": …}`,
`checkpoint: {"seq": n, "at": "…", "reason": "step_completed"}`,
`executedSteps: n`, `compensation: {"phase": …, "position": n}`,
`chainDepth`. **NO values**: no input object, no trigger envelope, no
delegation object, no variable values — those live in
`workflow_instance_inputs` / `workflow_variables` (§5.1) and are
referenced here by hash / ref / counter only. The snapshot is rebuildable
from the rows at any time, and `snapshot_hash` (§5.1) detects corruption
cheaply.
`stepResults` is **removed** (it was never written; doc C records the
removal as a breaking-but-safe change to a field no reader used).
`chainDepth` is kept (existing semantics).

**Size bound (R1, corrected):** the snapshot total is **128 KiB by
assertion** — exceeding it is a bug signal, since no payloads are stored
in the snapshot; on breach the writer audits and refuses the write, never
truncates. (R0 bounded the snapshot only loosely via "a position summary,
not iteration outputs".) Input / trigger / delegation sizes are bounded
separately, at their own enforcement points (§8.1).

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

**Audit placement (R3 — OD-19):** the outbox event is committed in the
same tx as the state transition (verified, §2.5). The audit row is the
TARGET, not the current behaviour: today `Engine::audit` writes outside
the tx as a best-effort post-commit write (177 call sites, result
discarded — §2.5/§2.11), so a state transition can commit while its audit
row is dropped, and a crash between the two leaves state+event durable
with no audit row and no reconstruction. The target is that every
workflow audit row is written inside the same tx as its state transition
(the `audit_row` pattern already proven in `restart_recovery` and the
relay), so a failed audit rolls the transition back and fails the
operation visibly and retryably. Doc D §7 carries the single durability
contract, the per-class fail-closed policy, and the failure matrix; the
current 23 post-commit workflow.rs audit sites are a documented gap to be
closed by OD-19 in Phase 2, not a behaviour to preserve.

**Crash cases:**

| Crash point | Durable state afterwards | Recovery |
|---|---|---|
| Before lock tx commits | No step row (or `pending` row); nothing ran | Next advance re-selects the node |
| After lock, before/during action | Step row `running`, lease live then stale | `state-check` → human `checkStep` (Gate 2 reconciliation where verifiable) |
| After action completed, before outcome tx | Same as above — the external effect may have landed | Same as above; this is the irreducible uncertainty window (§7) |
| After outcome tx commits | Step `completed`, parent advanced, event in outbox | Next advance continues from the persisted position |
| Mid-compensation | Compensation position points at the first uncompleted compensation step; instance already `failed` with `compensation_phase = running` (R1, §4.6) | Compensation resumes there via `workflow.resume_compensation` (§4.6) |
| During maintenance recovery | Recovery txs are atomic per instance (SAVEPOINT pattern, existing `restart_recovery`); a crash mid-recovery re-runs recovery idempotently | Maintenance recovery is idempotent by construction (doc D §3); the next 60 s tick (or next startup) re-runs it — failure is logged + audited, never aborts the engine (R1, §7) |
| During recovery itself | Recovery txs are atomic per instance (SAVEPOINT pattern, existing `restart_recovery`); a crash mid-recovery re-runs recovery idempotently | Recovery is idempotent by construction (doc D §3) |

**Duplicate invocations:** serialized RPC gives a single writer in-process.
Defence in depth: `UNIQUE (instance_id, node_path)` on the node table makes
a double-insert fail; the lock tx claims a node with the **conditional
fencing write** of §7 (R1, fence CORRECTED in R2 — doc D §6.3) —
`UPDATE workflow_exec_nodes SET status='running', locked_by=:mine,
lease_expires_at=:now+300, fence_generation=(SELECT owner_generation FROM
workflow_instances WHERE id=:instance_id) WHERE id=:node AND
status IN ('pending','failed') AND (locked_by IS NULL OR
lease_expires_at < :now) AND (SELECT owner_token FROM workflow_instances
WHERE id=:instance_id) = :mine` — so a second advance racing the first cannot
claim the same node, and every outcome write is likewise conditional on
`locked_by = :mine AND fence_generation = (SELECT owner_generation FROM
workflow_instances WHERE id = :instance_id)`: 0 rows means ownership
was lost and the write is rejected as `STALE_FENCE_REJECTED` — never
retried, never re-executed (§7). This replaces the R0 unconditional
lock overwrite (`workflow.rs:2403-2420`, §2.9).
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

## 6. Versioning — six versions, never conflated (R1)

The R0 `engine_version INTEGER DEFAULT 24` proposal is **WITHDRAWN**.
A build number is not a migration number and not an interpreter version.
Six separate versions replace it:

| Version | Where | Values | Who bumps it |
|---|---|---|---|
| (1) Definition schema version | `workflow_definitions.schema_version` + `definition_json.schemaVersion` | 0 legacy, 1 canonical `molecule-flow/1` (Phase 1) | Definition authoring (Phase 1) — controls definition JSON deserialization / validation |
| (2) Catalogue version | `workflow_catalogue.version`, `definition.catalogueVersion` | 1 (Phase 1) | Catalogue seeding (future migration) — controls which action / operator set a definition was validated against |
| (3) Execution-state schema version | `workflow_instances.exec_state_version` + `state_json.execStateVersion` | 0 legacy flat state, 1 Gate 1 model | The Phase 2 migration (lazy conversion, §8) — controls instance / node-row deserialization + recovery compatibility |
| (4) Database migration / schema version | `schema_migrations`, latest 24 | INTEGER, latest 24 | Migrations only — controls database upgrade **ONLY**, never an interpreter version |
| (5) Interpreter / runtime compatibility version | `workflow_instances.interpreter_version` (new TEXT column, format `<major>.<minor>`, e.g. `1.0` for the Phase 2 interpreter) | Text `<major>.<minor>` | Engine records it at instance start; resume refuses a state written by a **newer interpreter major** with `UNSUPPORTED_STATE_VERSION`; older states go through lazy conversion / compat paths (§8) — controls execution compatibility |
| (6) Engine build version | `workflow_instances.engine_build` (new TEXT column, free-form, e.g. `0.1.0+1598b64`) | Free-form build string | Diagnostics **ONLY** — controls NOTHING, never a compatibility input |

A seventh identifier, the **node-row `state_version`**, versions the per-row
shape (1 in v1) so a future row-shape change can be detected per row without
a whole-table migration; it is a row-shape version *within* the
execution-state schema, not a seventh version in the list above.
Definition, catalogue, execution-state, database, interpreter, and build
versions are independent: a v0 definition can run under the v1 interpreter
(legacy execution path, §8), and a v1 definition can never run under a
pre-Phase-2 interpreter (its control nodes would fail validation — they
already do today, §2.7).

## 7. Concurrency and ownership (R1 — fencing)

Approved model: Rust is authoritative; the engine has one SQLite
connection and no background thread; there is no second writer in-process.
Ownership therefore protects against **restarts, stale processes, and future
multi-process/web deployments** — not against in-process races, which do not
exist. In-process serialization remains the engine's single-threaded stdio
loop (`rust/src/main.rs:160-207`, §2.9) — the **only** serialization that
exists today. The approved record's "Electron main owns lifecycle
coordination with serialized RPC" is **not yet implemented**: Electron main
today owns spawn / health / restart only (§2.9). R1 specifies the
coordination that must be built; it does not claim it exists.

**Recovery invocation (R1 decision 1): one algorithm, `recover_instances`,
three invocation paths.** (a) **Startup recovery** inside `Engine::open`
(existing semantics: quarantine + classify only, never advance; failure
aborts startup). (b) **MAINTENANCE recovery** — new explicit Electron-main
lifecycle coordinator tick every **60 s** while the app is open and the
engine is healthy, with an in-flight guard (skip if the previous tick has
not returned), stopped on before-quit, calling a NEW proposed RPC
`workflow.recover` (requires the new narrow permission `workflow:recover`,
Admin role only — OD-17, R2) that runs the same algorithm; it
never advances, never fires timers, never dispatches the outbox; failure
is logged + audited and retried next tick, never aborts the engine.
**Authorization (R3 — OD-17 + OD-18, full design in §7.1 below):** the
tick path is a dedicated system capability — actor `system:maintenance`,
holding exactly the new narrow permission `workflow:recover` (Admin role
only) and nothing else. The R2 phrase "local-process trust boundary" is
corrected in R3: **no engine-side caller check exists** (verified:
`main.rs` performs no authentication; dispatch receives no caller
identity — §2.11), so the boundary is enforced by (a) Electron main as
sole holder of the engine's stdio handles, (b) a per-launch maintenance
token (OD-18; R4: delivered via an inherited pipe — POSIX fd 3,
Windows inherited handle — never via environment; §7.1, OD-21) that the engine verifies in memory
and that the renderer/preload/HTTP paths never receive, and (c) the HTTP proxy
refusing `workflow.recover` by method name. The on-demand path is
user-authorized (logged-in Admin session; audit actor is the Admin's user
id). Electron main has no session of its own and cannot borrow an Admin's
session (verified: `engine.rs:775`, `bridge.ts:660, 667`);
`system:workflow` does NOT hold `workflow:manage` and cannot be assumed
to. A marker supplied by a caller is not proof the caller is trusted —
see §7.1 for the caller matrix, the token mechanism, the HTTP denial
contract, and the threat scenarios.
(c) **On-demand** `workflow.recover` RPC. The tick closes the exact gap
§2.9 identifies: a lease still live at startup (crash shortly after lock)
expires later while the app is open, with no pass to notice it. While the
app is closed nothing runs; startup recovery catches it at next start.
Repeated restarts are safe (idempotent). Same algorithm, different failure
handling. **Phase split (R2 — OD-16):** the 60 s maintenance tick +
`workflow.recover` are **Phase 2 work** — scheduled *maintenance*, not
scheduled *execution* (classify/quarantine only, never advance/fire
timers/dispatch the outbox). The **full 14-point lifecycle coordinator**
(approved record §3.2) and scheduled *execution* (timers, schedules,
outbox dispatch) are **Phase 6**. R1's sentence "the maintenance invoker
remains a Phase 6 concern" conflated the two: what is Phase 6 is the
execution invoker + the full coordinator, not the maintenance tick. The
recovery guarantee exists from Phase 2 (startup recovery + 60 s tick +
on-demand); Phase 6 adds execution, not recovery.

### 7.1 Maintenance authorization and the Electron-to-Rust trust boundary (R4 — OD-18/OD-21; transport corrected in R4)

**What exists today (verified at `ef6ca6e`, §2.11).** There is NO
maintenance authorization model in the code today: no `workflow:recover`
permission, no `workflow.recover` RPC, no `system:maintenance` actor.
`main.rs` performs no authentication — any process able to write to the
engine's stdin can submit any method. Authorization is per-method inside
dispatch/callee; there is no central auth gate and no caller-type
distinction (dispatch receives only engine/method/params). Electron main
registers exactly ONE IPC handler (`molecule:invoke`, main.ts:42-46) and
performs NO session/permission check of its own (`handleMethod`,
bridge.ts:697-813, forwards verbatim by default). Preload is a fixed
literal allow-list (preload.ts:1123, `window.molecule`); 415 distinct
method strings in the `MoleculeMethod` union (ipc.ts:621-1080); NO
generic/escape-hatch invoke method — a renderer can call any allow-listed
method with arbitrary params (including any `sessionId`), but cannot call
outside the allow-list or reach stdio directly. The HTTP proxy
(scripts/web-server.mjs) has no auth of its own, no allow-list/deny-list,
no header inspection; POST /api/rpc forwards any method verbatim (body
> 10 MiB → 413); the engine validates `sessionId` against its sessions
table and trusts NO caller-supplied actor/principal field
(`audit.list`'s `actor` param is a filter only, handlers.rs:3049, after
an `audit:read` check). `app.restartEngine` is handled entirely in main
(bridge.ts:599-614) with NO authorization — reachable by any renderer via
preload; the engine has NO such method, so over HTTP it fails `-32601
Method not found`. **Consequence: a marker supplied by a caller is not
proof the caller is trusted, and "Electron main" has no authority merely
by being Electron main — there is no existing transport signal the engine
can key a trust decision off.** The R2 phrase "local-process trust
boundary" named a boundary the code does not implement; R3 replaces it
with an explicit mechanism below. Everything in this subsection is
PROPOSED (Phase 2 implementation work), except the "verified today" facts
above.

**Caller identification — who may invoke maintenance, and who may not.**

| Caller | Permitted? | How it reaches Rust | Why |
|---|---|---|---|
| Electron main, 60 s tick | YES (proposed) | Main's own code path calling `workflow.recover` over the stdio channel it owns, carrying the per-launch maintenance token (OD-18) | Sole holder of the engine's stdio handles; the only component that can present the token |
| Rust engine, startup recovery | YES (existing) | In-process `restart_recovery` inside `Engine::open` — no RPC, no actor, no session | Existing behaviour (workflow.rs:2621); attributed to `system:workflow` |
| Electron main, on-demand (operator clicks "recover now") | YES (proposed) | `workflow.recover` over stdio with the operator's logged-in Admin `sessionId` | User-authorized; audit actor is the Admin's user id |
| Renderer (any page, including a compromised/XSS'd page) | NO | Renderer → preload `window.molecule` → `molecule:invoke` IPC → main → engine | Renderer can call any of the 415 allow-listed methods with arbitrary params, but `workflow.recover` MUST NOT be in the preload allow-list, and main's IPC handler MUST deny it (defence in depth) |
| Preload | NO | Preload exposes only the fixed allow-list; it holds no token and no session of its own | Preload cannot forge a token it never receives; a forged `actor`/`principal` field in params is ignored by the engine (it trusts no caller-supplied actor field) |
| HTTP proxy / HTTP client (browser, curl, any local process) | NO | POST /api/rpc → engine stdio | Proxy MUST refuse maintenance methods by method name (deny-list); the engine additionally refuses `workflow.recover` without a valid maintenance token or Admin session |
| External process writing to the engine's stdio directly | NO | Direct stdio write | Without the per-launch token (held in main's and the engine's memory only — never in any process environment) it cannot present valid maintenance credentials; it can still call no-auth methods (app.ping etc.) — pre-existing, unchanged by this design |
| Maintenance principal (`system:maintenance`) for ordinary admin operations | NO | — | `system:maintenance` holds exactly `workflow:recover` and nothing else; it cannot call `workflow.advance`, `users.*`, `audit.*`, or any other method |

**The maintenance token mechanism (OD-18; transport corrected in R4 —
OD-21, APPROVED in R5).** At engine spawn, Electron main generates a random
32-byte token (CSPRNG) and delivers it to the child engine process
through an **inherited file descriptor / pipe — never via environment,
never via a file, never via IPC, never to the renderer**. Mechanism:
main creates a pipe at engine spawn, passes the read end as an extra
stdio fd (fd 3), writes the token once, and closes its write end; the
engine reads fd 3 at startup, closes it, and holds the token in memory
only — never persisted to SQLite, never written to a log, never returned
in any RPC response, never included in an audit row or event payload.
Main sets CLOEXEC / closes fds so relay children do not inherit the
token fd; the engine must close fd 3 before spawning relay workers.
The token must NEVER be in any process environment. Env-var transport
is REJECTED for the token. Main presents the token on every tick
invocation of `workflow.recover` (as a dedicated request field, e.g.
`maintenanceToken`, distinct from `sessionId`). The engine verifies it
with a constant-time comparison against the in-memory token, in the
`workflow.recover` handler, BEFORE any permission check: a missing or
wrong token → refused with `PERMISSION_DENIED` (or a dedicated
`MAINTENANCE_TOKEN_INVALID`), audited as a denied maintenance attempt,
no state change. The token is valid for exactly one engine lifetime: an
engine restart invalidates it (rotation = revocation); main generates a
fresh token per spawn. If main itself restarts while the engine keeps
running, main must re-spawn the engine (the token cannot be
re-established to a live engine — by design). The token is NOT a
session: it carries no user, no roles, no MFA state, and it authorizes
exactly one method (`workflow.recover`) with exactly one permission
(`workflow:recover`). **Implementation
requirements:** main's IPC handler MUST deny `workflow.recover` (and any
future maintenance method) even if a renderer somehow invokes it — the
handler checks the method name against a maintenance deny-list before
forwarding. The HTTP proxy MUST deny `workflow.recover` by method name
before forwarding (return 403, no engine call). Both denials are future
implementation work (today the proxy forwards everything and main
forwards everything); the acceptance tests in §11 prove them.

**Maintenance token transport contract (R5, Correction A; exact Windows contract specified in R6 — OD-21).**
The R4 "inherited fd/pipe" description is the POSIX form of the
contract; this subsection states the exact contract for both supported
platforms. The security model is unchanged from R4 (OD-21 approved):
one 32-byte CSPRNG token, one engine lifetime, memory only, never via
environment, never written to a file or SQLite, never exposed to the
renderer/preload/HTTP clients/relay workers/logs/audit records/events/
RPC responses, verified with a constant-time comparison, authorizing
only `workflow.recover` under `workflow:recover`, invalidated when the
engine process exits, regenerated for every new engine process. No new
authentication framework, cryptographic protocol, or security subsystem
is introduced. The R4 threat model and residual risks below are
retained unchanged. R6 withdraws the R5 deferral of the Windows
handle-identifier mechanism ("exact parameter spelling is a Phase 2
implementation detail"): the exact mechanism is specified below
(step 3 — the handle value as the first stdin line).

**POSIX transport contract — exact lifecycle.** "fd 3" below is the
POSIX form: stdin is 0, stdout is 1, stderr is 2, and the token pipe's
read end is passed explicitly as fd 3 by the spawn configuration — it
is a documented startup contract, not a number the engine guesses.

1. **Mint.** Electron main generates the token — 32 bytes from a
   CSPRNG — at engine spawn time, before spawning the engine. One
   token per spawn; a fresh spawn mints a fresh token.
2. **Create.** Main creates a dedicated anonymous pipe used for
   nothing but this token. Both ends are created close-on-exec
   (`O_CLOEXEC` where available, otherwise `FD_CLOEXEC` set
   immediately after creation), so no other spawn from main inherits
   either end by accident.
3. **Inherit.** The read end is inherited by the Rust engine as fd 3,
   arranged explicitly in the spawn configuration. No other descriptor
   is inherited for this purpose, and the write end is never inherited
   by the engine.
4. **Write once.** Main writes exactly 32 bytes, exactly once, to the
   write end. There is no second write and no second token for the
   same launch.
5. **Close the write end.** Main closes its write end immediately
   after the write, and closes its own copy of the read end
   immediately after spawn. Closing the write end is what lets the
   engine observe end-of-file after the 32 bytes.
6. **Read exactly 32 bytes.** At startup, before serving any RPC, the
   engine reads fd 3 in a loop until exactly 32 bytes have been
   accumulated. A short read is retried, not treated as the token; an
   interrupted read is retried. After the 32nd byte the engine
   performs a bounded read expecting end-of-file: any additional byte
   is a malformed / duplicate delivery, not a second token. The
   end-of-file verification read is bounded in time (R7: the entire
   read sequence must complete within 5 s, via a timed wait —
   `poll`/`select` on POSIX; on Windows R10 overlapped I/O on named
   pipes created `FILE_FLAG_OVERLAPPED` (§7.1 steps 1/4) —
   `CreatePipe` anonymous pipes cannot request overlapped operation,
   which is why R10 creates named pipes);
   expiry aborts startup fail-closed with `TOKEN_READ_TIMEOUT`.
7. **Close immediately after reading.** The engine closes fd 3
   immediately after the 32 bytes are read — before spawning any child
   process (including Python relay workers) and before serving RPCs.
8. **Memory only.** The token is retained in engine memory only. It is
   never written to a file or SQLite, never logged, never returned in
   any RPC response, never included in an audit row or event payload,
   and never copied into any child process's environment.
9. **No re-sharing to children.** The engine does not pass fd 3 — or
   the token — to Python relay workers or any other child process.
   Relay-worker spawns use close-on-exec / an explicit descriptor
   list, and fd 3 is already closed before any spawn, so there is
   nothing for a child to inherit.
10. **Fail closed.** Startup aborts — before any RPC is served and
    before maintenance authority is established — if fd 3 is missing
    (not inherited), malformed (extra bytes after the 32nd), truncated
    (end-of-file before 32 bytes), unreadable, or any read errors. The
    failure is reported to main without token material (exit status /
    stderr, no token bytes). There is no retry of delivery to the same
    engine process and no fallback transport: a fresh spawn mints a
    fresh token and repeats the lifecycle from step 1.

**Descriptor ownership and cleanup (POSIX).** Main owns the write end
and its own copy of the read end from creation until it closes them
(steps 2–5). The engine owns the inherited read end from spawn until
it closes it (steps 6–7). If the engine fails to start or exits
without reading, main still closes the write end (the 32 bytes fit the
pipe buffer, so the single write does not block on a non-reading
engine) and does not re-deliver; cleanup is closing both ends, never
reusing the pipe or the token for another spawn. **Inheritance is a
delivery mechanism, not a security proof:** a descriptor proves only
how it arrived, not that no other process holds a copy — the contract
therefore never assumes a descriptor remains protected merely because
it was originally inherited. The passive-observation protection comes
from the token never entering the environment, a file, a log, or a
child process — not from the descriptor being secret — and active
same-UID attack (ptrace, `/proc/<pid>/mem`, `/proc/<pid>/fd`) remains
excluded, per the threat model below.

**Windows transport contract.** A Windows `HANDLE` is not
automatically equivalent to a POSIX file descriptor: handle values are
process-local, inheritance is opt-in per handle, and the child must be
created with inheritance enabled — none of the POSIX fd numbering
(fd 3) applies on Windows. The Windows contract delivers the same
security guarantees through native Windows mechanisms:

1. **Create (REWRITTEN in R10 — overlapped named pipe).** Electron
   main (via the native helper) creates the token pipe with
   `CreateNamedPipeW`, NOT `CreatePipe`: `CreatePipe` creates an
   anonymous pipe and has no parameter to request
   `FILE_FLAG_OVERLAPPED`, so a `CreatePipe` handle cannot be used
   for the overlapped reads step 4 requires — this is the honest
   implication of the R10 design, and the R6–R9 `CreatePipe` creation
   wording is superseded for the token pipe. Exact creation:
   name `\\.\pipe\molecule-maintenance-<128-bit CSPRNG hex>` (fresh
   per launch, never reused, never passed to the child or logged);
   `dwOpenMode = PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED |
   FILE_FLAG_FIRST_PIPE_INSTANCE`; `dwPipeMode = PIPE_TYPE_BYTE |
   PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS`;
   `nMaxInstances = 1`; in-buffer 64 bytes, out-buffer 0; default
   timeout 0. `SECURITY_ATTRIBUTES`: `bInheritHandle = TRUE` (so
   `hRead`, the server end, can be inherited) with an explicit DACL
   granting access only to the current user's SID — not the default
   DACL. `FILE_FLAG_FIRST_PIPE_INSTANCE` plus the random name means a
   pre-created squatted pipe makes creation fail, and startup aborts
   before spawn. The stdin pipe is created the same way (its own
   random name, `PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED |
   FILE_FLAG_FIRST_PIPE_INSTANCE`, current-user DACL, inheritable
   server end = `hStdInput`), because the `HANDLE:` line read in
   step 4 is also overlapped; the engine's stdin NDJSON reader
   therefore uses overlapped reads for the life of the process (a
   synchronous `ReadFile` on an overlapped handle is not used).
   Stdout/stderr pipes remain ordinary anonymous pipes. After spawn
   (step 2), main opens BOTH client ends — stdin pipe first, then
   token pipe — with `CreateFileW(name,
   GENERIC_WRITE, 0, NULL /* not inheritable */, OPEN_EXISTING,
   FILE_ATTRIBUTE_NORMAL, NULL)`, and writes NOTHING (no `HANDLE:`
   line, no token) until both opens have succeeded; the client
   handles (`hWrite` for the token pipe, the stdin writer) are never
   inheritable and never listed. If a client open fails — including
   because another process connected first and the single instance
   is busy — main aborts startup and writes nothing: the token is
   never written to a pipe whose client end main did not itself
   open. Main does NOT call `ConnectNamedPipe`: after both client
   opens succeed it closes its own server-end copies (step 9; the
   engine's inherited copies keep both instances alive) and holds
   only the client ends; confirming the connections is the engine's job,
   on its inherited server ends, in the R12 sequence of step 4
   (stdin connection, then `HANDLE:` line, then token connection —
   the token handle's value is only known from that line, so both
   connections cannot be confirmed before the first read). A client that connects before the engine calls
   `ConnectNamedPipe` is the normal case here, not an error — see
   `ERROR_PIPE_CONNECTED` in step 4. [Superseded
   R6–R9: `CreatePipe` creation and `SetHandleInformation(hWrite,
   HANDLE_FLAG_INHERIT, 0)` flag-clearing — there is no inheritable
   write handle to clear in R10; the write end is opened
   non-inheritable after spawn.]
2. **Spawn with an explicit inherit list (CORRECTED in R8).** Main creates the engine
   process with `CreateProcess`, `bInheritHandles = TRUE`, and
   `EXTENDED_STARTUPINFO_PRESENT`, using a `STARTUPINFOEX` whose
   attribute list carries exactly one entry —
   `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` with the inherit list
   `{ hStdInput, hStdOutput, hStdError, hRead }` — built with
   `InitializeProcThreadAttributeList` /
   `UpdateProcThreadAttribute` and freed with
   `DeleteProcThreadAttributeList` after the spawn. The R7 list
   (`{ hRead }`) was incomplete: with a handle list present, the child
   inherits ONLY the listed handles, so a list naming only `hRead`
   would leave the engine without its standard handles. The stdio
   handles must be BOTH listed in `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`
   AND assigned via `STARTUPINFO` with `STARTF_USESTDHANDLES`; the
   list is the complete inheritance boundary — a handle not in the
   list is not inherited, however its flag is set. Each stdio handle
   needs `HANDLE_FLAG_INHERIT` set. The exact per-handle inheritance
   table for the Phase 2 spawn is:

   | Handle | Role | Inherited? | How |
   |---|---|---|---|
   | `hStdInput` | Engine's stdin (NDJSON JSON-RPC stream, `HANDLE:` line first) | YES | Listed in the handle list; assigned via `STARTUPINFO.hStdInput` with `STARTF_USESTDHANDLES`; `HANDLE_FLAG_INHERIT` set |
   | `hStdOutput` | Engine's stdout (NDJSON JSON-RPC responses) | YES | Listed; assigned via `STARTUPINFO.hStdOutput` with `STARTF_USESTDHANDLES`; `HANDLE_FLAG_INHERIT` set. This handle IS the write end of the parent-owned stdout pipe — it must be inherited, not cleared (see the precision note below) |
   | `hStdError` | Engine's stderr (diagnostics) | YES | Listed; assigned via `STARTUPINFO.hStdError` with `STARTF_USESTDHANDLES`; `HANDLE_FLAG_INHERIT` set. Same write-end precision as `hStdOutput` |
   | `hRead` | Token-pipe server/read end (32-byte maintenance token) | YES | Listed; inheritable `SECURITY_ATTRIBUTES` at `CreateNamedPipeW` (step 1, R10); not a stdio handle, so no `STARTUPINFO` assignment |
   | `hWrite` | Token-pipe client/write end (parent's write end) | NO — never listed, opened non-inheritable after spawn (step 1, R10) | Parent retains it only until the single write, then closes it (step 9) |

   Precision (R8, updated R10): the token pipe's write end (`hWrite`)
   is opened non-inheritable after spawn, because the engine must
   never hold it. The child's
   stdout and stderr handles ARE the write ends of the parent-owned
   stdout/stderr pipes, and they MUST be inherited — clearing them
   would leave the engine with no stdout/stderr. The rule is per
   handle by role (table above), not per pipe end.

   Parent-side verification (R8 — OD-22 detection, parent side): before
   calling `CreateProcess`, main constructs the exact allowlist above
   and verifies it contains exactly the four approved handles
   (`hStdInput`, `hStdOutput`, `hStdError`, `hRead`) and no other
   handle; it assigns the three stdio handles via `STARTUPINFO` with
   `STARTF_USESTDHANDLES`; and it aborts process creation on any
   violation (missing handle, extra handle, stdio not assigned). The
   child additionally validates the named token handle (step 4 —
   `GetFileType` must return `FILE_TYPE_PIPE`). `GetProcessHandleCount`
   may be logged as a diagnostic, but it is not proof of handle
   identity or inheritance correctness — it counts handles, it does
   not name them. Only `hRead` is inherited for the token purpose; no
   other inheritable handle in main is passed to the child. This
   restricted inheritance is the critical security step: by default
   every `bInheritHandle = TRUE` handle would be inherited by every
   child, which is not what this contract wants.

   **Two controls, not one (R7).** (a) A handle's *inheritable flag*
   (`HANDLE_FLAG_INHERIT`, set via `SECURITY_ATTRIBUTES` at creation
   or cleared per handle by `SetHandleInformation`) decides whether
   the handle *may* be
   inherited at all. (b) The *explicit handle allowlist*
   (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST` in step 2) decides which of
   the inheritable handles this child *actually receives*. Both
   controls must be correct: opening the write end non-inheritable
   (step 1, R10) ensures it cannot be inherited by any child even if
   the allowlist
   were misbuilt, and the allowlist ensures the engine receives
   exactly the intended read handle even though other handles in main
   may also be inheritable. Neither control alone is sufficient — a
   correct allowlist does not excuse leaving the write handle
   inheritable, and clearing the flag does not excuse an allowlist
   that names unrelated handles.
3. **Pass the handle identifier on stdin (R6 — the R5 deferral is
   withdrawn).** Main writes the handle value as a decimal integer on
   the child's stdin as the very first line, `HANDLE:<value>\n`,
   before the JSON-RPC stream begins; lines 2+ are the NDJSON
   JSON-RPC stream. The handle value is NOT secret: a `HANDLE` is a
   pointer-sized integer, and it is useless to another process without
   `DuplicateHandle` access to the engine process; the 32-byte token
   read from the pipe is the secret. The value is not passed in the
   environment or on the command line (both are visible to any process
   via Task Manager / process inspection), and not on a second pipe
   (a second inheritance mechanism for a non-secret value buys no
   security). The exact spelling of the startup parameter is therefore
   FIXED by this contract — it is not a Phase 2 implementation detail.
   Main must not write any JSON-RPC until the `HANDLE:` line is written.
   The `HANDLE:` line read is inside the single 5 s whole-handshake
   deadline (R8, step 4): the deadline covers the stdin connection
   confirmation, the `HANDLE:` line, the token connection
   confirmation, the 32-byte token read, and the EOF check together
   — one deadline from the start of the handshake, measured on a
   monotonic clock, never reset per stage. Ordering (R12): the
   engine confirms the stdin connection first (its standard-input
   handle is already known), then reads this line, and only then
   can it confirm the token-pipe connection, because this line is
   what identifies `hRead`.
4. **Read exactly 32 bytes — overlapped-I/O design (REWRITTEN in
   R10).** At startup, before serving any RPC, the engine performs
   the whole handshake under ONE 5 s deadline, monotonic clock, never
   reset per stage: `HANDLE:` line, 32-byte token, EOF check. There
   is NO reader thread and NO synchronous `ReadFile` anywhere in the
   handshake. [Withdrawn in R10: the R8/R9 synchronous reader thread,
   `CancelSynchronousIo`, and the claim that an atomic cancellation
   flag checked before each read prevents any next blocking read —
   ChatGPT's R9 TOCTOU is correct: a thread paused after the check
   can still issue the read after the flag is set, so the flag never
   proved the bound.] Instead, the single coordinating (startup)
   thread issues every read itself as overlapped I/O on handles
   created `FILE_FLAG_OVERLAPPED` (step 1: token pipe `hRead` and
   stdin `hStdInput`), so every outstanding read is individually
   addressable for cancellation. **Exact handshake sequence (R12 —
   fixes R11's circular ordering):** (i) confirm the stdin
   named-pipe connection on the already-known standard-input
   handle; (ii) read and validate the `HANDLE:<value>` line;
   (iii) confirm the token-pipe connection with `ConnectNamedPipe`
   on the handle value just learned; (iv) read the 32-byte token
   and verify EOF. [Withdrawn in R12: R11's "before its first read
   on either pipe, the engine confirms BOTH named-pipe connections"
   and "the `HANDLE:` line is not consumed until both connections
   are confirmed" — impossible as written, since step (iii) needs
   the value delivered by step (ii).] Every stage is inside the
   same single 5 s deadline (the deadline starts when the
   handshake starts, before the stdin connection confirmation;
   connection time is handshake time, never extra), and no RPC is
   served and no maintenance authority exists until stage (iv)
   completes. For each pipe's connection confirmation the engine
   issues overlapped
   `ConnectNamedPipe(server_handle, &overlapped)` with its own
   fresh manual-reset event and heap-pinned `OVERLAPPED` (same
   ownership rule as (a): not freed until completion is observed):
   `TRUE` is immediate confirmed connection, and
   `FALSE` + `ERROR_PIPE_CONNECTED` means main's client end
   connected before the call — that too IS confirmed connection,
   an already-completed operation: no wait, and in neither case
   `GetOverlappedResult` (that call reports only operations that
   were pending); `FALSE` + `ERROR_IO_PENDING` means outstanding —
   the coordinator waits `WaitForSingleObject(event,
   remaining_deadline)`; signalled in time, it reaps with
   `GetOverlappedResult(handle, &overlapped, &bytes, FALSE)` and
   success confirms the connection; any other error is a startup
   failure (`TOKEN_READ_FAILED`). The deadline is revalidated when
   each connection confirmation completes, exactly as for reads in
   (b): a connection confirmed only after the deadline is
   `TOKEN_READ_TIMEOUT`, not a usable connection. On deadline
   expiry with a connect outstanding, cancellation is the read
   contract of (e)–(g) unchanged: targeted `CancelIoEx`, 2 s grace
   completion wait, discard, `TOKEN_READ_TIMEOUT`; grace expiry is
   the non-continuable whole-process termination of (g). No read
   is issued on a pipe whose connection is unconfirmed: the
   `HANDLE:` line is read only after the stdin connection is
   confirmed, and token bytes only after the token connection is
   confirmed. Required tests add: exact sequence asserted (stdin
   connection → `HANDLE:` line → token connection → token + EOF),
   with failure/timeout injected at each stage; client connected
   before `ConnectNamedPipe` (`ERROR_PIPE_CONNECTED` path, both
   pipes); client connects after the call (`ERROR_IO_PENDING` →
   signalled); connect still pending at deadline (cancel + grace +
   `TOKEN_READ_TIMEOUT`); connection confirmed after deadline
   (discarded, timeout); token connection not attempted before a
   valid `HANDLE:` line is parsed.
   (a) each read is issued with its own `OVERLAPPED` structure whose
   `hEvent` is a fresh manual-reset event; the buffer and the
   `OVERLAPPED` structure are heap-pinned by ownership (boxed) and
   are NOT freed, moved, or reused until that operation's completion
   has been observed — completion, not cancellation request, is what
   releases them;
   (b) `ReadFile(handle, buf, n, &bytes_read, &overlapped)` —
   `bytes_read` is storage distinct from the variable later passed
   to `GetOverlappedResult`, so a fast asynchronous completion
   cannot race the count. Returning `TRUE` is immediate
   completion: the coordinator consumes `bytes_read` DIRECTLY and
   does NOT call `GetOverlappedResult`, which reports only
   operations that were pending, never one that completed before
   `ReadFile` returned. `FALSE` + `ERROR_IO_PENDING` means
   outstanding — the coordinator waits
   `WaitForSingleObject(event, remaining_deadline)`; signalled, it
   reaps the pending operation with
   `GetOverlappedResult(handle, &overlapped, &transferred, FALSE)`
   and consumes `transferred` only if the deadline revalidation
   below passes — a late reap, success or error, is discarded as
   `TOKEN_READ_TIMEOUT`. Any other error is a startup
   failure with the matching code. **Deadline revalidation at
   every completion (R11):** whichever way an operation completes
   — immediate `TRUE`, pending-then-signalled, immediate error
   (including `ERROR_BROKEN_PIPE` on the EOF read), or connection
   confirmation above — the coordinator re-checks the monotonic
   clock against the single deadline BEFORE consuming any byte or
   acting on the result; the comparison is `now >= deadline` —
   equality is expired, never an accepted boundary case (R12).
   A completion observed at or after the deadline
   is late: its bytes/result are DISCARDED and startup fails
   `TOKEN_READ_TIMEOUT`, even if the data is exactly right and
   even if the event signalled before the coordinator woke. There
   is no stage — `HANDLE:` line, token bytes, EOF, connection —
   whose late completion is accepted; the pause in (d) therefore
   cannot smuggle a late-but-complete handshake past the bound,
   whether the read it issues completes immediately or pends and
   signals after the deadline.
   (c) reads are issued one at a time, exactly sized where the size
   is known: `HANDLE:` line byte-at-a-time overlapped reads on
   stdin (stopping exactly after `\n`, consuming no NDJSON byte —
   the same overlapped stdin reader continues into the NDJSON
   parser, preserving every later byte), token reads of at most the
   remaining `32 - total` bytes, then a 1-byte EOF read (0 bytes or
   `ERROR_BROKEN_PIPE` = EOF; 1 byte = `TOKEN_EXTRA_BYTES`);
   (d) before issuing each read the coordinator checks the deadline
   on the same thread that issues it — this check is not the bound
   and is not claimed as one: if the thread is paused after the
   check and resumes after the deadline, it may issue one overlapped
   read, but that read is then immediately subject to (e) with
   remaining time zero, so the pause cannot create an uncancellable
   block;
   (e) on deadline expiry with a read outstanding, the coordinator
   calls `CancelIoEx(handle, &overlapped)` — targeted at exactly
   that operation, not the thread. `CancelIoEx` returning
   `ERROR_NOT_FOUND` means no matching operation was pending: the
   operation already completed (completion race) — it is neither
   proof of cancellation nor of failure, and the coordinator
   proceeds to (f) either way. Any other `CancelIoEx` failure
   likewise does not decide the outcome; (f) does;
   (f) the coordinator then waits for completion with a bounded
   grace of **2 s** after the 5 s deadline:
   `WaitForSingleObject(event, grace)`, then
   `GetOverlappedResult(handle, &overlapped, &bytes, FALSE)`.
   Expected outcomes: `ERROR_OPERATION_ABORTED` (cancelled), or a
   completed result that won the race (bytes are DISCARDED — a
   handshake completing after its deadline is still
   `TOKEN_READ_TIMEOUT`, never accepted late). Only after this
   completion is observed may the buffer/`OVERLAPPED`/event be freed
   and the handle closed. Total bounded startup failure: 5 s + 2 s,
   for a runnable process;
   (g) **non-continuable termination:** if completion is still not
   observed when the grace expires, the engine does not continue,
   retry, or serve anything: it terminates its own process as a
   whole (`TerminateProcess(GetCurrentProcess(), TOKEN_READ_FAILED
   exit code)`), without freeing the outstanding operation's memory
   (the OS reclaims it) and without establishing maintenance
   authority — the token was never accepted, so no authority exists
   to revoke. The parent confirms: it waits for child exit with a
   bounded wait (2 s); if exit is not confirmed, the parent calls
   `TerminateProcess(child)` and waits again; in both cases the
   parent invalidates the token (discards it, never reuses it, mints
   a fresh token only for a fresh spawn) and records startup failure
   without token material. There is no path where the engine
   survives a grace expiry or where the same process retries
   delivery;
   (h) unexpected completion (short read then EOF, zero bytes, read
   error) and malformed data (non-`HANDLE:` first line, non-pipe
   handle per `GetFileType`, extra bytes) fail closed with
   `TOKEN_SHORT_READ` / `TOKEN_READ_FAILED` /
   `TOKEN_HANDLE_PARSE_FAILED` / `TOKEN_HANDLE_INVALID` /
   `TOKEN_EXTRA_BYTES` as before. Required tests (when Windows is
   implemented): timeout during each read stage; pause-after-check
   injection (test hook pauses the coordinator between the deadline
   check and `ReadFile` issue, releases after the deadline, asserts
   the issued read is cancelled via `CancelIoEx` and startup fails
   `TOKEN_READ_TIMEOUT` inside grace); completion-wins race (bytes
   discarded); `ERROR_NOT_FOUND` race; grace expiry (whole-process
   termination, parent confirms exit, token invalidated, no RPC
   served, no authority); immediate completion after the deadline
   (data already buffered, coordinator released after the deadline,
   `ReadFile` returns `TRUE` — byte count consumed only to be
   discarded, no `GetOverlappedResult` call, `TOKEN_READ_TIMEOUT`);
   pending operation signalled after the deadline (event signals,
   coordinator wakes past the deadline, result reaped and
   discarded, `TOKEN_READ_TIMEOUT`); completion observed exactly
   at the deadline (equality is expired — discarded,
   `TOKEN_READ_TIMEOUT`, R12); the `ConnectNamedPipe` cases
   listed in the sequence paragraph above.
   The token is held in `Zeroizing<[u8; 32]>` and zeroized on drop.
   Reference sketch (specification, not compiled code):

   ```rust
   // R11/R12 sketch: one overlapped read, bounded, cancellable,
   // deadline revalidated at every completion (`>=`: equality is
   // expired). `handle` was created FILE_FLAG_OVERLAPPED (step 1)
   // and its connection already confirmed in the R12 sequence
   // (stdin connect -> HANDLE: line -> token connect -> token).
   fn overlapped_read(handle: RawHandle, buf: &mut [u8],
                      deadline: Instant) -> Result<usize, StartupError> {
       let mut ov = Box::new(OVERLAPPED::with_manual_reset_event());
       let mut bytes_read: u32 = 0; // distinct from transferred
       // buf + ov stay alive until completion is observed (f).
       match unsafe { ReadFile(handle, buf, &mut bytes_read, &mut *ov) } {
           // Immediate completion: consume bytes_read directly.
           // GetOverlappedResult reports pending operations only.
           Ok(()) => if Instant::now() >= deadline {
                         Err(TokenReadTimeout) // discard bytes
                     } else { Ok(bytes_read as usize) },
           Err(ERROR_IO_PENDING) => {
               match WaitForSingleObject(ov.event, deadline.remaining()) {
                   Signalled => {
                       // Pending op: reap, then revalidate deadline
                       // before consuming — late = discard + timeout.
                       let r = get_overlapped_result(handle, &ov);
                       if Instant::now() >= deadline {
                           Err(TokenReadTimeout) // late: discard
                       } else { r }
                   }
                   Timeout => {
                       // Targeted cancel; ERROR_NOT_FOUND = already
                       // completed (race), decided by completion wait.
                       let _ = CancelIoEx(handle, &*ov);
                       match WaitForSingleObject(ov.event, GRACE_2S) {
                           Signalled => { let _ = get_overlapped_result(handle, &ov);
                                          Err(TokenReadTimeout) } // discard bytes
                           Timeout => terminate_process_non_continuable(),
                       }
                   }
               }
           }
           // Immediate error (incl. ERROR_BROKEN_PIPE = EOF):
           // revalidate deadline before acting on it (R11).
           Err(e) => if Instant::now() >= deadline {
                         Err(TokenReadTimeout)
                     } else { Err(map_read_error(e)) },
       }
   }
   ```
5. **Close immediately after reading.** The engine closes the handle
   immediately after the 32 bytes are read — before spawning any child
   process (including Python relay workers) and before serving RPCs.
6. **Memory only.** As on POSIX: the token is retained in engine
   memory only — never written to a file or SQLite, never logged,
   never returned in any RPC response, never included in an audit row
   or event payload, never copied into any child environment.
7. **Relay-worker isolation.** Python relay workers and any other
   children are spawned with handle inheritance disabled for the
   token handle (inheritance off, or an explicit inherit list that
   excludes it); the handle is already closed before any spawn, so
   there is nothing for a child to inherit. The engine spawns the
   relay worker with `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` naming only
   the handles the worker should inherit — its stdio NDJSON channel
   and the per-launch HMAC key pipe (the engine already passes the
   worker its HMAC key over an inherited fd 3 — `relay.rs:5` — never
   argv, never env). Defence in depth: even if the close-before-spawn
   in step 5 failed, the token handle is not in the worker's inherit
   list. Grandchildren (R7): a grandchild can inherit only what its
   parent passes on. The engine never passes the token handle to any
   child, and relay-worker spawns exclude it from their inherit lists,
   so no grandchild of the engine can obtain the token handle through
   inheritance. The same rule applies to any other child the engine
   spawns: no child receives the token handle, directly or indirectly.
   Universal spawn rule (R7): **all** child processes spawned by the
   engine — Relay worker, future web-server, future sub-processes —
   are spawned with `bInheritHandles=FALSE` or a restricted
   `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` that does not include any
   handle inherited from the engine's own parent. The token handle is
   closed before any spawn in any case, so the rule is defence in
   depth, not the sole control.
8. **Fail closed.** If the handle is missing, invalid, truncated,
   unreadable, or any read errors, engine startup aborts before any
   RPC is served and before maintenance authority is established.
   The failure is reported to main without token material (exit status
   / stderr, no token bytes). There is no retry of delivery to the same
   engine process and no fallback transport; a fresh spawn mints a
   fresh token. Failure table — all fail-closed; error codes are logged
   and audited without the token value:

   | Failure mode | Detection | Response |
   |---|---|---|
   | `CreateNamedPipeW` fails (incl. squatted name — `FILE_FLAG_FIRST_PIPE_INSTANCE`) | Win32 call returns failure | Abort startup before any spawn; no engine process exists; no token is delivered; main reports the failure without token material (R10) |
   | Client-end open fails (`CreateFileW` on token/stdin pipe, incl. single instance already busy) | Win32 call returns failure (R10) | Abort startup, write nothing, close server ends, terminate/confirm child if spawned — the token is never written to a pipe whose client end main did not itself open |
   | Connection not confirmed (`ConnectNamedPipe` on stdin server end at stage (i), or on token server end at stage (iii) after a valid `HANDLE:` line, errors / still pending at the deadline / confirmed only at-or-after it) | Step 4 R12 sequence: other error → `TOKEN_READ_FAILED`; pending at deadline → targeted `CancelIoEx` + 2 s grace completion wait; late confirmation discarded | Abort startup (`TOKEN_READ_TIMEOUT` for pending/late), no read issued on the unconfirmed pipe (no `HANDLE:` read before stdin confirmation; no token read before token confirmation), no maintenance authority; grace expiry is the non-continuable termination of step 4 (g). `ERROR_PIPE_CONNECTED` is NOT this row — it is confirmed connection (client connected first) |
   | Completion observed at or after the deadline (immediate `ReadFile` `TRUE`, or pending operation signalled late, at any stage incl. EOF; equality expired, R12) | Deadline revalidation at every completion, step 4 (b) (R11/R12) | Bytes/result discarded, abort startup `TOKEN_READ_TIMEOUT` — a late-but-correct handshake is never accepted |
   | DACL construction for the named pipes fails | Win32 call returns failure (R10) | Abort startup before spawn; never fall back to the default DACL |
   | Attribute-list initialisation fails (`InitializeProcThreadAttributeList`) | Win32 call returns failure | Close both pipe handles, destroy the attribute list if created, abort startup, do not spawn |
   | Allowlist add fails (`UpdateProcThreadAttribute` for `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`) | Win32 call returns failure | Close both pipe handles, destroy the attribute list, abort startup, do not spawn |
   | Process creation fails (`CreateProcess`) | Win32 call returns failure | Close all handles, destroy the attribute list, abort startup; no engine process exists |
   | Token write fails (main cannot write the 32 bytes) | Write returns an error or a short write | Close both pipe handles, abort the spawn; the engine, if already spawned, fails closed on the short read (`TOKEN_SHORT_READ`); no maintenance authority is established |
   | First stdin line is not `HANDLE:<value>` | Parse failure | Abort startup with `TOKEN_HANDLE_PARSE_FAILED` |
   | Handle value is not a valid `HANDLE`, or is not a pipe (`GetFileType` does not return `FILE_TYPE_PIPE`) | Read error with zero bytes read (`File::from_raw_handle` does not validate) or failed type query | Abort startup with `TOKEN_HANDLE_INVALID` |
   | Read returns 0 bytes before 32 bytes are read | `TokenShortRead` | Abort startup with `TOKEN_SHORT_READ` |
   | Read returns an error after some bytes | Read error | Abort startup with `TOKEN_READ_FAILED` |
   | More than 32 bytes are available (no EOF after 32) | `TokenExtraBytes` | Abort startup with `TOKEN_EXTRA_BYTES` |
   | Whole handshake does not complete within 5 s (HANDLE: line + 32 bytes + EOF verification) | Single whole-handshake deadline expires (R7: 5 s timeout on the token-read sequence; R8: the bound covers the WHOLE handshake — HANDLE: line included — one deadline, monotonic clock, never reset per stage) | Abort startup with `TOKEN_READ_TIMEOUT`; no maintenance authority is established; a fresh spawn mints a fresh token |
   | `HANDLE:` line is not received within the 5 s whole-handshake deadline | Overlapped line read still outstanding when the deadline expires (R10) | Abort startup with `TOKEN_READ_TIMEOUT`: `CancelIoEx` targeted at the outstanding operation, completion waited inside the 2 s grace before freeing buffer/`OVERLAPPED` (step 4) |
   | `CancelIoEx` returns `ERROR_NOT_FOUND` (operation already completed — completion race) | Step 4 (e) (R10) | Not an error by itself and not proof either way: coordinator waits completion inside the 2 s grace, discards any bytes, `TOKEN_READ_TIMEOUT` |
   | Overlapped completion not observed within the 2 s grace | Step 4 (f)–(g) (R10) | Non-continuable whole-process termination (`TOKEN_READ_FAILED`); parent confirms exit (bounded wait, else parent `TerminateProcess`), token invalidated, no RPC served, no maintenance authority, memory never freed under an outstanding operation |
   | Unexpected inherited handle (the engine receives a handle it was not told to expect, or the allowlist names an unrelated handle) | Parent-side allowlist verification before spawn (step 2 — the allowlist must contain exactly `{ hStdInput, hStdOutput, hStdError, hRead }`; OD-22 detection is parent-side), or the engine's startup validation finding an unexpected handle | Security defect: abort startup, do not continue; no maintenance authority is established. `GetProcessHandleCount` is diagnostic only — it counts handles, it does not name them, and it is not proof of handle identity or inheritance correctness |
   | Parent crashes before writing | Read returns 0 bytes immediately | Abort startup with `TOKEN_SHORT_READ` |
   | Parent crashes between `CreateNamedPipeW` and the token write, and a write handle is retained by another process (no EOF delivered) | No EOF within the 5 s whole-handshake timeout | Abort startup with `TOKEN_READ_TIMEOUT` |
   | Parent crashes mid-write (partial write) | Short read: fewer than 32 bytes, then EOF | Abort startup with `TOKEN_SHORT_READ` |
   | Parent crashes after writing but before closing `hWrite` | The OS closes the parent's handles on process exit, delivering EOF | Safe: the engine reads the 32 bytes and observes EOF, so the token is accepted — the write had completed before the crash |
   | Parent writes but does not close `hWrite` | Whole-handshake timeout expires after 5 s (R7: the read no longer blocks forever; R8: the bound covers the whole handshake, not just the token read) | Abort startup with `TOKEN_READ_TIMEOUT`. This is the bug the R6 correction fixes — the parent MUST close `hWrite` after writing (step 9); the contract places the obligation on main, and the R7/R8 bound converts a violation into a fail-closed abort instead of a silent hang |
   | Engine crashes after reading the token but before zeroizing it | Engine process is gone; no live detection is possible | Residual risk (documented, not claimed away): the token may be present in a core dump; mitigation is `Zeroizing<[u8; 32]>` (zeroized on drop) and disabling/restricting core dumps for the engine (documented, not guaranteed); no fail-closed action is available once the engine has crashed |
9. **Cleanup — CORRECTED in R6.** Main closes its write end
   IMMEDIATELY after writing the 32 bytes, and closes its own copy of
   the read end after spawn. Closing the write end is what lets the
   engine observe end-of-file after the 32 bytes (step 4). The first
   draft of this contract said main keeps the write end open for the
   engine's lifetime — that was WRONG: with `hWrite`
   still open, the engine's EOF read in step 4 would block forever
   without the R7/R8 bound; the bound converts that violation into a
   fail-closed `TOKEN_READ_TIMEOUT` abort instead of a hang. The POSIX
   contract (step 5) already closes the
   write end immediately after the write; Windows now matches it
   exactly. On startup failure both pipe ends are closed by their
   owners (main closes the write end and its copy of the read end; the
   engine closes the inherited handle if it holds it). There is no
   retry of delivery to the same engine process and no fallback
   transport; a fresh spawn mints a fresh token. If main crashes
   after writing, the OS closes its handles on process exit, which
   delivers EOF to the engine (see the failure table) — a crash after
   a completed write is safe; a crash mid-write fails closed on the
   short read.

**Residual risks (R6 — stated, not claimed away).** Core dumps may
capture heap memory including the token — mitigation: the token is
held in `Zeroizing<[u8; 32]>` and zeroized on drop; Windows core dumps
are disabled by default for console applications, but this is not
guaranteed. In-launch replay: an attacker who can observe the handle
value on stdin would need to have compromised the parent process to do
so, at which point the game is already lost; the handle value itself is
not secret, and the window of exposure is minimal because the engine
closes the handle immediately after reading. The R4 threat model
exclusions stand unchanged: active same-UID attack (ptrace,
`/proc/<pid>/mem`), privileged administrators / root, and compromised
same-user plugins are excluded; remote network attackers are out of
scope.

**Windows evidence status (R9, updated R10, 2026-12-07 — honest limitation).**
Molecule is Linux-only today. The Windows transport in this section is
a contract only: it has not been compiled or run on a Windows host, the
native-addon/helper-binary prerequisite for `STARTUPINFOEX` spawn is
outstanding, and no Windows verification is claimed. Before any Windows
support claim, required evidence: actual Windows process creation via
the chosen native mechanism, exact handle inheritance + stdio
operation, token delivery + EOF verification, `ConnectNamedPipe` lifecycle
(both pipes: `ERROR_PIPE_CONNECTED` and `ERROR_IO_PENDING` paths,
connect pending/late at deadline), timeout/cancellation
behaviour per step 4 (pause-after-check injection, completion race,
immediate completion after deadline, signalled-after-deadline
discard, `ERROR_NOT_FOUND`, grace expiry + parent exit confirmation),
and confirmation relay children do not inherit the token handle.

**Additional threats (R7 — controls vs residual risks; R8 whole-handshake bound).** Parent
accidentally retaining a write handle: prevented by the immediate
close in step 9; if main ever retains it, the engine's bounded
whole-handshake read (step 4 — `HANDLE:` line + 32 bytes + EOF within
one 5 s deadline) converts the resulting hang into a
fail-closed `TOKEN_READ_TIMEOUT` abort instead of a silent startup
hang — a control, not merely a hope. A child inheriting a write
handle: prevented twice — the write handle's inheritable flag is
cleared in step 1, and the step-2 allowlist never names it; if an
unexpected inherited handle is ever observed, startup aborts as a
security defect (failure table). Handle-value spoofing or malformed
startup input: a first stdin line that is not `HANDLE:<value>`, or a
value that is not a pipe handle, fails closed
(`TOKEN_HANDLE_PARSE_FAILED` / `TOKEN_HANDLE_INVALID`); a first stdin
line that is not received within the whole-handshake deadline fails
closed with `TOKEN_READ_TIMEOUT` (step 4, overlapped cancellation
contract, R10); and the bootstrap parser must not consume NDJSON bytes
(step 4) — a line reader that discards prefetched stream bytes would
corrupt the JSON-RPC stream that follows. The handle
value is not secret, but it is strictly parsed and type-checked
(`GetFileType`, step 4), never trusted blindly. Handle leakage after
startup: the engine closes the handle immediately after reading
(step 5) and never passes it to a child, so there is no live handle
left to leak; the token itself is memory-only (`Zeroizing`, step 6).
What is NOT claimed: inherited handles do not isolate against a
fully compromised same-user process — a process that can already
read the engine's memory or duplicate its handles needs no pipe to
obtain the token, and this contract does not pretend otherwise (R4
exclusions above). Engine crash after reading the token but before
zeroizing it (R7, residual risk): the token may be present in a core
dump; mitigation is `Zeroizing<[u8; 32]>` (zeroized on drop) and
disabling/restricting core dumps for the engine (documented, not
guaranteed) — documented, not claimed away. Handle-value visibility
(R7): the handle value is visible on the child's stdin by design —
the engine must read it to find its pipe. Visibility is NOT a
residual risk in itself, because the engine is the trusted recipient;
the risk would be an untrusted observer, which requires the parent to
be compromised first, at which point the game is already lost
(in-launch replay, above).

**Gap 1 — stdin protocol divergence (ARCHITECTURAL DECISION, R6).**
POSIX stdin is pure JSON-RPC from byte 0; Windows stdin starts with
`HANDLE:<value>\n`, then JSON-RPC. `main.rs` must branch on platform:
on Windows, read the HANDLE line first, then hand stdin to the JSON-RPC
parser; on POSIX, hand stdin directly to the JSON-RPC parser. The
web-server spawn path (`scripts/web-server.mjs`) must also write the
HANDLE line on Windows. Main must not write any JSON-RPC until the
HANDLE line is written. R8: the `HANDLE:` line read is inside the
single 5 s whole-handshake deadline, and the bootstrap parser must not
consume bytes belonging to the subsequent NDJSON stream — the line
reader stops exactly after the `\n` and hands every later byte to the
JSON-RPC parser intact (same buffered reader, or byte-at-a-time reads).
This is an architectural decision, not a detail.

**Gap 2 — native addon prerequisite (R6, recorded not invented).**
Node.js cannot call `CreateProcess` with `STARTUPINFOEX` directly.
Options: (a) a small native addon (C++ via `node-addon-api`), or (b) a
small Rust helper binary that Electron spawns. The choice is an
implementation decision, not an architectural one. `child_process.spawn`
does not expose `STARTUPINFOEX` and does not work. This prerequisite
must be satisfied before the Windows transport can be implemented.

**OD-W1 — handle-value passing mechanism: stdin first line (APPROVED in
R6).** Alternative considered: a separate pipe for the handle value —
rejected: it doubles the inheritance complexity for a non-secret value.

**OD-W2 — token zeroization: `Zeroizing<[u8; 32]>` (APPROVED in R6).**
`zeroize` is already an engine dependency (`rust/Cargo.toml:41`),
verified; no new dependency. Alternative considered: manual zeroization
with `std::ptr::write_volatile` — rejected: `Zeroizing` is already the
engine's zeroization mechanism.

**Cross-platform comparison (R5, Correction A; Windows column corrected in R6, R7, R8, R10, R11 and R12).** One table; the
guarantees are equivalent even where the OS mechanisms differ. The
platforms do not share identical primitives.

| Step | POSIX | Windows |
|---|---|---|
| Pipe / handle creation | Dedicated anonymous pipe, both ends close-on-exec (`O_CLOEXEC` / `FD_CLOEXEC`); used only for the token | Dedicated NAMED pipes (token + stdin) created `CreateNamedPipeW` with `FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE`, random per-launch names, current-user DACL, inheritable server/read ends (R10/R11 — `CreatePipe` anonymous pipes cannot request overlapped operation; the R6–R9 anonymous-pipe/`SetHandleInformation` wording is superseded); client/write ends opened non-inheritable by main after spawn, both before anything is written; engine confirms connections via overlapped `ConnectNamedPipe` in the R12 sequence — stdin connection, then `HANDLE:` line, then token connection, then token + EOF (both-before-first-read was circular and is withdrawn). R8 precision stands: the child's stdout/stderr handles ARE the write ends of the parent's stdout/stderr pipes and MUST be inherited (per-handle table, step 2) |
| Child process inheritance | Read end inherited explicitly as fd 3 via the spawn configuration; write end never inherited by the engine | Engine created with `STARTUPINFOEX` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` = `{ hStdInput, hStdOutput, hStdError, hRead }` (R8: stdio handles must be BOTH listed AND assigned via `STARTUPINFO` with `STARTF_USESTDHANDLES`; the list is the complete inheritance boundary); unrelated handles not inherited |
| Rust startup input | fd 3, fixed by the startup contract (stdin 0, stdout 1, stderr 2) | Inherited read handle; handle value delivered as the first stdin line `HANDLE:<value>` before the JSON-RPC stream (R6 exact contract — the R5 "documented startup parameter" deferral is withdrawn). R8: the `HANDLE:` line read is inside the 5 s whole-handshake deadline, and the bootstrap parser must not consume NDJSON bytes |
| Exact-length read | Loop until exactly 32 bytes accumulated; short/interrupted reads retried; bounded read after the 32nd byte must see EOF — extra bytes are malformed (R7: whole sequence bounded to 5 s; R8: the 5 s bound covers the WHOLE handshake — 32-byte token + EOF — one deadline, monotonic clock; expiry → `TOKEN_READ_TIMEOUT`) | Loop until exactly 32 bytes accumulated; short reads retried; bounded read after the 32nd byte must see end-of-stream — extra bytes are malformed (R7: whole sequence bounded to 5 s; R8: the 5 s bound covers the WHOLE handshake — `HANDLE:` line + 32 bytes + EOF — one deadline, monotonic clock; expiry → `TOKEN_READ_TIMEOUT`. Overlapped I/O + targeted `CancelIoEx` + completion wait, step 4 (R10); synchronous reader thread withdrawn. Deadline revalidated at every completion; immediate completion consumes its byte count directly, `GetOverlappedResult` pending-only; late completion discarded `TOKEN_READ_TIMEOUT` (R11); deadline comparison `>=`, equality expired (R12)) |
| Close after read | Engine closes fd 3 immediately after reading, before any spawn and before serving RPCs | Engine closes the handle immediately after reading, before any spawn and before serving RPCs |
| Relay worker isolation | fd 3 closed before any spawn; relay spawns use close-on-exec / explicit descriptor lists; token never in any child environment | Handle closed before any spawn; relay/other children spawned with inheritance disabled for the token handle (or an explicit inherit list excluding it); token never in any child environment or command line |
| Startup failure | Missing / malformed / truncated / unreadable fd 3, or any read error → startup aborts before any RPC is served; no maintenance authority established; no retry of delivery to the same process | Missing / invalid / truncated / unreadable handle, or any read error → startup aborts before any RPC is served; no maintenance authority established; no retry of delivery to the same process |
| Cleanup | Main closes the write end after the single write and its read-end copy after spawn; engine closes fd 3 after reading; on failed startup both ends are closed, pipe and token are never reused | Main closes the write end IMMEDIATELY after the single write (the close delivers EOF — R6 correction of the first draft, which wrongly kept hWrite open) and its read-end copy after spawn; engine closes the handle after reading; on failed startup both ends are closed, pipe and token are never reused |

**Trust-boundary diagram (proposed).**

```mermaid
flowchart LR
    subgraph untrusted ["UNTRUSTED - caller-controlled input"]
        R[Renderer / web page] -->|preload allow-list, 415 methods| P[Preload window.molecule]
        H[HTTP client] -->|POST /api/rpc, any method| X[HTTP proxy web-server.mjs]
    end
    subgraph main ["Electron main - trusted holder"]
        M[main.ts / bridge.ts - sole holder of engine stdio handles - holds per-launch maintenance token]
    end
    P -->|molecule:invoke IPC - maintenance methods DENIED here| M
    X -->|maintenance methods DENIED by name - other methods forwarded| E
    M -->|stdio NDJSON - tick: workflow.recover + token (token delivered at spawn via inherited pipe - POSIX fd 3 / Windows handle, never via env)| E[Engine stdio loop - verifies token in memory - then workflow:recover permission]
    M -->|on-demand: workflow.recover + Admin sessionId| E
    E -->|NO maintenance token - NO Admin session| DENY[PERMISSION_DENIED + denied-attempt audit]
```

**Maintenance principal — identity, permissions, lifecycle.**

| Attribute | Value |
|---|---|
| Identity | `system:maintenance` (proposed; does not exist in code today) |
| Permissions | Exactly `workflow:recover` (proposed; Admin role only in the role seed — the tick path does not use the role, it uses the token; the on-demand path uses a logged-in Admin session) |
| Allowed operations | `workflow.recover` only: run `recover_instances` (classify/quarantine only, never advance/fire timers/dispatch outbox) |
| Denied operations | Everything else, including `workflow.advance`, `workflow.processTimers`, `itsm.outbox.dispatch`, `users.*`, `audit.*`, `workflow.resume_compensation`, `workflow.abandon_compensation` |
| Audit attribution | Tick path: actor `system:maintenance`, with the invocation source recorded as `maintenance_tick` (never an Admin user id); on-demand path: actor is the Admin's user id, source `on_demand` |
| Lifecycle | Created with the engine process (token minted at spawn); invalidated by engine restart (token rotation); no persistence, no revocation list — rotation IS revocation |
| Inheritance | None. `system:maintenance` does NOT inherit Admin privileges, does NOT hold `workflow:manage`, and does NOT inherit permissions by virtue of its name |

**Five authorization rules (R4 — each with its own rule; no rule grants
`workflow:manage` to allow maintenance).**

1. **User-requested workflow management** (advance, cancel, checkStep,
   resume/abandon compensation, signal): logged-in session with
   `workflow:manage` (Admin only today). Unchanged.
2. **Internal scheduled maintenance** (60 s tick): per-launch maintenance
   token (OD-18; R4: delivered via inherited pipe — POSIX fd 3,
   Windows inherited handle, §7.1 transport contract, OD-21) +
   `workflow.recover` + actor `system:maintenance`. No session, no user,
   no `workflow:manage`.
3. **Operator-requested recovery** (on-demand `workflow.recover`):
   logged-in Admin session (`workflow:recover` permission via the Admin
   role) + `workflow.recover`; audit actor is the Admin's user id.
4. **Compensation resume** (`workflow.resume_compensation`): logged-in
   session with `workflow:manage` (Admin only); the compensation exception
   (doc B §8 rule 2a) changes WHICH transitions are permitted on a
   terminal instance, not WHO may invoke them.
5. **Compensation abandonment** (`workflow.abandon_compensation`):
   logged-in session with `workflow:manage` (Admin only); same as rule 4.

**HTTP denial contract (proposed).** The HTTP proxy denies by default for
maintenance: any request whose `method` is `workflow.recover` (or any
method in the maintenance deny-list, initially exactly that one) is
refused with HTTP 403 and a JSON-RPC error, WITHOUT forwarding to the
engine and WITHOUT logging the token (there is none to log — the client
never has one). Request headers cannot confer authority: the proxy
inspects no headers for trust, and the engine trusts no caller-supplied
actor/principal field — a JSON body containing `actor:
"system:maintenance"`, `principal: "system:maintenance"`, or a
`maintenanceToken` field is treated as ordinary params: the engine's
`workflow.recover` handler reads the token from its dedicated field and
compares it against the in-memory token; a client-supplied value that
does not match is a denial, and the attempt is audited. A renderer or
HTTP client therefore cannot impersonate the internal maintenance
principal by forging fields — impersonation would require the 32-byte
token, which is delivered to the engine only through the inherited pipe
at spawn (POSIX fd 3; Windows inherited handle — transport contract
above) and is held in main's and the engine's memory only —
never in any process environment, never persisted, never logged, never
returned. Denial is
tested by the §11 acceptance tests (renderer attempts maintenance;
preload attempts to forge identity; HTTP client attempts maintenance;
HTTP client supplies forged principal fields; unauthorized external
process invokes maintenance).

**Threat model — 8 actors (R4, replaces the R3 scenarios (a)–(g)).**
The R3 claims that the token "never leaves main's and the engine's
memory" and that disk/log exfiltration is "impossible by construction"
are WITHDRAWN as stated for env transport and replaced with the precise
claims below. (1) **Renderer-controlled JS** — cannot obtain the token:
no env, no fd, no IPC path to it; main's IPC deny-list refuses
`workflow.recover` by method name. (2) **Preload-exposed API callers** —
same: the token is not in the preload allow-list and preload never
receives it. (3) **Local HTTP clients** — the proxy denies
`workflow.recover` by method name → 403, no engine call; forged
`actor`/`token` fields in the JSON body are ignored, and the denial is
audited. (4) **Other local processes under the same OS account** —
EXCLUDED from protection against ACTIVE attack (ptrace,
`/proc/<pid>/mem` memory reads can obtain the token from main's or the
engine's memory); PROTECTED against PASSIVE observation (no
`/proc/<pid>/environ` exposure, no `ps eww` exposure, no child-process
inheritance) — this is the property fd transport actually delivers and
env transport does not. (5) **Other local OS users** — protected
(cannot read another user's `/proc` environ or process memory without
privilege). (6) **Privileged OS administrators / root / CAP_SYS_PTRACE**
— EXCLUDED: can read any process memory/environment regardless of
transport. (7) **Malicious/compromised plugins/extensions running as
the same user** — same as (4): excluded against active attack. (8)
**Remote network attackers** — OUT OF SCOPE (local-first app; the web
server binding 0.0.0.0:8080 in Docker is a separate deployment concern
the token does not address). **Residual risks (stated explicitly):**
core dumps may capture heap memory including the token — deployment
should disable/restrict core dumps for the engine (documented, not
guaranteed); a token holder within a launch can replay it (bearer within
one launch) — replay protection is launch scoping + invalidation on
restart, not per-call nonces (HMAC challenge/response deferred as future
hardening, not v1). Token lifetime is exactly one engine lifetime;
rotation = revocation; engine restart re-establishes authority (main
mints a fresh token at spawn; the old token is refused after restart).
A token presented after an engine restart is refused. The maintenance
principal attempts `workflow.advance` or `users.delete` — refused:
`system:maintenance` holds only `workflow:recover`; the handler checks
the method's permission set. A local process writing directly to the
engine's stdin can call no-auth methods (pre-existing) but cannot call
`workflow.recover` without the token. `app.restartEngine`
(unauthenticated in main today, bridge.ts:599-614) is a separate
pre-existing gap outside this gate's scope; it is NOT a maintenance path
(the engine has no such method) and must not be used as one.

- **Owner token + generation (R1; generation rule CORRECTED in R2):** each engine process mints an owner
  token (UUID) per `Engine::open`, persisted in `settings` (replaces the
  previous per-process token wording). The instance row carries
  `owner_token TEXT`, `owner_generation INTEGER NOT NULL DEFAULT 0`, and
  `instance_lease_expires_at TEXT`. Generation bumps **if and only if a
  claim commits while the previous lease was lapsed or absent** (R2
  definition of "ownership change" — a same-token reclaim after expiry
  DOES bump), **NEVER on renewal** — renewals must not invalidate
  in-flight node locks.
- **Renewal first, then claim (R2 — corrected; R1 conflated the two):**
  renewal is a separate statement from claim, with disjoint predicates.
  **Renewal** (owner only, live lease only, no generation bump):
  `UPDATE workflow_instances SET instance_lease_expires_at=:now+300 WHERE
  id=:id AND owner_token=:mine AND instance_lease_expires_at >= :now`.
  The lease is renewed on every advance call that touches the instance.
  0 rows → not a live renewal → fall through to claim. **Claim**
  (always bumps the generation when it commits):
  `UPDATE workflow_instances SET owner_token=:new,
  owner_generation=owner_generation+1,
  instance_lease_expires_at=:now+300 WHERE id=:id AND (owner_token IS NULL
  OR instance_lease_expires_at < :now)`; **0 rows → owned by another live
  process → skip** (audit `INSTANCE_LEASED`, read-only). The
  `owner_token=:new` disjunct is REMOVED from the claim predicate (R2):
  a live lease held by the same token is a renewal, never a claim.
  Generation rule (R2, exact): `owner_generation` increments if and only
  if the claim commits — i.e. exactly when a claim is granted while the
  previous lease was lapsed or absent. A same-token reclaim after expiry
  DOES bump. A non-owner advance attempt fails with `INSTANCE_LEASED`
  (and the caller may retry after expiry). This is new: today there is no
  instance-level lease at all. The claim runs inside the per-instance
  recovery tx (doc D §3 step 2, R2): claim → load → classify → writes,
  one tx; a rollback undoes the claim.
- **Node claim — atomic, conditional (R1, fenced in R2):** replaces the unconditional
  overwrite of today (`workflow.rs:2403-2420`, §2.9):
  `UPDATE workflow_exec_nodes SET status='running', locked_by=:mine,
  lease_expires_at=:now+300, fence_generation=(SELECT owner_generation FROM
  workflow_instances WHERE id=:instance_id) WHERE id=:node AND status IN
  ('pending','failed') AND (locked_by IS NULL OR lease_expires_at < :now)
  AND (SELECT owner_token FROM workflow_instances WHERE id=:instance_id)
  = :mine`; **0 rows → already claimed / live → abort**. The fence is
  stamped from the live parent generation inside the same statement (no
  TOCTOU), and the claimant must own the parent instance. Node rows carry
  `locked_by` = the **owner token** (NOT `"system:workflow"`) and the new
  `fence_generation` (INTEGER NOT NULL DEFAULT 0, the instance generation
  under which the node was locked — §5.1). A node's lease is held only for the duration
  of its action call; it is cleared on outcome recording.
- **Completion — conditional (R2 — corrected):**
  `UPDATE workflow_exec_nodes SET status='completed', locked_by=NULL,
  lease_expires_at=NULL, output_ref=:detail … WHERE id=:node AND
  locked_by=:mine AND fence_generation=(SELECT owner_generation FROM
  workflow_instances WHERE id=:instance_id)`; **0 rows → ownership lost →
  `STALE_FENCE_REJECTED`: do NOT retry the write, do NOT re-execute;
  audit; return error** (the node is already `state-check` or owned
  elsewhere). The same conditional pattern applies to `waiting` / `failed`
  outcomes and to `checkStep` resolution writes (doc D §6.3, R2 — the
  operator's write first establishes ownership in the same tx, then writes
  conditional on the node still being `state-check`). **R2 proof (doc D
  §6.3):** R1 compared only against the node's own stamped values, which
  leaves a window — owner B claims the instance (generation bump) but has
  not yet quarantined the node, and owner A's stale write still matches
  the untouched node row. Comparing against the parent instance's CURRENT
  generation closes it: any reclaim bumps the parent generation, so a
  stale write matches 0 rows regardless of whether the node row was
  touched.
- **Long-running actions (R1):** the 300 s lease bounds the **lock**, not
  the call; the call is never killed; the post-call conditional write
  decides. If the node was reclaimed meanwhile the write is rejected and
  the effect is uncertain → `state-check` + Gate 2 reconciliation (§8.2,
  OD-3 as amended in R1).
- **Shutdown (R1):** leases are **NOT released on clean shutdown** — there
  is no shutdown hook (§2.9); a single expiry mechanism applies.
  Recovery latency after clean shutdown is bounded by the maintenance
  tick (≤60 s after expiry).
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
- **Second engine process:** a second engine process over the same
  database file finds the first owner's live lease and refuses to advance
  instances (it may still serve reads); if the lease is expired it claims
  via the atomic claim above, bumping `owner_generation` — which is what
  makes the first process's in-flight node writes fail closed: the
  completion write compares against the parent instance's CURRENT
  generation (R2, doc D §6.3 proof), so a stale write is rejected even
  before the node row is touched. This is specified, not implemented, in
  Phase 2 — the lease columns and the refusal error are the whole mechanism.
- **Future web deployment:** the same lease columns apply; the web
  deployment's invoker (BLOCKER-4 decision, approved record §3.2) becomes
  another lease holder, not a second authority. No lease design change is
  needed for it; the web invoker needs its own review (§12).

**The five-way distinction (R1 — state it exactly):** execution
**ownership** (who may advance / execute) vs lease **expiration**
(time-based staleness signal) vs **fencing** (generation check making
stale writes fail) vs external **idempotency** (Gate 2) vs
**reconciliation** (Gate 2). **Fencing prevents double-WRITE, not
double-EFFECT** — if two executors both called the external action (first
before reclaim, second after), only Gate 2's stable logical operation id
can dedup the effect; this Gate 1 / Gate 2 boundary is explicit (§12).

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
| Default action timeout | 300 s | ❌ No per-action timeout constant (only the 300 s step lease) | **Runtime** — open decision OD-3 (doc E): the step lease *is* the timeout in v1; a distinct action-timeout mechanism is deferred to Gate 2. **R1 amendment:** lease expiry does **not** stop the call; the post-call conditional (fenced) write decides (§7) |
| Step lease | 300 s | ✅ `STEP_LEASE_SECS` | Unchanged |
| Log output | 4,000 chars | ❌ Not enforced | **Persistence** (output detail truncated to 4,000 chars before write, scanned per §9) — R1: the 4,000-char step-output-detail cap is now **enforced**, not a plan value |
| Instance input | 64 KiB | ❌ No cap | **Start** (R1): refuse at `workflow.start` / event-triggered start with a named error, never silently truncate — independent of the 256 KiB definition cap |
| Trigger envelope | 64 KiB inline | ❌ No cap | **Start** (R1, retention corrected R2): inline up to 64 KiB in `workflow_instance_inputs.trigger_envelope_json`; overflow → full envelope in `workflow_trigger_archive` (same tx as instance creation) + hash only (`trigger_envelope_ref`), never truncate; terminal instances retain the envelope for the life of the instance row (doc C §3.5) |
| Delegation | 16 KiB | ❌ No cap | **Start** (R1): refuse at start with a named error, never silently truncate |
| Single variable value | 4 KiB | ❌ No cap | **Write** (R1): refuse at `set_variable` with a named error, never silently truncate |
| Total variables scope | 64 KiB | ❌ No cap | **Write** (R1): refuse at `set_variable` when the scope total would exceed 64 KiB, with a named error |
| Snapshot total | 128 KiB (assert) | ❌ No cap | **Persistence** (R1): exceeding it is a bug signal since no payloads are stored in the snapshot — audit, never truncate (§5.2) |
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
| Long-running actions | Step lease (300 s) bounds the lock, not the call; a long action that exceeds it is *not* killed (no async runtime) — it completes, and the outcome tx still records it **only if the conditional (fenced) write succeeds** (§7, R1); if the node was reclaimed meanwhile the write is rejected as `STALE_FENCE_REJECTED` and the effect is uncertain → `state-check` + Gate 2 reconciliation. If the process died meanwhile, the node is `state-check` (§7, OD-3) |
| Mid-compensation crash (limbo) | **R1:** current code leaves the instance `running` with an exhausted failed step, `compensation_started` emitted, and no record of which compensation steps ran (§2.9). R1: the instance is already `failed` with `compensation_phase = running` before compensation starts (§4.6), compensation steps have durable `compensation.<key>` rows, and recovery finds `failed` + `phase = running` directly; an interrupted compensation resumes from `compensation_position` via `workflow.resume_compensation`; a pre-failure limbo instance (still `running` + exhausted failed step) is found by recovery as LIMBO — not as `pending` (R3: limbo is not `pending`; recovery completes it INTO `pending` in one tx, doc D §3 step 5) — and `cancel` remains the escape hatch (phase → `abandoned`) |
| Maintenance authorization forgery (R3) | Renderer/HTTP/preload cannot invoke maintenance: `workflow.recover` is absent from the preload allow-list, main's IPC handler denies it by method name, the proxy denies it by method name (403, no engine call), and the engine refuses it without a valid per-launch token or Admin session; forged `actor`/`principal` fields are ignored (§7.1, OD-18) |
| Audit write failure (R3 — target OD-19) | TODAY: a refused audit write is silently dropped and the state transition commits anyway (177 sites). TARGET: the audit row is inside the state tx, so a failed audit rolls the transition back and fails the operation visibly and retryably; nothing proceeds unaudited once OD-19 lands (§2.11, doc D §7) |
| Crash between state commit and audit persistence (R3) | TODAY: state+event durable, audit row missing, no reconstruction — the gap is documented, not hidden. TARGET (OD-19): impossible — the audit row is in the same tx as the state change, so the two commit or roll back together (doc D §7 failure matrix) |
| Lease expiry while the app is open | **R1:** no periodic invocation exists today (§2.9), so a lease live at startup that expires later is never noticed. R1: the 60 s maintenance tick calls `workflow.recover` (§7) and catches post-start expiry within ~60 s of expiry; while the app is closed nothing runs and startup recovery catches it at next start |
| Interrupted approval waits | `wait_approval` nodes persist like `wait.signal` (waiting node + approval row in Phase 3); interruption leaves the node `waiting` with its approval row intact (doc D §4) |
| Uncertain external execution | Never blindly retried; `state-check` + human `checkStep`, with Gate 2 reconciliation where the external system can confirm the outcome (§7) |

## 9. Compatibility and migration strategy

- **Existing v16 tables** (`workflow_definitions`, `workflow_instances`,
  `workflow_steps`, `workflow_timers`, `workflow_signals`): unchanged by
  this design document. Phase 2 adds new tables — `workflow_exec_nodes`,
  `workflow_branch_decisions`, `workflow_loop_items`,
  `workflow_instance_inputs`, `workflow_variables` (§5.1, R1) — plus the
  new instance columns (`exec_state_version`, `interpreter_version`,
  `engine_build`, `owner_token`, `owner_generation`,
  `instance_lease_expires_at`, `executed_steps`, `compensation_phase`,
  `compensation_position`, `snapshot_hash`, `variables_version`) and the
  new node column `fence_generation`; it does not alter v16 columns. `workflow_steps` rows remain the historical record for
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
  historical instances, ever. **Lazy population of the immutable row
  (R1):** the `workflow_instance_inputs` row is built from the existing
  `state_json` on first advance in the same lazy-conversion tx; if
  `state_json` is corrupt or the input is missing, the instance is
  quarantined — input is never invented. `snapshot_hash` is NULL for v0
  rows and is set on the first v1 snapshot write. Rationale: a migration that rewrites every
  historical instance risks data loss at scale and cannot be tested against
  every historical shape; lazy conversion converts only what executes, and
  each conversion is verified by the same code path that then runs it.
  Rejected alternative: eager migration in the Phase 2 migration — it would
  need to interpret every historical `state_json` (including corrupt ones)
  inside a migration transaction, with no operator present to resolve
  ambiguity.
- **Compensation ordering change (R1 — behaviour change, not just
  storage):** instances that fail after the Phase 2 upgrade transition to
  `failed` first and compensate post-terminal (§4.6), where current code
  compensates first and fails second (§2.9). Event-order compatibility:
  consumers that treat `failed` as "everything is done" must now check
  `compensation_phase`; `compensation_completed` still follows
  compensation. Pre-upgrade failures keep their recorded history; no
  retroactive re-ordering of past events is attempted.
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
| Secret values in variable rows (R1) | Variable values in `workflow_variables` are **secret-scanned at write** (`set_variable`): a secret-shaped value is refused with a safe error naming the variable, never the value, and the write does not land. |
| Secret values in loop inputs/outputs | Loop item *keys* are stored, never payloads (§4.3). Per-iteration outputs go through the same output scan as step outputs. A loop whose item keys are secret-shaped is refused at loop entry. |
| Secret values in branch conditions | Conditions evaluate over values already in state (input / step outputs), which were scanned at entry. The branch-decision record stores the referenced **paths + value hash**, never values (§4.2). |
| Secret values in errors | Error *messages* are never copied into state rows; only `error_code` (a controlled enum string) is stored. Free-text messages go to audit, where the Phase 1 boundary rejects them if secret-shaped (and the row is dropped — the 177 `let _ =` sites mean the audit row is lost, not the state; the state keeps only the code). |
| Secret values in checkpoints / persisted state | The checkpoint snapshot is built from rows that have already passed the output scan. **R1:** the snapshot contains no values at all (§5.2), so the snapshot re-scan becomes a **structural assert on refs / hashes** — the writer verifies the snapshot holds only the allowed ref/hash/counter/position shape and refuses (audit, never truncate) any value-shaped field. The `$secretRef` refusal is still OD-6, unchanged (§2.6). |
| Secret values in recovery diagnostics | Recovery emits step keys, node paths, and error codes only — never values, payloads, or inputs. `resumed_after_restart` payloads carry counts and ids (existing pattern). |
| Secret values in audit and events | Unchanged Phase 1 rules: events carry ids/states/codes/counts only; audit goes through `validate_audit_content`. |
| Maintenance token (R4 — OD-18/OD-21) | In-memory only, never persisted to SQLite, never written to a log, never returned in any RPC response, never included in an audit row or event payload. Minted per engine spawn (32-byte CSPRNG) and delivered via an inherited pipe (POSIX: extra stdio fd 3; Windows: inherited named-pipe server handle (R13) — full transport contract in §7.1, R5 Correction A, exact Windows contract specified in R6) — never via environment, never in any process environment. Rotated per launch; rotation = revocation. The token is not a secret *value* in state — it never enters any state row. |
| Audit rows (R3 — OD-19 target) | TODAY the audit row is outside the state tx (best-effort, silently dropped on refusal — §2.11). TARGET: every workflow audit row inside the same tx as its state transition, so a failed audit rolls the transition back. Audit content boundary unchanged (`validate_audit_content` rejects, never redacts). |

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
14. (R1; phase split R2 — OD-16, authorization R2 — OD-17, trust boundary
    corrected R3 — OD-18, §7.1) A lease that expires while the app is open is caught by the
    maintenance tick within ~60 s of expiry: the instance is classified by
    `recover_instances` without advancing, firing a timer, or dispatching
    the outbox; a tick failure is logged + audited and retried next tick,
    never aborting the engine. The tick + `workflow.recover` are Phase 2
    work (scheduled maintenance); the full lifecycle coordinator +
    scheduled execution are Phase 6. The tick path runs as actor
    `system:maintenance` under the new narrow permission
    `workflow:recover`, authenticated by the per-launch maintenance token
    (OD-18; transport corrected R4, R5 Correction A, exact Windows contract specified in R6 — OD-21: delivered via
    inherited pipe at spawn — POSIX fd 3, Windows inherited handle, §7.1 —
    never via environment): main holds the engine's
    stdio handles and the token, the engine verifies the token in memory,
    and the HTTP proxy refuses `workflow.recover` by method name.
15. (R1; fencing contract CORRECTED in R2 — doc D §6.3) Fencing rejects stale writes: a node claimed under generation N
    whose instance is re-claimed under generation N+1 has its outcome
    write rejected with `STALE_FENCE_REJECTED` — the write is not retried,
    the action is not re-executed, and the node goes to `state-check`.
    The rejection holds even when the reclaiming owner has not yet
    quarantined the node row: the completion write compares against the
    parent instance's CURRENT generation, not the node's own stamped
    fence. Renewal never bumps the generation; a same-token reclaim after
    expiry DOES bump it.
16. (R1; waiting-compensation wording CORRECTED in R4 — OD-20)
    Compensation interrupted by a crash resumes from
    `compensation_position` via `workflow.resume_compensation`; the
    instance is already `failed` before compensation starts. Waiting
    compensation is prohibited in v1: a compensation step returning
    `Waiting` is a step failure (`WAITING_COMPENSATION_UNSUPPORTED`),
    never a waiting node.
17. (R1) The snapshot rebuilds from rows with hash detection: corrupting
    `state_json` (or a `snapshot_hash` mismatch) triggers a rebuild from
    `workflow_exec_nodes` / `workflow_instance_inputs` /
    `workflow_variables`, never a reset or a restart from step zero.
18. (R1) Payload caps are refused with named errors, never silently
    truncated: instance input > 64 KiB, trigger envelope > 64 KiB inline
    (overflow → hash + archive ref), delegation > 16 KiB, single variable
    value > 4 KiB, variables scope total > 64 KiB; a snapshot over 128 KiB
    is an audited bug signal, never truncated.
19. (R4 — compensation on a terminal forward instance; waiting
    compensation PROHIBITED, OD-20; doc B §8 rules 2/2a/3, §6) Each
    scenario has an expected DURABLE result: (a) `wait.timer` in the
    compensation list → validation refuses it with `VALIDATION_FAILED`
    naming the step key; the definition is not saved; (b) `wait.signal`
    in the compensation list → same refusal, definition not saved; (c)
    `wait.window` in the compensation list → same refusal, definition
    not saved; (d) legacy definition with a `wait.*` step in the
    compensation list reaches dispatch → the step is recorded `failed`
    with error code `WAITING_COMPENSATION_UNSUPPORTED`, compensation
    continues with the remaining steps, and the phase ends `partial`
    with `failedSteps` recorded; (e) no compensation timer row is
    created for a refused wait — `workflow_timers` holds no row for the
    compensation step; (f) a signal on a failed instance is refused —
    `signal_instance` refuses terminal instances, no signal row is
    consumed, no state change; (g) crash during compensation —
    completed compensation steps stay `completed`,
    `compensation_position` points at the first uncompleted step, phase
    stays `running`, and recovery resumes via
    `workflow.resume_compensation` with no waiting node existing; (h)
    restart proves no waiting compensation node row exists — no
    `workflow_exec_nodes` row under `compensation.<key>` has status
    `waiting`, and no compensation timer/signal row exists; (i)
    unauthorized resume — `workflow.resume_compensation` without
    `workflow:manage` is refused with no write, and the refusal is
    audited; (j) forward execution attempted on a failed instance while
    compensation is pending → refused: `workflow.advance` on the
    `failed` instance returns current state, a timer for the terminal
    instance is silently marked fired/skipped, a signal is refused, and
    `checkStep` on a forward node of the terminal instance is refused
    with `VALIDATION_FAILED` — no forward node row moves; (k)
    compensation abandoned while `pending`/`running` —
    `workflow.abandon_compensation` (`workflow:manage`) moves the phase
    to `abandoned`, terminal, `status` stays `failed`; (l) resume after
    operator intervention — `needs_intervention → running` via
    `workflow.resume_compensation` after the blocker is resolved, and
    the phase completes (`completed`/`partial` per the outcome rule).
20. (R4 — maintenance authorization; §7.1, OD-18/OD-21) Each scenario
    has an expected DURABLE result: (a) authorized internal invocation
    — the 60 s tick calls `workflow.recover` with the per-launch token
    delivered via the inherited pipe at spawn (POSIX fd 3; Windows
    inherited handle — §7.1); the engine verifies
    it in memory and runs `recover_instances` (classify/quarantine
    only), audited as actor `system:maintenance`, source
    `maintenance_tick`; (b) missing token — a tick/on-demand call with
    no token is refused `PERMISSION_DENIED` (or
    `MAINTENANCE_TOKEN_INVALID`), no state change, denial audited; (c)
    invalid token — a wrong token is refused the same way, no state
    change, denial audited; (d) expired/replayed token — a token
    presented after an engine restart is refused (rotation =
    revocation); the tick must use the fresh token minted at the new
    spawn; (e) renderer attempts maintenance — a renderer call to
    `workflow.recover` is refused (method absent from the preload
    allow-list; main's IPC deny-list refuses it if invoked); no engine
    call, no state change, refusal audited; (f) preload attempts to
    forge maintenance identity — a preload-supplied `actor`/`principal`
    field is ignored by the engine (it trusts no caller-supplied actor
    field); without the token the call is refused; (g) HTTP client
    attempts maintenance — POST /api/rpc with `workflow.recover` is
    refused by the proxy with HTTP 403, no engine call, no state
    change; (h) HTTP client supplies forged principal fields — `actor:
    "system:maintenance"` or a `maintenanceToken` value in the JSON
    body is treated as ordinary params; the engine compares the
    dedicated token field against the in-memory token and refuses on
    mismatch, auditing the denied attempt; (i) external process invokes
    maintenance — a process writing to the engine's stdio without the
    token is refused `PERMISSION_DENIED` (or
    `MAINTENANCE_TOKEN_INVALID`), no state change, attempt audited; (j)
    passive observation — a same-account process inspecting
    `/proc/<pid>/environ` or `ps eww` finds no maintenance token (the
    token is never in any process environment, on either platform), and no
    child process inherits the token fd/handle; (k) maintenance principal
    attempts ordinary administrative operations —
    `system:maintenance` calling `workflow.advance`, `users.*`,
    `audit.*`, or any method other than `workflow.recover` is refused
    (it holds exactly `workflow:recover`), no state change; (l) restart
    invalidation — after an engine restart the old token is refused and
    the tick succeeds only with the fresh token minted at the new spawn;
    (m) unauthorized invocation has no side effect — every refused
    maintenance attempt above leaves no state change and no recovery
    side effect; (n) audit attribution — the tick path is audited as
    actor `system:maintenance` with the `maintenance_tick` marker, and
    the on-demand path as the Admin user's id;     (o) Windows transport and
    startup failure (R5, Correction A; exact contract specified in R6,
    named-pipe overlapped form R10/R11) —
    on Windows the token is delivered via the inherited named-pipe
    server handle (never argv/env); the handle value is passed as the first
    stdin line `HANDLE:<value>` before the JSON-RPC stream; the parent
    closes hWrite immediately after writing the 32 bytes (the close
    delivers the EOF the engine checks for — the R6 correction of the
    first draft, which wrongly kept hWrite open); the engine validates
    the handle type (`GetFileType` → `FILE_TYPE_PIPE`) and verifies EOF
        within the bounded token-read policy (R7: whole sequence 5 s;
    expiry → `TOKEN_READ_TIMEOUT`; R12 exact sequence asserted —
    stdin connection confirmation, `HANDLE:` line read/validation,
    token connection confirmation, token + EOF — with
    failure/timeout at each stage, deadline revalidated at every
    completion (`>=`, equality expired), late completion
    discarded); client/write ends
    are opened non-inheritable after spawn (§7.1 step 1, R10/R11);
    if the handle is
    missing, invalid, truncated, or unreadable, engine startup aborts
    before any RPC is served, no maintenance authority is established,
    and both pipe ends are closed; a fresh spawn mints a fresh token.
    The POSIX startup-failure case is the same: a missing, malformed,
    truncated, or unreadable fd 3 aborts startup the same way (§7.1).
21. (R3 — audit and transactions; doc D §7, OD-19) Each scenario has an
    expected DURABLE result: (a) state tx succeeds and audit fails —
    TARGET (OD-19): the audit row is inside the state tx, so the failed
    audit rolls the transition back and the operation fails visibly and
    retryably; TODAY (documented gap): the audit row is silently dropped
    and the transition commits — the test must assert the TARGET, and a
    separate test must assert today's gap is recorded, not hidden; (b)
    state tx fails and audit does not falsely claim success — no audit row
    claims the transition happened; the rollback removes the state change
    and (target) the audit row with it; (c) crash between state commit and
    separate audit persistence — TODAY: state+event durable, audit row
    missing, no reconstruction (documented gap); TARGET (OD-19):
    impossible, because the audit row is in the same tx as the state
    change; (d) repeated recovery — re-running `recover_instances` over
    already-recovered rows is a no-op: no duplicate state transitions, no
    duplicate `resumed_after_restart` events, no duplicate audit rows for
    the same recovery run (stable `recovery_run_id` in the audit reason
    correlates repeats); (e) duplicate recovery invocation — two
    concurrent/overlapping recovery passes cannot double-quarantine: the
    second pass finds the rows already `state-check` and emits nothing;
    (f) event intent and state commit atomicity — the outbox event and the
    state change commit or roll back together (verified today for
    workflow/ITSM/relay; the ECA `notification.sent` and check-run emits
    are documented best-effort exceptions); (g) compensation transition
    and audit failure — a compensation phase transition whose audit write
    fails behaves per (a): target rolls back, today drops the row
    (documented gap); (h) unauthorized operator action — a refused
    operator action (e.g. resume/abandon without `workflow:manage`) is
    refused with no write AND the refusal is audited where a session actor
    exists (denied-attempt audit row), per the defined security contract
    (§7.1, doc B §8 rule 1).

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
- **Fencing → Gate 2 boundary (R1):** Gate 1 fencing (§7) prevents a
  **double-WRITE** — a stale executor's conditional outcome write is
  rejected. It does **not** prevent a **double-EFFECT**: if two executors
  both called the external action (the first before its lease was
  reclaimed, the second after), only Gate 2's stable logical operation id
  can dedup the effect. The fence decides the write; Gate 2 decides
  whether the external effect may be treated as already applied. The
  state-check + Gate 2 reconciliation path is the only route from a
  rejected stale write to a resolved node.
- **Maintenance invoker (R1, phase split CORRECTED in R2 — OD-16,
  authorization CORRECTED in R3 — OD-18, §7.1):** the 60 s maintenance-recovery tick (§7,
  decision R1-1) is invoked by the Electron-main lifecycle coordinator.
  The **tick + `workflow.recover` are Phase 2 work** (scheduled
  *maintenance*: classify/quarantine only). What remains a **Phase 6**
  concern is the **full 14-point lifecycle coordinator** (approved record
  §3.2) and scheduled *execution* — timers, schedules, outbox dispatch,
  and the web invoker review. Gate 1 specifies the tick's contract
  (interval, in-flight guard, stop on before-quit, `workflow.recover`
  RPC) and its authorization (per-launch maintenance token delivered via inherited fd/pipe, OD-18/OD-21); it does not design the coordinator's implementation. The recovery
  guarantee exists from Phase 2; Phase 6 adds execution, not recovery.

## 13. What this gate deliberately does not decide

The open decisions — with recommendations, alternatives, risks, and approval
requirements — are in [doc E](gate-1-open-decisions.md) (OD-1–OD-10, plus
OD-11–OD-15 added in R1, OD-16–OD-17 added in R2, and OD-18–OD-19 added
in R3, and OD-20–OD-21 added in R4 (waiting-compensation prohibition;
fd/pipe maintenance token transport) in doc E — cross-reference them;
this document does not duplicate their text). The
most consequential: the parallel execution mode (interleaved is recommended,
§4.4), the loop failure policy (fail-fast, §4.3), the instance-lease
mechanism (§7), whether to extend `workflow_steps` or create
`workflow_exec_nodes` (new table recommended, §5.1), and the `$secretRef`
dispatch-time refusal (§2.6). None of these blocks the architecture's
coherence: each is a bounded choice inside the model defined here.