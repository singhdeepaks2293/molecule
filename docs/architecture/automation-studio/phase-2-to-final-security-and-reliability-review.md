# Phase 2–Final — Cross-Phase Security and Reliability Review

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. It evaluates the complete
> Phase 2–7 system as one product against the verified code baseline.
> **Verified vs proposed:** "CODE TODAY" = verified at `8542131`; "DESIGN" = specified in a gate/phase
> document, not built. Findings are classified Blocker / Major / Minor / Informational (see §13).

## 0. Scope and method

This review covers the complete Studio as designed in the Phase 2–7 architecture documents, Gates 1–4, and
the authoritative plan (§§1–23), evaluated against the verified code baseline at `8542131` (Phase 1 done,
schema v24, 416 RPC methods, `workflow_steps` as the execution-row table, three-transaction step execution,
`events::eval_condition` as the only evaluator, no `$secretRef` dispatch refusal, no simulation, no approvals
table for workflows, no schedules, no graph editor). Each area states the verified starting point, the
designed end state, and the residual finding.

## 1. Authentication and authorization

- **Verified starting point:** session-based auth; permissions `workflow:read/manage/signal`; Admin holds
  `workflow:manage`; the engine's `main.rs` performs no authentication and dispatch receives no caller
  identity (Gate 1 OD-17) — so any engine-side caller check must be built, not assumed.
- **Designed end state:** permissions `workflow:read/manage/signal` + NEW `workflow:recover` (Admin only,
  `system:maintenance` holds exactly this one permission for exactly one method), NEW `workflow:approve`
  (Approver role — P3-OD-1), invoker principal (P6-OD-1, dedicated token recommended). IPC handler and HTTP
  proxy deny privileged methods by name. Every RPC checks its permission in Rust; the renderer/SDK enforce nothing.
- **Findings:**
  - **F-1.1 (Major):** the engine has no caller identity today; the entire privileged-method boundary rests on
    the token + deny-list design (OD-17/OD-18/OD-21, P6-OD-1). If either deny-list is missed in implementation,
    a renderer/HTTP caller can reach `workflow.recover`/`workflow.tick`. Mitigation: deny-list tests per
    method (Phase 7 §12) + a code-review checklist item for every new privileged method.
  - **F-1.2 (Minor):** `workflow.definition.update`'s `expectedVersion` is optional for compatibility
    (Phase 5 §6) — old callers can still overwrite without a version check. The editor always sends it, but
    the engine cannot distinguish a careful old caller from a careless one. Recorded; a future hardening pass
    may make it required.

## 2. Permission boundaries

- Every phase document states which component may do what; the boundaries are: Rust decides everything;
  Electron main coordinates lifecycle; React displays; Python SDK calls. No boundary is defined by
  documentation alone — each has an enforcement mechanism (engine permission checks, IPC/proxy deny-lists,
  token scoping, catalogue-driven UI with engine re-validation).
- **Finding F-2.1 (Informational):** the two new actions (`cmdb.ci.list`, `itsm.incident.create`) reuse
  existing ITSM permissions (`itsm.cmdb:read`, `itsm.incident:write`) rather than getting workflow-scoped
  permissions. That is correct reuse, but it means a user with broad ITSM write access can create incidents
  via workflows exactly as they could directly — the workflow adds scheduling/repetition, not new authority.
  **Correction (M6, consolidated correction pass, 2026-12-04):** repetition is itself the risk at scale — the
  Phase 6 limit of 1,000 incident creations per workflow run is replaced by a per-instance cap of 10 and a
  per-schedule cap of 100/day, with dedup-aware counting and `INCIDENT_CAP_EXCEEDED` behaviour (P6-OD-5,
  contract matrix §8.6). The workflow no longer adds unbounded repetition.
  The loop/step caps are the only additional control; see P6-OD-5 on a per-action incident cap.

## 3. Separation of duties

- Rules (Phase 3 §12): starter ≠ approver; delegated executor ≠ approver; workflow cannot approve itself;
  approver cannot bypass the approval service; publishing is separate from approval; approval, execution,
  and verification are separate operations/actors.
- **Verified gap:** none of this exists in code today — there is no approval table, no SoD check, and
  `auto_approve_when_json` exists but stays inert (plan §23.6 §5). The design creates the whole mechanism
  in Phase 3 behind one chokepoint (`check_approval_sod`).
- **Finding F-3.1 (Major):** SoD correctness depends on *one function* being called by *every* decision path.
  A future path (e.g. a bulk-approve RPC, a migration that backfills decisions) that bypasses the chokepoint
  silently breaks SoD. Mitigation: the decision write is itself guarded (the `workflow_approval_decisions`
  insert happens only inside `decide_workflow_approval`); Phase 7 re-runs the full SoD matrix against the
  release build.

## 4. Approval and execution separation

- Approval (Phase 3) → execution (Phase 2 interpreter) → verification (`workflow.checkStep`, post-checks)
  are separate RPCs, separate permissions (`workflow:approve` vs `workflow:manage` vs `workflow:manage` +
  distinct actors), and separate audit rows. A workflow cannot approve itself because `system:workflow` is
  refused as a decider and approval requires a human session.
- **Finding F-4.1 (Minor):** the publisher of a definition (Admin, `workflow:manage`) may be the same person
  who simulated it. Publishing is an Admin act, not an approval, so this is not an SoD violation — but it
  means the simulation gate is the *only* independent check on publishing. The gate's strength is the
  content-hash binding; if the hash computation is wrong, the gate is void. Mitigation: a dedicated test
  that tampers with stored bytes after simulation and asserts publish refusal (Phase 4 §18).

## 5. Secret lifecycle

- **Verified starting point:** values-inclusive scan at definition save/dispatch (3 call sites) + fail-closed
  audit boundary (Phase 1); no dispatch-time `$secretRef` refusal; no output/snapshot/event scanning; no
  masking; scanner is not a complete guarantee against arbitrary secrets in innocent-looking text (plan §23.1).
- **Designed end state (Gate 4 + Phases 2/4):** `$secretRef` refused at dispatch (OD-6 fix); scanning at
  every persistence boundary (outputs, snapshots, aggregated parallel map as one JSON value, outbox payloads
  before enqueue, audit payloads, simulation results, approval context/reasons, diff previews); resolved
  values never persisted anywhere; `OUTPUT_REJECTED` fails the node without persisting anything; controlled
  rejection, never a panic.
- **Findings:**
  - **F-5.1 (Blocker, already tracked):** OD-6 — the dispatch-time refusal does not exist. Until the fix lands,
    any interpreter path built in Phase 2 could carry a reference to a handler. The fix is a pre-Phase-2
    prerequisite (DEP-10), not a Phase 2 stretch goal.
  - **F-5.2 (Major):** the secret scanner is a heuristic, and the design is honest about that — but no phase
    specifies *what happens when the scanner is bypassed by a novel secret shape*. The answer in the design is
    defence in depth (structured inputs, reference-only handling, safe errors, runtime invariants) — correct,
    but the residual risk must stay in the release notes (Phase 7 §15) and must not be described as "secrets
    cannot leak" without the qualification. Wording matters: the guarantee is "resolved secret values are never
    persisted by any designed path", not "no secret can ever appear".
  - **F-5.3 (Minor):** the 176 production `Engine::audit` callers that discard results with `let _ =` (Gate 4
    §0.3 item 5) are fixed only for workflow paths in Phase 2 (OD-19 moves 23 sites). Non-workflow callers
    keep discarding — a rejected audit row outside workflows still vanishes silently. Out of Studio scope, but
    recorded so the audit boundary is not over-claimed.

## 6. Sensitive-data propagation

- Data-flow rule (Gate 4 §1.2): secret references may only be resolved inside an authorized action execution
  boundary; resolved values never enter definitions, instance state, step outputs, simulation outputs, error
  messages, logs, diffs, outbox payloads, or audit payloads. Error messages carry field paths, never values.
  Branch/loop conditions cannot contain `$secretRef` (Gate 4 A3). Approval context and operator notes are
  capped (≤500 chars) and scanned.
- **Finding F-6.1 (Minor):** `error.*` namespace values in conditions are derived from step errors — if a
  step error ever carried a secret value, the condition evaluation could propagate it into a branch decision
  snapshot (OD-7: hash vs full values). Mitigation: branch-decision snapshots store hashes by default unless
  OD-7 decides full values with scanning; error values are scanned before they enter `error.*`.

## 7. Audit integrity

- Hash-chained audit (existing) + fail-closed boundary (Phase 1) + in-transaction rows (Phase 2, OD-19) +
  per-class fail-closed policy + `recovery_run_id` correlation + actor honesty (`system:maintenance` /
  `system:invoker` / human ids, never a borrowed identity).
- **Finding F-7.1 (Major):** OD-19 requires moving 23 post-commit audit sites inside transactions. Any site
  missed leaves a committed-but-unaudited transition. Mitigation: Phase 7's audit-of-the-audit (§5) greps for
  remaining post-commit workflow audit calls and traces sampled transitions to audit rows.

## 8. Idempotency and duplicate delivery

- **The honest guarantee (Gate 2 §1.1):** local state transitions are exactly-once (one tx per transition +
  `UNIQUE (instance_id, node_path)` + fencing); external effects are at-least-once delivery with idempotent
  effect (stable `logical_operation_id` + adapter dedup); uncertain outcomes go to reconciliation, never to
  blind retry. Exactly-once *external* execution is never claimed.
- **Verified starting point:** three-transaction step execution; idempotent `workflow.start` via
  `(definition_id, trigger_event_id)`; no adapter dedup in code; the real Relay worker never emits
  `acknowledged` (#23) and multi-target nonce replay is open (#24).
- **Findings:**
  - **F-8.1 (Major):** adapter dedup is a *contract on adapters*, not a property of the engine. An adapter
    that ignores `logicalOperationId` (the Relay worker today, until it is changed) cannot be made safe by
    engine-side retries. Gate 2's refusal rule (G2-OD-3) is the control: non-idempotent adapters are refused
    in retryable scopes. But the Relay worker is the *primary* adapter — if it cannot dedupe, `relay.job.submit`
    in a loop is refused, which removes a headline Studio capability. This is the sharpest Phase 2 risk and
    needs an explicit owner decision: either the Relay worker gains dedup (a Relay change, not a Studio change)
    or loop-scoped Relay jobs are refused in v1. Recorded as new blocker NB-1 in the open-decisions document.
    NB-1 (DECIDED — owner decision, 2026-12-05, option (b); R8): the v2 catalogue seed's declaration for `relay.job.submit` is a design
    requirement, not implemented capability — the worker does not dedupe by `logicalOperationId` today; under
    option (b) the seed declares `idempotencySupport: "none"` / `reconciliationSupport: "none"` and
    the engine refuses loop/retry/parallel-scoped Relay jobs (Gate 2 §2.2).
  - **F-8.2 (Minor):** schedule double-fire is prevented by deterministic trigger ids + idempotent start —
    but only if the schedule row's `next_fire_at` update and the instance creation are ordered correctly
    (instance first, then row update; a crash between them is repaired by the duplicate-start return). The
    ordering is specified in Phase 6 §11; a test must kill the engine between the two steps (H-5-adjacent).

## 9. Crash recovery and restart recovery

- Recovery algorithm (Gate 1 doc D + Phase 2 §5): classify/quarantine only, never advance; stale leases →
  `state-check`/`uncertain`; limbo detection for mid-compensation; `workflow.resume_compensation`; one
  `recovery_run_id` per pass; repeated passes emit nothing new.
- **Finding F-9.1 (Minor):** recovery runs on the maintenance tick (60 s) and at startup — but the startup
  path's resume timing (OD-5: auto-resume at startup vs on next invocation) is still open. If auto-resume is
  chosen, the startup path executes actions with no human actor — the audit-attribution problem Gate 1 OD-5
  names. If resume-on-invocation is chosen, a restarted instance waits for the invoker (Phase 6) or a manual
  `advance`. Either is defensible; the decision must be explicit before Phase 2 implementation (OD-5 is
  Phase-2-blocking).
- **Finding F-9.2 (Informational):** simulations have no resume machinery (lazy `SIMULATION_INTERRUPTED`
  marking, Phase 4 §14) — correct, because simulations are cheap to re-run; recorded so nobody builds
  simulation recovery later by accident.

## 10. Cancellation, timeouts, and parallel execution

- Cancellation (Gate 3 §5.3): parent cancellation cancels branches atomically; completed branch outputs
  retained; in-flight side effects not assumed cancelled → reconciliation. Timeouts: 300 s default action
  timeout, 300 s lease (OD-3/OD-9 deferrable); approval timeout rejects, never approves (Phase 3 §2 FR-3.5).
- Parallel (Gate 3): interleaved round-robin, never threads; 8 branches/node; keyed-map output; failFast
  default true; G3-OD-1 asymmetry (failFast true + uncertain → parent fails without waiting, branch
  reconciles independently) is specified and is the single most subtle semantic in the programme — it must
  be covered by a dedicated test (Gate 3 A5) *and* called out in user docs, because an operator will
  otherwise expect the parent to wait.
- **Finding F-10.1 (Minor):** the discard rule (G3-OD-2: entry kept, value excluded, marker set) means the
  aggregated map can contain entries whose `output` is absent — consumers must handle the marker, not just
  the value. The output schema (Gate 3 §4.1) must make the marker machine-readable, not a comment.

## 11. Reconciliation

- Automatic reconciliation where the adapter declares `reconciliationSupport` (query by logical operation id);
  manual resolution via `workflow.reconcile` / `workflow.checkStep` with operator attestation (note ≤500
  chars, secret-scanned, audited); verdicts are records, not statuses (Gate 2 §3.4); recovery never applies
  verdicts (G2-OD-2 A).
- **Finding F-11.1 (Minor):** operator attestation is a note, not evidence — an operator can mark a node
  `succeeded` with no proof. That is the designed tradeoff (some external systems cannot answer queries),
  but the audit row must record that the verdict was *operator-attested* (not adapter-confirmed) so a later
  reviewer can tell the difference. Gate 2 §4.2 specifies the note; the verdict record should also carry a
  `source` field (`adapter` vs `operator`) — recorded as new blocker NB-2 (small schema addition, owner to confirm).

## 12. SQLite transaction boundaries

- One transaction per state transition (node row + parent position + counters + snapshot + outbox event +
  audit row). Today: three transactions per step. The migration to one-tx is the core Phase 2 change and the
  highest-risk refactor in the programme — it touches `advance_instance`, the most complex function in the
  workflow engine.
- **Finding F-12.1 (Major):** the one-tx change cannot be verified by unit tests alone; it needs the Gate 2
  crash-point matrix executed as kill-tests (kill the engine at each crash point, restart, assert the
  classification). The Phase 2 test plan includes the matrix as designed tests, but the *kill* harness
  (actually SIGKILL-ing the engine mid-transaction) is not specified anywhere yet. Recorded as NB-3: the
  implementation plan must specify the kill-test harness before Phase 2 implementation starts.

## 13. Event delivery and outbox behaviour

- Outbox pattern (existing, verified): atomic emission with the state change; consumer `workflow` delivers
  triggers; Kafka mirrors outward only; retry/discard/replay RPCs exist (`outbox_dispatch/retry/discard/replay`).
- **Finding F-13.1 (Minor):** the OD-12 ordering change (`failed` before `compensation_completed`) is a
  consumer-visible break. The mitigation (new `compensation_phase` field + release-notes callout + consumer
  test) is specified; the residual risk is third-party consumers (if any) that the repo does not control.
  The release notes must name the change prominently, not bury it.

## 14. Resource limits

- All plan §6 limits enforced in Rust at validation *and* runtime re-check; Gate 5 proves the caps bite.
- **Finding F-14.1 (Minor):** the 2,000-log-entries-per-run cap (OD-8) and the branch-decision snapshot
  choice (OD-7) are deferrable — but "deferrable" here means "decide during Phase 2", and an undecided cap
  is an unenforced cap. The implementation plan must carry OD-7/OD-8 as Phase 2 tasks with defaults (hash
  snapshots; 2,000-entry cap enforced) if the owner does not decide otherwise.

## 15. Malformed and adversarial workflow definitions

- Covered by Gate 4's adversarial matrix (§3): misleading key names, nested secrets, error leakage, path
  traversal, oversized expressions, malicious imports with `$secretRef` in variables, simulation disclosure.
  Plus structural defences: 256 KiB / 500-step caps, depth 12, no regex crate, expression depth cap, no
  arbitrary code.
- **Finding F-15.1 (Informational):** the catalogue's `simulation` behaviour for a *malicious* action is to
  fail the simulation (`SIMULATION_UNSUPPORTED`) rather than stub it — correct, but an author probing the
  system will see simulation failures for actions that are simply un-stubbed, which is indistinguishable
  from a genuinely unsupported action. The error message must distinguish "no stub defined" from
  "action unsupported" so authors are not misled.

## 16. Migration rollback limitations and recovery

- Migrations are additive-only; downgrade = older code ignores new tables (documented, not automatic);
  no down-migration deletes workflow data; upgrade matrix tested in Phase 7.
- **Finding F-16.1 (Minor):** there is no tested rollback for a *partially applied* migration (crash
  mid-migration). SQLite DDL in a transaction mitigates this, but the migration runner's behaviour on a
  crash mid-`MIGRATION_V25_SQL` (multi-statement) is not specified in any phase doc. Recorded as NB-4:
  the implementation plan must state the runner's atomicity guarantee (or add one) before the first
  Studio migration ships.

## 17. Windows and POSIX differences

- POSIX fd 3 contract is specified (Gate 1 R5, 10-step lifecycle); the Windows handle-delivery mechanism is
  Gate 1 blocker #1 (#28) — the exact mechanism was deferred to implementation, which the closeout forbids.
- **Finding F-17.1 (Blocker, already tracked in #28):** DEP-00a. Nothing new to add — but this review
  confirms the blocker is load-bearing for Phase 2 (the tick cannot be implemented on Windows without it),
  not a documentation nicety.
- **Finding F-17.2 (Minor):** core dumps may capture the heap token (OD-21 residual risk, documented not
  guaranteed). Phase 7 must record the deployment guidance (disable/restrict core dumps for the engine) in
  the release notes, not just in Gate 1.

## 18. Findings register

| ID | Severity | Area | Finding | Owner / disposition |
|---|---|---|---|---|
| F-5.1 (= DEP-10) | Blocker | Secrets | OD-6 dispatch-time `$secretRef` refusal does not exist; pre-Phase-2 fix needed | Project owner (authorize fix) — already tracked, see open-decisions doc |
| F-17.1 (= DEP-00a) | Blocker | Windows | Exact Windows handle-delivery mechanism unspecified; Gate 1 blocker #1 | Issue #28 |
| #28-B2 (= DEP-00b) | Blocker (pre-tracked, #28) | Documentation integrity | R5 metadata inaccuracy in the five Gate 1 docs — the R5 header claims the revision was uncommitted/unpushed at an inspection HEAD that had already been committed | Issue #28 |
| F-8.1 (NB-1) | Major | Idempotency | Relay worker dedup unproven — `relay.job.submit` in retryable scopes may have to be refused in v1 unless the worker gains dedup | Project owner (new blocker NB-1, for epic #29) |
| F-1.1 | Major | Auth | No engine-side caller identity today; privileged boundary rests on token + deny-lists | Phase 2 implementation + Phase 7 deny-list tests |
| F-3.1 | Major | SoD | SoD depends on one chokepoint being called by every future decision path | Phase 3 implementation discipline + Phase 7 re-run |
| F-7.1 | Major | Audit | 23 audit sites must move inside transactions; any miss leaves a gap | Phase 2 implementation + Phase 7 audit-of-the-audit |
| F-12.1 (NB-3) | Major | Transactions | One-tx change needs a kill-test harness (SIGKILL mid-transaction), not yet specified | Project owner / implementation planning (new blocker NB-3, for epic #29) |
| F-5.2 | Major | Secrets | Scanner is heuristic; residual risk must stay qualified in release notes | Phase 7 honesty pass |
| F-4.1 | Minor | Publishing | Simulation gate's strength is the content hash; tamper test required | Phase 4 tests |
| F-5.3 | Minor | Audit | Non-workflow `let _ =` audit discards remain | Out of Studio scope; recorded |
| F-6.1 | Minor | Data flow | `error.*` could propagate a secret via branch snapshots | OD-7 default (hash snapshots) |
| F-9.1 | Minor | Recovery | OD-5 resume timing undecided (auto-resume vs on-invocation) | Project owner (Gate 1 OD-5) |
| F-10.1 | Minor | Parallel | Discard marker must be machine-readable in the output schema | Gate 3 implementation |
| F-11.1 (NB-2) | Minor | Reconciliation | Verdict record should carry `source` (`adapter` vs `operator`) | Project owner (new blocker NB-2, for epic #29) |
| F-13.1 | Minor | Events | OD-12 ordering change is a consumer-visible break | Release-notes callout (Phase 7) |
| F-14.1 | Minor | Limits | OD-7/OD-8 deferrable but need Phase 2 defaults | Phase 2 implementation tasks |
| F-15.1 | Informational | Simulation | "No stub" vs "unsupported" must be distinguishable in errors | Phase 4 implementation |
| F-16.1 (NB-4) | Minor | Migrations | Migration-runner crash atomicity unspecified | Project owner / implementation planning (new blocker NB-4, for epic #29) |
| F-17.2 | Minor | Windows/POSIX | Core-dump guidance must reach the release notes | Phase 7 |
| F-1.2 | Minor | Compat | `expectedVersion` optional for compatibility | Future hardening candidate |
| F-2.1 | Informational | Permissions | New actions reuse ITSM permissions; workflow adds repetition, not authority | Noted; P6-OD-5 — corrected (M6): per-instance cap 10 + per-schedule cap 100/day, dedup-aware counting, `INCIDENT_CAP_EXCEEDED` |
| F-9.2 | Informational | Simulation | No simulation resume machinery, by design | Noted |

## 19. Overall assessment

No finding in this review contradicts the architecture: the Rust-authoritative, local-first, fail-closed design
holds as one product, the Gate 1–4 contracts compose without contradiction (per the cross-gate consistency
report), and the phase order is sound. The material risks are concentrated in four places: (1) the two
already-tracked Gate 1 blockers (#28) and the OD-6 fix — all pre-Phase-2; (2) adapter dedup, which the engine
cannot supply on the adapters' behalf (NB-1); (3) the one-transaction refactor and its need for a kill-test
harness (NB-3); and (4) the audit/SoD chokepoints, which are single points of correctness that later code
must not bypass. None of these is a reason to redesign; all four are reasons to resolve the listed decisions
before implementation starts.

## 20. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Security and reliability review (initial) | 2026-12-04 | `8542131` | First consolidated review: 22 findings (2 pre-tracked blockers, 6 major incl. 2 new blockers NB-1/NB-3, 11 minor incl. NB-2/NB-4, 3 informational). Design only; not approved. |
| Security and reliability review (consolidated correction) | 2026-12-04 | `e580460` | Programme finding total corrected to 23 (this register holds 22 security/reliability findings; #28-B2 is the 23rd programme finding — documentation integrity, pre-tracked in #28 — added to §18 and cross-referenced from the readiness report §2). F-2.1 disposition updated to the M6 incident caps. Design only; not approved. |
| Security and reliability review (R7 correction) | 2026-12-04 | `3a504c0` | F-8.1 (NB-1): v2 seed declaration for `relay.job.submit` is a design requirement, not implemented capability; under option (b) the seed declares `idempotencySupport: "none"` / `reconciliationSupport: "none"` (R8 correction — the R7 row quoted the undecided `"per-attempt"` candidate value; the owner decided option (b) with `"none"`). Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Security and reliability review (R8 correction) | 2026-12-05 | `54239a9` | F-8.1 (NB-1): DECIDED option (b) — seed `"none"` / `"none"`; engine refuses loop/retry/parallel-scoped Relay jobs. Design only; not approved; committed as `240a3bd`. |
