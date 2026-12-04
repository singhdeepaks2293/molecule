# Phase 2–Final — Open Decisions

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `3a504c0` (R6, "Automation Studio Gate 1 Revision 6", committed and pushed — verified against `git log` and `git ls-remote origin main`)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **R7 correction (2026-12-04):** Gate 1 R7 Windows-transport corrections, catalogue/retry/Relay corrections, Phase 6 invoker contract completion, and this recount. R7 committed as `54239a9` and pushed 2026-12-04 (R8 correction; R7's own work made no commit or push).
> **Design-only statement:** nothing in this document authorizes implementation. It collects every open
> decision requiring project-owner approval across Gates 1–4 and Phases 2–7, including new blockers found
> during this programme. New blockers are collected here for epic #29 — no separate GitHub issues were
> created for them (per the task's GitHub issue policy).
> **How to read the status column:** `open` = needs an owner decision; `approved` = owner-approved
> (recorded with the evidence); `recommended` = a recommendation is recorded in the cited document and
> awaits owner confirmation.

## 0. Summary counts

| Group | Open | Approved | Total |
|---|---|---|---|
| Gate 1 OD-1–OD-22 + OD-W1/W2 | 20 | 4 (OD-20, OD-21, OD-W1, OD-W2) | 24 |
| Gate 2 G2-OD-1–5 | 5 | 0 | 5 |
| Gate 3 G3-OD-1–4 | 4 | 0 | 4 |
| Gate 4 G4-OD-1–4 | 4 | 0 | 4 |
| Phase 2–7 P*-OD-* | 22 | 1 (P4-OD-1) | 23 |
| New blockers found in this programme (NB-1–NB-4) | 3 | 1 (NB-1 decided, R8) | 4 |
| **Total** | **58** | **6** | **64** |

(CORRECTED — consolidated correction pass, 2026-12-04; contract matrix §9. The previous table claimed
22 phase decisions and 60 total; the actual rows total 23 (P3 5 + P4 5 + P5 4 + P6 5 + P7 4) and 61
overall. P4-OD-1 is approved — see §5 and §7 — so the phase group is 22 open + 1 approved.)

(RECOUNTED — R8, 2026-12-05; contract matrix §9. The R7 recount (2026-12-04) grew the Gate 1 group
from 21 to 24 rows: OD-W1 and OD-W2 (the two #28 blockers, approved by the owner in R6) were never
counted, and OD-22 (unexpected inherited handle: abort vs warn) was added by R7 as open and
Phase-2-blocking, giving 64 total, 59 open, 5 approved. R8: NB-1 is DECIDED (owner decision, option
(b), 2026-12-05), so the New blockers group goes from 4 open to 3 open + 1 decided. New totals:
**64 total, 58 open, 6 decided-or-approved.** No other group changes.)

Nine of the thirteen Gate 2–4 decisions are classified Phase-2-blocking (G2-OD-1/2/3/4/5, G3-OD-1/2,
G4-OD-1/4 — see §2 and Phase 2 §22); the owner confirms the classification when approving the gates.
(CORRECTED from eight: G2-OD-4 is blocking — contract matrix §8.4/§9.)

## 1. Gate 1 open decisions (OD-1–OD-22 + OD-W1/W2)

Source: `gate-1-open-decisions.md` (R5/R6, corrected R7). OD-20, OD-21, OD-W1 and OD-W2 are **APPROVED — PROJECT OWNER DECISION (R5 for OD-20/OD-21, R6 for OD-W1/OD-W2)**. The rest are open; the blocking ones gate Phase 2 implementation.

| ID | Question | Recommendation (Gate 1) | Blocking for Phase 2? | Status |
|---|---|---|---|---|
| OD-1 | Parallel execution mode in v1 | Interleaved (confirmed by Gate 3) | Yes | Open |
| OD-2 | Loop failure policy | See Gate 1 §1 | Yes | Open |
| OD-3 | Per-action timeout vs the step lease | Deferrable | No | Open |
| OD-4 | Node storage: extend `workflow_steps` or new `workflow_exec_nodes` | A: new table | Yes | Open |
| OD-5 | Resume timing: auto-resume at startup vs on next invocation | See Gate 1 §1 | Yes | Open |
| OD-6 | `$secretRef` dispatch-time refusal that does not exist | Fix before Phase 2 | Yes — pre-Phase-2 fix | Open |
| OD-7 | Branch-decision snapshot: value hash vs full values | Deferrable | No | Open |
| OD-8 | 2,000 log-entries-per-run cap | Deferrable | No | Open |
| OD-9 | Instance lease duration and renewal | Deferrable (300 s unchanged) | No | Open |
| OD-10 | `control.wait_approval` in Phase 2 or Phase 3 | Placeholder in P2, real in P3 | Yes | Open |
| OD-11 | Maintenance invocation model | A: 60 s Electron tick + `workflow.recover` | Yes | Open |
| OD-12 | Compensation ordering: failed-first vs compensation-first | A: failed-first | Yes | Open |
| OD-13 | Immutable instance-input table + payload caps | A: immutable tables, snapshot derived | Yes | Open |
| OD-14 | Fencing generation model | Owner token + `owner_generation` | Yes | Open |
| OD-15 | Interpreter version scheme | See Gate 1 §1 | Yes | Open |
| OD-16 | Phase 2 vs Phase 6 maintenance ownership | Tick (P2) vs invoker (P6) split | Yes | Open |
| OD-17 | Maintenance authorization: who may call `workflow.recover` | A: narrow permission + `system:maintenance` | Yes | Open |
| OD-18 | Maintenance IPC authentication mechanism | A: per-launch token over inherited fd/pipe (transport corrected R4) | Yes | Open |
| OD-19 | Audit durability: audit row in the same tx as the transition? | A: audit inside state tx, fail-closed | Yes | Open |
| OD-20 | Waiting compensation prohibited in v1 | A: prohibited (`WAITING_COMPENSATION_PROHIBITED`) | — (settled) | **Approved (owner, R5)** |
| OD-21 | Maintenance token transport: inherited file descriptor / pipe | A: inherited pipe/fd, never env var | — (settled; exact Windows mechanism specified in R6 — #28-B1 resolved as a design matter, issue stays open until final Gate 1 review + approval) | **Approved (owner, R5)** |
| OD-22 | Unexpected inherited handle at engine startup: abort or warn? | A: abort (fail-closed per the R7 brief) — Qwen's detect-and-alert alternative (log a warning + audit `UNEXPECTED_INHERITED_HANDLES`, do not abort; detection is parent-side allowlist enforcement — `GetProcessHandleCount` is diagnostic only, not proof of handle identity; the child validates the named token handles, incl. `GetFileType` returning `FILE_TYPE_PIPE`) recorded as an explicit owner decision point, not adopted | Yes | Open |
| OD-W1 | Windows maintenance handle contract (exact mechanism) | A: CreatePipe + PROC_THREAD_ATTRIBUTE_HANDLE_LIST + `HANDLE:<value>` first stdin line (R6); R7 corrected the CreatePipe inheritance description (`SetHandleInformation` on the write handle) | — (settled, part of #28-B1) | **Approved (owner, R6)** |
| OD-W2 | Gate 1 R5 metadata correction | A: five headers corrected to the committed R5 state (R6); R7 re-verified the full SHA chain against `git log` | — (settled, part of #28-B2) | **Approved (owner, R6)** |

Also tracked here (not OD-numbered, from Gate 1 §3 / issue #28):

| ID | Question | Status |
|---|---|---|
| #28-B1 | Exact Windows handle-delivery mechanism for the maintenance token (no deferral to implementation) | **Blocked — issue #28** |
| #28-B2 | R5 metadata integrity: five Gate 1 docs must accurately represent commit `8542131`, history, branch, working-tree state | **Blocked — issue #28** |

## 2. Gate 2 open decisions (G2-OD-1–5)

Source: `gate-2-idempotency-reconciliation.md` §8. None approved yet.

| ID | Question | Recommendation | Blocking for Phase 2? | Status |
|---|---|---|---|---|
| G2-OD-1 | `uncertain` vs `state-check`: two quarantines or one? | A: two, as specified in §3.2 | Yes | Open |
| G2-OD-2 | Who applies a reconciliation verdict: recovery, or a separate operation? | A: separate operation, as specified in §4.1 | Yes | Open |
| G2-OD-3 | Non-idempotent dispatch refusal: validation or dispatch? | A: validation for re-execution scopes, coercion at top level, as specified in §2.4 | Yes | Open |
| G2-OD-4 | Orphaned Relay job concurrency slot: release on `uncertain`, or hold until resolution? | B: hold until resolution (CORRECTED — was A: release on `uncertain`) | **Yes — BLOCKING** | Open |
| G2-OD-5 | `workflow.reconcile` permission: `workflow:manage`, or a narrower permission? | A: `workflow:manage` | Yes | Open |

## 3. Gate 3 open decisions (G3-OD-1–4)

Source: `gate-3-parallel-execution.md` §8. None approved yet.

| ID | Question | Recommendation | Blocking for Phase 2? | Status |
|---|---|---|---|---|
| G3-OD-1 | failFast true + uncertain: parent waits, or fails without the branch? | A (revised): parent node fails without waiting; instance waits in `needs_intervention` before compensating (§3.1, §3.3; contract matrix §6) | Yes | Open |
| G3-OD-2 | Discarded output: excluded from the map, or included with a marker? | A: entry kept, value excluded, marker set (§4.3) | Yes | Open |
| G3-OD-3 | Should a `waiting` branch count against the advance guard? | A: no | No | Open |
| G3-OD-4 | Nested parallel nodes: one shared 8-branch budget, or 8 per node? | A: 8 per node (§1.4) | No | Open |

## 4. Gate 4 open decisions (G4-OD-1–4)

Source: `gate-4-secrets-expression-conformance.md` §5. None approved yet.

| ID | Question | Recommendation | Blocking for Phase 2? | Status |
|---|---|---|---|---|
| G4-OD-1 | `matches`: how is regex implemented without a regex crate? | A: defer `matches` to v1.1 | Yes (decides the operator set) | Open |
| G4-OD-2 | Null semantics: specification or reference implementation? | A: fixture is authoritative for the 9; specification amended to match | No | Open |
| G4-OD-3 | `changed`: what is the "stored previous value"? | Deferred to v1.1 (no decision needed now) | No (deferral is the decision) | Open |
| G4-OD-4 | Event-payload scanning: values-inclusive scan before enqueue, or keep keys-only? | A: values-inclusive, as specified in §1.3 | Yes | Open |

## 5. Phase 2–7 open decisions (P*-OD-*)

Source: §22 of each phase architecture document. None approved yet.

### Phase 2 — (covered by Gates 1–4 above; no additional P2-OD items — Phase 2's decisions are the gate ODs)

### Phase 3 — Approvals

| ID | Question | Recommendation | Status |
|---|---|---|---|
| P3-OD-1 | `workflow:approve` permission + Approver role: new role, or grant to an existing role? | New permission; dedicated Approver role (not Admin by default, not Operator) | Open |
| P3-OD-2 | Approval timeout processing: piggyback on `workflow.processTimers` until Phase 6, or a dedicated RPC now? | Piggyback on `processTimers` | Open |
| P3-OD-3 | Approver account deleted/disabled while a request is pending: stays pending, or escalated/reassigned? | Stays pending until another eligible approver decides or timeout rejects | Open |
| P3-OD-4 | Approval policy shape in v1: single decider + delegation only, or multi-step policies? | Single decider + delegation only in v1 | Open |
| P3-OD-5 | Human-task completion permission: assignee only, or assignee + `workflow:manage`? | Assignee or `workflow:manage` holder | Open |

### Phase 4 — Simulation and publishing

| ID | Question | Recommendation | Status |
|---|---|---|---|
| P4-OD-1 | Simulation permission: `workflow:manage` (OD-6) — or a narrower `workflow:simulate`? | Keep `workflow:manage` per OD-6 | **Approved** — already decided in the approved decision record §OD-6 ("Decision: Require `workflow:manage`"; plan §23.2 OD-6). Do not put to the owner again. (Not Gate 1 OD-6, the `$secretRef` dispatch refusal.) |
| P4-OD-2 | Pre-existing enabled definitions after upgrade: keep running, or force re-publish before next run? | Keep running; gate only re-enable (grandfathering procedure: contract matrix §3) | Open |
| P4-OD-3 | Simulated approval outcome selection: author picks per run, or a fixed default? | Author picks per run (default approve) | Open |
| P4-OD-4 | Simulation record retention: keep forever in v1, or a cap? | Keep forever in v1; retention designed separately | Open |
| P4-OD-5 | `publishEligible`: computed live, or cached on publish? | Computed live at read time | Open |

### Phase 5 — Structured editor

| ID | Question | Recommendation | Status |
|---|---|---|---|
| P5-OD-1 | Import entry point: new `workflow.definition.import` RPC, or a `mode: "import"` flag on create? | New `workflow.definition.import` RPC | Open |
| P5-OD-2 | Autosave / draft persistence: save in-progress edits, or explicit saves only? | No autosave in v1; explicit saves + dirty-navigation guard | Open |
| P5-OD-3 | JSON view: read-only in v1, or editable with engine re-validation? | Read-only in v1 | Open |
| P5-OD-4 | Legacy (schemaVersion 0) definitions: read-only + explicit upgrade, or auto-upgrade on open? | Read-only + explicit upgrade | Open |

### Phase 6 — Graph editor, triggers, new actions

| ID | Question | Recommendation | Status |
|---|---|---|---|
| P6-OD-1 | Invoker authorization: dedicated per-launch invoker token, Admin session, or reuse of the maintenance token? | Dedicated per-launch invoker token, separate from the maintenance token | Open |
| P6-OD-2 | Invoker tick interval: same 60 s as the maintenance tick, or distinct (e.g. 30 s)? | Distinct 30 s interval, separately configurable | Open |
| P6-OD-3 | Missed schedule firings during downtime: fire once, skip, or backfill all missed? | Fire once on recovery; never a burst | Open |
| P6-OD-4 | Webhook v1.1 process: plan §7.3 + §23.6 BLOCKER-3 requirements as the design input, with a fresh topology approval? | Yes — webhooks need their own topology approval; nothing pre-built in Phase 6 | Open |
| P6-OD-5 | `itsm.incident.create` rate discipline: per-workflow cap, or rely on loop/step caps alone? | Per-instance cap 10 + per-schedule cap 100/day (CORRECTED — was "rely on loop/step caps"); Admin may lower, never raise without a new owner decision | Open |

### Phase 7 — Hardening and release

| ID | Question | Recommendation | Status |
|---|---|---|---|
| P7-OD-1 | Release scope: v1 as Phases 1–7, or hold any phase's scope for v1.1? | Release v1 as Phases 1–7 with the known-limitations list; unproven capabilities labelled unsupported | Open |
| P7-OD-2 | Performance budgets: adopt as release gates, or measure-and-record only? | Measure-and-record in v1; budgets become gates in v1.1 | Open |
| P7-OD-3 | Real-device validation scope for release: which lab targets must pass, vs "tested where available"? | FortiGate + EOS + IOS-XE where available; release not blocked on lab unavailability, evidence report says exactly what ran where | Open |
| P7-OD-4 | Documentation home: keep under `docs/architecture/automation-studio/` + `docs/schema/`, or a separate user-facing manual? | Keep architecture docs where they are; add user-facing guides as `docs/` user guides in Phase 7 | Open |

## 6. New blockers found during this programme (NB-1–NB-4)

Found by the cross-phase security and reliability review. **Not filed as separate GitHub issues** (per the
task's GitHub issue policy) — collected here for epic #29, where they should be added as tasks.

| ID | Title | Severity | Description | Proposed resolution | Needed before |
|---|---|---|---|---|---|
| NB-1 | Relay worker dedup unproven — `relay.job.submit` in retryable scopes may have to be refused in v1 | Major | Adapter dedup is a contract on adapters, not a property of the engine. The Relay worker today does not dedupe by `logicalOperationId` (and never emits `acknowledged`, #23). If it cannot dedupe, Gate 2's refusal rule (G2-OD-3) requires refusing `relay.job.submit` in loops/retries — removing a headline Studio capability. Owner decided (2026-12-05, R8): (b) loop/retry/parallel-scoped Relay jobs are refused in v1. Owner decision (2026-12-05, R8): option (b) — the v2 seed declares `relay.job.submit` `idempotencySupport: "none"` and `reconciliationSupport: "none"` (the schema stays two-value; there is no `"per-attempt"` schema value). `logicalOperationId` is still minted and propagated but the worker does not use it to dedupe; a re-dispatched job with a fresh nonce/idempotency key is a fresh job. Reason: the smaller/safer contract while the Relay worker lacks durable deduplication; it aligns directly with Gate 2 §2.4, which refuses `"none"` adapters in re-execution scopes. Refusal rule (two layers): definition validation refuses `relay.job.submit` with `settings.maxAttempts > 1` (`ADAPTER_NOT_RETRYABLE`), inside `control.loop` at any depth (`ADAPTER_NOT_RETRYABLE_IN_LOOP`), and inside `control.parallel` at any depth (`ADAPTER_NOT_RETRYABLE_IN_PARALLEL`); dispatch defence-in-depth refuses attempt > 1 (`ADAPTER_NOT_RETRYABLE`) and node paths containing `iterations[` (`ADAPTER_NOT_RETRYABLE_IN_LOOP`). A first dispatch inside a parallel branch can only come from a validated definition, which cannot contain it, so validation is the enforcement point for parallel. Allowed in v1: `maxAttempts` 1 (default) at top level or inside `control.condition` only; manual retry via `checkStep` outcome `retry` (resets attempt to 0) keeps the SAME `logicalOperationId` (R8 retain-same-id decision — Gate 2 §2.1/§4.2): the same id is preserved for logical-operation identity and audit continuity; duplicate-effect protection applies only where the adapter declares and implements logical-operation-ID dedup (Gate 2 §2.3) — for Relay (`"none"`) a manual retry depends on the operator's attestation that the effect did not occur or is safe to repeat. Relay nuance: the Relay worker does not dedupe by `logicalOperationId`, so a manual retry is a fresh Relay job via a fresh per-attempt key/nonce under the same `logicalOperationId`. A `state-check` Relay job is operator-resolved via `checkStep` only — no auto-retry. Option A deferred to v1.1 would require: durable `logicalOperationId` → jobId mapping in the Relay worker (local SQLite or JSON file); on re-dispatch with a known id, return the existing job's result; emit `acknowledged` immediately on receiving the envelope; per-job dedup surviving worker restart; its own design gate. Three unclear points in that Option A description (needing clarification before it is written up as a v1.1 plan): (a) query-by-logical-operation-id is not explicitly named as required (implied by the durable mapping / return-existing-result, but `reconciliationSupport` is unspecified); (b) the mapping stored "(in a local SQLite or JSON file, keyed per-launch)" — "keyed per-launch" sits uneasily with surviving worker restart; (c) its benefit line says loop/retry-scoped Relay jobs "work correctly in v1" although Option A is deferred to v1.1 — apparent slip for v1.1. | Owner decision: DECIDED (b) on 2026-12-05 (R8), following the independent reviews' recommendation (ChatGPT recommended (b) for v1; Qwen called it "simpler, semantically equivalent" and deferred to the owner). If (a) is ever pursued (deferred to v1.1), the Relay change is its own issue with its own authorization. The refusal rule above is the decided v1 contract; NB-1 needs no further owner decision. | Phase 2 implementation (it determines whether loop-scoped Relay jobs are shippable) |
| NB-2 | Reconciliation verdict record should carry `source` (`adapter` vs `operator`) | Minor | Operator attestation is a note, not evidence — an operator can mark a node `succeeded` with no proof. The verdict record should carry a `source` field so a later reviewer can tell adapter-confirmed verdicts from operator-attested ones. Small schema addition to `workflow_reconciliation_verdicts`. | Owner confirms the `source` field addition (Phase 2 migration v25). | Phase 2 implementation |
| NB-3 | Kill-test harness for the one-transaction refactor is unspecified | Major | The one-tx change (Phase 2) cannot be verified by unit tests alone; it needs kill-tests (actually SIGKILL-ing the engine mid-transaction at each Gate 2 crash point, restarting, asserting the classification). No harness for this exists or is specified. | Implementation planning must specify the harness (how the engine is killed, at which points, what is asserted) before Phase 2 implementation starts. | Phase 2 implementation |
| NB-4 | Migration-runner crash atomicity unspecified | Minor | There is no tested rollback for a partially applied migration (crash mid-migration). SQLite DDL in a transaction mitigates this, but the runner's behaviour on a crash mid-`MIGRATION_V25_SQL` (multi-statement) is not specified anywhere. | Implementation planning must state the runner's atomicity guarantee (or add one) before the first Studio migration ships. | Phase 2 implementation (first Studio migration, v25) |

## 7. Decisions the owner has already made (do not re-open without cause)

| Decision | Evidence | Effect |
|---|---|---|
| Webhooks excluded from v1 (Option A) | Approved decision record §23.6 + task brief | Phase 6 builds no webhook surface; a webhook phase needs fresh topology approval (P6-OD-4) |
| Background processing split (Electron main owns lifecycle coordination, Rust owns processing authority, serialized RPC, no uncontrolled loop) | Approved decision record + task brief | Phase 2 tick vs Phase 6 invoker split (OD-16) |
| OD-20 waiting compensation prohibited in v1 | Gate 1 R5, APPROVED — PROJECT OWNER DECISION | Phase 2 compensation design |
| OD-21 maintenance token transport (inherited pipe/fd, never env var) | Gate 1 R5, APPROVED — PROJECT OWNER DECISION | Phase 2 tick transport (exact Windows mechanism specified in R6; #28 stays open until final Gate 1 review + approval) |
| OD-W1 Windows maintenance handle contract (exact mechanism) | Gate 1 R6, approved by the owner as the #28-B1 correction | CreatePipe + PROC_THREAD_ATTRIBUTE_HANDLE_LIST + `HANDLE:<value>` first stdin line; R7 corrected the CreatePipe inheritance description (`SetHandleInformation` on the write handle) |
| OD-W2 Gate 1 R5 metadata correction | Gate 1 R6, approved by the owner as the #28-B2 correction | Five headers corrected to the committed R5 state; R7 re-verified the full SHA chain against `git log` |
| Exactly-once external execution cannot be assumed | Approved decision record §9 | Gate 2 at-least-once + idempotent-effect + reconciliation |
| Simulation requires `workflow:manage` (P4-OD-1) | Approved decision record §OD-6 ("Decision: Require `workflow:manage`"); plan §23.2 OD-6 | Simulation permission is settled; P4-OD-1 is approved, not open (CORRECTED — consolidated correction pass, 2026-12-04) |
| Legacy definitions readable but not automatically executable (dispatch-time validation) | Approved decision record | Phase 2 legacy handling |
| Layered secret protection (scanning is one control, not a guarantee) | Approved decision record | Gate 4 + Phase 7 honesty pass |
| Phase 1 only authorized; Phases 2–7 NOT granted | Decision record §9/§11 | This whole programme is design-only |

## 8. How decisions get recorded

When the owner decides an item in this document: record the decision (option chosen, date, evidence) in the
citing phase/gate document's revision record *and* here (move the row to a "Decided" section in a later
revision of this file — do not delete the row). For items that gate implementation, also record the decision
on the relevant GitHub issue (epic #29 task, or #26/#28 as applicable) in a human voice, per the standing
issue-hygiene instruction. No decision in this document authorizes implementation by itself.

## 9. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Open decisions (initial) | 2026-12-04 | `8542131` | First consolidation: 19 open Gate 1 ODs + 2 approved, 13 Gate 2–4 ODs, 22 phase ODs, 4 new blockers NB-1–NB-4 for epic #29, 8 already-made decisions. Design only; not approved. |
| Open decisions (consolidated correction) | 2026-12-04 | `e580460` | 6.1: P4-OD-1 marked APPROVED (approved decision record §OD-6), removed from the unresolved count. 6.2/6.5: recount — 23 phase decisions (not 22), 61 total (not 60), 58 open + 3 approved. 6.4: G2-OD-4 classified BLOCKING (was non-blocking in three documents, blocking in two); recommendation reversed to HOLD. G3-OD-1 recommendation revised (parent node fails; instance waits in `needs_intervention`). P6-OD-5 recommendation corrected to the incident caps. Phase-2-blocking Gate 2–4 decisions now 9 of 13 (was 8). Design only; not approved. |
| Open decisions (R7 correction) | 2026-12-04 | `3a504c0` | Recount — 64 total (not 61), 59 open + 5 approved: OD-W1/OD-W2 (approved in R6) counted for the first time, OD-22 added (open, Phase-2-blocking). NB-1 extended with the independent review's Option B recommendation (recorded only; NB-1 DECIDED option (b) in R8) and the exact two-layer refusal rule. OD-21/OD-W1 rows updated for the R6 Windows contract; P6-OD-1 "confirmed here" corrected to a recommendation (still Open). Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Open decisions (R8 correction) | 2026-12-05 | `54239a9` | NB-1 DECIDED (owner decision, option (b), 2026-12-05) — seed `"none"` / `"none"`, top-level only, refused in loops + parallel branches (`ADAPTER_NOT_RETRYABLE_IN_PARALLEL`); manual `checkStep` retry keeps the same `logicalOperationId` (retain-same-id). OD-22 detection corrected to parent-side allowlist enforcement (`GetProcessHandleCount` diagnostic only). R7 header: "uncommitted" corrected to committed as `54239a9`. Design only; not approved; committed as `240a3bd`. Follow-up `b65e65d` (2026-12-05, ChatGPT R8 re-review): §6 NB-1 safety wording qualified to match Gate 2 §2.1. |
