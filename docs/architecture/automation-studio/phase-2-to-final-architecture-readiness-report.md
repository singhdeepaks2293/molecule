# Phase 2–Final — Architecture Readiness Report

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. It is the consolidated
> architecture review for the complete Phase 2–final design. A completed design is not architecture
> approval; architecture approval is not implementation authorization.

## 0. What was reviewed

| Item | Evidence |
|---|---|
| Repository state | Branch `main`. **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed); working tree at inspection: 4 untracked Gate 2–4 files only. **HEAD moved during this programme** (outside this task's control): the owner committed those four Gate 2–4 files as `f15d1f9` ("Automation Studio Gates 2-4 (issue #26)", design and documentation only; no source, migration, database, or runtime change; commit message itself records "Verified against code at 8542131"). No code changed between `8542131` and `f15d1f9`, so the verified baseline in every document is unaffected. References in the phase documents to the Gate 2–4 files as "uncommitted" describe their state at inspection time; their design content is identical at `f15d1f9`. Working tree after this programme: the 11 new documents below, committed as `e580460` and pushed; HEAD `e580460`; nothing staged, no commit/push by this programme (CORRECTED: the owner committed and pushed the 11 files during/after the programme) |
| Authoritative plan | `~/workspace/mol-studio-plan-authoritative.md` (§§0–23, incl. §23 decision record) |
| Decision record (Phase 1 only) | `~/workspace/mol-studio-decision-record-approved.md` (Phases 2–7 NOT granted) |
| Phase 1 implementation | Commit `229db2f` (catalogue v1, validation, secret scan, audit boundary; schema v24) — verified via `git show --stat` + source reads |
| Gate 1 design | 5 documents, 6,620 lines, R5 — OD-20/OD-21 approved; formally **UNAPPROVED** (blockers in issue #28) |
| Gates 2–4 design | 4 files, 2,089 lines (721/551/566/251), committed as `f15d1f9` — design complete, **not approved**, ready for review (CORRECTED: "untracked" described inspection-time state; the owner committed them during the programme) |
| Cross-gate consistency | `gate-2-3-4-cross-gate-consistency.md` — alignments verified, one clarification (failFast + uncertain), no live contradictions |
| Engine / RPC / schema | `rust/src/workflow.rs`, `events.rs` (`eval_condition`), `handlers.rs`, `migrations.rs` (v24, `workflow_steps` v16), `docs/schema/01-json-rpc-methods.md` (416 methods), `python-sdk/molecule_sdk/client.py`, `src/main/`, `src/preload/`, `src/shared/ipc.ts` |
| New documents (this programme) | `phase-2-architecture.md`, `phase-3-architecture.md`, `phase-4-architecture.md`, `phase-5-architecture.md`, `phase-6-architecture.md`, `phase-7-architecture.md`, `phase-2-to-final-dependency-register.md`, `phase-2-to-final-security-and-reliability-review.md`, `phase-2-to-final-implementation-sequence.md`, `phase-2-to-final-open-decisions.md`, this report |
| Consolidated correction pass (2026-12-04, HEAD `e580460`) | One new document (`phase-2-to-final-contract-matrix.md` — the single authoritative index for the 26 cross-document contracts) plus corrections to Gates 2–4, Phase 2–7, and the programme documents (B1–B6, M1–M6, §6.1–§6.5). No source, migration, database, or runtime change; no commit/push by the correction pass. |
| R7 correction pass (2026-12-04, HEAD `3a504c0`) | Gate 1 R7 Windows-transport corrections (CreatePipe/`SetHandleInformation`, 5 s bounded read, OD-22), catalogue v1/v2/v3, retry taxonomy, Relay NB-1 conditional, Phase 6 invoker contract completion (contract matrix §8.3a), decision recount 64/59/5, dependency-register count correction (32 rows, not 46). No source, migration, database, or runtime change; no commit/push by R7. |

## 1. Consolidated architecture review — the 15 questions

### Q1. Does the complete architecture satisfy the authoritative project plan?

**Answer: Yes, with two recorded deviations (both flagged, neither silent).**
Every plan section is addressed: §2 canonical definitions (Phase 1 done + Phases 2/5), §3 catalogue (Phase 1 + v2 in Phase 2 + v3 in Phase 6 — CORRECTED, was "v2 in Phase 6"),
§4 execution model + containers (Phase 2, Gates 1–3), §5 expressions/secrets (Phase 2, Gate 4), §6 limits (Phase 2),
§7 triggers (Phase 6 — see deviation D-1), §8 approvals (Phase 3), §9 actions (Phase 6 — the two new actions),
§10 editors (Phases 5–6), §11 simulation/publishing (Phase 4), §12 monitoring (Phases 2–3 run views),
§13 import/export (Phase 5), §14 migrations (v25–v28 proposed), §15 Gates 1–5 (Gates 1–4 designed, Gate 5 is the
Phase 2 exit test), §16 phases, §17 testing, §18 dependencies (`@xyflow/react` only), §19 out of scope (honoured),
§20 documentation (15 deliverables mapped to Phases 2–7), §21 completion criteria (mapped to phase acceptance
criteria), §22 governance (status vocabulary in the sequence document), §23 decision record (all blockers/ODs carried forward).

- **Deviation D-1 (webhooks):** plan §7.3 specifies webhook triggers, but the approved decision (Option A, plan
  §23.6 + brief) excludes webhooks from v1. Phase 6 builds no webhook surface. This is a deviation from the
  plan's *text* in favour of the plan's *approved decision record* — the correct precedence, recorded explicitly
  in the Phase 6 document §1/§21/§22 P6-OD-4.
- **Deviation D-2 (interpreter structure):** the plan speaks of "extending the existing interpreter"; the design
  records that no loop/parallel/container interpreter exists in code (verified: zero hits) and that Phase 2
  therefore *creates* the container interpreter inside the existing engine rather than extending an existing
  one. This is a correction to the plan's assumption, not a scope change.

### Q2. Are all phases designed?

**Answer: Yes.** Phases 2, 3, 4, 5, 6, 7 each have a dedicated architecture document covering all 22 required
items (purpose/scope, functional + non-functional requirements, architecture, Rust/Electron/React/Python
responsibilities, schema, RPC, events/outbox, authorization/SoD, audit, failure/recovery, security/threat model,
concurrency/performance, compatibility/migration, testing, dependencies, acceptance criteria, exclusions,
open decisions). Phase 7 is the actual final phase per the authoritative plan (§0.4/§16) — no phase-structure
difference was found, so no document mapping beyond Phase 7 was needed.

### Q3. Are Gates 1–4 accounted for correctly?

**Answer: Yes, with the two Gate 1 blockers preserved, not resolved.**
Gate 1: design complete through R5, OD-20/OD-21 approved, formally UNAPPROVED — both #28 blockers (Windows
handle-delivery mechanism; R5 metadata integrity) are recorded in the dependency register (DEP-00/00a/00b), the
open-decisions document (§1), and the Phase 2 document (§19/§22). Gate 1 documents were **not** modified in this
programme (verified: `git status` shows no modifications to the five Gate 1 files). Gates 2–4: designs incorporated
into Phase 2 (and referenced from Phases 3–6 where they apply); their 13 decisions are carried into the
open-decisions document with recommendations and blocking classifications; the gate documents themselves were
**not** modified. (CORRECTED by the consolidated correction pass, 2026-12-04: Gates 2–4 *were* corrected in
that pass — B3/B4/M4 in Gate 2, B5 in Gate 3, B6 in Gate 4, plus the cross-gate report — as the brief
authorized; and Gate 1's `gate-1-state-machine.md` received two minimal, explicitly flagged corrections
required by the B5 dependency. No other Gate 1 technical decision was rewritten, and Gate 1 remains formally
unapproved.) The cross-gate consistency report's findings (stable identity aligned after correction;
failFast+uncertain clarification; secret-safe outputs aligned) are reflected in the Phase 2 document. No gate is
treated as approved merely because its document exists.

### Q4. Are all dependencies explicit?

**Answer: Yes.** The dependency register records 32 dependency rows (DEP-00, DEP-00a, DEP-00b, DEP-01–DEP-04, DEP-10–DEP-16, DEP-20–DEP-30, DEP-40–DEP-45; the IDs span DEP-00–DEP-45 but DEP-05–09, DEP-17–19 and DEP-31–39 are never used — CORRECTED in R7, was "46 dependencies", which was the ID range, not a row count),
with source/dependent phase, rationale, hard/optional, required decision, implementation prerequisite,
acceptance condition, status, and consequence. Shared infrastructure (AAA/RBAC, audit, outbox, preload,
SDK, migration numbering) is registered separately (DEP-40–45).

### Q5. Are there circular or conflicting dependencies?

**Answer: No circular dependencies; two apparent cycles resolved in the register (§2). No unresolved
conflicts.** Duplicate/conflicting ownership was examined (§4 of the register): two quarantines, two approval
stores, two background loops, two evaluators, two editors, one audit chain, four permission authorities —
each has a recorded resolution and a guard (usually a Phase 7 re-check). The one intentional event-ordering
break (OD-12: `failed` before `compensation_completed`) is specified with its mitigation.

### Q6. Are Rust, Electron, React, and Python responsibilities unambiguous?

**Answer: Yes.** Every phase document has separate §§5–8 for Rust / Electron main / React / Python, plus an
architecture table (§4) and explicit non-responsibilities (e.g. main never validates or executes; renderer
never authorizes; SDK never holds the maintenance token; the invoker tick and maintenance tick are separate
timers/RPCs/actors). The single most important boundary — Rust is the only authority for validation,
authorization, execution, persistence, recovery, idempotency, reconciliation, audit, and event publication —
is stated identically in every phase document.

### Q7. Are all security boundaries defined?

**Answer: Yes.** The security and reliability review (§§1–17) evaluates the complete system as one product
across 17 areas. Boundaries defined: renderer as untrusted input; engine permission checks + IPC/proxy
deny-lists; token scoping (one token, one method, one permission); stub-runtime compile-time separation;
secret persistence boundaries with `OUTPUT_REJECTED`; approval SoD chokepoint; publish content-hash binding;
schedule published-version rule; graph as a derived view. Residual risks are listed explicitly (scanner
heuristic limits, core-dump token capture, in-launch replay, #23/#24, same-UID active attack exclusion,
privileged-admin exclusion).

### Q8. Are authorization, approval, and audit mechanisms reused correctly?

**Answer: Yes.** No second IAM/RBAC/audit/secrets/approval authority is introduced: existing AAA/RBAC is
extended with three narrow additions (`workflow:recover`, `workflow:approve`, invoker principal); the
dedicated `workflow_approvals` table is justified by OD-1 (existing tables cannot safely model workflow-step
approvals) and the ITSM tables are untouched; the hash-chained audit log is reused with simulation rows
labelled, not separated; the outbox is reused with Kafka outbound-only. The one new approval-adjacent
mechanism (reconciliation verdicts) reuses the same tx + audit discipline.

### Q9. Are state persistence and crash recovery fully specified?

**Answer: Yes, with one specified gap (NB-3).** Node rows, container-state schema (versioned, depth 12),
immutable input/variable tables, snapshot derivation + hash, fencing, one-tx transitions, audit-in-tx,
recovery algorithm (classify/quarantine only, limbo detection, `recovery_run_id`), crash-point matrices
(Gate 2 §5, Gate 3 §5.4), compensation limbo handling, and schedule/invoker crash behaviour are all specified.
**Gap NB-3 (Major):** the kill-test harness that would *prove* the one-tx refactor (SIGKILL mid-transaction
at each crash point) is not specified anywhere yet — the implementation plan must specify it before Phase 2
starts. This is a test-harness gap, not an architecture gap, and it is recorded as a new blocker for epic #29.

### Q10. Are idempotency and reconciliation fully specified?

**Answer: Yes — NB-1 decided (option (b), 2026-12-05; R8).** Logical operation identity, adapter capability contract
and dedup semantics, refusal rule (G2-OD-3), `uncertain` status + blocking rule, verdict records, automatic
vs manual reconciliation, crash-point matrix, and acceptance tests A1–A8 are specified (Gate 2 + Phase 2).
**Decided NB-1 (Major, R8):** adapter dedup is a contract on adapters; the Relay worker's dedup is unproven
(and #23/#24 are open), so `relay.job.submit` in retryable scopes is refused in v1 — the owner decided
option (b) (2026-12-05), following the independent reviews' recommendation. The v2 seed declares
`idempotencySupport: "none"` / `reconciliationSupport: "none"`; Relay is top-level only at `maxAttempts` 1,
refused in loop bodies and parallel branches; manual retry via `checkStep` keeps the same
`logicalOperationId`. Recorded as a blocker for epic #29; the decision is recorded in NB-1 (open-decisions
register, Gate 2 §2.2).

### Q11. Are parallel execution semantics fully specified?

**Answer: Yes.** Interleaved (not concurrent) model, branch identity/persistence, join semantics for both
`failFast` modes (including the G3-OD-1 asymmetry, specified and test-covered), keyed-map output contract with
deterministic serialization and the discard rule (G3-OD-2), secret-safe aggregation (Gate 4), crash/recovery
semantics (Gate 3 §5.4 rows P-1–P-7), loops/nesting interaction, and acceptance tests A1–A7 are specified
(Gate 3 + Phase 2). The discard marker must be machine-readable (review finding F-10.1, Minor).

### Q12. Are secret and expression rules consistent?

**Answer: Yes.** Gate 4 + Phase 2 specify one secret data-flow policy applied uniformly to definitions,
outputs, snapshots, aggregated maps, outbox payloads, audit payloads, approval context, simulation results,
and error messages; one 18-operator language with a shared conformance fixture proving the two evaluators
agree on the 9 shared operators; one set of limits. The cross-gate consistency report verified the Gate 3/4
alignment on the aggregated map. The one known falsehood in code (the `secret_scan.rs` doc comment claiming
dispatch refuses `$secretRef`) is corrected by the OD-6 fix prerequisite, not repeated.

### Q13. Are migrations and compatibility risks addressed?

**Answer: Yes, with one specified gap (NB-4).** Proposed numbering v25–v28 (v23 reserved for #9, revalidate
at each phase start), additive-only migrations, per-phase upgrade/downgrade notes, catalogue-v1/v2/v3 independence
from schema versions, the OD-12 event-ordering break with its mitigation, and the Phase 7 migration matrix
(v22→v28) are specified. **Gap NB-4 (Minor):** migration-runner crash atomicity (crash mid-multi-statement
migration) is unspecified — the implementation plan must state the runner's guarantee before the first Studio
migration ships. Recorded as a new blocker for epic #29.

### Q14. Are testing and acceptance criteria measurable?

**Answer: Yes.** Every phase has numbered acceptance criteria; Gates 2–4 have numbered acceptance tests
(A1–A8 / A1–A7 / A1–A5); Gate 5 has two specified test classes; the conformance fixture and adversarial
matrix are specified by content; the Phase 7 criteria are pass/fail gates (suite green, clippy/fmt/typecheck
clean, migration matrix, honesty pass). No criterion is a narrative ("works well") — each names a test,
a command family, or an artefact. The kill-test harness gap (NB-3) is the one place where a *specified test*
lacks a *specified harness*.

### Q15. Can the implementation backlog be created without redesigning the system?

**Answer: Yes, once the blocking decisions are made.** The phase documents are detailed enough to break into
precise issues (each phase lists migrations, RPCs, events, schema changes, and tests); the dependency register
gives the ordering; the sequence document gives per-phase boundaries and exit criteria. What the backlog
cannot do yet is *start*: it needs Gate 1 approval (#28), Gates 2–4 approval, the 9 Phase-2-blocking Gate 2–4
decisions (CORRECTED from 8: G2-OD-4 is blocking), the remaining blocking Gate 1 ODs, the OD-6 fix authorization, and the NB-1–NB-4 resolutions.
Backlog creation itself is a later, separately authorized step — not this task, and no issues were created here.

## 2. Findings (consolidated from the security and reliability review)

| ID | Severity | Finding |
|---|---|---|
| F-5.1 / DEP-10 | Blocker (pre-tracked) | OD-6 dispatch-time `$secretRef` refusal does not exist; pre-Phase-2 fix needed |
| F-17.1 / DEP-00a | Blocker (pre-tracked, #28) | Exact Windows handle-delivery mechanism unspecified |
| #28-B2 / DEP-00b | Blocker (pre-tracked, #28) | R5 metadata inaccuracy in the five Gate 1 docs |
| NB-1 (F-8.1) | Major (new) | Relay worker dedup unproven — loop/retry-scoped Relay jobs may have to be refused in v1 |
| NB-3 (F-12.1) | Major (new) | Kill-test harness for the one-tx refactor unspecified |
| F-1.1 | Major | No engine-side caller identity today; privileged boundary rests on token + deny-lists |
| F-3.1 | Major | SoD depends on one chokepoint being called by every future decision path |
| F-7.1 | Major | 23 audit sites must move inside transactions; any miss leaves a gap |
| F-5.2 | Major | Secret scanner is heuristic; residual risk must stay qualified in release notes |
| NB-2 (F-11.1) | Minor (new) | Verdict record should carry `source` (`adapter` vs `operator`) |
| NB-4 (F-16.1) | Minor (new) | Migration-runner crash atomicity unspecified |
| F-4.1, F-5.3, F-6.1, F-9.1, F-10.1, F-13.1, F-14.1, F-17.2, F-1.2 | Minor | As listed in the security review §18 — each has a recorded mitigation and an owning phase |
| F-15.1, F-2.1, F-9.2 | Informational | As listed in the security review §18 |

**Counts:** 3 pre-tracked blockers + 2 new major blockers (NB-1, NB-3) + 4 other majors + 11 minors (incl. NB-2, NB-4) + 3 informational = **23 findings in total** (CORRECTED — the category arithmetic always totalled 23; the "22 findings" figure stated elsewhere in this programme was a miscount, and the security review §20 has been corrected to match). One canonical ID per finding; a finding tracked in several documents is counted once. No finding requires redesigning the architecture; the blockers require *decisions and one pre-Phase-2 fix*, not a new design.

## 3. What is NOT decided (and therefore not ready)

1. Gate 1 formal approval (issue #28 — two blockers).
2. Gates 2–4 approval (design complete, review pending; 13 decisions, 9 Phase-2-blocking — CORRECTED from 8: G2-OD-4 is blocking).
3. Gate 1 blocking ODs OD-1/2/4/5/6/10/11/12/13/14/15/16/17/18/19/22 (OD-20/OD-21 approved; OD-W1/OD-W2 approved in R6; OD-22 added by R7).
4. OD-6 fix authorization (separate fix, before Phase 2).
5. New blockers NB-2–NB-4 (for epic #29; NB-1 decided in R8, option (b)).
6. Phase-level decisions P3-OD-1–5, P4-OD-1–5, P5-OD-1–4, P6-OD-1–5, P7-OD-1–4 (23 items, 22 open after
   P4-OD-1's approval — CORRECTED from 22; most are not Phase-2-blocking and can be decided when their
   phase approaches, but they must not be forgotten — they are all listed in the open-decisions document).
7. Implementation authorization for any phase (none granted by this programme).
8. Architecture page update (issue #25, non-blocking follow-up): the page was last updated for Phase 1; the Gate 1 design work (R0–R6), Gates 2–4, Phase 2–7 design, consolidated correction, R6 and R7 have not been reflected on it, and no #25 progress comment has been posted for them. Owed once the design settles.

## 4. Verdict

**The complete Phase 2–final architecture design is finished and internally consistent. Implementation
readiness is BLOCKED on project-owner decisions — not on technical gaps.** The design answers all 15 review
questions; the blockers are approvals, decisions, one small pre-Phase-2 code fix (OD-6), and three newly found
items (NB-2–NB-4) that need owner decisions before implementation planning (NB-1 decided in R8, option (b)). No positive readiness verdict
(readiness *to implement*) is given, because material design decisions remain unresolved — exactly as the task
requires.

**Final status: `PHASE 2–LAST DESIGN BLOCKED — PROJECT OWNER DECISIONS REQUIRED`**

(Consolidated correction pass, 2026-12-04: the correction pass completed the B1–B6/M1–M6 design corrections
and the §6 decision/finding recounts, but it did not change this verdict — owner decisions and Gate 1's
#28 blockers still stand, so readiness remains BLOCKED on project-owner decisions, not on technical gaps.)

(R7 correction pass, 2026-12-04: R7 completed the three Phase 2–7 inconsistencies (catalogue v1/v2/v3,
retry taxonomy, Relay NB-1 capability), the Gate 1 Windows-transport completion, and the Phase 6 invoker
contract — but it changes no verdict. Gate 1's #28 blockers are resolved as a design matter (R6) and
technically completed (R7); what remains is the final Gate 1 review and the owner's explicit approval, plus
the 59 open decisions. An independent review (Qwen, 2026-12-05) agrees: the design is complete but not
implementation-authorized; its priority order is Gate 1 final review + approval, the NB-1 decision,
G-0a–G-0f closure, the blocking owner decisions, the architecture-page update (#25), and the deferred issue
queue. Readiness remains BLOCKED on project-owner decisions, not on technical gaps.)

(R8, 2026-12-05: NB-1 is DECIDED (owner decision, option (b)) — the Relay seed declares `relay.job.submit` `idempotencySupport: "none"` / `reconciliationSupport: "none"`, top-level only at maxAttempts 1, refused in loops and parallel branches. The R7 note above is superseded on two points: the open count is now 58 open / 6 decided-or-approved (64 total), not 59 open / 5 approved; and the NB-1 decision is no longer a pending priority. Readiness remains BLOCKED on project-owner decisions, not on technical gaps.)

This status means: design complete, consolidated review conducted, ready for the owner's architecture review —
and implementation must not start until the owner approves the architecture (gates + decisions) and separately
authorizes implementation, phase by phase. A READY status was not used because the task defines READY as
"ready for consolidated architecture review" while also requiring that review to be conducted here; the review
has been conducted and its verdict is that owner decisions are required before implementation. The design
itself is complete and is ready for the owner to review.

## 5. Recommended next steps (for the parent agent / project owner — not actions taken here)

1. Owner reviews the 11 documents (starting with this report + the open-decisions document).
2. Owner closes issue #28 (Gate 1) or records what remains.
3. Owner reviews + approves (or amends) Gates 2–4, deciding at least the 9 Phase-2-blocking ODs (CORRECTED from 8).
4. Owner decides the remaining blocking Gate 1 ODs and authorizes the OD-6 fix as a separate piece of work.
5. Owner decides NB-2–NB-4 (added as tasks to epic #29; NB-1 decided in R8, option (b)).
6. Owner approves the complete architecture (explicitly, as a decision — not by silence).
7. Only then: separately authorize the GitHub backlog creation, and separately authorize Phase 2 implementation.
8. Owner reviews the independent-review input recorded in R7 (NB-1 Option B recommendation; OD-22 abort-vs-warn decision point) and decides OD-22 (NB-1 decided in R8, option (b)).
9. Architecture page (issue #25) is updated for the Studio design work once the design settles (non-blocking follow-up; the page was last updated for Phase 1).

## 6. Confirmations

- No application source code was written or modified in this programme (only the 11 new `.md` documents
  under `docs/architecture/automation-studio/`).
- No database migration was run; no SQLite database was changed; no dependency was installed or updated;
  no package manifest or lockfile was changed; no runtime behaviour was changed.
- No existing Gate 1 document was modified; no existing Gate 2–4 document was modified. (CORRECTED by the
  consolidated correction pass, 2026-12-04: Gates 2–4 *were* corrected in that pass — B3/B4/M4 in Gate 2,
  B5 in Gate 3, B6 in Gate 4, plus the cross-gate report — as the brief authorized; and Gate 1's
  `gate-1-state-machine.md` received two minimal, explicitly flagged corrections required by the B5
  dependency (§1.1a `needs_intervention`, §8 rules 2a/2b). No other Gate 1 technical decision was
  rewritten, and Gate 1 remains formally unapproved.)
- No GitHub issue was created (including no separate issue for the Gate 1 blockers — #28 already exists —
  and none for NB-1–NB-4, which are collected in the open-decisions document for epic #29).
- No commit, push, staging, or branch operation was performed. Working tree after this programme: the 11
  new documents, committed as `e580460` and pushed (the owner committed them during/after this programme —
  see §0; this programme committed nothing). Nothing staged.
- All 11 documents exist on disk with the expected content (verified by the file-write results + a final
  directory listing — see the final report).

## 7. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Architecture readiness report (initial) | 2026-12-04 | `8542131` | First consolidated review: 15 questions answered, findings classified, verdict BLOCKED on owner decisions (design complete, implementation not authorized). Design only; not approved. |
| Architecture readiness report (consolidated correction) | 2026-12-04 | `e580460` | Q1 catalogue "v2 in Phase 6" → v2 Phase 2 / v3 Phase 6; Q13 catalogue-v1/v2 → v1/v2/v3; §2 finding total stated as 23 (was miscounted as 22); §3 item 2 blocking count 8 → 9, item 6 phase decisions 22 → 23 (22 open after P4-OD-1 approval); §0/§6 "untracked"/"no Gate 2–4 modification" statements corrected to the committed state and the authorized Gate 2–4/Gate 1 corrections. Verdict unchanged: BLOCKED on owner decisions. Design only; not approved. |
| Architecture readiness report (R7 correction) | 2026-12-04 | `3a504c0` | Q4 dependency count 46 → 32 rows (the "46" was the ID range, not a row count). Q10 NB-1: independent review's Option B recommendation recorded (recommendation only; NB-1 stays open). §3 item 3 adds OD-22; item 8 adds the architecture-page (#25) follow-up. §4 records the R7 completion and the independent review's verdict (design complete, not implementation-authorized). §5 adds steps 8–9. Verdict unchanged: BLOCKED on owner decisions. Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Architecture readiness report (R8 correction) | 2026-12-05 | `54239a9` | Q10: NB-1 DECIDED (option (b)) — seed `"none"` / `"none"`, top-level only, refused in loops + parallel branches; §5 steps 5/8 updated (NB-1 decided; OD-22 still open). Design only; not approved; committed as `240a3bd`. Follow-up `b65e65d` (2026-12-05, ChatGPT R8 re-review): §3 item 5 and §4 corrected (NB-1 decided; three items need decisions); R8 note added (58 open / 6 decided-or-approved). |
