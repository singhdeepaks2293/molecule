# Phase 2 — Interpreter: Containers, Expressions, Recovery, Idempotency

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. Phase 2 implementation
> requires (a) formal approval of Gate 1 (blocked — see issue #28), (b) review/approval of Gates 2–4,
> (c) resolution of the Phase-2-blocking open decisions listed in §22, and (d) a separate explicit
> implementation authorization from the project owner.
> **Verified vs proposed:** claims about current code were verified against `8542131` (see §0). Anything
> labelled **NEW / PROPOSED / DESIGN** does not exist in code today. **CODE TODAY** means verified in
> `rust/src/` at `8542131`. **GATE 1/2/3/4 DESIGN** means specified in the gate documents, not built.

## 0. Verified baseline (re-verified 2026-12-04)

| Fact | Evidence at `8542131` |
|---|---|
| Schema v24; v23 reserved for issue #9; next free migration number is v25 (revalidate at implementation start, plan §23.2 OD-8) | `rust/src/migrations.rs`: `MIGRATION_V24_SQL`, `latest_version() == 24` |
| Phase 1 landed in commit `229db2f`: `workflow_catalogue` table (catalogue v1: 13 actions, 13 NEVER entries, 3 control steps — the waits — 4 trigger types, 9 expression operators, 4 Relay capabilities); `workflow.catalog.get` (`workflow:read`); `workflow_definitions.schema_version` 0 legacy / 1 canonical `molecule-flow/1`; values-inclusive secret scan + fail-closed `Engine::audit` boundary | `git show --stat 229db2f`; `rust/src/secret_scan.rs`, `rust/src/workflow.rs` |
| Execution-row table today is `workflow_steps` (migration v16), **not** `workflow_exec_nodes` | `migrations.rs:2221-2236`; no `UNIQUE (instance_id, step_key)`, no FK |
| Step execution is **three separate transactions** (lock → execute → record outcome), not one | `rust/src/workflow.rs:2296-2303` doc comment; lock `:2407-2418`, execute `:2427`, outcome `:2429-2445` |
| No `uncertain` status; uncertainty today is only `state-check` quarantine + `uncertainSteps` array in `workflow_instances.state_json` | `workflow.rs:2643-2680` (`restart_recovery`), `:2664-2674` |
| No loops / parallel / branches / containers in code; `execute_step_action` is a flat match on exactly 13 action types; anything else → `failed_unsupported` | `workflow.rs:1769-`; grep `parallel|for_each|branches|failFast` in `workflow.rs`/`relay.rs` = 0 hits |
| Conditions evaluated solely by `events::eval_condition` (9 operators); there is no `workflow::eval_condition` | `events.rs:2051-`; `workflow.rs:2797` |
| No dispatch-time `$secretRef` refusal; `resolve_value` passes unknown forms through verbatim | Gate 4 §0.3 item 1; `workflow.rs:1520-1603`; `secret_scan.rs:200-219` allows the sanctioned reference form |
| No `workflow.simulate`; no `[REDACTED]` masking anywhere | Gate 4 §0.3 item 2 |
| No expression size/depth/regex limits; `eval_condition` recurses on `all`/`any`/`not` with no depth cap; no regex crate in the engine | Gate 4 §0.3 item 4; `secret_scan.rs:43` |
| Real Relay worker never emits `acknowledged` (issue #23); multi-target nonce-replay defect open (issue #24) | Gate 2 §0.4, §7.4 |
| RPC surface: 416 methods (schema v24, 122 tables); workflow methods listed in §10 | `docs/schema/01-json-rpc-methods.md:483-498` |
| Permissions today: `workflow:read` (Admin/Operator/Read-Only), `workflow:manage` (Admin), `workflow:signal` (Admin/Operator) | `migrations.rs:2274-2279` |

Phase 2 builds the interpreter **on the Gate 1-designed model** (`workflow_exec_nodes`, one-transaction-per-transition, fencing, in-transaction audit), not on code today. Where Gate 1 design and code today differ, the difference is named and the Gate 1 design governs.

## 1. Purpose and scope

Build the Rust interpreter that executes canonical `molecule-flow/1` definitions: restricted expressions and
conditions, `control.condition`, `control.loop`, `control.parallel`, `control.set_variable`, the four wait
controls (`wait.signal`, `wait.timer`, `wait.window`, `control.wait_approval` as a *waiting placeholder only* —
see §22 OD-10), error handling, retries, resume/checkpointing, lease recovery, idempotency, and enforcement of
all execution limits in Rust. Phase 2 is the Phase 2 exit test (Gate 5) as well as the interpreter: it is not
complete until both Gate 5 test classes pass (§18).

In scope: container-state serialization (Gate 1); side-effect idempotency + reconciliation (Gate 2);
parallel output contract (Gate 3); secrets + expression conformance (Gate 4); the OD-6 pre-Phase-2 fix
(dispatch-time `$secretRef` refusal — a separate small code fix that must land and be verified *before*
interpreter work that could carry a reference further); the 60-second maintenance tick + `workflow.recover`
(OD-11/OD-16/OD-17/OD-18/OD-21); compensation execution (failed-first, OD-12/OD-20); immutable instance-input
tables (OD-13); fencing (OD-14); interpreter versioning (OD-15); in-transaction audit (OD-19).

Out of scope: approvals UI and approval persistence beyond the `wait_approval` placeholder (Phase 3);
simulation and publish gating (Phase 4); editors (Phases 5–6); schedule/webhook triggers (Phase 6);
new domain actions `cmdb.ci.list` / `itsm.incident.create` (Phase 6); subflows / parent instances (excluded
from v1, plan §23.2 OD-7); rollback actions; `matches` regex operator if G4-OD-1 defers it to v1.1;
`changed` operator if G4-OD-3 defers it (see §22).

## 2. Functional requirements

1. **FR-2.1** Execute canonical definitions (schemaVersion 1) and legacy definitions (schemaVersion 0, flat steps) through the same interpreter; legacy steps execute as today (flat, in declaration order).
2. **FR-2.2** `control.condition`: evaluate a restricted condition (§5 of Gate 4) against trigger/inputs/vars/step outputs; take exactly one branch; record the decision (branch taken + evaluated values hash or full values per OD-7) in the node row.
3. **FR-2.3** `control.loop`: iterate over a list value or a count; per-iteration identity `(stepKey, iterationIndex)`; iteration outputs keyed by that pair; resume never re-executes completed iterations; max 1,000 iterations (definition) and the 5,000-executed-steps-per-instance cap (§3).
4. **FR-2.4** `control.parallel`: interleaved (not concurrent) branch execution per Gate 3; max 8 branches per node (G3-OD-4 recommendation A); keyed-map output (§4.4 of Gate 3); `failFast` default `true`; discard rule per G3-OD-2 (entry kept, value excluded, marker set).
5. **FR-2.5** `control.set_variable`: typed variable assignment in `vars.*` namespace only; variables are part of the durable snapshot, never a secret carrier (secret-shaped values refused per Gate 4 §1.3).
6. **FR-2.6** Waits: `wait.signal` / `wait.timer` / `wait.window` execute as today (timer rows, signal consumption via `workflow.signal` / `workflow.checkStep`); `control.wait_approval` in Phase 2 is a *validation-accepted waiting placeholder* that parks the instance in `waiting` and can only be resolved by Phase 3 machinery — it must not approve anything by itself (OD-10; see §22).
7. **FR-2.7** Retries (CORRECTED in R7 — historical wording quoted for auditability, was "a failed adapter outcome permits retry"): per-step `maxAttempts` (default 3, max 10); retry keeps the same `logical_operation_id` (Gate 2 §2.1); a `failed_no_effect` adapter outcome permits automatic retry with the same id within retry policy; `partial_effect` / `uncertain` / `reconciliation_required` must never be auto-re-executed; `succeeded` returns the stored result; `in_progress` starts no duplicate execution; a request-hash mismatch is refused; non-idempotent actions follow the Gate 2 refusal rules (§2.4).
8. **FR-2.8** Resume: after lease expiry or restart, the next dispatcher resumes from the last durable checkpoint; completed loop iterations, completed branches, and completed steps are never re-executed.
9. **FR-2.9** Compensation: on instance failure, failed-first ordering (OD-12): one transaction sets `status=failed` + `compensation_phase=running` + emits `failed`; compensation steps then execute as a post-terminal phase under `compensation.<key>` node rows, declaration order; waiting compensation steps are refused at validation (`WAITING_COMPENSATION_PROHIBITED`, OD-20 approved) and treated as step failure at dispatch (`WAITING_COMPENSATION_UNSUPPORTED`). **Gate (CORRECTED — B5, consolidated correction pass, 2026-12-04):** if one or more nodes are `uncertain` or `state-check` at failure time, the transaction sets `compensation_phase='needs_intervention'` instead, and compensation does not start until every such node is resolved through the resolution-only exception (Gate 1 §8 rule 2b; `phase-2-to-final-contract-matrix.md` §6). Compensation never runs against an assumed outcome.
10. **FR-2.10** Cancellation: `workflow.cancel` cancels the instance and all eligible in-flight branches atomically (Gate 3 §5.3, A7); already-applied side effects are not assumed cancelled — they go to reconciliation.
11. **FR-2.11** Maintenance: the 60-second Electron-main tick calls `workflow.recover` (new RPC, `workflow:recover`, Admin only, authenticated by the per-launch maintenance token over the inherited pipe/fd — OD-18/OD-21 approved transport); the tick classifies/quarantines only — it never advances, never fires timers, never dispatches the outbox (OD-11/OD-16).
12. **FR-2.12** Reconciliation: `workflow.reconcile` (new RPC, `workflow:manage` per G2-OD-5 recommendation A) applies an operator verdict to an `uncertain` node; automatic reconciliation queries adapters that declare `reconciliationSupport` (Gate 2 §4.1); recovery itself never applies verdicts (G2-OD-2 recommendation A).
13. **FR-2.13** Every state transition is one transaction: node row + parent position + counters + snapshot + outbox event + audit row (OD-19), fenced by owner token + `owner_generation` (`STALE_FENCE_REJECTED` on 0 rows, OD-14).
14. **FR-2.14** `workflow.recover`, `workflow.reconcile`, `workflow.resume_compensation` (OD-12) are new RPCs; all existing workflow RPCs keep their methods, permissions, and response shapes (§10).

## 3. Non-functional requirements

- **Determinism:** same definition + same inputs + same stub-free execution produces the same node paths, ids, and output shapes; parallel aggregated output is deterministically serialized (Gate 3 §4.2) so hashes are stable.
- **Boundedness:** all plan §6 limits enforced in Rust at validation *and* re-checked at runtime: 500 steps, depth 12, 1,000 loop iterations, 5,000 executed steps/instance, 8 parallel branches/node, max 10 attempts (default 3), default action timeout 300 s, 300 s step lease, 4,000-char log output, 2,000 log entries/run, 256 KiB definition, advance guard 100/call. A malicious client bypassing the renderer cannot exceed them.
- **Crash safety:** no committed-but-unaudited transition; no lost node row; a crash at any point in the Gate 2 crash-point matrix leaves the instance classifiable by recovery (Gate 2 §5).
- **Performance:** advance guard 100 steps/call unchanged; one transaction per transition (no N+1 writes per step); node-row lookup by `(instance_id, node_path)` indexed; maintenance tick completes in bounded time and never blocks the UI thread (it is an IPC call to the engine, not renderer work).
- **Offline/local-first:** everything in this phase works with no network, no Kafka, no external service. Kafka remains an optional outbound mirror, never on the execution path.
- **No panics as a security response:** malformed/adversarial input produces a controlled rejection (`VALIDATION_FAILED`, `OUTPUT_REJECTED`, `EXPRESSION_TOO_LARGE`, `INVALID_REGEX`), never an engine panic (Gate 4 §1, plan §5.6 item 9).

## 4. Architecture and component responsibilities

| Component | Responsibility in Phase 2 |
|---|---|
| Rust engine (`rust/src/workflow.rs`, new `rust/src/workflow_interp.rs` — see §5) | Interpreter, container state, expression evaluator, idempotency, reconciliation, recovery, fencing, audit-in-tx, limits |
| `workflow_exec_nodes` (NEW, Gate 1 OD-4 recommendation A) | One row per addressable node (step, loop iteration step, branch step, compensation step); `workflow_steps` stays untouched as history |
| Electron main | 60 s maintenance tick (OD-11/OD-16); per-launch token minting + inherited-pipe transport (OD-18/OD-21); IPC deny-list for `workflow.recover`; engine lifecycle (spawn/re-spawn; token cannot be re-established to a live engine) |
| React renderer | None in Phase 2 except surfacing new instance states (`uncertain`, `state-check`, `compensation_phase`, reconciliation UI hooks) on the existing WorkflowInstances page — no new editor, no new authority |
| Python SDK | Thin wrappers for the new read/reconcile/recover RPCs (§8); no execution authority |
| SQLite | Authoritative state; migration v25 (revalidate number at implementation start) |

## 5. Rust engine responsibilities

- **Interpreter core (NEW module, e.g. `workflow_interp.rs`, called from `workflow.rs::advance_instance`):** tree-walk over the canonical definition; dispatch leaf actions through the existing `execute_step_action` match (13 actions only); container nodes (`condition`/`loop`/`parallel`/`set_variable`) handled by the interpreter, never by leaf dispatch.
- **Container-state serialization (Gate 1):** versioned state schema (`stateVersion: 1`) per container — type, step key, status, iteration index, completed iteration outputs keyed by `(stepKey, iterationIndex)`, current item identity, child execution state, completed branch outputs, in-flight child state, resume checkpoint, idempotency info; max depth 12; snapshot stored in the node row + derived snapshot (OD-13: immutable `workflow_instance_inputs` + `workflow_variables` tables are the source of truth; the snapshot is purely derived, with `snapshot_hash`).
- **Expression evaluator (NEW `workflow::eval_condition` + template resolver, Gate 4):** 18-operator language (9 shared with `events::eval_condition` + 9 new), subject to G4-OD-1 (`matches` deferred to v1.1 if approved) and G4-OD-3 (`changed` deferred); limits — regex ≤500 chars, template input ≤200,000 chars, step output log ≤4,000 chars, expression depth cap (Gate 4 §2.3); conformance fixture shared with `events::eval_condition` (§18).
- **Idempotency (Gate 2):** mint `logical_operation_id` (UUID v4) exactly once per logical node execution, persist in the node row *before* dispatch, propagate as `logicalOperationId` in the dispatch envelope; adapter capability contract (`idempotencySupport: "logical-operation-id" | "none"`, `reconciliationSupport: "query-by-logical-operation-id" | "none"` — CORRECTED in R7, was the shorthand `idempotent: true/false`); refusal rule for non-idempotent adapters in retryable scopes (G2-OD-3 recommendation A: validation for re-execution scopes, coercion at top level).
- **Uncertainty + reconciliation (Gate 2):** `uncertain` node status (NEW); blocking rule — an uncertain node blocks instance advance; verdicts are records, not a status — exactly Gate 2 §3.4's six (`external_succeeded` / `external_failed` / `external_in_progress` / `operator_completed` / `operator_failed` / `operator_retry`), each carrying `evidence_source` (`adapter` vs `operator`, NB-2) (CORRECTED — the previous revision used a three-value verdict vocabulary that matched no gate document); `workflow.reconcile` applies verdicts; `workflow.checkStep` extended to resolve uncertain nodes (outcome `retry` keeps the id; `completed`/`failed` record the verdict with operator note ≤500 chars, secret-scanned). On a terminal instance (`failed` with phase `needs_intervention`, or `cancelled`), `retry` is refused — only `completed`/`failed` verdicts are permitted (Gate 1 §8 rule 2b). Adapter outcomes use the seven-way taxonomy (`received` / `in_progress` / `succeeded` / `failed_no_effect` / `partial_effect` / `uncertain` / `reconciliation_required`); only `failed_no_effect` may auto-retry; the stale-`in_progress` recovery contract is `phase-2-to-final-contract-matrix.md` §5.
- **Parallel (Gate 3):** interleaved round-robin scheduler inside `advance_instance`; one row per branch + one row per branch step; join semantics per §3.1–§3.3 of Gate 3 (failFast true: parent node fails without waiting on an uncertain branch, branch reconciles independently — G3-OD-1 recommendation A **as revised**; failFast false: join suspended until the branch resolves); **the instance does not proceed to compensation while any branch is `uncertain`** — failure sets `compensation_phase='needs_intervention'` until resolution (B5; contract matrix §6); waiting branches do not count against the advance guard (G3-OD-3 recommendation A); 8 branches per node (G3-OD-4 recommendation A).
- **Recovery (`recover_instances`, Gate 1 doc D):** classify/quarantine only — stale leases → `state-check` or `uncertain` per Gate 2 §5.2; limbo detection for mid-compensation crashes → `workflow.resume_compensation`; never advances, never transitions except limbo completion; one `recovery_run_id` UUID per pass for audit correlation (OD-19). Stale `in_progress` adapter records follow the complete recovery contract in `phase-2-to-final-contract-matrix.md` §5 (staleness by lease expiry + backoff cap, previous owner fenced, duplicate dispatch prevented by stable id + adapter dedup, unresolved outcomes to reconciliation — M5).
- **Fencing (OD-14):** owner token + `owner_generation` on the parent instance; conditional writes; `STALE_FENCE_REJECTED` on 0 rows; a stale-fence outcome write classifies the node `uncertain` (Gate 2 §3.5 A7).
- **Audit-in-tx (OD-19):** transactional audit entry point; the 23 post-commit `workflow.rs` audit sites move inside their transactions; per-class fail-closed policy (authorization changes always fail closed; execution progress/recovery/compensation fail closed once OD-19 lands; read-only inspection never fails closed on audit); callers propagate audit errors instead of `let _ =` discarding them.
- **OD-6 fix (pre-Phase-2, separate authorization):** dispatch-time refusal of `$secretRef` — any `$secretRef` reaching dispatch is refused fail-closed before it reaches an action handler; the false doc comment in `secret_scan.rs:35-40` is corrected when the fix lands.
- **Limits + guards:** validation-time and runtime re-checks (§3); interpreter version recorded per instance (OD-15) so a definition executed under interpreter v1 is never silently re-interpreted under v2.

## 6. Electron main-process responsibilities

- Spawn the engine with the per-launch maintenance token: mint 32 CSPRNG bytes at spawn, pass via an inherited pipe (fd 3 on POSIX; inherited anonymous-pipe handle on Windows — OD-21 approved transport; exact Windows handle-delivery mechanism is Gate 1 blocker #1, issue #28 — Phase 2 implementation must not proceed past design until #28 is resolved for the Windows contract, see §22).
- 60-second tick while the app is open and the engine is healthy: in-flight guard, stopped on before-quit, same bounded pattern as the existing 30-second heartbeat; calls `workflow.recover` with the token in a dedicated field (never in the environment, never logged); on token/transport failure, log and retry next tick — never retry in a tight loop.
- IPC handler denies `workflow.recover` by method name for renderer callers; HTTP proxy denies it by method name (403, no engine call). Only the tick path (token) and an explicit logged-in Admin on-demand call may reach it.
- Engine restart re-establishes authority: main mints a fresh token at spawn; if main restarts while the engine keeps running, main must re-spawn the engine (token cannot be re-established to a live engine — by design).
- Main owns lifecycle coordination only. It never validates definitions, never evaluates expressions, never decides approvals, never executes workflow steps, never writes workflow state directly to SQLite.

## 7. React/TypeScript renderer responsibilities

- **Phase 2 renderer work is display-only.** Existing `Workflows` / `WorkflowInstances` pages surface the new durable states: `uncertain` nodes, `state-check` quarantine, `compensation_phase` (`pending`/`running`/`needs_intervention`/`completed`/`failed`), reconciliation affordance (calls `workflow.reconcile` / `workflow.checkStep` through the existing IPC bridge — the engine decides).
- The renderer must never: mint `logical_operation_id`s, evaluate conditions, rewrite step references, decide reconciliation verdicts, or call `workflow.recover` (denied by method name, §6).
- No new editor in Phase 2. Catalogue consumption stays as Phase 1 built it (`workflow.catalog.get` → palette data). **Catalogue versions (CORRECTED — B1):** the catalogue is v2 from Phase 2 (Gate 2 `idempotencySupport` / `reconciliationSupport` capability fields, seeded in migration v25); v3 entries (the two new actions) arrive only in Phase 6. The previous sentence ("v2 entries only in Phase 6") collided with Gate 2's v2 and is withdrawn; see `phase-2-to-final-contract-matrix.md` §2.
- Run view additions (plan §12, Phase 2 subset): instance id, definition version, trigger source, start time, status, current step, progress, retry history, lease-recovery history, branch status, error info, audit references. Uncertain outcomes are displayed distinctly from ordinary failures, with a reconciliation path link.

## 8. Python SDK responsibilities

- Thin typed wrappers in `python-sdk/molecule_sdk/client.py` (same `_call` pattern as existing methods): `get_workflow_instance`, `list_workflow_instances`, `reconcile_workflow_step` (`workflow.reconcile`), `check_workflow_step` (existing `workflow.checkStep`), `recover_workflows` (`workflow.recover` — Admin session only; the SDK never holds the maintenance token and never calls the tick path).
- The SDK must not: evaluate expressions, mint operation ids, apply verdicts locally, or bypass Rust authorization. Every call carries the user's session id; the engine enforces permissions.
- No new SDK dependency. SDK version bump + changelog entry only when the RPCs land.

## 9. SQLite schema and persistence requirements

Migration **v25** (number to revalidate at implementation start; v23 stays reserved for issue #9):

| Table / change | Purpose |
|---|---|
| `workflow_exec_nodes` (NEW, Gate 1 OD-4 A) | `id`, `instance_id`, `node_path` (e.g. `steps.<key>`, `steps.<loop>.iterations.<n>.steps.<key>`, `steps.<parent>.branches.<branch>.steps.<key>`, `compensation.<key>`), `step_key`, `node_type`, `status` (`pending`/`running`/`waiting`/`completed`/`failed`/`state-check`/`skipped`/`cancelled`/`uncertain`), `attempt`, `max_attempts`, `logical_operation_id` (Gate 2, UNIQUE per logical execution), `input_ref`, `output_ref`, `error_code`, `container_state_json` (versioned), `fence_owner`, `owner_generation`, `created_at`, `updated_at`; `UNIQUE (instance_id, node_path)`; index on `(instance_id, status)` |
| `workflow_steps` | **Untouched** — history only; no new columns, no migration of existing rows |
| `workflow_instance_inputs` (NEW, OD-13) | Immutable instance inputs; source of truth for resume |
| `workflow_variables` (NEW, OD-13) | Immutable-per-write variable history (`instance_id`, `name`, `value_json`, `written_at`, `written_by_step`); current values derived |
| `workflow_instances` additions | `compensation_phase`, `interpreter_version` (OD-15), `snapshot_hash` (OD-13); `uncertainSteps` array retained for compatibility until nodes are authoritative, then derived |
| `workflow_reconciliation_verdicts` (NEW, Gate 2 §6) | `id`, `node_id`, `instance_id`, `verdict` (`external_succeeded` / `external_failed` / `external_in_progress` / `operator_completed` / `operator_failed` / `operator_retry` — CORRECTED, was `succeeded`/`failed`/`not_started`), `evidence_source` (`adapter` / `operator`, NB-2), `decided_by`, `note` (≤500 chars, secret-scanned), `decided_at`; verdict + node transition + audit row in one tx |
| `relay_jobs` additions (Gate 2 §6.2) | `logical_operation_id` column + index, for adapter dedup lookup |
| `workflow_catalogue` (v2 seed, Gate 2 §2.2/§6.3) | Per-action `idempotencySupport` + `reconciliationSupport` fields seeded deterministically; `catalogueVersion` 2; v1 rows retained. Definitions pin their catalogue version; upgrades are explicit and validated (`phase-2-to-final-contract-matrix.md` §2). The `relay.job.submit` seed declaration is NB-1-conditional (R7): the worker does not dedupe by `logicalOperationId` today, so the declaration is a design requirement, not implemented capability (Gate 2 §2.2). |
| `workflow_approvals` | **Not** in Phase 2 (Phase 3, OD-1) — the `wait_approval` placeholder parks in `waiting` only |
| Indexes | `(instance_id, node_path)`, `(logical_operation_id)`, `(instance_id, status)`; no destructive migration; existing definitions remain readable; old rows never silently rewritten |

## 10. JSON-RPC API requirements

Existing methods keep method names, permissions, and response shapes (`docs/schema/01-json-rpc-methods.md:483-498`):

| Method | Permission | Phase 2 change |
|---|---|---|
| `workflow.definition.*`, `workflow.catalog.get`, `workflow.start/signal/cancel/describe/getInstance/listInstances/advance/processTimers/checkStep` | As today (`workflow:read`/`manage`/`signal`) | `checkStep` gains uncertain-node resolution; `advance` drives the interpreter; `processTimers` unchanged in Phase 2 (timer firing stays an explicit `workflow:manage` call, not a background loop) |
| `workflow.recover` (NEW) | `workflow:recover` (NEW, Admin role only — OD-17) | Classify/quarantine only; token-authenticated tick path (actor `system:maintenance`) or explicit Admin on-demand call (actor = Admin user id); any advance/timer/outbox attempt refused |
| `workflow.reconcile` (NEW) | `workflow:manage` (G2-OD-5 recommendation A) | Applies a verdict to an `uncertain` node; params `{instanceId, nodePath, verdict, note?}`; verdict + transition + audit in one tx |
| `workflow.resume_compensation` (NEW) | `workflow:manage` | Resumes a stranded post-terminal compensation phase (OD-12 limbo) |
| `workflow.releaseRelaySlot` (NEW, M4) | `workflow:manage` | Releases a Relay concurrency slot held by an `uncertain` job without resolving the node (params `{instanceId, stepKey, reason}` — reason ≤ 500 chars, secret-scanned); audited with the explicit acknowledgement that the external operation may still be running; the node stays `uncertain` and still requires reconciliation |
| `workflow.catalog.get` | `workflow:read` | Catalogue v2 seeded in Phase 2 (Gate 2 `idempotencySupport` / `reconciliationSupport` fields, migration v25); v1 rows retained; v3 entries arrive in Phase 6 (CORRECTED in R7 — was "v1 unchanged in Phase 2; v2 entries arrive in Phase 6") |

New methods must be added to `docs/schema/01-json-rpc-methods.md` and `SCHEMA_REFERENCE.md` with params, permissions, and error codes (`VALIDATION_FAILED`, `STALE_FENCE_REJECTED`, `OUTPUT_REJECTED`, `WAITING_COMPENSATION_PROHIBITED`, `WAITING_COMPENSATION_UNSUPPORTED`, `EXPRESSION_TOO_LARGE`, `INVALID_REGEX`, `UNCERTAIN_NODE_BLOCKED`).

## 11. Event and outbox requirements

- Every state transition emits its `molecule.workflow.*` event in the **same transaction** as the transition (outbox pattern, Gate 1/OD-19); the outbox consumer `workflow` delivers triggers as today; Kafka mirrors outward only.
- New event types (all versioned, added to `event_catalogue.json` + `docs/schema`): `molecule.workflow.node.uncertain`, `molecule.workflow.node.reconciled`, `molecule.workflow.compensation.started`, `molecule.workflow.compensation.completed`, `molecule.workflow.recovered` (per recovery pass, with `recovery_run_id`), `molecule.workflow.step_compensated` (per compensation step, OD-12).
- Ordering change (OD-12, must be communicated to consumers): the `failed` event now precedes `compensation_completed`; consumers must check `compensation_phase` after `failed`.
- Outbox payloads are values-inclusive secret-scanned before enqueue (G4-OD-4 recommendation A); a violation is a controlled rejection, never a persisted leak, never an engine panic.
- No new event is emitted for `workflow.definition_published` unless a real publisher exists (plan §23.6 §5 decision — still true in Phase 2; publishing arrives in Phase 4).

## 12. Authorization, permissions and SoD requirements

- Reuse existing AAA/RBAC; no second IAM. New permission: `workflow:recover` (Admin role only). `workflow.reconcile` reuses `workflow:manage` (G2-OD-5 A). No new role in Phase 2.
- The maintenance principal `system:maintenance` holds exactly one permission (`workflow:recover`) for exactly one method (`workflow.recover`); it is not a session and never gains `workflow:manage`.
- Delegated execution identity (`delegation.executor`) is re-validated at every delegated dispatch as today; delegation can never approve its own execution (SoD carries into Phase 3 — Phase 2 must not create any path where the executor resolves its own `uncertain` node as a verdict without `workflow:manage` and an audit row naming the human actor).
- `workflow.checkStep` outcomes on uncertain nodes require `workflow:manage`; the operator note is attestation, not a free-text dump (secret-scanned, ≤500 chars).
- The engine enforces all of this; the renderer and SDK enforce nothing.

## 13. Audit requirements

- Every transition, verdict, recovery classification, compensation step, fence rejection, and maintenance-tick pass writes a hash-chained audit row **inside the same transaction** as the state change (OD-19); tick-path rows use actor `system:maintenance` (+ `maintenance_tick` marker), on-demand rows use the Admin user id.
- Audit payloads are validated by the fail-closed `Engine::audit` boundary (Phase 1, BLOCKER-2); unsafe content is rejected before persistence, never redacted after the fact.
- `recovery_run_id` (one UUID per recovery pass) correlates repeated passes; repeated passes emit nothing new when nothing changed.
- Reconciliation verdicts record actor + node path + verdict + `verdict_id` in the same tx as the transition.

## 14. Failure handling and recovery

- Crash-point matrix (Gate 2 §5): crash before dispatch → node stays `pending`, safe to dispatch; crash after external success, before outcome tx → node `uncertain`, reconciliation decides; crash during outcome tx → tx rolls back, node `uncertain` on next recovery; crash mid-compensation → limbo detection + `workflow.resume_compensation`; crash mid-parallel → completed branches intact, in-flight branches classified per Gate 2 (Gate 3 §5.4 rows P-1–P-7). Stale `in_progress` adapter records follow the complete recovery contract in `phase-2-to-final-contract-matrix.md` §5 (scenarios R-1–R-8, each a Phase 7 kill-test — M5).
- Instance failure with an `uncertain`/`state-check` node outstanding sets `compensation_phase='needs_intervention'`; compensation does not start until every such node is resolved (Gate 1 §8 rule 2b; contract matrix §6 — B5). A late reconciliation verdict for a terminal compensation phase is refused (`LATE_RECONCILIATION_REFUSED_TERMINAL`), audited, and visible in verdict history — it never changes a terminal outcome.
- Lease expiry (300 s, OD-9 deferrable — duration unchanged in Phase 2): next dispatcher acquires a valid lease, loads persisted container state, resumes from the last durable checkpoint.
- Retry limits: max 10 attempts, default 3; retry exhaustion → node `failed`, instance failure path + compensation.
- Timeouts: default action timeout 300 s (OD-3 deferrable — per-action timeout vs lease stays as today: the lease is the bound, not a liveness proof).
- Cancellation never assumes in-flight side effects were cancelled; uncertain side effects require reconciliation.
- No rollback is assumed unless a specific action/adapter supports it — there is no rollback action in v1 (plan §9.3).

## 15. Security boundaries and threat model

- **Renderer is untrusted input.** All validation, limits, and authorization are re-checked in Rust; a forged RPC (direct stdio/HTTP call bypassing the renderer) gets the same enforcement.
- **Secrets:** resolved secret values never enter persistent workflow state, step outputs, logs, diffs, outbox payloads, audit payloads, or error messages (Gate 4 §1). `$secretRef` is refused at dispatch (OD-6 fix) and refused inside loop items / branch conditions (Gate 4 A3). Aggregated parallel output is scanned as a single JSON value before persistence; detection fails the parent with `OUTPUT_REJECTED` without persisting anything (Gate 3 §4.4 / Gate 4 §1.3).
- **Expressions:** no `eval`, no regex crate (G4-OD-1 — `matches` deferred to v1.1 if approved); path traversal refused (Gate 4 §3.4); unknown paths produce validation warnings / execution errors per documented policy, never silent authorization grants.
- **Maintenance token:** 32 CSPRNG bytes per engine launch, memory-only, never persisted/logged/returned, rotation = revocation; transport = inherited pipe/fd (OD-21 approved); env-var transport rejected; CLOEXEC / explicit inherit list so relay children never inherit it; engine closes it before spawning relay workers; core dumps may capture heap memory including the token — deployment should disable/restrict core dumps (documented residual risk, not a guarantee — OD-21).
- **Threat actors (per Gate 1 OD-18/OD-21):** renderer compromise, HTTP-proxy caller, stale executor, malicious definition author, operator error. Same-UID active attack and privileged-administrator attack are excluded as documented in OD-21.
- **Windows/POSIX difference:** POSIX fd 3 contract is specified; the exact Windows handle-delivery mechanism is Gate 1 blocker #1 (#28) — Phase 2 must not claim the Windows contract complete until #28 closes.

## 16. Concurrency and performance considerations

- Single-threaded, synchronous interpreter (approved architecture); parallel branches are **interleaved round-robin**, never threads, never async (Gate 3 §1.1).
- One transaction per state transition; fenced conditional writes serialize competing dispatchers; the advance guard (100/call) bounds work per call; waiting branches do not consume guard budget (G3-OD-3 A).
- Relay job concurrency slots: **held** while a job is `uncertain` (G2-OD-4 recommendation B — CORRECTED, was A "released on `uncertain`"; contract matrix §8.4). A slot is released only when its node resolves (same transaction as the verdict) or by an explicit, authorized, audited operator release (`workflow.releaseRelaySlot`); a group can wedge at 5 `uncertain` jobs, which is surfaced via escalation to `reconciliation_required` after the 1 h backoff cap. Slots are recomputed from durable `relay_jobs` rows after a crash.
- The 60 s maintenance tick is bounded, guarded against overlap, and never advances execution — it cannot become a second execution engine.
- No new background loop in Phase 2 beyond the tick; the Phase 6 invoker question (BLOCKER-4) is separate (OD-16).

## 17. Backward compatibility and migration strategy

- Migration v25 is additive only (new tables + new columns with defaults); no destructive migration; `workflow_steps` untouched; existing definitions (schemaVersion 0) remain readable and executable as flat steps; existing step keys grandfathered (OD-2 in plan §23.2).
- Catalogue v1 pinned by existing definitions; interpreter version recorded per instance (OD-15) so old instances are never silently re-interpreted under new semantics. Catalogue v2 is seeded in migration v25 (Gate 2 capability fields); v3 arrives in Phase 6 (two new actions). Definitions pin their catalogue version; catalogue upgrades are explicit, validated operations that never silently alter a published version (contract matrix §2 — B1).
- Event ordering change (OD-12: `failed` before `compensation_completed`) is a **consumer-visible behaviour change** — it must be called out in release notes and in the Phase 7 migration guide; consumers must check `compensation_phase` after `failed`.
- Rollback of migration v25: new tables are empty on a fresh install; on upgrade, downgrade means the v25 tables are ignored by older code (they carry no data the old engine needs) — documented, not automatic; there is no down-migration that deletes workflow data.
- `workflow.recover` / `workflow.reconcile` / `workflow.resume_compensation` are additive RPCs; no existing method signature changes.

## 18. Testing and verification strategy

- **Gate 5 (mandatory Phase 2 exit test, plan §15):**
  - *A. Structural stress:* one definition exercising 12 nesting levels, 500 steps, a 1,000-iteration loop definition, 8 parallel branches, maximum definition size, nested condition/loop/parallel combinations — validation and serialization remain correct.
  - *B. Bounded execution stress:* nested containers, loop checkpoint recovery, parallel branch failure, lease expiry, resume, retry limits, 5,000-step instance cap, maximum nesting, partial results, side-effect idempotency — the engine stops at configured limits and preserves durable state. No billions of actual operations; the test proves the caps bite.
- **Gate 2 acceptance A1–A8** (distinct stable ids per loop iteration; crash-after-external-success → uncertain; `checkStep` resolves uncertain; worker dedupes by logical operation id; non-idempotent action refused in a loop; `failed_no_effect` adapter outcome permits retry with same id — CORRECTED in R7, was "failed adapter outcome"; stale fence → uncertain, never retried; unknown operation id stays uncertain).
- **Gate 3 acceptance A1–A7** (failFast discard rule; crash leaves completed branches intact; deterministic secret-safe aggregated output; failFast false retains all; uncertain branch suspends join under failFast false; branch limit enforced twice — validation + runtime; parent cancellation cancels branches atomically).
- **Gate 4 acceptance A1–A5** (conformance fixture passes; secret-shaped output blocked not persisted; `$secretRef` in loop item/branch condition refused at dispatch; no value leaks through errors; invalid paths never panic).
- **Conformance fixture (Gate 4 §2.4):** one shared operator-table fixture; `workflow::eval_condition` and `events::eval_condition` must pass it identically on the 9 shared operators (valid/invalid inputs, nulls, missing paths, type mismatches, string/numeric/boolean comparisons, empty values, boundary conditions).
- **Adversarial matrix (Gate 4 §3):** secret under misleading key, nested secrets, secret leakage through errors, expression path traversal, oversized expression, malicious imported definition with `$secretRef` in variables, simulation disclosure (specified now, executed in Phase 4).
- **Regression:** full existing suite against the verified pre-change baseline — `cargo test --release`, worker pytest, step14/step16/step17 verify scripts, clippy 0, `cargo fmt` clean, TypeScript checks clean. The Relay ack defect (#23) and nonce defect (#24) are **not** fixed in Phase 2; Gate 2's dedup contract mitigates them at the effect level only — tests must not claim the ack protocol is fixed.
- **Real-device testing:** Relay-mediated runs against lab targets only where available; never claim physical-device validation from mocks.

## 19. Dependencies on earlier phases

| Dependency | Status |
|---|---|
| Phase 1 (catalogue, validation, secret scan, `Engine::audit` boundary) | Done (229db2f), verified |
| Gate 1 design (container state, node rows, fencing, recovery, audit-in-tx, compensation) | Design complete through R5; **formally UNAPPROVED** — blockers in #28 |
| Gate 2 design | Complete, committed as `f15d1f9`, **not approved** — ready for review (CORRECTED: the "uncommitted" wording described inspection-time state; the owner committed the gate files during the programme) |
| Gate 3 design | Complete, committed as `f15d1f9`, **not approved** — ready for review (CORRECTED as above) |
| Gate 4 design | Complete, committed as `f15d1f9`, **not approved** — ready for review (CORRECTED as above) |
| OD-6 fix (`$secretRef` dispatch refusal) | Pre-Phase-2 code fix; needs separate authorization; blocks interpreter paths that could carry a reference |
| Migration v25 numbering | Revalidate at implementation start (v23 reserved for #9) |

## 20. Acceptance criteria

1. All Gate 5 tests (A + B) pass.
2. Gate 2 A1–A8, Gate 3 A1–A7, Gate 4 A1–A5 pass.
3. Conformance fixture passes identically for both evaluators.
4. No duplicate side effects after lease expiry / restart recovery (proven by A2 + bounded stress test).
5. All plan §6 limits enforced in Rust at validation and runtime.
6. `workflow.recover` tick works with no Admin logged in; tick never advances execution (proven by test: tick during a `running` instance changes nothing except classification of expired leases).
7. Compensation: failed-first ordering, limbo recovery, waiting-compensation refusal — all proven by test.
8. Full regression suite green against the pre-change baseline; clippy/fmt/typecheck clean.
9. Schema docs refreshed (methods, migrations, workflow reference); Gate 1–4 decisions traceable to code.
10. Version resolution: every execution entry point (manual, event-triggered, scheduled, internal/system-initiated) resolves to the exact published version; no draft executes; the execution record persists the exact definition/catalogue versions (contract matrix §3 — B2).
11. Stale `in_progress` adapter records have a complete recovery contract (contract matrix §5) proven by kill-tests at each Gate 2 crash point (M5).

## 21. Explicit exclusions and limitations

- No approvals persistence or approval UI (Phase 3); `wait_approval` parks only.
- No simulation, no publish gate (Phase 4).
- No editors (Phases 5–6); no schedule/webhook triggers (Phase 6); webhooks excluded from v1 (approved decision, plan §23.6 Option A).
- No new domain actions; `automation.render` stays unsupported; no rollback action; no arbitrary code/shell/Python/JS step.
- No subflows / parent instances (plan §23.2 OD-7).
- No `matches` regex operator if G4-OD-1 defers it; no `changed` operator if G4-OD-3 defers it.
- Exactly-once **external** execution is not claimed: at-least-once delivery with idempotent effect + reconciliation (Gate 2 §1.1).
- Relay ack defect (#23) and nonce-replay defect (#24) are not fixed here.
- Windows inherited-handle delivery contract is not complete until Gate 1 blocker #1 (#28) closes.

## 22. Open decisions requiring project-owner approval

Gate 1 ODs (from `gate-1-open-decisions.md`; OD-20/OD-21 **APPROVED**, the rest open):

| ID | Question | Recommendation in Gate 1 | Phase 2 impact |
|---|---|---|---|
| OD-1 | Parallel execution mode in v1 | Interleaved (Gate 3 confirms) | Blocking — sets the execution model |
| OD-2 | Loop failure policy | (Gate 1 §1) | Blocking — fail/continue/abort semantics per iteration |
| OD-3 | Per-action timeout vs step lease | Deferrable | Deferrable |
| OD-4 | Node storage: extend `workflow_steps` or new `workflow_exec_nodes` | A: new table | Blocking — schema of this phase |
| OD-5 | Resume timing: auto-resume at startup vs on next invocation | (Gate 1 §1) | Blocking — startup behaviour + actor attribution |
| OD-6 | `$secretRef` dispatch refusal | Fix before Phase 2 | **Blocking pre-Phase-2 fix** — separate authorization needed |
| OD-7 | Branch-decision snapshot: value hash vs full values | Deferrable | Deferrable |
| OD-8 | 2,000 log-entries-per-run cap | Deferrable | Deferrable |
| OD-9 | Instance lease duration and renewal | Deferrable (300 s unchanged) | Deferrable |
| OD-10 | `control.wait_approval` in Phase 2 or Phase 3 | Placeholder in Phase 2, real in Phase 3 | Blocking — scope boundary |
| OD-11 | Maintenance invocation model | A: 60 s Electron tick + `workflow.recover` | Blocking |
| OD-12 | Compensation ordering | A: failed-first | Blocking |
| OD-13 | Immutable instance-input table + payload caps | A: immutable tables, snapshot derived | Blocking |
| OD-14 | Fencing generation model | Owner token + `owner_generation` | Blocking |
| OD-15 | Interpreter version scheme | (Gate 1 §1) | Blocking |
| OD-16 | Phase 2 vs Phase 6 maintenance ownership | Tick (P2) vs invoker (P6) split | Blocking |
| OD-17 | Maintenance authorization (`workflow.recover`) | A: narrow permission + `system:maintenance` | Blocking |
| OD-18 | Maintenance IPC authentication mechanism | A: per-launch token over inherited fd/pipe (transport corrected R4) | Blocking (transport approved via OD-21; mechanism detail in #28) |
| OD-19 | Audit durability (audit in same tx) | A: audit inside state tx, fail-closed | Blocking |
| OD-20 | Waiting compensation prohibited | **APPROVED (owner, R5)** | Settled |
| OD-21 | Maintenance token transport (inherited fd/pipe) | **APPROVED (owner, R5)** | Settled — except the exact Windows handle-delivery mechanism, Gate 1 blocker #1 (#28) |

Gate 2–4 ODs (from the gate documents; recommendations recorded there, none approved yet):

| ID | Question | Recommendation | Blocking for Phase 2? |
|---|---|---|---|
| G2-OD-1 | `uncertain` vs `state-check`: two quarantines or one? | A: two, as specified | Yes |
| G2-OD-2 | Who applies a reconciliation verdict: recovery, or a separate operation? | A: separate operation | Yes |
| G2-OD-3 | Non-idempotent dispatch refusal: validation or dispatch? | A: validation for re-execution scopes | Yes |
| G2-OD-4 | Orphaned Relay job concurrency slot: release on `uncertain`, or hold? | B: hold until resolution (CORRECTED — was A) | **Yes — BLOCKING** (corrected; see contract matrix §8.4/§9) |
| G2-OD-5 | `workflow.reconcile` permission: `workflow:manage` or narrower? | A: `workflow:manage` | Yes |
| G3-OD-1 | failFast true + uncertain: parent waits, or fails without the branch? | A (revised): parent node fails without waiting; instance waits in `needs_intervention` before compensating | Yes |
| G3-OD-2 | Discarded output: excluded, or included with a marker? | A: entry kept, value excluded, marker set | Yes |
| G3-OD-3 | Should a `waiting` branch count against the advance guard? | A: no | No |
| G3-OD-4 | Nested parallel: one shared 8-branch budget, or 8 per node? | A: 8 per node | No |
| G4-OD-1 | `matches`: how is regex implemented without a regex crate? | A: defer `matches` to v1.1 | Yes (decides the operator set) |
| G4-OD-2 | Null semantics: specification or reference implementation? | A: fixture is authoritative for the 9 | No |
| G4-OD-3 | `changed`: what is the "stored previous value"? | Deferred to v1.1 | No (deferral is the decision) |
| G4-OD-4 | Event-payload scanning: values-inclusive before enqueue, or keys-only? | A: values-inclusive | Yes |

Nine of the thirteen Gate 2–4 decisions are classified Phase-2-blocking above (G2-OD-1/2/3/4/5, G3-OD-1/2, G4-OD-1/4 — CORRECTED from eight: G2-OD-4 is blocking, contract matrix §9); the owner confirms the classification when approving the gates. New blockers found during this programme are collected in `phase-2-to-final-open-decisions.md` for epic #29 — none are filed as separate issues.

## 23. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Phase 2 architecture (initial) | 2026-12-04 | `8542131` | First design: interpreter, containers, expressions, idempotency, reconciliation, recovery, maintenance tick. Incorporates Gate 1 (R5), Gate 2, Gate 3, Gate 4 and the cross-gate consistency report. Design only; not approved; not implemented. |
| Phase 2 architecture (consolidated correction) | 2026-12-04 | `e580460` | B1: catalogue v2 seeded in migration v25 (was misattributed to Phase 6); v3 in Phase 6 (§2/§7/§9/§10/§17 — R7 adds §10). B2: version-resolution contract referenced (§20 item 10; authoritative matrix §3). B4: verdict vocabulary unified on Gate 2's six verdicts + `evidence_source` (§5/§9). B5: compensation gate — failure with `uncertain`/`state-check` nodes sets phase `needs_intervention` (FR-2.9, §5, §14). M4: Relay slot HELD while `uncertain` (§16, §10 `workflow.releaseRelaySlot`); G2-OD-4 reversed to B and blocking. M5: stale `in_progress` recovery contract referenced (§5/§14/§18/§20 item 11). G2-OD-5/G3-OD-1 rows corrected. Gate 2–4 "uncommitted" wording corrected to `f15d1f9`. Design only; not approved. |
| Phase 2 architecture (R7 correction) | 2026-12-04 | `3a504c0` | FR-2.7 + §18 A1–A8 rewritten to the explicit outcome taxonomy (only `failed_no_effect` auto-retries). §5 shorthand `idempotent: true/false` → canonical `idempotencySupport`/`reconciliationSupport`. §9 v2 seed row: NB-1 conditional on the `relay.job.submit` declaration. §10 `workflow.catalog.get` row corrected (v2 seeded in Phase 2, v3 in Phase 6). Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Phase 2 architecture (R8 correction) | 2026-12-05 | `54239a9` | FR-2.7 correction marker tagged explicitly historical (the old wording survives only as a quoted correction note). R7 row: "committed as `240a3bd`" corrected to committed as `54239a9`. Design only; not approved; committed as `240a3bd`. |
