# Phase 2–Final — Consolidated Contract Matrix (Automation Studio)

> **Revision header**
> **Date:** 2026-12-04 · **Correction HEAD:** `e580460` ("Automation Studio Phase 2-7 complete architecture design", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. It is the single
> authoritative index for the 26 cross-document contracts of the Phase 2–7 design, created by the
> consolidated correction pass (issue #26) so that no contract is defined twice with slightly different
> wording. Where this matrix and a phase/gate document disagree, **this matrix governs** and the
> disagreeing document is in error — report it, do not silently follow either side.
> **Code baseline:** verified at `8542131`; commits `f15d1f9` and `e580460` are documentation-only
> (no `rust/`, `src/`, or `python-sdk/` change), so the verified baseline is unaffected.
> **Gate 1 status:** formally **UNAPPROVED**; its two closeout blockers remain tracked in issue #28.
> This matrix does not change Gate 1's approval status. Two minimal Gate 1 corrections were required
> by the Phase 2–7 dependency in §6 (B5) and are flagged in place in
> `gate-1-state-machine.md` (§1.1a, §8 rules 2a/2b); no other Gate 1 technical decision is rewritten here.

## 0. Filename mapping (brief names → actual files)

The correction brief used working names that differ from the repository in places. The mapping below is
authoritative; no document in the list was omitted.

| Brief name | Actual file in `docs/architecture/automation-studio/` |
|---|---|
| `gate-1-container-state-and-recovery.md` | `gate-1-container-state-and-recovery.md` |
| `gate-1-execution-state-schema.md` | `gate-1-execution-state-schema.md` |
| `gate-1-state-machine.md` | `gate-1-state-machine.md` |
| `gate-1-recovery-algorithm.md` | `gate-1-recovery-algorithm.md` |
| `gate-1-open-decisions.md` | `gate-1-open-decisions.md` |
| `cross-gate-consistency.md` | `gate-2-3-4-cross-gate-consistency.md` |
| `gate-2-side-effect-idempotency-and-reconciliation.md` | `gate-2-idempotency-reconciliation.md` |
| `gate-3-parallel-execution-contract.md` | `gate-3-parallel-execution.md` |
| `gate-4-secrets-and-expression-conformance.md` | `gate-4-secrets-expression-conformance.md` |
| `phase-2-architecture.md` … `phase-7-architecture.md` | Same names |
| `readiness-report.md` | `phase-2-to-final-architecture-readiness-report.md` |
| `dependency-register.md` | `phase-2-to-final-dependency-register.md` |
| `implementation-sequence.md` | `phase-2-to-final-implementation-sequence.md` |
| `phase-2-to-final-open-decisions.md` | Same name |
| `security-and-reliability-review.md` | `phase-2-to-final-security-and-reliability-review.md` |
| *(new in this correction pass)* | `phase-2-to-final-contract-matrix.md` (this file) |

## 1. The 26 contracts — one authoritative definition each

| # | Contract | Authoritative document | Dependent documents | Required invariant | Verification evidence |
|---|---|---|---|---|---|
| 1 | Catalogue versioning | §2 of this file; Gate 2 §2.2/§6.3; Phase 6 §5/§9 | Phase 2 §5/§7/§9, Phase 4 §5/§9, Phase 5 §2/§7, dependency register, implementation sequence | Versions immutable once published; never reuse a number for different content; definitions pin a version; runtime uses the pinned version; upgrades explicit + validated; unknown pinned version fails closed | Catalogue-version matrix (§2); Phase 7 migration matrix; editor pinning tests (Phase 5 §18) |
| 2 | Definition versioning | Phase 4 §5/§9 (versions immutable, update mints a new version); Phase 5 §2 FR-5.13 | Phase 2 §0/§17, Phase 6 §9, Phase 7 §9 | A version row is never mutated; an update mints a new version; `expectedVersion` refuses stale writes | Stale-write tests; upgrade matrix |
| 3 | Publication and enablement | Phase 4 §2 FR-4.6, §5, §17 | Phase 2 §10, Phase 5 §2 FR-5.10, Phase 6 §10/§12, implementation sequence | Publishing requires a bound successful simulation of the exact bytes; enabling requires a published version; disabling is always allowed | Publish-gate tests (Phase 4 §18); enable-gate tests |
| 4 | Runtime version resolution | §3 of this file; Phase 4 §5/§17 | Phase 2 §5/§10/§14, Phase 6 §5/§10 (schedules pin published versions), Phase 7 §14 | Execution uses exactly one immutable, validated, published version; a draft never executes merely because it is latest; missing/invalid/ambiguous published version fails closed | Version-resolution matrix (§3); Phase 7 published-version execution tests |
| 5 | Adapter operation identity | Gate 2 §2.1 | Phase 2 §5/§9, Phase 3 §5/§9, Phase 6 §5/§16 | One stable `logical_operation_id` (UUID v4) per logical node execution, minted once at lock, stable across retries/restarts/lease expirations | Gate 2 A1, A6; Phase 7 dedup re-run |
| 6 | Request authentication and deduplication | §4 of this file; Gate 2 §2.3 (corrected) | Phase 2 §5, Phase 6 §16, security review §8 | Authentication, envelope verification, expiry, caller identity, capability and plan checks all precede any deduplication-result disclosure; a changed request never inherits an earlier result | Request-processing sequence + threat matrix (§4); Gate 2 A4 |
| 7 | Adapter outcome classifications | §5 of this file; Gate 2 §2.3/§3 (corrected) | Phase 2 §5/§14, Gate 3 §5, Phase 7 §14/§18 | Seven-way taxonomy (`received`, `in_progress`, `succeeded`, `failed_no_effect`, `partial_effect`, `uncertain`, `reconciliation_required`); only a proven no-effect outcome may auto-retry; a timeout is never proof of no effect; exactly-once external execution is never claimed | State-transition + retry-eligibility tables (§5); Gate 2 A2/A6/A8; kill-tests |
| 8 | Retry eligibility | §5 of this file; Gate 2 §2.3/§2.4 | Phase 2 §2 FR-2.7, §14; Gate 3 §5 | Only `failed_no_effect` auto-retries (same id, same canonical hash); `partial_effect`/`uncertain`/`reconciliation_required` never auto-retry; `succeeded` returns the stored outcome, never re-executes | Retry-eligibility table (§5); Gate 2 A6 |
| 9 | Stale `in_progress` recovery | §5 of this file; Gate 2 §5 | Phase 2 §14, Gate 3 §5.1/§5.4, recovery algorithm (Gate 1 doc D §3, read with Gate 2 §5), implementation sequence, Phase 7 §14 | No record stays `in_progress` indefinitely; staleness detected by lease expiry + backoff cap; previous owner fenced; duplicate dispatch prevented by stable id + adapter dedup; unresolved outcomes go to reconciliation, never to assumption | Crash/recovery scenarios (§5); kill-test harness (NB-3); Phase 7 recovery suite |
| 10 | Reconciliation | Gate 2 §4 | Phase 2 §2 FR-2.12/§5/§10, Gate 3 §3.3/§5.2, Phase 7 §14 | Query/record split from apply (G2-OD-2); only `workflow.reconcile`, `advance_instance` applying a recorded verdict, or `checkStep` may transition an `uncertain` node; verdicts are records, not statuses; verdicts carry `evidence_source` (`adapter` vs `operator`) | Gate 2 A2/A3/A8; verdict-source audit checks |
| 11 | Relay concurrency-slot ownership and release | §8.4 of this file; Gate 2 §5.2/§8 G2-OD-4 (corrected: HOLD) | Phase 2 §16, cross-gate consistency §8, dependency register §8, open decisions §2 | A slot is HELD while its job is `uncertain` (conservative rule); release happens only on node resolution or by an explicit, authorized, audited operator release; slots are recomputed from durable rows after a crash | Slot-hold tests (Gate 2 A2 corrected); Phase 7 concurrency tests |
| 12 | Parallel branch lifecycle | Gate 3 §2/§3/§5; §6 of this file | Phase 2 §2 FR-2.4/§5, cross-gate consistency §2 | Interleaved, never concurrent; one row per branch + one row per branch step; branch status derived from step rows; completed branches never re-executed | Gate 3 A1–A7; Phase 7 parallel re-run |
| 13 | `failFast` behavior | Gate 3 §3.1–§3.3 (corrected); §6 of this file | Phase 2 §5, cross-gate consistency §2/§5 C-4 (corrected) | `failFast: true`: parent node fails once all non-`uncertain` branches are terminal; the *instance* does not proceed to compensation while any branch is `uncertain` (phase `needs_intervention`). `failFast: false`: join suspended until every branch resolves | Lifecycle matrix (§6); Gate 3 A1/A5 |
| 14 | Parent and child terminal states | Gate 1 state-machine §1/§8 (rules 2/2a/2b); Gate 3 §3.1 | Phase 2 §14, Phase 3 §14, Phase 7 §14 | A terminal parent/instance is never silently reopened; forward execution never restarts on a terminal instance; the only terminal-instance writes are the enumerated compensation (2a) and resolution-only (2b) transitions | Terminal-state tests; Phase 7 audit-of-the-audit |
| 15 | Compensation | Gate 1 state-machine §6; Phase 2 §2 FR-2.9/§5 | Gate 3 §3/§5, Phase 7 §14 | Failed-first (OD-12); waiting compensation prohibited (OD-20, approved); compensation never runs against an assumed outcome — it waits in phase `needs_intervention` while any node is `uncertain`/`state-check`; compensation is not a rollback guarantee | Lifecycle matrix (§6); Gate 5 tests; Phase 7 compensation tests |
| 16 | Late reconciliation | §6 of this file; Gate 3 §3.1/§5.2 | Phase 2 §14, Gate 2 §4 | A late verdict for a non-terminal instance resolves through the needs_intervention gate; a verdict for a terminal instance/phase is refused, audited (`LATE_RECONCILIATION_REFUSED_TERMINAL`), and visible in verdict history — it never changes a terminal outcome; remediation, if needed, is a new operator-started workflow, never a reopening | Late-reconciliation scenarios (§6); audit checks |
| 17 | Secret-data policy | §7 of this file; Gate 4 §1 (corrected) | Phases 2–7 (see §7 matrix rows), security review §5/§6 | Structured restrictions are the primary boundary; the scanner is one control, never the guarantee; resolved values never enter the 20 paths in §7; prohibited content is rejected, never redacted; errors carry codes + field paths only | Data-flow matrix (§7); Gate 4 A2–A4; Phase 7 honesty pass |
| 18 | `$secretRef` support status | Gate 4 §1.2/§1.3 (corrected); §7 of this file | Phase 2 §5 (OD-6 fix), Phase 4 §15, Phase 5 §15 | **UNSUPPORTED as a v1 resolution capability.** The sanctioned shape may be stored (shape-validated at save) but is refused at dispatch with `UNRESOLVED_SECRET_REFERENCE` (OD-6 fix, pre-Phase-2, separately authorized). No engine or adapter resolution path exists in v1. Any future resolution needs its own design + approval | Gate 4 A3; OD-6 fix verification; Phase 7 honesty pass |
| 19 | Simulation output rejection | Gate 4 §1.3/§3.7 (corrected); Phase 4 §2 FR-4.9/§15 | Phase 2 §15, Phase 5 §2, Phase 7 §15 | Simulation output containing prohibited sensitive data is rejected with `OUTPUT_REJECTED` (same code and semantics as real outputs); no `"[REDACTED]"` masking in v1; simulation never exposes protected runtime data and never executes real actions | Disclosure tests (Phase 4 §18); Gate 4 A2/A4 |
| 20 | Human-task text protection | §8.1 of this file; Phase 3 §5/§9 (corrected) | Phase 2 §5, Gate 4 §1, Phase 7 §18 | `instructions` ≤ 4,000 chars, `note` ≤ 500 chars; secret-scanned at write, refused if secret-shaped; plain text only — never evaluated as expression/template/command; completion requires assignee or `workflow:manage`; create/complete audited with field paths + hashes, never values | Human-task security tests (Phase 3 §18, Phase 7 §18) |
| 21 | Invoker-token transport | §8.3 of this file; Phase 6 §5/§6 (corrected) | Phase 2 §6, dependency register DEP-25, Gate 1 §7.1 (maintenance-token analogue) | Dedicated per-launch token, separate pipe from the maintenance token, separate method (`workflow.tick`), separate permission (`workflow:invoke`), separate actor (`system:invoker`); POSIX fd 4; Windows explicit inherit list; 32-byte framing; close-after-read; fail-closed startup; never in env/CLI/logs/RPC responses | Invoker negative tests (Phase 6 §18); Phase 7 lifecycle tests |
| 22 | Maintenance-token transport | Gate 1 §7.1 (R5 Correction A, OD-21 APPROVED); Phase 2 §6 | Gate 2 §4.1, dependency register DEP-14/DEP-00a | Per-launch 32-byte CSPRNG token, inherited pipe (POSIX fd 3; Windows inherited handle via explicit inherit list), exactly one method (`workflow.recover`), exactly one permission (`workflow:recover`), actor `system:maintenance`; exact Windows startup-parameter spelling remains Gate 1 blocker #1 (#28-B1) — not resolved by this pass | Tick tests (Phase 2 §18); #28 closeout |
| 23 | Authorization and SoD | Phase 3 §12 (single chokepoint `check_approval_sod`); Phase 2 §12; Phase 4 §12; Phase 6 §12 | All phase docs §12; security review §1–§4 | Rust enforces every check; the renderer never authorizes; new permissions only where required, with owners/callers/enforcement points; SoD: starter ≠ approver, delegated executor ≠ approver, workflow cannot approve itself, timeout never approves | SoD matrix (Phase 3 §18, Phase 7 §12 re-run); per-method negative tests |
| 24 | Audit boundaries | Gate 1 OD-19; Phase 2 §13 | All phase docs §13; security review §7 | Hash-chained audit; every transition/verdict/classification/compensation step/tick pass writes its audit row inside the same transaction as the state change; fail-closed; unsafe content rejected before persistence, never redacted | Audit-of-the-audit (Phase 7 §5/§13); chain verification |
| 25 | Migration and upgrade behavior | §3 of this file (grandfathering); Phase 4 §17; Phase 7 §9/§17 | Dependency register §5, implementation sequence §2 | Migrations additive only; numbers revalidated at each phase start (v23 reserved for #9); no silent rewrites of historical definitions; downgrade = older code ignores new tables (documented, not automatic) | Migration matrix v22→v28 (Phase 7 §9); upgrade tests |
| 26 | Phase 7 exit criteria | Phase 7 §20 (corrected) | Readiness report §1 Q14/Q15; implementation sequence §2 Phase 7 | Phase 7 verifies the approved contracts from earlier phases; it introduces no new product feature; any genuinely new feature found is a separate backlog item requiring separate architecture review + authorization; no exit criterion passes without evidence | Evidence report (Phase 7 §2 FR-7.1); release approval |

## 2. Catalogue-version matrix (B1 — one global, immutable sequence)

Baseline verified in code: catalogue v1 exists (Phase 1, commit `229db2f`; `workflow_catalogue`,
`catalogueVersion: 1`; `current_catalogue_version()` refuses an unknown pinned version). No catalogue
v2 exists in code. The collision is resolved as follows — **v2 is Phase 2 / Gate 2, v3 is Phase 6**.
No document may assign either number to different content again.

| Version | Introducing phase / migration | Added capabilities / actions | Compatibility rules | Definition pinning behavior | Upgrade behavior | Runtime behavior when the version is unavailable |
|---|---|---|---|---|---|---|
| v1 | Phase 1 (done, `229db2f`) | 13 actions, 13 NEVER entries, 3 control waits, 4 trigger types, 9 expression operators, 4 Relay capabilities. No `idempotencySupport` / `reconciliationSupport` fields. | Existing definitions retain v1 semantics forever. An action without capability fields is treated as declaring `"none"` for both — a legacy definition is never assumed idempotent. | Definitions created under v1 pin `catalogueVersion: 1`. | Explicit, validated operation only (see below). | A definition pinning an unknown version is refused at load/validation (`catalogueVersion … is not known`, fail-closed, existing code behavior). |
| v2 | Phase 2 / Gate 2 (migration v25, proposed — revalidate number at implementation start) | Per-action `idempotencySupport` (`"logical-operation-id"` \| `"none"`) and `reconciliationSupport` (`"query-by-logical-operation-id"` \| `"none"`). Seed values: `relay.job.submit` declares both — NB-1 DECIDED (R8): the worker today does not dedupe by `logicalOperationId`, so this declaration is a design requirement, not implemented capability; the owner decided NB-1 option (b) (2026-12-05), so the seed declares `idempotencySupport: "none"` and `reconciliationSupport: "none"` instead (see Gate 2 §2.2); `notification.send` and local-only actions declare neither. `matches` and `changed` are seeded `supported: false` in v2 (G4-OD-1/G4-OD-3, unless the owner decides otherwise). No new actions. | v1 definitions are unaffected: their pinned v1 rows are retained and their actions keep v1 semantics. v2 adds fields; it changes no v1 action definition. | New definitions created after v25 use v2 (the current version at creation). Existing definitions keep their pinned version until an explicit upgrade. | Explicit upgrade only: the editor offers "upgrade catalogue version"; Rust re-validates every step against v2, reports added/removed/changed actions, and refuses if a step's action changed incompatibly or is absent. Step parameters are never silently rewritten. A successful upgrade mints a new definition version and clears `published_version` (the upgraded bytes must be re-simulated and re-published). | Same fail-closed rule as v1: unknown/unavailable pinned version → definition load and execution refused. A v2 definition on an engine that only knows v1 (downgrade) is refused, not silently executed under v1 semantics. |
| v3 | Phase 6 (migration v28, proposed — revalidate number at implementation start) | Two new actions, each version 1: `cmdb.ci.list` (read-only; `itsm.cmdb:read`) and `itsm.incident.create` (`itsm.incident:write`; per-instance cap 10, per-schedule cap 100/day — see §8.6). Simulation behaviours for both. No changes to v1/v2 action definitions. | v1 and v2 definitions are unaffected; their pinned rows are retained. A v2 definition cannot use the new actions until it is explicitly upgraded to v3. | New definitions created after v28 use v3. Existing definitions keep their pinned version until an explicit upgrade (same operation as v1→v2). | Same explicit, validated upgrade operation as v1→v2; same re-simulation + re-publication requirement. | Same fail-closed rule. |

Rules (binding on every phase): (1) versions are immutable once published; (2) a version number is never
reused for different content; (3) every definition pins its catalogue version; (4) runtime validation and
execution use the pinned version; (5) existing definitions retain their original catalogue semantics;
(6) new definitions use the current catalogue version; (7) catalogue upgrades are explicit, validated
operations; (8) upgrading a definition never silently alters an already-published version (it mints a new
version and clears `published_version`); (9) a missing or unsupported pinned catalogue version fails
closed; (10) there is no automatic catalogue migration as an undocumented side effect (no lazy upgrade on
open, load, or execution).

## 3. Definition-version resolution matrix (B2 — one contract for every execution entry point)

**Authoritative rule.** Execution must use an immutable, validated, published version. A draft must never
execute merely because it is the latest version. The engine enforces this, not the renderer. The execution
record (`workflow_instances` row) persists the exact `definition_id`, `definition_version`,
`catalogue_version`, `content_hash`, and `interpreter_version` selected. The trigger event and the execution
record retain `definition_id`, `definition_version`, and `trigger_event_id`, so any run can be explained
after the fact. A missing, invalid, or ambiguous published version fails closed — there is no silent
fallback to the latest draft, and no silent fallback to any other version.

| Execution entry point | Resolution procedure (engine-side, in order) | If the published version is missing / invalid / ambiguous |
|---|---|---|
| (1) Manual start (`workflow.start`) | Load the definition by id → read `published_version` → load exactly that version row → validate its bytes (secret scan, NEVER list, limits, pinned catalogue version known) → start the instance pinned to that version. | Refuse with `DEFINITION_NOT_PUBLISHED` (never published) or `VALIDATION_FAILED` (published bytes no longer validate). No draft is substituted. |
| (2) Event-triggered start (outbox consumer `apply_event`, ECA `workflow.start`) | Same as (1), with the trigger event carrying `definition_id` + `trigger_event_id` for dedup. The event does not name a version: the engine resolves the published version at fire time, so an event arriving after a re-publish runs the newly published version — and the execution record states which version that was. | Same refusals as (1); the trigger is recorded as skipped-refused (audited), not retried as a different version. |
| (3) Scheduled start (Phase 6 invoker / schedule fire) | The schedule pins an exact `(definition_id, definition_version)`; the engine checks that the pinned version **is** the currently published version and that the definition is enabled — then starts exactly the pinned version. A schedule may only be created against a published version. | If the pinned version is not (or is no longer) the published version, or the definition is disabled, firing is skipped and audited (`SCHEDULE_DEFINITION_NOT_PUBLISHED` / `SCHEDULE_DEFINITION_DISABLED`); the schedule is never auto-repointed to a newer draft or version. |
| (4) Internal / system-initiated start (timer firing resuming a waiting node, signal delivery, `workflow.resume_compensation`, approval decision resuming a node) | No new version is resolved: the instance already pins its definition version from its start (recorded on the instance row). The resuming path re-loads the pinned version row and re-validates it; it never re-resolves "latest" or "published". | If the pinned version row is unavailable or corrupt, the resume is refused (`DEFINITION_UNAVAILABLE`), the instance is classified for operator intervention, and nothing executes. Recovery never starts execution. |
| (5) Existing enabled definitions upgraded from the pre-publication model | Grandfathering procedure below (migration v27). After grandfathering, the definition has a real `published_version` and follows rows (1)–(4). | See grandfathering steps 2/5: an invalid or unreconstructable legacy version disables the definition instead of inventing a version. |
| (6) Definitions never published | Start is refused (`DEFINITION_NOT_PUBLISHED`) at every entry point. A never-published definition can be simulated and edited, never executed. | — (the refusal is the behavior) |
| (7) Definitions with a newer draft after publication | The draft is invisible to every entry point. Execution uses the published version; the draft's existence changes nothing about resolution. The editor shows the draft/published split explicitly. | If the published version row itself is missing (data corruption), fail closed — do not fall back to the draft. |
| (8) Definitions whose published version is disabled, withdrawn, or unavailable | Disabled: starts refused; in-flight instances keep running their pinned version. Withdrawn (Admin clears `published_version` — an explicit, audited unpublish operation): starts refused until re-published. Unavailable (row corrupt/missing): starts refused (`DEFINITION_UNAVAILABLE`); in-flight instances are classified for operator intervention. | No fallback to a draft, to an older version, or to "latest". |

**Grandfathering procedure (deterministic upgrade for pre-publication enabled definitions, migration v27).**
Performed once, as an explicit, audited migration step — not lazily on first use: (1) For each definition
with `enabled = 1` and `published_version IS NULL`, record a grandfather record (`definition_id`,
`legacy_version` = the currently enabled version number, `content_hash` of that version's stored bytes,
`catalogue_version` pinned by that version, `grandfathered_at`). (2) Validate the legacy version's stored
bytes with current validation (secret scan, NEVER list, limits, pinned catalogue version known). If
validation fails, set `enabled = 0`, audit the disablement with the failure reason, and surface the
definition to an operator — it cannot execute until its author fixes it, simulates it, and publishes it.
(3) If validation passes, set `published_version = legacy_version` without minting a new version and
without changing a byte; mark `grandfathered = 1` on the definition row; audit
`workflow.definition.grandfathered` with version + hash + actor `system:migration`. (4) No operator action
is required for a *valid* legacy version to be grandfathered, but the operation is a recorded migration
step, not a silent side effect: it appears in the migration guide and the audit log, and an operator may
instead simulate + publish before the upgrade. (5) If the original executable content cannot be
reconstructed (corrupt/unparseable stored bytes, missing version row), do **not** invent a legacy version:
disable the definition, audit, and require author action. (6) After grandfathering, all later rules apply:
any new version requires simulation + publication; disabling then re-enabling requires a published version.
(P4-OD-2 — "keep running vs force re-publish" — remains an open owner decision on the *policy*; this
procedure is the design that implements the recommended "keep running" policy. If the owner chooses
"force re-publish", step (3) is replaced by disabling until published, and this matrix is updated.)

## 4. Adapter request-processing sequence and threat matrix (B3)

**Required order (binding, not illustrative).** The adapter applies these steps in this exact order, and
the engine's dispatch path mirrors them for the checks it owns. Logical-operation deduplication is step 9
— it never precedes authentication or authorization, and it never discloses a stored result to a caller
that has not passed steps 1–8.

1. Parse the request using strict size and format limits (oversized/malformed → refuse, no further work).
2. Authenticate and validate the request envelope.
3. Verify signature/HMAC or the applicable authenticity mechanism.
4. Validate expiry and freshness.
5. Validate the caller/group identity.
6. Validate capability authorization.
7. Validate the signed plan or approved operation context.
8. Validate the logical operation identity and request hash (canonical hash of the request body).
9. Consult the durable operation record (keyed by `logical_operation_id`).
10. Apply the documented duplicate-operation and nonce-replay rules (table below).
11. Execute only if this is a genuinely new, authorized operation.
12. Persist and return a result only according to the durable outcome contract (§5).

**Duplicate-operation exception (the only way a stored result is returned).** A known, authenticated,
authorized logical operation may retrieve its existing durable outcome: the caller must have passed steps
1–8 for *that* operation (same caller/group, same capability, same signed plan context), the canonical
request hash must match the hash recorded with the operation, and the stored outcome is returned verbatim
with a `duplicate: true` marker through the same authenticated channel. The stored result is never
returned to a caller that fails any of steps 1–8, and an error for such a caller must not reveal whether
the operation exists (generic refusal, no existence oracle).

| Case | Handling |
|---|---|
| Same logical operation, same canonical request hash | Return the stored durable outcome (or `in_progress` status if still running); never re-execute. |
| Same logical operation, different request hash | Refuse with a mismatch error (`OPERATION_REQUEST_MISMATCH`); do not execute; do not return the earlier result. An id must never be reused for a different request. |
| New logical operation | Proceed to step 11 (execute), recording `received` → `in_progress` before starting the effect. |
| Replayed nonce for a known operation | Handled by the dedup path (steps 9–10): the known operation id is recognised first, so the nonce check must never fire for it; return the stored outcome/status. (This is the fix for issue #24 at the effect level; it does not fix the ack protocol, issue #23.) |
| Replayed nonce for an unknown operation | Refuse with `NONCE_REPLAY`; no execution; no information about any other operation. |
| Invalid or expired envelope | Refuse at steps 2–4, before any dedup lookup; no existence information is disclosed. |
| Unauthorized caller | Refuse at steps 5–7, before any dedup lookup; no existence information is disclosed. |

**Threat-oriented test matrix (all must be tests, not narratives).**

| # | Scenario | Expected result |
|---|---|---|
| T-1 | Unauthenticated duplicate request (valid `logical_operation_id` of a succeeded operation, no/invalid signature) | Refused at step 3; the stored outcome is not returned; the error does not confirm the operation exists. |
| T-2 | Unauthorized duplicate request (authenticated caller, wrong group / lacking capability, same id + hash) | Refused at steps 5–6; the stored outcome is not returned. |
| T-3 | Modified payload (same id, different canonical hash) | Refused with `OPERATION_REQUEST_MISMATCH`; no execution; earlier result not returned. |
| T-4 | Expired envelope (valid signature, past expiry, known id) | Refused at step 4; no dedup lookup; no outcome returned. |
| T-5 | Nonce replay, known operation | Dedup path returns the stored outcome/status; no second execution; no nonce-replay error. |
| T-6 | Nonce replay, unknown operation | Refused with `NONCE_REPLAY`; no execution. |
| T-7 | Legitimate retry (same id + hash, adapter record `failed_no_effect`) | Re-executed once with the same id; record overwritten with the new outcome (§5). |
| T-8 | Legitimate retry (same id + hash, adapter record `succeeded`) | Stored outcome returned verbatim; the effect is applied exactly once. |
| T-9 | Forged `actor`/`principal` fields claiming a privileged caller | Ignored; authentication rests on the envelope + token, never on caller-supplied identity fields. |

## 5. Adapter outcome taxonomy, retry eligibility, and crash recovery (B4)

**Outcome taxonomy (adapter logical-operation record).** This replaces Gate 2 §2.3's four states
(`received | in_progress | succeeded | failed`): `failed` is split, and `uncertain` /
`reconciliation_required` are added. The node statuses (Gate 1 vocabulary: `pending`/`running`/`completed`/
`failed`/`uncertain`/`state-check`/…) are unchanged — this taxonomy is the *adapter operation* outcome,
recorded on the adapter's durable logical-operation record and mirrored on the node row for reconciliation.

| Outcome | Meaning | Who may assign it | Evidence required |
|---|---|---|---|
| `received` (= `not_started`) | Record created; the effect has not started. | Adapter, on first receipt. | Durable record creation with id + canonical request hash. |
| `in_progress` | The effect has started; no terminal outcome yet. | Adapter, before starting the effect. | Record written `in_progress` **before** the effect starts (never after). |
| `succeeded` | The effect applied; outcome reference held. | Adapter, on confirmed success. | External confirmation + outcome/evidence reference. |
| `failed_no_effect` | The effect provably did not happen. | Adapter only. | Proof of no effect: either the failure occurred before any external call (e.g. pre-flight validation failed, with the failing check recorded), or the external system confirms no change for this operation. An assumption is not evidence. |
| `partial_effect` | Part of the effect applied; the result is incomplete. | Adapter only. | Evidence of which parts applied and which did not (per-part outcome refs where available). |
| `uncertain` | The outcome is unknown — timeout, crash, or partition with no confirmation. | Adapter or engine (recovery classification). | The *absence* of evidence after the lease expired / the query failed. A timeout is never proof of no effect; a crash is never proof the operation did not happen. |
| `reconciliation_required` | The outcome needs a human: auto-reconciliation is exhausted or the outcome is `partial_effect` needing remediation. | Engine (when auto-reconciliation exhausts: backoff cap reached, unknown id, adapter unreachable) or operator escalation. | The exhausted query history (attempts + backoff) or the `partial_effect` evidence. |

**State-transition table (adapter record).** `received → in_progress → succeeded | failed_no_effect |
partial_effect | uncertain`; `in_progress → uncertain` on lease expiry / crash classification;
`uncertain → succeeded | failed_no_effect | partial_effect` only via a reconciliation verdict with evidence;
`uncertain → reconciliation_required` when auto-reconciliation exhausts; `failed_no_effect → in_progress`
on an authorized retry (same id, same hash); `succeeded` is terminal (never re-executed, only returned);
`partial_effect` never transitions by retry — only by a verdict. A transition with no evidence is refused.

**Retry eligibility table.**

| Outcome | Automatic retry? | Manual / operator path | Duplicate prevention |
|---|---|---|---|
| `received` | Yes — dispatch may proceed (nothing has run). | — | Stable id minted at lock; adapter record created once. |
| `in_progress` | No — wait; never duplicate-dispatch. | Operator may query status only. | Re-delivery returns `in_progress` status (dedup path). |
| `succeeded` | No — return the stored outcome. | None needed. | Stored outcome returned verbatim; effect applied once. |
| `failed_no_effect` | **Yes — the only outcome that may auto-retry** (same id, same canonical hash; attempt budget still applies). | Operator `retry` via `checkStep` also permitted. | Same `logical_operation_id`; adapter re-executes and overwrites the record. |
| `partial_effect` | **No — never auto-retried.** | Reconciliation → operator verdict; remediation is operator-directed. | Re-delivery returns the recorded partial evidence, never re-executes. |
| `uncertain` | **No — never auto-retried.** | Reconciliation (§4 of Gate 2) or `checkStep`. | Re-delivery returns `uncertain` status; only a verdict resolves it. |
| `reconciliation_required` | **No.** | Operator intervention only (`workflow.reconcile` / `checkStep`). | As `uncertain`, plus the operator-release path for slots (§8.4). |

**Idempotency keys.** If the external system supports an idempotency key, the adapter must send the
`logical_operation_id` as that key on every attempt (including retries) and retain the key→outcome mapping
for at least the reconciliation window (until the node is terminal *and* the verdict is recorded, and no
less than 7 days after terminal — the retention floor is a design value for the implementation plan to
confirm against the adapter's store). If the external system does not support idempotency, that limitation
is documented explicitly per action in the catalogue entry (`idempotencySupport: "none"` + a `supportNote`
naming the limitation), the action is refused in retryable scopes (Gate 2 §2.4), and exactly-once execution
is never promised for it. **Exactly-once execution across independent external systems and SQLite is never
claimed** — the guarantee is at-least-once delivery with idempotent effect plus reconciliation.

**Crash recovery contract for `in_progress` adapter records (M5 — reflected in Phase 2 §14, Gate 2 §5,
Gate 3 §5, the implementation sequence, and Phase 7 §14).** No record is left indefinitely in
`in_progress`: (1) *Staleness detection* — engine side: the node lease (300 s) has expired and the owning
process is gone; adapter side: the record has had no update within the adapter's own operation timeout,
and the engine's reconciliation backoff (60 s → 5 min → capped at 1 h, Gate 2 §4.1) has elapsed without a
successful query. (2) *Fencing the previous owner* — a new claim bumps `owner_generation`; the previous
owner's outcome writes are refused (`STALE_FENCE_REJECTED`), audited, never retried, never forced. The
adapter likewise fences by `logical_operation_id`: a re-delivery from a stale owner is answered from the
durable record, never executed twice. (3) *Querying external status* — if the adapter declares
`reconciliationSupport`, the reconciler queries by `logical_operation_id`. (4) *Evidence to declare
success* — adapter confirmation that the effect applied, with an outcome reference. *Evidence to declare
no effect* — adapter confirmation that no record of the operation exists **and** the adapter's store is
authoritative for that window, or pre-dispatch failure evidence. Anything less is not evidence.
(5) *When to mark `uncertain`* — whenever the query times out, the adapter is unreachable, or the evidence
is insufficient; the node stays `uncertain` and the record stays `uncertain`. (6) *When to require operator
intervention* — backoff cap reached, unknown operation id, `partial_effect`, or repeated query failure:
the record becomes `reconciliation_required` and the instance surfaces it (Phase 2 run view). (7) *Duplicate
dispatch prevention during reconciliation* — the reconciler never dispatches; it only queries. A
re-delivery during reconciliation is answered from the durable record. (8) *Audit* — every classification
change, query attempt, verdict, and operator action is audited with actor + evidence reference in the same
transaction as the transition it causes (OD-19).

**Crash/recovery scenarios (each is a Phase 7 kill-test, not a narrative).**

| # | Scenario | Expected durable result |
|---|---|---|
| R-1 | Crash after lock, before the external request (durable: `running`, stale lease) | Node → `uncertain` (external-effect action) or `state-check`; never blind-retried; adapter record `received`/`in_progress` reconciled by query. |
| R-2 | Crash during the external request | As R-1. The engine cannot distinguish R-1 from R-2 from durable state alone — the classification is identical by design. |
| R-3 | Crash after external success, before the outcome transaction | Node → `uncertain`; reconciliation query returns `succeeded` with the outcome ref; node → `completed`; the job is never re-dispatched. |
| R-4 | Crash mid-outcome-transaction | Transaction rolls back; node → `uncertain` on next recovery; same as R-3. |
| R-5 | Adapter crash after applying the effect, before persisting its record | Adapter restarts with no record: the reconciliation query answers "unknown operation id" → node stays `uncertain` → `reconciliation_required`; only `checkStep` resolves it. The engine never assumes the effect did not happen. |
| R-6 | Engine crash while a node is `in_progress` at the adapter (adapter still running) | Adapter record stays `in_progress`; the engine fences the previous owner, queries, receives `external_in_progress`, extends the lease (Gate 2 §4.1), and waits. No duplicate dispatch. |
| R-7 | Stale `in_progress` with no adapter update beyond the backoff cap (1 h) | Record → `reconciliation_required`; operator-visible alert + audit; the slot stays held (§8.4) until resolution or an explicit operator release. |
| R-8 | `partial_effect` discovered by reconciliation | Node → `uncertain` + `reconciliation_required`; never auto-retried; operator-directed remediation only. |

## 6. Parallel failure, compensation, and late-reconciliation lifecycle (B5)

**The coherent contract (replaces Gate 3 §3.1/§3.3's previous reading and Phase 2 §2 FR-2.9's silence on
the point).** The previous recommendation — "the parent fails without waiting and the uncertain branch
reconciles independently afterwards, while instance failure starts compensation" — is withdrawn as
incoherent: it lets compensation run against an unknown external state. The corrected contract is:

1. The parent parallel node still fails without waiting for an `uncertain` branch under `failFast: true`
   (the join outcome is already determined by the failed branch; Gate 3 §3.1 is unchanged on the *join*).
2. The *instance* failure transition (Gate 1 I-6, failed-first, OD-12 — unchanged) sets
   `compensation_phase = 'needs_intervention'` instead of `'running'`/`'not_started'` whenever one or more
   nodes are `uncertain` or `state-check` at failure time. Compensation does **not** start.
3. The `uncertain`/`state-check` nodes are resolved while the instance is `failed` through the
   resolution-only exception (Gate 1 §8 rule 2b, added by this correction pass): `workflow.reconcile` or
   `checkStep` may move such a node to `completed` or `failed` (verdict with evidence); `retry` is refused
   on a terminal instance — a forward step is never re-executed post-terminal. No advance, no timer firing,
   no signal consumption, no reopening.
4. When the last `uncertain`/`state-check` node resolves, `compensation_phase` moves
   `needs_intervention → pending` in the same transaction (audit + `molecule.workflow.compensation.unblocked`
   event). The operator then resumes compensation via `workflow.resume_compensation` or abandons it via
   `workflow.abandon_compensation` (Gate 1 I-12). Compensation itself is unchanged (failed-first order,
   OD-12; waiting compensation prohibited, OD-20).
5. The same gate applies to a `failed` instance whose compensation itself becomes uncertain: a compensation
   step classified `uncertain` moves the phase `running → needs_intervention`; resolution follows the same
   rule-2b path (compensation nodes were already resolvable via `checkStep` under rule 2a); on resolution of
   the last uncertain node the phase returns to `pending` for operator resume.
6. A `cancelled` instance keeps an `uncertain` branch `uncertain` until it resolves through the same
   rule-2b path (evidence only); its resolution is recorded for audit and cannot reopen the instance.
7. **Late reconciliation destination.** A verdict arriving for a node on an instance whose compensation phase
   is already terminal (`completed`/`partial`/`failed`/`abandoned`) is refused with
   `LATE_RECONCILIATION_REFUSED_TERMINAL`, audited with actor + node + verdict + reason, and visible in the
   node's verdict history via `workflow.describe`. It never changes the terminal outcome. If remediation is
   needed, the operator starts a new workflow instance (or acts manually) — a terminal instance is never
   reopened.

**Lifecycle matrix (same state names and transition rules in Gate 3, Phase 2, and the cross-gate document).**

| Scenario | Branch state(s) | Parent node | Instance / compensation_phase | Compensation | Late outcome destination |
|---|---|---|---|---|---|
| Normal branch success | All `completed` | `completed`; map holds all `output_ref`s | `completed` (when root completes) | Not started (`not_started`) | — |
| Definitive branch failure, `failFast: true`, no uncertain branch | One `failed`, others `cancelled` (pending/waiting) or `completed` (late, output discarded) | `failed` (`PARALLEL_BRANCH_FAILED`) | `failed` / `running` (or `not_started` if the compensation list is empty) | Starts (failed-first) | — |
| Definitive branch failure, `failFast: false`, no uncertain branch | All terminal; outputs retained incl. failed `error_code`s | `failed` | `failed` / `running` (or `not_started`) | Starts (failed-first) | — |
| Partial side effect (adapter `partial_effect`) | Branch `uncertain` + record `reconciliation_required` | Stays `running` (`failFast: false`) or `failed` (`failFast: true`, other branches terminal) | `failed` / `needs_intervention` if the instance failed; `running` if the join is still suspended | Waits (phase `needs_intervention`) or not started (join suspended) | Operator verdict → §6 steps 3–4 |
| Uncertain outcome, `failFast: true` | Branch `uncertain`; others terminal | `failed` without waiting | `failed` / `needs_intervention` | **Waits** until the branch resolves | Branch reconciles → `completed` (output recorded on its row, map entry `output_discarded: true`) or `failed`; then phase → `pending` |
| Uncertain outcome, `failFast: false` | Branch `uncertain` | `running` (join suspended) | `running` (join suspended) | Not started | Branch resolves → join evaluates → parent `completed`/`failed` |
| Compensation running | — | — | `failed` / `running` | Executing post-terminal | — |
| Compensation step becomes `uncertain` | — | — | `failed` / `needs_intervention` | **Pauses** until resolved | Resolution via rule 2a/2b → phase → `pending` → operator resume |
| Late reconciliation success (instance non-terminal or phase `needs_intervention`) | Branch `uncertain → completed` | Unchanged (never reopened) | Phase `needs_intervention → pending` when the last uncertain node resolves | Proceeds on the now-known state | Verdict + evidence on the node row + audit + `compensation.unblocked` event |
| Late reconciliation failure | Branch `uncertain → failed` | Unchanged | As above | Proceeds on the now-known state | Verdict + error code on the node row + audit |
| Operator intervention | Branch `uncertain` → `completed`/`failed` via `checkStep` (attestation, never `retry` on a terminal instance) | Unchanged | As above | Proceeds, or is abandoned by the operator | Operator identity + note audited; verdict `evidence_source: operator` |

**Invariants (binding):** (1) an uncertain branch is never treated as a confirmed failure; (2) an uncertain
external side effect is never ignored merely to complete the parent; (3) a terminal workflow state is never
silently reopened; (4) late reconciliation has a defined, auditable destination (table above); (5)
compensation never runs against an assumed outcome; (6) no implicit rollback guarantee is introduced —
compensation is a defined list of steps, not a rollback; (7) the engine preserves enough branch and operation
evidence (node rows, verdict history, `logical_operation_id`, audit chain) for an operator to determine what
actually happened. **What this does not assume:** a completed compensation means all external side effects
are undone — it means the defined compensation steps ran; effects that could not be confirmed remain visible
as `uncertain`/`reconciliation_required` evidence, never as silent success.

## 7. Secret-data policy and data-flow matrix (B6)

**The honest guarantee.** The system guarantees: (a) structured restrictions (§7 table) prevent plaintext
secret values from being authored into definitions wherever the value matches a known secret shape or a
secret-named key; (b) `$secretRef` values are never resolved inside the engine and any `$secretRef`
reaching dispatch is refused (contract 18); (c) values matching the scanner's high-precision rules are
refused at every persistence boundary in the table; (d) error, audit, and event payloads carry codes and
field paths, never values. The system does **not** guarantee detection of every possible secret: the scanner
is deliberately high-precision and low-recall — a short, unlabelled secret (e.g. a 12-char password with no
`password=` assignment) passes the scanner; non-string JSON values are never inspected by the string rules
(numbers/booleans/null cannot carry a credential string, but a secret split across an array of numbers, or
encoded to evade the rules, is outside what the scanner can see); a secret pasted into free text that
matches no rule passes the scanner. That residual risk is why layers (a) and (b) exist, and it must stay
qualified in the release notes (Phase 7 §15) — never described as "secrets cannot leak" without the
qualification. **The scanner is one control, never the primary security boundary.** The primary boundary is
structured: definitions may only carry references (contract 18); only allow-listed fields may carry text;
secret-shaped values are refused at save, dispatch, output, snapshot, audit, event, and simulation
boundaries; and no boundary redacts — prohibited content is refused (`ValidationFailed`,
`UNRESOLVED_SECRET_REFERENCE`, `OUTPUT_REJECTED`) with a safe error (code + field path only).

**Data-flow matrix** (source → processing boundary → permitted destination → prohibited destination →
enforcement). "Refuse" always means: reject the write/operation before persistence, with a safe error
carrying the error code + dotted field path only, never the value.

| # | Path | Source | Boundary / enforcement | Permitted destination | Prohibited destination |
|---|---|---|---|---|---|
| 1 | Workflow definitions | Author / import | Save-time `scan_json` (values-inclusive, recursive over nested objects/arrays; non-string scalars skipped by the string rules but their *keys* are checked); strict shape check for `$secretRef` (exactly one key, name 1–128 chars `[A-Za-z0-9_.-]`) | Sanctioned `{"$secretRef": "<name>"}` shape only, by name | Any plaintext secret value; malformed reference shapes |
| 2 | Definition parameters | Author / import / editor | Same as (1) at save; dispatch-time re-scan (OD-6 fix) covers params identically | Reference shapes; ordinary non-secret values | Secret-shaped values; `$secretRef` at dispatch (refused) |
| 3 | Runtime inputs | `workflow.start` caller / trigger | Inputs stored in the immutable `workflow_instance_inputs` table only after `scan_json`; refused if secret-shaped | Scanned inputs | Unscanned input persistence; secret values in inputs |
| 4 | Trigger-event payloads | Outbox consumer / ECA | Values-inclusive scan before the event is accepted as a trigger (G4-OD-4); a detected value refuses the trigger delivery (audited, no instance created) | Scanned payloads | Unscanned payloads reaching instance inputs |
| 5 | Expression evaluation | Engine evaluator | Evaluator takes only (condition, context) and returns a boolean; paths restricted to identifier segments; `error.*` exposes only `error.code` + `error.step` (no free-text message path); evaluated values are never persisted, only the branch taken + SHA-256 hash (OD-7 default) | Boolean decisions; branch-taken + value hash | Evaluated values in state; secret values as condition inputs |
| 6 | Condition evaluation / branch decisions | Engine evaluator | Branch-decision records store paths + SHA-256 hash, never values (OD-7 default: hash; full values only if OD-7 later decides otherwise *with* scanning) | Decision records (paths + hash) | Values, including values derived from a secret-bearing path |
| 7 | Loop variables | Loop materialisation | Loop items scanned identically to params at materialisation; a secret-shaped item refuses the iteration (`OUTPUT_REJECTED` / `VALIDATION_FAILED` as applicable); `$secretRef` in a loop item refused at dispatch | Scanned items | Secret-shaped items; `$secretRef` in items |
| 8 | Adapter requests | Engine dispatch | Dispatch envelope carries `logicalOperationId` + params; params re-scanned at dispatch (OD-6 fix); `$secretRef` refused; the reference *name* may travel to the adapter only as a handle — in v1 no resolution happens (contract 18) | Scanned params; operation id | Plaintext values; `$secretRef` reaching a handler |
| 9 | Adapter responses | Adapter → engine | Response scanned (`scan_json`) before persistence; truncate to 4,000 chars **first, then scan**; detection → `OUTPUT_REJECTED`, node fails, nothing persisted | Scanned, capped outputs | Secret-shaped output in any node row, snapshot, audit row, or event |
| 10 | Step outputs | Engine output write | Same as (9) — the output-write boundary | Scanned outputs | Unscanned output persistence |
| 11 | Workflow instance state | Snapshot derivation | Snapshot is derived from rows (Gate 1 OD-13) and scanned as a single JSON value before write; detection → `OUTPUT_REJECTED`, write refused, snapshot rebuilt from rows without the value | Derived, scanned snapshots | Secret values in `state_json` |
| 12 | Simulation inputs / outputs | `workflow.simulate` caller / stub runtime | Inputs scanned as (3); stub outputs scanned as (9); a simulation result containing prohibited data is **rejected** with `OUTPUT_REJECTED` — never masked with `"[REDACTED]"` (contract 19) | Scanned, labelled (`simulated: true`) results | Unscanned simulation data; masked-but-present values; simulation results presented as real evidence |
| 13 | Human-task instructions | Assigner / author | Plain text only; ≤ 4,000 chars; `scan_json`/`validate_audit_content` at write; refused if secret-shaped; never evaluated as expression/template/command (contract 20) | Scanned plain text | Secret values; executable content; evaluated templates |
| 14 | Human-task notes | Assignee / operator | ≤ 500 chars; scanned at write; refused if secret-shaped; audited with field path + hash, never value | Scanned notes | Secret values; un-scanned note persistence |
| 15 | Approval comments / free-text fields | Approver / operator / requester | Every free-text field that accepts workflow data (approval `reason`, `checkStep` note, reconciliation verdict note, cancel reason, all ≤ 500 chars) is scanned by `validate_audit_content` at write and refused (never redacted) if secret-shaped | Scanned, capped text | Secret values in any free-text field |
| 16 | Logs | Engine / workers | Ordinary logs carry codes + field paths + hashes only; no values; no `$secretRef` name accompanied by value material | Codes, paths, hashes | Values in any log line |
| 17 | Audit records | `Engine::audit` (fail-closed boundary, in-tx per OD-19) | `validate_audit_content` per field before insert; rejected rows refuse the transition (fail-closed); audit payloads carry actor + ids + codes + field paths, never values | Audited codes/paths/hashes | Values; rejected rows vanishing silently (the 176 `let _ =` call sites outside workflows remain a recorded limitation, F-5.3) |
| 18 | Events and outbox payloads | Engine event emission | Values-inclusive scan before enqueue (G4-OD-4); a detected value refuses the enqueue and fails the emitting transition visibly | Scanned payloads | Secret values in the outbox, Kafka, or any subscriber |
| 19 | Error messages | Every refusal path | Error codes only (`VALIDATION_FAILED`, `UNRESOLVED_SECRET_REFERENCE`, `OUTPUT_REJECTED`, …) + dotted field path; never the value, never the reference name together with value material | Codes + paths | Values echoed in errors, audit rows, events, or renderer responses |
| 20 | Export / import | Editor / SDK / file | Export emits exact stored bytes + catalogue version + an honesty note (a design artefact, not execution evidence); import is validated identically to authoring (format, schema version, catalogue compatibility, every action, references, permissions, limits, NEVER list, secret scan) and lands as draft/unpublished/disabled; imported metadata (e.g. an `author` field) is never trusted as authorization | Validated imports as drafts | Unvalidated imports; imports that execute automatically; trusted imported metadata |

**Size limits (enforced at every boundary above):** definition 256 KiB; step output detail 4,000 chars;
expression 4,000 chars serialized; approval/human-task/reconciliation notes 500 chars; human-task
instructions 4,000 chars; cancel reason 1–500 chars. **Non-string values:** nested objects and arrays are
recursed; strings are scanned; numbers/booleans/null are skipped by the string rules (they cannot carry a
credential string) — but a secret *encoded* to evade string rules (e.g. split across values) is a documented
residual risk, not a detected case. **Unclassifiable fields:** a field that cannot be classified safely is
refused, not admitted on a guess. **Safe errors:** every refusal returns the error code + dotted field path
only. **Tests:** Gate 4 A2–A4 + adversarial matrix §3 (misleading keys, nested secrets, error leakage, path
traversal, oversized expressions, malicious imports, simulation disclosure-as-rejection) prove enforcement;
Phase 7 re-runs them and adds the human-task, export/import, and free-text cases.

## 8. Remaining mandatory corrections (M1–M6) — consolidated rulings

### 8.1 M1 — Human-task free-text protection (Phase 3)

`workflow_human_tasks.instructions` (≤ 4,000 chars) and `.note` (≤ 500 chars): input-validated (plain text
only — no markup, no `{{ }}` templates, no step references, no expression evaluation); secret-scanned at
write and refused if secret-shaped; never used as an execution channel (the engine never evaluates,
substitutes, or dispatches human-task text; completion is a state transition only, performed by the assignee
or a `workflow:manage` holder through `workflow.humanTask.complete`); read requires `workflow:read`
(assignee sees their own tasks; queue visibility follows the approval-queue rules); write requires
`workflow:manage` at creation and assignee-or-`workflow:manage` at completion; create/complete/cancel are
audited (actor + task id + node path + field paths + hashes, never values); a refused write returns a safe
error (code + field path). Full rules live in Phase 3 §5/§9/§12/§13.

### 8.2 M2 — Phase 5 catalogue pinning

The editor always uses the catalogue version pinned by the definition being edited. New definition: the
current catalogue version. Existing definition: its pinned version (loaded via `workflow.catalog.get` with
the pinned version — the catalogue endpoint returns the pinned version's rows, not silently the latest).
Explicit upgrade: the pinned version changes only through the validated upgrade operation (§2). Unsupported
pinned version: the editor shows a clear unsupported state (banner + disabled save/publish) and prevents
invalid editing or publication. The palette, action selector, properties panel, structured editor, graph
editor, import, export, and validation all use the pinned version — no surface silently exposes new actions
to an older definition, and no upgrade silently rewrites existing step parameters. The visual graph editor
and the structured editor manipulate the same canonical definition through the shared editing-session store.
Full rules live in Phase 5 §2/§5/§7.

### 8.3 M3 — Phase 6 invoker-token transport (distinct from the maintenance token)

*Purpose and authority:* authorizes exactly one method, `workflow.tick`, from Electron main when no human
is present. It confers no approval, publishing, reconciliation, definition, or execution-design authority.
*Issuer:* Electron main, at engine spawn. *Recipient:* the Rust engine. *Scope:* per-launch — one token,
one engine process, one method, one permission (`workflow:invoke`, held only by the `system:invoker`
principal and granted to no human role). *Lifetime:* the engine process lifetime; rotation = re-spawn with
a fresh token; revocation = engine exit (the token dies with the process). *Replay prevention:* launch
scoping + invalidation on restart (bearer within one launch; no per-call nonce in v1 — the same stated
residual as the maintenance token, recorded, not guaranteed away). *Cleanup:* both pipe ends closed after
the single read; the token is never persisted, logged, returned in an RPC response, or included in an audit
row or event. *Child-process inheritance:* the token handle/fd is closed before the engine spawns any child
(including Python relay workers); relay spawns use close-on-exec / explicit inherit lists that exclude it;
the token is never in any child environment or command line. *Failure behavior:* engine startup aborts
fail-closed before any RPC is served if the token is missing, malformed, truncated, or unreadable; a tick
call without a valid token is refused and the denial is audited; there is no retry of delivery to the same
process and no fallback transport. *Audit:* tick-path rows use actor `system:invoker` (+ per-sub-step
counts). *Why the renderer or an ordinary HTTP caller cannot obtain it:* the token bytes never enter the
environment, command-line arguments, logs, or RPC responses; the renderer/preload never receives it; main's
IPC handler and the HTTP proxy deny `workflow.tick` by method name (403, no engine call); main is the sole
holder of the engine's stdio handles. *Why it cannot be the maintenance token:* one token, one method, one
permission — reusing the maintenance token for execution would widen a classify-only authority into an
execution authority (rejected in P6-OD-1).
*POSIX contract:* mirrors the maintenance-token contract (Gate 1 §7.1) on a **separate** pipe: stdin 0,
stdout 1, stderr 2, maintenance token fd 3, **invoker token fd 4**. Main mints 32 CSPRNG bytes, creates a
dedicated anonymous pipe (both ends close-on-exec), inherits the read end explicitly as fd 4, writes exactly
32 bytes once, closes the write end and its read-end copy after spawn; the engine reads fd 4 in a loop until
exactly 32 bytes accumulate (short/interrupted reads retried), then performs a bounded read expecting EOF
within the ONE 5-second handshake deadline that covers both token reads (fd 3 maintenance + fd 4 invoker)
and both EOF checks from the start of the handshake (monotonic clock, not reset per stage;
`TOKEN_READ_TIMEOUT` — R8 whole-handshake bound; R7 bounded only the token-read sequence) (extra bytes = malformed), closes fd 4 immediately after reading (before any spawn, before serving RPCs),
and retains the token in memory only.
*Windows contract (R8):* mirrors the maintenance-token Windows contract (Gate 1 §7.1, R6/R7/R8) on a
**separate** pipe, with its own two-line framing (see §8.3a below): main creates a dedicated anonymous pipe
via `CreatePipe` (both returned handles are initially inheritable — `CreatePipe` sets `HANDLE_FLAG_INHERIT`
on both; R7 correction); the parent MUST explicitly clear `HANDLE_FLAG_INHERIT` on the write handle with
`SetHandleInformation(hWrite, HANDLE_FLAG_INHERIT, 0)` and abort startup if clearing fails (an
optional-but-explicit call on the read handle, `SetHandleInformation(hRead, HANDLE_FLAG_INHERIT,
HANDLE_FLAG_INHERIT)`, is redundant but permitted — it must also abort if attempted and it fails). The allowlist is the complete inheritance boundary (R8): `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` names exactly `{hStdInput, hStdOutput, hStdError, hReadM, hReadI}` — the three stdio handles, listed AND assigned via `STARTUPINFO` with `STARTF_USESTDHANDLES`, plus the two token-pipe read handles — set with `UpdateProcThreadAttribute`, process created with `EXTENDED_STARTUPINFO_PRESENT`. The per-handle inheritance table is in Gate 1 §7.1 step 2 (Phase 2) and §8.3a (Phase 6): the token-pipe write handles are cleared and never listed; the stdio handles are set and listed — including stdout/stderr when they are pipe write ends (the "clear write ends" rule applies only to the token pipes, never to stdio). The handle identifier (a handle value only — never token bytes) is conveyed on the second bootstrap stdin line
`INVOKER-HANDLE:<value>` (see §8.3a); the engine reads the two bootstrap lines, exactly 32 bytes per token in a loop (short reads retried),
and verifies EOF for both pipes, all inside ONE 5-second handshake deadline from the start of the handshake (monotonic clock, not reset per stage; `TOKEN_READ_TIMEOUT` — §8.3a; R8 whole-handshake bound, reader-thread + `WaitForSingleObject` mechanism, full contract in Gate 1 §7.1), rejects extra bytes,
closes both handles immediately after reading (before any spawn, before serving RPCs), and retains each token
in memory only; relay/other children are spawned with `bInheritHandles=FALSE` or a restricted allowlist
excluding every handle inherited from the engine's own parent (universal grandchild rule, Gate 1 §7.1
step 7). *Implementation prerequisites (not invented here):* (a) RESOLVED in R7 as a design matter — the
startup-parameter spelling is fixed as the second bootstrap stdin line `INVOKER-HANDLE:<value>` (§8.3a);
the spelling is shared with Gate 1 blocker #1 (#28-B1), whose R6 resolution fixed the first line as
`HANDLE:<value>`; (b) Electron main's spawn path must support an explicit Windows handle-inherit list —
Node's `child_process` does not expose `STARTUPINFOEX` directly, so the implementation must prove the spawn
mechanism (a native addon via node-addon-api, or a small Rust helper binary) before Phase 6 implementation,
and that proof is a Phase 6 implementation prerequisite, not a design assumption.

### 8.3a Two-token startup framing (R7 — one deterministic scheme, Phase 6+ builds)

*Bootstrap lines (Windows):* line 1 `HANDLE:<value>` — the maintenance token handle (OD-W1, approved in R6 — UNCHANGED; the spelling `MAINTENANCE:<value>` proposed by one independent review was considered and NOT adopted, because it would rename the R6-approved line and reopen a settled owner decision). Line 2 `INVOKER-HANDLE:<value>` — the invoker token handle. Both lines are required on Windows in Phase 6+ builds; pre-Phase-6 engines require only line 1. *POSIX:* no bootstrap lines — the tokens arrive on fd 3 (maintenance) and fd 4 (invoker), two independent pipes; closing one cannot affect the other. *Parsing:* strict prefix parsing, bounded line length; JSON-RPC lines start with `{`, so a bootstrap line can never be confused with a JSON-RPC request; the engine consumes exactly the bootstrap lines before handing stdin to the JSON-RPC parser; duplicate, conflicting, or unrecognized bootstrap identifiers are rejected; missing identifiers fail closed. The bootstrap parser must not consume bytes belonging to the subsequent NDJSON stream (R8): it reads exactly the bootstrap line bytes — byte-at-a-time until `\n`, or a buffered reader handed intact to the JSON-RPC parser with its buffered bytes preserved; any bytes read past the end of a bootstrap line belong to the NDJSON stream and must be delivered to it, not discarded. *Handshake deadline (R8):* ONE 5-second deadline for the entire handshake — both bootstrap lines, both 32-byte token reads, both EOF checks — from the start of the handshake, monotonic clock, not reset per stage; mechanism: reader thread + `WaitForSingleObject` with the full cancellation contract (Gate 1 §7.1 step 4); expiry → `TOKEN_READ_TIMEOUT`. POSIX: the same one-deadline rule covers both token reads + both EOF checks (no bootstrap lines on POSIX). *Per-handle inheritance table (Phase 6, R8):* the allowlist is the complete inheritance boundary — stdio handles must be BOTH listed AND assigned via `STARTUPINFO` with `STARTF_USESTDHANDLES`.

| Handle | Role | `HANDLE_FLAG_INHERIT` | In allowlist? |
|---|---|---|---|
| `hStdInput` | Engine stdin (bootstrap lines + NDJSON JSON-RPC) | SET | Yes — assigned via `STARTUPINFO.hStdInput` with `STARTF_USESTDHANDLES` |
| `hStdOutput` | Engine stdout | SET | Yes — assigned via `STARTUPINFO.hStdOutput`; if it is a pipe write end (main captures engine output), it MUST be inherited — the "clear write ends" rule applies only to the token pipes, never to stdio |
| `hStdError` | Engine stderr | SET | Yes — assigned via `STARTUPINFO.hStdError`; same pipe-write-end note as stdout |
| `hReadM` | Maintenance token pipe read end | SET (already set by `CreatePipe`; optional-but-explicit call permitted) | Yes |
| `hReadI` | Invoker token pipe read end | SET (same) | Yes |
| `hWriteM` / `hWriteI` | Token pipe write ends | CLEARED (`SetHandleInformation`, abort on failure) | No — must never be inherited |

*Startup rule (ONE rule, adopted in R7 — the degraded-mode alternative is rejected below):* Phase 2 (current): only the maintenance token exists; missing/invalid → abort, no degraded mode. Phase 6: BOTH tokens required; missing either → abort. There is one startup path and no degraded mode to test; if either pipe fails, retry startup. *Failure table (Phase 6):* maintenance missing/invalid → abort; invoker missing/invalid → abort; both missing → abort; either short (< 32 bytes) → `TOKEN_SHORT_READ`; either extra bytes → `TOKEN_EXTRA_BYTES`; any stage of the handshake times out (whole handshake > 5 s) → `TOKEN_READ_TIMEOUT`; either handle invalid/non-pipe → `TOKEN_HANDLE_INVALID`; unexpected inherited handle → security defect, abort — detected parent-side (the parent verifies the allowlist before spawn; the child validates the named token handles; `GetProcessHandleCount` is diagnostic only, not proof — OD-22, the detect-and-alert alternative is an open owner decision point, see open-decisions §1). *Rejected alternative (recorded):* degraded maintenance-only mode — start with the maintenance token only, refuse all `workflow.invoke`, allow `workflow.recover` for manual reconciliation, log/audit `INVOKER_TOKEN_MISSING`. Rejected: it is a zombie engine that can recover but not execute; one startup path with no degraded modes is cheaper to test and to reason about. *Matched pair:* main and engine ship as a matched pair — a Phase 6 main never spawns a pre-Phase-6 engine expecting one token, and a Phase 6 engine never runs under a main that supplies one.

### 8.4 M4 — Relay concurrency-slot release on `uncertain` (conservative rule)

**Decision: HOLD the slot while its job is `uncertain`.** This reverses the previous recommendation
(release on `uncertain`, Gate 2 §8 G2-OD-4 A). Reasoning: an `uncertain` job's external operation may still
be running on the device/group. Releasing the slot lets another job start on the same group, exceeding the
designed 5-jobs-per-group concurrency bound and risking a conflicting operation against an effect whose
outcome is unknown. Holding is the safe failure mode; releasing is the convenient one. *Operational
consequences (documented, not hidden):* a group can wedge at 5 `uncertain` jobs — no new job in that group
starts until a slot frees. That wedge is surfaced, not silent: when a job has been `uncertain` without a
successful reconciliation query for the backoff cap (1 h), its record becomes `reconciliation_required`,
an operator-visible alert is raised, and the run view shows the blocked group. *Capacity recovery after a
crash:* slots are recomputed from durable `relay_jobs` rows at startup — `uncertain` rows hold their slots;
there is no in-memory-only slot state to lose. *Operator release:* an operator may release a slot without
resolving the node, only via the dedicated RPC `workflow.releaseRelaySlot` (`workflow:manage`; params
`instanceId`, `stepKey`, `reason` ≤ 500 chars, secret-scanned) — audited with actor + job + reason + the
explicit acknowledgement that the external operation may still be running; the node stays `uncertain` and
still requires reconciliation. (Releasing the slot never resolves the node, never authorizes a retry, and
never changes the outcome taxonomy.) *Resolution releases the slot* automatically in the same transaction
as the verdict (node → `completed`/`failed`). This decision is recorded identically in Gate 2 §5.2/§6.2/§8,
Phase 2 §16, the cross-gate consistency report §8, the dependency register §8, and the open-decisions
register §2. **G2-OD-4 is classified BLOCKING for Phase 2** (see §9): until the owner decides, Phase 2 is
not implementation-ready, because the slot rule determines whether parallel execution can over-subscribe a
group or wedge it.

### 8.5 M5 — `in_progress` crash recovery, reflected everywhere

The §5 crash-recovery contract is reflected in: Phase 2 §14 (failure handling and recovery) and §18 (Gate 2
A1–A8 + kill-tests at each Gate 2 crash point); Gate 2 §5 (crash-point matrix, corrected rows); Gate 3 §5.1
(branch classification per Gate 2 §5) and §5.4 rows P-1–P-7; the recovery algorithm (Gate 1 doc D §3 is read
with Gate 2 §5 as the adapter-level companion — no Gate 1 edit is needed for this item); the implementation
sequence §2 Phase 2 (kill-test harness NB-3 specified before implementation starts) and Phase 7 (recovery
kill-tests); and Phase 7 §14/§18 (stale `in_progress` recovery is an explicit acceptance test). It is not a
narrative-only recommendation anywhere.

### 8.6 M6 — Phase 6 incident-creation limits

`itsm.incident.create` is bounded by three caps, all enforced in Rust at dispatch and re-checked at runtime:
(1) **Per-instance cap: 10 incidents per workflow instance** — identical for manual, scheduled, and
event-triggered executions, because the risk is per-run spam. (2) **Per-schedule cap: 100 incidents per day
per schedule** — scheduled runs only; bounds a runaway schedule (10/instance × frequent firing). (3) The
existing loop/step caps (1,000 iterations, 5,000 steps/instance) remain as outer bounds. *Dedup:*
a retry of the same logical operation (same `logical_operation_id`) does not count twice — the adapter
returns the stored incident id. *Counting:* only successful creations consume the cap; a `failed_no_effect`
attempt does not; a `partial_effect` counts as one (conservative). *Cap reached:* the step fails with
`INCIDENT_CAP_EXCEEDED`, the instance follows the failure path (+ compensation); the cap hit is audited and
emitted as an event. *Configurability:* an Admin may configure a **lower** per-instance or per-schedule cap
(stored on the definition/schedule row, audited); raising a cap above the defaults requires a new owner
decision — it is not a runtime toggle. *Rationale:* 10 covers legitimate multi-incident workflows (raise one
incident per failing subsystem, a handful at most); 1,000 incidents from one run — reachable today under
loop caps alone — is incident spam and outage amplification, not a workflow. P6-OD-5's recommendation is
updated to this cap (it remains OPEN for owner decision).

## 9. Decision and finding reconciliation (brief §6)

**Decisions — recalculated from the actual rows (6.2, 6.5).** Phase 2–7 entries total **23**, not 22:
P3-OD-1–5 (5) + P4-OD-1–5 (5) + P5-OD-1–4 (4) + P6-OD-1–5 (5) + P7-OD-1–4 (4) = 23.

| Group | Open | Approved | Total |
|---|---|---|---|
| Gate 1 OD-1–OD-22 + OD-W1/W2 | 20 | 4 (OD-20, OD-21, OD-W1, OD-W2) | 24 |
| Gate 2 G2-OD-1–5 | 5 | 0 | 5 |
| Gate 3 G3-OD-1–4 | 4 | 0 | 4 |
| Gate 4 G4-OD-1–4 | 4 | 0 | 4 |
| Phase 2–7 P*-OD-* | 22 | 1 (P4-OD-1, see 6.1) | 23 |
| New blockers NB-1–NB-4 | 4 | 0 | 4 |
| **Total** | **59** | **5** | **64** |

**6.1 P4-OD-1 — APPROVED.** The simulation permission decision (`workflow:manage`) was already approved in
the authoritative Pre-Implementation Decision Record as OD-6 ("Decision: Require `workflow:manage`",
`~/workspace/mol-studio-decision-record-approved.md` §OD-6; also plan §23.2 OD-6). P4-OD-1 is therefore
marked **approved** in the open-decisions register and in Phase 4 §22, cited to that record, removed from
the unresolved-decision count, and is not put to the owner again. No repository evidence of a reversal was
found.
**Blocking counts (corrected).** Gate 2–4 Phase-2-blocking decisions are now **9 of 13**: G2-OD-1/2/3/4/5,
G3-OD-1/2, G4-OD-1/4. (Previously stated as 8: G2-OD-4 was misclassified non-blocking in three documents
while the cross-gate report and epic #29 called it blocking — resolved as BLOCKING per §8.4; and G2-OD-5's
"does not block" note in Gate 2 §8 contradicted the consolidated registers — resolved as blocking, because
the `workflow.reconcile` permission must be fixed before the RPC ships, and the role grants land in the
Phase 2 migration.)
**Recount (R7).** The Gate 1 group is now 24 rows (OD-1–OD-22 + OD-W1/W2): OD-W1 and OD-W2 (the two #28 blockers, approved by the owner in R6) were never counted, and OD-22 (unexpected inherited handle: abort vs warn) is added by R7 as open and Phase-2-blocking. New totals: **64 decisions, 59 open, 5 approved.** Findings total is unchanged at 23.

**Findings — recalculated from the actual records (6.3).** One consistent definition: a finding is one recorded defect, gap, or risk with a canonical ID; the same issue appearing in several documents is one
finding, cross-referenced by that ID. Canonical total: **23** = 3 pre-tracked blockers (F-5.1, F-17.1,
#28-B2) + 6 major (NB-1, NB-3, F-1.1, F-3.1, F-7.1, F-5.2) + 11 minor (NB-2, NB-4, F-4.1, F-5.3, F-6.1,
F-9.1, F-10.1, F-13.1, F-14.1, F-17.2, F-1.2) + 3 informational (F-15.1, F-2.1, F-9.2). The security and
reliability review's own register holds 22 security/reliability findings; the 23rd programme finding is
#28-B2 (R5 metadata integrity — a documentation-integrity finding, not a security finding), cross-referenced
there. The readiness report's previous "22 findings" (and its "3 + 2 + 4 + 11 + 3" category arithmetic
totalling 23) are corrected to 23 on this basis.
**6.4 G2-OD-4 — classification: BLOCKING, OWNER DECISION REQUIRED.** Evaluated on safety, not on
document agreement: unresolved slot semantics can permit unsafe parallel execution (releasing while the
external operation may still be running over-subscribes the group and risks conflicting device operations)
or unbounded resource retention (holding forever wedges the group). Either outcome affects safe execution,
so Phase 2 must not be represented as implementation-ready until the owner decides. The recommended
classification is BLOCKING in every document; it is labelled OWNER DECISION REQUIRED; no owner approval is
fabricated.

## 10. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Consolidated contract matrix (initial — correction pass) | 2026-12-04 | `e580460` | Single authoritative index for the 26 cross-document contracts; catalogue-version matrix (B1: v2 Phase 2, v3 Phase 6); version-resolution matrix + grandfathering (B2); request-processing sequence + threat matrix (B3); outcome taxonomy + retry/recovery (B4/M5); parallel/compensation/late-reconciliation lifecycle (B5); secret data-flow matrix (B6); M1–M6 rulings; decision/finding recount (61 decisions, 23 findings; P4-OD-1 approved; G2-OD-4 blocking). Design only; not approved; not implemented. |
| Consolidated contract matrix (R7 correction) | 2026-12-04 | `3a504c0` | §2 v2 row: NB-1 conditional on the `relay.job.submit` seed declaration. §5 shorthand `idempotent: true/false` → canonical `idempotencySupport`/`reconciliationSupport`. §8.3: POSIX 5 s bounded read; Windows contract rewritten with the SetHandleInformation correction; new §8.3a two-token startup framing (one strict rule, `HANDLE:` + `INVOKER-HANDLE:` lines, rejected degraded mode). §9 recount: 64 decisions (59 open + 5 approved) — OD-W1/OD-W2 counted, OD-22 added. Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Consolidated contract matrix (R8 correction) | 2026-12-05 | `54239a9` | §2 v2 row: NB-1 DECIDED (option (b)) — seed `"none"` / `"none"`. §8.3: Windows invoker allowlist completed to `{hStdInput, hStdOutput, hStdError, hReadM, hReadI}` (stdio listed AND assigned); whole-handshake 5 s deadline (both lines, both reads, both EOFs); POSIX one-deadline rule. §8.3a: bootstrap-parser NDJSON boundary rule, handshake deadline, Phase 6 per-handle table, OD-22 parent-side detection. Design only; not approved; committed as `240a3bd`. |
