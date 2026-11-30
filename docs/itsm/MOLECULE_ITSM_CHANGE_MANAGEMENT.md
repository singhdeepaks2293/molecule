# Molecule — ITSM Change Management

> **Status: ARCHITECTURE ONLY — NOT IMPLEMENTED.**
> Nothing in this document describes code that exists today. Labels
> **Verified / Assumption / Recommendation / Unresolved decision**
> are used as defined in `MOLECULE_ITSM_ARCHITECTURE.md` §0.
> This document covers master-spec §4.2 (change management) in full
> and §4.9 (approval service) as it applies to changes. The
> reusable approval service's shared contract is in
> `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §7; this document states
> how changes use it. The existing AAA approval surface
> (**Verified** — `aaa.approvals.*`: request/approve/reject with a
> required reason, engine-refused self-approval, four built-in
> roles) is the precedent this design generalises: the ITSM
> approval service replaces per-type approval logic with one
> service, and the AAA approvals remain the AAA approvals — the
> two are not merged, and neither is re-implemented inside the
> other.
>
> **Safety lineage (Verified, inherited from Molecule's AAA/change
> discipline):** dry-run default, backup before apply, diff +
> review, explicit approval, lockout-risk detection, local recovery
> preserved, reachability checks, rollback, and execution /
> verification / audit as separate states. This document applies
> that lineage to ITSM changes; where a safety property cannot be
> delivered (e.g. rollback for a device with no rollback support),
> the design says so honestly instead of promising it.

## 1. What a change is

A change is a planned, controlled alteration to a service or a
configuration item — a firewall rule, a VLAN, a routing change, a
device software upgrade, an AAA policy change, a DNS/DHCP change.
A change is **not** an incident fix performed ad hoc (that is
incident resolution, recorded on the incident), and **not** a
standard request fulfilled from the catalog (that is a service
request, §4.4 — although a standard change *is* a kind of change;
see §3). The distinction the engine enforces is: if the work
alters a production CI and is not a pre-approved standard
operation, it is a change, and it goes through this lifecycle.

## 2. Three creation paths, one model

Changes arrive by three paths. All three converge on the **same**
record type, the same lifecycle (§4), the same approval service
(§5), and the same safety rules (§6). No path may bypass a step
the others must take; the paths differ in *how much is
pre-filled and pre-approved*, never in what is enforced.

| Path | How it starts | What is pre-filled | What is pre-approved |
|---|---|---|---|
| **A. From an incident or problem** | An operator creates a change from an incident (`fixed-by-change`) or a problem (`fixChangeId`) | Title, description, linked incident/problem, affected CI(s), urgency/impact context | Nothing. The change still needs its own approval for its type (§3). The incident/problem link is evidence, not approval. |
| **B. From a service request** | A request that needs a non-standard change spawns a change (domain model §3.2) | Requester, requested fields (as custom-field values), linked request, affected CI(s) | Nothing, unless the request's catalog item names a pre-approved standard-change template (see path C). The request's own approval (if any) approves the *request*, not the *change*. |
| **C. Standalone / standard change** | An operator creates a change directly, or selects a standard-change template | Template fields (steps, risk, rollback plan, window) where a template is used | **Standard changes only:** a standard-change template carries a pre-approval (approved once, by CAB or by policy, for the template — not per instance). An instance of a standard template still records its execution and verification; it does not need a fresh per-instance approval *unless* the instance deviates from the template (different CI set, different window, extra steps — any deviation voids the pre-approval and routes the instance as Normal). |

**Rule:** the creation path is recorded in provenance
(`origin: incident | problem | request | standalone |
standard-template`) and is immutable. A change that claims to
be "standard" must name the template and version it instantiates;
a template that cannot be named does not exist.

## 3. Change types

| Type | Meaning | Approval | When to use |
|---|---|---|---|
| **Standard** | Pre-approved, low-risk, repeatable, fully documented procedure (a template). | Pre-approved at the template level (CAB/policy). Per-instance approval only if the instance deviates. | Password rotation procedure, standard VLAN provisioning from a template, routine patch application from a tested template. |
| **Normal** | Any non-standard change that can wait for the normal process. | Full approval per §5 (single / sequential / parallel / quorum, per policy). CAB review where policy requires it. | Firewall rule changes, routing changes, AAA policy changes, DNS/DHCP scope changes, device upgrades. |
| **Emergency** | A change needed immediately to restore or protect a service, where waiting for the normal process would cause greater harm. | ECAB (Emergency CAB) — a smaller, always-available approval group with a short expiry (§5.5). Approval may be *retrospective* only where policy explicitly allows it and only for a named, narrow class (see §3.1) — the default is that even an emergency change is approved *before* execution, by ECAB, and "approve after the fact" is the exception, not the norm. | Restoring a down core link, blocking an active attack, revoking a compromised credential. |

### 3.1 Emergency changes — the honesty rules

- An emergency change is still a change record: it is created
  (even if created in haste, with minimal fields — the engine
  allows creation with a reduced required-field set for
  `Emergency` type, and the missing fields must be completed
  before closure), still approved (ECAB), still executed under
  the safety rules (§6), and still verified.
- **Retrospective approval** (execute first, approve after) is
  permitted only if: (a) a policy explicitly names the class of
  emergency it covers; (b) the execution is recorded with the
  reason it could not wait; (c) ECAB review is requested
  immediately after execution and no later than a policy deadline
  (default 24 h — **Unresolved decision**); (d) if ECAB rejects,
  the change is marked `verification-failed`-adjacent
  (`execution: executed`, `verification: verification-failed`,
  lifecycle returns to a review state — see §4) and a follow-up
  change or rollback is raised. Retrospective approval is never
  the default, never available for Standard or Normal changes,
  and never available without the policy naming it.
- An emergency change that is executed without *any* approval
  and without a covering policy is a **policy violation**: the
  record stands, the execution stands (you cannot un-execute
  history), and the violation is audited and flagged for review.
  The system records the violation; it does not pretend the
  change was approved.

## 4. Lifecycle

```
Draft ──► Pending Approval ──► Approved ──► Scheduled ──► In Execution ──► Executed ──► Verified ──► Closed
 │            │                   │              │               │                 │            │          ▲
 │            │                   │              │               │                 │            │          │
 │            └──► Rejected (terminal, with reason; may be re-drafted as a NEW change)           │          │
 │                         │              │               │                 │            │          │
 │                         └──► Cancelled (any non-terminal state, with reason; terminal) ───────┘          │
 │                                        │               │                 │            │                   │
 │                                        └──► Failed (execution failed — see §6.5; may go to            │
 │                                                         rollback / re-plan, never silently to Closed)   │
 └────────── (Draft may be edited freely; after Pending Approval, edits to material fields               │
              void the approval — see §5.6)                                                               │
                                                                                                           │
                                              Verified ──► In Execution (rework, with reason;             │
                                              re-approval required if the rework changes material        │
                                              fields — see §5.6) ────────────────────────────────────────┘
```

State rules (engine-enforced):

| Transition | Rule |
|---|---|
| `draft → pending-approval` | Requires: title, description, type, affected CI(s) (≥1, except where the change genuinely touches no CI — then an explicit `noCi: true` with a reason), risk assessment (see §4.1), implementation plan, backout plan (or an explicit `backout: not-applicable` with a reason — see §6.5), scheduled window (or `unscheduled: true` for Standard changes executed on demand), and, for Normal/Emergency, an approval policy selected. Drafts may be edited freely. |
| `pending-approval → approved` | Only via the approval service (§5): the linked approval instance reaches `approved`. No operator writes `approved` directly. |
| `pending-approval → rejected` | Via the approval service (a rejection decision, or expiry without approval — expiry is `expired` on the instance and the change returns to `draft` with a note, not to `rejected`; see §5.4). `rejected` is terminal; rework means a new change (linked to the rejected one). |
| `approved → scheduled` | Requires a scheduled window that does not conflict (§7). Standard changes may skip `scheduled` and go `approved → in-execution` when executed on demand within their template's allowed conditions. |
| `scheduled → in-execution` | Execution gate (§6): approval still valid (not revoked/expired), window open, conflict re-check passed, dry-run passed (where applicable), backup taken (where applicable), executor holds `itsm.change:execute`, executor ≠ approver where separation of duties applies. The gate is evaluated at execution time, not at approval time. |
| `in-execution → executed` | Execution completed as reported by the executor (human or adapter). `executed` means "the steps ran", not "it worked" — verification is separate. |
| `in-execution → failed` | Execution failed (step failure, device unreachable, dry-run failure at execution time, timeout). `failed` requires a failure note and triggers the backout/rollback decision (§6.5). A failed change is never auto-closed and never auto-retried. |
| `executed → verified` | Verification step (§6.6): a verifier distinct from the executor confirms the intended outcome (checks listed in the verification plan, with evidence). Only via the verification operation. |
| `executed → in-execution` | Rework after failed verification: returns to execution with a reason; if the rework changes material fields, re-approval is required (§5.6). |
| `verified → closed` | Closure requires: verification passed, backout/rollback state resolved (rolled back, or confirmed not needed), linked incident/problem/request updated (the linked record is notified — its own lifecycle is untouched), and closure notes. Closure is a separate step from verification. |
| `* → cancelled` | Any non-terminal state; requires a reason; terminal. Cancelling an `approved` or `scheduled` change revokes its approval instance (or marks it `revoked` — see §5.6). |

**Terminal states:** `closed`, `cancelled`, `rejected`.
**No transition** leaves a terminal state.

### 4.1 Field table — change record

Common fields (field dictionary §1) apply. Additional fields:

| Field | Type | Required | Validation | Ownership | Provenance |
|---|---|---|---|---|---|
| `changeType` | `enum(standard, normal, emergency)` | Yes | Immutable after leaving `draft` (changing type after approval voids the approval — in practice, change the type in `draft` only) | operator | input |
| `origin` | `enum(incident, problem, request, standalone, standard-template)` | Yes | Immutable; set at creation from the creation path (§2) | engine | derived |
| `templateId` / `templateVersion` | `uuid \| null` / `integer \| null` | Required when `changeType = standard` | Must reference an existing, active standard-change template + version | operator | input |
| `linkedIncidentIds` / `linkedProblemIds` / `linkedRequestIds` | `uuid[]` | No | Must reference existing records; the creation-path link is set at creation and immutable as provenance (additional links may be added) | operator / engine | input / derived |
| `configurationItemIds` | `uuid[]` | Required before `pending-approval` (≥1, or `noCi` — see below) | Each must reference an existing, non-deleted CI | operator | input |
| `noCi` / `noCiReason` | `boolean` / `text \| null` | `noCiReason` required when `noCi = true` | 1–500 chars | operator | input |
| `riskLevel` | `enum(low, medium, high, critical)` | Required before `pending-approval` | Assessed by the requester/operator; `critical` requires a CAB policy (engine checks the policy, not the judgement) | operator | input |
| `riskAssessment` | `text` | Required before `pending-approval` | 1–16 KiB: what could go wrong, blast radius, who is affected | operator | input |
| `impactAssessment` | `text` | Required before `pending-approval` | 1–16 KiB | operator | input |
| `implementationPlan` | `text` | Required before `pending-approval` | 1–64 KiB: ordered steps; each step names the CI, the action, and the expected outcome | operator | input |
| `verificationPlan` | `text` | Required before `pending-approval` | 1–16 KiB: the checks that will prove the change worked, and the evidence each produces | operator | input |
| `backoutPlan` | `text \| null` | Required before `pending-approval`, unless `backoutNotApplicable` | 1–16 KiB: how to undo the change, step by step | operator | input |
| `backoutNotApplicable` / `backoutNotApplicableReason` | `boolean` / `text \| null` | Reason required when `true` | 1–500 chars; e.g. "one-way data migration with no inverse" — the reason is reviewed at approval, and the approval may refuse it | operator | input |
| `scheduledStart` / `scheduledEnd` | `instant \| null` | Required before `scheduled` (Standard on-demand excepted) | `scheduledEnd > scheduledStart`; window must not conflict (§7); times stored as UTC, displayed in the operator's timezone and the window's named timezone | operator | input |
| `windowTimezone` | `string` | Yes when a window is set | Valid IANA timezone | operator | input |
| `executedAt` / `executedBy` | `instant \| null` / `string \| null` | No | Set by the engine on entering `executed` / `failed` | engine | derived |
| `verifiedAt` / `verifiedBy` | `instant \| null` / `string \| null` | No | Set by the engine on verification; `verifiedBy ≠ executedBy` (engine-enforced) | engine | derived |
| `rollbackState` | `enum(not-required, pending, in-progress, completed, failed, not-supported)` | Yes | Default `not-required`; `not-supported` is the honest value where rollback is unavailable (see §6.5) — never `completed` without a rollback having run | engine (execution path) | derived |
| `executionLog` | `object[]` | Yes | Append-only per-step log: `{ step, startedAt, finishedAt, outcome (success \| failed \| skipped-with-reason), detail, actor }`; written by the executor (human or adapter) via the engine | engine | derived |
| `dryRunResult` | `object \| null` | Required before `in-execution` where dry-run applies (see §6.2) | `{ passed (boolean), diff (text/object), runAt, runBy }`; a failed dry-run blocks execution | engine | derived |
| `backupRef` | `string \| null` | Required before `in-execution` where backup applies (see §6.3) | Reference to the backup taken (backup id/path — never the backup content); must name a backup created for *this* change | engine | derived |
| `approvalPolicyId` | `uuid \| null` | Required before `pending-approval` (Normal/Emergency); optional for Standard (template default) | Must reference an existing approval policy | operator | input |
| `approvalInstanceId` | `uuid \| null` | No | As field dictionary §8 | engine | derived |
| `conflictCheckedAt` | `instant \| null` | No | Last conflict re-check (§7); set by the engine at the execution gate | engine | derived |

## 5. Approvals for changes (§4.9 applied)

The shared contract is domain-model §7. This section states the
change-specific application.

### 5.1 Which policy applies

- **Standard:** the template names its approval policy (usually
  "pre-approved" — i.e. no per-instance approval — or a light
  single-approver policy for higher-risk templates).
  **Recommendation:** even pre-approved standard changes record
  an approval instance of a special kind (`pre-approved-template`,
  referencing the template + version + the CAB/policy decision
  that approved the template) so that the audit trail shows *why*
  no human approved this instance. A standard change with no
  approval instance at all is indistinguishable from a bypass.
- **Normal:** policy selected at `draft → pending-approval`,
  by risk: low-risk Normal may use `single`; medium/high use
  `sequential` or `parallel`; `critical` requires CAB (a `quorum`
  or `sequential` policy whose deciders are the CAB group).
  The policy-to-risk mapping is itself a managed policy record,
  not a per-change judgement.
- **Emergency:** ECAB policy — `single` or `quorum` over the
  ECAB group, short expiry (default 60 min — **Unresolved
  decision**), delegation allowed only within the ECAB group.

### 5.2 Separation of duties (change-specific)

- Requester ≠ approver (any step).
- Approver ≠ executor, for the step that approves execution.
  (An approver may execute a *different* change; they may not
  execute the one they approved.)
- Executor ≠ verifier (§6.6).
- The engine enforces all three; the UI disables the buttons as
  presentation only.

### 5.3 CAB and ECAB

- **CAB** is a managed group (`cab-members`) plus a policy, not a
  meeting and not code. CAB decisions are recorded as approval
  decisions with reasons, like any other. Scheduling a CAB
  meeting is out of scope for the engine; if a CAB meeting
  happens, its outcome is entered as decisions by the members
  (or by a CAB secretary with a `recorded-on-behalf-of` note —
  **Unresolved decision** whether on-behalf recording is allowed
  at all; **Recommendation:** no — each member records their own
  decision, so the audit shows who decided).
- **ECAB** is a smaller managed group (`ecab-members`), expected
  to be reachable out of hours. Membership is a policy decision
  (who is on ECAB, rotation) — the engine stores the group, not
  the rota.

### 5.4 Expiry

- A pending approval instance expires per its policy
  (`expiryMinutes`). On expiry the instance becomes `expired`,
  the change returns to `draft` (with an audit note — the change
  is not `rejected`), and a fresh approval may be requested.
  Expiry never approves. A change whose approval expired and
  whose window has passed must be re-scheduled, not executed
  on the stale window.

### 5.5 Delegation

Per domain-model §7.3: delegation within the same eligibility
(role/group), recorded, and never to the requester. For ECAB,
delegation is allowed only to another ECAB member.

### 5.6 Revocation and revalidation

- **Revocation:** an authorised user (Admin, or a CAB member for
  CAB approvals) may revoke an `approved` instance before
  execution, with a reason. The change returns to
  `pending-approval` (fresh approval needed) or to `draft`
  (operator's choice, audited). Cancelling the change revokes
  its approval automatically.
- **Revalidation:** the approval policy names `materialFields`
  (default: `configurationItemIds`, `scheduledStart`,
  `scheduledEnd`, `implementationPlan`, `riskLevel`,
  `changeType`). If any material field changes after approval
  (and before execution), the approval instance becomes
  `revalidation-required`, the change's `approvalState` follows,
  and the execution gate (§6.1) refuses until re-approved.
  Non-material edits (typo fixes in the description, adding a
  watcher) do not void the approval. The material list is policy
  data, visible to the operator before they edit, so nobody is
  surprised.

## 6. Safety rules (execution)

These are the Molecule safety lineage applied to changes. Each
rule names its enforcement point and its honest failure mode.

### 6.1 The execution gate

Execution is a distinct operation (`itsm.change:execute`
permission) that re-evaluates, at execution time:

1. Approval instance is `approved` (not expired, revoked, or
   revalidation-required). Unknown → refuse.
2. Scheduled window is open (or the change is Standard
   on-demand within template conditions). Executing outside the
   window is refused unless an operator with explicit
   window-override permission re-schedules first (audited).
3. Conflict re-check passed at the gate (§7).
4. Dry-run passed, where dry-run applies (§6.2).
5. Backup taken, where backup applies (§6.3).
6. Executor holds the permission and is not the approver.
7. Target CIs are reachable (where reachability can be checked
   — §6.4); unreachable targets fail the gate, not the change.

A gate failure is a refusal with a named reason, recorded in
audit, and the change stays `approved`/`scheduled` — a refused
execution is not a failed execution.

### 6.2 Dry-run / diff first (default)

**Default: dry-run first.** Before execution, the change's steps
are previewed as a diff (what will change, on which CI, from
what to what) and the operator (or the adapter, for automated
steps) confirms the diff matches the plan. Where a dry-run is
technically possible (template rendering, config diff, API
dry-run flag), it is required; where it is not possible for a
given step, the step is marked `dry-run: not-supported` with a
reason, and the approval must have accepted that (the
`backoutPlan`/`riskAssessment` review covers it). A dry-run
failure blocks execution. **Unresolved decision:** the exact
per-step dry-run capability matrix (which adapters/steps support
dry-run) — it is adapter capability data, not a global promise.

### 6.3 Backup before apply

**Default: backup before apply.** Where a backup is possible
(device config backup, policy export, DB snapshot), the engine
requires a `backupRef` naming a backup created for this change
before the gate opens. Where backup is not possible, the step is
marked `backup: not-supported` with a reason, and the approval
must have accepted that. A backup is a *reference* (id/path);
backup content is never stored in the ITSM record. **Verified
lineage:** Molecule's AAA discipline already requires
backup-before-apply for device changes; ITSM changes inherit it.

### 6.4 Reachability and lockout-risk detection

- **Reachability:** before executing steps against a device/CI,
  the executor checks reachability (where a check exists). An
  unreachable target fails the gate for that step; the operator
  may proceed with the remaining steps only if the plan allows
  partial execution (declared in advance — **Recommendation:**
  partial execution must be declared in the plan, not decided
  mid-flight).
- **Lockout-risk detection:** steps that touch AAA, management
  access, or firewall rules that could sever the operator's own
  access must be flagged in the plan (`lockoutRisk: true` with a
  mitigation: an out-of-band path, a scheduled revert, a second
  operator standing by). The engine cannot detect lockout risk
  semantically for arbitrary steps — the *flag* is the
  operator's declaration, and the approval reviews it. Where an
  adapter can evaluate a rule (e.g. "this firewall change drops
  the management subnet"), the adapter's verdict is recorded as
  evidence. **Honest limit:** Molecule cannot guarantee it will
  catch every lockout; the design guarantees the risk is
  *declared, reviewed, and mitigated on paper*, not that it is
  impossible.
- **Local recovery preserved:** a change must never remove the
  local emergency access (local admin account, console access,
  local fallback AAA) unless a separate, explicitly approved
  change does so with its own risk assessment. The engine
  enforces this only where it can recognise the target (AAA
  policy changes, local-user changes); otherwise the plan's
  lockout-risk declaration covers it.

### 6.5 Rollback — promised only where supported

- The backout plan is required (§4.1) unless explicitly
  `not-applicable` with a reason.
- After a failed execution, the operator (or adapter) chooses:
  **rollback** (run the backout plan), **re-plan** (return to
  `draft` as a new change), or **accept the partial state**
  (only with a reason and a follow-up record — never silent).
- `rollbackState` tracks the outcome honestly: `completed`
  (backout ran and verification of the rollback passed),
  `failed` (backout itself failed — escalate, do not retry
  blindly), `not-supported` (the change declared no rollback
  and the approval accepted that — the record shows it, so
  nobody later assumes a rollback exists), `pending` /
  `in-progress` while running.
- **No promised rollback where unsupported.** If a device, API,
  or procedure has no rollback, the change record says
  `rollbackState: not-supported` and the risk assessment must
  address it. The UI must never show a "Roll back" button for
  such a change.

### 6.6 Verification (execution ≠ verification)

- Verification is a separate operation (`itsm.change:verify`
  permission), performed by someone other than the executor,
  against the `verificationPlan` (§4.1): each check names the
  expected evidence (a command output, a state query, a test
  result). The verifier records per-check outcomes; the change
  becomes `verified` only when every check passes (or is marked
  `not-applicable` with a reason — a failed check cannot be
  marked `not-applicable` after the fact).
- If verification fails, the change returns to `in-execution`
  (rework) or to `failed` (with the backout decision in §6.5).
  A failed verification is never "closed anyway".
- **Automated verification** (an adapter running the checks) is
  allowed where the adapter supports it — but the adapter is
  the verifier only if it did not execute the change. An
  adapter that executed and then "verified" its own work is
  refused by the same rule as a human self-verifier.

## 7. Change calendar and conflict detection

### 7.1 The calendar

The change calendar is a view over scheduled changes (and
maintenance windows), not a separate record type: every change
with a `scheduledStart`/`scheduledEnd` appears on it. The
calendar shows, per window: the change, its CIs, its risk, its
state, and any overlapping changes or maintenance. Maintenance
windows are themselves records (`maintenanceWindow`: id, name,
CI scope, start/end, timezone, owner, reason) so that a change
can be checked against them.

### 7.2 Conflict detection

A **conflict** exists when two changes (or a change and a
maintenance window) overlap in time **and** share at least one
CI (or a CI that depends on a shared CI — see the CMDB
`depends-on` relationship), or when a change overlaps a
freeze/blackout period (a managed list of dates/times when
changes are forbidden, e.g. a business-critical event).
Conflict detection runs:

- At scheduling time (`approved → scheduled`): a conflict is a
  warning that requires an explicit override (operator with
  `itsm.change:write` + a reason, audited) — or a hard refusal,
  per policy (**Recommendation:** hard refusal for
  freeze/blackout overlap; overridable warning for CI overlap
  where the operator judges the changes compatible).
- At the execution gate (§6.1): re-checked. A conflict that
  appeared after scheduling blocks execution until resolved.
- On CI change: if a change's CI set grows after approval, the
  revalidation rule (§5.6) fires *and* the conflict check
  re-runs.

A conflict is a **record** (id, the two overlapping items, the
shared CIs, the overlap window, state `open / resolved /
overridden-with-reason`, resolver, timestamp), not a transient
UI warning — so that "we knew about the overlap and accepted
it" is provable later.

### 7.3 Freeze / blackout periods

Managed data: `{ name, start, end, timezone, scope (all CIs |
named CIs/services), reason, createdBy }`. A change scheduled
inside a freeze for its scope is refused at scheduling and at
the gate. Emergency changes may override a freeze only with an
explicit freeze-override permission and a reason (audited) —
**Unresolved decision** whether any emergency may override a
freeze at all; **Recommendation:** yes, but only ECAB-approved
emergencies, and the override is itself an audit event.

## 8. Standard-change templates

A template is a managed record: `id`, `name`, `description`,
`version`, `active`, `steps` (the implementation plan template),
`verificationPlan` template, `backoutPlan` template, `riskLevel`
(ceiling — an instance may not exceed it), `allowedCiClasses`
/ `allowedCiScope`, `allowedWindows` (when instances may run),
`approvalPolicyId` (usually the pre-approval), `createdBy`,
audit. Instantiating a template creates a change with the
template's fields copied in and `templateId`/`templateVersion`
pinned. Editing a template creates a new version; in-flight
instances keep theirs. **Unresolved decision:** whether
template management is Admin-only or a `catalog:manage`-style
permission; **Recommendation:** a dedicated
`itsm.change-template:manage` permission, Admin by default.

## 9. Unresolved decisions (consolidated for this document)

1. Retrospective-approval deadline for emergency changes (§3.1).
2. ECAB approval expiry default — 60 min proposed (§5.1).
3. On-behalf CAB decision recording — proposed: no (§5.3).
4. Per-step dry-run capability matrix (§6.2).
5. Freeze override by emergency changes (§7.3).
6. Template-management permission (§8).
7. Whether partial execution must be declared in advance —
   proposed: yes (§6.4).
8. Exact new error codes (`UNSUPPORTED_CAPABILITY`, `CONFLICT`)
   — with the architecture doc (§5.1).

## 10. Traceability

| Master-spec area | Section above |
|---|---|
| §4.2 three creation paths, one model | §2 |
| §4.2 Standard / Normal / Emergency | §3 |
| §4.2 lifecycle Draft → Closure | §4 |
| §4.2 safety: dry-run/diff, backup-before-apply, conflict detection, no promised rollback | §6, §7 |
| §4.2 change calendar | §7 |
| §4.9 approval service (change application) | §5 (shared contract: domain model §7) |
| §4.2 field model | §4.1 |
