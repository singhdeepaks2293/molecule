# Molecule — Native ITSM Domain Model

> **Status: ARCHITECTURE ONLY — NOT IMPLEMENTED.**
> Nothing in this document describes code that exists today. Labels
> **Verified / Assumption / Recommendation / Unresolved decision**
> are used as defined in `MOLECULE_ITSM_ARCHITECTURE.md` §0.
> This document covers master-spec §4.1 (incident), §4.3 (problem),
> §4.4 (service requests), §4.6 (catalog), §4.7 (SLA), §4.8
> (knowledge), and §4.9 (reusable approval service — overview here,
> full change-approval detail in `MOLECULE_ITSM_CHANGE_MANAGEMENT.md`
> §5). The CMDB (§4.5) and change management (§4.2) have their own
> documents. Field-level definitions for every field named here are
> in `MOLECULE_ITSM_FIELD_DICTIONARY.md`; custom-field mechanics in
> `MOLECULE_ITSM_CUSTOM_FIELDS_AND_EXTENSIONS.md`.

## Common rules for every record type

These apply to incidents, problems, requests, changes, knowledge
articles, catalog items, and CIs alike. They are stated once here so
the per-type sections do not repeat them.

1. **Identity.** Every record has a stable, opaque `id` (UUID,
   engine-generated) and a human-readable `number`
   (e.g. `INC-000123`, `PRB-000045`, `REQ-000078`, `CHG-000032`,
   `KB-000011`) assigned by the engine from a per-type sequence.
   The `number` is what humans quote; the `id` is what APIs use.
   Numbers are never reused, even if a record is deleted (see
   rule 7).
2. **Five separate states.** Lifecycle, approval, execution,
   verification, and sync state are separate fields
   (architecture doc §7). A record type that has no meaningful
   execution state (e.g. a knowledge article) records execution as
   `not-applicable` explicitly — never by leaving the field absent
   in a way a reader could mistake for "done".
3. **Audit.** Every creation, transition, assignment, comment,
   approval decision, execution, verification, and sync attempt is
   an entry in the existing hash-chained audit (actor, action,
   resource, result, reason). The audit is the proof; the record's
   current fields are the summary.
4. **Optimistic concurrency.** Every mutable record carries
   `version` (integer, starts at 1, increments on every mutation).
   Updates pass the version read; a mismatch returns `CONFLICT`.
5. **Provenance.** Every record carries `createdBy`,
   `createdAt`, `updatedBy`, `updatedAt` (UTC instants), and a
   `source` (`ui | api | sdk | adapter:<system> | import`) plus,
   for adapter/imported records, the external system's id and the
   last-sync information. Provenance is never overwritten by a
   later edit.
6. **No fake data.** A field the system does not know is empty /
   `null` / `unknown` — never an invented value, never a plausible
   default presented as measured. Laya suggestions are labelled
   suggestions with provenance and are never stored as record facts
   without a recorded human decision.
7. **Deletion.** **Recommendation:** ITSM records are not hard-
   deleted by default. Deletion, where offered at all, is a
   soft-delete (`deletedAt`, `deletedBy`, excluded from lists and
   search) with an audit entry, and only for roles holding an
   explicit delete permission that the built-in roles do not carry
   by default. **Unresolved decision:** whether any ITSM record
   type supports hard delete, and under what retention rule.
   (Note the existing AAA precedent: **Verified** — there is no
   `users.delete` in Phase C; suspend/disable + revoke-sessions is
   the lifecycle. ITSM follows the same caution.)
8. **Linking.** Records link to each other by `id` (incident →
   problem, problem → change, request → change, any record → CI,
   any record → knowledge article). Links are first-class rows
   with their own type, creator, and timestamp — not free text.
   Deleting or closing a record never silently deletes its links;
   the link history remains.
9. **Comments and work notes.** Every record type has an ordered,
   append-only comment/work-note thread (author, timestamp, body,
   visibility: `internal | requester-visible`). Comments are never
   edited in place; a correction is a new comment. This is what
   makes "who knew what, when" answerable.
10. **Attachments.** Attachments are metadata in the DB (name,
    size, content hash, uploader, timestamp) with content stored
    as files under the data directory (never as blobs in SQLite —
    **Recommendation**). Attachment content is never indexed by
    FTS5/Elasticsearch and never placed in outbox payloads.

## 1. Incidents (§4.1)

### 1.1 What an incident is

An incident is an unplanned interruption to, or reduction in the
quality of, a service — in Molecule's context, overwhelmingly a
network service (a device, link, VPN, wireless, or AAA service is
down or degraded). An incident is **not** a change, **not** a
problem, and **not** a request; if the reporter is really asking
for something new, the record is a service request (§3), and if
the team is investigating a recurring underlying cause, that is a
problem (§2). Reclassification is an explicit, audited action —
never a silent relabel.

### 1.2 Lifecycle

```
New ──► Triaged ──► In Progress ──► Pending ──► In Progress ──► Resolved ──► Closed
 │          │            │              │                           │            ▲
 │          │            │              └────── (awaiting info /    │            │
 │          │            │                     vendor / change)     │            │
 └──────────┴────────────┴──────────────────────────────────────────┘            │
            (any state ──► Cancelled, with reason; Cancelled is terminal)       │
                                                                                 │
                                          Resolved ──► In Progress (reopened,   │
                                          with reason; reopen count increments)  │
```

State rules (engine-enforced):

| Transition | Rule |
|---|---|
| `new → triaged` | Requires assignee or assignment group, and a confirmed category + priority (see §1.4). |
| `triaged → in-progress` | Work has started; `workStartedAt` set. |
| `in-progress → pending` | Requires a pending reason (`awaiting-requester`, `awaiting-vendor`, `awaiting-change`, `awaiting-maintenance`) and, for `awaiting-change`, a linked change record. SLA clock behaviour on pending is defined by the SLA policy (§5), not by the incident. |
| `pending → in-progress` | Resume; pending time is recorded for SLA accounting. |
| `* → resolved` | Requires a resolution code and resolution notes (see §1.5). From `new`/`triaged` directly is allowed only with a resolution code of `duplicate`, `not-an-incident`, or `resolved-by-requester` — the engine refuses a bare `new → resolved` with a "fixed" code, because nothing was diagnosed. |
| `resolved → closed` | Closure is a separate step from resolution (approval ≠ execution ≠ verification, applied here: resolving is the fix, closing is the confirmation). **Recommendation:** closure requires either requester confirmation, expiry of a confirmation window (default 5 days — unresolved decision), or an operator close with a reason. Auto-closure, if enabled, is a policy decision recorded in audit, never silent. |
| `resolved → in-progress` | Reopen, with reason; `reopenCount` increments; SLA re-breach is recomputed (§5). |
| `* → cancelled` | Any non-terminal state; requires a reason; terminal. Cancelled ≠ closed and is reported separately. |

**Terminal states:** `closed`, `cancelled`. No transition leaves a
terminal state except reopen from `resolved` (which is not
terminal). **Unresolved decision:** whether `closed` incidents may
be reopened at all, or whether a reopened closure must spawn a new
incident linked to the old one. **Recommendation:** reopen of a
closed incident creates a new incident linked to the original, so
SLA history of the original is never rewritten.

### 1.3 Information model — incident

Canonical fields (full definitions in the field dictionary):

| Group | Fields |
|---|---|
| Identity | `id`, `number` (`INC-…`), `version`, `source`, `externalId` (if synced) |
| Classification | `title`, `description`, `category` (network hierarchy — see below), `subcategory`, `service` (affected service, free text + optional catalog link), `configurationItemId` (link to CMDB CI, optional but **Recommendation:** required before `resolved` for network incidents where a CI is known), `impact`, `urgency`, `priority` (derived — see §1.4) |
| People | `reporterId` (who reported; may be an operator on behalf of a requester — `reportedForId` is separate), `assigneeId`, `assignmentGroup`, `watchers[]` |
| Lifecycle | `lifecycleState`, `resolutionCode`, `resolutionNotes`, `resolvedAt`, `closedAt`, `cancelledReason`, `reopenCount` |
| Time | `createdAt`, `updatedAt`, `workStartedAt`, `firstResponseAt`, `resolvedAt`, `closedAt`, `slaDueAt` (per target, see §5) |
| Relations | `linkedProblemId`, `linkedChangeIds[]`, `linkedIncidentIds[]` (duplicates, related), `linkedKnowledgeIds[]`, `parentIncidentId` (for major-incident children) |
| SLA | `slaPolicyId`, `responseBreached`, `resolutionBreached`, `slaPaused` (see §5) |
| Approval / execution / verification / sync | `approvalState`, `executionState` (`not-applicable` unless a fix action was executed via a change), `verificationState`, `syncState` per target |
| Extensions | Custom-field values (see custom-fields doc); comments/work notes; attachments metadata |

**Category taxonomy (Recommendation, network-first):** a two-level
hierarchy, engine-validated against a managed list (not free text,
so reporting works): `network.device-down`, `network.link-down`,
`network.latency-loss`, `network.vpn`, `network.wireless`,
`network.dns-dhcp`, `network.aaa-auth`, `network.firewall`,
`network.routing-switching`, `network.capacity`,
`service.application`, `service.security-event`,
`other`. **Unresolved decision:** the final taxonomy and whether
categories are tenant-configurable in phase 1 or fixed. Subcategory
is free text constrained by a per-category suggestion list.

### 1.4 Priority — impact × urgency, engine-derived

Priority is **derived by the engine** from `impact` × `urgency`
on a fixed matrix, never typed in by hand and never overridden
without an audited override record (`priorityOverride`,
`priorityOverrideBy`, `priorityOverrideReason`).

|  | Urgency 1 — Critical | Urgency 2 — High | Urgency 3 — Medium | Urgency 4 — Low |
|---|---|---|---|---|
| **Impact 1 — Enterprise-wide** | P1 | P1 | P2 | P3 |
| **Impact 2 — Multiple teams/sites** | P1 | P2 | P3 | P4 |
| **Impact 3 — Single team/site** | P2 | P3 | P4 | P5 |
| **Impact 4 — Single user/device** | P3 | P4 | P5 | P5 |

**Assumption:** the 5-level priority scale (P1–P5) matches the
master spec's intent; if the spec's SLA section assumes P1–P4,
the matrix collapses P5 into P4 at implementation time — the
derivation rule, not the scale, is the architectural commitment.
Impact/urgency definitions (number of users affected, business
criticality, workaround availability) are defined in the field
dictionary and should be shown as guidance in the UI, not hidden.

### 1.5 Resolution codes

Engine-validated closed list (no free-text resolution codes, so
reporting is meaningful): `fixed`, `fixed-by-change`,
`workaround-applied`, `duplicate`, `not-an-incident`,
`resolved-by-requester`, `vendor-fix`, `no-fault-found`,
`known-error` (requires a linked problem/known-error record).
Resolution notes are mandatory for every code except `duplicate`
(which requires the duplicate target instead). A resolution code
of `known-error` without a linked problem is refused.

### 1.6 Major incidents

**Recommendation:** a major incident is an incident with a
`majorIncident` flag (set by rule — e.g. P1, or manually by an
operator with `itsm.incident:write`) plus: a dedicated
major-incident manager, a comms thread (requester-visible updates
on a schedule), child incidents linked via `parentIncidentId`,
and a post-incident review task linked to a problem record.
Major-incident declaration and de-escalation are audited
transitions, not flag toggles. **Unresolved decision:** whether
major-incident management is in the first ITSM phase or a later
one; the model reserves the fields either way.

### 1.7 Illustrative example (documentation only — not a real record)

```json
{
  "number": "INC-000123",
  "title": "Core switch uplink flapping at Site B",
  "category": "network.link-down",
  "impact": 2, "urgency": 2, "priority": "P2",
  "lifecycleState": "in-progress",
  "assigneeId": "user:operator-1",
  "configurationItemId": "ci:switch-site-b-core-01",
  "linkedProblemId": null,
  "slaPolicyId": "sla:network-p2"
}
```

## 2. Problems (§4.3)

### 2.1 What a problem is

A problem is the (unknown or known) underlying cause of one or
more incidents. Problems exist to stop incidents recurring. A
problem is opened from incident analysis (one incident, or a
cluster), from a known error, or proactively (trend/Capacity).
A problem is **not** an incident: it has no requester waiting on
a restore, and its "resolution" is a root cause + a fix or a
known-error workaround — not a service restore.

### 2.2 Lifecycle

```
New ──► Investigating ──► Root Cause Identified ──► Fix in Progress ──► Resolved ──► Closed
 │              │                    │                     │                  │           ▲
 │              │                    └──── Known Error ────┴──► (workaround │           │
 │              │                         (cause known, fix    published,   │           │
 │              │                          not yet applied)     linked to   │           │
 │              │                                              change)      │           │
 └──────────────┴───────────────────────────────────────────────────────────┘           │
            (any state ──► Cancelled, with reason; terminal)                            │
                                              Resolved ──► Investigating (reopened) ────┘
```

- `New → Investigating`: requires an owner and at least one
  linked incident (or a documented proactive trigger).
- `Investigating → Root Cause Identified`: requires a root-cause
  statement (free text, mandatory) and a cause category
  (`hardware`, `software-bug`, `configuration`, `capacity`,
  `process`, `vendor`, `environmental`, `unknown` — `unknown` is
  allowed only with an explanation, never as a shrug).
- `Root Cause Identified → Known Error`: the branch taken when the
  cause is known but the fix is not yet applied. A known-error
  record **must** carry a workaround (what to do when the incident
  recurs) and a link to the fix change when one exists. Known
  errors are searchable and linkable from incidents — that is
  their entire purpose.
- `→ Fix in Progress`: requires a linked change record (the fix is
  a change; see the change document). A problem must never be
  "fixed" by an unrecorded, unapproved action.
- `Fix in Progress → Resolved`: requires verification that the fix
  worked (verification state, verifier ≠ executor) and a
  statement of what was done.
- `Resolved → Closed`: separate confirmation step, as for
  incidents.
- Reopen from `Resolved` returns to `Investigating` with a reason.

### 2.3 Information model — problem

Identity, people (owner, assignment group), lifecycle, time, and
relations as per the common rules, plus: `linkedIncidentIds[]`
(the incidents caused by this problem — the list is the evidence),
`rootCause`, `causeCategory`, `workaround` (known-error text),
`knownError` (boolean), `fixChangeId`, `impactAssessment`
(what breaks if this recurs, who is affected), `trendNotes`.
A problem has no SLA response target of the incident kind by
default; **Recommendation:** problems carry a review cadence
(e.g. review every 30 days while open) rather than a
response/resolution SLA, unless a policy says otherwise.
**Unresolved decision:** whether problems get SLA targets in
phase 1.

## 3. Service requests (§4.4)

### 3.1 What a request is

A service request is a request for something — information, access,
a standard service, or a pre-approved change — as opposed to a
report that something is broken. Requests are fulfilled from the
catalog (§4); anything that is not in the catalog is either a
request that needs approval or a change, and the routing must say
which. A request that turns out to be a fault is reclassified as
an incident (audited); a request that needs a non-standard change
spawns a change (linked).

### 3.2 Lifecycle

```
Submitted ──► Triaged ──► Awaiting Approval ──► Approved ──► In Fulfilment ──► Fulfilled ──► Closed
 │              │               │                  │                │               │            ▲
 │              │               └── Rejected (terminal, with reason)               │            │
 │              └──── Cancelled (requester or operator, with reason; terminal) ────┘            │
 └──── (Awaiting Approval is skipped entirely when the catalog item requires no approval)       │
                                                              Fulfilled ──► In Fulfilment      │
                                                              (reopened, with reason) ─────────┘
```

- `Submitted → Triaged`: requires a catalog item (or an explicit
  "uncatalogued request" marker with a description — uncatalogued
  requests are reported, so the catalog can grow from demand).
- `Triaged → Awaiting Approval`: only when the catalog item or a
  policy requires approval; the approval instance is created by
  the reusable approval service (§7), and the request's
  `approvalState` mirrors it — the request does not carry its own
  parallel approval logic.
- `Approved → In Fulfilment`: fulfilment tasks are the execution
  (see §3.4); execution state tracks them.
- `In Fulfilment → Fulfilled`: requires fulfilment evidence
  (what was done, and for network tasks, verification — e.g. the
  port is up, the VLAN exists, the rule is in the firewall).
- `Fulfilled → Closed`: requester confirmation or confirmation-
  window expiry, as for incidents.
- Fulfilment may be fully automated (a standard change executed by
  the engine via an approved path), manual, or mixed — but the
  record always shows which steps were automated and which were
  human, and automation never approves its own work.

### 3.3 Network request examples (catalog-backed)

These are the network examples the master spec names; each is a
catalog item (§4) with its own fulfilment checklist and its own
required fields (custom fields — see the custom-fields document).
The list is illustrative of the *kinds* of request, not an
exhaustive catalog:

| Request | Fulfilment evidence required | Notes |
|---|---|---|
| VLAN provisioning | VLAN id, name, sites/switches, SVI if any; verification: VLAN present on the named devices | Must not collide with an existing VLAN id at the site (CMDB check) |
| Firewall rule | Source/destination/service/action, expiry if temporary, business justification; verification: rule present in the policy and hit-count baseline noted | Temporary rules need an expiry + a review task; expiry is a real date, not a comment |
| VPN access | User, device, MFA status, expiry; verification: account/group membership confirmed | MFA requirement is inherited from the auth policy, not re-decided here |
| DNS / DHCP change | Record or scope, old → new values; verification: forward/reverse lookup or lease observed | DNS/DHCP changes that touch production scopes route via change management, not as a bare request (see change doc §2) |
| Port activation | Switch, port, VLAN, speed/duplex, 802.1X posture; verification: port up, correct VLAN, auth state | 802.1X failures after activation reopen the request, they do not silently pass |
| IP allocation | Subnet, requested address/range, purpose, expiry; verification: address recorded in CMDB/IPAM view, no duplicate | Overlap with an existing allocation is a hard refusal, not a warning |
| Wireless access | SSID, user/device, location, expiry; verification: association observed or controller record | |
| Circuit provisioning / change | Carrier, circuit id, bandwidth, endpoints, dates; verification: carrier order reference + link state | Long-lead items carry a `pending` reason of `awaiting-vendor` |
| Device onboarding | Device type, serial, site, management IP, credentials reference (secret ref, never plaintext); verification: device reachable, inventoried in CMDB, backup taken | Onboarding creates/updates the CI — the CMDB write is part of fulfilment, not an afterthought |

**Honesty rule for fulfilment:** a request whose fulfilment
requires a live device action that Molecule cannot perform
(no vendor adapter in this phase — **Verified** out of scope)
is fulfilled as a *task with verification steps for a human
operator*, labelled as such. The record must never claim a
device was configured when it was not. Where an adapter exists
in a later phase, the execution state records the adapter, the
job id, and the device's own confirmation.

### 3.4 Fulfilment tasks

A request may decompose into ordered fulfilment tasks (checklist
items), each with: title, owner, state (`pending / in-progress /
done / blocked / skipped-with-reason`), evidence, and timestamp.
Tasks are not separate top-level records; they live on the
request. **Recommendation:** a request is not `Fulfilled` until
every non-skipped task is `done`. Skipped tasks require a reason.

### 3.5 Information model — request

Identity, people (`requesterId`, `requestedForId`,
`assigneeId`, `assignmentGroup`), lifecycle, time, relations
(`catalogItemId`, `linkedChangeId`, `linkedIncidentId`,
`configurationItemIds[]`), SLA (§5), approval/execution/
verification/sync states, plus: `requestedFields` (the
catalog-item's form answers, stored as custom-field values),
`fulfilmentTasks[]`, `fulfilmentEvidence`, `cost` (if the catalog
item prices it — see §4), `dueDate` (requester-asked date, distinct
from the SLA due date).

## 4. Service catalog (§4.6)

The catalog is the menu of requestable things. It is **not** a
list of free-text request types; each entry is a structured item
that defines what the requester is asked, what approval it needs,
and how it is fulfilled.

| Aspect | Design |
|---|---|
| Item | `id`, `name`, `description`, `category` (e.g. `network`, `access`, `software`, `hardware`, `information`), `subcategory`, `version`, `active` (inactive items cannot be requested but old requests keep their link), `ownerGroup`, `supportGroup` |
| Request form | Ordered list of form fields (reusing the custom-field type system — text, number, choice, date, IP/subnet, MAC, hostname, secret reference, etc.), each with required/optional, validation, help text, and default. The form is data, not code: adding a catalog item does not require a code change. |
| Approval | `approvalRequired` (bool), `approvalPolicyId` (which approval flow — §7), `autoApproveWhen` (conditions under which no human approval is needed, e.g. "requester is in group X and cost is zero" — evaluated by the engine, never by the renderer). |
| Fulfilment | `fulfilmentType` (`manual | automated | mixed`), `fulfilmentTasks` template (checklist), `expectedDuration` (informational, not an SLA), `fulfilmentGroup`. |
| Cost / SLA | Optional `cost` + `costCurrency` (informational; Molecule is not a billing system — **Assumption**), `slaPolicyId` (the SLA that applies to requests for this item). |
| Visibility | `visibleToRoles[]` — which roles may see/request the item. Invisible items are not listed and cannot be requested by guessing an id (the engine refuses). |
| Lifecycle | Catalog items are versioned: editing an item creates a new version; in-flight requests keep the version they started with. |

**Recommendation:** seed the catalog with the §3.3 network items
plus generic items (access request, information request, hardware
request) at implementation time; the seed list is data, decided
with the user, not architecture. **Unresolved decision:** whether
catalog management is Admin-only or whether a `catalog:manage`
permission is granted to a service-owner role.

## 5. SLA (§4.7)

### 5.1 Model

An SLA policy binds: a **scope** (which records it applies to —
by record type, priority, category, service, or catalog item),
**targets** (response time and resolution/fulfilment time per
priority), a **calendar** (see §5.2), and **escalation rules**
(who is notified, and what happens, at warning/breach).

| Concept | Design |
|---|---|
| Targets | Per priority: `responseMinutes`, `resolutionMinutes` (incidents), `fulfilmentMinutes` (requests). Stored as durations, not wall-clock deadlines; the deadline is computed at creation from the calendar (see §5.2). |
| Deadlines | Stored as absolute UTC instants (`responseDueAt`, `resolutionDueAt`). Recomputed only when the inputs change (priority change, pause/resume, calendar change with an audit entry). Never recomputed silently on read. |
| Breach | A breach is an **event** (audit + a breach record: which target, when, by how much), not just a flag. `responseBreached` / `resolutionBreached` flags on the record are summaries of breach events. A breach never auto-closes or auto-escalates a record's lifecycle — escalation is notification/assignment, not a state change. |
| Pause / resume | The SLA clock pauses when the record enters a pausing state (per policy — typically `pending` with reason `awaiting-requester`, and only that reason by default) and resumes on return to active work. Pause/resume events are recorded with timestamps so the arithmetic is auditable: `totalPausedDuration` is a stored, computed value. **Rule:** the clock never pauses for `awaiting-vendor` or `awaiting-change` unless the policy explicitly says so — the default is that vendor/change waits still count, because the requester is still waiting. |
| Escalation | At warning threshold (e.g. 75% of target — policy value) and at breach: notify the assignment group + manager (notification is an outbox event, not an in-app-only toast), and optionally reassign per policy. Escalation is idempotent: re-evaluating an already-escalated record does not spam. |
| Reopen | Reopening a resolved record recomputes the resolution deadline from the reopen time under the same policy and records a new breach evaluation; the original breach history is kept. |

### 5.2 Calendars, holidays, timezones, DST

- A **calendar** is: a timezone (IANA name, e.g. `Asia/Kolkata`),
  working hours per weekday, and a holiday list (dated entries
  with names). Multiple calendars may exist (e.g. `24x7`,
  `business-hours`, `site-B-hours`); a policy names its calendar.
- **All deadlines are computed in the calendar's timezone and
  stored as UTC instants.** The engine performs the conversion;
  the renderer only displays. DST transitions are handled by
  doing calendar arithmetic in the calendar timezone (using a
  timezone-aware library in the engine — **Recommendation:**
  `chrono-tz` or equivalent, subject to crate review; the
  *requirement* is correct DST handling, the crate is a choice).
- **Holidays:** a holiday is a full non-working day unless the
  calendar says otherwise; holiday hours do not count toward
  response/resolution time. A holiday list is versioned data with
  an owner; adding a holiday retroactively changes future
  deadlines only — existing deadlines are recomputed only if a
  policy says so, with an audit entry. **Unresolved decision:**
  whether holiday changes recompute open deadlines by default.
  **Recommendation:** no — recompute only on explicit request,
  because silent deadline moves destroy trust in the SLA.
- **24x7 calendar:** every minute counts; DST still matters for
  display, not for duration (durations are absolute).
- **Timezone display:** the UI shows deadlines in the operator's
  local timezone *and* the calendar timezone where they differ —
  ambiguous times are never shown as a bare clock time.

### 5.3 What the SLA engine must not do

- Never invent a target for a record outside every policy's
  scope: such a record has `slaPolicyId: null` and no deadlines,
  displayed honestly as "no SLA applies".
- Never backdate a deadline to make a breach disappear.
- Never compute SLA from the renderer's clock: the engine's clock
  (UTC) is the only clock.

## 6. Knowledge (§4.8)

A knowledge article is a reusable, searchable answer or procedure.

| Aspect | Design |
|---|---|
| Identity | `id`, `number` (`KB-…`), `version` (articles are versioned; a published v3 does not rewrite the v2 that an old incident linked to — links pin the version they used). |
| Lifecycle | `draft → review → published → archived`; `published → draft` (revision) creates a new version; `archived` is terminal for that version. Publication requires a reviewer distinct from the author (separation of duties, engine-enforced) and an approval instance (§7) when policy requires it. |
| Content | `title`, `summary`, `body` (structured text — **Recommendation:** Markdown, rendered safely; no raw HTML execution), `category`, `tags[]`, `relatedCiIds[]`, `relatedIncidentIds` / `relatedProblemIds` (solved-by links), `appliesTo` (services/CIs). |
| Feedback | `helpfulVotes` / `notHelpfulVotes` (counts only, no voter identity stored beyond audit — **Recommendation**), `feedbackNotes[]`, `lastReviewedAt`, `reviewDueAt` (stale-article review: an article past its review date is flagged `review-overdue`, never silently unpublished). |
| Search | Articles are FTS5-indexed (architecture §3.6) and linkable from incidents/problems/requests at triage time. The triage UI should surface "similar known articles" as suggestions — Laya may rank them, the engine owns the index. |
| Visibility | `visibility` (`internal | requester-visible`); requester-visible articles are the self-service base. An internal-only article is never shown to a requester, even by search. |

**Unresolved decision:** whether knowledge feedback voting is in
phase 1 or deferred; the model reserves the counters either way.

## 7. Reusable approval service (§4.9 — overview)

The approval service is **one service used by every record type**,
not a per-type reimplementation. Full detail (including the change
lifecycle's use of it) is in `MOLECULE_ITSM_CHANGE_MANAGEMENT.md`
§5; this section states the shared contract.

### 7.1 Concepts

- **Approval policy:** a named, reusable definition — type
  (`single | sequential | parallel | quorum`), ordered steps,
  who may decide each step (role, group, or named users),
  quorum threshold (for `quorum`), expiry, delegation rules,
  and whether the requester's own approval is ever allowed
  (default: never — separation of duties).
- **Approval instance:** created when a record needs a decision.
  It references the record (`recordType`, `recordId`), the
  policy, the current step, per-step decisions, and its own state.
  The *record's* `approvalState` mirrors the instance's outcome
  but is not the instance: the instance is the proof, the field
  is the summary.
- **Decision:** `approve | reject`, with a mandatory reason,
  the decider, and a timestamp. A decision is immutable once
  recorded.

### 7.2 Flow types

| Type | Semantics |
|---|---|
| `single` | One decider (or one of a set — first decision wins). |
| `sequential` | Steps in order; step N+1 is not offered until step N approves. A rejection at any step ends the instance as `rejected`. |
| `parallel` | All steps are offered at once; the instance completes when every step has decided (approval requires all approvals; any rejection rejects — unless the policy says otherwise, which must be explicit). |
| `quorum` | Approval when *k of n* eligible deciders approve (k is the policy threshold); rejection when approval becomes mathematically impossible, or immediately on a configured number of rejections. |

### 7.3 Rules (engine-enforced, all of them)

- **Separation of duties:** the requester (or the executor, for
  change execution approval) can never approve their own record.
  The engine refuses with `PERMISSION_DENIED`; the UI also
  disables the button — the engine is the enforcement.
- **Unknown ≠ approved.** If the approval instance is missing,
  expired, or in an unknown state, the gated action is refused.
  There is no default-allow, no timeout-to-approved.
- **Expiry:** an approval instance has an expiry (policy value).
  An expired instance is `expired`, not `approved` and not
  `pending` — and the record returns to a state where a fresh
  approval can be requested. Expiry is an audit event.
- **Delegation:** a decider may delegate a pending decision to
  another eligible user (same role/group eligibility, engine-
  checked), with the delegation recorded (delegator, delegate,
  timestamp). Delegation does not transfer the *responsibility*
  for separation of duties: a delegate who is the requester is
  still refused.
- **Revocation / revalidation:** an approval can be revoked by
  an authorised user before the gated action is executed, with a
  reason — revocation returns the record to `approvalState:
  pending` (a fresh approval is needed). If the underlying record
  changes materially after approval (fields listed by policy as
  material — e.g. change window, change scope), the approval is
  flagged `revalidation-required` and the gated action is blocked
  until re-approved. What counts as "material" is a policy list,
  not a judgement call at execution time.
- **CAB / ECAB:** the Change Advisory Board and Emergency CAB are
  approval *policies*, not separate code: a CAB policy is a
  `sequential` or `quorum` policy whose deciders are the CAB
  members (a managed group); ECAB is the same with a smaller,
  always-available membership and a shorter expiry. CAB
  scheduling (a meeting) is out of scope for the engine; the
  engine records decisions, not meetings.
- **One instance per gating point.** A record does not accumulate
  parallel approval instances for the same decision; requesting
  approval while one is pending returns the pending instance.

## 8. Cross-record flows (how the types fit together)

1. **Incident → Problem:** an operator links one or more
   incidents to a problem (or creates a problem from an incident).
   The incidents keep their own lifecycle; the problem tracks the
   cause. Resolving the problem does not auto-close its incidents
   — each incident is verified and closed on its own evidence.
2. **Problem → Change:** the fix is a change, linked from the
   problem. The change's lifecycle is independent; the problem
   moves to `Fix in Progress` when the change is approved and to
   `Resolved` when the change is executed *and verified*.
3. **Request → Change:** a request that needs a non-standard
   change spawns a linked change; the request waits in
   `In Fulfilment` (pending reason `awaiting-change`) until the
   change is executed and verified, then fulfilment completes.
4. **Any record → Knowledge:** triage surfaces related articles;
   resolving an incident/problem with a reusable fix should offer
   "create knowledge article from this resolution" (a draft
   pre-filled from the resolution notes — a human reviews and
   publishes it; nothing auto-publishes).
5. **Any record → CI:** incidents, problems, requests, and changes
   link to CIs. The CMDB is the inventory of what exists; ITSM
   records are the history of what happened to it. Neither
   replaces the other.

## 9. Unresolved decisions (consolidated for this document)

1. Closed-incident reopen: new incident vs reopen (§1.2).
2. Priority scale P1–P5 vs P1–P4 (§1.4).
3. Category taxonomy final list and configurability (§1.3).
4. Major-incident management in phase 1 or later (§1.6).
5. Problem SLA targets in phase 1 (§2.3).
6. Catalog management role (§4).
7. SLA holiday-change recompute default (§5.2).
8. Knowledge feedback voting in phase 1 (§6).
9. Hard-delete policy for ITSM records (common rule 7).
10. Confirmation-window duration for auto-closure (§1.2).

## 10. Traceability

| Master-spec area | Section above |
|---|---|
| §4.1 incident lifecycle + model | §1 |
| §4.3 problem | §2 |
| §4.4 service requests (+ network examples) | §3 |
| §4.6 catalog | §4 |
| §4.7 SLA | §5 |
| §4.8 knowledge | §6 |
| §4.9 approval service (overview) | §7 (detail: change doc §5) |
| §4.2 change / §4.5 CMDB | Separate documents |
