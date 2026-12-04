# Gates 2–4 — Cross-Gate Consistency Report

> **Cross-gate consistency report for Gate 2 (Idempotency and Reconciliation), Gate 3 (Parallel
> Execution and Failure Semantics), and Gate 4 (Secrets and Expression Conformance) (issue #26)**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5")
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Scope:** this report verifies the four alignments the brief requires, records every
> contradiction or tension found between the three gate documents (and between them and Gate 1),
> and indexes the open decisions. It changes no design itself: resolutions recorded here are
> the ones already written into the gate documents, cited by section.

## 0. Method

Each claimed alignment was checked in three ways:

1. **Textual:** the relevant sections of the three gate documents were read against each other
   (does Gate 3 §5.2 say the same thing about `uncertain` branches as Gate 2 §3?).
2. **Against code:** where a gate document asserts something about current behaviour, the
   assertion was checked against the four read-only inspections performed at `8542131`
   (engine core, secrets/expressions, relay/catalogue, Gate 1 settled facts).
3. **Against Gate 1:** phase names, node states, fencing, terminal-state protection, OD-20/OD-21,
   audit boundaries, caps, and versioning were checked for agreement with the five Gate 1
   documents (R5).

**Evidence classes** (as in the gate documents): **CODE TODAY** (verified at `8542131`),
**GATE 1 DESIGN**, **GATE 2/3/4 DESIGN**. Nothing in this report claims code already does what
is designed.

**Placement note.** The user's brief gave no location for this report. It is written as a
standalone file at `docs/architecture/automation-studio/gate-2-3-4-cross-gate-consistency.md`,
alongside the three gate documents and the five Gate 1 documents.

## 1. Stable identity — VERIFIED, with one correction

**Claim (brief):** Gate 2's `logical_operation_id` is generated per node execution scope, which
aligns with Gate 3's requirement that each parallel branch and loop iteration has a distinct,
addressable identity in `workflow_exec_nodes`.

**Verification: ALIGNED, after correction.** The alignment holds in the designed model:

| Scope | Identity (Gate 2 §2.1) | Addressable row (Gate 3 §2.2 / Gate 1 node paths) |
|---|---|---|
| Top-level step | One UUID v4 per node row | `steps.<key>` |
| Loop iteration *n* | One UUID v4 per (instance_id, loop_path, iteration_index) | `steps.<loop>.iterations.<n>.steps.<key>` |
| Parallel branch step | One UUID v4 per (instance_id, parent_path, branch_name, step_key) | `steps.<parent>.branches.<branch>.steps.<key>` |
| Compensation step | One UUID v4 per (instance_id, compensation_path, step_key) | `compensation.<key>` (Gate 1) |

Gate 3 §2.2 uses exactly the node-path scheme Gate 2 §2.1 assumes, and Gate 3 §6 (loops and
nesting) uses the same per-iteration identity. The branch container row itself carries an id
for identity/correlation only, never for dispatch (Gate 3 §2.2) — consistent with Gate 2 §2.1,
which mints ids per *node execution* and never for a container that performs no effect.

**Correction applied (not a live contradiction).** The brief's phrasing assumes
`workflow_exec_nodes` exists. It does not (verified: the row table today is `workflow_steps`,
migration v16; `workflow_exec_nodes` is a Gate 1 design, OD-4). Both gate documents were
written against the Gate 1-designed table, and Gate 2 §0.3 item 1 records the correction.
The alignment is therefore between two *designed* artefacts, not between design and code —
which is the correct reading, since neither table exists yet.

**One related check — retry stability.** Gate 2 §2.1 (id stable across retries, including
`checkStep` outcome `retry`) and Gate 3 §5.1 (completed branches never re-executed) agree: a
branch step that completed keeps its id and is never re-run, so its id is never re-minted; a
branch step that failed and retries keeps its id, so the adapter dedupes the re-attempt — but only where the adapter declares and implements logical-operation-ID dedup (Gate 2 §2.3); for a Relay adapter declaring `idempotencySupport: "none"`, a manual retry depends on the operator's attestation that the effect did not occur or is safe to repeat. No
conflict.

## 2. Durable execution and recovery — VERIFIED, with one clarification

**Claim (brief):** Gate 2's `uncertain` state and reconciliation algorithm apply uniformly to
Gate 3's parallel branches. If one branch becomes uncertain due to a crash, `failFast`
semantics are suspended for that branch, and it requires reconciliation before the parent join
can evaluate.

**Verification: ALIGNED, with a clarification the brief did not make.** The uniform
application holds (Gate 3 §5.1 classifies branches per Gate 2 §5; Gate 3 §5.2 suspends
`failFast` for the uncertain branch; Gate 2 §3.5's blocking rule applies per-instance, so an
uncertain branch blocks the instance's advance exactly as an uncertain step does). The
clarification concerns **what "suspended" means for the parent join**, because the two
`failFast` modes differ:

| `failFast` | Uncertain branch present | Parent join (Gate 3 §3.3) | Branch fate |
|---|---|---|---|
| `true` | Yes | Parent node transitions to `failed` once all *other* branches are terminal; it does **not** wait | Branch reconciles independently afterwards; cannot reopen the parent (Gate 1 terminal-state protection) — **but the instance does not proceed to compensation while the branch is `uncertain`**: `compensation_phase` is `needs_intervention` until it resolves (corrected — see §5 C-14) |
| `false` | Yes | Join **suspended**: parent stays `running` until the branch resolves, then evaluates | Branch must resolve before the join evaluates |

The brief's sentence ("requires reconciliation before the parent join can evaluate") is true
without qualification only for `failFast: false`. For `failFast: true` the parent outcome is
already determined by the failed branch, so waiting would delay a known failure for
information that cannot change it. Gate 3 §3.1 and §3.3 state the distinction explicitly, and
Gate 2 §3.5 is consistent with it (the *instance's advance* is blocked by the uncertain node;
the *parent join's failure* under fail-fast is not an advance — it is the recording of an
already-determined outcome). This was the one place where a literal reading of the brief
would have produced a contradiction between the gates; the distinction resolves it. It is
recorded as open decision G3-OD-1 (recommendation A, as specified).

**Correction (consolidated correction pass, 2026-12-04 — B5).** The distinction above resolves the
*join* question but left the *compensation* question open: the previous revision let the parent fail
and instance failure start compensation while an external side effect was still uncertain, so
compensation could run against an assumed outcome. Corrected contract (Gate 3 §3.1, contract matrix
§6): the parent node still fails without waiting, but the instance failure sets
`compensation_phase = 'needs_intervention'` while any node is `uncertain`/`state-check`, and
compensation does not start until every such node is resolved through the resolution-only exception
(Gate 1 §8 rule 2b). G3-OD-1's recommendation is revised accordingly (parent node fails; instance
waits in `needs_intervention` before compensating) and remains open for owner decision.

**Recovery uniformity check.** Gate 1 D §8 (recovery classifies/quarantines only, never
advances, never transitions except limbo completion) is preserved by both gates: Gate 2 §4.1
splits reconciliation into query/record (recovery may do this) and apply (only
`workflow.reconcile` or `advance_instance`); Gate 3 §5.1 never completes a parallel node in
recovery. No conflict with Gate 1.

**Crash-matrix consistency.** Gate 2 §5.2 (after-restart classification) and Gate 3 §5.4
(parallel crash rows P-1–P-7) agree row by row: completed branches untouched, stale-leased
running steps classified per Gate 2, the parallel node stays `running` until its branches are
terminal. Gate 3 row P-2 cites Gate 2 §5 explicitly. No conflict.

## 3. Secret-safe outputs — VERIFIED

**Claim (brief):** Gate 4's `OUTPUT_REJECTED` failure mode and strict scanning apply to Gate 3's
aggregated parallel output map. The keyed map is scanned as a single JSON value before
persistence, ensuring no branch can leak a secret into the parent's `output_ref`.

**Verification: ALIGNED.** Gate 3 §4.4 specifies the map is scanned as a single JSON value
before persistence and that detection fails the parent node with `OUTPUT_REJECTED` without
persisting anything; Gate 4 §1.3 specifies the same rule at the output-write boundary
(generalising it to step outputs, branch outputs, and the aggregated map) and defines
`OUTPUT_REJECTED` semantics (node fails, no value persisted anywhere, field path only in the
audit). The two documents use the same error code, the same refusal semantics, and the same
ordering rule (truncate to 4,000 chars first, then scan — Gate 4 §1.3; Gate 3 §4.4 relies on
it). The branch's own node row is scanned at its own write time, and the parent map is
scanned again as one value — the second check is what prevents a secret from leaking *across*
branches via the parent map, which is the brief's point.

**One check — the map's `output_ref` values.** The map carries `output_ref` strings
(`sha256:…`) for completed branches, not the outputs themselves. A secret-shaped *value*
inside a branch output is caught at the branch's own write (Gate 4 §1.3) before it can reach
the map; a secret-shaped *reference* (a hash is not a value) cannot leak a secret. The
parent-level scan is therefore defence in depth, not the sole control — both documents say
so. No conflict.

**Error-code consistency.** `OUTPUT_REJECTED`, `UNRESOLVED_SECRET_REFERENCE`,
`PARALLEL_BRANCH_FAILED`, `STALE_FENCE_REJECTED`, `EXPRESSION_TOO_LARGE` are used with the
same meanings in all three documents and in Gate 1 §10 (which introduced `OUTPUT_REJECTED`).
No code uses two meanings for one code.

## 4. Simulation restrictions — VERIFIED, with a scope note

**Claim (brief):** all gates explicitly state that simulation (Gate 4) or interleaved execution
(Gate 3) must never bypass the authorization, approval, or secret-scanning boundaries
established by the Rust engine.

**Verification: ALIGNED, with a scope note.** Each gate states its version of the rule:

- **Gate 2 §4.3:** reconciliation never re-executes an effect to "find out" whether it
  happened; no verdict is ever assumed from silence; only `workflow.reconcile`,
  `advance_instance` applying a recorded verdict, or `checkStep` may transition an
  `uncertain` node — never a timer, signal, or outbox delivery.
- **Gate 3 §1.1:** interleaved execution introduces no threads, no async runtime, no second
  engine; every branch transition is a fenced conditional write under the same authorization
  as a sequential step. Interleaving changes *scheduling*, never *authority*.
- **Gate 4 §3.7:** simulation masking is specified now and implemented with simulation in
  Phase 4; simulated outputs are scanned before rendering exactly as real outputs are scanned
  before persistence.

**Scope note (not a contradiction).** No simulation exists today (verified: no
`workflow.simulate` in `rust/src/`; catalogue: "Simulation arrives in Phase 4"). The brief's
"simulation (Gate 4)" therefore refers to a Phase 4 behaviour, and Gate 4 §0.3 item 2 / §3.7
record it as specified-now-implemented-later. The restriction itself is already binding as
design: when simulation is built, it inherits the masking rule and the scan-before-render
rule rather than inventing its own. Gate 2 and Gate 3 contain no simulation behaviour to
bypass anything with.

## 5. Contradiction log

Every contradiction or tension found during the cross-gate review, its resolution, and where
the resolution lives. "Resolved in the documents" means the gate documents already state the
resolution; this report does not introduce new design.

| # | Tension | Resolution | Location |
|---|---|---|---|
| C-1 | Brief's Gate 2 status names (`not_started`/`in_progress`/`succeeded`/`reconciled`) collide with Gate 1's node-state vocabulary | Gate 1 names used throughout; brief labels mapped in a table; `reconciled` reinterpreted as a verdict record, not a status | Gate 2 §3.1, §3.4 |
| C-2 | Brief's Gate 2 crash matrix lists "after lock, before external request → wait for execution to proceed" — true only while the process is alive | Matrix split into alive (§5.1) vs after-restart (§5.2); after a restart rows 2–4 collapse to `uncertain`/`state-check` because durable state cannot distinguish them | Gate 2 §5 |
| C-3 | Brief's Gate 3 §3.1 (late output "discarded") vs §4 ("no branch result may disappear") | Entry kept in the map with `"output_discarded": true` and no `output_ref`; value excluded, result recorded; branch row + audit preserved | Gate 3 §4.3; G3-OD-2 |
| C-4 | Brief's cross-gate claim ("uncertain branch suspends the join") vs `failFast: true` (parent outcome already determined) | Distinction by mode: fail-fast parent fails without waiting (branch reconciles independently); fail-slow join suspends until resolution | Gate 3 §3.1, §3.3; G3-OD-1; §2 above |
| C-5 | Brief assumes `workflow_exec_nodes` exists | It does not; both Gate 2 and Gate 3 written against the Gate 1-designed table | Gate 2 §0.3 item 1, §6; Gate 3 §2.2; §1 above |
| C-6 | Brief assumes a dispatch-time `$secretRef` refusal exists | It does not; specified as OD-6 (pre-Phase-2 code fix, separately authorized) | Gate 4 §0.3 item 1, §1.3; Gate 2 §0.4 |
| C-7 | Brief assumes simulation exists (masking test) | It does not; masking specified now, implemented in Phase 4 | Gate 4 §0.3 item 2, §3.7; §4 above |
| C-8 | Brief assumes step outputs are structured/persisted and capped at 4,000 chars | Outputs are unstructured detail strings, uncapped and unscanned today; 4,000-char cap + scanning are Gate 1/Gate 4 design | Gate 4 §0.3 item 5, §1.3; Gate 2 §0.3; Gate 3 §4 |
| C-9 | Gate 1 says recovery never transitions (D §8) vs Gate 2 auto-reconciliation applying verdicts | Verdict split: recovery queries + records; only `workflow.reconcile` / `advance_instance` transitions | Gate 2 §4.1; G2-OD-2 |
| C-10 | `secret_scan.rs:35-40` doc comment claims dispatch refuses `$secretRef` — false in code | Recorded as a false claim; the OD-6 fix must correct the comment as well as add the check | Gate 4 §0.3 item 1, §1.3 |
| C-11 | Gate 1 E §5 checklist says the crash matrix has 28 rows; D §9 has 33 (R4 added rows 29–33) | **Pre-existing Gate 1 doc inconsistency, not touched** (Gate 1 documents are out of scope for this task). Noted here for the #28 closeout work: E §5 should be corrected to 33 rows when the Gate 1 documents are next revised | This report §7 |

No other contradictions were found at the time of the original report. The consolidated correction
pass (2026-12-04) found and resolved eight further contradictions (C-12–C-19 below) in the gate
documents; in particular, no two gates now assign different meanings to any shared term
(`logical_operation_id`, `uncertain`, `verdict`, `output_ref`, `failFast`,
`executionMode`, `OUTPUT_REJECTED`, `UNRESOLVED_SECRET_REFERENCE`).

| C-12 | Gate 2 §2.3 placed logical-operation dedup *before* envelope authentication/authorization, so an unauthenticated or unauthorized caller could obtain a prior operation's stored result | Corrected to the required 12-step request-processing order (auth, envelope, expiry, caller, capability, plan, id/hash, then dedup) in Gate 2 §2.3 and contract matrix §4 (threat matrix T-1–T-9) | Gate 2 §2.3; contract matrix §4 |
| C-13 | Gate 2 §2.3's four-state adapter record (`received \| in_progress \| succeeded \| failed`) could not distinguish a proven no-effect failure (retryable) from a partial effect or an unknown outcome (never retryable) | Extended to the seven-outcome taxonomy (`failed_no_effect` / `partial_effect` / `uncertain` / `reconciliation_required` added); only `failed_no_effect` auto-retries | Gate 2 §2.3/§3.1; contract matrix §5 |
| C-14 | Gate 3 §3.1 let the parent fail *and* instance failure start compensation while a branch was `uncertain` — compensation against an assumed outcome | Parent node still fails without waiting; the instance waits in `compensation_phase = 'needs_intervention'` until the branch resolves (Gate 1 §8 rule 2b added); G3-OD-1 recommendation revised | Gate 3 §3.1/§3.3/§8; Gate 1 §1.1a/§8 rules 2a/2b; contract matrix §6 |
| C-15 | Gate 4 described `$secretRef` as supported (§0.1/§1.2: references may appear, adapter resolves) while §1.3 refused it at dispatch | One v1 status: UNSUPPORTED as a resolution capability — stored shape-validated, refused at dispatch, no adapter resolution in v1 | Gate 4 §0.1/§1.2/§1.3; contract matrix §7/contract 18 |
| C-16 | Gate 4 §1.3/§3.7 specified `"[REDACTED]"` masking for simulation output, contradicting the reject-not-redact rule at every other boundary and Phase 4's `OUTPUT_REJECTED` | Simulation output is rejected with `OUTPUT_REJECTED`, never masked; terminology unified | Gate 4 §1.3/§3.7; Phase 4 §2 FR-4.9; contract matrix §7/contract 19 |
| C-17 | G2-OD-4 classified non-blocking in Gate 2 §8, Phase 2 §22, and the open-decisions register, but blocking in this report §8 and epic #29 | Resolved as BLOCKING on safety grounds (unresolved slot semantics can permit unsafe parallel execution or unbounded retention); recommendation reversed to HOLD (contract matrix §8.4) | Gate 2 §8; Phase 2 §22; open decisions §2; this report §8; dependency register §8 |
| C-18 | G2-OD-5 "does not block Phase 2" in Gate 2 §8, but counted blocking in the consolidated registers | Resolved as blocking: the `workflow.reconcile` permission must be fixed before the RPC ships (role grants land in the Phase 2 migration) | Gate 2 §8; open decisions §2; Phase 2 §22 |
| C-19 | Phase 2 §5/§9 used verdicts (`succeeded`/`failed`/`not_started`) that do not match Gate 2 §3.4's six verdicts (`external_succeeded`/`external_failed`/`external_in_progress`/`operator_completed`/`operator_failed`/`operator_retry`) | Unified on Gate 2's six verdicts everywhere; verdict records gain `evidence_source` (`adapter` vs `operator`, NB-2) | Phase 2 §5/§9/§10; Gate 2 §3.4/§6 |

## 6. Gate 1 consistency check

| Gate 1 item | Gates 2–4 agree? | Evidence |
|---|---|---|
| Compensation phases (8 values; terminal `completed`/`partial`/`failed`/`abandoned` immutable) | ✅ | No gate writes to a terminal phase; Gate 2 §2.1 gives compensation steps ids but no waiting; Gate 3 never places branches in compensation |
| Node states (`pending`/`running`/`waiting`/`completed`/`failed`/`state-check`/`skipped`/`cancelled`) | ✅ | Gate 2 adds exactly one status (`uncertain`, §3.2) as a sibling of `state-check`; no existing state's meaning changes |
| Fencing / `STALE_FENCE_REJECTED` (OD-14) | ✅ | Gate 2 §3.5: stale-fence writes classify `uncertain`, never retried; Gate 3 branch writes are fenced conditional writes (§9) |
| Terminal-state protection (B §8 rules 2/2a/2b/3) | ✅ | Gate 2 §4.3: nothing resolves an uncertain node except the three authorized paths; Gate 3 §3.1: an uncertain branch reconciling afterwards cannot reopen a failed parent; rule 2b (added by the consolidated correction pass, B5) permits resolution-only transitions on `uncertain`/`state-check` forward nodes of a `failed` (`needs_intervention`) or `cancelled` instance — never `retry`, never re-execution, never reopening |
| OD-20 (waiting compensation prohibited) | ✅ | Untouched by all three gates; Gate 2 §9 and Gate 3 §9 record it explicitly |
| OD-21 (inherited fd/pipe token transport) | ✅ | Untouched; the maintenance tick's role in Gate 2 §4.1 (query + record verdicts) uses the OD-21 transport and OD-18/OD-17 authorization, and does not extend it |
| Audit boundaries (OD-19: in-tx, fail-closed) | ✅ | Gate 2 §3.4, §4.1: verdict + transition + audit in one tx; Gate 4 §1.3 relies on OD-19 and does not re-specify it |
| Caps (definition 256 KiB, steps 500, lease 300 s, advance guard 100/call, depth 12) | ✅ | Gate 3 §1.3 (guard shared across branches), §6 (depth 12 on node paths); Gate 4 §2.3 (expression 4,000 chars chosen to match the output cap; depth 12 shared) |
| Versioning (six versions) | ✅ | Gate 2 §6.3: catalogue v2 is a data version; node-row shape change stays inside execution-state schema v1 |
| Recovery: classify/quarantine only (D §8) | ✅ | Gate 2 §4.1 verdict split; Gate 3 §5.1 never completes a parallel node in recovery |
| OD-6 (`$secretRef` dispatch refusal — BLOCKING, pre-Phase-2 fix) | ✅ | Gate 4 §1.3 specifies it as a requirement on the OD-6 fix; Gate 2 §0.4 lists it as out of scope for Gate 2 |
| OD-1 (parallel mode: interleaved) | ✅ | Gate 3 §1.1 adopts recommendation A as the v1 model |
| OD-16 (Phase 2 maintenance vs Phase 6 execution) | ✅ | Gate 2 §4.1: the tick may query + record verdicts (maintenance); it may not transition nodes or advance instances (execution) |

## 7. Pre-existing Gate 1 inconsistencies found (not fixed — out of scope)

1. **E §5 crash-matrix count is stale** (C-11 above): says 28 rows; D §9 has 33 since R4.
   Noted for the #28 closeout work; the Gate 1 documents were not touched.
2. **OD-18 vs OD-21 tension** (from the Gate 1 extraction): OD-21's approval says
   "`workflow.recover`'s authorization contract is complete", yet E §3 still lists OD-18 as
   blocking. Gates 2–4 treat OD-18 as open (Gate 2 §4.1 relies on the tick authorization
   that OD-18 governs). The owner should confirm OD-18 explicitly; until then it remains a
   Phase 2 entry blocker.
3. **Plan §7 vs record §3.1 on webhooks**: the plan lists webhooks among v1 trigger
   categories; the approved record §3.1 excludes them from v1. Gates 2–4 contain no webhook
   behaviour (the record is authoritative).

## 8. Open decisions index

Blocking for Phase 2 unless marked otherwise. Recommendations are in the gate documents.

| ID | Decision | Gate | Recommendation | Blocks Phase 2? |
|---|---|---|---|---|
| G2-OD-1 | `uncertain` vs `state-check`: two quarantines or one? | Gate 2 §8 | A — two, as specified | Yes |
| G2-OD-2 | Who applies a reconciliation verdict? | Gate 2 §8 | A — separate operation (`workflow.reconcile` / advance), as specified | Yes |
| G2-OD-3 | Non-idempotent refusal: validation or dispatch? | Gate 2 §8 | A — validation in re-execution scopes, coercion at top level | Yes |
| G2-OD-4 | Orphaned Relay job slot: release on `uncertain` or hold? | Gate 2 §8 | B — hold until resolution (CORRECTED — was A) | Yes |
| G2-OD-5 | `workflow.reconcile` permission | Gate 2 §8 | A — `workflow:manage` | Yes (CORRECTED — was No) |
| G3-OD-1 | `failFast: true` + `uncertain`: parent waits or fails? | Gate 3 §8 | A (revised) — parent node fails without waiting; instance waits in `needs_intervention` before compensating | Yes |
| G3-OD-2 | Discarded output: excluded or included with marker? | Gate 3 §8 | A — entry kept, value excluded, marker set | Yes |
| G3-OD-3 | Waiting branch vs advance guard | Gate 3 §8 | A — yielded branches don't consume guard | No |
| G3-OD-4 | Nested parallel budget: shared or per-node? | Gate 3 §8 | A — 8 per node | No |
| G4-OD-1 | `matches`: regex implementation without a regex crate | Gate 4 §5 | A — defer to v1.1 (`supported: false` in v1) | Yes |
| G4-OD-2 | Null semantics: specification or reference implementation? | Gate 4 §5 | A — fixture authoritative for the 9 | No |
| G4-OD-3 | `changed`: stored previous value | Gate 4 §5 | Deferred to v1.1 (no decision needed now) | No |
| G4-OD-4 | Event-payload scanning: values-inclusive or keys-only? | Gate 4 §5 | A — values-inclusive before enqueue | Yes |

Note: these thirteen join the still-open Gate 1 BLOCKING list (OD-1, OD-2, OD-4, OD-5, OD-6,
OD-10–OD-19). OD-1 (parallel mode) and OD-2 (loop failure policy) are answered by Gate 3 §1.1
and §6 respectively (recommendations adopted as the v1 model) but remain formally open until
the owner confirms them — a gate document recommends, it does not approve.

## 9. Revision record

| Revision | Date | Inspection HEAD | Change |
|---|---|---|---|
| Cross-gate consistency (initial) | 2026-12-04 | `8542131` | First report: verified the four brief alignments (stable identity, durable execution/recovery, secret-safe outputs, simulation restrictions); contradiction log C-1–C-11; Gate 1 consistency table; open-decision index G2/G3/G4-OD. |
| Cross-gate consistency (consolidated correction) | 2026-12-04 | `e580460` | B5: failFast/uncertain/compensation clarification corrected (§2, C-14); Gate 1 rule 2b noted in §6. M4: G2-OD-4 recommendation corrected to hold (§8, C-17). Contradiction log extended C-12–C-19 (dedup ordering, outcome taxonomy, $secretRef status, simulation rejection, decision classifications, verdict vocabulary). G2-OD-5 corrected to blocking (C-18). Design only; not approved. |
| Cross-gate consistency (R8 follow-up, ChatGPT re-review) | 2026-12-05 | `b65e65d` | §1 retry-stability sentence qualified: the adapter dedupes the re-attempt only where the adapter declares and implements logical-operation-ID dedup (Gate 2 §2.3); Relay `none` manual retry needs operator attestation. Design only; not approved. |

**Status: GATES 2–4 READY FOR ARCHITECTURE REVIEW** (pending the parent verification and the
project owner's review; ready for review ≠ approved). Corrected in the consolidated correction pass
(2026-12-04, HEAD `e580460`); the corrections above are part of the review, not a new approval.
