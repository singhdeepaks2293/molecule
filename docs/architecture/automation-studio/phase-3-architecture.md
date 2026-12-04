# Phase 3 — Approvals + `human.task`

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. Phase 3 implementation
> requires Phase 2 accepted, Gate 1 formally approved, and a separate explicit implementation
> authorization from the project owner.
> **Verified vs proposed:** claims about current code were verified against `8542131`. Anything labelled
> **NEW / PROPOSED / DESIGN** does not exist in code today. **CODE TODAY** means verified in `rust/src/`
> at `8542131`.

## 0. Verified baseline (re-verified 2026-12-04)

| Fact | Evidence at `8542131` |
|---|---|
| No `workflow_approvals` table exists | grep of `rust/src/migrations.rs` — approval tables present are generic `approvals`, `itsm_change_approvals` + `itsm_change_approval_decisions`, `itsm_approvals` + `itsm_approval_decisions` |
| Generic `approvals` table: `id, title, description, requested_by, status, reason, decided_by, created_at, decided_at` — no step/instance/policy/delegation fields | `migrations.rs:114-124` |
| `itsm_change_approvals`: `change_id` FK, `policy_type`, `policy_json`, `state`, `current_step`, `deciders_json`, `delegations_json`, `expires_at`, `requested_by/at`, `decided_at/by`, `revoked_by/reason`, `pre_approved_template`, `template_id/version`, `revalidation_reason` + decisions table | `migrations.rs:467-500` |
| Existing workflow approval-adjacent behaviour: `itsm.change.requestApproval` action; delegation validated at `workflow.start` and re-validated at every delegated dispatch; `auto_approve_when_json` exists and stays inert (plan §23.6 §5) | `rust/src/workflow.rs` start/delegation paths; plan §23.6 |
| `control.wait_approval` does not exist in code; Phase 2 provides only a waiting placeholder that parks the instance | Phase 2 document §2 FR-2.6; Gate 1 OD-10 |
| `human.task` is a catalogue action (1 of 13) but unsupported in code — falls through to `failed_unsupported` like any unimplemented leaf | `workflow.rs:1769-` flat match; plan §1.2, §9.3 |
| Approval-adjacent permissions today: `workflow:manage` (Admin), `workflow:signal` (Admin/Operator); no approver permission, no `workflow:approve` | `migrations.rs:2274-2279` |
| Audit is hash-chained with a fail-closed `Engine::audit` boundary (Phase 1); Phase 2 moves workflow audit rows inside their transactions (OD-19) | `rust/src/engine.rs`, `secret_scan.rs`, Phase 2 §5 |
| `workflow.signal` / `workflow.checkStep` exist (`workflow:signal` / `workflow:manage`); signals are consumed by waiting steps | `handlers.rs:960,1049`; `workflow.rs:2956,3229` |

## 1. Purpose and scope

Give workflows a real approval step: durable approval requests, an approval queue, separation-of-duties
enforcement, timeout behaviour that can never grant authorization, approval-signal delivery into waiting
instances, and `human.task` as a thin waiting-record wrapper. Phase 3 turns the Phase 2 `wait_approval`
placeholder into a working control step without creating a second approval authority.

In scope: `workflow_approvals` persistence (OD-1 in plan §23.2 — dedicated table, because the existing
tables cannot safely model workflow-step approvals); `control.wait_approval` execution; the approval queue
UI; SoD rules; timeout rejection; `human.task`; approval RPCs; approval audit and events; delegation
interaction.

Out of scope: simulation of approvals beyond labelled simulated outcomes (Phase 4); publishing (Phase 4);
editor UI for configuring approvals (Phase 5 — the configuration surface; the engine contract is defined
here); schedule/webhook triggers (Phase 6); any change to ITSM change-approval policy semantics — ITSM
approvals are reused as a pattern, not modified.

## 2. Functional requirements

1. **FR-3.1** `control.wait_approval` step: when reached, the interpreter creates exactly one
   `workflow_approvals` row (idempotent per node execution — same `logical_operation_id` discipline as
   Phase 2; a retry after a crash does not create a duplicate approval request), parks the instance node
   in `waiting`, and stops advancing that branch until a decision arrives.
2. **FR-3.2** Approval request content: workflow name, definition id + version, instance id, node path,
   requesting user, requested action, target resource, impact, risk, relevant execution context (step
   inputs/outputs so far, secret-scanned), deadline (`expires_at`), approval history link. No secret
   values anywhere in the request (Gate 4 §1).
3. **FR-3.3** Decision API: approve or reject with a reason (≤500 chars, secret-scanned); decision is
   recorded through Rust only; the deciding actor, timestamp, and delegation chain (if any) are stored.
4. **FR-3.4** Approval delivers a signal to the waiting instance: approve → node resumes (`completed`
   with the decision as output); reject → node `failed` with error code `APPROVAL_REJECTED`, instance
   failure path + compensation (Phase 2 semantics).
5. **FR-3.5** Timeout: `expires_at` passing without a decision **rejects** the request and fails the
   workflow. Automatic approval on timeout is prohibited in v1 — no `onTimeout: approve` setting may
   exist in the editor, API, schema, or engine (plan §8.4). Only `reject` / `fail workflow` are permitted.
6. **FR-3.6** `human.task`: thin waiting-record wrapper — creates a human-task record (title, assignee,
   instructions, due date), parks the node in `waiting`, completes when the assignee marks it done via
   `workflow.signal` or a dedicated completion RPC; it is **not** an approval and confers no authorization.
   **Free-text protection (M1 — consolidated correction pass, 2026-12-04; contract matrix §8.1):**
   `instructions` ≤ 4,000 chars, `note` ≤ 500 chars; both are plain text only — never evaluated as an
   expression, template, or command, never substituted with `{{ }}` references, never dispatched as work;
   both are secret-scanned at write (`scan_json` / `validate_audit_content`) and refused (never redacted)
   if secret-shaped, with a safe error (code + field path only); human-task text is never an execution
   channel. Completion requires the assignee or a `workflow:manage` holder; create/complete/cancel are
   audited with field paths + hashes, never values.
7. **FR-3.7** Approval queue: list pending approvals with filters (requester, workflow, deadline,
   status); show full context + history; queue is read-only for non-approvers.
8. **FR-3.8** Approval state survives restart: rows are durable; a restart during a pending approval
   changes nothing; the maintenance tick never decides approvals; recovery never auto-approves.
9. **FR-3.9** Exactly one terminal decision per approval row; a second decision attempt is refused
   (`VALIDATION_FAILED`, `APPROVAL_ALREADY_DECIDED`); decisions are immutable once recorded.

## 3. Non-functional requirements

- **Durability:** approval row + node transition to `waiting` + outbox event + audit row in one transaction (Phase 2 OD-19 pattern).
- **Determinism:** timeout evaluation is a pure function of `expires_at` vs engine clock at processing time; no wall-clock nondeterminism leaks into the definition.
- **Boundedness:** approval context payload capped (reuse the 4,000-char output cap for displayed context; full context referenced by id, not duplicated); queue pagination (limit default 50, clamp 1–200, matching `workflow.listInstances`).
- **Offline/local-first:** approvals work with no network; no external identity provider.
- **No silent authorization:** a missing signal is never authorization; an expired approval is a rejection, loudly recorded.

## 4. Architecture and component responsibilities

| Component | Responsibility in Phase 3 |
|---|---|
| Rust engine | Approval persistence, SoD enforcement, timeout evaluation, signal delivery, `human.task` record, decision RPCs |
| `workflow_approvals` (NEW) | Durable approval rows + decisions (§9) |
| Electron main | No new responsibility; the maintenance tick must never touch approvals (classify/quarantine only) |
| React renderer | Approval queue page + approval detail + decision controls (engine decides; renderer displays) |
| Python SDK | Thin wrappers for approval list/decide (§8) |
| SQLite | Authoritative approval state; migration v26 (revalidate number) |

## 5. Rust engine responsibilities

- **Approval creation:** `create_workflow_approval` (internal, called by the interpreter at `wait_approval`): idempotent per `(instance_id, node_path, logical_operation_id)`; validates the requester, the requested action against the catalogue + NEVER list, and SoD preconditions (the requester is recorded so self-approval can be refused later).
- **Decision enforcement:** `decide_workflow_approval`: loads the row in a transaction; refuses if already decided, expired (expiry is evaluated first — an expired row can only be recorded as timeout-rejected, never approved), or the decider fails SoD; writes the decision row + updates the approval row + transitions the waiting node + emits the outbox event + audit row in the same transaction.
- **SoD engine (single chokepoint):** `check_approval_sod(requester, decider, delegation, instance)` — see §12. All decision paths (RPC, timeout worker, any future path) call it; there is no second SoD implementation.
- **Timeout processing:** `process_approval_timeouts` — called from the same lifecycle invoker that fires timers (Phase 6 invoker; until then, from explicit `workflow.processTimers`-style invocation — see §22 P3-OD-2). It marks expired pending approvals `timeout_rejected`, fails the waiting nodes, and emits events + audit rows. It never approves. It is idempotent (re-running it changes nothing).
- **Signal delivery:** approval decisions resume waiting nodes through the existing signal/step-completion path (`workflow_steps`/`workflow_exec_nodes` status `waiting` → `completed`/`failed`), reusing `signal_instance`/`checkStep` mechanics — no parallel resume mechanism.
- **`human.task`:** `create_human_task` record + `complete_human_task`; completion requires the assignee (or a `workflow:manage` holder) and is audited; a human task never grants approval authority and never satisfies a `wait_approval` node. `instructions` (≤ 4,000 chars) and `note` (≤ 500 chars) are validated as plain text at write, secret-scanned and refused if secret-shaped, and never evaluated or executed (M1; contract matrix §8.1).

## 6. Electron main-process responsibilities

- None new in Phase 3. Explicit non-responsibilities (to prevent drift): main never decides approvals, never evaluates timeouts, never writes approval rows, never delivers approval signals. The maintenance tick's scope is unchanged (classify/quarantine only, OD-16).
- If the Phase 6 lifecycle invoker lands later, timeout processing is invoked through it; main's role remains lifecycle coordination, Rust remains the authority (see Phase 6 §6).

## 7. React/TypeScript renderer responsibilities

- **Approval queue page (NEW):** table of pending/decided approvals (workflow name, instance, requester, requested action, target, impact/risk summary, deadline, status, history); detail drawer with full context, execution context (secret-free), deadline countdown, approve/reject controls with reason field.
- **Run view integration:** a waiting instance shows its pending approval (link to the queue entry) and its deadline; a timeout-rejected instance shows the rejection distinctly.
- **Human-task surface:** list + completion control for assigned human tasks (assignee view) — completion is a renderer-initiated RPC, engine-decided.
- Renderer enforces nothing: SoD, expiry, and duplicate-decision refusals all come from the engine as errors and are displayed verbatim. The renderer must not hide the approve button based on its own SoD guess — it may *display* guidance, but the engine's refusal is authoritative (displaying guidance that disagrees with the engine is a bug, not a feature).

## 8. Python SDK responsibilities

- Thin wrappers: `list_workflow_approvals(session_id, status?, ...)`, `get_workflow_approval(session_id, approval_id)`, `decide_workflow_approval(session_id, approval_id, decision, reason)`, `list_human_tasks`, `complete_human_task`. Same `_call` + session pattern as existing SDK methods.
- The SDK never decides SoD locally and never caches approval state as authority; it surfaces engine errors.

## 9. SQLite schema and persistence requirements

Migration **v26** (revalidate number at implementation start):

| Table / change | Purpose |
|---|---|
| `workflow_approvals` (NEW, plan §23.2 OD-1) | `id` (PK, `wf-appr-<uuid>`), `instance_id` (FK → `workflow_instances`), `definition_id`, `definition_version`, `node_path`, `step_key`, `logical_operation_id` (UNIQUE per node execution — duplicate creation refused), `workflow_name`, `requested_by`, `requested_action`, `target_resource`, `impact`, `risk`, `context_json` (secret-scanned, capped), `status` (`pending`/`approved`/`rejected`/`timeout_rejected`/`revoked`), `expires_at`, `created_at`, `decided_at`, `decided_by`, `decision_reason` (≤500 chars); index `(status, expires_at)`, `(instance_id, node_path)` |
| `workflow_approval_decisions` (NEW) | `id`, `approval_id` (FK), `decider`, `decision` (`approved`/`rejected`), `reason`, `delegated_from` (nullable), `decided_at`; one row per approval enforced by UNIQUE(`approval_id`) + status check in the same tx |
| `workflow_human_tasks` (NEW) | `id`, `instance_id`, `node_path`, `title`, `assignee`, `instructions` (TEXT, ≤ 4,000 chars, plain text only, secret-scanned at write, refused if secret-shaped), `status` (`pending`/`completed`/`cancelled`), `due_at`, `created_at`, `completed_at`, `completed_by`, `note` (TEXT, ≤ 500 chars, secret-scanned at write, refused if secret-shaped). Neither field is ever evaluated as an expression/template/command (M1). |
| `workflow_exec_nodes` | No schema change; waiting nodes reference approvals by `node_path` + `logical_operation_id` |
| Existing approval tables | **Untouched.** `approvals`, `itsm_change_approvals`, `itsm_approvals` are not modified and not reused for workflow approvals (OD-1 rationale: their subject models cannot safely represent workflow-step approvals). The ITSM *pattern* (policy/deciders/delegations shape) is reused as a design reference only. |

## 10. JSON-RPC API requirements

| Method (NEW unless noted) | Permission (PROPOSED) | Notes |
|---|---|---|
| `workflow.approval.list` | `workflow:read` (+ approver filter: non-approvers see only their own requests) | Pagination like `listInstances`; filters `status`, `requestedBy`, `definitionId` |
| `workflow.approval.get` | `workflow:read` | Full context + history |
| `workflow.approval.decide` | `workflow:approve` (NEW permission; Approver role — see §12) | `{approvalId, decision: approved\|rejected, reason?}`; SoD + expiry + already-decided enforced in-engine |
| `workflow.approval.revoke` | `workflow:manage` | Requester/Admin revokes a pending approval → node fails `APPROVAL_REJECTED` (revocation is not a decision) |
| `workflow.humanTask.list` / `.complete` | `workflow:read` / `workflow:signal` (complete) | Completion by assignee or `workflow:manage` |
| `workflow.processTimers` | `workflow:manage` (existing) | Also processes approval timeouts until the Phase 6 invoker exists (see §22 P3-OD-2) |

All new methods documented in `docs/schema/01-json-rpc-methods.md` with error codes (`APPROVAL_ALREADY_DECIDED`, `APPROVAL_EXPIRED`, `APPROVAL_SELF_APPROVAL_REFUSED`, `APPROVAL_DELEGATION_CONFLICT`, `APPROVAL_REJECTED`).

## 11. Event and outbox requirements

- New versioned events: `molecule.workflow.approval.requested`, `.approved`, `.rejected`, `.timeout_rejected`, `.revoked`, `molecule.workflow.human_task.created`, `.completed`. All emitted in the same tx as their state change (OD-19 pattern); payloads secret-scanned before enqueue (G4-OD-4).
- Approval events carry `approvalId`, `instanceId`, `nodePath`, `requestedBy`, `decidedBy` (when decided), `expiresAt` — never the full execution context (context is fetched by id via RPC).
- No approval event is emitted for a simulated approval (Phase 4 labels simulated outcomes separately).

## 12. Authorization, permissions and SoD requirements

- **New permission `workflow:approve`** (PROPOSED): granted to a new or existing Approver role — see §22 P3-OD-1. The Approver role must **not** gain `workflow:manage` or workflow publishing authority by default (plan §8.3).
- **SoD rules (all enforced in `check_approval_sod`, single chokepoint):**
  1. The workflow starter cannot approve their own request.
  2. The delegated execution identity cannot approve its own execution.
  3. A workflow cannot approve itself (no workflow step, signal, or automation may call `workflow.approval.decide` — the method requires a human session; `system:workflow` and `system:maintenance` are refused as deciders).
  4. An approver cannot bypass the approval service (no back-door RPC, no direct node transition).
  5. Admin-only publishing remains separate from approval (publishing is Phase 4, Admin-only, and is not an approval decision).
  6. Delegation: a delegated approver may decide only within the delegation's scope and expiry; a delegation from the requester to themselves is refused; the delegation chain is stored on the decision row.
- **Separation of approval, execution, verification:** the actor who approves is never the actor recorded as executing the approved step; verification (post-checks, `workflow.checkStep`) is a third actor/path.
- **Timeout:** no permission, role, or setting can convert a timeout into approval — there is no code path for it (verified by test: the timeout worker contains no approve call).

## 13. Audit requirements

- Every approval request, decision, revocation, timeout rejection, and human-task transition writes a hash-chained audit row in the same tx (OD-19 pattern), naming the human actor (never `system:workflow` as decider), the approval id, node path, and decision + reason.
- Audit payloads pass the fail-closed `Engine::audit` boundary; unsafe content is rejected, never redacted.
- Approval history shown in the queue is read from the audit chain + decisions table, not from renderer state.

## 14. Failure handling and recovery

- Crash between approval creation and node parking: the tx rolls back both — no orphan approval, no parked node without a request (atomicity from §3).
- Crash after decision tx commits: durable; recovery changes nothing; the waiting node resumes on the next `advance` (or the Phase 6 invoker).
- Crash during timeout processing: idempotent — re-running marks only still-pending expired rows.
- Restart with pending approvals: rows persist; deadlines are wall-clock; a restart does not extend a deadline and does not approve.
- Revocation of a pending approval fails the node deterministically (`APPROVAL_REJECTED` path) — revocation is never silent.
- If the approver's account is deleted/disabled while a request is pending, the request stays pending until decided by another eligible approver or timeout — it is never auto-approved or auto-rejected on account change (see §22 P3-OD-3).

## 15. Security boundaries and threat model

- **Forged approval:** the classic attack — a caller forging `workflow.approval.decide` with a stolen/weak session. Mitigations: session auth, `workflow:approve` permission, SoD chokepoint, audit. Tests attempt direct RPC bypass with (a) no session, (b) a `workflow:manage` Admin who is also the requester, (c) `system:workflow` identity — all must fail safely.
- **Self-approval via delegation:** requester delegates approval to themselves under another identity — refused by rule 6 (§12); delegation chains are validated at decision time, not just at creation.
- **Timeout bypass:** setting `expires_at` far in the future, or calling the timeout worker early — expiry is engine-evaluated; the worker only ever rejects.
- **Context leakage:** approval context must not carry secret values or unrestricted device command output (Gate 4 §1); context is capped and scanned at creation and again before any outbox enqueue.
- **Human-task free text as an execution channel (M1):** instructions/note are plain text; the engine never evaluates, substitutes, or dispatches them, and no step, signal, or automation may be triggered from their content. A crafted instruction (e.g. containing `{{steps.x.output}}`, a command string, or a secret) is stored as inert text if it passes validation, or refused if it is secret-shaped — it is never executed. Tests assert that human-task text cannot change execution (Phase 3 §18).
- **Renderer trust:** the queue UI is display; hiding/showing buttons is not a control.

## 16. Concurrency and performance considerations

- One terminal decision per approval enforced by UNIQUE + in-tx status check — concurrent decide calls serialize on the row; the loser gets `APPROVAL_ALREADY_DECIDED`.
- Timeout processing is idempotent and bounded (batch limit, like `processTimers`'s `limit` param).
- Queue queries are indexed (`status, expires_at`); no full-table scans on the hot path.
- Waiting nodes do not consume the advance guard (G3-OD-3, Phase 2) and do not hold Relay concurrency slots.

## 17. Backward compatibility and migration strategy

- Migration v26 additive only; Phase 2 instances with a `wait_approval` placeholder node parked in `waiting` before Phase 3 lands: on upgrade, those nodes gain an approval row only if the definition is re-dispatched — **pre-existing parked placeholder nodes are not retro-fitted with approvals** (they were never real approval requests; silently inventing one would be dishonest). Document this in the Phase 7 migration guide; operators resolve such nodes via `workflow.checkStep` as before.
- No existing RPC changes; `workflow.approval.*` are additive; `workflow:approve` is a new permission granted only to the Approver role (existing roles unchanged unless the owner approves — see §22 P3-OD-1).
- ITSM approval tables untouched; no data migration from them.

## 18. Testing and verification strategy

- Unit: SoD matrix (all six rules, including delegation chains and `system:workflow`/`system:maintenance` as decider); already-decided refusal; expiry-before-decision ordering; idempotent approval creation on retry after crash; context secret-scan rejection.
- Integration: full happy path (request → queue → approve → resume → complete); reject path (→ `APPROVAL_REJECTED` → compensation); timeout path (short `expires_at` → timeout_rejected → workflow fails; assert no approve code path exists); revoke path; restart with pending approval (state survives, deadline unchanged); concurrent double-decide (one wins, one gets `APPROVAL_ALREADY_DECIDED`); `human.task` create/complete/cancel; human task cannot satisfy a `wait_approval` node.
- Security tests (plan §17.3 subset): forged approval (no session / wrong role / requester-as-approver / delegation self-approval / workflow self-approval); approval timeout bypass; secret marker in approval context/reason.
- Human-task security tests (M1): oversized instructions/note refused; secret-shaped instructions/note refused with a safe error and nothing persisted; instructions containing `{{ }}` templates, step references, or command-like text are stored as inert text and never evaluated; completion by a non-assignee without `workflow:manage` refused; human-task text cannot satisfy a `wait_approval` node or trigger any execution.
- Regression: full suite vs pre-change baseline; clippy/fmt/typecheck clean.

## 19. Dependencies on earlier phases

| Dependency | Status |
|---|---|
| Phase 2 interpreter + `workflow_exec_nodes` + `uncertain`/reconciliation + fencing + audit-in-tx | Designed (this programme); must be implemented + accepted first |
| Gate 1 OD-10 (`wait_approval` scope) | Open — decided by this phase's design (placeholder in P2, real in P3) |
| Gate 1 OD-1 (dedicated `workflow_approvals` table, plan §23.2) | Open — decided by this design |
| Phase 2 maintenance tick | Must not touch approvals (OD-16 split) |
| Gate 4 secret rules for context/reasons | Designed; enforced here |

## 20. Acceptance criteria

1. Self-approval blocked (all six SoD rules proven by test).
2. Delegation conflicts blocked.
3. Timeout cannot approve (no approve path in the timeout worker; timeout test passes).
4. Decisions audited (hash-chained, in-tx, human actor named).
5. Approval state survives restart (integration test).
6. `human.task` works as a waiting record and cannot authorize.
7. Queue shows pending approvals with full context; decisions flow end-to-end.
8. Full regression green; docs refreshed.
9. Human-task text protection (M1): instructions/note limits, scanning, plain-text-only handling, and authorization are proven by test; human-task text cannot become an execution channel.

## 21. Explicit exclusions and limitations

- No simulated approvals in Phase 3 (labelled simulated outcomes arrive in Phase 4).
- No approval-policy editor (Phase 5 configures `wait_approval` steps; policy shapes beyond single-approver + delegation are v1.1 — see §22 P3-OD-4).
- No multi-step / sequential / parallel approval policies in v1 (ITSM change approvals have them; workflow approvals start with single-decider + delegation).
- No automatic approval, no silence-as-consent, no `onTimeout: approve` anywhere.
- No change to ITSM approval semantics.

## 22. Open decisions requiring project-owner approval

| ID | Question | Recommendation | Notes |
|---|---|---|---|
| P3-OD-1 | `workflow:approve` permission + Approver role: new role, or grant to an existing role? | New `workflow:approve` permission; grant to a dedicated Approver role (not Admin by default, not Operator) | Admins already hold `workflow:manage`; giving Admins `workflow:approve` by default would let an Admin approve their own started workflow unless SoD blocks it — SoD blocks it anyway, but least-privilege says a separate role. Owner decides. |
| P3-OD-2 | Approval timeout processing: piggyback on `workflow.processTimers` until Phase 6, or a dedicated `workflow.processApprovalTimeouts` RPC now? | Piggyback on `processTimers` (explicit, `workflow:manage`, already exists) until the Phase 6 invoker subsumes both | Avoids a new RPC that Phase 6 would delete. |
| P3-OD-3 | Approver account deleted/disabled while a request is pending: request stays pending, or is it escalated/reassigned? | Stays pending until another eligible approver decides or timeout rejects | Escalation/reassignment is a v1.1 feature, not v1. |
| P3-OD-4 | Approval policy shape in v1: single decider + delegation only, or multi-step policies (sequential/parallel, as ITSM has)? | Single decider + delegation only in v1 | Multi-step policies need their own design; the table shape (`decisions` table, `current_step`) is kept extensible so v1.1 can add steps without a rewrite. |
| P3-OD-5 | Human-task completion permission: assignee only, or assignee + `workflow:manage`? | Assignee or `workflow:manage` holder | `workflow:manage` override is needed when the assignee is unavailable; it is audited. |

## 23. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Phase 3 architecture (initial) | 2026-12-04 | `8542131` | First design: workflow approvals, SoD, timeout rejection, human.task. Incorporates plan §8/§23.2 OD-1, Gate 1 OD-10, Gate 2 reconciliation discipline, Gate 4 secret rules. Design only; not approved; not implemented. |
| Phase 3 architecture (consolidated correction) | 2026-12-04 | `e580460` | M1/B6: human-task free-text protection defined — `instructions` ≤ 4,000 chars, `note` ≤ 500 chars, plain text only, secret-scanned at write, never evaluated or executed (FR-3.6, §5, §9, §15, §18, §20 item 9). Authoritative policy: contract matrix §7/§8.1. Design only; not approved. |
