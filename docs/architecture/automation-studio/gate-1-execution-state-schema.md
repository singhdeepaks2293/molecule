# Gate 1 — Execution-State Schema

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
> `8542131`, `f15d1f9`, `e580460`, `38b00d6`, `3a504c0`, `54239a9`), so the file:line
> evidence stands.
> The R4 claim that the five documents were "uncommitted working-tree
> changes" with "no commit or push" is corrected here: R4 was committed as
> `08435a3` and pushed 2026-12-04. The R5 claim that the five documents
> were "uncommitted working-tree changes" with "no commit or push" is
> likewise corrected here: R5 was committed as `8542131` and pushed
> 2026-12-04. The R5 revisions in this file are committed at `8542131`.
> The R6 claim that the five documents were "uncommitted working-tree
> changes" with "no commit or push" is corrected here: R6 was committed as
> `3a504c0` and pushed 2026-12-04. The R6 revisions in this file are committed at
> `3a504c0`. The R7 claim that the five documents were "uncommitted working-tree changes"
> with "no commit or push" is likewise corrected here: R7 was committed as
> `54239a9` and pushed 2026-12-04. The R7 revisions in this file are committed at
> `54239a9`. R8 was committed as `240a3bd` and pushed 2026-12-05 (the R8 work itself made no commit or push). Follow-up `b65e65d` (2026-12-05, ChatGPT R8 re-review): the header now records R8 as committed as `240a3bd`.
> **Design only — no implementation is authorized by this document.**
> Verified behaviour (read-only inspection at `e4f0f99` — no engine code
> changed between `e4f0f99` and `08435a3`, which contains only these five
> documents) is distinguished from proposed behaviour throughout: §1 is
> verified current state; §2–§9 are **proposed** design. R1 corrects the
> R0 snapshot model: the snapshot is now purely derived (refs/hashes/counters
> only, no payload values), payloads live in the new immutable
> `workflow_instance_inputs` and versioned `workflow_variables` tables
> (§3.5–§3.6), and the R0 `engine_version INTEGER DEFAULT 24` proposal is
> **withdrawn** (see §6.1). R2 corrects the R1 trigger-overflow retention
> model (§3.5) and the R1 fencing contract (§3.2, doc D §6): see the R2
> revision record in doc E §7. R3 corrects the R2 fencing DDL comment
> (§3.1, O1), the R2 metadata, and adds the maintenance-token note
> (no token column — the token is in-memory only, OD-18, §3.1). R4
> corrects the R3 metadata, the `compensation_phase` column comment
> (§3.1, D-R4-3), the waiting-compensation prose (§3.2, D-R4-1 /
> OD-20), the `workflow_timers` / `workflow_signals` note (§3.7,
> D-R4-1), and the maintenance-token transport (§3.1, D-R4-2 /
> OD-21): the token travels by inherited file descriptor / pipe, never
> by environment variable, and the R3 claim that it "never leaves
> main's and the engine's memory" is withdrawn as stated (see §3.1). R5 corrects the R4 metadata and records the owner approval of OD-20 and OD-21 (doc E). R6 specifies the exact Windows transport contract (doc A §7.1) and corrects the R5 metadata. R7 corrects the R6 Windows transport contract (doc A §7.1: `SetHandleInformation` flag clearing, 5 s token-read timeout, `GetFileType` validation, completed failure table) and the R6 metadata; new open decision OD-22 (unexpected inherited handle: abort vs warn) is recorded in doc E.

> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> Companion to [A — Container-State and Recovery Contract](gate-1-container-state-and-recovery.md),
> [B — State Machines](gate-1-state-machine.md),
> [D — Recovery Algorithm](gate-1-recovery-algorithm.md),
> [E — Open Decisions](gate-1-open-decisions.md).
>
> Baseline: repo `~/workspace/molecule`, branch `main`, HEAD `e580460` (R0 baseline `229db2f`; R1 `f9aa7d1`; R2 `ef6ca6e`; R3 `1598b64`; R4 `08435a3`; R5 `8542131`; code-inspection baseline `e4f0f99` — no engine code changed between `e4f0f99` and `e580460`), schema v24.
> Design only — no implementation is authorized by this document. The DDL in
> §3 is a **proposed** schema for the Phase 2 migration; no migration is
> created or modified by this gate (the migration number is rechecked at
> implementation start per OD-8; v23 is reserved for issue #9).
>
> Conventions: SQL types are SQLite types as used in `rust/src/migrations.rs`.
> JSON field names are camelCase, matching the existing stored JSON. Fields
> marked **[ILLUSTRATIVE — NOT YET IMPLEMENTED]** do not exist in any table
> or row today; everything else in §1–§2 is verified current state.

## 1. What exists today (verified)

### 1.1 Tables (migration v16, `rust/src/migrations.rs:2202-2252`)

```sql
CREATE TABLE IF NOT EXISTS workflow_definitions (
    id TEXT NOT NULL, version INTEGER NOT NULL, name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    trigger_json TEXT NOT NULL DEFAULT '{}',
    steps_json TEXT NOT NULL DEFAULT '{"steps":[]}',
    created_by TEXT NOT NULL, created_at TEXT NOT NULL,
    PRIMARY KEY (id, version)
);
-- Phase 1 (v24): + schema_version INTEGER NOT NULL DEFAULT 0 (0 legacy / 1 canonical)

CREATE TABLE IF NOT EXISTS workflow_instances (
    id TEXT PRIMARY KEY, definition_id TEXT NOT NULL,
    definition_version INTEGER NOT NULL, status TEXT NOT NULL,
    trigger_event_id TEXT NOT NULL, correlation_id TEXT,
    aggregate_type TEXT, aggregate_id TEXT,
    state_json TEXT NOT NULL DEFAULT '{}', current_step TEXT,
    started_by TEXT NOT NULL, authorized_by TEXT,
    created_at TEXT NOT NULL, updated_at TEXT NOT NULL, completed_at TEXT,
    UNIQUE (definition_id, trigger_event_id)
);
CREATE INDEX IF NOT EXISTS idx_workflow_instances_status ON workflow_instances(status, updated_at);

CREATE TABLE IF NOT EXISTS workflow_steps (
    id TEXT PRIMARY KEY, instance_id TEXT NOT NULL, step_key TEXT NOT NULL,
    status TEXT NOT NULL, attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3, next_attempt_at TEXT,
    idempotency_key TEXT UNIQUE, locked_by TEXT, lease_expires_at TEXT,
    input_ref TEXT, output_ref TEXT, error_code TEXT
);
CREATE INDEX IF NOT EXISTS idx_workflow_steps_instance ON workflow_steps(instance_id, step_key);

CREATE TABLE IF NOT EXISTS workflow_timers (
    id TEXT PRIMARY KEY, instance_id TEXT NOT NULL,
    fire_at TEXT NOT NULL, purpose TEXT NOT NULL, fired INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_workflow_timers_due ON workflow_timers(fired, fire_at);

CREATE TABLE IF NOT EXISTS workflow_signals (
    id INTEGER PRIMARY KEY AUTOINCREMENT, instance_id TEXT NOT NULL,
    name TEXT NOT NULL, payload_json TEXT NOT NULL DEFAULT '{}',
    consumed INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_workflow_signals_instance ON workflow_signals(instance_id, consumed);
```

Notable absences (verified): no foreign keys anywhere; no `created_at` /
`updated_at` on `workflow_steps`; no `UNIQUE (instance_id, step_key)` —
only a non-unique index; `input_ref` is never written; `output_ref` is a
free-text detail string, never read back into execution.

### 1.2 `state_json` today (verified, unversioned)

```json
{
  "input": {},
  "triggerEvent": {},
  "stepResults": {},
  "delegation": {},
  "uncertainSteps": [],
  "chainDepth": 0
}
```

`stepResults` is initialised `{}` and never written or read (§A2.3). The
object has no version key. It is written at exactly three sites: the two
instance-creation INSERTs and `restart_recovery`'s `uncertainSteps` append.

## 2. Proposed state: `state_json` v1 (the derived snapshot)

The snapshot is **derived, not authoritative** (doc A §5.1). It is rewritten
from the node rows inside the same transaction as each checkpoint, and
recovery never trusts it over the rows. Its purpose is O(1) resume load and
preserving the existing `instance_json().state` API shape.

```jsonc
{
  "execStateVersion": 1,              // NEW: execution-state schema version (0 = legacy flat state)
  "format": "molecule-flow/1",        // definition format of the pinned definition version
  "definitionId": "wf-governed-change",
  "definitionVersion": 3,
  "catalogueVersion": 1,
  "interpreterVersion": "1.0",        // interpreter/runtime compatibility version (see §6.1)
  "engineBuild": "0.1.0+1598b64",      // diagnostic only; controls nothing (see §6.1)
  "inputRef": { "hash": "sha256:…" }, // SHA-256 of the canonical instance input (value in workflow_instance_inputs, §3.5)
  "triggerRef": { "eventId": "evt-…", "hash": "sha256:…" }, // SHA-256 of the canonical trigger envelope (envelope inline in §3.5, or in workflow_trigger_archive on overflow — R2; never in the outbox)
  "delegationRef": { "hash": "sha256:…" }, // SHA-256 of the canonical delegation object, or null when none (§3.5)
  "variablesVersion": 7,              // counter, mirrors workflow_instances.variables_version (§3.1, §5)
  "variableCount": 1,                 // number of live bindings in workflow_variables (§3.6)
  "uncertainNodes": ["steps.deploy_loop.iterations[2].steps.apply_config"],
  "currentPosition": { "nodePath": "steps.deploy_loop.iterations[2].steps.apply_config", "kind": "action" },
  "checkpoint": { "seq": 41, "at": "2026-12-04T17:31:02Z", "reason": "step_completed" },
  "executedSteps": 41,
  "compensation": { "phase": "not_started", "position": 0 },
  "chainDepth": 1
}
```

The snapshot is **purely derived**: it contains only `execStateVersion`,
`format`, `definitionId`, `definitionVersion`, `catalogueVersion`,
`interpreterVersion`, `engineBuild` (diagnostic only), `inputRef` `{hash}`,
`triggerRef` `{eventId, hash, ref}`, `delegationRef` `{hash or null}`,
`variablesVersion` (counter) + `variableCount`, `uncertainNodes` `[]`,
`currentPosition`, `checkpoint` `{seq, at, reason}`, `executedSteps`,
`compensation` `{phase, position}`, and `chainDepth`. It holds **no
values**: no input object, no trigger envelope, no delegation object, no
variable values. Those live in `workflow_instance_inputs` (§3.5) and
`workflow_variables` (§3.6); the snapshot holds only refs, hashes, and
counters that let a reader verify the derived copy against the
authoritative rows (see §4, rule 2 and the `snapshot_hash` rule).

Changes from v0 (deliberate, recorded): `stepResults` is **removed** (never
written, no reader — removing it cannot break a reader; `definition_json`
already renders invalid stored definitions as empty steps, Phase 1 report
§3 item 10). `uncertainSteps` is renamed to `uncertainNodes` (node paths,
not step keys — a step key is ambiguous inside a loop iteration; the legacy
key is still accepted on read for v0 rows). The input, triggerEvent,
delegation, and variables **values** are removed from the snapshot — they
live in `workflow_instance_inputs` / `workflow_variables` (§3.5–§3.6).
`current_step` remains a column as well as appearing here as
`currentPosition.nodePath` — the column is the indexed query path, the
snapshot is the human-readable one; they are written in the same tx and
must agree (a disagreement is a bug, detected by the Gate 5 tests, not
papered over at read time).

**Size bound:** the snapshot holds a position summary, not iteration
outputs or item payloads. Its size is O(definition size + path length).
The R0 claim that it was "bounded by the 256 KiB definition cap plus a
small constant" was **wrong**: input/trigger payload sizes were never
bounded by the definition size, so a snapshot holding those payloads had
no such bound. The snapshot is now bounded at **128 KiB by assertion**
precisely because it holds no payloads — exceeding 128 KiB is a bug
signal, to be audited, never silently truncated. Iteration outputs live
in rows (§3), never in the snapshot. Payload caps (independent of the
256 KiB definition cap) are enforced at the named boundary, refused with
a named error, never silently truncated: instance input 64 KiB (at
start), trigger envelope 64 KiB inline (overflow → hash + archive ref,
§3.5), delegation 16 KiB (at start), single variable value 4 KiB, total
variables scope 64 KiB, step output detail 4,000 chars (existing plan
value, now enforced).

## 3. Proposed tables (Phase 2 migration — NOT created by this gate)

### 3.1 `workflow_instances` — added columns

```sql
ALTER TABLE workflow_instances
  ADD COLUMN exec_state_version INTEGER NOT NULL DEFAULT 0;
-- 0 = legacy flat state (v0, all rows today); 1 = Gate 1 model.
ALTER TABLE workflow_instances
  ADD COLUMN interpreter_version TEXT;
-- Interpreter/runtime compatibility version, format <major>.<minor>,
-- e.g. '1.0'; NULL = pre-Gate-1 interpreter. Resume refuses state
-- written by a NEWER interpreter major (UNSUPPORTED_STATE_VERSION, §6).
ALTER TABLE workflow_instances
  ADD COLUMN engine_build TEXT;
-- Engine build version, free-form, e.g. '0.1.0+1598b64'. Diagnostics
-- ONLY; controls nothing (see §6.1).
ALTER TABLE workflow_instances
  ADD COLUMN snapshot_hash TEXT;
-- SHA-256 of the canonical snapshot JSON, updated in the same tx as the
-- snapshot write; NULL for v0 rows. Verified on load (§4, rule 2).
ALTER TABLE workflow_instances
  ADD COLUMN owner_generation INTEGER NOT NULL DEFAULT 0;
-- Instance generation under which the instance is owned; bumps if and
-- only if a claim commits while the previous lease was lapsed or absent
-- (R2 definition of "ownership change" — a same-token reclaim after
-- expiry DOES bump), NEVER on renewal (§3.2, doc D §6.3). R3 corrects
-- the R1 wording that survived here ("bumps ONLY on ownership change
-- (claim by a different token)"), which contradicted the R2 rule.
ALTER TABLE workflow_instances
  ADD COLUMN variables_version INTEGER NOT NULL DEFAULT 0;
-- Counter incremented per set_variable; mirrored in the snapshot as
-- variablesVersion (§2, §5).
ALTER TABLE workflow_instances
  ADD COLUMN owner_token TEXT;
-- UUID minted per engine process at Engine::open; NULL = unclaimed.
-- No maintenance-token column exists, by design (R3, OD-18): the
-- per-launch maintenance token is held in engine memory only, never
-- persisted to SQLite, never logged, never returned by any RPC.
-- (R4, D-R4-2 / OD-21; transport corrected R5, Correction A): the
-- token reaches the engine by inherited pipe — Electron main creates a
-- pipe at engine spawn, writes the 32-byte CSPRNG token once, and
-- closes its write end; the engine reads exactly 32 bytes at startup
-- (short/interrupted reads retried; end-of-file/stream expected after
-- the 32nd byte — any extra byte is a malformed / duplicate delivery;
-- R8: the 5 s bound covers the WHOLE handshake — `HANDLE:` line + 32
-- bytes + EOF on Windows, 32 bytes + EOF on POSIX — one deadline,
-- monotonic clock; the Windows read is overlapped I/O on named pipes created
-- `FILE_FLAG_OVERLAPPED` with targeted `CancelIoEx` (R10; synchronous
-- reader thread withdrawn; R11: deadline revalidated at every
-- completion, immediate completion consumes its byte count directly,
-- `GetOverlappedResult` pending-only, late completion discarded
-- `TOKEN_READ_TIMEOUT`; R12 sequence: stdin connection confirmed
-- via overlapped `ConnectNamedPipe`, then `HANDLE:` line, then
-- token connection, then token + EOF); the bootstrap parser
-- must not consume NDJSON bytes),
-- closes the descriptor/handle immediately after reading, and holds
-- the token in memory only. POSIX form: the read end is inherited as
-- an extra stdio fd (fd 3), both pipe ends close-on-exec, main closes
-- its read-end copy after spawn, and the engine closes fd 3 before
-- spawning relay workers. Windows form (R10): dedicated named pipes created
-- `FILE_FLAG_OVERLAPPED` (`CreatePipe` cannot request overlapped
-- operation), random per-launch names, current-user DACL, inheritable
-- server/read ends; client/write ends opened non-inheritable after
-- spawn, both before anything is written (R11); the engine is
-- created with an explicit
-- inherit list `{ hStdInput, hStdOutput, hStdError, hRead }` (R8: stdio
-- handles must be BOTH listed in `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`
-- AND assigned via `STARTUPINFO` with `STARTF_USESTDHANDLES`; the list
-- is the complete inheritance boundary), and the handle is
-- obtained by the engine through a documented startup contract
-- (handle identifier only — never token bytes, never in argv or the
-- environment; exact spelling `HANDLE:<value>` first stdin line, doc A
-- §7.1); a Windows HANDLE is not automatically equivalent to a POSIX
-- file descriptor. Startup fails closed on a missing, malformed,
-- truncated, or unreadable descriptor/handle. The token must NEVER be in any process
-- environment (env-var transport is rejected for the token). Full
-- POSIX/Windows contract and cross-platform comparison table: doc A
-- §7.1. Relay children never inherit the token descriptor/handle. The
-- R3 claim that the token "never leaves main's and the engine's
-- memory" is WITHDRAWN as stated: the
-- precise claims are that it is protected against passive observation
-- (no /proc/<pid>/environ or ps exposure, no child-process inheritance)
-- but NOT against active attack by other processes under the same OS
-- account (ptrace, /proc/<pid>/mem) or by privileged administrators /
-- root; core dumps may capture heap memory including the token, so
-- deployment should disable/restrict core dumps for the engine
-- (documented, not guaranteed). Token lifetime is exactly one engine
-- lifetime; rotation = revocation, and an engine restart re-establishes
-- authority with a fresh token (old token refused after restart).
ALTER TABLE workflow_instances
  ADD COLUMN instance_lease_expires_at TEXT;
-- Owner lease, renewed on every advance touching the instance (doc A §7).
ALTER TABLE workflow_instances
  ADD COLUMN executed_steps INTEGER NOT NULL DEFAULT 0;
-- Persisted counter for the 5,000-steps-per-instance cap (doc A §8.1).
ALTER TABLE workflow_instances
  ADD COLUMN compensation_phase TEXT NOT NULL DEFAULT 'not_started';
-- not_started | pending | running | completed | partial | failed |
-- needs_intervention | abandoned (doc B §6 — full transition table).
-- not_started = INITIAL (no failure yet); completed, partial, failed,
-- abandoned = TERMINAL / immutable (no outgoing transitions, never
-- rewritten or reopened); pending, running, needs_intervention =
-- non-terminal. pending = failure occurred but compensation has not
-- begun (instance already failed; a pre-failure limbo instance is still
-- running and is completed INTO pending by recovery, doc D §3 step 5);
-- needs_intervention = recovery found an
-- inconsistency it cannot resume automatically; abandoned = operator
-- abandoned via the proposed RPC workflow.abandon_compensation or
-- cancel of a limbo instance. (R4, D-R4-3) There is NO wildcard
-- transition: the only transitions into needs_intervention are from
-- pending and running (enumerated, never via a wildcard). Repeated
-- recovery on an already-needs_intervention phase is an idempotent
-- no-op (no write, no new audit row). Compensation node rows
-- (workflow_exec_nodes, path compensation.<key>) carry NO waiting
-- state: pending / running / completed / failed / skipped only
-- (D-R4-1 / OD-20 — waiting compensation is prohibited in v1).
ALTER TABLE workflow_instances
  ADD COLUMN compensation_position INTEGER NOT NULL DEFAULT 0;
-- Index of the next compensation step to run.
```

No existing column changes. `state_json` keeps its column; its content
becomes the §2 snapshot for v1 rows.

### 3.2 `workflow_exec_nodes` (new — the authoritative execution record)

One row per runtime node. This table **absorbs and extends**
`workflow_steps`: pre-Phase-2 instances keep their `workflow_steps` rows as
history; lazy conversion (§6) builds `workflow_exec_nodes` rows from them.

```sql
CREATE TABLE IF NOT EXISTS workflow_exec_nodes (
    id TEXT PRIMARY KEY,                  -- wf-node-<uuid>
    instance_id TEXT NOT NULL,            -- FK (logical) -> workflow_instances.id
    node_path TEXT NOT NULL,              -- stable definition-tree address, e.g.
                                          -- steps.deploy_loop.iterations[2].steps.apply_config
    parent_path TEXT,                     -- denormalised parent path (NULL at root); indexed
    kind TEXT NOT NULL,                   -- action | condition | loop | parallel | set_variable | wait
    action_type TEXT,                     -- for kind='action'/'wait': the action type; NULL for containers
    status TEXT NOT NULL,                 -- pending | running | waiting | completed | failed | skipped | state-check | cancelled
    attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    next_attempt_at TEXT,
    idempotency_key TEXT UNIQUE,          -- per-attempt: wf-step:{instance}:{step}:{attempt} (existing scheme)
    logical_operation_id TEXT,            -- [ILLUSTRATIVE — Gate 2] stable across attempts; NULL in v1
    locked_by TEXT,                     -- owner token (NOT "system:workflow"); see §3.2 note below
    fence_generation INTEGER NOT NULL DEFAULT 0, -- instance generation under which the node was locked
    lease_expires_at TEXT,
    input_ref TEXT,                       -- [ILLUSTRATIVE] reference to the resolved input record, not the input itself
    output_ref TEXT,                      -- detail string, <=4000 chars, secret-scanned before write (doc A §10)
    error_code TEXT,                      -- controlled code string only; never free text
    -- container position (NULL for leaf nodes):
    next_child_index INTEGER,             -- sequential/condition: index of next child
    iteration_index INTEGER,              -- loop: next iteration to start (0-based)
    completed_iterations INTEGER,         -- loop: count of completed iterations
    current_item_key TEXT,                -- loop: stable identity of the current item (never the payload)
    item_count INTEGER,                   -- loop: materialised item-key count (0 = empty loop)
    empty_input INTEGER NOT NULL DEFAULT 0, -- loop: 1 when the item list was empty
    selected_branch TEXT,                 -- condition: 'then' | 'else'
    decision_id TEXT,                     -- condition: FK (logical) -> workflow_branch_decisions.id
    waiting_child_path TEXT,              -- container: node path of the currently waiting child, if any
    state_version INTEGER NOT NULL DEFAULT 1, -- per-row shape version
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (instance_id, node_path)       -- the schema-level duplicate guard (doc A §4.2)
);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_instance ON workflow_exec_nodes(instance_id, node_path);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_status ON workflow_exec_nodes(instance_id, status);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_lease ON workflow_exec_nodes(status, lease_expires_at);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_parent ON workflow_exec_nodes(instance_id, parent_path);
```

**Why a new table instead of extending `workflow_steps`** (open decision
OD-4, doc E — recommendation: new table): `workflow_steps` has no
container/iteration/branch columns, its `step_key` cannot address iteration
scopes (the same key recurs in every iteration), and it has no
`created_at`/`updated_at`. Extending it in place would leave a decade of
overloaded columns and ambiguous uniqueness. A new table lets the old one
stand as untouched history. The cost — two tables to consult for history —
is confined to `describe`/`getInstance`, which union them.

**Status values:** the union of today's step statuses plus `skipped`
(adopted for untaken branches — §A2.3) and `cancelled`. `pending` is the
initial state for every node row, including containers. `waiting` in
this enum is for forward wait nodes only; compensation nodes never
carry it (§3.2, D-R4-1 / OD-20).

**Fencing:** `locked_by` is the owner token minted per `Engine::open`
and persisted in settings — not `"system:workflow"`. `fence_generation`
records the instance generation (`workflow_instances.owner_generation`)
under which the node was locked. **Every outcome write is conditional on
the parent instance's CURRENT generation** (R2, doc D §6.3):
`... WHERE id = :node AND locked_by = :mine AND fence_generation =
(SELECT owner_generation FROM workflow_instances WHERE id =
:instance_id)` — a stale executor's write matches 0 rows after any
reclaim, whether or not the node row was touched (proof, doc D §6.3).
The generation bumps if and only if a claim commits while the previous
lease was lapsed or absent (R2 definition of "ownership change" — a
same-token reclaim after expiry DOES bump), **never** on renewal.
Atomic claim / renewal / conditional node claim / conditional completion
write with `STALE_FENCE_REJECTED` on 0 rows affected (do not retry, do
not re-execute). Leases are **not** released on clean shutdown.

**Compensation nodes:** compensation executes as a post-terminal phase
with durable node rows under node path `compensation.<key>` (§3.1,
doc B §6). The instance transitions to `failed` **first** (one tx:
`status=failed` + `compensation_phase=running` + the `failed` event);
compensation then runs as the post-terminal phase. **Waiting
compensation is PROHIBITED in v1 (R4, D-R4-1 / OD-20, APPROVED in R5 — PROJECT OWNER DECISION):**
(1) `validate_steps` refuses `wait.signal`, `wait.timer`, and
`wait.window` in the compensation list at validation time
(`VALIDATION_FAILED` naming the step key; the definition is not saved).
(2) Defence in depth at dispatch: if a compensation step nevertheless
returns `Waiting` (e.g. a grandfathered/legacy definition),
`run_compensation` treats it as a step failure with error code
`WAITING_COMPENSATION_UNSUPPORTED` — the step is recorded `failed` in
`failedSteps`, compensation continues with the remaining steps, and
the phase outcome follows the existing rule (no failed steps →
`completed`; otherwise `partial`). No compensation timer rows, no
compensation signal consumption, and no waiting compensation nodes
exist: compensation node states are `pending` / `running` /
`completed` / `failed` / `skipped` only — a compensation node never
goes `waiting`, and the phase never waits. `human.task` already fails
(`UNSUPPORTED_CAPABILITY` → `partial`); `wait_approval` does not exist
in the engine. A compensation timer/signal must never resume forward
execution: with prohibition there is no wake-up path to get wrong, and
`processTimers` / `signal_instance` terminal behaviour is unchanged
(§3.7). Recovery: nothing to resume for a refused wait; a crash during
compensation → recovery discovers the phase `pending`/`running` and
resumes via `resume_compensation` — no waiting node exists. A corrupt
definition at fail time → phase `failed` with `DEFINITION_UNAVAILABLE`.
One `molecule.workflow.step_compensated` event is emitted per
compensation step.

### 3.3 `workflow_branch_decisions` (new)

```sql
CREATE TABLE IF NOT EXISTS workflow_branch_decisions (
    id TEXT PRIMARY KEY,                  -- wf-decision-<uuid>
    instance_id TEXT NOT NULL,
    node_path TEXT NOT NULL,              -- the control.condition node's path
    condition_json TEXT NOT NULL,         -- the condition expression as authored
    selected_branch TEXT NOT NULL,        -- 'then' | 'else'
    referenced_paths_json TEXT NOT NULL DEFAULT '[]', -- JSON array of paths the decision read
    input_hash TEXT NOT NULL,             -- SHA-256 hex of the canonical JSON of the resolved values
    evaluated_at TEXT NOT NULL,
    UNIQUE (instance_id, node_path)       -- one decision per condition node per instance
);
CREATE INDEX IF NOT EXISTS idx_branch_decisions_instance ON workflow_branch_decisions(instance_id);
```

The hash (not the values) is the deliberate choice (§A4.2): it proves what
was decided on without duplicating inputs or risking secret-adjacent data
in state. The values themselves remain recoverable from
`workflow_instance_inputs` (§3.5) + step-output records, not from the
snapshot — the snapshot holds only refs/hashes (§2, §4).

### 3.4 `workflow_loop_items` (new)

```sql
CREATE TABLE IF NOT EXISTS workflow_loop_items (
    id TEXT PRIMARY KEY,                  -- wf-item-<uuid>
    instance_id TEXT NOT NULL,
    loop_path TEXT NOT NULL,              -- the control.loop node's path
    iteration_index INTEGER NOT NULL,     -- 0-based
    item_key TEXT NOT NULL,               -- stable identity of the item (device id, change id, ...)
    status TEXT NOT NULL,                 -- pending | running | waiting | completed | failed | skipped | cancelled
    UNIQUE (instance_id, loop_path, iteration_index)
);
CREATE INDEX IF NOT EXISTS idx_loop_items_loop ON workflow_loop_items(instance_id, loop_path, iteration_index);
```

One row per item key. A 1,000-item loop is 1,000 small rows — never one
ballooning JSON array. Per-iteration *outputs* are stored as the iteration
scope's node rows (path `steps.<loop>.iterations[<n>].steps.<child>`),
keyed by `(stepKey, iterationIndex)` as the plan requires (§4.3).

### 3.5 `workflow_instance_inputs` (new — immutable, one row per instance)

The authoritative store for everything the instance started with. Written
once at start, never updated afterwards. This table — not `state_json` —
is where the original input lives; fragments are duplicated nowhere else
as a dedicated column today (verified at `e4f0f99`: the full trigger
payload is recoverable only from the `itsm_outbox` row via
`trigger_event_id`).

```sql
CREATE TABLE IF NOT EXISTS workflow_instance_inputs (
    instance_id TEXT PRIMARY KEY,         -- FK (logical) -> workflow_instances.id
    input_json TEXT NOT NULL,             -- canonical instance input JSON (manual start: params.input, must be a JSON object)
    trigger_event_id TEXT NOT NULL,       -- itsm_outbox event id
    trigger_envelope_json TEXT,           -- full canonical trigger envelope, NULL on overflow (see below)
    trigger_envelope_hash TEXT NOT NULL,  -- SHA-256 of the canonical envelope, always set
    trigger_envelope_ref TEXT,            -- archive hash (workflow_trigger_archive.envelope_hash), only on overflow — R2 (see below)
    definition_id TEXT NOT NULL,
    definition_version INTEGER NOT NULL,
    catalogue_version INTEGER NOT NULL,
    started_by TEXT NOT NULL,
    authorized_by TEXT,
    delegation_json TEXT,                 -- NULL when none
    chain_depth INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);

-- R2: content-addressed archive for oversized trigger envelopes. The
-- envelope is part of the immutable instance record; it must not depend
-- on the outbox (an unrelated event log) for its survival.
CREATE TABLE IF NOT EXISTS workflow_trigger_archive (
    envelope_hash TEXT PRIMARY KEY,       -- SHA-256 of the canonical envelope (same value as workflow_instance_inputs.trigger_envelope_hash)
    envelope_json TEXT NOT NULL,          -- full canonical trigger envelope
    first_seen_at TEXT NOT NULL
);
```

Payload caps (independent of the 256 KiB definition cap; enforce at the
named boundary, refuse with a named error, never silently truncate):
instance input 64 KiB (at start); trigger envelope 64 KiB inline —
overflow stores the full envelope in `workflow_trigger_archive`
(`INSERT OR IGNORE` in the SAME tx as instance creation) and stores only
`trigger_envelope_hash` + `trigger_envelope_ref` (the archive hash) in
the inputs row, leaving `trigger_envelope_json` NULL; delegation 16 KiB
(at start). Note the verified start-input shapes:
event-triggered start input is **not** the event payload — only
`{triggerEventType, entityType, entityId, aggregateId}` from the outbox
row; the full envelope is in `triggerEvent`. Manual start input is
`params.input` (must be a JSON object).

**Retention contract (R2 — replaces the R1 outbox-retention assumption).**
The R1 design stored an `itsm_outbox` row id as the overflow reference
and assumed outbox pruning "must not delete envelopes referenced by
non-terminal instances". That left terminal instances unprotected: after
terminal completion the envelope could silently become unavailable
because an unrelated outbox cleanup removed its payload, and no rule
defined what "referenced" meant once the instance was terminal. R2
removes the dependency instead of managing it:

1. **Terminal instances retain their original trigger envelope.** The
   envelope is part of the immutable instance record (inline, or in
   `workflow_trigger_archive` on overflow) for the life of the instance
   row. There is no retention tier in which a terminal instance keeps its
   status but loses its trigger payload.
2. **Outbox pruning is ALLOWED once the archive exists** — no instance
   input depends on the outbox any more. The outbox is an event log, not
   an input store. (Outbox pruning itself, if ever introduced, must
   respect pending `event_deliveries` — an outbox-internal rule, not a
   workflow-input rule. No `DELETE FROM itsm_outbox` exists in the code
   today: verified by grep at `f9aa7d1` — outbox rows are only
   status-updated, never deleted.)
3. **No standalone pruning of the archive is permitted.** An archive row
   may be deleted only in the same transaction that deletes the last
   instance referencing its hash, and only after that instance's data has
   been exported under a future retention policy. **No instance deletion
   path exists in v1** (instances are retained indefinitely), so in v1 no
   archive row is ever deleted.
4. **Retention and deletion are coordinated by the instance row, not by
   the outbox.** Deletion, if ever introduced, is an explicit operator
   action on the instance (with archival/export first); it deletes the
   inputs row, the variables, the node rows, and the now-unreferenced
   archive rows in one tx. There is no background cleanup that can
   remove an envelope independently of its instance.
5. **A referenced payload that is unavailable means corruption, never
   cleanup.** With the archive, an envelope can go missing only through
   corruption or tampering (no cleanup path can cause it). Recovery
   treats an archive miss exactly like a missing inputs row: quarantine
   the instance (`INPUT_UNAVAILABLE`), readable via `describe` /
   `getInstance`, never advanced, **never invent input** (doc D §5).
   Recovery loads input from the inputs row + archive; the outbox is
   never consulted for input.
6. **Inspection and recovery are safe for every instance.** `describe` /
   `getInstance` resolve the envelope from `trigger_envelope_json`
   (inline) or `workflow_trigger_archive` (overflow) — never from the
   outbox. A terminal instance is inspectable in full, including its
   original trigger, for as long as its row exists.

### 3.6 `workflow_variables` (new — versioned bindings)

One row per live binding. The snapshot holds only `variablesVersion` +
`variableCount` (§2); values live here.

```sql
CREATE TABLE IF NOT EXISTS workflow_variables (
    instance_id TEXT NOT NULL,            -- FK (logical) -> workflow_instances.id
    name TEXT NOT NULL,                   -- strict ^[A-Za-z][A-Za-z0-9_]{0,63}$
    value_json TEXT NOT NULL,             -- canonical JSON of the binding value
    value_hash TEXT NOT NULL,             -- SHA-256 of the canonical value JSON
    set_by_node_path TEXT NOT NULL,       -- node path of the set_variable step that wrote this binding
    checkpoint_seq INTEGER NOT NULL,      -- checkpoint seq at which the binding was written
    updated_at TEXT NOT NULL,
    PRIMARY KEY (instance_id, name)
);
CREATE INDEX IF NOT EXISTS idx_workflow_variables_instance ON workflow_variables(instance_id);
```

Caps: single variable value 4 KiB; total variables scope 64 KiB (both
enforced at write, refused with a named error, never silently
truncated). Each `set_variable` write increments
`workflow_instances.variables_version` in the same tx and records the
binding's `checkpoint_seq`; a crash before the tx leaves the old binding
and a crash after it leaves the new one — never a half-written scope.

### 3.7 `workflow_timers` / `workflow_signals` — reference change (no DDL change)

- `workflow_timers.purpose` becomes `"timer:<nodePath>"` /
  `"window-open:<nodePath>"`. A top-level step's path *is* its key, so
  existing `"timer:<stepKey>"` rows remain valid without migration.
- `workflow_signals` is unchanged. (The relay `consumed=0` rows that are
  never auto-consumed are a Gate 2 / invoker concern, not a schema concern
  for this gate.)
- (R4, D-R4-1 / OD-20) No compensation timer or signal records exist in
  v1: there are no compensation timer/signal tables, and the existing
  `workflow_timers` / `workflow_signals` tables are forward-waiting
  only. Waiting compensation is prohibited, so no timer row or signal
  consumption is ever created for a compensation step, and
  `processTimers` / `signal_instance` terminal behaviour is unchanged
  (terminal instances are skipped/refused exactly as today — see doc B).

### 3.8 What is deliberately NOT a table

- **Step outputs as structured data:** outputs are detail strings
  (`output_ref`) in v1, as today. Structured output persistence (a
  `workflow_step_outputs` table with typed values) is deferred: it needs the
  Gate 2 result-persistence contract and the Gate 4 output-scan rules, and
  no current step produces a structured output a later step can consume
  (`resolve_value` cannot read step outputs today, §A2.3). Storing them now
  would create an unreadable, unscanned data pile.
- **A separate container-state table:** container position lives on the
  container's own node row (§3.2). A separate table would split one
  transition across two rows and two writes for no benefit.
- **`workflow_schedules` / `workflow_approvals` / `workflow_simulations`:**
  Phase 3/4/6 tables (plan §14). Not in this gate.

## 4. Persistence boundaries

| Data | Authoritative store | Derived / cached copy | Ephemeral |
|---|---|---|---|
| Node statuses, positions, counters | `workflow_exec_nodes` rows (+ `workflow_instances` counters) | `state_json` snapshot (§2) | — |
| Branch decisions | `workflow_branch_decisions` rows | `selected_branch` on the condition node row | — |
| Loop items + iteration outputs | `workflow_loop_items` + iteration-scope node rows | `iterationIndex`/`completedIterations` on the loop node row | Current item payload (re-resolved on demand) |
| Instance input / trigger event | `workflow_instance_inputs` (input/trigger/delegation/definition/catalogue/initiating principal/authorization context) — immutable, one row per instance (§3.5) | `state_json` `inputRef` / `triggerRef` hashes only (§2) | Resolved `$input.*` values during a step call |
| Delegation | `workflow_instance_inputs.delegation_json` (§3.5) | `state_json` `delegationRef` hash only (§2) | Validated live at dispatch (`validate_delegation`) |
| Variables (`set_variable`) | `workflow_variables` rows (§3.6) | `state_json` `variablesVersion` counter + `variableCount` (§2) | — |
| Step output details | `workflow_exec_nodes.output_ref` (≤4,000 chars, scanned) | Snapshot (position summary only — never outputs) | Full handler return value during the call |
| Positions/decisions/loops/iterations/compensation/retry | `workflow_exec_nodes` + instance counters (`workflow_branch_decisions`, `workflow_loop_items`) | Snapshot (§2) | — |
| Events (transition log) | `itsm_outbox` rows (+ `event_deliveries`) | — | — |
| Audit history | Hash-chained `audit` table | — | — |
| External operation state | Source tables (`relay_jobs`, ITSM) by id | Node row holds the id + a status code only | In-flight call locals |

The snapshot is purely derived: it is a verification-friendly summary,
never an authoritative store. **Snapshot-hash verification rule:** on
load, recompute the SHA-256 of the canonical snapshot JSON and compare
with `workflow_instances.snapshot_hash`; on mismatch, rebuild the
snapshot from the rows and audit the rebuild (rows win).

**Write rules (invariants):**

1. A node transition, its parent position advance, its counter updates, its
   snapshot rewrite, and its outbox event commit in **one** transaction.
2. The snapshot is written **from** the rows, never the reverse. On any
   disagreement the rows win; the snapshot is rebuilt, and a hash
   mismatch triggers a rebuild + audit.
3. No write path stores a secret value (§7). Every persistence boundary
   re-scans what it writes (definition save, output write, snapshot write,
   audit write). Variable writes are scanned at write; the snapshot has
   no values, so its re-scan becomes a structural assert (refs/hashes/
   counters only — any value-shaped field is a bug).
4. No write path stores an item payload, a signal payload, or a full
   condition input in state rows — only keys, paths, hashes, and ids.
   **Never in the snapshot:** input, trigger envelope, delegation,
   variable values (see §2 — refs/hashes/counters only).
5. `workflow_steps` is append-only history after Phase 2; new executions
   write `workflow_exec_nodes`. Reads union both for history views.

## 5. Variables and references

`control.set_variable` writes a binding into the instance's variable scope,
stored as a row in `workflow_variables` (§3.6) — **not** in
`state_json.variables` (the snapshot holds only `variablesVersion` +
`variableCount`, §2). Keys are strict `^[A-Za-z][A-Za-z0-9_]{0,63}$`;
values are JSON scalars or small objects — the same shape rules as
canonical definition `variables`. Variable bindings are **versioned** by
checkpoint: each `set_variable` transition writes the binding row (with
its `checkpoint_seq` and `set_by_node_path`) in the same tx as the node's
completion and increments `workflow_instances.variables_version`, so a
crash before the tx leaves the old binding and a crash after it leaves
the new one — never a half-written scope. The per-binding version is its
`checkpoint_seq`; the scope version is the instance `variables_version`
counter.

Reference namespaces (plan §2.4, unchanged): `trigger.*`, `inputs.*`,
`vars.*`, `steps.<key>.output`, `steps.<key>.item`, `run.*`, `error.*`.
Resolution order at dispatch: `vars.*` reads the `workflow_variables`
rows; `steps.<key>.output` reads the completed node's `output_ref`
detail (v1: detail string only — structured output resolution arrives
with the Gate 2 output contract); `steps.<key>.item` reads the current
iteration's item key; `run.*` reads instance metadata (`run.id`,
`run.status`); `error.*` reads the current node's `error_code` inside
failure handling. Unknown paths resolve to an explicit
`REFERENCE_MISSING` failure at evaluation time (never silent null — the
plan §5.4 rule; today's `resolve_value` silently returns Null for missing
`$input.*` paths, which this design replaces for the new resolver while
keeping the legacy resolver's behaviour for v0 definitions).

## 6. Versioning and compatibility

### 6.1 The six versions (doc A §6)

| Version | Location | Values |
|---|---|---|
| (1) Definition schema | `workflow_definitions.schema_version` | 0 legacy, 1 canonical |
| (2) Catalogue | `workflow_catalogue.version` | 1 |
| (3) Execution state | `workflow_instances.exec_state_version` + `state_json.execStateVersion` | 0 legacy flat, 1 Gate 1 model |
| (4) Database migration/schema | migration number in `rust/src/migrations.rs` | latest 24; controls DB upgrade **only** |
| (5) Interpreter/runtime compatibility | `workflow_instances.interpreter_version` (TEXT, format `<major>.<minor>`, e.g. `1.0`) | resume refuses state written by a NEWER interpreter major with `UNSUPPORTED_STATE_VERSION` |
| (6) Engine build | `workflow_instances.engine_build` (TEXT, free-form, e.g. `0.1.0+1598b64`) | diagnostics **only**; controls nothing |

**Withdrawn (R1):** the R0 proposal `engine_version INTEGER NOT NULL
DEFAULT 24` on `workflow_instances` is withdrawn. It conflated versions
(4) and (5) — a database migration number is not an interpreter
compatibility version — and is removed from §3.1. Nothing in R0 that
depended on `engine_version` survives; resume gating uses
`interpreter_version` (5) and the execution-state version (3).

### 6.2 Legacy-state recognition and lazy conversion

- `exec_state_version` absent (NULL, pre-Phase-2 rows) is treated as 0.
- **Recognition:** v0 rows are readable by the existing code paths
  (`instance_json`, `describe`, `getInstance`) unchanged — the six-key
  shape, `stepResults` ignored as today.
- **Lazy conversion (recommended, doc A §9):** on the first `advance` of a
  v0 instance after upgrade, the interpreter builds `workflow_exec_nodes`
  rows from the existing `workflow_steps` rows (one node per step row, same
  statuses, `node_path = "steps.<step_key>"`, container fields NULL) and
  sets `exec_state_version = 1` — all in the same tx as that advance's
  first transition. In the **same lazy-conversion tx** it also builds the
  immutable `workflow_instance_inputs` row (§3.5) from the existing
  `state_json` (input / trigger event / delegation / definition /
  catalogue / initiating principal). An oversized trigger event in
  `state_json` goes to `workflow_trigger_archive` (R2) in the same
  conversion tx, with only its hash in the inputs row. If `state_json` is corrupt or the
  input is missing, the instance is **quarantined** — never invent input.
  Terminal v0 instances are never converted.
- **Snapshot-hash verification on load:** recompute the SHA-256 of the
  canonical snapshot JSON and compare with `snapshot_hash`; on mismatch,
  rebuild the snapshot from the rows and audit the rebuild (rows win).
- **Unsupported versions:** `exec_state_version > 1` (a newer engine's
  state) → the instance is quarantined: readable, never advanced, error
  `UNSUPPORTED_STATE_VERSION` (doc D §5). `exec_state_version` values
  other than 0/1 → same treatment. The version check also reads
  `interpreter_version`: state written by a **newer interpreter major**
  → `UNSUPPORTED_STATE_VERSION` (quarantine, never advance).
- **Definition binding:** unchanged — the instance pins
  `definition_id` + `definition_version`; node paths resolve against that
  version's `steps_json`. A v0 instance's flat steps map to the implicit
  root container; no definition rewrite is needed or performed.
- **Downgrade:** unsupported. An engine refuses to open a database whose
  rows carry an `exec_state_version` it does not understand; operators
  restore from backup (backup-before-migration is a required Phase 2
  runbook step).

### 6.3 Compatibility adapter

One function owns the version dispatch (proposed name
`load_execution_state`, Phase 2 code): it reads `exec_state_version` and
returns either the legacy view (v0) or the node-tree view (v1). All readers
(`advance`, `describe`, `checkStep`, recovery) go through it — there is no
second reader that guesses the version from the JSON shape. The adapter is
the only place that knows v0 exists.

## 7. Secret safety in the schema

- No column stores a secret value. `output_ref` is scanned before write;
  `input_ref` holds a *reference* (a path/id), never a value.
- `$secretRef` names may appear in definition params (Phase 1 form) and in
  a `workflow_variables` row only as the reference object
  `{"$secretRef": "<name>"}` — never a resolved value. Until the Gate 2
  resolution boundary exists, a node whose params contain a reference is
  refused at dispatch (closes the §A2.6 gap).
- `workflow_branch_decisions.input_hash` is a SHA-256 of canonical JSON —
  a hash is not a value, and the hash input is the already-scanned state
  (recoverable from `workflow_instance_inputs` + step-output records, §3.5).
- Variable rows are scanned at write (`workflow_variables.value_json`,
  secret scan before the write); the snapshot contains no values
  (refs/hashes only, §2), so its re-scan is a structural assert.
- `workflow_loop_items.item_key` holds stable identities (device ids,
  change ids). An item key that is secret-shaped is refused at loop entry.
- `workflow_signals.payload_json` is unchanged (it already stores signal
  payloads as supplied; signal senders are responsible for not putting
  secrets in payloads, and the outbox scan applies to the emitted event).
- The snapshot writer re-scans the assembled JSON with `secret_scan::scan_json`
  before the write (defence in depth at checkpoint frequency) — in R1
  this is a structural assert, since the snapshot holds no values.
- Recovery diagnostics name node paths and error codes only (doc D §6).

## 8. Worked example — internally consistent execution state

A governed change workflow, mid-execution, after a crash during the second
loop iteration. All fields marked **[ILLUSTRATIVE — NOT YET IMPLEMENTED]**
do not exist today; unmarked fields exist in the current schema. The example
is consistent: every node path resolves against the definition tree, every
status is reachable per doc B, counters agree (`executedSteps` = completed
nodes + current attempt), and the snapshot agrees with the rows.

**Definition (canonical `molecule-flow/1`, abbreviated):**

```json
{
  "format": "molecule-flow/1", "schemaVersion": 1, "catalogueVersion": 1,
  "name": "Governed device change",
  "trigger": {"eventType": "itsm.change.approved"},
  "inputs": {"changeId": {"type": "string"}},
  "steps": [
    {"key": "check_region", "type": "control.condition",
     "condition": {"field": "trigger.payload.region", "op": "==", "value": "eu"},
     "then": [{"key": "eu_note", "type": "notification.send", "params": {}}],
     "else": [{"key": "skip_note", "type": "notification.send", "params": {}}]},
    {"key": "set_region", "type": "control.set_variable",
     "params": {"name": "region", "value": "eu"}},
    {"key": "deploy_loop", "type": "control.loop",
     "items": "{{inputs.devices}}",
     "body": [
       {"key": "set_retry_note", "type": "control.set_variable",
        "params": {"name": "retry_note", "value": "second attempt"}},
       {"key": "apply_config", "type": "relay.job.submit",
        "params": {"capability": "config.backup"}, "maxAttempts": 3},
       {"key": "verify", "type": "itsm.change.checkConflicts", "params": {}, "maxAttempts": 2}
     ]},
    {"key": "close_out", "type": "notification.send", "params": {}, "maxAttempts": 3}
  ],
  "compensation": [{"key": "notify_oncall", "type": "notification.send", "params": {}, "maxAttempts": 3}]
}
```

**Snapshot (`state_json`, `execStateVersion: 1`) — [ILLUSTRATIVE]:**

```json
{
  "execStateVersion": 1,
  "format": "molecule-flow/1",
  "definitionId": "wf-governed-change",
  "definitionVersion": 3,
  "catalogueVersion": 1,
  "interpreterVersion": "1.0",
  "engineBuild": "0.1.0+1598b64",
  "inputRef": { "hash": "sha256:…" },
  "triggerRef": { "eventId": "evt-9f31", "hash": "sha256:…" },
  "delegationRef": { "hash": "sha256:…" },
  "variablesVersion": 2,
  "variableCount": 2,
  "uncertainNodes": ["steps.deploy_loop.iterations[1].steps.apply_config"],
  "currentPosition": {"nodePath": "steps.deploy_loop.iterations[1].steps.apply_config", "kind": "action"},
  "checkpoint": {"seq": 41, "at": "2026-12-04T17:31:02Z", "reason": "step_completed"},
  "executedSteps": 41,
  "compensation": {"phase": "not_started", "position": 0},
  "chainDepth": 1
}
```

No input object, no trigger envelope, no delegation object, no variable
values — only refs/hashes/counters (§2). The values live in the rows
below.

**Immutable input row (`workflow_instance_inputs`) — [ILLUSTRATIVE]:**

| field | value |
|---|---|
| instance_id | `wf-inst-…` |
| input_json | `{"changeId": "chg-1042", "devices": ["core-sw-01", "edge-fw-01", "leaf-sw-02"]}` |
| trigger_event_id | `evt-9f31` |
| trigger_envelope_json | `{"event_id": "evt-9f31", "event_type": "itsm.change.approved", "payload": {"region": "eu", "changeId": "chg-1042"}}` |
| trigger_envelope_hash | `sha256:…` (SHA-256 of the canonical envelope; matches the snapshot's `triggerRef.hash`) |
| trigger_envelope_ref | NULL (envelope fits inline, ≤64 KiB) |
| definition_id / definition_version / catalogue_version | `wf-governed-change` / `3` / `1` |
| started_by / authorized_by | `op-7` / `op-7` |
| delegation_json | `{"executor": "op-7", "changeId": "chg-1042", "expiresAt": "2026-12-04T18:00:00Z"}` |
| chain_depth | `1` |

**Variable rows (`workflow_variables`) — [ILLUSTRATIVE]:**

| instance_id | name | value_json | value_hash | set_by_node_path | checkpoint_seq |
|---|---|---|---|---|---|
| `wf-inst-…` | `region` | `"eu"` | `sha256:…` | `steps.set_region` | 12 |
| `wf-inst-…` | `retry_note` | `"second attempt"` | `sha256:…` | `steps.deploy_loop.iterations[1].steps.set_retry_note` | 40 |

Both rows are live at the snapshot's checkpoint (`variableCount: 2`,
`variablesVersion: 2` — one increment per `set_variable` write). The
snapshot holds only those counters; the values live here.

**Node rows (`workflow_exec_nodes`, abbreviated) — [ILLUSTRATIVE]:**

| node_path | kind | status | attempt | iteration_index | completed_iterations | next_child_index | selected_branch | locked_by | fence_generation | output_ref |
|---|---|---|---|---|---|---|---|---|---|---|
| `steps.check_region` | condition | completed | 1 | — | — | 1 | `then` | `tok-a1b2…` | 0 | `condition decided: then` |
| `steps.check_region.then[0]` (eu_note) | action | completed | 1 | — | — | — | — | `tok-a1b2…` | 0 | `notification.send: 1 recipient(s)` |
| `steps.check_region.else[0]` (skip_note) | action | skipped | 0 | — | — | — | — | — | 0 | — |
| `steps.set_region` | set_variable | completed | 1 | — | — | — | — | `tok-a1b2…` | 0 | `variable region set` |
| `steps.deploy_loop` | loop | running | 1 | 1 | 1 | — | — | `tok-a1b2…` | 0 | — |
| `steps.deploy_loop.iterations[0].steps.set_retry_note` | set_variable | completed | 1 | — | — | — | — | `tok-a1b2…` | 0 | `variable retry_note set` |
| `steps.deploy_loop.iterations[0].steps.apply_config` | action | completed | 1 | — | — | — | — | `tok-a1b2…` | 0 | `relay.job.submit: job job-881 completed for change chg-1042` |
| `steps.deploy_loop.iterations[0].steps.verify` | action | completed | 1 | — | — | — | — | `tok-a1b2…` | 0 | `itsm.change.checkConflicts: 0 conflict(s)` |
| `steps.deploy_loop.iterations[1].steps.set_retry_note` | set_variable | completed | 1 | — | — | — | — | `tok-a1b2…` | 0 | `variable retry_note set` |
| `steps.deploy_loop.iterations[1].steps.apply_config` | action | **state-check** | 2 | — | — | — | — | `tok-a1b2…` | 0 | — |
| `steps.close_out` | action | pending | 0 | — | — | — | — | — | 0 | — |

`locked_by` is the owner token (`tok-a1b2…`, the engine's owner token —
not `"system:workflow"`); `fence_generation` is the instance generation
under which each node was locked (0 here — no ownership change has
occurred).

**Branch decision row — [ILLUSTRATIVE]:**

| field | value |
|---|---|
| node_path | `steps.check_region` |
| condition_json | `{"field": "trigger.payload.region", "op": "==", "value": "eu"}` |
| selected_branch | `then` |
| referenced_paths_json | `["trigger.payload.region"]` |
| input_hash | `sha256("eu")` = `6d…` (hash of the canonical JSON of the resolved value) |
| evaluated_at | `2026-12-04T17:28:44Z` |

**Loop item rows — [ILLUSTRATIVE]:**

| loop_path | iteration_index | item_key | status |
|---|---|---|---|
| `steps.deploy_loop` | 0 | `core-sw-01` | completed |
| `steps.deploy_loop` | 1 | `edge-fw-01` | running |
| `steps.deploy_loop` | 2 | `leaf-sw-02` | pending |

**Consistency checks on the example:** the loop has `iteration_index: 1`
(next iteration to start is 1 — the in-flight one) and
`completed_iterations: 1` (iteration 0 done); the `state-check` node is
iteration 1's `apply_config` at attempt 2 (attempt 1 ran, the crash left it
`running` with a stale lease, recovery marked it `state-check`); the
instance's `uncertainNodes` lists exactly that path; `close_out` is
`pending` because the loop has not finished; `skip_note` is `skipped`
(the untaken branch); the compensation phase is `not_started` because the
instance has not failed. The snapshot holds no payloads: its
`snapshot_hash` (recomputed SHA-256 of the canonical snapshot JSON)
matches `workflow_instances.snapshot_hash`; its `variablesVersion` (2)
agrees with the two live `workflow_variables` rows; its `inputRef.hash`
matches the hash of `workflow_instance_inputs.input_json`; its
`triggerRef.hash` matches `trigger_envelope_hash` in the same row. The
`state-check` node's `locked_by` is the owner token with
`fence_generation: 0`. Recovery from this state: the operator resolves
the `state-check` node via `checkStep`; on `completed` or `retry` the loop
continues at iteration 1 (iteration 0 is never re-run); on `failed` the
instance fails and compensation runs from position 0. The worked
example's compensation list contains only `notification.send` (no
`wait.*` step) and no compensation node in `waiting` status, consistent
with the v1 waiting-compensation prohibition (§3.2, D-R4-1 / OD-20).

## 9. Storage alternatives — comparison and recommendation

Evaluated per prompt §6.2 and §14 (full reasoning in doc A §4.5/§5.1;
this section is the decision record for the schema):

| Criterion | (1) Single versioned `state_json` | (2) Normalized execution tables | (3) Hybrid (recommended) |
|---|---|---|---|
| Transactional correctness | One row per instance: a transition is one UPDATE — but the whole blob must be rewritten and re-validated each time; a torn write corrupts all state | One row per node: each transition touches only its rows; torn writes affect one row, detected per-row | Same as (2) for authority; the snapshot rewrite rides in the same tx |
| Recovery complexity | Simple load (one row), but recovery must parse and trust a blob it cannot partially validate | Recovery is indexed queries (stale leases, waiting nodes, uncertain nodes) | Same as (2); snapshot gives O(1) load for the common case |
| Query performance | No indexed queries into the blob; finding "all waiting nodes" is a full scan + JSON parse | Indexed by instance, status, lease, parent | Same as (2) |
| SQLite write amplification | Whole blob (grows with iterations) rewritten per step | One small row per transition | One row + one snapshot rewrite per checkpoint (bounded: snapshot is O(definition), not O(iterations) — the immutable input row is written once at start, variable rows only on `set_variable`, and the snapshot rewrite is bounded ~1–2 KiB per checkpoint in the same tx; acceptable) |
| Migration complexity | One column, but every future shape change is a data migration over blobs | New tables; lazy conversion of v0 rows (§6.2) | Same as (2) |
| Debugging | One JSON blob is human-readable; but a corrupt blob hides which node broke | Rows are inspectable with plain SQL; per-node history is queryable | Both: rows for precision, snapshot for a quick read |
| Historical compatibility | v0 blob stays as-is; v1 blob is a new shape in the same column — readers must branch on a version key that v0 lacks | v0 rows stay in `workflow_steps`; v1 rows in the new table; readers union them | Same as (2) |
| Concurrent execution safety | Single-writer only; two writers would clobber each other's blobs (last-write-wins) | Row-level claims + `UNIQUE (instance_id, node_path)` make double-execution structurally impossible | Same as (2) |
| Security | One blob concentrates all values — a scanner must parse the whole thing per write; a secret in any corner taints the row | Per-row scans at each write; keys/paths/hashes only, by construction | Same as (2), plus a snapshot structural assert — and the immutable input table + variable rows strengthen the case: no blob holds the only copy of anything, so a corrupt snapshot loses nothing (rebuild from rows) |
| Future parallel execution | A blob cannot represent per-branch leases or independent progress without nested locking | Branch rows are independent; a future concurrent executor can claim branches separately | Same as (2) |

**Recommendation: (3) Hybrid — normalized `workflow_exec_nodes` rows
authoritative, versioned `state_json` snapshot derived.** It is not the
simplest design; it is the one that survives the failure modes in doc D §4
(corrupt snapshot → rebuild; corrupt row → quarantine one node; crash
mid-transition → atomic per-row state). The single-blob design (1) was
rejected because it concentrates every failure mode the gate exists to
prevent into one row. Pure normalized (2) was rejected only as a *complete*
answer because it discards the existing `state` API shape and the O(1)
resume load for no durability benefit — the hybrid keeps both at the cost
of one extra UPDATE per checkpoint inside the same transaction. R1
strengthens the hybrid's case: the immutable `workflow_instance_inputs`
row and the `workflow_variables` rows mean no blob holds the only copy
of anything — the snapshot is purely derived, bounded at 128 KiB by
assertion, and rebuildable from rows at any time.