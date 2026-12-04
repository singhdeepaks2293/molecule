# Phase 2–Final — Cross-Phase Dependency Register

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. It records dependencies
> between the Phase 2–7 designs so the implementation backlog can be ordered without redesigning the system.
> **Verified vs proposed:** "CODE TODAY" = verified at `8542131`; "DESIGN" = specified in a gate/phase
> document, not built. Gate 1 is formally **UNAPPROVED** (blockers tracked in issue #28 — see DEP-00).

## 0. How to read this register

The register holds **32 dependency rows** (DEP-00, DEP-00a, DEP-00b, DEP-01–DEP-04, DEP-10–DEP-16, DEP-20–DEP-30, DEP-40–DEP-45). The IDs span DEP-00–DEP-45, but DEP-05–09, DEP-17–19 and DEP-31–39 are never used — CORRECTED in R7: the "46 dependencies" figure stated elsewhere was the ID range, not a row count.

Each dependency has: ID, source phase, dependent phase, description, why it is required, hard/optional,
required design decision, required implementation prerequisite, acceptance condition, current status,
consequence if unresolved. Statuses: `designed` (this programme), `designed-unapproved` (gate doc exists,
no owner approval), `blocked` (a #28/decision blocks it), `open-decision` (owner must decide), `verified-code`
(already in the repo at `8542131`).

## 1. The register

### 1.1 Gate 1 and its blockers (recorded here so they cannot be forgotten)

| ID | Source → Dependent | Description | Why required | Hard? | Required design decision | Implementation prerequisite | Acceptance condition | Status | Consequence if unresolved |
|---|---|---|---|---|---|---|---|---|---|
| DEP-00 | Gate 1 → Phase 2 | Gate 1 formal approval | Phase 2 implements Gate 1's contracts (node rows, fencing, recovery, audit-in-tx, compensation); building on an unapproved contract risks rework | Hard | Owner approval of Gate 1 after #28 closes | #28 closed (both blockers resolved + final Gate 1 review + explicit approval) | #28 closed; Gate 1 approval recorded | **Blocked (#28)** | Phase 2 implementation must not start; design work for later phases may continue |
| DEP-00a | Gate 1 blocker 1 → Phase 2 | Exact Windows handle-delivery mechanism for the maintenance token | The token transport is approved in principle (OD-21) but the exact Windows process-creation/handle-delivery contract was deferred to implementation in R5 | Hard | Exact Windows mechanism specified in the architecture (no deferral of essential design decisions) | #28 blocker 1 resolved | Windows contract specified + reviewed | **Blocked (#28)** | Windows builds cannot implement the tick securely; POSIX-only tick would be a platform gap |
| DEP-00b | Gate 1 blocker 2 → Phase 2 | R5 metadata integrity: the five Gate 1 docs must accurately represent commit `8542131`, history, branch, working-tree state | Design docs that misdescribe their own commit state cannot be trusted as contracts | Hard | Corrected R5 metadata distinguishing R3/R4/R5 historical commits from current HEAD/state | #28 blocker 2 resolved | All five docs accurate against `git log`/`git status` evidence | **Blocked (#28)** | Gate 1 approval cannot be granted on inaccurate documents |
| DEP-01 | Gate 2 → Phase 2 | Idempotency + reconciliation contract (logical operation id, adapter dedup, `uncertain`, `workflow.reconcile`) | The interpreter cannot safely retry or recover external side effects without it | Hard | G2-OD-1–5 (9 of 13 Gate 2–4 ODs are Phase-2-blocking — see the open-decisions document; CORRECTED from 8: G2-OD-4 is blocking) | Gate 2 design reviewed + approved | Gate 2 A1–A8 pass | Designed-unapproved | Blind retries → duplicate network changes; uncertain outcomes mishandled |
| DEP-02 | Gate 3 → Phase 2 | Parallel execution contract (interleaved model, branch identity, join semantics, keyed-map output) | The interpreter cannot execute `control.parallel` without branch/join/output semantics | Hard | G3-OD-1–4 | Gate 3 design reviewed + approved | Gate 3 A1–A7 pass | Designed-unapproved | Branch results lost, joins wrong, `failFast` ambiguous |
| DEP-03 | Gate 4 → Phase 2 | Secrets + expression conformance (persistence boundaries, `$secretRef` refusal, 18 operators, shared fixture) | The interpreter evaluates expressions and persists outputs; without this it can leak secrets and disagree with `events::eval_condition` | Hard | G4-OD-1–4 | Gate 4 design reviewed + approved | Gate 4 A1–A5 pass; fixture passes identically | Designed-unapproved | Secret leakage into state/audit/events; condition semantics diverge between triggers and workflows |
| DEP-04 | Gate 5 → Phase 2 (exit) | Pathological-definition testing (structural + bounded execution stress) | The only proof the interpreter respects its caps and recovers correctly | Hard | None (test design in plan §15) | Interpreter implemented | Gate 5 A+B pass | Designed | Phase 2 cannot be declared complete |

### 1.2 Phase 2 internal dependencies

| ID | Source → Dependent | Description | Why required | Hard? | Required design decision | Implementation prerequisite | Acceptance condition | Status | Consequence if unresolved |
|---|---|---|---|---|---|---|---|---|---|
| DEP-10 | OD-6 fix → Phase 2 interpreter | Dispatch-time `$secretRef` refusal (the refusal does not exist in code) | Without it a reference can reach an action handler verbatim | Hard | OD-6 (fix before Phase 2) | Separate authorization for the fix; fix landed + verified | A definition carrying `$secretRef` is refused at dispatch in a test | Open-decision (fix unauthorized) | Secret-reference smuggling into execution |
| DEP-11 | Phase 1 → Phase 2 | Catalogue v1, validation, secret scan, `Engine::audit` boundary | The interpreter validates against the catalogue and relies on the audit boundary | Hard | None (done) | Commit `229db2f` (done) | Verified-code | Verified-code | — |
| DEP-12 | Migration v25 → Phase 2 | `workflow_exec_nodes`, immutable input/variable tables, verdict table, `relay_jobs.logical_operation_id`, catalogue v2 seed (Gate 2 `idempotencySupport`/`reconciliationSupport` capability fields). NB-1 DECIDED (R8 — owner decision, 2026-12-05, option (b)): the `relay.job.submit` seed declaration is a design requirement, not implemented capability; the seed declares `idempotencySupport: "none"` / `reconciliationSupport: "none"` (Gate 2 §2.2). | The interpreter persists to these tables | Hard | OD-4 (new table), OD-13 (immutable tables), OD-14 (fencing) | Migration number revalidated (v23 reserved for #9) | Migration applies cleanly; upgrade test passes | Designed | No durable node state; no resume |
| DEP-13 | OD-19 → Phase 2 | Audit rows inside the state transaction (23 audit sites moved) | Without it a transition can commit without an audit row | Hard | OD-19 (audit in-tx, fail-closed) | Transactional audit entry point in the engine | Audit-chain verification over a run with failures | Designed-unapproved | Committed-but-unaudited transitions |
| DEP-14 | OD-17/OD-18/OD-21 → Phase 2 | `workflow.recover` + per-launch token + inherited-pipe transport | The maintenance tick needs authenticated, least-privilege access with no Admin logged in | Hard | OD-17 (narrow permission), OD-18 (token mechanism), OD-21 (transport, approved) | #28 blocker 1 (Windows contract) | Tick works with no Admin logged in; renderer/HTTP forgery refused | Designed-unapproved; blocked in part by DEP-00a | Stale leases never classified; or the tick becomes a forgery vector |
| DEP-15 | OD-12/OD-20 → Phase 2 | Failed-first compensation + waiting-compensation prohibition | Defines post-failure behaviour and the terminal-state contract | Hard | OD-12 (failed-first), OD-20 (approved) | None beyond design approval | Compensation tests pass; `failed` precedes `compensation_completed` | Designed (OD-20 approved) | Compensation races the failure event; waiting compensation strands instances |
| DEP-16 | OD-15 → Phase 2 | Interpreter version recorded per instance | Old instances must never be silently re-interpreted under new semantics | Hard | OD-15 | Version field on `workflow_instances` | An instance started under v1 resumes under v1 semantics | Designed-unapproved | Silent semantic change mid-flight |

### 1.3 Cross-phase dependencies

| ID | Source → Dependent | Description | Why required | Hard? | Required design decision | Implementation prerequisite | Acceptance condition | Status | Consequence if unresolved |
|---|---|---|---|---|---|---|---|---|---|
| DEP-20 | Phase 2 → Phase 3 | `workflow_exec_nodes` waiting states + `wait_approval` placeholder + reconciliation discipline | Approvals park nodes in `waiting` and resume them; Phase 3 reuses the node row and the verdict discipline | Hard | OD-10 (placeholder in P2, real in P3) | Phase 2 accepted | A `wait_approval` node parks and resumes via a real approval | Designed | Approvals built on a placeholder that cannot park/resume |
| DEP-21 | Phase 2 → Phase 4 | Shared interpreter + runtime injection point + limits + secret rules | Simulation must run the *same* interpreter with a stub runtime; a forked interpreter diverges | Hard | Runtime-trait shape (Phase 2 design decision carried into Phase 4, not redesigned) | Phase 2 accepted | Simulation/real divergence tests pass (same decisions, stub outputs) | Designed | Two interpreters that drift apart |
| DEP-22 | Phase 3 → Phase 4 | Simulated approval outcomes are labels, not real decisions | Simulation must not create real approval rows or emit real approval events | Hard | None (Phase 4 FR-4.3) | Phase 3 accepted (or Phase 4 stubs the approval node without Phase 3 — see §3 hidden dependency H-2) | Simulation of a `wait_approval` step creates zero approval rows | Designed | Fake approvals in the real queue |
| DEP-23 | Phase 4 → Phase 5 | Publish eligibility + simulation results displayed in the editor | The editor shows whether the current version can be published | Hard | P4-OD-5 (live computation) | Phase 4 accepted | Editor shows correct eligibility for edited/unedited versions | Designed | Authors publish blind |
| DEP-24 | Phase 4 → Phase 6 | Schedules pin published versions only | A schedule must never auto-run an unpublished draft | Hard | Phase 4 enable/publish gate | Phase 4 accepted | Schedule creation on an unpublished version refused | Designed | Drafts auto-running on a schedule |
| DEP-25 | Phase 2 (OD-16) → Phase 6 | Maintenance tick (classify-only) vs execution invoker (advances) split | One merged loop would let classification gain execution authority or vice versa | Hard | OD-16; P6-OD-1 (separate invoker token) | Phase 2 tick implemented | Two separate timers/RPCs/actors exist; deleting the invoker loses only automatic execution | Designed | A single background loop becomes a second engine |
| DEP-25a | Phase 6 (M3) → Gate 1 maintenance token | Invoker-token transport is separate from the maintenance token (dedicated per-launch 32-byte token; POSIX fd 4 pipe, separate from the maintenance token's fd 3; Windows separate anonymous pipe with explicit inherit list) | Reusing the maintenance token or its trust assumptions would conflate two authorities | Hard | P6-OD-1; contract matrix §8.3 | Invoker token specified (POSIX + Windows contracts); Windows startup-parameter spelling FIXED in R7 as the second bootstrap stdin line `INVOKER-HANDLE:<value>` (contract matrix §8.3a), shared with #28-B1's first line `HANDLE:<value>`; remaining prerequisite is proof Electron main's spawn path supports an explicit Windows handle-inherit list (native addon or Rust helper binary) | Token is per-launch, close-after-read, never in env/CLI/logs/RPC responses; negative tests prove the renderer and ordinary HTTP callers cannot obtain it | Designed | Renderer or HTTP caller obtains the invoker token |
| DEP-26 | Phase 5 → Phase 6 | Editing-session store + `expectedVersion` + tree validation path | The graph editor extends the structured editor's store; it must not invent a second save path | Hard | None (Phase 5 design) | Phase 5 accepted | Graph mutations produce identical canonical JSON to tree mutations | Designed | Two editors that drift apart |
| DEP-27 | Phase 6 → Phase 7 | `@xyflow/react` dependency evidence (licence/bundle/advisories) | Release notes must record the only new dependency accurately | Hard | None | Phase 6 dependency audit | Evidence in the release notes | Designed | Unrecorded dependency risk at release |
| DEP-28 | Phases 2–6 → Phase 7 | Gate acceptance tests re-run against the release build (Gate 5 A+B, G2 A1–A8, G3 A1–A7, G4 A1–A5) | A phase's tests passing at its phase does not prove they pass after later phases changed shared code | Hard | None | Phases 2–6 accepted | All gate tests green at release HEAD | Designed | Silent regression in shared interpreter code |
| DEP-29 | Phase 1 → Phase 6 | Catalogue v1 rows retained; v2 (Phase 2) and v3 (Phase 6) are opt-in per definition | Existing definitions pin v1/v2 and must be unaffected by v3 | Hard | Plan §3.3 (explicit upgrades, no silent substitution); contract matrix §2 | Phase 1 catalogue | A v1-pinned definition executes identically after the v2/v3 seeds | Verified-code (v1) + designed (v2, v3) | Silent action substitution |
| DEP-30 | Issues #23/#24 → Phase 2/6 | Relay ack defect (#23) + nonce-replay (#24) bound Gate 2 dedup and the incident-create dedup proof | Gate 2 mitigates at the effect level; it does not fix the ack protocol — tests must not claim otherwise | Hard | None (separate issues) | None (acknowledged) | Tests assert dedup behaviour, never ack-protocol repair | Open (issues #23/#24 open) | False claim that the Relay protocol is fixed |

### 1.4 Shared-infrastructure dependencies (all phases)

| ID | Source → Dependent | Description | Why required | Hard? | Required design decision | Implementation prerequisite | Acceptance condition | Status | Consequence if unresolved |
|---|---|---|---|---|---|---|---|---|---|
| DEP-40 | AAA/RBAC → all | Existing permissions/roles; new permissions `workflow:recover`, `workflow:approve`, invoker principal | Every new RPC needs a permission; no second IAM | Hard | OD-17, P3-OD-1, P6-OD-1 | Role grants in the phase migration | Negative test per method (call without permission → refused) | Designed | Unpermissioned RPCs |
| DEP-41 | Audit chain → all | Hash-chained audit + fail-closed boundary (Phase 1) + in-tx rows (OD-19) | Every phase's decisions/transitions must be auditable | Hard | OD-19 | Phase 2 audit-in-tx | Chain verification over a Studio-heavy DB | Verified-code (boundary) + designed (in-tx) | Gaps in accountability |
| DEP-42 | Outbox → all | `itsm_outbox`, consumer `workflow`, Kafka outbound-only | Triggers, events, and cross-module delivery | Hard | None | Existing | Outbox atomicity tests pass | Verified-code | Lost triggers/events |
| DEP-43 | Electron/preload → all | Restricted preload bridge, IPC deny-lists (`workflow.recover`, invoker RPC), HTTP proxy deny-lists | Renderer/HTTP callers must not reach privileged methods | Hard | OD-17/OD-18, P6-OD-1 | IPC + proxy deny-lists per method | Forgery tests (renderer/HTTP → privileged method → refused) | Designed | Privilege escalation from the renderer |
| DEP-44 | Python SDK → all | Thin wrappers only; no execution/authorization authority | SDK consumers must get the same enforcement as the renderer | Optional | None | Per-phase wrapper additions | SDK calls obey engine permissions | Verified-code (pattern) | A privileged SDK path bypassing Rust |
| DEP-45 | Migration numbering → all | v23 reserved for #9; v24 used (Phase 1); v25–v28 proposed for Phases 2/3/4/6; v29 reserved if Phase 7 needs one | Two phases claiming one number corrupt upgrades | Hard | Plan §23.2 OD-8 (revalidate at each implementation start) | Check `latest_version()` + open issues before each phase | Each phase's migration applies on top of the previous HEAD | Designed | Migration collision / failed upgrade |

## 2. Circular dependencies — none found, two apparent cycles resolved

| Apparent cycle | Resolution |
|---|---|
| Phase 4 (simulation) needs the Phase 2 interpreter; Phase 2's Gate 5 tests are specified using simulation-like language ("bounded execution stress") | Not a cycle: Gate 5 tests run the *real* interpreter with real (stubbed-adapter) boundaries, not the Phase 4 stub runtime. Phase 4 reuses the interpreter; it does not feed back into Phase 2's exit test. |
| Phase 6 (invoker) needs Phase 2 (tick split); Phase 2 needs Phase 6's invoker decision (BLOCKER-4) to know what the tick must *not* do | Not a cycle: the *decision* (OD-16 split + approved lifecycle split) is made at design time and recorded in both phase docs; the *implementation* order is tick (P2) then invoker (P6). The tick's scope is defined negatively (classify-only) and does not depend on the invoker existing. |

## 3. Hidden dependencies found

| ID | Hidden dependency | Where it hides | Resolution in this programme |
|---|---|---|---|
| H-1 | The Phase 2 maintenance tick needs the *exact Windows handle-delivery mechanism* — which is Gate 1 blocker #1, not a Phase 2 detail | Gate 1 R5 deferred it to "implementation"; Phase 2 §6 assumed it | Recorded as DEP-00a; Phase 2 implementation is blocked until #28 closes it |
| H-2 | Phase 4 simulation of `wait_approval` needs *something* approval-shaped even if Phase 3 slips — but it must not depend on Phase 3's table | Phase 4 FR-4.3 (labelled simulated outcomes) | Simulation resolves `wait_approval` from the simulation run's own `simulatedApprovals` parameter, never from `workflow_approvals`; DEP-22 records the boundary, and Phase 4 can be implemented even if Phase 3 is delayed (it just simulates approvals without the real table) |
| H-3 | The graph editor (Phase 6) depends on the *catalogue v3* seed happening in the same phase's migration — a graph node for `cmdb.ci.list` cannot render before v28 | Phase 6 FR-6.9 + §9 | Migration v28 seeds catalogue v3 *before* the graph editor code is exercised; the editor must handle a catalogue without the new actions gracefully (palette simply lacks them) |
| H-4 | Approval timeout processing (Phase 3) depends on *some* periodic invoker — until Phase 6, it piggybacks on `workflow.processTimers` (P3-OD-2) | Phase 3 §5 | Recorded as P3-OD-2; if the owner rejects the piggyback, Phase 3 needs its own timeout RPC before it can be accepted |
| H-5 | `itsm.incident.create` dedup (Phase 6) depends on the ITSM adapter honouring `logical_operation_id` — an adapter-side contract Gate 2 specifies but no adapter implements yet | Phase 6 §16; Gate 2 §2.3 | Phase 6 acceptance requires proving dedup *or* refusing the action in retryable scopes (G2-OD-3); the phase cannot be accepted on an assumption. NB-1 (R7): the same honesty applies to the Relay worker — its v2 seed declaration is design-only until the worker proves dedup or the owner chooses option (b) (Gate 2 §2.2). |
| H-6 | Every phase's migration number depends on issue #9's reservation of v23 and on no other issue landing a migration first | Plan §14; OD-8 | DEP-45: revalidate `latest_version()` + open-issue migrations at each phase start; the numbers v25–v28 in these docs are *proposed*, not reserved |

## 4. Duplicate capabilities / conflicting ownership

| Area | Finding | Resolution |
|---|---|---|
| Two quarantines: `state-check` (code today) vs `uncertain` (Gate 2 design) | Not a duplicate — G2-OD-1 recommendation A keeps both with distinct meanings (`state-check` = lease/structural quarantine; `uncertain` = external-effect outcome unknown). Both kept; the distinction is specified in Gate 2 §3.2 and Phase 2 §5. | Owner confirms G2-OD-1. |
| Two approval stores: generic `approvals` / ITSM approvals vs `workflow_approvals` | Not a duplicate — OD-1 (plan §23.2) justifies the dedicated table; the ITSM tables are untouched and unreused. | Owner confirms OD-1 (already in the approved decision record's open decisions). |
| Two background loops: maintenance tick vs invoker tick | Deliberately separate by design (DEP-25); the risk is a future merge. Guard: separate timers, RPCs, actors, and a Phase 7 check that they are still separate. | Phase 7 acceptance includes the separation check. |
| Two evaluators: `events::eval_condition` vs `workflow::eval_condition` | Deliberately two implementations of one semantics, proved identical by the shared fixture (Gate 4 §2.4). The risk is drift; the guard is the fixture running in CI for both. | Gate 4 A1 + Phase 7 re-run. |
| Two editors, one definition | By design (plan §10); the guard is the shared editing-session store + `expectedVersion` + identical-canonical-JSON property tests (Phase 6 §18). | Phase 6 acceptance. |
| Audit: simulation audit rows in the same chain vs a separate simulation log | One chain, labelled rows (Phase 4 §2 FR-4.8) — no second audit system, per plan §1.3. | Settled by design. |
| Permissions: `workflow:manage` vs `workflow:approve` vs `workflow:recover` vs invoker principal | Four distinct authorities for four distinct jobs; the risk is role-grant creep (e.g. giving Admin `workflow:approve` by default). Guard: Phase 7 permission audit (§12). | Owner decides P3-OD-1 and P6-OD-1. |

## 5. Migration ordering conflicts

- **v23 (issue #9) stays reserved.** Phases 2–6 propose v25, v26, v27, v28 in order. If any other issue lands a migration before a Studio phase starts, that phase's number shifts up by revalidation (DEP-45/H-6) — the *order* (P2 < P3 < P4 < P6) is what matters, not the numbers.
- **No phase's migration depends on a later phase's migration.** Verified: v25 (nodes) → v26 (approvals) → v27 (simulations/published) → v28 (schedules/catalogue v3) is a strict chain; each phase's tables are only referenced by that phase and later ones.
- **Catalogue versioning vs migration versioning are independent axes** (catalogue v1/v2/v3 vs schema v24–v28) — a definition pins a catalogue version, not a schema version; the two must never be conflated in code or docs.

## 6. JSON-RPC compatibility risks

| Risk | Mitigation |
|---|---|
| New methods (`workflow.recover/reconcile/resume_compensation/simulate/simulation.*/definition.publish/approval.*/humanTask.*/schedule.*/tick`) collide with a future method name | All names are `workflow.*` namespaced and listed in the phase docs; the schema docs are the registry — a new method must be added there first. |
| `workflow.definition.get` gains additive fields (`publishedVersion`, `publishEligible`) | Additive only; old clients ignore unknown fields. |
| `workflow.checkStep` gains uncertain-node resolution | Additive outcome path; existing outcomes unchanged. |
| `workflow.definition.update` gains `expectedVersion` | Optional param; old callers omit it and get today's behaviour (no refusal) — the *editor* always sends it. This is a deliberate compatibility choice; a future hardening pass may make it required. |
| `workflow.advance` behaviour changes (interpreter drives containers) | Same method, richer execution — legacy flat definitions execute identically (regression tests assert this). |

## 7. Event-contract incompatibilities

- **OD-12 ordering change** (`failed` before `compensation_completed`): consumers that treat `failed` as fully terminal will now see compensation *after* failure. Mitigation: new `compensation_phase` field on the instance + release-notes callout + a consumer-visible test (Phase 7 §11). This is the one intentional event-ordering break in the programme.
- **New event types** are additive; no existing event type changes its payload shape (new fields only, additive).
- **Simulation emits no real events** — a consumer that lists simulations from the outbox will find none, by design.

## 8. Recovery and concurrency conflicts

- **Recovery vs invoker:** recovery classifies/quarantines only; the invoker advances. They run on different ticks with different actors; a recovery pass and an invoker tick racing on the same instance serialize on the instance's fence (`STALE_FENCE_REJECTED` for the loser).
- **Reconciliation vs advance:** an `uncertain` node blocks advance (Gate 2 §3.5); reconciliation unblocks it. The two never write the same node concurrently — the verdict + transition are one tx.
- **Parallel join vs reconciliation:** failFast true + uncertain branch — the parent node fails without waiting (G3-OD-1 A, revised) while the branch reconciles independently; the instance waits in `needs_intervention` and compensation starts only after every uncertain/state-check node resolves; the parent cannot be reopened (Gate 1 terminal-state protection). This asymmetry is specified, not accidental, and is the subject of G3-OD-1. See contract matrix §6.
- **Relay slot release (M4):** HOLD the slot while a node is `uncertain` (G2-OD-4 B, corrected — was "release on uncertain"); release only on node resolution (same tx as the verdict) or explicit authorized audited operator release (`workflow.releaseRelaySlot`, `workflow:manage`). The group can wedge at 5 uncertain jobs — surfaced via escalation to `reconciliation_required` after the 1 h backoff cap. See contract matrix §8.4.

## 9. Features that cannot safely be delivered independently

| Feature | Cannot ship without |
|---|---|
| `control.parallel` | Gate 2 idempotency + Gate 3 join semantics + Gate 1 node rows (all of Phase 2) |
| `workflow.reconcile` | `uncertain` status + verdict table + fencing (Phase 2) |
| Approval queue UI | `workflow_approvals` + SoD + decision RPCs (Phase 3) |
| Publish gate | Simulation + content-hash binding (Phase 4) |
| Schedules | Publish gate (Phase 4) + invoker (Phase 6) |
| Graph editor | Structured editor's store + validation path (Phase 5) |
| `itsm.incident.create` in loops | Adapter dedup proof (Gate 2 §2.3) or refusal in retryable scopes |

## 10. Phase dependency diagram (implementation order, not document order)

```
Phase 1 (DONE, 229db2f)
   │ catalogue v1 · validation · secret scan · audit boundary
   ▼
Gate 1 approval ──► (blocked by #28: Windows handle contract + R5 metadata)
Gates 2–4 approval ──► (design complete, review pending)
OD-6 fix ──► (pre-Phase-2, separately authorized)
   │
   ▼
Phase 2 ── Interpreter ──► Gate 5 exit test
   │  nodes · fencing · audit-in-tx · idempotency · parallel · recovery · tick
   ▼
Phase 3 ── Approvals + human.task
   │  workflow_approvals · SoD · timeout-reject · queue
   ▼
Phase 4 ── Simulation + publish gate
   │  stub runtime · simulations table · published_version
   ▼
Phase 5 ── Structured editor + import/export
   │  catalogue-driven UI · expectedVersion · import validation
   ▼
Phase 6 ── Graph editor + schedules + invoker + 2 new actions
   │  XYFlow · workflow_schedules · workflow.tick · catalogue v3
   ▼
Phase 7 ── Hardening + release
      full regression · migration matrix · honesty pass · release notes
```

No phase may start implementation before the previous phase is accepted (plan §22.2) except design work,
which may run ahead (as this programme does). The diagram is the implementation order; the documents in this
programme were written in document order (Phase 2 → 7), which coincides with implementation order here.

## 11. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Dependency register (initial) | 2026-12-04 | `8542131` | First register: DEP-00–DEP-45, two apparent cycles resolved, six hidden dependencies, duplicate/conflict table, migration ordering, RPC/event/recovery risks. Design only; not approved. |
| Dependency register (consolidated correction) | 2026-12-04 | `e580460` | B1: catalogue v2 (Phase 2) / v3 (Phase 6) — DEP-29, H-3, §5 chain, §10 diagram; DEP-12 records the v2 seed in v25. M4: slot HOLD on uncertain (§8). B5: `needs_intervention` compensation gate (§8). New DEP-25a (invoker-token transport, M3). DEP-01 blocking count 8 → 9. Design only; not approved. |
| Dependency register (R7 correction) | 2026-12-04 | `3a504c0` | §0: row count corrected — 32 rows, not "46 dependencies" (the 46 was the ID range; DEP-05–09, DEP-17–19, DEP-31–39 unused). DEP-12/H-5: NB-1 conditional on the Relay seed declaration. DEP-25a: invoker spelling fixed as `INVOKER-HANDLE:<value>`; remaining prerequisite is the Electron spawn proof. Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Dependency register (R8 correction) | 2026-12-05 | `54239a9` | DEP-12: NB-1 DECIDED (option (b)) — seed `"none"` / `"none"`. Design only; not approved; committed as `240a3bd`. |
