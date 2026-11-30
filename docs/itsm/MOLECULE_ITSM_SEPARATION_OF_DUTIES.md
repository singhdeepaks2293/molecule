# Molecule ITSM — Separation of Duties (Step 1 Design Note)

**Status: NOT IMPLEMENTED — design note only. No SoD rule in this
document is enforced by any code today. Nothing here changes any
behaviour.**

- **Date:** 2026-12-01
- **Step:** Step 1 (design note commissioned as a Step 2 deliverable
  by the user decision record of 2026-12-01)
- **Decides:** D-05 (separation-of-duties rules) — RESOLVED 2026-12-01
- **Governing sources:** `MOLECULE_ITSM_OPEN_DECISIONS.md` (D-05,
  D-02, D-17 note on A-D1), `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md`
  §7.3, `MOLECULE_ITSM_CHANGE_MANAGEMENT.md` §§5.2–5.6, 6.1, 6.6,
  `MOLECULE_ITSM_ARCHITECTURE.md` §7,
  `MOLECULE_ITSM_SECURITY_AND_THREAT_MODEL.md` §8,
  Phase D defect A-D1 (sole admin could self-suspend and brick the
  instance; fixed by engine refusal with `VALIDATION_FAILED`),
  `rust/src/engine.rs` (`ensure_not_last_active_admin` pattern),
  `MOLECULE_ITSM_PERMISSION_MATRIX.md` (companion note)
- **Legend:** **VERIFIED** = checked against the repo or a governing
  doc. **DECIDED** = user decision record 2026-12-01. **PROPOSED** =
  this note's recommendation, not a decision. **OPEN** = unresolved;
  do not implement until decided.

## 0. Principles (all VERIFIED or DECIDED)

1. **Enforcement point is the engine, never the UI.**
   **VERIFIED** (Domain Model §7.3): "The engine refuses with
   `PERMISSION_DENIED`; the UI also disables the button — the
   engine is the enforcement." The same holds for every rule in
   this note. A renderer that hides a button is presentation; a
   rule that only the renderer knows is not a rule.
2. **Unknown ≠ approved.** **VERIFIED** (Domain Model §7.3,
   Architecture §7): if the approval instance is missing, expired,
   or in an unknown state, the gated action is refused. There is
   no default-allow and no timeout-to-approved.
3. **Approval ≠ execution ≠ verification.** **VERIFIED**
   (Architecture §7): three separate states, three separate steps,
   three separate permissions. No SoD rule may collapse them.
4. **Every rule must pass the zero-eligible-approver check.**
   **DECIDED** (D-05): "Every rule must pass the
   zero-eligible-approver check (sole-admin hazard)". This is the
   direct descendant of Phase D defect A-D1, where the sole admin
   could self-suspend and brick the instance; the engine now
   refuses that configuration with `VALIDATION_FAILED`
   (**VERIFIED** in `rust/src/engine.rs`). A SoD rule that can
   leave a record with nobody eligible to decide it is a
   deadlock, not a control — it must be refused at configuration
   time and, as defence in depth, refused again at request time.

## 1. Rule table

"Eligible" means: holds the permission for the decision
(§2 of the Permission Matrix), is an active, non-suspended user,
is not excluded by another rule in this table, and (for
delegated decisions) was delegated by an eligible decider.
"Zero-eligible check" is the check named in §3, applied per rule.

| # | Rule | Scope | Enforcement point | Refusal behaviour | Zero-eligible-approver check |
|---|---|---|---|---|---|
| R1 | **Requester ≠ approver, always.** The requester of a record (or of the approval) can never approve it, at any step of any approval policy. | All record types, all approval policies (`single`, `sequential`, `parallel`, `quorum`), all steps | Engine, at decision time; also at approval-request time (see §3) | `PERMISSION_DENIED`, naming the rule ("requester cannot approve own record"). The decision is not recorded. Audit event: denied approval attempt. | **Config-time:** an approval policy whose eligible-decider set, minus the requester, can be empty for a given record is refused at policy-creation time only if it is empty for *every* possible requester (i.e. the policy names a single decider and nobody else). **Request-time:** when an approval instance is created, the engine computes the eligible set excluding the requester; if it is empty, approval-request creation is refused with `VALIDATION_FAILED` ("no eligible approver for this record") and the record stays in its pre-approval state. The requester is told who *would* be eligible if the policy named more deciders. |
| R2 | **Approver ≠ executor for high-risk changes only.** A user who approved a change may not execute that change, when the change is high-risk. | Changes, execution step only | Engine, at the execution gate (Change Management §6.1) | `PERMISSION_DENIED` ("approver cannot execute this change"). Execution is not attempted; no dry-run, no apply, no verification state change. Audit event: denied execution attempt. | **Config-time:** none — this rule does not constrain policy configuration, only the execution gate. **Request-time (execution-time):** before executing, the engine checks that at least one eligible executor exists who is not an approver of this change. If the only eligible executor *is* an approver, execution is refused with `VALIDATION_FAILED` ("no eligible executor distinct from approvers") — the change is not auto-reassigned to anyone, and the refusal names the approvers so an Admin can add an executor or re-approve with a different approver set. |
| R3 | **Executor ≠ verifier, always.** The person/system that executed a change must not verify their own work. | Changes (and any record type with a verification step) | Engine, at the verification step | `PERMISSION_DENIED` ("executor cannot verify own execution"). Verification is not recorded. Audit event: denied verification attempt. | **Execution-time:** when execution completes, the engine records the executor; the verification step requires a verifier from the eligible set excluding the executor. If no such verifier exists (single-operator deployment), verification stays `not-verified` and the change is honestly reported as "executed-but-unverified" — it is never auto-verified and never marked verified by default. **OPEN-4** covers whether a single-operator deployment may ever self-verify. |
| R4 | **Approver ≠ executor for the step that approves execution.** (Change-doc rule — see §4 contradiction.) | Changes, the approval step that gates execution | Engine, at decision time for that step | `PERMISSION_DENIED`. Same audit as R1. | Same as R1, applied to the execution-approval step's decider set. |
| R5 | **Delegation never defeats SoD.** A delegate who is the requester is still refused; a delegate must satisfy the same eligibility as the delegator. | All approval policies with delegation enabled | Engine, at delegation time *and* at decision time (both checks; delegation-time refusal is the fast path, decision-time refusal is the backstop) | Delegation to an ineligible user (incl. the requester) is refused with `VALIDATION_FAILED` at delegation time; if a delegation somehow exists at decision time, the decision is refused with `PERMISSION_DENIED`. Delegation is recorded (delegator, delegate, timestamp) and audited. | **Delegation-time:** the engine checks that after delegation the step still has ≥1 eligible decider excluding the requester. A delegation that would leave zero eligible deciders is refused. |
| R6 | **Revocation and revalidation are SoD-neutral but audited.** Revoking an approval, or flagging `revalidation-required`, does not itself decide the record; the fresh approval that follows is subject to R1–R5. | All approval instances | Engine | Revocation by an unauthorised user is refused with `PERMISSION_DENIED`. Material-field edits after approval set `revalidation-required` automatically (engine, not a human judgement); the execution gate then refuses until re-approval. | **Revalidation-time:** a re-approval request re-runs the R1 request-time zero-eligible check. If the original approver set is now empty (e.g. the only approver left the team), the re-approval request is refused with `VALIDATION_FAILED` and an Admin must repair the policy first. |
| R7 | **Quorum: deferred.** No quorum rule is in force. | — | — | — | **Deferred with the rule.** When quorum is commissioned, the zero-eligible check becomes: threshold *k* must be ≤ the number of eligible deciders excluding the requester, checked at policy-creation time; a policy with *k* greater than the eligible count is refused. Until then, `quorum`-type policies must not be creatable (see §5 OPEN-5). |

### What "high-risk" means for R2

**OPEN-1** (see §5): D-05 says "high-risk changes only" but no
governing doc defines "high-risk". The Change Management doc §4
has a `riskLevel` field on the change record, and its §5.6 names
`riskLevel` a material field. **PROPOSED:** "high-risk" =
`riskLevel` in (`high`, `critical`) — or whatever the top two
values of the risk scale turn out to be (the scale itself is an
unresolved item in the Change Management doc §9). The risk level
is set by the change author at creation and may be raised (never
lowered without re-approval — a lowering after approval is a
material-field edit under R6). Until the risk scale and the
high-risk threshold are decided, R2 cannot be implemented as
written; R4 (below) is the implementable form.

## 2. Who the rules apply to (roles)

| Actor | R1 | R2 / R4 | R3 | R5 |
|---|---|---|---|---|
| Admin | Bound (an Admin who requested a change cannot approve it) | Bound | Bound | Bound |
| Operator | Bound | Bound | Bound | Bound |
| Approver | Bound (this is the role the rule bites most) | Bound | Bound | Bound |
| Read-Only | Cannot decide anything (no decide permission), so the rules never trigger — but a Read-Only user also cannot be *made* eligible by delegation | — | — | Cannot receive a delegation |
| Custom roles | Bound exactly as the permissions they hold dictate: a custom role holding `itsm.change:approve` is bound by R1/R2/R4 exactly like Approver | Bound | Bound | Bound |

No role is exempt. In particular, **Admin is not exempt from
SoD**: an Admin who requests a change cannot approve it, and an
Admin who approved a high-risk change cannot execute it. The
sole-admin hazard (A-D1) is precisely why: if the Admin were
exempt, the rules would be unenforceable in a single-admin
deployment, which is the default deployment (D-19: single
instance, single workspace).

## 3. The zero-eligible-approver check (detailed)

The check runs at **two** points (defence in depth), mirroring
how A-D1 was fixed (engine refusal at the mutating operation,
not a UI warning):

### 3.1 Configuration time (policy / role / user changes)

Whenever any of these is attempted, the engine must verify that
the change cannot leave a live approval policy with zero eligible
deciders for some record it may gate:

- Creating or editing an approval policy (decider set, quorum
  threshold when quorum exists, expiry, delegation rules).
- Removing a role from a user, suspending/disabling a user, or
  deleting a custom role — if that user/role is the *only*
  eligible decider for any live policy.
- Deactivating a custom-field definition or CI class is out of
  scope here; only decider-eligibility changes trigger the check.

Refusal: `VALIDATION_FAILED`, naming the policy and the decider
set that would be left empty (the A-D1 precedent: the engine
"refuses with `VALIDATION_FAILED`" when an operation would leave
zero eligible administrators). The refused operation makes no
change; the operator is told what to do instead (add another
eligible decider first, then retry).

**ASSUMPTION:** the check is computable at configuration time
because policy decider sets are named roles/groups/users, not
free-text. If a policy ever names deciders by a dynamic query
(e.g. "the on-call engineer"), the configuration-time check
cannot prove non-emptiness and the request-time check (§3.2)
becomes the only guard — that shape is **not** approved here.

### 3.2 Request time (approval-instance creation)

When an approval instance is created for a record, the engine
computes the eligible decider set for the first step, excluding
the requester (R1) and any user excluded by R4/R5. If the set is
empty:

- The approval request is refused with `VALIDATION_FAILED`
  ("no eligible approver").
- The record stays in its pre-approval state (e.g. change stays
  `draft`); it is not moved to `pending-approval`, because
  `pending-approval` with nobody able to decide is a dead state.
- The refusal names the policy and the reason (e.g. "the only
  eligible approver is the requester").
- An audit event records the refused request.

### 3.3 Execution time (R2/R3 backstop)

At the execution gate and at verification, the engine re-checks
eligibility of the *actor* (not just the policy): the executor
must differ from the approvers (R2, high-risk only) and the
verifier must differ from the executor (R3). A deployment with
one operator and one approver can therefore execute low-risk
changes but cannot verify its own execution — the honest outcome
is "executed-but-unverified", never a silent self-verification.

## 4. Contradiction in the governing docs (flagged, not resolved)

The governing docs disagree on the scope of approver≠executor.
Quoted verbatim:

- **D-05 (decision record, binding):** "approver ≠ executor for
  high-risk changes only."
- **Change Management doc §5.2:** "Approver ≠ executor, for the
  step that approves execution. (An approver may execute a
  *different* change; they may not execute the one they
  approved.)"
- **Domain Model §7.3:** "the requester (or the executor, for
  change execution approval) can never approve their own record."

These are three different scopes: (a) high-risk changes only;
(b) the execution-approval step of any change; (c) the executor
cannot approve at all (which is the converse direction of the
same pair). Scope (b) is *stricter* than (a) for low-risk changes
and *narrower* than (c) in that it only covers the
execution-approval step, not every approval step.

**PROPOSED resolution:** implement scope (b) — the Change
Management doc's rule — as R4, and treat D-05's "high-risk only"
as the *minimum* the decision requires, not the maximum: a rule
that is stricter than the decision (applies to all changes at the
execution-approval step) does not violate D-05, it exceeds it.
But that reading is a recommendation, not a fact, and it changes
behaviour for low-risk changes. **This needs a user decision**
(OPEN-1/OPEN-2): either confirm R4 as written, or restrict
approver≠executor to high-risk changes only and delete R4.
Until decided, Step 3 must not implement either scope silently.

## 5. Delegation, expiry, and interaction details

### 5.1 Delegation

**VERIFIED** (Domain Model §7.3; Change Management §5.5):

- A decider may delegate a pending decision to another eligible
  user (same role/group eligibility, engine-checked).
- Delegation is recorded (delegator, delegate, timestamp) and
  audited.
- Delegation does not transfer SoD responsibility: a delegate who
  is the requester is still refused (R5).
- For ECAB, delegation is allowed only to another ECAB member.
- **OPEN:** whether delegation is allowed at all for CAB
  (Change Management §5.3 notes the on-behalf question as
  unresolved with a recommendation of "no" for recording
  decisions on behalf of another member; delegation is a
  different mechanism from on-behalf recording and is not
  covered by that recommendation).

Delegation is *per decision*, not permanent: it names one pending
approval instance and one delegate, and it lapses when the
instance is decided, expires, or is revoked. There is no standing
"delegate all my approvals" grant in this design — that would
need its own SoD analysis (a standing delegate could accumulate
decisions across records and defeat R1 across a team).

### 5.2 Expiry

**VERIFIED** (Domain Model §7.3; Change Management §5.4):

- An approval instance has an expiry (policy value,
  `expiryMinutes`).
- On expiry the instance becomes `expired` — not `approved`, not
  `pending` — and the record returns to a state where a fresh
  approval can be requested (change returns to `draft`; other
  record types return to their pre-approval state).
- Expiry never approves. Expiry is an audit event.
- A change whose approval expired and whose window has passed
  must be re-scheduled, not executed on the stale window.

Interaction with SoD: expiry *resets* the SoD state rather than
violating it — the expired instance's decisions are void, the
fresh instance re-runs R1–R5 from scratch, and a decider who
approved the expired instance may approve the fresh one (the
rule is about the *current* instance, not about having ever
approved the record). **OPEN:** whether a re-approval after
expiry should require a *different* approver than the expired
instance's approver. Recommendation: no — expiry is not a
rejection, and requiring rotation would manufacture
zero-eligible situations in small teams.

### 5.3 Revocation and revalidation

**VERIFIED** (Change Management §5.6):

- An authorised user (Admin, or a CAB member for CAB approvals)
  may revoke an `approved` instance before execution, with a
  reason. The record returns to `pending-approval` (fresh
  approval needed) or to `draft` (operator's choice, audited).
- Cancelling the change revokes its approval automatically.
- The approval policy names `materialFields` (default:
  `configurationItemIds`, `scheduledStart`, `scheduledEnd`,
  `implementationPlan`, `riskLevel`, `changeType`). If any
  material field changes after approval and before execution, the
  instance becomes `revalidation-required`, the change's
  `approvalState` follows, and the execution gate refuses until
  re-approved. Non-material edits (typo fixes, adding a watcher)
  do not void the approval. The material list is policy data,
  visible to the operator before they edit.

Interaction with SoD: revocation is not a decision on the record,
so R1 does not apply to the revoker — but the revoker must hold
the revoke permission (see Permission Matrix §3.8, folded into
`itsm.change:approve`) and the revocation is audited with a
reason. Revalidation is automatic (engine, on material-field
edit), never a human judgement at execution time.

### 5.4 CAB / ECAB

**VERIFIED** (Domain Model §7.3; Change Management §5.3): CAB and
ECAB are approval *policies*, not separate code. A CAB policy is
a `sequential` or `quorum` policy whose deciders are the CAB
members (managed group `cab-members`); ECAB is the same with a
smaller membership (`ecab-members`) and shorter expiry. CAB
scheduling (a meeting) is out of scope for the engine; decisions
are recorded by the members themselves.

SoD interaction: CAB membership is itself subject to the
zero-eligible check — a CAB policy whose member list, minus the
requester, is empty for a given change is refused at request time
under §3.2. A CAB with a single member who is also the requester
is a degenerate policy the engine must refuse to instantiate,
not a policy the UI warns about.

## 6. Open questions

- **OPEN-1 — What is "high-risk"?** D-05 conditions R2 on
  high-risk, but no governing doc defines the threshold. Proposed:
  top two values of the change `riskLevel` scale. The risk scale
  itself is unresolved (Change Management §9). Blocks
  implementation of R2 as written.
- **OPEN-2 — R2 vs R4 scope conflict.** See §4. D-05 says
  high-risk only; Change Management §5.2 says the
  execution-approval step of any change. Needs a user decision.
- **OPEN-3 — Requester ≠ executor?** No governing doc forbids the
  requester from executing their own approved change. The
  five-state model separates approval from execution, but the
  requester executing after an independent approval is not
  self-approval. Recommendation: allowed (the approval is the
  control; execution by the requester after approval is normal
  operations). Needs confirmation — if forbidden, small teams
  lose the ability to execute at all, which is a zero-eligible
  *executor* hazard of the same shape as A-D1.
- **OPEN-4 — Single-operator self-verification.** R3 leaves a
  single-operator deployment unable to verify its own execution.
  Is that acceptable (honest "executed-but-unverified" forever),
  or is there an escape hatch (e.g. a second human, a deferred
  verification queue, an automated verification that counts as
  independent)? Recommendation: no escape hatch in v1 — the
  honest state is the feature. Needs a user decision, because it
  determines whether a solo operator can ever close a change.
- **OPEN-5 — Quorum policy creation.** The Domain Model defines
  the `quorum` policy type, but D-05 defers quorum rules. Should
  `quorum` policies be creatable but unenforced, creatable with
  a default threshold, or not creatable at all until quorum is
  decided? Recommendation: not creatable (engine refuses
  `quorum` policy creation with a named error) — a creatable but
  unenforced quorum policy would be a fake control. Needs a
  decision.
- **OPEN-6 — Error-code split.** This note assigns
  `PERMISSION_DENIED` to SoD violations by an actor and
  `VALIDATION_FAILED` to configuration/request states that would
  leave zero eligible deciders (following the A-D1 precedent).
  Confirm the split, or unify on one code. The distinction
  matters for the UI: `PERMISSION_DENIED` means "you may not do
  this"; `VALIDATION_FAILED` means "nobody can do this until the
  configuration is repaired".
- **OPEN-7 — Emergency changes and SoD.** Change Management §3.1
  has emergency-change honesty rules, but no governing doc states
  whether an emergency change may bypass R1/R2 (e.g. approve
  after the fact). Recommendation: no bypass — an emergency change
  still needs an independent approver, and "approve after
  execution" is recorded as a policy violation, not a workflow.
  Needs a user decision; this is the highest-risk gap in the
  table because emergencies are exactly when bypass pressure is
  greatest.

## 7. What this note does not decide

- Approval policy contents (decider sets, thresholds, expiry
  values) — policy data, administered under `policy:admin`.
- Whether delegation is enabled per policy (a policy flag; the
  engine enforces the rules when it is on).
- The change risk scale (Change Management §9).
- Any quorum threshold or quorum procedure (deferred, R7).
