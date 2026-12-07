# Gate 1 — State Machines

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


> **Gate 1 Revision 8 (R8) — Windows transport correction completion (reader-thread token read, complete stdio/token allowlist, whole-handshake 5 s bound, NB-1 decided, OD-22 detection) + metadata corrections, 2026-12-05.**
> Scope: design and research only. No implementation is authorized by this
> document. No source code, migration, database, or other file was modified
> by this revision. R8 was committed as `240a3bd` and pushed 2026-12-05 (the R8 work itself made no commit or push).
> Phase 1 baseline commit: `229db2f` ("Automation Studio Phase 1", issue #26).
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
> **Code-inspection baseline:** the engine code verified in §1 was inspected
> at `e4f0f99`; no engine code changed between `e4f0f99` and `54239a9` — the
> range contains only documentation commits (verified by
> `git log e4f0f99..54239a9`: `f9aa7d1`, `ef6ca6e`, `1598b64`, `08435a3`,
> `8542131`, `f15d1f9`, `e580460`, `38b00d6`, `3a504c0`, `54239a9`), so the file:line evidence stands.
> The R4 claim that the five documents were "uncommitted working-tree
> changes" with "no commit or push" is corrected here: R4 was committed as
> `08435a3` and pushed 2026-12-04. The R5 claim that the five documents
> were "uncommitted working-tree changes" with "no commit or push" is
> likewise corrected here: R5 was committed as `8542131` and pushed
> 2026-12-04. The R5 revisions in this file are committed at `8542131`.
> The R7 claim that the five documents were "uncommitted working-tree changes"
> with "no commit or push" is likewise corrected here: R7 was committed as
> `54239a9` and pushed 2026-12-04. The R7 revisions in this file are committed at
> `54239a9`.
>
> Verified-vs-proposed: behaviour marked "Today" was verified in the code
> at `e4f0f99` (no engine code changed between `e4f0f99` and `1598b64` —
> those three commits contain only these five documents); everything marked "NEW"
> or "proposed" is design, not built behaviour. Where R0 contradicted the
> verified code or itself, R1 corrects it — notably compensation ordering
> (§1 I-6, §6) and the withdrawn `engine_version INTEGER DEFAULT 24`
> proposal (see §1 I-1; the R0 column is replaced by `interpreter_version`
> TEXT and `engine_build` TEXT). Where R2 contradicted itself or the code,
> R3 corrects it — notably the terminal-state rules (§8 rules 2/2a/3), the
> maintenance trust boundary (doc A §7, doc E OD-18), and the audit
> durability contract (OD-19, §0, doc D §7). Where R3 contradicted the
> verified code or itself, R4 corrects it — notably **waiting compensation
> is PROHIBITED in v1** (D-R4-1; §1 I-6, §2 S-4/S-9, §6, §8 rule 2a),
> **the maintenance token transport is an inherited file descriptor /
> pipe, not an environment variable** (D-R4-2; §7, doc E OD-21), and the
> **compensation phase transition set is now fully enumerated with no
> wildcard** (D-R4-3; §6, §8 rule 2a, doc E OD-20/OD-21).
>
> **R4 correction record (this document).** (1) Waiting compensation
> prohibited (D-R4-1): `validate_steps` refuses `wait.signal`,
> `wait.timer`, `wait.window` in the compensation list at validation time
> (`VALIDATION_FAILED`, definition not saved); at dispatch,
> `run_compensation` treats a `Waiting` return from a compensation step
> as a step failure with error code `WAITING_COMPENSATION_UNSUPPORTED`
> (step recorded failed in `failedSteps`, compensation continues, phase
> outcome follows the existing rule). Compensation node states are
> `pending` / `running` / `completed` / `failed` / `skipped` — never
> `waiting`. (2) Maintenance token transport (D-R4-2): inherited fd/pipe
> (fd 3); env-var transport rejected; see §7 for the 8-actor threat model
> and residual risks. The R3 claims that the token "never leaves main's
> and the engine's memory" and that disk/log exfiltration is "impossible
> by construction" are WITHDRAWN as stated for env transport and replaced
> by the precise claims in §7. (3) Enumerated transitions (D-R4-3): the
> wildcard `phase * → needs_intervention` and `phase *` sources are
> removed everywhere; §6 now carries the full transition table (every
> transition with source, destination, trigger, principal, preconditions,
> durable DB changes, audit event, outbox event, recovery and idempotency
> behaviour), including the `not_started → failed` row R3 omitted;
> `not_started` is INITIAL, not terminal; terminal phases are
> `completed`, `partial`, `failed`, `abandoned`; cancel of a limbo
> instance is an ordinary FORWARD cancel, not a rule-2a transition.
> (4) New open decisions OD-20 (waiting compensation prohibited) and
> OD-21 (fd/pipe token transport), added in R4 as BLOCKING — both APPROVED in R5 (APPROVED — PROJECT OWNER DECISION) — full text in doc E; the exact Windows contract is specified in R6 (doc A §7.1).
>
> **R6 correction record (this document, 2026-12-04).** Design only — no implementation is authorized, and R6 does not approve Gate 1. (1) Metadata: inspection HEAD `e580460`, R5 committed as `8542131` and pushed 2026-12-04 (the R5 "uncommitted working-tree changes / no commit or push" claim is corrected). (2) Windows transport summary (§7): the handle value is passed as the first stdin line `HANDLE:<value>` before the JSON-RPC stream, the parent closes `hWrite` immediately after writing, `CreatePipe` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` — the exact contract is in doc A §7.1 (R6); the R5 "startup parameter" deferral is withdrawn.

**R7 correction record (this document, 2026-12-04).** Design only — no implementation is authorized, and R7 does not approve Gate 1. (1) Metadata: inspection HEAD `3a504c0`, R6 committed as `3a504c0` and pushed 2026-12-04 (the R6 "uncommitted working-tree changes / no commit or push" claim is corrected). (2) Windows transport summary (§7): `CreatePipe` makes both ends inheritable initially — main clears `HANDLE_FLAG_INHERIT` on the write handle with `SetHandleInformation`, aborting on failure (R7); the engine validates the handle type (`GetFileType` → `FILE_TYPE_PIPE`) and verifies EOF within the bounded token-read policy (5 s, `TOKEN_READ_TIMEOUT`); the full contract is in doc A §7.1 (R7). (3) New open decision OD-22 (unexpected inherited handle: abort vs warn) is recorded in doc E.

**R8 correction record (this document, 2026-12-05).** Design only — no implementation is authorized, and R8 does not approve Gate 1. (1) Metadata: inspection HEAD `54239a9`, R7 committed as `54239a9` and pushed 2026-12-04 (the R7 "uncommitted working-tree changes / no commit or push" claim is corrected). (2) Windows transport summary (§7): overlapped I/O withdrawn — the token read is done on a dedicated reader thread with `WaitForSingleObject` and the full cancellation contract (R8); the allowlist is completed to `{ hStdInput, hStdOutput, hStdError, hRead }` with an exact per-handle inheritance table — stdio handles must be BOTH listed in `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` AND assigned via `STARTUPINFO` with `STARTF_USESTDHANDLES` (R8); the 5 s bound covers the WHOLE handshake — `HANDLE:` line + 32 bytes + EOF — one deadline, monotonic clock (R8); the bootstrap parser must not consume NDJSON bytes (R8); OD-22 detection is parent-side (R8); the full contract is in doc A §7.1 (R8). Follow-up `b65e65d` (2026-12-05, ChatGPT R8 re-review): the header now records R8 as committed as `240a3bd`.

> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> Companion to [A — Container-State and Recovery Contract](gate-1-container-state-and-recovery.md),
> [C — Execution-State Schema](gate-1-execution-state-schema.md),
> [D — Recovery Algorithm](gate-1-recovery-algorithm.md),
> [E — Open Decisions](gate-1-open-decisions.md).
>
> Baseline: repo `~/workspace/molecule`, branch `main`, HEAD `e580460` (R0 baseline `229db2f`; R1 `f9aa7d1`; R2 `ef6ca6e`; R3 `1598b64`; R4 `08435a3`; R5 `8542131`; code-inspection baseline `e4f0f99` — no engine code changed between `e4f0f99` and `e580460`), schema v24.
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

**Scope (R4, D-R4-1):** the `running → waiting` and `waiting →
completed` transitions in this diagram apply to FORWARD nodes only.
Compensation nodes never enter `waiting` — their transition set is
`pending → running → completed / failed / skipped` (§6, §8 rule 2a).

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
| `needs_intervention` | (CORRECTED — consolidated Phase 2–7 correction pass, 2026-12-04; dependency of B5 — see Gate 3 §3.1 and `phase-2-to-final-contract-matrix.md` §6.) Recovery found an unresumable structural inconsistency (e.g. missing definition version, corrupt node rows, or phase/node mismatch) — **or the instance failed while one or more forward nodes were `uncertain` or `state-check`.** In the second case compensation must not start until every such node is resolved through the resolution-only exception (rule 2b); when the last one resolves, the phase moves to `pending` in the same transaction. A `state-check` compensation node is NOT a trigger — it is operator-resolved via `checkStep` (doc D §3 step 6). |
| `abandoned` | Operator abandoned compensation via `workflow.abandon_compensation` (I-12) or via cancel of a limbo instance (I-7) |

### 1.2 Transition table

| # | From → To | Trigger | Preconditions | Persistent writes (one tx) | Audit / event | Recovery behaviour | Invalid transition |
|---|---|---|---|---|---|---|---|
| I-1 | — → `running` | `workflow.start`, outbox consumer `apply_event`, ECA `workflow.start` | Definition enabled, latest version loadable; trigger dedup `(definition_id, trigger_event_id)` not already present; delegation valid if supplied | Instance row INSERT (`status='running'`, `exec_state_version`, `interpreter_version` TEXT e.g. `1.0`, `engine_build` TEXT e.g. `0.1.0+1598b64`, owner lease); root container node row `pending`; `trigger_matched` + `started` events | Audit `workflow.instance.started` | If the INSERT tx rolls back, nothing exists; a redelivered trigger returns the existing instance (`trigger_skipped_duplicate`) | Duplicate trigger returns existing instance, not an error; disabled definition → `VALIDATION_FAILED` |
| I-2 | `running` → `waiting` | Leaf node enters `Waiting` (§3) | Node transition W-1/W-2/W-3 valid | Instance `status='waiting'`, `current_step=<nodePath>`; node row `waiting`; timer row if timer/window; `waiting` event | Audit `workflow.step.waiting` (via step outcome) | Cleanly waiting instances survive restart untouched (no stale lease) | — |
| I-3 | `waiting` → `running` | `workflow.signal`, `workflow.processTimers`, approval decision (Phase 3) | Waiting node exists and matches the signal/timer/decision; instance not terminal | Node row `completed` (or next branch); instance `status='running'`; `signal_received` / `timer_fired` event; advance resumes | Audit per signal/timer/decision | A signal for a non-waiting instance is refused; a timer for a terminal instance is silently marked fired and skipped (existing behaviour, `workflow.rs:3060-3066`) | Signal for terminal/non-waiting instance → `VALIDATION_FAILED` |
| I-4 | `running` → `running` (position advanced) | Step/container completion | Child completed; parent position advance valid | Child node `completed` + parent `nextChildIndex` + `executed_steps` + snapshot + `step_completed` event, one tx | Audit `workflow.step.completed` | Crash before commit → child stays `running` → `state-check` (§7) | — |
| I-5 | `running`/`waiting` → `completed` | Root container completed | All root children terminal `completed`/`skipped`; no uncertain nodes | Instance `status='completed'`, `completed_at`; `completed` event | Audit `workflow.instance.completed` | A completed instance is never re-advanced; a second `advance` returns current state | `advance` on terminal instance returns current state, not an error (existing behaviour) |
| I-6 | `running`/`waiting` → `failed` | Step failed, attempts exhausted; or `checkStep` failed; or condition/loop limit exceeded | Instance not already terminal | **Failed FIRST, then compensation (R1 — deliberate change from today, and correction of the R0 self-contradiction: doc A §4.6 said compensation "runs after the instance fails" while R0 I-6 said it "runs first").** One tx: instance `status='failed'`, `completed_at`, `compensation_phase='running'` (or `'not_started'` if the compensation list is empty) + `failed` event. **Exception (consolidated correction, 2026-12-04 — B5 dependency):** if one or more nodes are `uncertain` or `state-check` at failure time, `compensation_phase='needs_intervention'` instead, and compensation does not start until every such node is resolved (rule 2b). Compensation then executes as a POST-TERMINAL phase (§6) with durable node rows under `compensation.<key>`, in compensation-list declaration order (author-controlled). **Waiting compensation is PROHIBITED in v1 (R4, D-R4-1):** `validate_steps` refuses `wait.signal`, `wait.timer`, `wait.window` in the compensation list at validation time (`VALIDATION_FAILED` naming the step key; the definition is not saved), and at dispatch `run_compensation` treats a `Waiting` return from a compensation step as a step failure with error code `WAITING_COMPENSATION_UNSUPPORTED` — the step is recorded failed in `failedSteps`, compensation continues with the remaining steps, and the phase outcome follows the existing rule (no failed steps → `completed`; otherwise `partial`). A compensation step returning `Waiting` is never a waiting node: no compensation timer rows are created, no compensation signal is consumed, and no waiting compensation node exists. (Rationale, verified: the wait producer exists — `StepOutcome::Waiting`, `wait.signal`/`timer`/`window`, `workflow_timers`/`workflow_signals` tables — but every wait consumer assumes a non-terminal forward-waiting instance: `advance_instance` early-returns on terminal (`workflow.rs:2314-2316`), `processTimers` silently marks timers fired and skips terminal instances (`:3060-3066`), `signal_instance` refuses terminal instances (`:3569-3577`), `checkStep` refuses terminal instances and resolves only state-check nodes (`:3843-3862`). Supporting waiting compensation would require carving a compensation exception through all four guards plus a failed-instance wait/resume loop with no analogue in code.) Corrupt/unparseable definition at fail time → phase `failed` with `DEFINITION_UNAVAILABLE`, never silent empty compensation. `molecule.workflow.step_compensated` is emitted per compensation step completion | Audit `workflow.instance.failed` with error code | Failure is terminal and durable; recovery never retries a failed instance; recovery may complete an *interrupted* failure handling via I-11, and may resume interrupted compensation via `workflow.resume_compensation` (§6) | — |
| I-7 | `running`/`waiting` → `cancelled` | `workflow.cancel` (`workflow:manage`, reason 1–500 chars) | Instance not terminal | Instance `status='cancelled'`, `completed_at`; **all non-terminal node rows → `cancelled`** (NEW — closes the §A2.5 orphan gap); in-flight Relay jobs are *not* cancelled (their side effects are uncertain — see §7); `cancelled` event. **Limbo (R1): cancelling a limbo instance (`running` + exhausted failed step, compensation never ran — see I-11) sets `compensation_phase='abandoned'`. This is an ordinary FORWARD cancel on a non-terminal instance, NOT a rule-2a transition (R4): the limbo instance is `running`, so cancel applies to it exactly as to any non-terminal instance; it is listed here only because of its phase side effect.** Cancel refuses terminal instances, so it can never interrupt post-terminal compensation (§6); abandonment of a `failed` instance's compensation is via I-12, not cancel | Audit `workflow.instance.cancelled` with reason | Cancelled instances are excluded from recovery scans; their nodes are already terminal, so no stale lease can arise | Cancel on terminal instance → `VALIDATION_FAILED` |
| I-8 | `running`/`waiting` → (state-check condition) | Engine startup recovery | One or more nodes `running` with expired/absent lease | Affected nodes → `state-check`; `uncertainNodes` appended; `resumed_after_restart` event; audit | Audit `workflow.instance.resumed_after_restart` | Recovery is idempotent; a second run is a no-op | Recovery failure aborts engine startup (existing rule, `engine.rs:380`) |
| I-9 | (state-check) → `running` | `workflow.checkStep` outcome `completed` or `retry` | Operator (`workflow:manage`); node is `state-check`; outcome valid | Node → `completed` (with operator note in `output_ref`) or `pending` with `attempt=0`; `uncertainNodes` entry removed; `step_completed` / `step_retried` event; advance resumes | Audit `workflow.step.check` with operator + outcome + note | `retry` resets the attempt budget (existing behaviour) — the operator, not the engine, asserts re-execution is safe | `checkStep` on a non-`state-check` node → `VALIDATION_FAILED`; on a terminal instance's FORWARD node → `VALIDATION_FAILED` (compensation nodes excepted — §6, §8 rule 2a) |
| I-10 | (state-check) → `failed` | `workflow.checkStep` outcome `failed` | As I-9 | Node → `failed` (`STATE_CHECK_FAILED`); then I-6 (failed-first transition, then post-terminal compensation) | Audit as I-9 + `workflow.instance.failed` | — | As I-9 |
| I-11 | `running` → `failed` (recovery completes interrupted failure handling) | `recover_instances` (startup, maintenance tick, or `workflow.recover` RPC — §7) discovers a limbo instance: `running` + exhausted failed step + no failed transition | Instance `running`; a failed step has no attempts left (or the failure was otherwise terminal); no `failed` event/transition has been recorded | **One tx, local transition only — recovery executes nothing:** instance `status='failed'`, `completed_at`, `compensation_phase='pending'` + `failed` event. Compensation itself is NOT run by recovery; it is started afterwards by `workflow.resume_compensation` (§6) or abandoned via I-12 | Audit `workflow.instance.failed` (recovery-completed) + `failed` event | This is the ONLY failure transition recovery may perform; it closes the verified R0 limbo (today a crash mid-compensation leaves the instance `running` with an exhausted failed step, no compensation record, and `advance_instance` returning early — stuck forever). Idempotent: a second recovery pass sees a `failed` instance and does nothing | Recovery never advances, never fires timers, never dispatches the outbox (doc D) |
| I-12 | `failed` → `failed` (phase → `abandoned`) | `workflow.abandon_compensation` (NEW proposed RPC, `workflow:manage`) | Instance `failed`; `compensation_phase` in (`pending`, `running`, `needs_intervention`) | `compensation_phase='abandoned'` (+ `compensation_abandoned` event + audit); instance stays `failed`; any non-terminal compensation node rows → `cancelled` | Audit `workflow.compensation.abandoned` with operator + reason | Abandonment is terminal for the phase; recovery leaves `abandoned` phases untouched | On a non-`failed` instance, or a phase already terminal (`completed`/`partial`/`failed`/`abandoned`) → `VALIDATION_FAILED`. (`not_started` is NOT in that list: it is INITIAL, not terminal — a `failed` instance with an empty compensation list has phase `not_started` and there is nothing to abandon, so abandoning it is also refused with `VALIDATION_FAILED`, but for that reason, not because the phase is terminal.) |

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

**Scope (R4, D-R4-1):** the `running → waiting` and `waiting →
completed` transitions in this diagram apply to FORWARD nodes only.
Compensation nodes never enter `waiting` — their transition set is
`pending → running → completed / failed / skipped` (§6, §8 rule 2a).

### 2.2 Transition table

| # | From → To | Trigger | Preconditions | Persistent writes (one tx) | Audit / event | Recovery behaviour | Invalid transition |
|---|---|---|---|---|---|---|---|
| S-1 | — → `pending` | Advance selects the node | Node is the next executable child; no row exists yet for its path | INSERT node row (`status='pending'`, `attempt=0`, `max_attempts` from definition) | — (no event for row creation) | `UNIQUE (instance_id, node_path)` rejects a double insert | Second insert for the same path → constraint error, no duplicate execution |
| S-2 | `pending`/`failed` → `running` | Advance locks the node | Node is next; if `failed`, `attempt < max_attempts` and `now >= next_attempt_at`; lease unheld or expired | **Conditional claim (R1 — replaces the R0 unconditional lock UPDATE, which had no `WHERE` status guard, `workflow.rs:2403-2420`; fence CORRECTED in R2, doc D §6.3):** `UPDATE workflow_exec_nodes SET status='running', locked_by=:owner_token, lease_expires_at=:now+300s, fence_generation=(SELECT owner_generation FROM workflow_instances WHERE id=:instance_id) WHERE id=:node AND status IN ('pending','failed') AND (locked_by IS NULL OR lease_expires_at < :now) AND (SELECT owner_token FROM workflow_instances WHERE id=:instance_id) = :owner_token`; `attempt=attempt+1`, `idempotency_key="wf-step:{instance}:{step}:{attempt}"` (per-attempt, existing scheme; Gate 2 adds a stable logical-operation key), `error_code=NULL`; instance `status='running'`; `step_started` event. `locked_by` is the engine's owner token (UUID minted per `Engine::open`, persisted in settings) — NOT the static string `"system:workflow"`. **0 rows matched → the node is owned by another live process → abort the advance (do not force the lock).** Generation bumps if and only if a claim commits while the previous lease was lapsed or absent (R2 definition of "ownership change" — a same-token reclaim after expiry DOES bump), NEVER on renewal | Audit on failure paths only | A crash after this tx leaves `running` + lease → §7 | Locking a `waiting`/`completed`/`state-check` node → refused by the next-step scan (advance never selects them); a claim matching 0 rows → abort, never forced |
| S-3 | `running` → `completed` | Action returns `Completed` | Action executed without error | **Conditional outcome write (R1; fence CORRECTED in R2 — doc D §6.3):** `UPDATE workflow_exec_nodes SET status='completed', locked_by=NULL, lease_expires_at=NULL, output_ref=<detail ≤4000 chars, secret-scanned> (NEW: scan + cap) ... WHERE id=:node AND locked_by=:mine AND fence_generation=(SELECT owner_generation FROM workflow_instances WHERE id=:instance_id)`; parent position advanced; `executed_steps` incremented; snapshot; `step_completed` event — one tx. **0 rows matched → `STALE_FENCE_REJECTED`: do NOT retry the write, do NOT re-execute the action; audit; return an error** (the lock was reclaimed meanwhile — the effect is uncertain → `state-check` + Gate 2 reconciliation) | Audit `workflow.step.completed` | Crash before this tx → node stays `running` → `state-check` | Stale fence (0 rows) → `STALE_FENCE_REJECTED`, never retried or forced (§8) |
| S-4 | `running` → `waiting` | Action returns `Waiting` | Kind is `timer`/`signal`/`window`/`approval`; **FORWARD nodes only (R4, D-R4-1) — a compensation node never enters `waiting`: a `Waiting` return from a compensation step is a step failure (`WAITING_COMPENSATION_UNSUPPORTED`, §1 I-6), never this transition** | Timer row if timer/window (same tx); node `waiting`, lease cleared; instance `waiting`; `waiting` event. **Conditional write (R2 — doc D §6.3):** same parent-generation pattern as S-3 — 0 rows → `STALE_FENCE_REJECTED`, no retry, no re-execution | Audit as S-3 | Waiting nodes have no lease, so recovery leaves them untouched | — |
| S-5 | `running` → `failed` (retryable) | Action returns `Failed{retryable:true}` | `attempt < max_attempts` | **Conditional outcome write (R1; fence CORRECTED in R2 — doc D §6.3), same pattern as S-3:** `UPDATE ... SET status='failed', locked_by=NULL, lease_expires_at=NULL, next_attempt_at=now+2^(attempt-1)s` (cap 60 s), `error_code` ... `WHERE id=:node AND locked_by=:mine AND fence_generation=(SELECT owner_generation FROM workflow_instances WHERE id=:instance_id)`; `step_failed` + `step_retried` events. **0 rows → `STALE_FENCE_REJECTED` (no retry, no re-execution, audit, error)** | Audit `workflow.step.failed` with code + message (message gated by the audit boundary) | Retry happens only on a later explicit advance; no auto-drive | Non-retryable error codes (`ValidationFailed`, `PermissionDenied`, `UnsupportedCapability`, `Conflict`) never take this transition; stale fence → `STALE_FENCE_REJECTED` |
| S-6 | `running` → `failed` (terminal) | Action returns `Failed{retryable:false}` or attempts exhausted | — | **Conditional outcome write (R1; fence CORRECTED in R2 — doc D §6.3), same pattern as S-3:** `UPDATE ... SET status='failed', locked_by=NULL, lease_expires_at=NULL, error_code` ... `WHERE id=:node AND locked_by=:mine AND fence_generation=(SELECT owner_generation FROM workflow_instances WHERE id=:instance_id)`; `step_failed` event; then §1 I-6 (failed FIRST, then post-terminal compensation). **0 rows → `STALE_FENCE_REJECTED` (no retry, no re-execution, audit, error); the instance does NOT fail on a stale fence** | Audit as S-5 | Terminal for the node; the instance fails (failed-first, then compensation — §1 I-6) | Stale fence → `STALE_FENCE_REJECTED`; the instance must not be failed by an executor that no longer owns the node |
| S-7 | `running` → `state-check` | Startup recovery | Lease expired or absent | UPDATE row: `status='state-check'`, lease cleared; `uncertainNodes` appended; `resumed_after_restart` event | Audit `workflow.instance.resumed_after_restart` | Never auto-retried; only `checkStep` resolves it | A live lease is never pre-empted |
| S-8 | `state-check` → `completed` / `failed` / `pending` | `workflow.checkStep` | See §1 I-9/I-10 | As §1 I-9/I-10 | Audit `workflow.step.check` | `completed` asserts the effect landed (operator's assertion, recorded with the operator's id); `retry` asserts re-execution is safe | Outcome outside {`completed`,`failed`,`retry`} → `VALIDATION_FAILED` |
| S-9 | `waiting` → `completed` | Wait resolved (§1 I-3) | **FORWARD nodes only (R4, D-R4-1) — compensation nodes never enter `waiting`, so there is no waiting compensation node to resolve**; signal name / timer / decision matches the waiting node | Node `completed` with `output_ref` detail; `signal_received` / `timer_fired` event; advance resumes | Audit per resolver | A wait resolved after its instance was cancelled is ignored (node already `cancelled`) | Resolving a node that is not `waiting` → `VALIDATION_FAILED` |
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
| `not_started` | Instance has not failed, or failed with an empty compensation list. INITIAL — not terminal: it has outgoing transitions | → `running` (instance fails with a non-empty compensation list — the I-6 tx sets the phase directly); → `failed` (corrupt/unparseable definition at fail time, `DEFINITION_UNAVAILABLE` — the I-6 tx sets the phase directly) |
| `pending` | The failure handling has completed (instance already `failed`, `compensation_phase='pending'`) but compensation has not yet begun — e.g. recovery completed an interrupted failure handling into this phase via I-11 (doc D §3 step 5), or the instance failed with compensation outstanding and no operator has resumed it yet. NON-TERMINAL | → `running` (via `workflow.resume_compensation`); → `needs_intervention` (recovery finds an unresumable structural inconsistency, via the `workflow.recover` path); → `abandoned` (via `workflow.abandon_compensation`, I-12) |
| `running` | Compensation steps executing in compensation-list declaration order (author-controlled). NON-TERMINAL | → `completed` (all steps `completed`), → `partial` (≥1 step `failed`/refused — recorded, never silent), → `failed` (the phase itself could not run — definition unavailable, `DEFINITION_UNAVAILABLE`), → `needs_intervention` (recovery found an unresumable structural inconsistency, e.g. missing definition version, corrupt node rows, or phase/node mismatch — a `state-check` compensation node is NOT a trigger, it is operator-resolved via `checkStep`), → `abandoned` (via `workflow.abandon_compensation`, I-12) |
| `completed` | Every compensation step completed | TERMINAL; instance status is still `failed` |
| `partial` | ≥1 compensation step failed/refused; the rest completed | TERMINAL; instance status is still `failed`; `failedSteps` recorded |
| `failed` | The compensation phase itself could not run (e.g. definition version unavailable) | TERMINAL; instance status is still `failed` |
| `needs_intervention` | Recovery found an inconsistency it cannot resume automatically. NON-TERMINAL | → `running` (via `workflow.resume_compensation` after the operator resolves the blocker), → `abandoned` (via `workflow.abandon_compensation`, I-12). Self-loop `needs_intervention → needs_intervention` is PROHIBITED; a repeated recovery on an already-`needs_intervention` phase is an idempotent no-op (no write, no new audit row) |
| `abandoned` | Operator abandoned compensation via `workflow.abandon_compensation` (I-12). A limbo instance cancelled via `workflow.cancel` (I-7) also lands here — that is an ordinary FORWARD cancel on a non-terminal instance, not a compensation transition | TERMINAL; instance status is still `failed` |

Rules: compensation steps are ordinary action nodes with node rows (NEW —
today they have none, §A2.5), one row per step under
`compensation.<key>`, executed in declaration order. `describe` shows the
phase + position + per-step rows. A crash mid-compensation resumes from
`compensation_position` (the first uncompleted compensation step) via
`workflow.resume_compensation` (NEW proposed RPC, `workflow:manage`).
A compensation step that is `state-check` after a crash is resolved by
the same `checkStep` path. **Waiting compensation is PROHIBITED in v1
(R4, D-R4-1):** `validate_steps` refuses `wait.signal`, `wait.timer`,
`wait.window` in the compensation list at validation time
(`VALIDATION_FAILED` naming the step key; the definition is not saved),
and at dispatch `run_compensation` treats a `Waiting` return from a
compensation step as a step failure with error code
`WAITING_COMPENSATION_UNSUPPORTED` — the step is recorded failed in
`failedSteps`, compensation continues with the remaining steps, and the
phase outcome follows the existing rule (no failed steps → `completed`;
otherwise `partial`). No compensation timer rows are created, no
compensation signal is consumed, and no waiting compensation node exists;
a compensation timer/signal can therefore never resume forward execution,
and `processTimers`/`signal_instance` terminal behaviour is unchanged.
`human.task` already fails (`UNSUPPORTED_CAPABILITY` → `partial`);
`wait_approval` does not exist in the engine. Recovery after a crash
during compensation discovers the phase `pending`/`running` and resumes
via `resume_compensation`; there is no waiting node to resume.
Corrupt/unparseable definition at fail time → phase `failed` with
`DEFINITION_UNAVAILABLE`, never silent empty compensation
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
enumerated set in the full transition table below and in §8 rule 2a —
nothing else. There is no wildcard source: every transition names its
source phase(s) explicitly. Compensation node transitions are
`pending → running → completed / failed / skipped` under
`compensation.<key>` (engine-executed during `resume_compensation`) —
compensation nodes NEVER enter `waiting` (R4, D-R4-1) — plus `checkStep`
on a `state-check` compensation node (`workflow:manage`). Cancel of a
limbo instance is NOT in this table: it is an ordinary FORWARD cancel on
a non-terminal (`running`) instance (I-7), not a rule-2a transition.
Compensation progress commits one transaction per compensation step (node completion +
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

### 6.1 Full compensation-phase transition table (R4, D-R4-3)

Every transition carries source, destination, trigger, authorized
principal, preconditions, durable DB changes, audit event, outbox event
(if applicable), recovery behaviour, and idempotency behaviour. This
table is exhaustive for `compensation_phase`: any transition not listed
here is refused with no write (§8 rule 1). Terminal phases —
`completed`, `partial`, `failed`, `abandoned` — are immutable and have NO
outgoing transitions. `not_started` is INITIAL, not terminal.
`pending`, `running`, `needs_intervention` are non-terminal.

| # | From → To | Trigger | Authorized principal | Preconditions | Durable DB changes (one tx) | Audit event | Outbox event | Recovery behaviour | Idempotency behaviour |
|---|---|---|---|---|---|---|---|---|---|
| P-1 | `not_started` → `running` | Instance fails with a non-empty compensation list (§1 I-6) | Engine (fail path) | Instance `running`/`waiting`, not already terminal; compensation list non-empty and parseable | `status='failed'`, `completed_at`, `compensation_phase='running'`, `compensation_position=0` | `workflow.instance.failed` | `failed` | If the tx rolls back, the instance is not failed and failure handling is retried by recovery via I-11 | Re-running I-6 on an already-`failed` instance is a no-op (instance already terminal) |
| P-2 | `not_started` → `failed` | Instance fails and the definition is corrupt/unparseable at fail time (§1 I-6) | Engine (fail path) | Instance not already terminal; definition corrupt/unparseable | `status='failed'`, `completed_at`, `compensation_phase='failed'` | `workflow.instance.failed` with `DEFINITION_UNAVAILABLE` | `failed` | Phase `failed` is terminal; recovery leaves it untouched | As P-1 |
| P-3 | `pending` → `running` | `workflow.resume_compensation` (NEW proposed RPC) | Operator, `workflow:manage` | Instance `failed`; phase `pending` | `compensation_phase='running'`; first uncompleted compensation node claimed (`pending → running`) in the same tx | `workflow.compensation.started` (proposed, doc D §7) | `compensation_started` (proposed) | Crash after the tx → phase `running`, discovered by the recovery query and resumable via `resume_compensation` | Repeat call while already `running` returns current state, no write, no new audit row |
| P-4 | `pending` → `needs_intervention` | Recovery finds an unresumable structural inconsistency (e.g. missing definition version, corrupt node rows, or phase/node mismatch — a `state-check` compensation node is NOT a trigger, it is operator-resolved via `checkStep`) | Recovery via the `workflow.recover` path (`workflow:recover`; tick-path actor `system:maintenance`, on-demand actor the Admin user's id) | Instance `failed`; phase `pending`; inconsistency found that recovery cannot resume automatically | `compensation_phase='needs_intervention'` | `workflow.compensation.needs_intervention` (proposed) | `compensation_needs_intervention` (proposed) | Recovery classifies and does NOT execute; operator resolves the blocker, then `resume_compensation` (P-7) | A repeated recovery pass on an already-`needs_intervention` phase is an idempotent no-op (no write, no new audit row) |
| P-5 | `pending` → `abandoned` | `workflow.abandon_compensation` (§1 I-12) | Operator, `workflow:manage` | Instance `failed`; phase `pending` | `compensation_phase='abandoned'`; any non-terminal compensation node rows → `cancelled` | `workflow.compensation.abandoned` with operator + reason | `compensation_abandoned` | Phase `abandoned` is terminal; recovery leaves it untouched | Repeat abandon on `abandoned` = idempotent no-op success (no write, no new audit row, returns current state) |
| P-6 | `running` → `completed` | Compensation list completes with all steps `completed` | Engine (during `resume_compensation`) | Instance `failed`; phase `running`; every compensation step terminal `completed` | `compensation_phase='completed'` | `workflow.compensation.completed` (proposed) | `compensation_completed` (proposed) | Terminal; recovery leaves it untouched | N/A (terminal) |
| P-7 | `running` → `partial` | Compensation list completes with ≥1 step `failed`/refused | Engine (during `resume_compensation`) | Instance `failed`; phase `running`; ≥1 compensation step `failed` (incl. `WAITING_COMPENSATION_UNSUPPORTED`), the rest `completed` | `compensation_phase='partial'`; `failedSteps` recorded | `workflow.compensation.completed` with `failedSteps` (proposed) | `compensation_completed` (proposed) | Terminal; recovery leaves it untouched | N/A (terminal) |
| P-8 | `running` → `failed` | Compensation list completes but the phase itself could not run (definition unavailable) | Engine (during `resume_compensation`) | Instance `failed`; phase `running`; definition version unavailable (`DEFINITION_UNAVAILABLE`) | `compensation_phase='failed'` | `workflow.compensation.failed` (proposed) | `compensation_failed` (proposed) | Terminal; recovery leaves it untouched | N/A (terminal) |
| P-9 | `running` → `needs_intervention` | Recovery finds an unresumable structural inconsistency | Recovery via the `workflow.recover` path (`workflow:recover`; tick-path actor `system:maintenance`, on-demand actor the Admin user's id) | Instance `failed`; phase `running`; inconsistency found that recovery cannot resume automatically | `compensation_phase='needs_intervention'` | `workflow.compensation.needs_intervention` (proposed) | `compensation_needs_intervention` (proposed) | As P-4 | As P-4 |
| P-10 | `running` → `abandoned` | `workflow.abandon_compensation` (§1 I-12) | Operator, `workflow:manage` | Instance `failed`; phase `running` | `compensation_phase='abandoned'`; any non-terminal compensation node rows → `cancelled` | `workflow.compensation.abandoned` with operator + reason | `compensation_abandoned` | Terminal; recovery leaves it untouched | Repeat abandon on `abandoned` = idempotent no-op success (no write, no new audit row, returns current state) |
| P-11 | `needs_intervention` → `running` | `workflow.resume_compensation` after the operator resolves the blocker | Operator, `workflow:manage` | Instance `failed`; phase `needs_intervention`; blocker resolved by the operator | `compensation_phase='running'`; next uncompleted compensation node claimed in the same tx | `workflow.compensation.started` (proposed, resumed) | `compensation_started` (proposed) | Crash after the tx → phase `running`, resumable via `resume_compensation` | Repeat call while already `running` returns current state, no write, no new audit row |
| P-12 | `needs_intervention` → `abandoned` | `workflow.abandon_compensation` (§1 I-12) | Operator, `workflow:manage` | Instance `failed`; phase `needs_intervention` | `compensation_phase='abandoned'`; any non-terminal compensation node rows → `cancelled` | `workflow.compensation.abandoned` with operator + reason | `compensation_abandoned` | Terminal; recovery leaves it untouched | Repeat abandon on `abandoned` = idempotent no-op success (no write, no new audit row, returns current state) |
| P-13 | (limbo) `running` instance + no phase → `failed` + `pending` | `recover_instances` completes interrupted failure handling (§1 I-11) | Recovery via the `workflow.recover` path (`workflow:recover`; tick-path actor `system:maintenance`, on-demand actor the Admin user's id) | Instance `running` with an exhausted failed step and no `failed` transition recorded | One tx, local transition only — recovery executes nothing: `status='failed'`, `completed_at`, `compensation_phase='pending'` | `workflow.instance.failed` (recovery-completed) | `failed` | This is the ONLY failure transition recovery may perform | A second recovery pass sees a `failed` instance and does nothing |
| P-14 | (limbo) `running` instance → `cancelled` + phase `abandoned` | `workflow.cancel` of a limbo instance (§1 I-7) | Operator, `workflow:manage` | Instance `running` (limbo: exhausted failed step, compensation never ran); instance not terminal | `status='cancelled'`, `completed_at`, `compensation_phase='abandoned'`; all non-terminal node rows → `cancelled` | `workflow.instance.cancelled` with reason | `cancelled` | Cancelled instances are excluded from recovery scans | Cancel on a terminal instance → `VALIDATION_FAILED`. NOTE: this is an ordinary FORWARD cancel on a non-terminal instance, NOT a rule-2a transition |

**Compensation node transitions (R4, D-R4-1/D-R4-3):** under path
`compensation.<key>`, a compensation node moves `pending → running →
completed / failed / skipped` only. There is NO `waiting` node state and
NO `waiting → completed` transition for compensation nodes. A `Waiting`
return from a compensation step is a step failure
(`WAITING_COMPENSATION_UNSUPPORTED`, §1 I-6). A `state-check`
compensation node is resolved by `checkStep` (`workflow:manage`) to
`completed` / `failed` / `pending` (attempt reset), exactly as §1 I-9/I-10.

**Rejected transitions (explicit, R4):** `completed` / `partial` /
`failed` / `abandoned → needs_intervention` — REJECTED (terminal phases
are immutable; rule 1 refuses them with no write). `completed` /
`partial` / `failed` / `abandoned → running` — REJECTED (no reopening a
terminal compensation phase). `failed → running` (phase-level retry) —
REJECTED: no operator retry policy is defined in v1 (recorded as a
possible future decision; doc E). `needs_intervention →
needs_intervention` self-loop — PROHIBITED; a repeated recovery on an
already-`needs_intervention` phase is an idempotent no-op (no write, no
new audit row). A repeated terminal transition (e.g. abandon on
`abandoned`) is an idempotent no-op success: no write, no new audit row,
returns current state. Concurrent terminal transitions are serialized by
the single-threaded engine + one tx. Remediation after a terminal outcome
uses a SEPARATE remediation/follow-up record (a new workflow instance or
an incident); never rewrite `compensation_phase`, never reopen a
`completed`/`abandoned` compensation, and never restart forward execution
as a workaround.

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
| `maintaining` | **Maintenance tick pass (NEW, R1; authorization R2 — OD-17, refined R3 — OD-18):** the Electron-main lifecycle coordinator ticks every 60 s while the app is open and the engine is healthy, with an in-flight guard (skip if the previous tick has not returned), stopped on before-quit, calling the NEW proposed RPC `workflow.recover` (new narrow permission `workflow:recover`, Admin role only; tick path actor `system:maintenance`). **The local-process trust boundary is NOT an engine-side caller check** (R3, verified: `main.rs` performs no authentication and dispatch receives no caller identity — the engine cannot distinguish an Electron caller from any other stdio caller). The boundary is enforced by (a) Electron main as sole holder of the engine's stdio handles, (b) a per-launch maintenance token (OD-18, transport OD-21, R4, corrected R5 — Correction A) delivered over an INHERITED PIPE — see "Maintenance token transport (R4, corrected R5)" below — that the engine verifies in memory and that the renderer/preload/HTTP paths never receive, and (c) the HTTP proxy refusing `workflow.recover` (and any maintenance method) by method name. Also entered by an on-demand `workflow.recover` RPC (logged-in Admin session; audit actor is the Admin's user id). Runs the SAME `recover_instances` algorithm as startup recovery (quarantine + classify only, never advance — see below) | → `idle` (pass complete) or → `failed` (pass failure — logged + audited, retried next tick, engine keeps running) |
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

**Maintenance token transport (R4, corrected R5 — Correction A, exact Windows contract specified in R6, transport corrections in R7 and R8;
D-R4-2; OD-21, APPROVED in R5).** The v1 transport is an INHERITED PIPE.
Environment-variable transport is REJECTED for the token. **POSIX
lifecycle (full contract: doc A §7.1):** (1) Electron main generates
the 32-byte CSPRNG token at engine spawn; (2) main creates a dedicated
anonymous pipe, both ends close-on-exec; (3) the read end is inherited
by the engine as an extra stdio fd (fd 3), arranged explicitly in the
spawn configuration; (4) main writes exactly 32 bytes, exactly once;
(5) main closes its write end immediately after the write and its own
read-end copy after spawn; (6) the engine reads fd 3 in a loop until
exactly 32 bytes are accumulated — short/interrupted reads retried,
end-of-file expected after the 32nd byte (bounded in time, R7: whole
sequence 5 s; R8: the 5 s bound covers the WHOLE handshake — 32-byte
token + EOF — one deadline, monotonic clock; expiry aborts startup with
`TOKEN_READ_TIMEOUT`), any extra
byte is a
malformed / duplicate delivery; (7) the engine closes fd 3
immediately after reading, before spawning any child and before
serving RPCs; (8) the token is held in engine memory only; (9) the
engine does not pass fd 3 or the token to Python relay workers or any
other child (relay spawns use close-on-exec / explicit descriptor
lists); (10) startup fails closed — a missing, malformed, truncated,
or unreadable fd 3, or any read error, aborts startup before any RPC
is served, with no maintenance authority established and no retry of
delivery to the same process. Inheritance is a delivery mechanism, not
a security proof: the contract never assumes a descriptor remains
protected merely because it was originally inherited. **Windows
contract (full contract: doc A §7.1; exact contract specified in R6):** a Windows `HANDLE` is not
automatically equivalent to a POSIX file descriptor — handle values
are process-local, inheritance is opt-in per handle, and none of the
POSIX fd numbering (fd 3) applies. Main creates dedicated named pipes `FILE_FLAG_OVERLAPPED`
(R10; `CreatePipe` cannot request overlapped operation), random
per-launch names, current-user DACL, inheritable server/read ends;
client/write ends opened non-inheritable after spawn, both before
anything is written (R11); the child's
stdout/stderr handles ARE the write ends of the parent's
stdout/stderr pipes and MUST be inherited, per-handle table in doc A
§7.1 step 2); creates the
engine with an explicit inherit list `{ hStdInput, hStdOutput, hStdError, hRead }`
(`PROC_THREAD_ATTRIBUTE_HANDLE_LIST` via `STARTUPINFOEX` — R8: stdio
handles must be BOTH listed AND assigned via `STARTUPINFO` with
`STARTF_USESTDHANDLES`; the list is the complete inheritance boundary),
so unrelated handles are not inherited; passes the handle value to the
Rust engine as the first line of the child's stdin (`HANDLE:<value>`,
before the JSON-RPC stream — R6 exact contract; the R5 "startup
parameter" deferral is withdrawn — never token bytes, never in argv or
the environment); the engine validates the handle type (`GetFileType`
→ `FILE_TYPE_PIPE`, R7), reads the `HANDLE:` line, then exactly 32 bytes,
verifies EOF within the bounded policy (R7: whole sequence 5 s; R8: the
5 s bound covers the WHOLE handshake — `HANDLE:` line + 32 bytes + EOF —
one deadline, monotonic clock; expiry → `TOKEN_READ_TIMEOUT`; the read
is overlapped I/O on `FILE_FLAG_OVERLAPPED` named pipes with
targeted `CancelIoEx` and completion wait — R10, synchronous reader
thread withdrawn; R12 sequence: stdin connection confirmed via
overlapped `ConnectNamedPipe`, then `HANDLE:` line, then token
connection, then token + EOF, inside the same deadline,
deadline revalidated at every completion, immediate completion
consumes its byte count directly (`GetOverlappedResult`
pending-only), late completion discarded `TOKEN_READ_TIMEOUT`; the
bootstrap
parser must not consume NDJSON bytes, R8),
closes the handle immediately after reading (before any spawn or RPC),
spawns relay workers with inheritance disabled for the token handle,
fails closed on a missing/invalid/truncated/unreadable handle, and
both pipe ends are closed on startup failure — with main closing
`hWrite` immediately after writing, so the engine's EOF check succeeds
(R6 correction of the first draft). The cross-platform comparison
table is in doc A §7.1.
The token must NEVER be in any process environment, on either platform.
Threat model (8 actors): (1) renderer-controlled JS
— cannot obtain the token (no env, no fd, no IPC path; the IPC deny-list
refuses `workflow.recover` by method name). (2) Preload-exposed API
callers — same: not in the preload allow-list, no token. (3) Local HTTP
clients — the proxy denies `workflow.recover` by method name → 403, no
engine call; forged actor/token fields are ignored and the denial is
audited. (4) Other local processes under the same OS account — EXCLUDED
from protection against ACTIVE attack (ptrace, `/proc/<pid>/mem` memory
reads); PROTECTED against PASSIVE observation (no
`/proc/<pid>/environ` exposure, no `ps eww` exposure, no child-process
inheritance). (5) Other local OS users — protected. (6) Privileged OS
administrators / root / `CAP_SYS_PTRACE` — EXCLUDED. (7)
Malicious/compromised plugins/extensions running as the same user — same
as (4): excluded against active attack. (8) Remote network attackers —
OUT OF SCOPE (local-first app; the web server binding `0.0.0.0:8080` in
Docker is a separate deployment concern). Residual risks, stated
explicitly: core dumps may capture heap memory including the token —
deployment should disable/restrict core dumps for the engine
(documented, not guaranteed); a token holder within a launch can replay
it (bearer within one launch) — replay protection is launch scoping +
invalidation on restart, not per-call nonces (HMAC challenge/response is
deferred as future hardening, not v1). Token lifetime: exactly one engine
lifetime; rotation = revocation; engine restart re-establishes authority
(main mints a fresh token at spawn; the old token is refused after
restart). Principal: `system:maintenance`, exactly one permission
`workflow:recover` (new, Admin role only — OD-17 as before), exactly one
method `workflow.recover`; tick-path audit actor `system:maintenance`
(+ `maintenance_tick` marker); on-demand path audit actor = the Admin
user's id. No `workflow:manage` for maintenance. Failure behaviour:
missing/invalid/expired token → refused, no recovery side effect, denial
audited. WITHDRAWN (R4): the R3 claims that the token "never leaves
main's and the engine's memory" and that disk/log exfiltration is
"impossible by construction" as stated for env transport — replaced by
the precise claims above.

## 8. Invalid transitions — general rules

1. Any transition not listed in the tables above is refused with a
   validation error and **no write**. The refusal names the node path, the
   current status, and the attempted transition — never a secret value.
   (R4: rule 1 now actually covers `→ needs_intervention`, since the R3
   wildcard that listed every source has been removed — see §6.1 and rule
   2a.)
2. **Terminal FORWARD instances are inert.** Transitions on a terminal
   instance (`completed`/`failed`/`cancelled`) are refused, except reads
   (`describe`/`getInstance`/`listInstances`), the compensation
   exception in rule 2a, and the resolution-only exception in rule 2b. Forward execution cannot be restarted or advanced
   as ordinary workflow execution on a terminal instance: no `advance`, no
   timer firing, no signal consumption, no `checkStep` on a forward node.
   "No timer firing" means no step completion/advance: the existing
   behaviour where `processTimers` marks a due timer on a terminal
   instance fired=1 and skips it (`workflow.rs:3060-3066`) is preserved
   and is NOT a firing — it completes nothing and advances nothing.
   A `failed` instance may still have compensation work outstanding (§6),
   but the instance status stays `failed` while compensation runs —
   compensation never reopens the forward lifecycle.
2a. **Compensation exception — the ONLY exception to rule 2.** On a
   `failed` instance, and only while `compensation_phase` is `pending`,
   `running`, or `needs_intervention`, the following compensation
   transitions are permitted — and no others (full table with trigger,
   principal, preconditions, DB changes, audit/outbox events, recovery
   and idempotency behaviour: §6.1, P-1–P-14): (i) `compensation_phase`
   `pending → running` (operator `workflow.resume_compensation`,
   `workflow:manage`); (ii) compensation node `pending → running →
   completed / failed / skipped` under path `compensation.<key>`
   (executed by the engine during `resume_compensation`) — compensation
   nodes NEVER enter `waiting` (R4, D-R4-1); a `Waiting` return from a
   compensation step is a step failure (`WAITING_COMPENSATION_UNSUPPORTED`,
   §1 I-6); (iii) `compensation_phase` `running → completed / partial /
   failed` on completion of the compensation list; (iv)
   `compensation_phase` `pending → needs_intervention` and `running →
   needs_intervention` when recovery finds an inconsistency it cannot
   resume automatically (recovery via the `workflow.recover` path,
   `workflow:recover`; tick-path actor `system:maintenance`, on-demand
   actor the Admin user's id) — the source is enumerated, never a
   wildcard; a repeated recovery on an already-`needs_intervention` phase
   is an idempotent no-op; (v) `compensation_phase` `pending / running /
   needs_intervention → abandoned` (operator
   `workflow.abandon_compensation`, `workflow:manage`). Cancel of a limbo
   instance (I-7) is NOT part of this enumeration: it is an ordinary
   FORWARD cancel on a non-terminal (`running`) instance. These
   transitions never touch a forward node, never change `status` away
   from `failed`, and never re-execute a forward step. Any node write on
   a terminal instance that is not a compensation transition above is
   refused (`VALIDATION_FAILED`, or `STALE_FENCE_REJECTED` if the
   generation has changed). There is no general "terminal instances may
   be written by compensation" rule — the enumerated set above is
   exhaustive. Explicitly REJECTED: `completed` / `partial` / `failed` /
   `abandoned → needs_intervention`; `completed` / `partial` / `failed` /
   `abandoned → running`; phase-level `failed → running` (no operator
   retry policy is defined in v1); `needs_intervention →
   needs_intervention` self-loop (prohibited; repeat is an idempotent
   no-op).
2b. **Resolution-only exception for `uncertain` / `state-check` forward nodes on a terminal
   instance — the ONLY other exception to rule 2 (ADDED — consolidated Phase 2–7 correction pass,
   2026-12-04; dependency of B5 — see Gate 3 §3.1 and `phase-2-to-final-contract-matrix.md` §6).**
   On a `failed` instance whose `compensation_phase` is `needs_intervention` because one or more
   forward nodes were `uncertain` or `state-check` at failure time, and on a `cancelled` instance
   with an `uncertain`/`state-check` forward node, the following resolution-only transitions are
   permitted — and no others: (i) an `uncertain` or `state-check` forward node → `completed` via a
   reconciliation verdict (`external_succeeded` / `operator_completed`, with evidence) applied by
   `workflow.reconcile` (`workflow:manage`) or by `advance_instance` applying a recorded verdict;
   (ii) an `uncertain` or `state-check` forward node → `failed` via a verdict (`external_failed` /
   `operator_failed`, with an error code) applied the same way, or via `checkStep` outcome `failed`;
   (iii) `checkStep` outcome `completed` on such a node (operator attestation, note ≤ 500 chars,
   secret-scanned). Each transition writes node row + verdict + audit row + outbox event in one
   transaction (OD-19). When the last `uncertain`/`state-check` node on a `failed` instance
   resolves, `compensation_phase` moves `needs_intervention → pending` in the same transaction
   (audit + `molecule.workflow.compensation.unblocked` event); the operator then resumes
   compensation (`workflow.resume_compensation`) or abandons it (I-12). **Explicitly refused:**
   `checkStep` outcome `retry` on a terminal instance (a forward step is never re-executed
   post-terminal); `advance_instance` on a terminal instance; timer firing or signal consumption
   on a terminal instance; any verdict for a node on an instance whose compensation phase is
   already terminal (`completed`/`partial`/`failed`/`abandoned`) — refused with
   `LATE_RECONCILIATION_REFUSED_TERMINAL`, audited, visible in verdict history, never changing the
   terminal outcome. These transitions never change `status` away from `failed`/`cancelled`, never
   re-execute a forward step, and never reopen the instance.
3. **No FORWARD node transitions on a terminal instance.** Transitions on
   a forward node whose instance is terminal are refused. This prevents a
   stale executor from writing a late outcome into a closed instance; its
   write is refused with `STALE_FENCE_REJECTED` if the generation has
   changed, or `VALIDATION_FAILED` otherwise. Compensation nodes are the
   sole exception (rule 2a), plus the resolution-only transitions of rule 2b.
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