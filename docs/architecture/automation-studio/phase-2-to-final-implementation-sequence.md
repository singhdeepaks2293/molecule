# Phase 2–Final — Implementation Sequence

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. It sequences the work for
> a future, separately authorized implementation programme. Statuses are distinct and not interchangeable:
> **design complete** ≠ **design approved** ≠ **implementation authorized** ≠ **implementation complete** ≠
> **verification complete** ≠ **phase accepted**.

## 0. Status vocabulary (binding for the whole programme)

| Status | Meaning | Who grants it |
|---|---|---|
| Design complete | The phase's architecture document exists and covers all 22 items | The design coordinator (this programme) |
| Design approved | The project owner has reviewed and approved the design (per phase, or as a batch) | Project owner |
| Implementation authorized | The project owner has explicitly authorized implementation of that phase (separate from design approval) | Project owner |
| Implementation complete | The code, migrations, RPCs, and docs for the phase exist on a branch, per the design | The implementing coordinator (evidence: diff + tests) |
| Verification complete | The phase's acceptance tests + full regression pass at the implementation HEAD | The implementing coordinator (evidence: test outputs) |
| Phase accepted | The owner accepts the phase on the evidence; the next phase may start | Project owner |

A phase may not start implementation until the previous phase is **accepted** (plan §22.2), its own design is
**approved**, and its implementation is **authorized**. Design work for later phases may run ahead (as this
programme does) without satisfying any of those gates.

## 1. Pre-implementation gates (all must close before any Phase 2 implementation)

| # | Gate | Closes when | Tracked |
|---|---|---|---|
| G-0a | Gate 1 formal approval | #28 closed: exact Windows handle-delivery mechanism specified + R5 metadata corrected + final Gate 1 review + explicit owner approval | Issue #28 |
| G-0b | Gates 2–4 review | Gates 2–4 designs reviewed; G2-OD-1–5, G3-OD-1–4, G4-OD-1–4 decided (at least the 9 Phase-2-blocking ones — CORRECTED from 8: G2-OD-4 is blocking); approval recorded | Epic #29 (tasks to be added) |
| G-0c | Gate 1 OD-1–19 batch + OD-22 | Blocking ODs decided (OD-1, 2, 4, 5, 6, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 22); deferrable ODs (OD-3, 7, 8, 9) given Phase 2 defaults or decisions | Epic #29 |
| G-0d | OD-6 fix authorized + landed | Dispatch-time `$secretRef` refusal implemented as a separate, verified fix (not bundled silently into Phase 2) | Epic #29 (NB-tracked; see open-decisions doc) |
| G-0e | Complete architecture approved | This programme's 11 documents reviewed; the consolidated readiness report's blockers resolved or explicitly accepted by the owner | This programme |
| G-0f | Phase 2 implementation authorized | Explicit owner authorization for Phase 2 only (not Phases 3–7) | Owner decision |

## 2. Phase-by-phase sequence

### Phase 2 — Interpreter (first implementation phase)

- **Prerequisites:** G-0a–G-0f closed; migration number revalidated (v23 reserved for #9; v25 proposed).
- **Required earlier deliverables:** Phase 1 (done); Gate 1–4 designs (approved); OD-6 fix (landed).
- **Implementation boundaries:** Rust engine + Electron main tick + display-only renderer surfacing + SDK
  wrappers. No approvals table, no simulation, no editors, no schedules, no new actions.
- **Expected migrations:** v25 — `workflow_exec_nodes`, `workflow_instance_inputs`, `workflow_variables`,
  `workflow_reconciliation_verdicts`, `relay_jobs.logical_operation_id`, `workflow_instances` additions
  (`compensation_phase`, `interpreter_version`, `snapshot_hash`).
- **Expected API changes:** NEW `workflow.recover` (`workflow:recover`), `workflow.reconcile`
  (`workflow:manage`), `workflow.resume_compensation` (`workflow:manage`); `workflow.checkStep` gains
  uncertain resolution. No existing method signature changes.
- **Expected event changes:** NEW `molecule.workflow.node.uncertain`, `.node.reconciled`,
  `.compensation.started/.completed`, `.recovered`, `.step_compensated`; ordering change: `failed` before
  `compensation_completed`.
- **Tests required before acceptance:** Gate 5 A+B; Gate 2 A1–A8; Gate 3 A1–A7; Gate 4 A1–A5; conformance
  fixture (both evaluators); kill-test harness runs at each Gate 2 crash point (NB-3 — harness specified
  before implementation starts), incl. the stale `in_progress` recovery scenarios R-1–R-8 (contract matrix §5,
  M5); full regression vs baseline; clippy/fmt/typecheck clean.
- **Upgrade/compat:** additive migration; legacy definitions execute as flat steps; event-ordering change
  called out to consumers.
- **Exit criteria:** §20 of the Phase 2 document (all 11 items — CORRECTED from 9: B2 version-resolution and M5 recovery items added).
- **Can it be implemented independently?** No — it requires Gates 1–4 approved + OD-6 fix + #28 closed.
- **Before the next phase:** Phase 2 accepted by the owner on the evidence; Gate 5 evidence filed.

### Phase 3 — Approvals + `human.task`

- **Prerequisites:** Phase 2 accepted; P3-OD-1 (Approver role) + P3-OD-2 (timeout piggyback) decided.
- **Required earlier deliverables:** `workflow_exec_nodes` waiting states; `wait_approval` placeholder.
- **Implementation boundaries:** Rust approval persistence/SoD/timeout + queue UI + SDK wrappers. No
  simulation, no editors, no schedules.
- **Expected migrations:** v26 — `workflow_approvals`, `workflow_approval_decisions`, `workflow_human_tasks`.
- **Expected API changes:** NEW `workflow.approval.list/get/decide/revoke`, `workflow.humanTask.list/complete`;
  NEW permission `workflow:approve` (if P3-OD-1 so decides).
- **Expected event changes:** NEW `molecule.workflow.approval.requested/.approved/.rejected/.timeout_rejected/.revoked`,
  `molecule.workflow.human_task.created/.completed`.
- **Tests required before acceptance:** SoD matrix (all six rules + delegation chains + `system:*` deciders);
  approve/reject/timeout/revoke paths; restart survival; concurrent double-decide; human-task lifecycle;
  forged-approval security tests; full regression.
- **Upgrade/compat:** additive; pre-existing Phase 2 placeholder `waiting` nodes are NOT retro-fitted with
  approvals (documented).
- **Exit criteria:** §20 of the Phase 3 document (all 9 items — CORRECTED from 8: M1 human-task protection item added).
- **Can it be implemented independently?** No — needs Phase 2's waiting-node machinery.
- **Before the next phase:** Phase 3 accepted; SoD matrix evidence filed.

### Phase 4 — Simulation + publish gate

- **Prerequisites:** Phases 2–3 accepted; P4-OD-2 (pre-existing enabled definitions keep running) confirmed.
- **Required earlier deliverables:** shared interpreter + runtime injection point (Phase 2); approval
  node shape (Phase 3 — simulation resolves approvals from run parameters, never from the approvals table).
- **Implementation boundaries:** Rust stub runtime + simulation persistence + publish validation + simulation
  UI + publish controls. No editor changes beyond wiring buttons; no new execution semantics.
- **Expected migrations:** v27 — `workflow_simulations`; `workflow_definitions.published_version`.
- **Expected API changes:** NEW `workflow.simulate`, `workflow.simulation.get/list`,
  `workflow.definition.publish`; `workflow.definition.enable` gains the published-version rule;
  `workflow.definition.get` gains `publishedVersion` + `publishEligible`.
- **Expected event changes:** NEW `molecule.workflow.definition.published` (first real emission); simulations
  emit no real outbox events.
- **Tests required before acceptance:** isolation tests for all 13 actions + adversarial definitions;
  sharing/divergence tests; publish-gate tests (incl. tampered-bytes refusal); disclosure tests (Gate 4 §3.7);
  boundedness tests; full regression.
- **Upgrade/compat:** additive; existing definitions get `published_version = NULL` (unpublished) but keep
  running; re-enable is gated.
- **Exit criteria:** §20 of the Phase 4 document (all 6 items).
- **Can it be implemented independently?** No — needs the Phase 2 interpreter to share.
- **Before the next phase:** Phase 4 accepted; isolation evidence filed.

### Phase 5 — Structured editor + import/export

- **Prerequisites:** Phases 2–4 accepted; P5-OD-1 (import RPC shape) decided.
- **Required earlier deliverables:** catalogue (v1), publish eligibility (Phase 4), validation + `keyRenames`
  (Phase 1).
- **Implementation boundaries:** renderer editor + Rust `expectedVersion` + import validation. No engine
  execution changes; no new tables.
- **Expected migrations:** none.
- **Expected API changes:** `workflow.definition.update` gains optional `expectedVersion`; NEW
  `workflow.definition.import` (or create-flag per P5-OD-1), `workflow.definition.export` (convenience).
- **Expected event changes:** none (import emits the existing definition-created event with `imported: true`).
- **Tests required before acceptance:** authoring loop end-to-end; palette-from-catalogue test; import/export
  round-trip; two-editor stale refusal; legacy open + upgrade; forged-save refusal; full regression;
  renderer build passes.
- **Upgrade/compat:** no migration; legacy definitions open read-only with explicit upgrade.
- **Exit criteria:** §20 of the Phase 5 document (all 7 items — CORRECTED from 6: M2 catalogue-pinning item added).
- **Can it be implemented independently?** Partly — the editor UI could be built against a stub, but it
  cannot be *accepted* without the Phase 2–4 engine behind it.
- **Before the next phase:** Phase 5 accepted; editor guide drafted (plan §20 item 8).

### Phase 6 — Graph editor + schedules + invoker + two new actions

- **Prerequisites:** Phases 2–5 accepted; P6-OD-1 (invoker authorization) + P6-OD-2 (tick interval) +
  P6-OD-3 (missed-firing policy) decided; `@xyflow/react` dependency audit done.
- **Required earlier deliverables:** editing-session store + `expectedVersion` (Phase 5); publish gate
  (Phase 4 — schedules pin published versions); maintenance-tick split (Phase 2, OD-16).
- **Implementation boundaries:** renderer graph editor + Rust schedules + invoker RPC + two new actions +
  catalogue v3. **No webhooks** (excluded from v1).
- **Expected migrations:** v28 — `workflow_schedules`; catalogue v3 seed rows.
- **Expected API changes:** NEW `workflow.schedule.list/create/update/delete`, `workflow.tick` (name per
  P6-OD-1); `workflow.catalog.get` returns v3 (+ v1/v2 history). No `workflow.webhook.*` methods.
- **Expected event changes:** NEW `molecule.workflow.schedule.created/.updated/.deleted/.fired`,
  `molecule.workflow.tick.completed` (summary only).
- **Tests required before acceptance:** graph/tree sync property tests; derived-edges assertion; layout
  determinism; graph-failure fallback; schedule lifecycle + restart + catch-up + double-fire idempotency;
  invoker sub-step isolation + in-flight guard + negative tests (never approves/publishes/reconciles);
  new-action permission + dedup tests (incl. the NB-1 Relay-dedup decision); incident-cap tests
  (per-instance 10, per-schedule 100/day, dedup-aware counting, `INCIDENT_CAP_EXCEEDED`, audit — M6);
  dependency audit; full regression.
- **Upgrade/compat:** additive; catalogue v1/v2 definitions unaffected (v3 opt-in); `workflow.processTimers`
  remains available.
- **Exit criteria:** §20 of the Phase 6 document (all 9 items — CORRECTED from 8: M6 incident-cap item added).
- **Can it be implemented independently?** No — needs Phases 4–5 and the Phase 2 tick split.
- **Before the next phase:** Phase 6 accepted; graph editor guide + trigger reference drafted.

### Phase 7 — Hardening + release

- **Prerequisites:** Phases 2–6 accepted; P7-OD-1 (release scope) + P7-OD-3 (real-device scope) decided.
- **Required earlier deliverables:** everything; all 15 plan §20 docs drafted across phases.
- **Implementation boundaries:** hardening fixes only (each minimal, reviewed, regression-tested); no new
  features; no new RPCs/tables/permissions unless a security finding forces one (then owner-approved as a
  scope change).
- **Expected migrations:** none, unless a hardening fix forces one (then v29, additive, revalidated).
- **Expected API changes:** none (final API review: handler table vs schema docs, no undocumented methods).
- **Expected event changes:** none (final event-contract audit).
- **Tests required before acceptance:** full regression at release HEAD; Gate re-runs (Gate 5 A+B, G2 A1–A8,
  G3 A1–A7, G4 A1–A5); recovery kill-tests; permission audit; SoD re-run; hash-chain verification;
  migration matrix v22→v28; UI verification against the built app; real-device runs where available.
- **Upgrade/compat:** migration guide consolidating all per-phase notes.
- **Exit criteria:** §20 of the Phase 7 document (all 10 items — CORRECTED from 8: exit-criteria evidence item 9 and no-smuggled-feature item 10 added) + owner release approval.
- **Can it be implemented independently?** No — it verifies everything before it.
- **After this phase:** release cut from a clean tree at a verified HEAD, push only with explicit owner approval.

## 3. What the GitHub backlog will look like (later, separately authorized step)

After the complete architecture is reviewed and explicitly approved by the owner, the implementation backlog
will be created as GitHub issues — dependency-aware, one issue per implementable unit, each naming its phase,
its prerequisites (by dependency ID from the register), its migration, its RPC/event changes, and its
acceptance tests. That creation is **not** this task and is **not** authorized here. No issues were created
during this programme.

## 4. Timeline note

No dates are committed in this document. The sequence is an ordering, not a schedule: each phase starts only
when the previous phase is accepted and its own implementation is authorized. Any date estimate given later
must be derived from the actual per-phase issue breakdown, not from this document.

## 5. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Implementation sequence (initial) | 2026-12-04 | `8542131` | First sequence: pre-implementation gates G-0a–G-0f, per-phase prerequisites/boundaries/migrations/APIs/events/tests/exit criteria, status vocabulary. Design only; not approved. |
| Implementation sequence (consolidated correction) | 2026-12-04 | `e580460` | G-0b blocking count 8 → 9. Phase 2 tests add stale `in_progress` R-1–R-8 kill-tests (M5). Phase 6 catalogue v2 → v3; tests add incident-cap tests (M6). R7: the two Phase 6-block lines the correction missed (`workflow.catalog.get` returns v3, v3 opt-in) are corrected here. Exit-criteria counts corrected: Phase 2 9 → 11, Phase 3 8 → 9, Phase 5 6 → 7, Phase 6 8 → 9, Phase 7 8 → 10. Design only; not approved. |
| Implementation sequence (R7 correction) | 2026-12-04 | `3a504c0` | G-0c blocking list adds OD-22. The two Phase 6-block catalogue lines (`workflow.catalog.get` returns v3, v3 opt-in) are corrected to v3 — realizing the R7 correction the consolidated-correction row anticipated. Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Implementation sequence (R8 correction) | 2026-12-05 | `54239a9` | NB-1 decided (option (b)) — recorded in the NB-1 row and Gate 2 §2.2; G-0c unchanged (NB-1 was never a G-0c item). Design only; not approved; committed as `240a3bd`. |
