# Gate 1 — Recovery Algorithm

> Molecule Automation Studio, issue #26 · Phase 2 design preparation
>
> Companion to [A — Container-State and Recovery Contract](gate-1-container-state-and-recovery.md),
> [B — State Machines](gate-1-state-machine.md),
> [C — Execution-State Schema](gate-1-execution-state-schema.md),
> [E — Open Decisions](gate-1-open-decisions.md).
>
> Baseline: repo `~/workspace/molecule`, branch `main`, HEAD `229db2f`, schema v24.
> Design only — no implementation is authorized by this document. The
> pseudocode in §3 is a specification, not code to be compiled; do not
> implement it under this gate.
>
> Conventions: "today" marks behaviour verified in the current code;
> "NEW" marks behaviour introduced by this design. File:line references are
> for HEAD `229db2f`.

## 1. Recovery lifecycle overview

Recovery runs in two places, and the distinction matters:

1. **Startup recovery** — inside `Engine::open`, after migrations and after
   the instance id is known, before the DEK is loaded and before any RPC is
   served (today: `rust/src/engine.rs:380` calling
   `workflow::restart_recovery`, `rust/src/workflow.rs:2621-2734`). Its job
   is **quarantine and classification only**: find stale leases, mark
   uncertain nodes, emit `resumed_after_restart`, and leave every instance
   in a safe, inspectable state. It **never advances** an instance and
   never re-executes an action. A recovery failure aborts startup (existing
   rule) — a half-recovered workflow store must not serve requests.
2. **Resume** — the first authorized `advance_instance` call *after*
   startup recovery, for an instance with no uncertain nodes. Resume is an
   ordinary advance: it loads the persisted position and continues. It
   happens on the next authorized invocation (manual `workflow.advance`, a
   timer firing, a signal, an outbox delivery, or a `checkStep` resolution)
   — **not automatically at startup**. Rationale: there is no background
   invoker in v1 (BLOCKER-4; approved record §3.2 reserves the invoker
   decision for Phase 6), and auto-executing actions at startup would be a
   behaviour change with no authorized trigger. Startup recovery therefore
   prepares resume; it does not perform it. (Open decision OD-5, doc E,
   records the alternative — auto-resume at startup once an invoker exists
   — and why it is not the v1 behaviour.)

The recovery lifecycle states are in doc B §7:
`idle → scanning → quarantining → awaiting_operator / resuming → idle`,
with `failed` aborting startup.

## 2. What recovery must determine (prompt §4.2)

For every non-terminal instance, recovery classifies each node into exactly
one bucket. The classification is a pure function of durable rows — no
external calls, no guessing:

| Bucket | Durable evidence | Meaning | Recovery action |
|---|---|---|---|
| Completed | Node row `completed` (or `skipped`) | The node's effect was recorded as complete | Never re-executed; position already past it |
| Not started | No node row, or row `pending` | Nothing ran | Eligible to run on resume |
| Started, not finished | Node row `running` with a **live** lease | The action call is (or was very recently) in flight | Left alone — a live lease is never pre-empted; only a later pass after expiry reclassifies it |
| Started, outcome unknown | Node row `running` with an **expired or absent** lease | The action may or may not have taken effect externally | → `state-check` + `uncertainNodes`; human `checkStep`, or Gate 2 reconciliation where the external system can confirm |
| Waiting | Node row `waiting` (timer/signal/window/approval) | Suspended on an external event | Left untouched; the wait's own mechanism (timer row, signal, approval row) resumes it |
| Failed, retryable | Node row `failed`, `attempt < max_attempts`, `now >= next_attempt_at` | A transient failure with budget left | Eligible to retry on resume (same as today's lazy retry) |
| Failed, exhausted | Node row `failed`, `attempt >= max_attempts` | No budget left | Instance already failed (terminal transition already ran) — nothing to do |
| Cancelled | Node row `cancelled` | Instance was cancelled | Terminal; excluded from recovery scans |
| Corrupt / unsupported | Row fails validation (bad status string, bad JSON, unknown `exec_state_version`) | State cannot be trusted as written | Quarantined (§5); never reset, never restarted from step zero |

The classification is deterministic: the same rows always classify the same
way, regardless of when recovery runs or how many times it has run.

## 3. Recovery algorithm (pseudocode)

Language-neutral specification. `db` is the single SQLite connection;
`now` is the engine's clock (UTC, RFC 3339 seconds). Every per-instance
block is one transaction (the existing SAVEPOINT pattern); a failure rolls
back that instance's block and aborts startup — it never leaves a
half-recovered instance.

```
function startup_recovery(db):
    # Runs inside Engine::open, after migrations, before serving RPCs.
    owner_token = mint_uuid()                       # this process's owner token (NEW)
    persist owner_token in settings                 # replaces any previous owner's token
    instances = SELECT * FROM workflow_instances
                WHERE status IN ('running', 'waiting')
                ORDER BY created_at ASC
    for inst in instances:
        recover_instance(db, inst, owner_token)
    # NOTE: no advance is performed here. Resume happens on later
    # authorized invocations (see §2).

function recover_instance(db, inst, owner_token):
    # --- 1. Validate execution-state version (fail closed) ---
    version = inst.exec_state_version ?? 0
    if version > CURRENT_EXEC_STATE_VERSION (1):
        quarantine_instance(db, inst, "UNSUPPORTED_STATE_VERSION",
            "execution state version {version} is newer than this engine understands")
        return
    if version not in (0, 1):
        quarantine_instance(db, inst, "UNSUPPORTED_STATE_VERSION",
            "unknown execution state version {version}")
        return

    # --- 2. Check execution ownership (NEW) ---
    if inst.owner_token is not NULL
       and inst.owner_token != owner_token
       and inst.instance_lease_expires_at > now:
        # Another live engine process owns this instance. Do not touch it.
        audit("workflow.instance.owned_by_other", inst.id, "live lease held by another process")
        return
    # Claim (or reclaim) ownership in the same tx as the work below.
    claim_ownership(db, inst, owner_token, now + 300s)

    # --- 3. Load the node tree ---
    if version == 0:
        nodes = load_legacy_nodes(db, inst)        # from workflow_steps rows
    else:
        nodes = SELECT * FROM workflow_exec_nodes WHERE instance_id = inst.id
    snapshot = parse(inst.state_json) or { }       # corrupt snapshot is tolerated: rows win
    validate snapshot shape if version == 1        # execStateVersion must be 1; else rebuild it

    # --- 4. Reconcile interrupted local transitions ---
    # A node can only be 'running' with a live lease if its action call is
    # genuinely in flight. At startup no call is in flight (single-threaded
    # engine, fresh process), so ANY 'running' node at startup is stale by
    # construction -- but we still honour the lease timestamp: a node whose
    # lease has not yet expired is re-checked on the next recovery pass
    # rather than pre-empted. (In practice, at startup, leases written
    # before the crash are already expired or will expire within 300 s.)
    stale = nodes where status == 'running'
                   and (lease_expires_at IS NULL or lease_expires_at < now)
    if stale is empty:
        # Nothing uncertain. If the snapshot disagrees with the rows, rebuild it.
        # If the instance was 'waiting', it stays 'waiting' with its wait intact.
        # If it was 'running' with no stale node, it stays 'running'.
        # Resume will happen on the next authorized advance.
        return

    # --- 5. Quarantine uncertain nodes (one transaction) ---
    begin_tx()
    for node in stale:
        UPDATE workflow_exec_nodes
           SET status = 'state-check', locked_by = NULL, lease_expires_at = NULL
         WHERE id = node.id
        append node.node_path to snapshot.uncertainNodes (deduplicated)
    UPDATE workflow_instances
       SET state_json = snapshot, updated_at = now
     WHERE id = inst.id
    emit outbox event molecule.workflow.resumed_after_restart
         {instanceId, definitionId, definitionVersion,
          expiredLeases: stale.count, uncertainStepCount: stale.count}
    audit("workflow.instance.resumed_after_restart", inst.id,
          "resumed after restart: {stale.count} stale lease(s) expired, step(s) marked state-check: {paths}")
    commit_tx()   # on error: rollback to savepoint; abort startup (existing rule)

    # --- 6. Identify uncertain external operations (classification only) ---
    # For each quarantined node, record what Gate 2 / the operator needs:
    #   - action type, attempt number, idempotency key, logical operation id (Gate 2)
    #   - external reference id if any (relay job id, change id, approval id)
    #   - whether the external system is queryable (relay job: yes, by job id;
    #     notification: no -- fire-and-forget; ITSM change: yes, by change id)
    # This step writes NOTHING. It only determines the checkStep prompt the
    # operator sees and the reconciliation path Gate 2 will take.
    for node in stale:
        classify_uncertainty(node)   # -> 'verifiable' | 'unverifiable' | 'pure' (see §4)

    # --- 7. Do NOT resume. ---
    # The instance now waits for checkStep (uncertain nodes) or for the next
    # authorized advance (no uncertain nodes). Startup recovery ends here.
```

**Idempotence proof sketch:** re-running `startup_recovery` over an
already-recovered database finds no `running` node with an expired lease
(they are all `state-check` with leases cleared), so `stale` is empty for
every instance and the function returns without writing. The only writes on
a second run are the owner-token claim (same value, idempotent) and — if a
snapshot was rebuilt — the rebuilt snapshot (same content). The existing
test `restart_recovery_expires_stale_lease_and_marks_state_check`
(`workflow.rs:4822-4897`) already asserts the second run is a no-op for the
v0 path; the v1 path must carry the same assertion (doc A §11 criterion 3).

**Why the lease-expiry check still matters at startup:** a strict reading
says every `running` node at startup is stale (no call can be in flight in
a fresh single-threaded process). The design keeps the expiry check anyway,
because (a) it preserves the existing, tested behaviour exactly for v0
instances; (b) it is the correct rule for a future multi-process deployment
where a second engine process may run recovery while the first still holds
live leases; and (c) it makes recovery safe to run at any time, not only at
startup — the same function can serve a future "recover now" RPC without a
special case.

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
| Mid-compensation | Compensation position points at the first uncompleted compensation step; phase `running` | Resume compensation from that position | Completed compensation steps are never re-run |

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
| Inconsistent checkpoint (snapshot position disagrees with rows) | Snapshot-vs-rows comparison at load | Rows win; snapshot rebuilt; audit `workflow.state.snapshot_rebuilt`. A *persistent* disagreement across restarts is a bug signal, surfaced in the log — not silently tolerated. |
| Corrupt lease record (unparsable timestamp, garbage owner token) | Lease parse failure | Treated as **expired** (fail-closed towards recovery, not towards execution): the node is quarantined as `state-check`. A corrupt lease never grants continued execution. |
| Missing `workflow_exec_nodes` table (pre-Phase-2 database) | `exec_state_version == 0` | Legacy path: `workflow_steps` rows are the nodes (§C6.2). Not an error. |
| Snapshot `execStateVersion` disagrees with the instance column | Comparison at load | The column wins; the snapshot is rebuilt. |

## 6. Ownership and leases in recovery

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
  `UPDATE … WHERE owner_token IS NULL OR lease_expires_at < now` — the
  claim itself is atomic, so two processes racing recovery cannot both
  claim the same instance. `workflow.advance` re-reads the instance row
  and refuses with `INSTANCE_LEASED` if the owner token is not its own.
- **Stale ownership after a crash:** the crashed process's owner token is
  simply abandoned; its leases expire after at most 300 s, and the next
  recovery reclaims them. No token revocation protocol is needed.
- **Manual intervention states:** `state-check` (uncertain nodes),
  quarantined instances (§5), and `cancelled` are the three states that
  require an operator. All three are visible through `describe` (which
  lists node statuses, uncertain nodes, and the quarantine reason) — no
  separate intervention queue is needed in v1.
- **Terminal states:** `completed`, `failed`, `cancelled` (instances);
  `completed`, `failed`, `skipped`, `cancelled` (nodes). Terminal is
  forever: no transition out except the explicit `checkStep` `retry` path
  from `state-check`, which is not a terminal state.

## 7. Recovery events and audit (safe emission)

Recovery emits exactly one event per affected instance
(`molecule.workflow.resumed_after_restart`, payload: instance id, definition
id/version, `expiredLeases` count, `uncertainStepCount`) and one audit row
per affected instance — both inside the per-instance recovery transaction
(existing pattern, `workflow.rs:2670-2704`). Recovery **never** emits an
event for an unaffected instance (no noise), and never emits step-level
events during recovery (the step transitions are recorded by the
`state-check` status change itself, visible in `describe`).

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
- It does not dispatch the outbox (delivery remains manual RPC).
- It does not consume `workflow_signals` rows (including relay
  `consumed=0` rows — verified: no consumer exists; resumption always
  requires an explicit `workflow.signal` call).
- It does not reconcile Relay jobs (no `relay_jobs` rows are touched at
  startup — verified: no reclaim exists). Gate 2 defines reconciliation;
  until then, a mid-flight Relay job leaves its step in `state-check`.
- It does not convert v0 instances eagerly (§C6.2 — lazy conversion on
  first advance).
- It does not delete anything: no instance, node, timer, signal, or event
  row is deleted by recovery. Ever.
