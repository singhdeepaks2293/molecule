# Molecule ITSM — ECA Design Note: Workflow Service Identity, Chain Depth, and Seed Rules (Step 5)

**Status: DESIGN NOTE ONLY — NOT IMPLEMENTED. This is the S-11
deliverable: the workflow service-identity/authorization model and
the numeric max chain depth. No rule in this note executes today; no
service identity exists in code today. Nothing here grants a
permission or creates a rule.**

- **Date:** 2026-12-01
- **Step:** Step 5 (shared events), Track B — design note
- **Decides:** the S-11 deliverable (service identity + max chain
  depth) and the Step 5 ECA scope: condition language subset, the 4
  seed rules, versioning, and auditability. It does not decide the
  notification sink (OPEN-10), the rule-3 window condition
  (OPEN-11), or the SLA-breach event name (OPEN-12).
- **Governing sources:** `MOLECULE_ITSM_OPEN_DECISIONS.md` (S-11 +
  the 2026-12-01 Kafka mandate update; S-10; D-05 SoD),
  `MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md` (§§2, 5, 7, 11),
  `MOLECULE_ITSM_EVENT_CATALOGUE.md` (§§2–4, 8),
  `MOLECULE_ITSM_CONSUMER_CONTRACT.md` (§§1–4, 7.1),
  `docs/phase-c-contract.md` (Step 2 outbox; Step 4 SLA +
  knowledge methods), `MOLECULE_ITSM_PERMISSION_MATRIX.md` (D-01,
  OPEN-6).
- **Legend:** **[VERIFIED]** checked against the repo or a governing
  doc. **[DECIDED]** user decision record 2026-12-01. **[PROPOSED]**
  this note's recommendation, not a decision. **[OPEN]** unresolved.

## 0. Scope line (S-11, DECIDED)

**ITSM phase ships:** event-condition-action rules scoped to ITSM
aggregates, with THEN actions as separate engine domain operations,
each emitting its own event with `causation_id`; approval-request
creation only (approval ≠ execution); deterministic checks shipped
as rules first.

**Later shared phase:** cross-module rules, scheduled/time-based
triggers, multi-step human-task orchestration, and anything executing
device changes (always approval → execution → verification). Kafka is
never the workflow engine in either phase.

**Consequence applied in this note:** time-window and correlation
conditions (Architecture §7.1) are **not** in the ITSM phase. They
are refused with `UnsupportedCapability` at rule-save time (§4.3) —
they belong to the later shared phase, where cross-module correlation
is the point. A rule that needs "3 critical alerts for one CI in 15
min" cannot be expressed in Step 5, and the engine must say so
plainly rather than evaluating it leniently or partially.

## 1. Service identity `system:eca`

### 1.1 What it is

`system:eca` is a **service identity**, not a user. It is the actor
under which the ECA rules engine performs its THEN actions. Every
action event it causes carries `actor: { type: "service", id:
"system:eca" }`, so the audit trail and the event stream both show
that a rule acted — never a human, never "the system" in the abstract.

- It has **no session, no password, no TOTP, no recovery codes**.
  It cannot log in, cannot hold a UI session, and cannot be granted
  permissions through the normal role-assignment UI. Its permissions
  are fixed by this design and enforced by the engine, not by a role
  row an Admin can edit into something broader.
- It is **not** a fifth built-in role. Roles are for users; service
  identities are engine-owned principals with a fixed, minimal
  permission set. Conflating the two would let an Admin widen the
  workflow engine's authority by editing a role.
- It acts **only** when a rule fires on a delivered event. It never
  initiates an operation on its own, never polls, never acts on a
  timer (no scheduled triggers in this phase — §6).

### 1.2 Minimal permissions it holds

| Capability | Permission / method | Status |
|---|---|---|
| Evaluate SLA on a record | `itsm.sla:read` — the permission the existing `itsm.sla.evaluate` method checks (Step 4 contract: SLA read methods incl. `evaluate` gate on `itsm.sla:read`) | **[VERIFIED]** method + gate exist (Step 4, `rust/src/itsm_step4.rs`) |
| Emit a notification | Notification emission — **no method exists yet** (see §1.3). Proposed permission `itsm.notification:send` (PROPOSED name; Track A / user to confirm — OPEN-10) | **[OPEN]** |
| Read the record a rule acts on | The `:read` permission of the record's class, only as needed to evaluate a condition that the event payload cannot answer (rule 3, §5). No blanket read grant | **[PROPOSED]** — narrowly scoped, see §5, rule 3 |

That is the whole set. `system:eca` holds **no** `itsm.*:write`,
no `itsm.change:approve`, no `itsm.approval:decide`, no
`itsm.change:execute`, no `itsm.change:verify`, no `integration:admin`,
no `search:admin`, no `ml:configure`, and none of the AAA write
permissions. If a future rule needs a new action, the permission for
that action is added here by a design amendment and a user decision —
never by widening the identity silently.

**Enforcement:** every THEN action is executed through the engine
with `system:eca` as the caller, and the engine checks that
identity's permissions exactly as it checks a user's (Permission
Matrix §4: engine-enforced, never UI-only; unknown ≠ allowed). If
the identity lacks the permission for an action, the action fails
with `PERMISSION_DENIED`, the failure is audited with the rule id
and the missing permission named, and the rule run is marked failed
(§6.3) — the engine never escalates, never falls back to an Admin's
authority, and never borrows the triggering user's session.
**A workflow never acts with the triggering user's authority**
(Architecture §7.2 rule 2).

### 1.3 What it can NEVER do

- **No device execution.** No AAA intent application, no device
  changes, no AWX job, no production-device contact of any kind
  (Architecture §7.3). A rule whose action would touch a device is
  refused at rule-save time with `VALIDATION_FAILED`.
- **No approvals on its own authority.** It cannot approve or reject
  anything — not a change (`itsm.change:approve`), not a generic
  approval (`itsm.approval:decide`), not its own actions. It may
  *create* an approval request (the request is a fact; the decision
  is a human's) and then it stops (Architecture §7.2 rule 4;
  approval ≠ execution). A rule that would decide an approval is
  refused at rule-save time.
- **No secrets access.** No `secret:reference:read` / `manage`,
  no secret values in conditions, actions, notifications, or rule-run
  records (Architecture §§2.6, 7.3). A condition referencing a
  secret-bearing field is refused at rule-save time.
- **No record writes outside its named actions.** It cannot edit an
  incident, transition a change, or write a custom-field value,
  because it holds no `:write` permission. Assignment actions in
  the Architecture §7.2 worked example ("assign to the network
  on-call group") are **not** in the Step 5 seed rules for exactly
  this reason — assignment needs `itsm.incident:write`, which
  `system:eca` does not hold. If assignment-by-rule is wanted later,
  it needs its own decision and its own permission grant, recorded
  here first.
- **No self-modification.** It cannot create, update, enable, or
  disable rules. Rule administration gates on `events:manage`
  (Permission Matrix, Step 5 section) and is a human Admin operation.
- **No impersonation.** It cannot act as another user, cannot mint a
  session, and its actor id is always literally `system:eca` — a
  rule-run record that shows any other actor is a defect.

### 1.4 The notification gap (honest statement)

Seed rules 2–4 (§5) have `notification.send` as their action. **No
notification method exists in the engine today** — verified
2026-12-01 by searching `rust/src/*.rs` and `docs/phase-c-contract.md`:
the only notification mentions are the Architecture §7.2 worked
example's `itsm.notification.sent` event name and the Catalogue's
"notification service" as a typical consumer.

**Correction (verification, 2026-12-01):** Track A implemented
`notification.send` as a Step 5 ECA action type: it resolves
recipients from `payload.*` paths in the triggering event and emits
one `itsm.notification.sent` event per recipient into the outbox,
with `causation_id` set to the triggering event and the same
`correlation_id` (verified in `rust/src/events.rs` and by a live
DLQ probe: a `notification.send` rule produced `itsm.notification.sent`
events). The sink is event-only emission, per the Domain Model
("notification is an outbox event, not an in-app-only toast") — there
is deliberately no separate notification store, no delivery channel,
and no standalone `itsm.notification:send` permission; the action
runs as the `system:eca` service identity, internal to the engine.
**Rules 2–4 therefore execute in Step 5.** What remains open
(OPEN-10, narrowed): group references are named, not expanded —
`payload.assignmentGroup` names a group but nothing fans the
notification out to individual members yet, and no in-app inbox or
delivery channel consumes `itsm.notification.sent` yet; the event
is the record, and future consumers (ES indexer, Laya) read it
from the stream. Rule 1 is fully executable from Step 5 because
`itsm.sla.evaluate` already exists.

## 2. Max chain depth = 5 (DECIDED by this note — S-11 deliverable)

**Max chain depth is 5.** This is the number S-11 left open
("a numeric max chain depth (enforcement is decided; the number is
set) in the Step 5 design note") — this note sets it.

### 2.1 What "depth" counts

- **Depth 0:** a user-originated event — an event whose
  `causation_id` is null (a human created an incident, approved a
  change, published an article). No rule has run in its chain.
- **Depth N+1:** an event emitted by a rule execution whose
  triggering event was at depth N. Each rule execution that emits
  an event increments the depth of the events it causes by exactly 1.
- Depth counts **rule executions in the causation chain**, not
  events: a single rule execution that emits two events (e.g. an
  approval request + a notification) puts both at the same depth.
  A chain that passes through non-rule events (a human acts in the
  middle) restarts from that human's event — humans break chains;
  only rule executions extend them.
- The chain is walked via `causation_id` on the envelope
  (Architecture §4; Consumer Contract §1). The dispatcher resolves
  the chain from outbox records; a `causation_id` that points to an
  event outside retention (or to an event the dispatcher cannot
  resolve) is treated as depth-unknown, and the rule is **not**
  fired — fail-closed, never assumed to be depth 0.

### 2.2 Enforcement — what happens at depth 5

- A rule fires only if the execution it would perform is at depth
  **≤ 5**. Concretely: when an event at depth 5 is delivered, no
  rule fires on it. The event itself is a valid domain fact and is
  delivered to all other consumers normally — only the *rule
  execution* is refused.
- The refusal is **recorded, never silent**: a rule-run record is
  written with outcome `skipped: max-chain-depth`, naming the rule,
  the triggering event, and the depth reached; the skip is audited.
  An operator inspecting a rule that "didn't fire" can see exactly
  why.
- The triggering event is **not dead-lettered** for this reason.
  Dead-letter means "delivery failed"; here delivery succeeded and
  the workflow layer deliberately declined to act. Dead-lettering
  it would invite a retry that must decline again.
- Depth is enforced **per chain**, not per rule and not globally:
  five different rules each firing once along one chain still
  exhausts the budget. The budget is a property of the chain's
  length, not of any single rule's appetite.

### 2.3 Why 5

- Deep enough for the realistic ITSM chains: incident → SLA evaluate
  → breach → notify (3 executions) and change approved → notify (1),
  with headroom for one more link (e.g. a future notify → linked-task
  rule) before the guard bites.
- Shallow enough that a runaway loop is caught quickly: the loop
  guard (§3) should prevent loops entirely; depth 5 is the backstop
  for chains the loop guard cannot see (different rules ping-ponging
  through different event types).
- It matches the Architecture §7.3 recommendation ("depth 5") — this
  note adopts that number rather than inventing a new one, and the
  adoption is the decision S-11 asked for.

## 3. Loop guard

In addition to the depth cap, a **loop guard** applies per rule:

> **A rule never fires on an event whose causation chain already
> contains a run of the same rule.**

Mechanics:

- Every rule execution records (rule id, rule version, triggering
  `event_id`) in the rule-run record (§6.3). The dispatcher, before
  firing rule R on event E, walks E's causation chain and asks:
  "has R already run anywhere in this chain?" If yes, R does not
  fire on E. The skip is recorded as `skipped: loop-guard` with the
  earlier run named.
- The guard is **per rule, per chain**: rule A firing twice in one
  chain is blocked; rules A and B alternating is allowed until the
  depth cap (§2) stops it. That is intentional — the depth cap is
  the backstop for multi-rule ping-pong; the loop guard is the
  precise instrument for self-loops.
- The guard reads the *recorded* run history, not the event types:
  two rules that emit the same event type do not trip each other's
  guard. Only the same rule re-running in its own chain trips it.
- A rule whose action emits an event of the same type it triggers
  on (e.g. a rule on `itsm.incident.updated` that updates the
  incident) is the canonical loop case: the first firing is allowed,
  the second firing on its own caused event is blocked by the guard,
  and any chain that somehow grows past it is stopped by depth 5.
  Such a rule should still be refused at save time if the loop is
  *obvious* (trigger type == action's emitted type with no
  narrowing condition) — the guard is the runtime safety net, not
  an excuse to save looping rules.

## 4. Condition language

Subset of Architecture §7.1, narrowed for the ITSM phase per §0.

### 4.1 What a condition may express

Conditions are **data** (stored, versioned rules — §6.1), not code.
No embedded scripts, ever. A condition evaluates over the triggering
event's envelope + payload:

- **Field paths** (dot notation): `event_type`, `entity.id`,
  `entity.type`, `actor.id`, `actor.type`, `correlation_id`,
  `aggregate_sequence`, and `payload.*` (e.g. `payload.priority`,
  `payload.category`, `payload.ci.id`). A path that does not exist on
  the event evaluates as *absent* (see `exists` below), never as an
  error that fails the run.
- **Operators:** `==`, `!=`, `<`, `<=`, `>`, `>=`, `in`, `contains`,
  `exists`. Literals are string / numeric / boolean / enum values
  only. `in` takes a literal list. `contains` applies to strings
  (substring) and lists (membership). `exists` takes a field path
  and is true when the path is present and not null.
- **Groups:** `AND` / `OR` groups, nestable; `NOT` on a group or a
  clause. No limit on nesting depth is set here beyond a sane
  implementation bound — **[OPEN]** Track A to state the bound;
  a condition deeper than the bound is refused at save time, not
  truncated.
- **Type discipline:** comparisons are type-checked at save time
  against the event type's declared payload shape (Catalogue §§3–9).
  Comparing `payload.priority == 5` (number vs. enum string) is a
  save-time refusal, not a runtime false. A condition referencing a
  field the event type never carries is a save-time refusal naming
  the field — it is not left to fail silently at runtime.

### 4.2 Validation at save time

A rule that cannot be parsed or validated is **rejected at
rule-save time with a typed error** (`VALIDATION_FAILED` naming the
clause), never evaluated leniently at runtime (Architecture §7.1).
Save-time validation checks, at minimum:

1. The trigger event type exists in the catalogue and is in the
   ITSM scope for this phase (cross-module triggers are refused —
   §6).
2. Every field path is valid for that event type's payload shape.
3. Every operator is valid for the compared value's type.
4. No time-window / correlation clause is present (§4.3).
5. The action is one of the permitted actions (§5) and the service
   identity holds the permission it needs (§1.2); an action the
   identity cannot perform is refused at save time, not discovered
   at runtime.
6. The rule does not reference secrets, device execution, or an
   approval decision (§1.3).

### 4.3 Explicitly refused in this phase

The following condition forms are **refused with
`UnsupportedCapability`** at rule-save time, with a reason string
naming the capability and the phase it belongs to:

- **Time-window conditions:** "N events of type T for the same
  aggregate/correlation within window W" (e.g. 3 critical alerts
  for one CI in 15 min).
- **Correlation conditions:** "event B within W after event A for
  the same `correlation_id`".
- **Threshold conditions on aggregates:** counts over event history
  and numeric thresholds beyond a single event's own payload fields.
  (A threshold *within* one event's payload — e.g.
  `payload.risk_threshold_percent > 80` on an `itsm.sla.warning` —
  is a plain field comparison and is allowed; a threshold *computed
  over many events* is not.)
- **Scheduled / time-based triggers:** no rule fires on a clock.
  Rules fire on delivered events only.

These belong to the later shared phase (S-11). Refusing them now —
with a named error rather than a silent subset — is what keeps the
ITSM engine honest about what it can express.

## 5. Seed rules

Four seed rules ship with Step 5. Their trigger / condition / action
semantics below are **exact**: an implementation that fires on a
different event, evaluates a different condition, or notifies a
different set of recipients does not implement the seed rule — it
implements a different rule.

**Enabled by default: all four.** Rationale: all four actions are
read-or-notify only — no record writes, no approvals, no device
actions, no state transitions. The blast radius of a seed rule firing
is one SLA evaluation or one notification, both auditable (§6.3).
Disabling is per-rule by an Admin (§6.2, §6.4); nothing about the defaults
prevents that. All four rules execute in Step 5 (see the §1.4
correction: `notification.send` emits `itsm.notification.sent`
events; there is no separate sink to wait for).

### Rule 1 — `seed.sla-evaluate-on-incident-created`

| Aspect | Semantics |
|---|---|
| Trigger | `itsm.incident.created` (Catalogue §3; Step 2 contract) |
| Condition | None (unconditional — every created incident gets an SLA evaluation) |
| Action | Call `itsm.sla.evaluate` on the created incident, as `system:eca` (permission `itsm.sla:read` — §1.2). `evaluate` computes due dates from policy + calendar, stores them on the record and in evaluations, and emits `itsm.sla.warning` / `itsm.sla.breached` / `itsm.sla.met` on transition into the state (Step 4 contract). `asOf` defaults to now |
| Causation | The evaluation's emitted events (if any) carry `causation_id` = the triggering `itsm.incident.created` `event_id`, same `correlation_id` |
| Idempotency | `evaluate` is idempotent for a given incident + `asOf` window: re-delivery of the same `itsm.incident.created` (same `event_id`) does not re-evaluate — the rule-run record (§6.3) dedupes on the triggering `event_id` |
| Notes | The rule does **not** decide whether an SLA applies — `evaluate` honestly reports "no SLA applies" when no policy matches (Step 4 contract). The rule does not create policies, calendars, or pauses — those stay Admin-only (`itsm.sla:manage`) |

### Rule 2 — `seed.notify-on-sla-breach`

| Aspect | Semantics |
|---|---|
| Trigger | `itsm.sla.breached` (Catalogue §8 — the canonical SLA event) |
| Condition | None beyond the trigger. The breach event itself is the verdict: it is emitted by the SLA evaluator on transition into breach (Step 4 contract), so the rule trusts it and does not re-evaluate |
| Action | `notification.send` to the **assignment group** of the breached entity **and** the **manager refs** recorded on that entity. Recipients are resolved from the entity record at fire time (group + manager refs as stored on the record), not from the event payload — the payload carries `sla{type, target, breached_at}` + `entity{type,id}` only (Catalogue §8) |
| Idempotency | **Idempotent per breach-transition event.** One `itsm.sla.breached` event (one `event_id`) produces at most one notification. A second, distinct breach event for the same entity (a later breach after a met/re-breach cycle) is a new fact and notifies again — that is correct, not a duplicate. Re-delivery of the same `event_id` never re-notifies |
| Notification content | Entity id + type, SLA type + target, `breached_at`. Never secret values, never credentials, never free-text record bodies beyond what the recipient is already permitted to read (Architecture §7.3) |
| Notes | **Event-name caveat (OPEN-12):** Catalogue §3 also lists `itsm.incident.sla_breached` ("emitted by the SLA evaluator"). The Step 4 contract says `itsm.sla.evaluate` emits `itsm.sla.warning` / `itsm.sla.breached` / `itsm.sla.met`. This rule subscribes to `itsm.sla.breached` (the §8 canonical name, matching the emitting method). If `itsm.incident.sla_breached` is ever emitted as a second event for the same breach, this rule must subscribe to exactly one of them — subscribing to both would double-notify. Track A to confirm only one is emitted. The rule does **not** fire on `itsm.sla.warning` / `itsm.sla.at_risk` — warnings are not breaches, and notifying on warnings is a different rule an Admin may add later |

### Rule 3 — `seed.notify-on-change-approved-without-window`

| Aspect | Semantics |
|---|---|
| Trigger | `itsm.change.approved` (Catalogue §4; Step 3 contract) |
| Condition | **The approved change has no scheduled window.** Exact semantics: the change record has no `scheduled_start` / `scheduled_end` and no `window_id` (cf. `itsm.change.scheduled`, Catalogue §4) at the time the rule evaluates |
| Action | `notification.send` to the **requester** and the **owner** of the change (as stored on the change record) |
| Idempotency | One `itsm.change.approved` event (one `event_id`) produces at most one notification. Re-delivery never re-notifies. A later approval (e.g. after `approval_revoked` + re-approval) is a new event and notifies again |
| Notes | **Condition-source caveat (OPEN-11):** the `itsm.change.approved` payload per Catalogue §4 is `approval_id, decided_by, reason, quorum_met` — it carries **no** scheduling information. The condition therefore cannot be evaluated from the event alone. The rule engine must fetch the change record (authorized read, §1.2) to check for a scheduled window at fire time. If the fetch is refused or the record cannot be read, the run records `failed: condition-unresolvable` — it must not guess, and must not default to notifying. Alternative (Track A decision): extend the `itsm.change.approved` payload with a `scheduled_window: null \| {…}` field so the condition is event-local. Either way, the *semantics* ("no scheduled window at approval time") do not change; only where the fact is read from. The rule notifies only when the condition is true — an approved change *with* a window produces no notification from this rule |

### Rule 4 — `seed.notify-on-knowledge-published`

| Aspect | Semantics |
|---|---|
| Trigger | `itsm.knowledge.published` (Catalogue §8) |
| Condition | None beyond the trigger |
| Action | `notification.send` to the **author** of the article and the **owners of records linked to the article** (`itsm.knowledge.linkRecord` links — Step 4 contract) |
| Idempotency | One `itsm.knowledge.published` event (one `event_id`) produces at most one notification per recipient set. Re-delivery never re-notifies. A re-publish that emits a new `itsm.knowledge.published` event (new version) notifies again — that is a new publication, not a duplicate |
| Notes | **Event-name caveat:** Catalogue §8 marks `itsm.knowledge.published` "(proposed)". The Step 4 contract has an `itsm.knowledge.publish` *method* (gated on `itsm.knowledge:write`, reviewer ≠ author SoD) — whether that method emits an event of exactly this name is **not verified** in this note. Track A to confirm the emission name; if the method emits a differently-named event, this rule's trigger follows the emitted name and this note is amended — the rule is not silently re-pointed. Notification content is the article id/title + version; never the article body beyond what the recipient may already read |

### 5.1 What the seed rules deliberately do NOT do

- No assignment (needs `itsm.incident:write` — §1.3).
- No approval-request creation. The Architecture §7.2 worked example
  includes "create a linked task" and approval-request creation as
  workflow capabilities, and S-11 allows approval-request creation
  in the ITSM phase — but no seed rule exercises it, because no seed
  use case in the catalogue requires it yet. The capability exists
  in the action set; the seed set does not use it.
- No linked-task creation (same reasoning — capability available,
  no seed rule uses it).
- No notifications to external channels (email, chat, webhook).
  "Notification" in this phase means the in-app notification sink
  Track A defines (OPEN-10). External delivery is a later step.

## 6. Rule versioning, enable/disable, auditability

### 6.1 Versioning

- A rule is a stored, versioned record. **An update creates a new
  version; old versions are retained** (never overwritten, never
  deleted silently). A rule-run record names the rule id **and**
  the version that ran, so a past run is always interpretable
  against the definition that produced it.
- A new version takes effect for events arriving after the version
  is saved. Events already delivered under the old version are not
  re-evaluated under the new one (no retroactive re-firing).
- Deleting a rule is a soft delete (reason required, audited) in the
  `itsm.record:delete` spirit — the definition and its run history
  are retained for audit. Whether rule deletion reuses
  `itsm.record:delete` or a dedicated permission is **[OPEN]**
  (Track A / Permission Matrix follow-up); until decided, deletion
  gates on `events:manage` and is recorded as such.

### 6.2 Enable / disable

- A rule can be **disabled without deleting it**. Disabling takes
  effect for **events arriving after the disable**. Events already
  delivered (and runs already in flight) are not retroactively
  cancelled by the disable — an in-flight run finishes, and its
  outcome is recorded. (This resolves Architecture §7.2 rule 6's
  "in-flight runs finish or are cancelled per policy —
  **[UNRESOLVED]**" as: **finish**.)
- A disabled rule never fires, never evaluates conditions, and
  writes no run record for events it skips (there is nothing to
  audit about a rule that was off — the disable itself is the audit
  record). Re-enabling resumes firing for events arriving after the
  re-enable.
- Enable/disable gates on `events:manage` (Permission Matrix, Step 5
  section).

### 6.3 Rule runs auditability

Every rule execution (fire, skip, or failure) writes a rule-run
record containing, at minimum:

| Field | Meaning |
|---|---|
| `rule_id` / `rule_version` | Which definition ran |
| `triggering_event_id` / `triggering_event_type` | The delivered event that caused the evaluation |
| `condition_result` | `true` / `false` / `not-evaluated` (unconditional rule) / `unresolvable` (OPEN-11 case) + the clause that decided it, where applicable |
| `action_outcomes` | Per action: `succeeded` / `failed` / `skipped` (+ reason code: `max-chain-depth`, `loop-guard`, `no-recipients-resolved`, `permission-denied`, …) and the `event_id` of any event the action emitted |
| `depth_at_fire` | Chain depth at which the rule fired (or would have fired) |
| `duration_ms` | Evaluation + action time |
| `actor` | Always `system:eca` for the actions; the triggering event's actor is recorded separately and never conflated with it |

Rule-run records are audit-adjacent data: they are retained per the
audit retention posture, they never contain secrets, and a failed
action does not silently vanish — it retries per Consumer Contract
§3.2 or dead-letters (Architecture §7.2 rule 5).

### 6.4 Admin disable procedure (how an Admin disables a seed rule)

1. Open the rules administration (Step 5 UI, Track C) and select the
   rule (e.g. `seed.notify-on-sla-breach`).
2. Disable it. The operation requires `events:manage` (Admin holds
   it). The disable is audited (who, when, which rule + version).
3. Effect is immediate for events arriving after the disable; runs
   already in flight finish (§6.2). No restart, no redeploy.
4. Re-enabling is the same operation in reverse, equally audited.
   There is no "delete the seed rule to turn it off" path — disable
   is the off switch; deletion is a separate, soft-delete operation
   (§6.1).

## 7. Non-goals (explicit)

- **No cross-module rules.** A rule's trigger and condition may
  reference ITSM aggregates only. "Critical incident → freeze change
  queue → notify network on-call" is the later shared phase's
  example (S-11 decision update) and is refused at save time in
  Step 5.
- **No scheduled triggers.** No rule fires on a clock, a cron, or a
  time passing. Rules fire on delivered events only.
- **No multi-step orchestration.** No human-task chains, no
  wait-for-approval-then-continue, no branching workflows. One
  trigger → one condition evaluation → the rule's actions, each
  independent. If an action needs a human decision, the rule creates
  the approval *request* and stops.
- **No device execution.** (§1.3.)
- **Kafka never the workflow engine.** Kafka carries events; the
  in-engine ECA rules engine decides. A consumer that tried to
  implement workflow logic on the Kafka side (stream processing,
  ksqlDB-style rules) would be a second workflow engine and is
  outside this design.
- **No rule may grant itself authority.** Rules cannot change
  permissions, cannot widen `system:eca`, and cannot act on records
  outside the permissions in §1.2.

## 8. Open items (this note)

- **OPEN-10 — Notification fan-out for seed rules 2–4 (narrowed by verification, 2026-12-01).** `notification.send` exists as an ECA action type emitting `itsm.notification.sent` into the outbox (event-only, per the Domain Model); rules 2–4 execute. What is still undecided: whether group references (`payload.assignmentGroup`) should be expanded to individual members, whether an in-app inbox or delivery channel should consume `itsm.notification.sent`, and whether a standalone `itsm.notification:send` permission is needed (the action currently runs as `system:eca`, internal to the engine). Until decided, a notification names its recipient reference but fans out to nobody beyond the event stream. (Also recorded in the Permission Matrix, Step 5 section.)
- **OPEN-11 — Rule 3's "no scheduled window" condition source.**
  The `itsm.change.approved` payload carries no scheduling data
  (Catalogue §4). Decide: (a) rule engine fetches the change record
  at fire time (needs the §1.2 scoped read), or (b) extend the
  `itsm.change.approved` payload with `scheduled_window`. Track A
  decision; semantics unchanged either way.
- **OPEN-12 — `itsm.sla.breached` vs `itsm.incident.sla_breached`.**
  Catalogue §3 lists `itsm.incident.sla_breached` and §8 lists
  `itsm.sla.breached` for the same fact; the Step 4 contract says
  `itsm.sla.evaluate` emits `itsm.sla.breached`. Track A to confirm
  exactly one is emitted, and amend the catalogue if both exist.
  Rule 2 subscribes to `itsm.sla.breached` only.
- **OPEN-17 — Condition nesting bound.** §4.1 leaves the maximum
  AND/OR nesting depth to Track A. A condition deeper than the bound
  is refused at save time, not truncated.
- **OPEN-18 — Rule deletion permission.** §6.1: whether rule
  soft-delete reuses `itsm.record:delete` or gates on
  `events:manage` (current interim position). Needs a decision
  before the rules UI ships.
- **OPEN-19 — `itsm.knowledge.published` emission.** Catalogue §8
  marks the event "(proposed)"; the Step 4 `itsm.knowledge.publish`
  method exists. Track A to confirm the method emits an event of
  exactly this name (rule 4's trigger depends on it).

## 9. What was NOT verified in this pass

- Whether `itsm.knowledge.publish` emits `itsm.knowledge.published`
  (or any outbox event) — the Step 4 contract lists the method but
  this note did not trace its emission site in `rust/src/itsm_step4.rs`.
  Recorded as OPEN-19 rather than asserted.
- Whether `itsm.sla.evaluate` emits `itsm.incident.sla_breached` in
  addition to `itsm.sla.breached` — the Step 4 contract names only
  the `itsm.sla.*` forms; recorded as OPEN-12 rather than asserted.
- The exact recipient shape of "assignment group + manager refs" on
  an incident/change record (field names) — rule 2's recipient
  resolution is specified semantically (§5, rule 2) and Track A must
  bind it to the actual record fields.
