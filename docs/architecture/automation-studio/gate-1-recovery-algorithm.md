# Gate 1 — Recovery Algorithm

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
> This revision corrects the R6 Windows maintenance-token transport
> contract (Blocker 1, issue #28) and the R6 metadata (Blocker 2,
> issue #28); it is a documentation correction only, against inspection
> HEAD `3a504c0` ("Automation Studio Gate 1 Revision 6",
> committed and pushed 2026-12-04). Scope: design and research
> only. No implementation is authorized by this document, and no source code,
> migration, database, or other file is changed by it. R8 was committed as `240a3bd` and pushed 2026-12-05 (the R8 work itself made no commit or push).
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
> **Code-inspection baseline:** the engine code verified in §1–§2 was
> inspected at `e4f0f99`; no engine code changed between `e4f0f99` and
> `54239a9` — the range contains only documentation commits (verified by
> `git log e4f0f99..54239a9`: `f9aa7d1`, `ef6ca6e`, `1598b64`, `08435a3`,
> `8542131`, `f15d1f9`, `e580460`, `38b00d6`, `3a504c0`, `54239a9`), so the file:line evidence stands. The
> R1 claim that the documents were uncommitted with "no commit or push"
> is corrected here: R1 was committed as `f9aa7d1` and pushed. The R2
> claim that the five documents were "uncommitted working-tree changes"
> with "no commit or push" is likewise corrected here: R2 was committed
> as `ef6ca6e` and pushed 2026-12-04. The R3 claim that the five
> documents were "uncommitted working-tree changes" with "no commit or
> push" is likewise corrected here: R3 was committed as `1598b64` and
> pushed 2026-12-04. The R4 claim that the five documents were
> "uncommitted working-tree changes" with "no commit or push" is likewise
> corrected here: R4 was committed as `08435a3` and pushed 2026-12-04.
> The R5 claim that the five documents were "uncommitted working-tree
> changes" with "no commit or push" is likewise corrected here: R5 was
> committed as `8542131` and pushed 2026-12-04. The R5 revisions in this
> file are committed at `8542131`. The R7 claim that the five documents were
> "uncommitted working-tree changes" with "no commit or push" is likewise
> corrected here: R7 was committed as `54239a9` and pushed 2026-12-04. The
> R7 revisions in this file are committed at `54239a9`.
>
> **R4 correction record.** This revision applies the shared R4 decision
> record (D-R4-1 – D-R4-3) and the R4 header template (D-R4-4); where this
> file contradicted the decision record, the decision record wins.
> (1) Correction A — WAITING_COMPENSATION_PROHIBITED (OD-20, BLOCKING in R4 — APPROVED in R5):
> wait.signal / wait.timer / wait.window are refused in compensation
> lists at validation time, and a compensation step returning Waiting
> fails at dispatch with WAITING_COMPENSATION_UNSUPPORTED (§2, §3 step 6,
> §4.2, §9 row 31). (2) Correction B — the maintenance token transport
> is an inherited file descriptor / pipe (fd 3), never an environment
> variable (OD-21, BLOCKING in R4 — APPROVED in R5); the R3 claims that the token "never leaves
> main's and the engine's memory" and that disk/log exfiltration is
> "impossible by construction" are WITHDRAWN as stated for env transport
> and replaced by the precise guarantees and residual risks in §1 and §3
> (§1, §3, §9 rows 32–33). (3) Correction C — the wildcard is removed:
> needs_intervention is entered ONLY from pending or running; repeated
> recovery on an already needs_intervention phase is an idempotent
> no-op; terminal compensation phases are completed, partial, failed,
> abandoned (not_started is initial); state-check compensation nodes are
> operator-resolved via checkStep, not a needs_intervention trigger
> (§3 step 6, §6.6, §9 rows 29–30). (4) R5 metadata per D-R4-4:
> inspection HEAD e580460; R4 committed as 08435a3 and pushed 2026-12-04; R5
> committed as 8542131 and pushed 2026-12-04. R5 approves OD-20 and
> OD-21 (doc E); the R4 revision as a whole is not approved by this revision.
> R6 does not approve Gate 1: issue #28 remains open until the final Gate 1
> review is completed and the project owner explicitly approves.
> The full OD-20 / OD-21 text lives in doc E.
>
> **R6 correction record (this document, 2026-12-04).** Design only — no implementation is authorized, and R6 does not approve Gate 1. (1) Metadata: inspection HEAD `e580460`, R5 committed as `8542131` and pushed 2026-12-04 (the R5 "uncommitted working-tree changes / no commit or push" claim is corrected). (2) The exact Windows maintenance-token transport contract is specified in doc A §7.1 (R6); the R5 deferral is withdrawn. The maintenance-token references in §1/§3 and §9 rows 32–33 point at doc A §7.1 and need no change.

> **R7 correction record (this document, 2026-12-04).** Design only — no implementation is authorized, and R7 does not approve Gate 1. (1) Metadata: inspection HEAD `3a504c0`, R6 committed as `3a504c0` and pushed 2026-12-04 (the R6 "uncommitted working-tree changes / no commit or push" claim is corrected). (2) The R6 note above ("the maintenance-token references in §1/§3 and §9 rows 32–33 … need no change") is superseded: R7 changes §1 and §3 to name the exact startup spelling (`HANDLE:<value>` first stdin line), the `SetHandleInformation` write-handle flag clearing, the `GetFileType` handle validation, and the bounded token-read policy (5 s, `TOKEN_READ_TIMEOUT`); the full contract remains in doc A §7.1. (3) New open decision OD-22 (unexpected inherited handle: abort vs warn) is recorded in doc E.
>
> **R8 correction record (this document, 2026-12-05).** Design only — no implementation is authorized, and R8 does not approve Gate 1. (1) Metadata: inspection HEAD `54239a9`, R7 committed as `54239a9` and pushed 2026-12-04 (the R7 "uncommitted working-tree changes / no commit or push" claim is corrected). (2) The R7 §1/§3 summary is corrected: overlapped I/O withdrawn — the token read is done on a dedicated reader thread with `WaitForSingleObject` and the full cancellation contract (R8); the allowlist is completed to `{ hStdInput, hStdOutput, hStdError, hRead }` with stdio handles BOTH listed AND assigned via `STARTUPINFO` with `STARTF_USESTDHANDLES` (R8); the 5 s bound covers the WHOLE handshake — `HANDLE:` line + 32 bytes + EOF — one deadline, monotonic clock (R8); the bootstrap parser must not consume NDJSON bytes (R8); OD-22 detection is parent-side (R8); the full contract remains in doc A §7.1. Follow-up `b65e65d` (2026-12-05, ChatGPT R8 re-review): the header now records R8 as committed as `240a3bd`.
>
> **Verified vs proposed behaviour.** Statements marked "today" / "verified"
> were confirmed in the code at `e4f0f99` (see the verified-facts note in
> the R1 correction record, and the R3 re-inspection in doc A §2.11).
> Everything marked "NEW" or "proposed" — including the maintenance tick,
> the `workflow.recover`, `workflow.resume_compensation`, and
> `workflow.abandon_compensation` RPCs, the fencing columns, the
> `workflow_instance_inputs` / `workflow_variables` tables, the
> `interpreter_version` / `engine_build` columns, the per-launch
> maintenance token (OD-18), and the in-transaction audit target (OD-19)
> — is proposed by this design and does **not** exist in the code today.
> In particular, the approved record's "Electron main owns lifecycle
> coordination with serialized RPC" is NOT yet implemented: Electron main
> today owns spawn/health/restart only, RPC serialization exists only at
> the engine's single-threaded stdio loop, and there is no periodic
> invocation of `processTimers` or outbox dispatch anywhere in the code.
>
> The R0 `engine_version INTEGER DEFAULT 24` proposal is WITHDRAWN in R1
> and replaced by `interpreter_version` (TEXT, `<major>.<minor>`) and
> `engine_build` (TEXT, diagnostics only) — see §6 / decision 5 of the R1
> correction record. Any remaining `engine_version` reference in the Gate 1
> set is stale and must be read as those two columns.
>
> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> Companion to [A — Container-State and Recovery Contract](gate-1-container-state-and-recovery.md),
> [B — State Machines](gate-1-state-machine.md),
> [C — Execution-State Schema](gate-1-execution-state-schema.md),
> [E — Open Decisions](gate-1-open-decisions.md).
>
> Baseline: repo `~/workspace/molecule`, branch `main`, HEAD `e580460`
> (R0 baseline `229db2f`; R1 `f9aa7d1`; R2 `ef6ca6e`; R3 `1598b64`; R4 `08435a3`; R5 `8542131`; code-inspection
> baseline `e4f0f99` — no engine code changed between `e4f0f99` and `e580460`), schema v24.
> Design only — no implementation is authorized by this document. The
> pseudocode in §3 is a specification, not code to be compiled; do not
> implement it under this gate.
>
> Conventions: "today" marks behaviour verified in the current code;
> "NEW" marks behaviour introduced by this design. File:line references are
> to the code at `e4f0f99` unless marked `229db2f` (no engine code changed
> between `e4f0f99` and `08435a3`, which contains only these five documents).

## 1. Recovery lifecycle overview

Recovery is **one algorithm, `recover_instances`, with three invocation
paths**. All three share the same discovery, classification, quarantine,
and failure-handling-completion logic (§3); they differ only in failure
handling and in what triggers them. In every path recovery is
**quarantine and classification only: it never advances an instance and
never re-executes an action**. Resume still happens only on the next
authorized advance (see below).

1. **Startup recovery** — inside `Engine::open`, after migrations and after
   the instance id is known, before the DEK is loaded and before any RPC is
   served (today: `rust/src/engine.rs:380` calling
   `workflow::restart_recovery`, `rust/src/workflow.rs:2621-2734`).
   Failure aborts startup (existing rule) — a half-recovered workflow
   store must not serve requests.
2. **Maintenance recovery (NEW)** — a tick driven by a NEW Electron-main
   lifecycle coordinator: every **60 s** while the app is open and the
   engine is healthy, Electron main calls a NEW proposed RPC
   `workflow.recover` (requires the new narrow permission
   `workflow:recover`, Admin role only — OD-17, R2), which runs the same
   `recover_instances` algorithm. The tick has an **in-flight guard**
   (skip the tick if the previous tick has not returned) and is **stopped
   on `before-quit`**; it never executes, never advances, never fires
   timers, and never dispatches the outbox. A maintenance-pass failure is
   **logged and audited and retried on the next tick; it never aborts the
   engine** — unlike startup recovery, where failure aborts startup.
   **Authorization (R2 — OD-17, trust boundary CORRECTED in R3 — OD-18,
   transport CORRECTED in R4 — OD-21, doc A §7.1):** the tick path is a dedicated system capability — actor
   `system:maintenance`, holding exactly the new narrow permission
   `workflow:recover` (Admin role only) and nothing else. **No engine-side
   caller check exists** (verified: `main.rs` performs no authentication;
   dispatch receives no caller identity), so the R2 phrase "local-process
   trust boundary" is replaced by an explicit mechanism: Electron main as
   sole holder of the engine's stdio handles + a per-launch maintenance
   token (OD-18) delivered via an inherited pipe at engine spawn —
   NEVER via an environment variable (OD-21) — and verified by the
   engine in memory, which the renderer/preload/HTTP paths never
   receive, + the HTTP proxy refusing `workflow.recover` by method name
   (403, no engine call). **Transport contract (R5, Correction A; full
   contract and cross-platform comparison table: doc A §7.1). POSIX
   lifecycle:** Electron main generates the 32-byte CSPRNG token at
   spawn, creates a dedicated anonymous pipe (both ends close-on-exec),
   passes the read end as an extra stdio fd (fd 3) by explicit spawn
   configuration, writes exactly 32 bytes once, and closes its write
   end (and its read-end copy after spawn); the engine reads fd 3 in a
   loop until exactly 32 bytes are accumulated (short/interrupted reads
   retried; EOF expected after the 32nd byte — any extra byte is a
   malformed / duplicate delivery), closes fd 3 immediately after
   reading (before any spawn, including relay workers, and before
   serving RPCs), and holds the token in memory only. The engine does
   not pass fd 3 or the token to relay workers or any other child.
   Startup fails closed on a missing, malformed, truncated, or
   unreadable fd 3, or any read error — startup aborts before any RPC
   is served, no maintenance authority is established, and delivery is
   not retried to the same process; a fresh spawn mints a fresh token.
   Inheritance is a delivery mechanism, not a security proof: the
   contract never assumes a descriptor remains protected merely because
   it was originally inherited. **Windows contract:** a Windows
   `HANDLE` is not automatically equivalent to a POSIX file descriptor
   (handle values are process-local, inheritance is opt-in per handle,
   fd 3 numbering does not apply). Main creates dedicated named pipes
   `FILE_FLAG_OVERLAPPED` (R10; `CreatePipe` cannot request overlapped
   operation), random per-launch names, current-user DACL, inheritable
   server/read ends; client/write ends opened non-inheritable after
   spawn, both before anything is written (R11); main creates the
   engine with an explicit
   inherit list `{ hStdInput, hStdOutput, hStdError, hRead }` (R8: stdio
   handles must be BOTH listed in `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`
   AND assigned via `STARTUPINFO` with `STARTF_USESTDHANDLES`; the list
   is the complete inheritance boundary), and passes the handle
   through a documented startup contract (handle identifier only —
   never token bytes, never in argv or the environment; exact spelling
   `HANDLE:<value>` first stdin line, doc A §7.1); the engine
   validates the handle type (`GetFileType` → `FILE_TYPE_PIPE`, R7),
   reads the `HANDLE:` line, then exactly 32 bytes, verifies EOF within
   the bounded policy (R7: whole sequence 5 s; R8: the 5 s bound covers
   the WHOLE handshake — `HANDLE:` line + 32 bytes + EOF — one deadline,
   monotonic clock; expiry → `TOKEN_READ_TIMEOUT`; the read is done on
   overlapped I/O on `FILE_FLAG_OVERLAPPED` named pipes with
   targeted `CancelIoEx` and completion wait — R10, synchronous
   reader thread withdrawn; R12 sequence: stdin connection
   confirmed via overlapped `ConnectNamedPipe`, then `HANDLE:`
   line, then token connection, then token + EOF, inside the
   same deadline, deadline revalidated at every completion,
   immediate completion consumes its byte count directly
   (`GetOverlappedResult` pending-only), late completion discarded
   `TOKEN_READ_TIMEOUT`; the bootstrap
   parser must not consume NDJSON bytes, R8), closes the handle
   immediately after reading,
   spawns relay workers with inheritance disabled for the token handle,
   fails closed on a missing/invalid/truncated/unreadable handle, and
   both pipe ends are closed on startup failure. The token is NEVER in
   any process environment, on either platform. The R3 claims that the token "never leaves main's
   and the engine's memory" and that disk/log exfiltration is "impossible
   by construction" are WITHDRAWN as stated for env transport and replaced
   by the precise guarantees in §3: the token is protected against passive
   observation (no `/proc/<pid>/environ` exposure, no `ps eww` exposure,
   no child-process inheritance) and against other local OS users, but
   NOT against active attack by other processes under the same OS account
   (ptrace, `/proc/<pid>/mem` memory reads), privileged administrators /
   root / `CAP_SYS_PTRACE`, or same-user plugins/extensions. Residual
   risks: core dumps may capture heap memory including the token
   (deployment should disable/restrict core dumps for the engine —
   documented, not guaranteed), and a token holder within a launch can
   replay it (bearer within one launch; replay protection is launch
   scoping + invalidation on restart, not per-call nonces — HMAC
   challenge/response is deferred future hardening, not v1). Token
   lifetime is exactly one engine lifetime; rotation is revocation, and
   an engine restart re-establishes authority (main mints a fresh token
   at spawn; the old token is refused after restart). A marker
   supplied by a caller is not proof the caller is trusted.
   Electron main has no session of its own and cannot borrow an Admin's
   session (verified: `engine.rs:775`, `bridge.ts:660, 667`). This
   closes the exact gap in the R0 design: a lease still live at startup
   (crash shortly after a lock was taken) expires later while the app is
   open, and today there is no pass to notice it — verified at `e4f0f99`,
   the ONLY lease-expiry comparison in the codebase is
   `restart_recovery` at startup (`workflow.rs:2643`); `processTimers`
   (`workflow.rs:3028`) and outbox dispatch (`events.rs:1442`) are manual
   UI-button RPCs only, and no periodic invocation exists. The only
   periodic code today is Electron's 30 s `app.ping` heartbeat
   (`src/main/bridge.ts:129-156`, in-flight guard, one auto-restart on
   crash), which never calls `processTimers`. While the app is closed
   nothing runs; startup recovery catches the expiry at the next start.
   Repeated restarts are safe (recovery is idempotent, §3).
3. **On-demand recovery (NEW)** — the proposed `workflow.recover` RPC
   (requires the new narrow permission `workflow:recover`, Admin role
   only — OD-17, R2), callable by a logged-in Admin at any time (audit
   actor is the Admin's user id, unlike the tick path's
   `system:maintenance`). It
   runs the same algorithm and returns
   `{scanned, quarantined, skippedOwnedByOther, limboCompleted,
   snapshotRebuilt}`. Like the maintenance pass, a failure is reported to
   the caller, logged, and audited; it never aborts the engine.

**Key correctness argument.** In the single-threaded engine, maintenance
recovery and action execution can never run concurrently in the same
process — if the engine is executing an action, no RPC is being processed
— so a maintenance pass can only observe a `running` node with an expired
lease when no action is in flight in this process (a crashed/restarted
process with a new owner token, or a genuinely orphaned node). Owner
tokens are minted fresh at each `Engine::open`, which is what makes
"stale" decidable. Conversely, a live lease observed during a maintenance
pass means another process owns the instance (see §2, "live lease, other
owner"), since this process cannot be executing and recovering
concurrently.

**Resume** — the first authorized `advance_instance` call *after*
recovery, for an instance with no uncertain nodes. Resume is an ordinary
advance: it loads the persisted position and continues. It happens on the
next authorized invocation (manual `workflow.advance`, a timer firing, a
signal, an outbox delivery, or a `checkStep` resolution) — **not
automatically at startup, and not automatically by the maintenance tick**.
Rationale: there is no background *execution* invoker in v1 (BLOCKER-4;
approved record §3.2 reserves the execution-invoker decision and the
full 14-point lifecycle coordinator for Phase 6), and
auto-executing actions at startup would be a behaviour change with no
authorized trigger. **The maintenance tick is not an execution invoker
(R2 — OD-16):** the 60 s tick + `workflow.recover` are Phase 2 scheduled
*maintenance* (classify/quarantine only); they prepare resume, they do
not perform it. Recovery therefore prepares resume; it does not
perform it. (Open decision OD-5, doc E, records the alternative —
auto-resume at startup once an invoker exists — and why it is not the v1
behaviour.)

**Phase 2 vs Phase 6 (R2 — OD-16).** Phase 2 implements the recovery
guarantee in full: startup recovery + the 60 s maintenance tick +
on-demand `workflow.recover`, all running the single `recover_instances`
algorithm with maintenance semantics. Phase 6 implements the full
14-point lifecycle coordinator (approved record §3.2) and scheduled
*execution* (timers, schedules, outbox dispatch). The recovery guarantee
exists before Phase 6; Phase 6 adds execution, not recovery. Behaviour
by state: **idle app** — the tick runs every 60 s while the app is open
and the engine is healthy (in-flight guard; a tick is skipped if the
previous one has not returned); **engine unhealthy** — the tick skips
the call, logs the skip, and retries on the next tick; startup recovery
is the backstop (a failed startup recovery aborts startup, §1);
**shutdown** — the tick stops on before-quit, in-flight recovery
completes or is abandoned mid-tx (rollback; the next pass re-runs it
idempotently); leases are NOT released on clean shutdown, so a
restarting engine reclaims them through the normal claim path;
**restart** — a new owner token is minted, startup recovery claims every
lapsed lease (bumping `owner_generation`), classifies, and quarantines;
the first authorized advance resumes safe instances.

The recovery lifecycle states are in doc B §7:
`idle → scanning → quarantining → awaiting_operator / resuming → idle`,
with `failed` aborting startup, and a NEW state **`maintaining`** for a
maintenance pass in flight (entered from `idle` on a tick or on-demand
call, exited back to `idle` on completion, or to `failed` only in the
sense of a logged/audited pass failure — the engine keeps serving).

## 2. What recovery must determine (prompt §4.2)

For every instance that recovery scans — non-terminal instances
(`running`/`waiting`) PLUS `failed` instances whose `compensation_phase`
is `pending`, `running`, or `needs_intervention` (compensation
interrupted, §3 step 6) — recovery classifies each node into exactly
one bucket. (R3 corrects the R2 scope sentence, which said "non-terminal"
only and so excluded the `failed` instances the algorithm processes —
see the "Compensation interrupted" and limbo rows below.) The classification is a pure function of durable rows — no
external calls, no guessing:

| Bucket | Durable evidence | Meaning | Recovery action |
|---|---|---|---|
| Completed | Node row `completed` (or `skipped`) | The node's effect was recorded as complete | Never re-executed; position already past it |
| Not started | No node row, or row `pending` | Nothing ran | Eligible to run on resume |
| Started, not finished | Node row `running` with a **live** lease | The action call is (or was very recently) in flight | Left alone — a live lease is never pre-empted; only a later pass after expiry reclassifies it. **R1:** at maintenance time a live lease means another process owns the instance, since this process cannot be executing and recovering concurrently in the single-threaded engine (§1) — the instance is skipped, read-only, under the "live lease, other owner" bucket below. |
| Failure handling interrupted (limbo) | Instance `running` AND EXISTS an exhausted failed node (`attempt >= max_attempts`, `next_attempt_at` elapsed or NULL) AND no terminal transition has run | The crash happened between the final failed attempt and the terminal `failed` transition — today `fail_instance` (`workflow.rs:2234-2267`) is called only from `advance_instance` (2570) and `check_step` (3905), so a crash in that window leaves the instance `running` with an exhausted failed step and no coded intervention path (`advance_instance` returns early on the exhausted failed step, 2347-2357) | Recovery **completes the failure handling** in one tx: `status='failed'`, `compensation_phase='pending'`, `failed` event (see §3 step 5). Recovery MAY perform this local transition; it executes nothing. The instance then follows the compensation resume/abandon path (§2, "compensation interrupted") |
| Compensation interrupted | Instance `failed` AND `compensation_phase` IN (`pending`, `running`, `needs_intervention`) | Compensation was interrupted (crash mid-compensation, or limbo completed by recovery into `pending`) — **R1 failed-first model:** the instance transitions to `failed` FIRST (one tx: `status=failed` + `compensation_phase=running` + `failed` event), and compensation then executes as a POST-TERMINAL phase with durable node rows under node path `compensation.<key>` | Resume via proposed `workflow.resume_compensation` (`workflow:manage`, resumes from `compensation_position`); `checkStep` resolves state-check compensation nodes; abandon via proposed `workflow.abandon_compensation` (`workflow:manage`) or cancel of a limbo instance (phase → `abandoned`). See §4.2 mid-compensation row and §6. **R4 (OD-20, WAITING_COMPENSATION_PROHIBITED):** no waiting compensation node exists — resume continues from the durable node position only, and a compensation step returning Waiting is recorded failed (`WAITING_COMPENSATION_UNSUPPORTED`). State-check compensation nodes are operator-resolved via `checkStep` and are NOT a `needs_intervention` trigger — `needs_intervention` is only for unresumable structural inconsistency (missing definition version, corrupt node rows, phase/node mismatch), entered only from `pending` or `running` (§3 step 6) |
| Snapshot corrupt | `snapshot_hash` mismatch against the canonical snapshot recomputed from rows, or `state_json` unparseable | The derived snapshot cannot be trusted, but the rows can | **Rebuild the snapshot from rows + audit** (`workflow.state.snapshot_rebuilt`); never quarantine for a corrupt snapshot alone. Proceed with recovery. See §5 |
| Live lease, other owner | Instance row `owner_token` is another process's token AND `instance_lease_expires_at` is live | Another live engine process owns this instance | Skip the instance entirely, read-only; audit `INSTANCE_LEASED`. No writes, no claim attempt that could disturb the owner |
| Started, outcome unknown | Node row `running` with an **expired or absent** lease | The action may or may not have taken effect externally | → `state-check` + `uncertainNodes`; human `checkStep`, or Gate 2 reconciliation where the external system can confirm |
| Waiting | Node row `waiting` (timer/signal/window/approval) | Suspended on an external event | Left untouched; the wait's own mechanism (timer row, signal, approval row) resumes it |
| Failed, retryable | Node row `failed`, `attempt < max_attempts`, `now >= next_attempt_at` | A transient failure with budget left | Eligible to retry on resume (same as today's lazy retry) |
| Failed, exhausted | Node row `failed`, `attempt >= max_attempts` | No budget left | Instance already failed (terminal transition already ran) — nothing to do. **Except** the limbo case: if the instance is still `running`, the terminal transition never ran — see "failure handling interrupted" above, not this row |
| Cancelled | Node row `cancelled` | Instance was cancelled | Terminal; excluded from recovery scans |
| Corrupt / unsupported | Row fails validation (bad status string, bad JSON, unknown `exec_state_version`) | State cannot be trusted as written | Quarantined (§5); never reset, never restarted from step zero |

The classification is deterministic: the same rows always classify the same
way, regardless of when recovery runs or how many times it has run.

## 3. Recovery algorithm (pseudocode)

Language-neutral specification. `db` is the single SQLite connection;
`now` is the engine's clock (UTC, RFC 3339 seconds). Every per-instance
block is one transaction (the existing SAVEPOINT pattern); a failure rolls
back that instance's block. At startup a failure aborts startup; in a
maintenance or on-demand pass a failure is logged + audited and the pass
continues / retries next tick (§1) — it never leaves a half-recovered
instance and never aborts the engine.

```
function startup_recovery(db):
    # Runs inside Engine::open, after migrations, before serving RPCs.
    # Failure aborts startup (existing rule).
    owner_token = mint_uuid()                       # this process's owner token (NEW)
    persist owner_token in settings                 # replaces any previous owner's token
    recover_instances(db, owner_token, trigger="startup")

function maintenance_recovery(db, owner_token):  # SUPERSEDED NAME (W11): shipped as the workflow recovery pass; events are molecule.workflow.recovered / resumed_after_restart — no maintenance_recovery event or function exists in code
    # NEW. Runs on the Electron-main 60 s tick via workflow.recover, or
    # on demand via the same RPC. Failure is logged + audited, retried
    # next tick; it NEVER aborts the engine and NEVER advances.
    # AUTHORIZATION (R2 — OD-17, trust boundary CORRECTED in R3 — OD-18,
    # transport CORRECTED in R4 — OD-21, doc A §7.1): workflow.recover
    # requires the new narrow permission workflow:recover (Admin role
    # only). Tick path: Electron main presents the per-launch maintenance
    # token (OD-18) delivered via an inherited pipe at engine spawn —
    # NEVER via an environment variable (OD-21). Transport contract
    # (R5, Correction A; full POSIX/Windows contract and comparison
    # table: doc A §7.1). POSIX: main creates the pipe at spawn, passes
    # the read end as an extra stdio fd (fd 3), writes the 32-byte
    # CSPRNG token once, and closes its write end; the engine reads fd 3
    # in a loop until exactly 32 bytes are accumulated (short/interrupted
    # reads retried; EOF expected after the 32nd byte — extra bytes are
    # malformed), closes fd 3 immediately after reading, and holds the
    # token in memory only (never persisted, logged, or returned).
    # Windows: dedicated NAMED pipes (token + stdin) created
    # `CreateNamedPipeW` `FILE_FLAG_OVERLAPPED` (R10/R11; `CreatePipe`
    # anonymous pipes cannot request overlapped operation — the
    # R6–R9 anonymous-pipe wording is superseded); inheritable
    # server/read ends, client/write ends opened non-inheritable
    # after spawn, both before anything is written; engine confirms
    # connections via overlapped `ConnectNamedPipe` in R12 order
    # (stdin connect, `HANDLE:` line, token connect, token); engine created with an explicit inherit list
    # `{ hStdInput, hStdOutput, hStdError, hRead }` (R8: stdio listed AND
    # assigned via `STARTUPINFO` + `STARTF_USESTDHANDLES`), handle obtained
    # via a documented startup contract (handle identifier only — never
    # token bytes, never argv/env; exact spelling `HANDLE:<value>` first
    # stdin line, doc A §7.1); engine reads the `HANDLE:` line, then
    # exactly 32 bytes (whole handshake within one 5 s deadline,
    # overlapped I/O, deadline revalidated at every completion,
    # late completion discarded — R10/R11) and closes the handle
    # immediately after reading. On
    # either platform
    # the engine closes the descriptor/handle before spawning relay
    # workers, never passes it (or the token) to a child, and startup
    # FAILS CLOSED on a missing, malformed, truncated, or unreadable
    # descriptor/handle or any read error (no RPC served, no maintenance
    # authority, no re-delivery to the same process). The token is NEVER
    # in any process environment. The engine
    # verifies the token in memory with a constant-time comparison BEFORE
    # any permission check — a marker supplied by a caller is NOT proof
    # the caller is trusted, and NO engine-side caller check exists
    # (main.rs performs no authentication). Threat model (8 actors):
    # renderer JS and preload callers cannot obtain the token (no env, no
    # fd, no IPC path; IPC deny-list refuses workflow.recover by method
    # name); local HTTP clients are denied by the proxy by method name
    # (403, no engine call; forged actor/token fields ignored, denial
    # audited); other local OS users are protected; other processes under
    # the same OS account, same-user plugins/extensions, and privileged
    # administrators / root / CAP_SYS_PTRACE are EXCLUDED from protection
    # against ACTIVE attack (ptrace, /proc/<pid>/mem) but protected
    # against PASSIVE observation (no environ/ps/child inheritance);
    # remote network attackers are OUT OF SCOPE (local-first app).
    # Residual risks: core dumps may capture heap memory including the
    # token (deployment should disable/restrict core dumps — documented,
    # not guaranteed); a token holder within a launch can replay it
    # (bearer within one launch; launch scoping + invalidation on
    # restart, not per-call nonces — HMAC challenge/response deferred as
    # future hardening, not v1). Token lifetime is exactly one engine
    # lifetime; rotation is revocation; engine restart re-establishes
    # authority (main mints a fresh token at spawn; the old token is
    # refused after restart). Missing/invalid/expired token -> refused,
    # no recovery side effect, denial audited. Main's IPC handler denies
    # workflow.recover by method name; the HTTP proxy denies it by method
    # name (403, no engine call).
    # Audit actor system:maintenance. On-demand path: a logged-in Admin
    # session calls workflow.recover explicitly; audit actor is the Admin's
    # user id. Electron main has no session of its own and cannot borrow an
    # Admin's session (verified: engine.rs:775, bridge.ts:660, 667).
    recover_instances(db, owner_token, trigger="maintenance")   # or trigger="on_demand"

function recover_instances(db, owner_token, trigger):
    # ONE algorithm, three invocation paths (startup / maintenance /
    # on-demand). trigger is recorded in events/audit so a maintenance
    # pass is distinguishable from a startup pass (§7).
    instances = SELECT * FROM workflow_instances
                WHERE status IN ('running', 'waiting', 'failed')
                ORDER BY created_at ASC
                # 'failed' is included ONLY to find interrupted compensation
                # (compensation_phase IN pending/running/needs_intervention);
                # terminal failed instances with phase completed/failed/
                # abandoned are no-ops.
    counts = {scanned: 0, quarantined: 0, skippedOwnedByOther: 0,
              limboCompleted: 0, snapshotRebuilt: 0}
    for inst in instances:
        recover_instance(db, inst, owner_token, trigger, counts)
    # NOTE: no advance is performed here. Resume happens on later
    # authorized invocations (see §1, §2).
    return counts   # on-demand RPC returns this shape

function recover_instance(db, inst, owner_token, trigger, counts):
    counts.scanned += 1
    # --- 1. Validate execution-state version (fail closed) ---
    # Also enforces the interpreter-version rule (decision 5): resume
    # refuses state written by a NEWER interpreter major with
    # UNSUPPORTED_STATE_VERSION. interpreter_version is TEXT
    # "<major>.<minor>" (e.g. "1.0"); engine_build is TEXT free-form
    # (e.g. "0.1.0+1598b64"), diagnostics ONLY. The R0 engine_version
    # INTEGER DEFAULT 24 proposal is WITHDRAWN.
    version = inst.exec_state_version ?? 0
    if version > CURRENT_EXEC_STATE_VERSION (1):
        quarantine_instance(db, inst, "UNSUPPORTED_STATE_VERSION",
            "execution state version {version} is newer than this engine understands")
        counts.quarantined += 1
        return
    if version not in (0, 1):
        quarantine_instance(db, inst, "UNSUPPORTED_STATE_VERSION",
            "unknown execution state version {version}")
        counts.quarantined += 1
        return
    if inst.interpreter_version is not NULL
       and major(inst.interpreter_version) > major(CURRENT_INTERPRETER_VERSION):
        quarantine_instance(db, inst, "UNSUPPORTED_STATE_VERSION",
            "state written by interpreter {inst.interpreter_version}, newer than {CURRENT_INTERPRETER_VERSION}")
        counts.quarantined += 1
        return

    # --- 2. Check execution ownership / fencing (NEW, §6) ---
    # Atomic claim with fencing generation. Generation rule (R2, §6.3):
    # bumps if and only if a claim commits while the previous lease was
    # lapsed or absent; renewal never touches the column.
    if inst.owner_token is not NULL
       and inst.owner_token != owner_token
       and inst.instance_lease_expires_at > now:
        # Another live engine process owns this instance. Do not touch it.
        audit("workflow.instance.owned_by_other", inst.id, "live lease held by another process")
        counts.skippedOwnedByOther += 1
        return
    # Renewal first, then claim — two statements, disjoint predicates
    # (R2, §6.3). Renewal: same token, live lease, NO generation bump.
    # Claim: lease lapsed or absent, ALWAYS bumps the generation when it
    # commits. The owner_token = :owner_token disjunct is REMOVED from
    # the claim predicate (R1 conflated renewal with reclaim).
    # This claim runs INSIDE the per-instance tx (BEGIN IMMEDIATE,
    # SAVEPOINT pattern): claim -> load -> classify -> writes, one tx.
    # A rollback undoes the claim as well, so a failed recovery attempt
    # consumes no generation bump. 0 rows on the claim -> owned by
    # another live process -> skip (INSTANCE_LEASED, read-only).
    renewed = UPDATE workflow_instances
              SET instance_lease_expires_at = :now + 300s
              WHERE id = :inst.id
                AND owner_token = :owner_token
                AND instance_lease_expires_at >= :now
    if renewed == 0:
        claimed = UPDATE workflow_instances
                  SET owner_token = :owner_token,
                      owner_generation = owner_generation + 1,
                      instance_lease_expires_at = :now + 300s
                  WHERE id = :inst.id
                    AND (owner_token IS NULL
                         OR instance_lease_expires_at < :now)
    if claimed == 0:
        audit("workflow.instance.leased", inst.id, "INSTANCE_LEASED: owned by another live process")
        counts.skippedOwnedByOther += 1
        return

    # --- 3. Load the node tree + immutable inputs + snapshot (decision 3) ---
    if version == 0:
        nodes = load_legacy_nodes(db, inst)        # from workflow_steps rows
    else:
        nodes = SELECT * FROM workflow_exec_nodes WHERE instance_id = inst.id
    snapshot = parse(inst.state_json) or { }       # corrupt snapshot is tolerated: rows win
    validate snapshot shape if version == 1        # execStateVersion must be 1; else rebuild it

    # --- 3a. Immutable-input check (decision 3e; archive rule R2) ---
    # The immutable input row (workflow_instance_inputs) is the record of
    # what the workflow was started with. If it is corrupt or missing,
    # quarantine the instance and NEVER invent input (see §5).
    # The trigger envelope is resolved here: inline from
    # trigger_envelope_json, or from workflow_trigger_archive by
    # trigger_envelope_ref (hash) on overflow. The outbox is NEVER
    # consulted for input (R2, doc C §3.5). An archive miss can only
    # occur through corruption or tampering — no cleanup path can cause
    # it — and is treated the same way: quarantine, never invent.
    input_row = SELECT * FROM workflow_instance_inputs WHERE instance_id = inst.id
    if input_row is NULL or not valid(input_row):
        quarantine_instance(db, inst, "INPUT_UNAVAILABLE",
            "immutable input row missing or corrupt; input cannot be invented")
        counts.quarantined += 1
        return
    if input_row.trigger_envelope_json is NULL:
        envelope = SELECT envelope_json FROM workflow_trigger_archive
                   WHERE envelope_hash = input_row.trigger_envelope_ref
        if envelope is NULL or sha256(envelope) != input_row.trigger_envelope_hash:
            quarantine_instance(db, inst, "INPUT_UNAVAILABLE",
                "trigger envelope missing from archive; input cannot be invented")
            counts.quarantined += 1
            return

    # --- 3b. Snapshot-hash check (decision 3d, decision 6) ---
    # The snapshot is PURELY DERIVED (refs/hashes/counters only, no
    # values). snapshot_hash is the SHA-256 of the canonical snapshot,
    # written in the same tx as the snapshot. A mismatch, or an
    # unparseable state_json, means: rebuild from rows + audit, proceed.
    # NEVER quarantine for a corrupt snapshot alone.
    expected_hash = sha256(canonical(snapshot_from_rows(nodes, inst)))
    snapshot_ok = (inst.snapshot_hash is not NULL
                   and inst.snapshot_hash == expected_hash
                   and parse(inst.state_json) succeeded)
    if not snapshot_ok:
        snapshot = snapshot_from_rows(nodes, inst)
        counts.snapshotRebuilt += 1
        # The rebuilt snapshot + hash are written in the per-instance tx
        # in step 5/6 below (or in their own tx if no other write occurs);
        # audit workflow.state.snapshot_rebuilt (§5) — inside the same tx
        # as the snapshot write (R3, OD-19); the audit reason carries the
        # pass's stable recovery_run_id (§7).

    # --- 4. Discovery: the explicit decision procedure (decision 3) ---
    # Recovery selects, in order, by SQL predicate over durable rows:
    #   (a) status IN ('running','waiting') with stale running nodes:
    #       nodes WHERE status='running'
    #         AND (lease_expires_at IS NULL OR lease_expires_at < now)
    #       (the existing predicate, workflow.rs:2643 — the ONLY
    #       lease-expiry comparison in the code today).
    #   (b) status='failed' AND compensation_phase IN
    #       ('pending','running','needs_intervention'): interrupted
    #       compensation — see step 6.
    #   (c) status='running' AND EXISTS an exhausted failed node
    #       (attempt >= max_attempts AND (next_attempt_at IS NULL
    #       OR next_attempt_at <= now)) AND no terminal transition has
    #       run: interrupted failure handling (limbo) — see step 5.
    #   (d) snapshot_hash mismatch or unparseable state_json: rebuild
    #       (step 3b above).
    #   (e) corrupt/missing immutable input row: quarantine (step 3a).
    # A node can only be 'running' with a live lease if its action call is
    # genuinely in flight. At startup no call is in flight (single-threaded
    # engine, fresh process), so ANY 'running' node at startup is stale by
    # construction -- but we still honour the lease timestamp: a node whose
    # lease has not yet expired is left alone by THIS pass and is
    # re-checked on the next recovery pass -- and in R1 that pass EXISTS:
    # the maintenance tick (§1) re-scans every 60 s while the app is open,
    # so a lease live at startup is caught within ~60 s of its expiry.
    # (R0 §3 step 4 said a live-lease node "is re-checked on the next
    # recovery pass" while no such pass existed in the code; the
    # maintenance tick is that pass now. The same argument holds at
    # maintenance time: this process cannot be executing and recovering
    # concurrently, so a live lease at maintenance time belongs to
    # another process — step 2 skips it.)
    stale = nodes where status == 'running'
                   and (lease_expires_at IS NULL or lease_expires_at < now)
    limbo = (inst.status == 'running'
             and EXISTS node in nodes where node.status == 'failed'
                   and node.attempt >= node.max_attempts
                   and (node.next_attempt_at IS NULL or node.next_attempt_at <= now))
    comp_interrupted = (inst.status == 'failed'
             and inst.compensation_phase IN ('pending', 'running', 'needs_intervention'))

    # --- 5. Complete interrupted failure handling (limbo) ---
    # Recovery MAY perform this local transition; it executes nothing.
    # One tx: status='failed', compensation_phase='pending', `failed`
    # event. This is the ONLY status transition recovery performs other
    # than quarantine. Rationale: the failure already happened (the
    # exhausted failed node is durable); the terminal transition is a
    # bookkeeping write, not an execution. Without it the instance is
    # stuck: advance_instance returns early on the exhausted failed step
    # (workflow.rs:2347-2357) and no coded intervention path exists.
    # A crash inside this tx rolls it back; the next pass retries it.
    if limbo:
        begin_tx()
        UPDATE workflow_instances
           SET status = 'failed', compensation_phase = 'pending', updated_at = now
         WHERE id = inst.id
        emit outbox event molecule.workflow.failed
             {instanceId, definitionId, definitionVersion,
              reason: "failure_handling_interrupted", trigger}
        audit("workflow.instance.failure_handling_completed", inst.id,
              "recovery completed interrupted failure handling: instance failed, compensation pending")
        # Audit placement (R3, OD-19): this audit row is written INSIDE
        # the per-instance tx (the `audit_row` pattern, proven today in
        # `restart_recovery`'s `wf_recovery` savepoint, workflow.rs:2698).
        # A failed audit rolls the tx back and the pass retries. The audit
        # reason carries a stable `recovery_run_id` (one UUID per recovery
        # pass) so repeated passes are correlatable and never imply
        # multiple external actions (§7).
        commit_tx()
        counts.limboCompleted += 1
        # The instance is now in the "compensation interrupted" bucket
        # (phase 'pending'); the operator resumes via
        # workflow.resume_compensation or abandons via
        # workflow.abandon_compensation (see step 6). Recovery stops
        # here for this instance — it does not start compensation.
        return

    # --- 6. Interrupted compensation: classify, do not execute ---
    # (R4 — OD-20 WAITING_COMPENSATION_PROHIBITED; Correction C:
    # enumerated needs_intervention sources, no wildcard.)
    if comp_interrupted:
        # Recovery does not resume compensation (that executes actions).
        # It records the position for the operator: compensation_position
        # (the next uncompleted compensation.<key>) is already durable
        # in the compensation node rows. NO waiting compensation node
        # exists: waiting compensation is PROHIBITED in v1 (OD-20) —
        # validate_steps refuses wait.signal / wait.timer / wait.window
        # in the compensation list at validation time (VALIDATION_FAILED
        # naming the step key; the definition is not saved), and at
        # dispatch run_compensation treats a Waiting return from a
        # compensation step as a step failure with error code
        # WAITING_COMPENSATION_UNSUPPORTED (covers grandfathered/legacy
        # definitions): the step is recorded failed in failedSteps and
        # compensation continues with the remaining steps. No
        # compensation timer rows, no compensation signal consumption,
        # and no compensation wake-up exist; a compensation timer/signal
        # can never resume forward execution. Compensation node states:
        # pending / running / completed / failed / skipped (NO waiting).
        # State-check compensation nodes are operator-resolved via
        # checkStep — they are NOT a needs_intervention trigger.
        # If the definition is corrupt at this point, phase is 'failed'
        # with DEFINITION_UNAVAILABLE (set at fail time, §4.2). The
        # ONLY trigger for needs_intervention is an unresumable
        # structural inconsistency (missing definition version, corrupt
        # node rows, phase/node mismatch), and the phase may transition
        # to needs_intervention ONLY from pending or running (source
        # guard below). If the phase is already needs_intervention,
        # recovery performs NO write — repeated recovery is an
        # idempotent no-op (no new audit row). (R3: the
        # `needs_intervention` write is its own tx with its audit row
        # inside it, per OD-19; the audit reason carries the pass's
        # `recovery_run_id`, §7.)
        if unresumable_structural_inconsistency(db, inst):
            if inst.compensation_phase in ('pending', 'running'):
                begin_tx()
                UPDATE workflow_instances
                   SET compensation_phase = 'needs_intervention', updated_at = now
                 WHERE id = inst.id
                audit("workflow.compensation.needs_intervention", inst.id,
                      "recovery found unresumable structural inconsistency: {reason}")
                commit_tx()
            # else: phase already 'needs_intervention' -> idempotent
            # no-op: no write, no new audit row (R4, Correction C).
        # Snapshot rebuild (step 3b) still applies if one was needed.
        audit_if_snapshot_rebuilt(db, inst, snapshot)
        return

    if stale is empty:
        # Nothing uncertain. If the snapshot disagreed with the rows, it
        # was rebuilt in step 3b (write + audit in its own tx here).
        # If the instance was 'waiting', it stays 'waiting' with its wait intact.
        # If it was 'running' with no stale node, it stays 'running'.
        # Resume will happen on the next authorized advance.
        audit_if_snapshot_rebuilt(db, inst, snapshot)
        return

    # --- 7. Quarantine uncertain nodes (one transaction) ---
    begin_tx()
    for node in stale:
        UPDATE workflow_exec_nodes
           SET status = 'state-check', locked_by = NULL, lease_expires_at = NULL
         WHERE id = node.id
        append node.node_path to snapshot.uncertainNodes (deduplicated)
    UPDATE workflow_instances
       SET state_json = snapshot, snapshot_hash = sha256(canonical(snapshot)), updated_at = now
     WHERE id = inst.id
    emit outbox event molecule.workflow.resumed_after_restart
         {instanceId, definitionId, definitionVersion,
          expiredLeases: stale.count, uncertainStepCount: stale.count,
          trigger}
    audit("workflow.instance.resumed_after_restart", inst.id,
          "resumed after restart: {stale.count} stale lease(s) expired, step(s) marked state-check: {paths}")
    # Audit placement (R3, OD-19): inside this per-instance tx (the
    # `audit_row` pattern). A failed audit rolls the tx back; the pass
    # retries next tick / next startup. Reason carries `recovery_run_id`.
    commit_tx()   # on error: rollback to savepoint; abort startup (existing rule)
                  # for a startup pass, or log + audit + retry next tick
                  # for a maintenance / on-demand pass (§1).

    # --- 8. Identify uncertain external operations (classification only) ---
    # For each quarantined node, record what Gate 2 / the operator needs:
    #   - action type, attempt number, idempotency key, logical operation id (Gate 2)
    #   - external reference id if any (relay job id, change id, approval id)
    #   - whether the external system is queryable (relay job: yes, by job id;
    #     notification: no -- fire-and-forget; ITSM change: yes, by change id)
    # This step writes NOTHING. It only determines the checkStep prompt the
    # operator sees and the reconciliation path Gate 2 will take.
    for node in stale:
        classify_uncertainty(node)   # -> 'verifiable' | 'unverifiable' | 'pure' (see §4)

    # --- 9. Do NOT resume. ---
    # The instance now waits for checkStep (uncertain nodes) or for the next
    # authorized advance (no uncertain nodes). Recovery ends here.
```

**Idempotence proof sketch:** re-running `recover_instances` over an
already-recovered database finds no `running` node with an expired lease
(they are all `state-check` with leases cleared), no pending limbo
(limbo instances are already `failed` with `compensation_phase='pending'`),
and the same snapshot hash (a rebuilt snapshot recomputes to the same
hash), so no writes occur except the idempotent owner claim (same token,
same value; a renewal by the same owner performs no generation bump, §6).
The existing test
`restart_recovery_expires_stale_lease_and_marks_state_check`
(`workflow.rs:4822-4897`) already asserts the second run is a no-op for
the v0 path; the v1 path must carry the same assertion (doc A §11
criterion 3), extended to: second run returns `limboCompleted: 0`,
`snapshotRebuilt: 0`, and `quarantined: 0` for an already-recovered store.

**Why the lease-expiry check still matters at startup — and why the
maintenance tick is the pass R0 was missing:** a strict reading says
every `running` node at startup is stale (no call can be in flight in a
fresh single-threaded process). The design keeps the expiry check anyway,
because (a) it preserves the existing, tested behaviour exactly for v0
instances; (b) it is the correct rule for a future multi-process deployment
where a second engine process may run recovery while the first still holds
live leases; and (c) it makes recovery safe to run at any time, not only at
startup — the same function serves the maintenance tick and the
`workflow.recover` RPC without a special case. The R0 text promised a
"next recovery pass" for a live-lease node while no such pass existed in
the code (verified: the only lease-expiry comparison is
`restart_recovery` at startup). In R1 that pass is the maintenance tick:
a lease live at startup is re-checked every 60 s while the app is open
and is caught within ~60 s of expiry, and a lease live at maintenance
time belongs to another process (§1, §2).

## 4. Crash scenarios

Each scenario names the durable state before the crash, what recovery
finds, and what happens next. "Window" means the crash happened at that
exact point in the advance sequence (doc A §5.3).

### 4.1 Crash during step execution (the primary window)

| Window | Durable state | Recovery finds | Next step |
|---|---|---|---|
| Before lock tx commits | No node row (or `pending` row) | Not started | Next advance re-selects the node |
| After lock, before/during the action call | Node `running`, lease live → stale after 300 s | Started, outcome unknown | `state-check` + operator `checkStep` (or Gate 2 reconciliation if the action is verifiable — see §4.3) |
| After the action completed, before the outcome tx commits | Same as above — **indistinguishable** from the previous row | Started, outcome unknown | Same as above. This is the irreducible uncertainty window: the external effect may have landed while the record did not. The design never pretends otherwise. |
| After the outcome tx commits | Node `completed`, parent advanced, event in outbox | Completed | Next advance continues from the persisted position |
| During the outbox event insert (inside the same tx) | Tx rolls back; node stays `running` | Started, outcome unknown | Same as the crash-before-outcome row — the atomic tx makes "event written but state not" impossible |

### 4.2 Crash during container transitions

| Window | Durable state | Recovery finds | Next step |
|---|---|---|---|
| After container entry, before any child | Container `running`, position 0 | Container started, no child started | Resume re-enters the container at position 0 |
| After a child completed, before the parent position advance | Impossible: child completion and parent advance are one tx (§A5.3) | — | — |
| Mid-loop, inside iteration `n` | Iteration `n` nodes in their own states; `iterationIndex == n`, `completedIterations == n` | Resume inside iteration `n` at its persisted child index | Iterations `< n` are `completed` and never re-run |
| After iteration `n` completed, before iteration `n+1` began | Impossible as an observable state: the iteration-completion write *is* the `iterationIndex` advance (§A4.3) | — | — |
| After a branch decision, before the branch executed | Decision row committed; condition node `running` inside the selected branch | Decision persisted; branch in progress | Resume inside the selected branch; the condition is **never re-evaluated** |
| Mid-parallel (interleaved execution) | Each branch row in its own state; completed branches keep outputs | Resume round-robins the non-terminal branches | No branch result is lost; `failFast` state is re-derived from branch rows |
| Mid-compensation | **R1 failed-first model (replaces the R0 row):** the instance is ALREADY `failed` (the `failed` transition ran first, in one tx with `compensation_phase=running`); compensation steps have durable node rows under `compensation.<key>`, completed ones `completed`, the next one `pending`/`running`. A crash mid-compensation leaves the instance `failed` with `compensation_phase='running'` (or `'pending'` if recovery completed the failure handling first — limbo, §3 step 5). **Today (verified):** compensation steps get NO `workflow_steps` rows and `fail_instance` (`workflow.rs:2234-2267`) runs compensation FIRST, then sets the instance `failed` (2253-2262), so a crash mid-compensation leaves the instance `running` with an exhausted failed step and no record of which compensation steps ran — that is the limbo case, not this row. | Recovery finds `failed` + phase `pending`/`running` ("compensation interrupted", §2) and classifies it; it does not execute. Next recovery (or the operator) resumes compensation from `compensation_position` via proposed `workflow.resume_compensation` (`workflow:manage`) | Completed compensation steps are never re-run. **R4 (OD-20, WAITING_COMPENSATION_PROHIBITED):** a compensation step returning Waiting is NOT a waiting node — no waiting compensation node exists in v1; the step is recorded failed with `WAITING_COMPENSATION_UNSUPPORTED`, compensation continues with the remaining steps, and the phase outcome follows the existing rule (no failed steps → `completed`, otherwise `partial`). Wait steps in a compensation list are refused at validation time, and no compensation timer row or signal consumption exists. Resume continues from the durable node position only (`compensation_position`). Corrupt definition at fail time → phase `failed` with `DEFINITION_UNAVAILABLE`. `molecule.workflow.step_compensated` is emitted per compensation step. Abandon via proposed `workflow.abandon_compensation` (`workflow:manage`, phase → `abandoned`) |

### 4.3 Crash during an external operation (by action type)

| Action | Verifiable after crash? | How | Recovery path |
|---|---|---|---|
| `relay.job.submit` | **Yes** — the job id is recorded (in the Relay tables and, after Gate 2, as the node's logical operation id) | Query `relay_jobs` by job id for its final status (`closed` + failure code, or still `running`/`acknowledged`) | Gate 2 reconciliation: if the job completed, the node is completed with the job's outcome; if still running, wait or re-attach; if unknown, `state-check` |
| `notification.send` | **No** — fire-and-forget | No record of delivery exists to query | `state-check` + operator decision (a duplicate notification is harmless but must be the operator's call, not the engine's) |
| `itsm.change.*` (requestApproval, schedule, checkConflicts, start/completePrecheck) | **Yes** — the change id is the key | Read the change row: approval state, schedule state, precheck state | Gate 2 reconciliation against the change row |
| `sla.evaluate` | **Yes** — pure read | Re-evaluate (pure/replay-safe, plan §4.3) | Safe to re-run on resume |
| `automation.render` / `human.task` | N/A — both refuse with `UNSUPPORTED_CAPABILITY` at dispatch today | — | — |
| `wait.*` | N/A — no external side effect; the wait is the state | Timer row / signal row / approval row is the record | Left untouched by recovery |
| `control.set_variable` | **Yes** — pure, local | The binding is written in the same tx as the node completion; a crash before the tx leaves the old binding | Safe to re-run (idempotent assignment) |

The `verifiable` / `unverifiable` / `pure` classification is recorded at
recovery time (pseudocode §3 step 6) as a *hint* for the operator and for
Gate 2 — it is not itself a node status, and it does not change the rule
that only `checkStep` (or a Gate 2 reconciliation procedure) resolves an
uncertain node.

### 4.4 Crash during recovery, shutdown, and restart storms

| Scenario | Behaviour |
|---|---|
| Crash mid-recovery (between per-instance txs) | Each instance's recovery is one tx; a crash leaves some instances recovered and some not. The next startup re-runs recovery; recovered instances are no-ops (idempotence, §3), unrecovered ones are processed. No half-recovered instance exists. |
| Crash inside one instance's recovery tx | The SAVEPOINT rolls back; the instance is exactly as before recovery. Startup aborts (existing rule) rather than serving a half-recovered store — the operator restarts the engine and recovery runs again. |
| Repeated restart (restart storm) | Recovery is idempotent (§3); each restart re-scans and finds nothing new. No state accumulates: `uncertainNodes` is deduplicated, `resumed_after_restart` is emitted only when a stale lease is actually found. |
| Lease expires while the app is open (NEW, R1) | Node `running`, lease live at startup (crash shortly after the lock) → the lease expires while the app is open. Today (verified) nothing would ever notice it: no periodic pass exists. In R1 the maintenance tick catches it within ~60 s of expiry → `state-check` + `molecule.workflow.maintenance_recovery` event (§7) [SUPERSEDED NAME — shipped as `molecule.workflow.recovered`, W8]. No operator action beyond the normal `checkStep` path. |
| Crash mid-compensation (NEW, R1 — see also §4.2) | Instance `running` + exhausted failed step, no compensation record (today's compensation-first order, `workflow.rs:2234-2267`) → limbo. Next recovery completes the failure handling in one tx (`failed` + `compensation_phase='pending'` + `failed` event, §3 step 5) → operator resumes via `workflow.resume_compensation` or abandons via `workflow.abandon_compensation`. Under the R1 failed-first model the same crash leaves the instance already `failed` with durable `compensation.<key>` node rows, and recovery resumes from `compensation_position`. |
| Crash during maintenance recovery (NEW, R1) | Per-instance txs; some instances recovered, some not. The next tick retries the unrecovered ones; recovered instances are no-ops (idempotence, §3). The tick failure is logged + audited, never aborts the engine. |
| Long-running action: lease expires, node reclaimed, stale write rejected (NEW, R1) | The 300 s lease bounds the lock, not the call: the call is never killed. If recovery (or another owner) reclaims the node meanwhile, the post-call conditional write returns 0 rows → `STALE_FENCE_REJECTED` (do not retry, do not re-execute; audit; return error). The external effect is uncertain → the node goes to `state-check` + Gate 2 reconciliation (§6). |
| Second-process claim race (R2) | Two processes race the atomic claim (`UPDATE … WHERE owner_token IS NULL OR instance_lease_expires_at < now`, §6.3 — the `owner_token = :new` disjunct was removed in R2; renewal is a separate statement). Exactly one wins; the loser gets 0 rows → `INSTANCE_LEASED`, skips the instance read-only, and audits. No double recovery, no double execution. |
| Crash during legacy conversion (NEW, R1) | The conversion tx rolls back; the instance stays v0 (already required by prompt §11). The next advance retries the conversion; recovery treats the instance as v0 (legacy path, §5) until it converts. |
| SIGTERM mid-advance | The poll loop (`main.rs:152-180`) notices within 200 ms and breaks; the in-flight SQLite tx either commits or rolls back atomically. The node is left `running` with its lease → `state-check` at next startup. There is no graceful drain and none is needed: SQLite is the durability boundary. |
| Machine restart / power loss | WAL mode (`engine.rs:333`) + SQLite atomic commit: either the tx is durable or it is not. A torn write cannot produce a half-written node row. The DEK key file and WAL files are the only files recovery depends on; both live in the data dir. |
| Database contention (`SQLITE_BUSY`) | Single connection, single writer: contention can only arise from a second process. The second process finds live leases and does not advance (§6). `SQLITE_BUSY` on the single writer is a retryable transient. |
| Clock skew (lease timestamps) | Leases use the engine's own UTC clock, written and read by the same process family. A clock jumping *backwards* could make an expired lease look live and delay recovery by up to the skew; a clock jumping *forwards* could expire a live lease early and quarantine a node that was actually in flight. Mitigation (NEW, specified here): recovery treats a lease as stale only if `lease_expires_at < now - 5s` (5 s grace), and the engine logs a warning if the wall clock moves backwards by more than 60 s between reads (detected via a monotonic-clock comparison at startup). Clock discipline remains an operator concern; the design bounds its damage. |

## 5. Corrupt or unsupported state

The engine must not silently reset execution state or restart from the
first step. Each case has a specified, fail-closed response:

| Case | Detection | Response |
|---|---|---|
| Malformed `state_json` (not JSON) | Parse failure in `load_execution_state` | Snapshot treated as `{}`; **rows win** — the snapshot is rebuilt from rows and recovery proceeds. The corruption is audited (`workflow.state.snapshot_corrupt`). The instance is never reset. |
| Malformed node row (bad status string, bad JSON in a JSON column) | Row validation at load (status must be in the enum, §B; JSON columns must parse) | That node is quarantined: status forced to `state-check` (in a tx, with audit), the instance is blocked from advancing, and the operator resolves it via `checkStep`. Sibling nodes are unaffected. |
| Unknown `exec_state_version` (newer than the engine) | Version check in `recover_instance` step 1 | Instance quarantined with `UNSUPPORTED_STATE_VERSION`; readable via `describe`/`getInstance`, never advanced, never converted. The engine starts normally (other instances unaffected) — unlike a *recovery failure*, which aborts startup. |
| Referenced step no longer exists (node path not in the pinned definition) | Path resolution against the pinned definition version at load | Node quarantined (`state-check`, `DEFINITION_MISMATCH`); the instance is blocked. This should be impossible (definitions are append-only and pinned) — if it happens, it indicates database tampering or a bug, and the operator investigates rather than the engine guessing. |
| Definition version unavailable (definition row missing) | `load_definition_version` fails | Instance quarantined with `DEFINITION_UNAVAILABLE`; readable, never advanced. Never deleted. |
| Required output missing (a `steps.<key>.output` reference names a node with no output) | Reference resolution at dispatch | The referencing node fails with `REFERENCE_MISSING` (retryable: false) — the new resolver's fail-closed rule (doc C §5), replacing today's silent Null for the new resolver only. |
| Inconsistent checkpoint (snapshot position disagrees with rows) | Snapshot-vs-rows comparison at load | Rows win; snapshot rebuilt; audit `workflow.state.snapshot_rebuilt`. A *persistent* disagreement across restarts is a bug signal, surfaced in the log — not silently tolerated. In R1 the detection is hash-based: `snapshot_hash` (SHA-256 of the canonical snapshot, same tx as the snapshot write) mismatching the recomputed hash is the trigger (§3 step 3b). |
| Snapshot hash mismatch (NEW, R1) | `snapshot_hash != SHA-256(canonical snapshot recomputed from rows)` | Rebuild the snapshot from rows + audit `workflow.state.snapshot_rebuilt`; proceed with recovery. **Never quarantine for a corrupt snapshot alone** — the snapshot is purely derived (refs/hashes/counters only, no values), so the rows are the authority. |
| Immutable input row corrupt / missing (NEW, R1; archive rule R2) | `workflow_instance_inputs` row absent, unparsable, or failing validation at recovery load (§3 step 3a); or the overflow trigger envelope missing from `workflow_trigger_archive` | Quarantine the instance (`INPUT_UNAVAILABLE`); readable via `describe`/`getInstance`, never advanced. **Never invent input.** The input row is immutable: input_json, trigger envelope + hash + archive ref on overflow (R2 — the envelope lives inline or in `workflow_trigger_archive`, never in the outbox), definition/catalogue versions, `started_by`, `authorized_by`, `delegation_json`, `chain_depth`. An archive miss can only occur through corruption or tampering — no cleanup path can cause it (§3.5 retention contract). |
| Variable row corrupt (NEW, R1) | A `workflow_variables` binding fails validation (bad JSON, value over the 4 KiB cap, checkpoint sequence inconsistent with the instance `variables_version` counter) | Quarantine the instance (`VARIABLE_STATE_CORRUPT`); readable, never advanced, never reset. The operator resolves it; recovery does not guess a binding. |
| Corrupt lease record (unparsable timestamp, garbage owner token) | Lease parse failure | Treated as **expired** (fail-closed towards recovery, not towards execution): the node is quarantined as `state-check`. A corrupt lease never grants continued execution. |
| Missing `workflow_exec_nodes` table (pre-Phase-2 database) | `exec_state_version == 0` | Legacy path: `workflow_steps` rows are the nodes (§C6.2). Not an error. |
| Snapshot `execStateVersion` disagrees with the instance column | Comparison at load | The column wins; the snapshot is rebuilt. |

## 6. Ownership and leases in recovery

### 6.1 Ownership state machine (prose)

An instance is owned by at most one engine process at a time. Ownership
is established by the **owner token**: a UUID minted fresh at each
`Engine::open` and persisted in settings, replacing any previous owner's
token. An instance row carries `owner_token TEXT`,
`owner_generation INTEGER NOT NULL DEFAULT 0`, and
`instance_lease_expires_at TEXT`; a node row carries `locked_by` (the
owner token) and a NEW `fence_generation INTEGER NOT NULL DEFAULT 0`.
The lifecycle is: **unowned** (`owner_token IS NULL`) → **owned**
(claimed by a live token with a live instance lease) → **expired**
(lease lapsed; claimable by the next recovery pass) → **re-owned** (a
different token claims it; generation bumps) or **owned again** (the same
token renews it; generation does NOT bump). A node follows the same
pattern at its own granularity: `pending`/`failed` → `running` (claimed,
fenced) → `completed`/`waiting`/`failed` (conditional write, §6.3) or
`state-check` (reclaimed by recovery).

**Generation bumps ONLY on a claim granted while the previous lease was
lapsed or absent** (R2 — "ownership change" means exactly that, not "a
different token"), **NEVER on renewal**. A same-token reclaim after
expiry DOES bump: the previous generation's lease had lapsed, so every
in-flight write stamped with it is dead. That is what makes the
generation a fence rather than a clock: a write stamped with generation
`g` is valid only while the instance's current generation is still `g`
(§6.3 — the completion write compares against the live parent
generation, not only against the node's own stamped fence). A renewal
extends the lease without changing who owns the instance, so it must not
invalidate in-flight writes.

### 6.2 Fencing model

- **Execution ownership** — which process may run this instance's actions.
  Decided by the owner token + instance lease (§6.3, atomic claim).
- **Lease expiration** — when ownership lapses. The instance lease and
  the node lease are both 300 s; expiry is a timestamp comparison, not a
  revocation protocol. The crashed process's owner token is simply
  abandoned; its leases expire after at most 300 s, and the next recovery
  reclaims them. No token revocation protocol is needed.
- **Fencing** — how a stale writer is detected. Every node write is
  conditional on `locked_by = :mine AND fence_generation = (SELECT
  owner_generation FROM workflow_instances WHERE id = :instance_id)`
  (R2 — the parent instance's CURRENT generation, §6.3).
  A write from a superseded owner returns 0 rows and is rejected, not
  retried.
- **External idempotency** — whether the *external effect* of an action
  can be safely repeated. That is Gate 2's job (logical operation ids,
  idempotency keys), not recovery's.
- **Reconciliation** — how an uncertain external effect is resolved after
  the fact (query the external system by job/change id). Also Gate 2.

**The five-way distinction, stated plainly:** execution ownership decides
*who may act*; lease expiration decides *when that permission lapses*;
fencing decides *whether a completed write is still valid*; external
idempotency decides *whether the effect may be repeated*; reconciliation
decides *what actually happened*. **Fencing prevents double-WRITE, not
double-EFFECT.** A fenced-out write means the local record was not
updated; it says nothing about whether the external call already took
effect — that uncertainty is exactly what `state-check` + Gate 2
reconciliation exist for.

### 6.3 Atomic claim, renewal, and conditional completion (SQL) — CORRECTED (R2)

**The R1 defect, stated exactly.** R1's claim statement served two
different operations with one UPDATE: its predicate contained the
disjunct `OR owner_token = :new`, so the same statement fired for a
renewal (same token, live lease — must NOT bump the generation) and for
a reclaim (same token after expiry, or a different token — MUST bump).
One statement cannot distinguish them, so the rule "bumps ONLY on
ownership change" was unenforceable as written, and the R1 NOTE ("an
implementation must distinguish the two cases") left the distinction to
the implementer. R2 splits the two operations into two statements with
disjoint predicates, and restates the rule so it is checkable in SQL.

**Generation rule (R2, exact).** `owner_generation` increments if and
only if the claim UPDATE below commits — i.e. exactly when a claim is
granted while the previous lease was lapsed or absent. Renewal never
touches the column. A same-token reclaim after expiry DOES bump: the
previous generation's lease had lapsed, so every in-flight write stamped
with it is dead by definition. "Ownership change" therefore means "a
claim granted while the previous lease was lapsed or absent", not "a
different token". The `owner_token = :new` disjunct is REMOVED from the
claim predicate; it conflated renewal with reclaim.

**Renewal first** (owner only, live lease only, no generation bump).
Attempted before any claim, on every advance touching the instance:

```sql
UPDATE workflow_instances
   SET instance_lease_expires_at = :now_plus_300s
 WHERE id = :id
   AND owner_token = :mine
   AND instance_lease_expires_at >= :now;
-- 1 row -> renewed (same owner, live lease). 0 rows -> not a live
-- renewal: either another owner holds a live lease (INSTANCE_LEASED)
-- or the lease lapsed (fall through to the claim below).
```

**Atomic instance claim** (recovery, or the first advance after a crash).
Runs only when renewal returned 0 rows and the lease is lapsed or
absent. ALWAYS bumps the generation when it commits. 0 rows affected
→ owned by another live process → skip, read-only, audit
`INSTANCE_LEASED`:

```sql
UPDATE workflow_instances
   SET owner_token = :new,
       owner_generation = owner_generation + 1,
       instance_lease_expires_at = :now_plus_300s
 WHERE id = :id
   AND (owner_token IS NULL
        OR instance_lease_expires_at < :now);
-- The owner_token = :new disjunct is deliberately ABSENT: a live lease
-- held by the same token is a renewal (above), never a claim. Any row
-- matching this predicate had a lapsed or absent lease, so the bump is
-- always an ownership change under the R2 definition.
```

**Node claim** (atomic). Only `pending`/`failed` nodes with no live lock
may be claimed; the node inherits the instance's current generation as
its fence, read in the same statement; the claimant must own the parent
instance:

```sql
UPDATE workflow_exec_nodes
   SET status = 'running',
       locked_by = :mine,
       lease_expires_at = :now_plus_300s,
       fence_generation = (SELECT owner_generation
                             FROM workflow_instances
                            WHERE id = :instance_id)
 WHERE id = :node
   AND status IN ('pending', 'failed')
   AND (locked_by IS NULL OR lease_expires_at < :now)
   AND (SELECT owner_token FROM workflow_instances WHERE id = :instance_id) = :mine;
-- 0 rows -> already claimed / live -> abort. The fence is stamped from
-- the live parent generation inside the same statement (no TOCTOU).
```

**Completion** (conditional — CORRECTED, R2). The write is conditional
on the node's own fence AND on the parent instance's CURRENT generation,
compared inside the same statement. The same conditional pattern applies
to `waiting` and `failed` outcomes, and to `checkStep` resolution writes
(see below) — every outcome write is fenced:

```sql
UPDATE workflow_exec_nodes
   SET status = 'completed',
       locked_by = NULL,
       lease_expires_at = NULL,
       output_ref = :detail
 WHERE id = :node
   AND locked_by = :mine
   AND fence_generation = (SELECT owner_generation
                             FROM workflow_instances
                            WHERE id = :instance_id);
-- 0 rows -> STALE_FENCE_REJECTED: do not retry, do not re-execute;
-- audit; return error. The effect is uncertain -> state-check +
-- Gate 2 reconciliation.
```

**Why the parent-generation comparison is required (R2).** R1 compared
the completion only against the node's own stamped values
(`locked_by = :mine AND fence_generation = :gen`). That check is
necessary but not sufficient: consider owner A locking node N under
generation 5, A's instance lease expiring, and owner B claiming the
instance (generation 6) without yet running the node quarantine — the
claim and the quarantine are separate steps, and until the quarantine
runs the node row still reads `locked_by = A, fence_generation = 5`. In
that window A's stale completion write matches the untouched node row
and SUCCEEDS, overwriting B's ownership. R1's proof ("the fence
invalidates any write") was therefore false in that window; it held
only if reclaim always quarantined the node first, which the design did
not guarantee atomically. The R2 comparison closes the window: the
write succeeds only while the parent generation still equals the fence
the node was locked under.

**Proof that a stale executor cannot commit after reclaim (R2).** Let
executor E hold token T_old and fence g (stamped when E locked the
node). E's completion write succeeds only if the parent instance's
current `owner_generation` equals g at the instant the UPDATE executes
(the subquery is evaluated inside the same statement). The parent
generation equals g only while no claim has committed since E's lock:
any claim — by any token, including T_old itself after expiry — executes
the claim UPDATE above, which sets `owner_generation = g+1` atomically
in the same statement that takes ownership. Therefore, after any
reclaim, the parent generation is ≠ g, and E's write matches 0 rows —
regardless of whether the node row was touched, regardless of timing,
and regardless of whether E's process is alive or dead. The only way
E's write succeeds is if no reclaim happened, in which case E is still
the legitimate owner. Conversely, a live owner's renewal never bumps
the generation, so in-flight writes by the legitimate owner keep
working: renewal cannot invalidate a live executor. The invariant is
enforced by the row, in one statement — there is no check-then-write
race. ∎

**`checkStep` resolution writes (R2).** A `state-check` node has
`locked_by = NULL`, so the operator's resolution does not hold a fence.
The write is still fenced: `checkStep` runs in one tx that (a)
establishes ownership first — renewal if the lease is live and mine,
claim if lapsed, refuse `INSTANCE_LEASED` if live and another owner's —
and (b) performs the resolution write conditional on the node still
being `state-check` (`WHERE id = :node AND status = 'state-check'`) in
the same tx. 0 rows → the node moved (another operator or recovery
acted first) → refuse, re-read, do not force the write.

**Verified today (for contrast):** there is no lock renewal anywhere; no
`locked_at` column; the lock UPDATE (`workflow.rs:2403-2420`) has NO
`WHERE` status guard (unconditional overwrite); `locked_by` is the static
string `"system:workflow"`; and `state_json` is UPDATEd in exactly one
place repo-wide — `restart_recovery` (`workflow.rs:2686`). All of the
above SQL is NEW/proposed.

### 6.4 Long-running actions

The 300 s lease bounds the **lock**, not the call. A long-running action
is never killed at lease expiry. The sequence is:

1. The call runs past 300 s; the node lease expires.
2. Recovery (startup or maintenance tick) may reclaim the instance
   (generation bump) and quarantine the node: `state-check`, lock
   cleared — or another process may claim it. **R2:** the stale write is
   rejected as soon as ANY claim bumped the parent generation, even
   before recovery quarantines the node row (§6.3 proof).
3. The original call returns and attempts the conditional completion
   write. It returns 0 rows → `STALE_FENCE_REJECTED`. The engine does
   not retry and does not re-execute; it audits and returns an error.
4. The external effect is now uncertain (the call may have landed) →
   the node stays in `state-check` and Gate 2 reconciliation (or the
   operator via `checkStep`) resolves it.

If the call returns *before* any reclaim, the conditional write succeeds
normally — the lease having expired in the meantime does not matter, only
whether the parent generation still equals the fence at write time.

### 6.5 Concurrent-engine scenarios

| Scenario | Behaviour |
|---|---|
| Second engine starts while the first is alive | It mints its own owner token. Its recovery finds live instance leases held by the first process's token and skips those instances read-only (`INSTANCE_LEASED` audit). It serves reads only for them. |
| Second engine's recovery races the first's | The atomic claim (§6.3) admits exactly one winner per instance; the loser gets 0 rows and skips. No double recovery, no double execution. |
| First engine crashes; second engine already running | The crashed token's leases expire after ≤ 300 s; the second engine's next recovery pass (startup, maintenance tick, or on-demand) reclaims them with a generation bump — the parent-generation comparison (§6.3 proof) invalidates any write the crashed process might still attempt, even before the node row is touched. |
| Operator runs `workflow.recover` while another engine owns instances | Same as the second-engine case: owned instances are skipped, `skippedOwnedByOther` counts them, and the RPC returns the counts (§3). |
| Engine exits cleanly | **Leases are NOT released on clean shutdown.** The next process reclaims them after expiry (≤ 300 s) exactly as after a crash. Releasing on shutdown would add a shutdown-time write path with its own crash window and buys nothing: the reclaim path already handles it. Shutdown today (verified): SIGTERM/SIGINT flag or stdin EOF → loop exits → flush → exit; no Drop hook; the Relay worker is not killed on engine exit. |

### 6.6 Ownership and leases in recovery (retained rules)

- **Instance lease:** claimed at recovery (pseudocode §3 step 2) and renewed
  on every advance touching the instance. A second engine process that
  finds a live instance lease **does not run recovery on that instance and
  does not advance it**; it serves reads only. This is the multi-process
  safety property the current code lacks (today there is no instance-level
  lease at all — inspector evidence: `grep -ri lease` hits are confined to
  the step lease).
- **Node lease:** 300 s (`STEP_LEASE_SECS`), cleared on every outcome. Only
  expired/absent leases are reclaimed, and only by recovery. A live lease
  is never pre-empted — including by an operator: `checkStep` refuses a
  node whose lease is still live (the operator waits for expiry or for the
  in-flight call to finish). Rationale: pre-empting a live lease could
  double-execute an action that is currently running.
- **Duplicate invocation protection:** recovery's claim is a single
  atomic `UPDATE` (§6.3) — two processes racing recovery cannot both
  claim the same instance. `workflow.advance` re-reads the instance row
  and refuses with `INSTANCE_LEASED` if the owner token is not its own.
- **Stale ownership after a crash:** the crashed process's owner token is
  simply abandoned; its leases expire after at most 300 s, and the next
  recovery reclaims them. No token revocation protocol is needed.
- **Manual intervention states:** `state-check` (uncertain nodes),
  quarantined instances (§5), `cancelled`, **pending /
  `needs_intervention` compensation phases, and limbo instances**
  (running + exhausted failed node, before recovery completes the failure
  handling) are the states that require an operator. All are visible
  through `describe` (which lists node statuses, uncertain nodes, the
  compensation phase, and the quarantine reason) — no separate
  intervention queue is needed in v1.
- **Terminal states:** `completed`, `failed`, `cancelled` (instances);
  `completed`, `failed`, `skipped`, `cancelled` (nodes). **Terminal is
  forever (R4-qualified):** the rule holds for the forward lifecycle and
  for terminal compensation phases (`completed`, `partial`, `failed`,
  `abandoned` — `not_started` is INITIAL, not terminal). The defined
  exception is the enumerated rule-2a compensation transitions on a
  `failed` instance: `not_started → running` (instance fails with a
  non-empty compensation list), `not_started → failed` (corrupt /
  unparseable definition at fail time, `DEFINITION_UNAVAILABLE`),
  `pending → running` / `pending → needs_intervention` /
  `pending → abandoned`, `running → completed` / `partial` / `failed` /
  `needs_intervention` / `abandoned`, `needs_intervention → running` /
  `abandoned` (full table in doc B §6; `needs_intervention` is entered
  ONLY from `pending` or `running`, and repeated recovery on an already
  `needs_intervention` phase is an idempotent no-op). No transition out
  of a terminal compensation phase exists: never rewrite
  `compensation_phase`, never reopen completed/abandoned compensation,
  never restart forward execution as a workaround — remediation after a
  terminal outcome uses a separate remediation/follow-up record (a new
  workflow instance or an incident). The only other exception is the
  explicit `checkStep` `retry` path from `state-check`, which is not a
  terminal state. Note the R1 refinement: `failed` is terminal for the
  *workflow*, but compensation is a post-terminal phase of a failed
  instance (`compensation_phase`: `not_started | pending | running |
  completed | partial | failed | needs_intervention | abandoned`), so a
  failed instance may still have compensation work outstanding without
  ceasing to be terminal. Compensation node states are `pending` /
  `running` / `completed` / `failed` / `skipped` (NO waiting — R4,
  OD-20); a failed compensation node is never retried by an operator in
  v1 (no operator retry policy is defined; recorded as a possible
  future decision).

## 7. Recovery events and audit — the single durability contract (REWRITTEN — R3)

**The contract.** For every workflow state change — instance transition,
execution-node change, compensation progress, recovery decision,
maintenance invocation, operator action — the following holds (TARGET,
OD-19; see "today vs target" below):

| Record | Transaction boundary | Failure behaviour |
|---|---|---|
| State rows (instance + node rows touched by the transition) | One `in_tx` tx per transition (existing `in_tx` SAVEPOINT pattern) | Rollback on failure; nothing visible |
| Outbox event intent | SAME tx as the state rows (enqueue inside `in_tx`) | Rolls back with the state change; no event without the state, no state without the event intent |
| Audit row | SAME tx as the state rows (the `audit_row` pattern) | A failed audit rolls the transition back and fails the operation visibly and retryably; nothing proceeds unaudited once OD-19 lands |

**Today vs target (verified at `ef6ca6e`, doc A §2.11).** The state +
outbox-event atomicity above is VERIFIED current behaviour for
workflow/ITSM/relay (enqueue inside `in_tx`; test
`outbox_emission_is_atomic_with_rollback`, workflow.rs:4928-5000) — with
documented best-effort exceptions: ECA `notification.sent`
(events.rs:2318, no `in_tx` anywhere in events.rs), check-run emits
(checks.rs:3195, 3324, 3449, 3484 outside `in_tx`), login-failure/MFA
paths (handlers.rs:1445, 1464, 1487, 1763 — standalone, acknowledged
best-effort, "the audit row above is the authoritative record"). The audit
row, by contrast, is TODAY written through two paths: the general
`Engine::audit` (engine.rs:567-603) has no transaction of its own and is
called with its result discarded (177 sites repo-wide; all 23 workflow.rs
sites outside any `in_tx` closure — post-commit autocommit INSERTs), so a
refused audit write is silently dropped and a state transition can commit
while its audit row is lost; the second path is
`workflow.rs::audit_row` (442-480), which runs INSIDE the `wf_recovery`
savepoint of `restart_recovery` with `?` (workflow.rs:2698 — a failed
audit row aborts startup) and the relay's `audit_row` inside `in_tx`
with `?` (7 of 9 sites). **The R0/R1/R2 sentence "recovery audit rows are
written inside the per-instance recovery transaction (existing pattern,
workflow.rs:2670-2704)" is true ONLY for the `restart_recovery` path** —
it describes `audit_row` inside the `wf_recovery` savepoint, not the
general `Engine::audit` pattern. The R3 correction: the recovery
pseudocode in §3 uses the in-tx `audit_row` pattern for every recovery
audit row (steps 3b/5/6/7), and OD-19 extends that pattern to ALL
workflow audit rows in Phase 2. Until OD-19 lands, the two paths above
are the actual behaviour — do not quote "audit is inside the transaction"
as current behaviour for ordinary transitions.

**Failure matrix (what happens when the pieces disagree).**

| Combination | Today | Target (OD-19) |
|---|---|---|
| State commits, audit fails | Routine: row dropped, success returned, no retry/reconciliation; `verify_audit_chain` is read-only, no replay | Impossible: the audit is in the same tx, so the failed audit rolls the transition back and the operation fails visibly |
| Audit commits, state rolls back | CAN happen across separate steps (`check_step` audits at 3898 then `fail_instance` fails swallowed; signal audits at 3640 then advance fails) — an audit row can claim a transition that never landed | Impossible within one operation: one tx, one commit |
| Crash between state commit and separate audit persistence | State+event durable, no audit row, no reconstruction | Impossible: same tx |
| Recovery repeats the same transition | Retried advance can produce duplicate audit rows (fresh UUIDs, no idempotency) | Idempotent: the recovery audit reason carries a stable `recovery_run_id` (one UUID per recovery pass); a repeated pass over already-recovered rows is a no-op and emits nothing new (§3, §9 row 26) |
| Audit write refused by content validation | `validate_audit_content` (secret_scan.rs:268-294) rejects, never redacts — the row is dropped, never sanitized | Same content rule; the difference is the failure is visible (tx rollback + error) instead of silent |

**Fail-closed policy per operation class (TARGET, OD-19).**

| Operation class | Audit unavailable → behaviour |
|---|---|
| Security-sensitive authorization changes (role/permission grants, user creation/deletion, recovery of a locked-out admin) | FAIL CLOSED: the change is refused, nothing is written, the refusal is returned as an error. An authorization change that cannot be audited must not happen. |
| Workflow execution progress (step completion, instance advancement, compensation progress) | FAIL CLOSED once OD-19 lands: the transition tx rolls back and the operation fails visibly and retryably (the step is retried on the next authorized advance; no partial state). TODAY: best-effort — the transition commits and the audit row is lost (documented gap). |
| Recovery (startup, maintenance, on-demand) | FAIL CLOSED per instance: a failed audit rolls that instance's recovery tx back; the pass continues to the next instance (maintenance/on-demand) or aborts startup (startup recovery, existing rule). The pass retries next tick / next startup. Recovery audit rows already use the in-tx `audit_row` pattern today (`restart_recovery`), so this class is the first to reach the target. |
| Compensation (resume/abandon, compensation step completion) | Same as execution progress: target fail-closed (tx rollback + visible error); today best-effort (documented gap). A compensation transition whose audit fails must not be recorded as completed. |
| Read-only inspection (`describe`, `getInstance`, `listInstances`, audit reads) | NEVER fail-closed on audit: reads do not write audit rows for themselves, and a read must never be refused because an audit write would fail. (Denials of writes are themselves audited where a session actor exists — doc B §8 rule 1.) |

**Outbox atomicity contract.** Event intent is committed atomically with
the state change for workflow/ITSM/relay (verified today, above). The
resulting delivery/recovery contract: an event in the outbox implies its
state change committed; a rolled-back state change leaves no event; a
crash after commit leaves the event pending in the outbox for the existing
dispatcher (delivery backoff exponential with deterministic jitter,
capped at 60 s, `MAX_DELIVERY_ATTEMPTS = 10`). The documented
best-effort exceptions (ECA `notification.sent`, check-run emits,
login/MFA paths) carry a weaker contract: the event may be emitted
without the state change's tx, or the audit row may be the only record —
those paths are notification-only and never drive workflow resumption, so
the weaker contract is accepted and recorded here, not hidden. Recovery
never re-emits an event for an already-recovered instance (idempotence,
§9 rows 17/26).

**Idempotent audit/recovery behaviour.** Repeated recovery must not create
misleading duplicate state transitions or falsely imply multiple external
actions. Each recovery pass mints one `recovery_run_id` (UUID, generated
at pass start, carried in every audit reason and event payload field for
that pass — e.g. `recovery_run_id: "<uuid>"` in the
`resumed_after_restart` / `maintenance_recovery` audit reason) [SUPERSEDED — shipped audit/event names are `recovered` / `resumed_after_restart`]. A
repeated pass over already-recovered rows finds the rows already in their
post-recovery state and emits nothing (no new event, no new audit row).
Audit-event deduplication (same `recovery_run_id` + same instance + same
transition) is NOT external side-effect idempotency: recovery performs no
external actions, so there is no external effect to dedup; detailed
external idempotency remains Gate 2 (stable logical operation identities).

**Recovery events (unchanged from R1/R2, restated for the contract).**
Recovery emits exactly one event per affected instance
(`molecule.workflow.resumed_after_restart`, payload: instance id, definition
id/version, `expiredLeases` count, `uncertainStepCount`,
`recovery_run_id`) and one audit row per affected instance — both inside
the per-instance recovery transaction (the in-tx `audit_row` pattern).
Recovery **never** emits an event for an unaffected instance (no noise),
and never emits step-level events during recovery (the step transitions
are recorded by the `state-check` status change itself, visible in
`describe`).

**Maintenance passes (NEW, R1)** follow the same rule with a distinct
event name so a maintenance pass is distinguishable from a startup pass in
the outbox: one `molecule.workflow.maintenance_recovery` event per [SUPERSEDED NAME — shipped as `molecule.workflow.recovered`]
affected instance, with the **same payload shape** as
`resumed_after_restart` plus a `trigger` field (`"maintenance"` or
`"on_demand"`; startup passes carry `"startup"`) and `recovery_run_id`,
and one audit row per affected instance. A maintenance tick that finds
nothing affected emits nothing and writes nothing (except the idempotent
owner claim). A maintenance-pass failure is logged + audited (one audit
row for the pass failure itself) and retried next tick; it never aborts
the engine (§1). Maintenance audit attribution: tick path actor
`system:maintenance` (OD-18, doc A §7.1); on-demand path actor is the
Admin's user id.

**Compensation events (R3).** Compensation progress is audited and
emitted as its own lifecycle, separate from forward execution:
`workflow.compensation.started` / `workflow.compensation.completed` /
`workflow.compensation.abandoned` (proposed audit actions) and
`molecule.workflow.step_compensated` per compensation step completion
(event type registered today, never emitted). Each carries the instance
id, the compensation step key, and the phase transition; none implies the
forward workflow reopened (doc B §6).

Recovery diagnostics name **node paths and error codes only** — never input
values, payloads, or outputs (doc A §10). The `checkStep` prompt the
operator sees lists, per uncertain node: node path, action type, attempt
number, whether the action is verifiable (and how), and the external
reference id if any. It never shows a secret, an input value, or a full
error message.

## 8. What recovery does NOT do

- It does not advance any instance (no re-execution at startup).
- It does not fire timers (a due timer waits for the next manual
  `workflow.processTimers` call — verified current behaviour, and unchanged
  by this design; auto-firing timers needs the BLOCKER-4 invoker decision).
- It does not perform any compensation wake-up (NEW, R4 — OD-20): with
  waiting compensation prohibited there is no compensation timer to fire
  and no compensation signal to consume, so there is no compensation
  wake-up for recovery to perform; `processTimers` / `signal_instance`
  terminal behaviour is unchanged (timers are silently marked fired and
  terminal instances skipped; signals are refused for terminal
  instances).
- It does not dispatch the outbox (delivery remains manual RPC).
- It does not consume `workflow_signals` rows (including relay
  `consumed=0` rows — verified: no consumer exists; resumption always
  requires an explicit `workflow.signal` call). Signal payloads are
  stored but never delivered to later steps (verified).
- It does not reconcile Relay jobs (no `relay_jobs` rows are touched at
  startup — verified: no reclaim exists). Gate 2 defines reconciliation;
  until then, a mid-flight Relay job leaves its step in `state-check`.
- It does not convert v0 instances eagerly (§C6.2 — lazy conversion on
  first advance).
- **Maintenance recovery does not do any of the above either** — in
  particular it does not advance, fire timers, dispatch the outbox, or
  consume signals, exactly as startup recovery does not (§1). The only
  thing a maintenance pass adds over startup recovery is *when* the same
  algorithm runs, not *what* it is allowed to do. The one exception to
  "recovery performs no status transition" remains the limbo completion
  in §3 step 5, which is a local bookkeeping transition, not an
  execution.

## 9. Crash-injection matrix (NEW, R1)

Every row is a crash point that must have an automated test: inject the
crash (kill the engine process, or fail the tx) at the named point and
assert the expected state, the recovery action, and whether an operator
is needed. The matrix uses the R1 model throughout — fencing (§6),
failed-first compensation (§2, §4.2), derived snapshot with
`snapshot_hash` (§3 step 3b, §5). R4 adds rows 29–33 (Corrections A–C).
"Tx boundary" names the transaction
that either commits or rolls back atomically; there is no in-between.

| # | Crash point | Transaction boundary | Expected state after crash | Recovery action | Operator intervention? | Automated test |
|---|---|---|---|---|---|---|
| 1 | Before instance ownership claim | No tx has run; instance row untouched | Instance `running`/`waiting`, previous owner token (or NULL), lease as before | Next recovery claims it (atomic claim, §6.3) or skips it if another live process owns it | No | `recovery_claims_unowned_instance` |
| 2 | After ownership claim (claim tx committed, before any node work) | Claim tx committed; node work not started | Instance owned by the new token, generation bumped, lease `now+300s`; nodes untouched | Next pass re-claims (same token; renewal, no generation bump) and proceeds normally | No | `recovery_reclaim_is_idempotent` |
| 3 | Before node claim | Node-claim tx not committed | Node `pending`/`failed`, `locked_by` NULL | Next advance / recovery re-selects the node; nothing to quarantine | No | `advance_retries_unclaimed_node` |
| 4 | After node claim (lock tx committed, before/during the action call) | Lock tx committed; action call in flight or not yet started | Node `running`, `locked_by` = owner token, `fence_generation` = instance generation, lease live → stale after 300 s | Recovery quarantines to `state-check` after lease expiry (§3 step 7) | Yes — `checkStep` (or Gate 2 reconciliation if verifiable) | `restart_recovery_expires_stale_lease_and_marks_state_check` (existing, `workflow.rs:4822-4897`) |
| 5 | During action execution | No outcome tx yet; the call may or may not have taken effect externally | Node `running`, lease live → stale | Same as row 4: `state-check` after expiry; the irreducible uncertainty window (§4.1) | Yes — `checkStep` / Gate 2 | `crash_during_action_leaves_state_check` |
| 6 | After external effect, before local commit | Outcome tx not committed → rolls back | Node still `running` (indistinguishable from row 5); external effect may have landed | Same as row 5: `state-check`; Gate 2 reconciliation queries the external system by job/change id | Yes — `checkStep` / Gate 2 | `crash_after_effect_before_commit_is_uncertain` |
| 7 | After local completion commit | Outcome tx committed (node `completed` + parent advance + outbox event, one tx) | Node `completed`, position advanced, event in outbox | None needed; next advance continues from the persisted position | No | `crash_after_commit_resumes_past_node` |
| 8 | During branch decision persistence | Decision write is its own tx; either committed or rolled back | Decision row committed (branch in progress, condition node `running` inside it) OR no decision row (branch not entered) | If committed: resume inside the selected branch; the condition is never re-evaluated. If rolled back: the branch decision is re-made on resume | No | `crash_during_branch_decision` |
| 9 | During loop iteration creation | Iteration-creation write is one tx with the `iterationIndex` advance | Either iteration `n` exists with its nodes in their own states, or it does not exist and `iterationIndex` still points at `n-1` | Resume inside iteration `n` at its persisted child index, or create iteration `n` on resume; iterations `< n` are `completed` and never re-run | No | `crash_during_loop_iteration_creation` |
| 10 | After iteration completion | Iteration-completion write *is* the `iterationIndex` advance (one tx, §A4.3) | `iterationIndex == n+1`, `completedIterations == n+1`; iteration `n` nodes `completed` | Resume starts iteration `n+1`; no re-run of iteration `n` | No | `crash_after_iteration_completion` |
| 11 | During nested container execution | Child completion + parent position advance are one tx (§A5.3) | Container `running`, position at the last committed child; the in-flight child is `running` with a live lease → stale | Recovery quarantines the stale child to `state-check`; resume re-enters the container at the persisted position | Yes, only if a child is quarantined — otherwise No | `crash_during_nested_container` |
| 12 | During compensation | Compensation-step completion is one tx per step; durable node rows under `compensation.<key>` (R1 failed-first model) | Instance already `failed`; `compensation_phase='running'` (or `'pending'` if recovery completed the failure handling first); completed compensation steps `completed`, the next `pending`/`running` | Recovery classifies as "compensation interrupted" (§2, §3 step 6) and does not execute; operator resumes via `workflow.resume_compensation` from `compensation_position`, or abandons via `workflow.abandon_compensation`. R4 (OD-20): no waiting compensation node exists — a compensation step returning Waiting is recorded failed (`WAITING_COMPENSATION_UNSUPPORTED`), never waited on | Yes — resume or abandon compensation | `crash_during_compensation_resumes_from_position` |
| 13 | During lease renewal | Renewal is a single `UPDATE workflow_instances SET instance_lease_expires_at=:now+300 WHERE id=:id AND owner_token=:mine AND instance_lease_expires_at >= :now` (R2 — live lease only, never bumps the generation; a lapsed lease is a claim, not a renewal) | Lease is either extended by 300 s or still at its previous expiry | If not extended, the lease expires on schedule and the next recovery pass reclaims the node/instance normally; no corruption is possible | No | `crash_during_lease_renewal` |
| 14 | After lease reclamation | Reclaim tx committed (node → `state-check`, lock cleared) | Node `state-check`, `locked_by` NULL, `lease_expires_at` NULL; path in `snapshot.uncertainNodes` | None from recovery (already done); the original call, if it later returns, hits `STALE_FENCE_REJECTED` on its conditional write (§6.4) | Yes — `checkStep` / Gate 2 for the uncertain node | `crash_after_lease_reclamation` |
| 15 | During snapshot reconstruction | Snapshot + `snapshot_hash` are written in the same tx as the snapshot write (§3 step 3b) | Either the rebuilt snapshot + hash are committed, or the old snapshot/hash remain (mismatch persists) | Next recovery recomputes the hash, finds the mismatch again, and rebuilds; rows are always the authority, so no state is lost | No | `crash_during_snapshot_reconstruction` |
| 16 | During legacy conversion | Conversion tx rolls back; the instance stays v0 (already required by prompt §11) | Instance v0, `workflow_steps` rows untouched, no `workflow_exec_nodes` rows created | Recovery treats it as v0 (legacy path, §5); the next advance retries the conversion | No | `crash_during_legacy_conversion_stays_v0` |
| 17 | During recovery | Per-instance txs (SAVEPOINT per instance, §3); a crash leaves some instances recovered and some not | Recovered instances are in their post-recovery state; unrecovered ones are exactly as before recovery; no half-recovered instance exists | Next recovery pass re-runs; recovered instances are no-ops (idempotence, §3), unrecovered ones are processed. At startup a crash inside one instance's tx aborts startup (existing rule); in a maintenance pass the failure is logged + audited and retried next tick | No | `crash_during_recovery_is_idempotent` |
| 18 | During cancellation | Cancel is one tx on the instance row AND all non-terminal node rows (R1 design, doc B I-7 — closes the §A2.5 orphan gap; today, verified: `cancel_instance`, `workflow.rs:3654-3695`, touches only the instance row — a running step stays `running` forever and recovery never sees it, because the instance is `cancelled`) | Either the whole tx committed (instance `cancelled`, all non-terminal nodes `cancelled`, no orphan) or it rolled back (instance still `running`/`waiting`, nodes unchanged) | Recovery excludes `cancelled` instances from scans; their nodes are already terminal, so no stale lease can arise. A crash mid-cancel leaves the instance non-terminal, so the next recovery pass sees it normally | No | `crash_during_cancellation` (asserts the `cancelled` instance row AND that no node row remains `running`; asserts the tx is atomic — cancel of a running instance with a stale step either cancels both or neither) |
| 19 | During a maintenance tick (NEW, R1; Phase 2 work per OD-16, R2) | Per-instance txs, as in row 17; the tick itself holds no tx across instances | Some instances recovered, some not; the tick's in-flight guard state is in Electron main only (not durable) | Next tick (60 s) retries the unrecovered instances; recovered ones are no-ops. Tick failure is logged + audited, never aborts the engine (§1, §7) | No | `crash_during_maintenance_tick_retries_next_tick` |
| 20 | During failure-handling completion — the limbo step (NEW, R1) | The limbo completion is one tx: `status='failed'` + `compensation_phase='pending'` + `failed` event (§3 step 5) | Either the tx committed (instance `failed`, phase `pending`) or it rolled back (instance still `running` + exhausted failed node — still limbo) | Next recovery pass retries the limbo completion; if committed, the instance follows the compensation resume/abandon path | Yes — resume or abandon compensation (after the transition lands) | `crash_during_limbo_completion_retries` |
| 21 | Stale fence write rejection (NEW, R1; parent-generation comparison R2 — §6.3) | The conditional completion write returns 0 rows (§6.3); no tx commits a node outcome. The write compares against the parent instance's CURRENT generation, so it is rejected even when the reclaiming owner has not yet quarantined the node row | Node is `state-check` (reclaimed) or still `running` under a new owner; the late write changed nothing | Recovery leaves the node in `state-check`; Gate 2 reconciliation / `checkStep` resolves the uncertain external effect. The engine does NOT retry and does NOT re-execute | Yes — `checkStep` / Gate 2 | `stale_fence_write_is_rejected_not_retried` |
| 22 | Snapshot hash mismatch (NEW, R1) | No crash tx involved — the mismatch is detected at load (§3 step 3b) | `snapshot_hash` differs from the hash recomputed from rows, or `state_json` is unparseable | Recovery rebuilds the snapshot from rows + audits `workflow.state.snapshot_rebuilt` and proceeds; it never quarantines for a corrupt snapshot alone (§5) | No | `snapshot_hash_mismatch_rebuilds_from_rows` |
| 23 | During compensation resume (NEW, R3) | `resume_compensation` executes compensation steps one tx per step (node completion + `compensation_position` advance + `step_compensated` event; audit row per OD-19) | Instance `failed`, phase `running`; completed compensation steps `completed`, the next `pending`/`running` | Recovery classifies as "compensation interrupted" (§2, §3 step 6) and does not execute; the operator resumes again from `compensation_position` — no step re-runs. R4 (OD-20): no waiting node — resume continues from the durable node position only; a compensation step returning Waiting is recorded failed (`WAITING_COMPENSATION_UNSUPPORTED`) | Yes — resume compensation | `crash_during_compensation_resume_resumes_from_position` |
| 24 | Maintenance authorization forgery (NEW, R3; OD-18) | No crash tx involved — an authorization test, not a crash point | Renderer/HTTP/preload attempt to invoke `workflow.recover` | Refused at every layer: method absent from the preload allow-list; main's IPC handler denies it by method name; the proxy denies it by method name (403, no engine call); the engine refuses without a valid per-launch token delivered via the inherited pipe at spawn (POSIX fd 3; Windows inherited handle — doc A §7.1, R5 Correction A) (never via environment — env-var transport rejected, R4 OD-21) or Admin session; forged `actor`/`principal` fields ignored | No state change; denial audited | No — authorization test, not a recovery case | `renderer_cannot_invoke_maintenance`, `http_cannot_invoke_maintenance`, `forged_principal_field_ignored` |
| 25 | State tx commits, audit write fails (NEW, R3; OD-19) | The state tx committed; the audit write (outside the tx today) is refused | State+event durable; audit row missing (TODAY). TARGET: the audit row is inside the tx, so the failed audit rolls the transition back — this crash point cannot occur | TODAY: documented gap — no reconstruction, no retry; the outbox event is the record. TARGET: the operation fails visibly and retryably; the test asserts the target | No (today) / Yes — retry the operation (target) | `audit_failure_rolls_back_transition` (target) + `audit_failure_today_drops_row` (documents the gap) |
| 26 | Repeated / duplicate recovery invocation (NEW, R3) | Two recovery passes over the same rows (sequential repeats, or overlapping passes) | First pass: rows in post-recovery state, one event + one audit row per affected instance (carrying `recovery_run_id`). Second pass: rows already recovered | Second pass is a no-op: no new event, no new audit row, no duplicate state transition. Overlapping passes cannot double-quarantine: the second finds the rows already `state-check` | No | `repeated_recovery_is_idempotent`, `duplicate_recovery_invocation_emits_nothing_new` |
| 27 | Unauthorized operator action (NEW, R3) | No crash tx involved — an authorization test | `workflow.resume_compensation` / `workflow.abandon_compensation` invoked without `workflow:manage` | Refused with no write; the refusal is audited where a session actor exists (denied-attempt audit row) | No state change | No — authorization test | `unauthorized_compensation_resume_refused`, `unauthorized_compensation_abandon_refused` |
| 28 | Crash between state commit and audit persistence (NEW, R3; OD-19) | State tx committed; separate audit write not yet persisted | TODAY: state+event durable, audit row missing, no reconstruction. TARGET: impossible — audit row in the same tx | TODAY: documented gap (the outbox event is the record). TARGET: the two commit or roll back together; this crash point cannot occur | No | `crash_between_state_and_audit_target_impossible` (target) + documents today's gap |
| 29 | Repeated recovery on an already-`needs_intervention` phase (NEW, R4; Correction C) | No write occurs — the per-instance tx (if any) commits nothing for this phase | Phase already `needs_intervention` (entered earlier from `pending` or `running` on an unresumable structural inconsistency) | Recovery performs NO write and emits NO new audit row — an idempotent no-op (§3 step 6 source guard: `needs_intervention` is entered ONLY from `pending` or `running`) | No | `repeated_recovery_on_needs_intervention_is_noop` |
| 30 | Transition attempt out of a terminal compensation phase (NEW, R4; Correction C) | The attempted transition is refused before any write; no tx commits a phase change | Phase `completed` / `partial` / `failed` / `abandoned` (terminal); a transition is attempted (e.g. abandon on `abandoned`, resume on `completed`) | Refused: no write, no new audit row. A repeated terminal transition returns the current state as an idempotent no-op success. Remediation uses a separate remediation/follow-up record (new workflow instance or incident); `compensation_phase` is never rewritten and forward execution is never restarted as a workaround | No | `terminal_compensation_phase_transition_refused`, `repeated_terminal_transition_is_noop` |
| 31 | Compensation step returns Waiting (NEW, R4; OD-20, WAITING_COMPENSATION_PROHIBITED) | The compensation step's dispatch tx (step recorded failed; compensation continues with the remaining steps) | A grandfathered/legacy definition with a wait step in the compensation list, or a wait step that passed validation before the prohibition (new definitions are refused at validation time with `VALIDATION_FAILED`) | `run_compensation` treats the Waiting return as a step failure: error code `WAITING_COMPENSATION_UNSUPPORTED`, the step is recorded failed in `failedSteps`, compensation continues with the remaining steps; the phase outcome follows the existing rule (no failed steps → `completed`, otherwise `partial`). No compensation timer row, no signal consumption, no stuck wait — there is no compensation wake-up for recovery to perform (§8) | No | `waiting_compensation_step_fails_unsupported` |
| 32 | Maintenance token missing / invalid / expired (NEW, R4; OD-21) | No tx — refused before `recover_instances` runs | `workflow.recover` invoked without a valid per-launch token: token absent, wrong, or from a previous launch | Refused, no recovery side effect, denial audited; the pass retries on the next tick with the current token. The token is delivered only via the inherited pipe at spawn (POSIX fd 3; Windows inherited handle — doc A §7.1, R5 Correction A), never via environment; a missing, malformed, truncated, or unreadable descriptor/handle aborts engine startup fail-closed | No | `maintenance_token_missing_refused`, `maintenance_token_invalid_refused`, `maintenance_token_expired_refused` |
| 33 | Engine restart invalidates the maintenance token (NEW, R4; OD-21) | No tx | Engine restarted; Electron main minted a fresh token at spawn | The old token is refused after restart; the new token re-establishes authority. Token lifetime is exactly one engine lifetime; rotation is revocation | No | `restart_invalidates_maintenance_token` |

**Note on row 18 (cancel) — R3 correction.** The R2 note said the
cancel-orphan fix was "not specified, belongs to a later gate". That
contradicts doc B I-7 and doc A §11 item 8, which specify the fix IN this
gate: cancel sets all non-terminal node rows → `cancelled` in the same tx
as the instance row (doc B I-7). The R3 position: the fix IS specified in
this gate (row 18 above); the verified defect in TODAY's code
(`cancel_instance` touches only the instance row; `restart_recovery`
scans only `running`/`waiting` instances) is the reason the fix exists,
not a reason to defer it. `checkStep` today also never removes the key
from `uncertainSteps` (verified, `check_step` `workflow.rs:3826`), and
`cancel_instance`'s interaction with compensation phases (`abandoned` on
cancel of a limbo instance, §2) is the specified escape hatch for the
limbo case only.
- **Maintenance recovery does not do any of the above either** — in
  particular it does not advance, fire timers, dispatch the outbox, or
  consume signals, exactly as startup recovery does not (§1). The only
  thing a maintenance pass adds over startup recovery is *when* the same
  algorithm runs, not *what* it is allowed to do. The one exception to
  "recovery performs no status transition" remains the limbo completion
  in §3 step 5, which is a local bookkeeping transition, not an
  execution.