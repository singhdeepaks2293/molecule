# Molecule ITSM — Event Catalogue (Track E)

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> No event in this catalogue is emitted by any code today. There is no
> outbox, no dispatcher, and no Kafka producer in the repo. This catalogue
> is the *proposed* complete set of domain events for a future approved
> phase, so that emission sites, consumers, and adapters can be designed
> against one list instead of inventing event names ad hoc.
>
> Labelling: **[VERIFIED]** checked against the current repo;
> **[ASSUMPTION]** adopted premise; **[RECOMMENDATION]** proposal;
> **[UNRESOLVED]** needs a decision. Illustrative JSON payloads are
> labelled illustrative; field lists are proposed, not wire contracts.
>
> Companion: `MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md` (envelope,
> guarantees, workflows), `MOLECULE_ITSM_SYNCHRONIZATION_ENGINE.md`
> (what sync does with these events), `MOLECULE_ITSM_ADAPTER_FRAMEWORK.md`.
>
> **Amendment 2026-12-02 (Kafka event catalogue expansion, §18):**
> the header above is now stale for the *registered* set. The outbox,
> dispatcher, and 349-row `event_schemas` registry exist in code
> (migration v17); 156 of the 349 registered types are emitted, 193
> are registered but not yet emitted, and every registered type maps
> to exactly one of 17 topics in `kafka.rs::topic_for()`. The
> machine-checkable source is `rust/event_catalogue.json`. What
> remains "research only" is §5's 153 proposed entries (catalogue
> only, awaiting domain state-machine approval) and the Kafka
> producer itself (OPEN-13 — not built, no broker).

## 1. How to read the catalogue

- **Event name** — `<domain>.<aggregate>.<past-tense verb>`, e.g.
  `itsm.incident.created`. The name is the contract; consumers subscribe
  by name + version.
- **Version** — every event starts at `v1` (`event_version: 1`). A new
  major version is a new row, not an edit of the old one.
- **Aggregate** — the entity the `aggregate_sequence` orders (§4 of the
  Architecture doc). One aggregate = one incident / change / CI / etc.
- **Payload (proposed)** — fields the event should carry. `NO SECRETS`
  applies to every payload without exception (no tokens, passwords,
  shared secrets, API keys, TOTP/recovery material).
- **Producer** — who emits it. `engine` = the Rust engine in the domain
  transaction. `adapter` = an integration adapter (inbound, source =
  external platform). `workflow` = the workflow engine reacting to an
  event. `sync` = the synchronization engine.
- **Consumers (typical)** — illustrative, not exhaustive.
- Events marked **(existing analogue)** already have a related concept in
  the AAA engine (audit log, approvals, sessions) — the ITSM event is
  still new; the analogue is listed so the future phase can reuse the
  existing pattern rather than duplicate it.

### Coverage note

The commissioning task requires "every event named in the spec" (§10.3)
for incidents, changes, problems, requests, CMDB, SLA/approvals, and
integrations. **The full master-spec text was not present in the repo**,
so this catalogue was built from the task summary + the domain structure
(incidents, changes, problems, requests, CMDB, SLA, approvals,
integrations, plus the existing AAA/security surface). **[ASSUMPTION]**
Any event name in the master spec that is not in this catalogue is a gap
to be reconciled at plan-approval time — the coordinator should diff
this list against §10.3 before approving implementation. Where a
plausible spec event could not be confirmed, it is included with a
`(proposed)` marker rather than omitted.

**[VERIFIED 2026-12-01]** The §10.3 event list supplied by the
coordinator was diffed verbatim against this catalogue in a correction
pass: every §10.3 event is now Present, Added in this correction, or
traceable via an Alias of a previous-proposal name — see §15 "§10.3
conformance". No §10.3 event is missing. (The full master-spec text is
still not in the repo; the diff was against the coordinator-supplied
§10.3 event list, not the spec document itself.)

## 2. Naming and versioning rules [RECOMMENDATION]

1. Past tense, specific verbs: `created`, `updated`, `assigned`,
   `resolved`, `closed`, `reopened`, `approved`, `rejected`,
   `executed`, `failed`, `verified`, `expired`, `breached`,
   `synchronized`, `conflicted`. Never `changed` (too vague) or `event`
   (meaningless).
2. `updated` carries a `changes` map (field → `{old, new}`) for the
   fields that changed; it is not a full snapshot.
3. State-transition events (`assigned`, `approved`, …) carry
   `from_state` / `to_state` for the axis they move (lifecycle,
   approval, execution, verification, or sync — named explicitly, never
   a bare `state`).
4. Failure events always carry a typed `error` (`code`, `message`,
   `retryable: bool`) — free-text-only failures are not subscribable.
5. Deletion is `deleted` (tombstone: id + deleted_at + actor + reason);
   payloads of deleted aggregates are not re-emitted.

## 3. Incidents

| Event | Aggregate | Payload (proposed) | Producer |
|---|---|---|---|
| `itsm.incident.created` | incident | `title, description, priority, urgency, impact, category, subcategory, reporter{type,id}, assignee_group, ci_ids[], source, channel` | engine / adapter |
| `itsm.incident.updated` | incident | `changes{field:{old,new}}, updated_by` | engine / adapter |
| `itsm.incident.assigned` | incident | `assignee{type,id}, group, from_assignee, assigned_by` | engine / workflow |
| `itsm.incident.priority_changed` | incident | `from_priority, to_priority, reason` | engine |
| `itsm.incident.status_changed` | incident | `from_lifecycle, to_lifecycle` (lifecycle axis only) | engine |
| `itsm.incident.comment_added` | incident | `comment_id, author{type,id}, body, visibility (internal/public)` | engine / adapter |
| `itsm.incident.worklog_added` (proposed) | incident | `worklog_id, author, time_spent_minutes, note` | engine / adapter |
| `itsm.incident.resolved` | incident | `resolution_code, resolution_note, resolved_by` | engine |
| `itsm.incident.reopened` | incident | `reason, reopened_by` | engine / adapter |
| `itsm.incident.closed` | incident | `closed_by, closure_code` | engine |
| `itsm.incident.escalated` | incident | `from_level, to_level, reason, escalated_by` | engine / workflow |
| `itsm.incident.major_declared` | incident | `declared_by, reason, severity, major_incident_id, declared_at` | engine / workflow |
| `itsm.incident.linked` (proposed) | incident | `link_type (caused_by/relates_to/duplicate_of), target{type,id}` | engine |
| `itsm.incident.sla_breached` | incident | see §8 — emitted by the SLA evaluator; `sla{type, target, breached_at}` | engine (SLA) |
| `itsm.incident.sla_at_risk` (proposed) | incident | `sla{type, target, risk_threshold_percent}` | engine (SLA) |

Typical consumers: workflow engine (triage/assignment), sync engine
(external ITSM mirror), search indexer, notification service, SLA evaluator.

## 4. Changes

Changes are the highest-risk aggregate: approval, execution, and
verification are separate axes and separate events. **Approval ≠
execution ≠ verification** — no event implies another.

| Event | Aggregate | Payload (proposed) | Producer |
|---|---|---|---|
| `itsm.change.created` | change | `title, description, type (standard/normal/emergency), risk, category, requested_by, planned_start, planned_end, ci_ids[]` | engine / adapter |
| `itsm.change.imported` | change | `source, external_id, imported_by, imported_at` | adapter |
| `itsm.change.updated` | change | `changes{field:{old,new}}` | engine / adapter |
| `itsm.change.submitted` (proposed) | change | `submitted_by` (lifecycle: draft → submitted) | engine |
| `itsm.change.assessment_completed` | change | `assessment_id, risk, impact, assessed_by, completed_at` | engine |
| `itsm.change.approval_requested` | change | `approval_id, approvers[], cab_required, requested_by` | engine / workflow |
| `itsm.change.approved` | change | `approval_id, decided_by, reason, quorum_met` | engine |
| `itsm.change.rejected` | change | `approval_id, decided_by, reason` | engine |
| `itsm.change.approval_revoked` | change | `approval_id, revoked_by, reason` | engine |
| `itsm.change.approval_expired` (proposed) | change | `approval_id, expired_at` | engine |
| `itsm.change.scheduled` | change | `scheduled_start, scheduled_end, window_id` | engine |
| `itsm.change.precheck_started` | change | `execution_id, precheck_id, started_at` | engine |
| `itsm.change.precheck_completed` | change | `execution_id, precheck_id, result (pass/fail), checks[{name, result}]` | engine |
| `itsm.change.execution_started` | change | `execution_id, executor{type,id}, started_at` | engine |
| `itsm.change.executed` (previous proposal — canonical: `itsm.change.execution_completed`) | change | `execution_id, result (success/partial), summary, executed_by` | engine |
| `itsm.change.execution_completed` | change | `execution_id, result (success/partial), summary, executed_by` | engine |
| `itsm.change.execution_failed` | change | `execution_id, error{code,message,retryable}, failed_step` | engine |
| `itsm.change.rolled_back` (previous proposal — §10.3 splits this into `rollback_started` / `rollback_completed`) | change | `execution_id, rollback_reason, rolled_back_by` | engine |
| `itsm.change.rollback_started` | change | `execution_id, rollback_reason, started_by` | engine |
| `itsm.change.rollback_completed` | change | `execution_id, rollback_reason, completed_by, result` | engine |
| `itsm.change.verified` (previous proposal — canonical: `itsm.change.verification_passed`) | change | `verification_id, verified_by, checks[{name, result}]` | engine |
| `itsm.change.verification_passed` | change | `verification_id, verified_by, checks[{name, result}]` | engine |
| `itsm.change.verification_failed` (proposed) | change | `verification_id, failed_checks[]` | engine |
| `itsm.change.closed` | change | `closed_by, closure_code` | engine |
| `itsm.change.cancelled` | change | `cancelled_by, reason` | engine |

**[VERIFIED]** The AAA engine already has an approvals concept
(`aaa.approvals.*` methods, self-approval refused, reason required).
ITSM change approvals must reuse that decision model (separation of
duties, reason required, unknown ≠ approved) and extend it with CAB /
quorum where the spec requires it — not invent a second approval system.
Whether ITSM approvals are new `itsm.*` methods or reuse the AAA
approval store is **[UNRESOLVED]**.

## 5. Problems

| Event | Aggregate | Payload (proposed) | Producer |
|---|---|---|---|
| `itsm.problem.created` | problem | `title, description, category, reporter, linked_incident_ids[]` | engine / adapter |
| `itsm.problem.updated` | problem | `changes{field:{old,new}}` | engine / adapter |
| `itsm.problem.assigned` | problem | `assignee{type,id}, group` | engine |
| `itsm.problem.root_cause_identified` | problem | `root_cause, analysis, identified_by` | engine |
| `itsm.problem.known_error_created` (proposed) | problem | `known_error_id, workaround` | engine |
| `itsm.problem.workaround_added` (proposed) | problem | `workaround, added_by` | engine |
| `itsm.problem.resolved` | problem | `resolution, resolved_by` | engine |
| `itsm.problem.closed` | problem | `closed_by` | engine |
| `itsm.problem.reopened` (proposed) | problem | `reason, reopened_by` | engine |

## 6. Requests (service requests / catalog)

| Event | Aggregate | Payload (proposed) | Producer |
|---|---|---|---|
| `itsm.request.created` | request | `catalog_item_id, title, requested_by, requested_for, priority, form_data_ref` | engine / adapter |
| `itsm.request.updated` | request | `changes{field:{old,new}}` | engine / adapter |
| `itsm.request.approval_requested` | request | `approval_id, approvers[]` | engine |
| `itsm.request.approved` | request | `approval_id, decided_by, reason` | engine |
| `itsm.request.rejected` | request | `approval_id, decided_by, reason` | engine |
| `itsm.request.fulfilment_started` | request | `started_by, task_ids[]` | engine / workflow |
| `itsm.request.fulfilled` | request | `fulfilled_by, fulfilment_note, task_ids[]` | engine / workflow |
| `itsm.request.fulfilment_failed` (proposed) | request | `error{code,message,retryable}` | engine / workflow |
| `itsm.request.closed` | request | `closed_by` | engine |
| `itsm.request.cancelled` | request | `cancelled_by, reason` | engine |
| `itsm.task.created` (proposed) | task | `title, parent{type,id}, assignee_group, due_at` | workflow / engine |
| `itsm.task.completed` (proposed) | task | `completed_by, outcome` | engine |

Note: `form_data_ref` is a reference, not inline form data — form
payloads may contain secrets/credentials (e.g. access-request forms)
and must never be embedded in events (§2.6 of the Architecture doc).

## 7. CMDB / configuration items

| Event | Aggregate | Payload (proposed) | Producer |
|---|---|---|---|
| `itsm.cmdb.ci_created` (previous proposal — canonical: `itsm.cmdb.ci.created`) | CI | `ci_type, name, attributes{}, owner, status` | engine / adapter / discovery |
| `itsm.cmdb.ci.created` | CI | `ci_type, name, attributes{}, owner, status` | engine / adapter / discovery |
| `itsm.cmdb.ci_updated` (previous proposal — canonical: `itsm.cmdb.ci.updated`) | CI | `changes{field:{old,new}}` | engine / adapter |
| `itsm.cmdb.ci.updated` | CI | `changes{field:{old,new}}` | engine / adapter |
| `itsm.cmdb.ci.retired` | CI | `retired_by, reason, retired_at` | engine |
| `itsm.cmdb.ci_deleted` | CI | `deleted_at, reason` (tombstone) | engine |
| `itsm.cmdb.ci_status_changed` | CI | `from_status, to_status` | engine |
| `itsm.cmdb.relationship_created` (previous proposal — canonical: `itsm.cmdb.relationship.created`) | relationship | `from_ci, to_ci, relationship_type` | engine |
| `itsm.cmdb.relationship.created` | relationship | `from_ci, to_ci, relationship_type` | engine |
| `itsm.cmdb.relationship.updated` | relationship | `changes{field:{old,new}}` | engine |
| `itsm.cmdb.relationship_deleted` (previous proposal — canonical: `itsm.cmdb.relationship.deleted`) | relationship | `from_ci, to_ci, relationship_type` | engine |
| `itsm.cmdb.relationship.deleted` | relationship | `from_ci, to_ci, relationship_type` | engine |
| `itsm.cmdb.ci_discovered` (proposed) | CI | `discovery_source, attributes{}` | discovery/adapter |
| `itsm.cmdb.reconciliation_completed` (proposed) | — | `checked, created, updated, conflicts[], duration_ms` | sync |
| `itsm.cmdb.ci_conflict_detected` | CI | see §9 — `field, local_value, external_value, ownership` | sync |

CMDB events are high-volume by nature (discovery). **[RECOMMENDATION]**
Discovery import should batch (one `ci_discovered` per CI is acceptable;
one event per attribute is not) and the sync engine should coalesce
rapid successive updates to the same CI within a short window before
emitting — exact window **[UNRESOLVED]**.

Note: `itsm.cmdb.ci.retired` (§10.3) and `itsm.cmdb.ci_deleted` are
*not* aliases of each other. Retirement is a lifecycle transition — the
CI record is retained with status retired. Deletion is a tombstone
(§2 rule 5): the record is removed and only id + `deleted_at` + actor +
reason are emitted. Both events exist because a retired CI may later be
deleted, and a deleted CI was never necessarily retired.

## 8. SLA, approvals, and knowledge

| Event | Aggregate | Payload (proposed) | Producer |
|---|---|---|---|
| `itsm.sla.defined` (proposed) | sla_policy | `policy_id, target{type, duration}, applies_to` | engine |
| `itsm.sla.warning` | incident/change/request | `sla{type, target, warning_threshold_percent}, entity{type,id}` | engine (SLA) |
| `itsm.sla.breached` | incident/change/request | `sla{type, target, breached_at}, entity{type,id}` | engine (SLA) |
| `itsm.sla.at_risk` (previous proposal — canonical: `itsm.sla.warning`) | incident/change/request | `sla{type, target, percent_elapsed}` | engine (SLA) |
| `itsm.sla.met` (proposed) | incident/change/request | `sla{type, target, completed_at}` | engine (SLA) |
| `itsm.approval.requested` | approval | `approval_id, entity{type,id}, approvers[], requested_by, reason` | engine |
| `itsm.approval.approved` | approval | `approval_id, decided_by, reason` | engine |
| `itsm.approval.rejected` | approval | `approval_id, decided_by, reason` | engine |
| `itsm.approval.expired` (proposed) | approval | `approval_id, expired_at` | engine |
| `itsm.approval.revoked` | approval | `approval_id, revoked_by, reason` | engine |
| `itsm.knowledge.created` (proposed) | article | `title, category, author` | engine |
| `itsm.knowledge.updated` (proposed) | article | `changes{field:{old,new}}` | engine |
| `itsm.knowledge.published` (proposed) | article | `published_by, version` | engine |

SLA breach events are *derived* (computed by an SLA evaluator consuming
lifecycle events), not written by the user-facing mutation — so a
breach cannot be faked by editing a record, and a late-arriving
resolution still yields a correct breach/met verdict by comparing
timestamps, not wall-clock at evaluation time. **[UNRESOLVED]** whether
the SLA evaluator is in-engine or a local consumer; recommendation:
local consumer over the event stream, so its logic is testable without
touching domain handlers.

## 9. Integrations, synchronization, and adapters

| Event | Aggregate | Payload (proposed) | Producer |
|---|---|---|---|
| `itsm.integration.connected` | integration_instance | `instance_id, vendor, product, deployment` | engine / adapter |
| `itsm.integration.disconnected` | integration_instance | `instance_id, reason` | engine / adapter |
| `itsm.integration.capabilities_discovered` | integration_instance | `instance_id, capabilities[], discovered_at` | adapter / engine |
| `itsm.integration.health_changed` | integration_instance | `from_health, to_health, detail` | adapter / engine |
| `itsm.integration.capability_changed` (proposed) | integration_instance | `capability, from_state, to_state` | adapter |
| `itsm.sync.started` (previous proposal — canonical: `itsm.integration.sync_started`) | sync_run | `sync_run_id, instance_id, direction, scope` | sync |
| `itsm.integration.sync_started` | sync_run | `sync_run_id, instance_id, direction, scope` | sync |
| `itsm.sync.record_synchronized` | record | `entity{type,id}, external_id, direction, fields[]` | sync |
| `itsm.sync.record_created` (proposed) | record | `entity{type,id}, external_id, direction` | sync |
| `itsm.sync.completed` (previous proposal — canonical: `itsm.integration.sync_completed`) | sync_run | `sync_run_id, created, updated, skipped, failed, duration_ms` | sync |
| `itsm.integration.sync_completed` | sync_run | `sync_run_id, created, updated, skipped, failed, duration_ms` | sync |
| `itsm.sync.failed` (previous proposal — canonical: `itsm.integration.sync_failed`) | sync_run | `sync_run_id, error{code,message,retryable}` | sync |
| `itsm.integration.sync_failed` | sync_run | `sync_run_id, error{code,message,retryable}` | sync |
| `itsm.sync.conflict_detected` (previous proposal — canonical: `itsm.integration.sync_conflict`) | record | `entity{type,id}, field, local_value, external_value, ownership, proposed_resolution` | sync |
| `itsm.integration.sync_conflict` | record | `entity{type,id}, field, local_value, external_value, ownership, proposed_resolution` | sync |
| `itsm.sync.conflict_resolved` | record | `entity{type,id}, resolution (external_wins/molecule_wins/merge/manual), resolved_by` | sync |
| `itsm.sync.quarantined` (proposed) | record | `entity{type,id}, reason, quarantined_by` | sync |
| `itsm.import.started` / `.completed` / `.failed` (previous proposal — canonical: `itsm.integration.import_started` / `.import_completed` / `.import_failed`) | import_run | `import_run_id, source, counts{fully,partially,needs_review,blocked,rejected}` | sync |
| `itsm.integration.import_started` | import_run | `import_run_id, instance_id, source, scope` | sync / adapter |
| `itsm.integration.import_completed` | import_run | `import_run_id, instance_id, counts{fully,partially,needs_review,blocked,rejected}` | sync / adapter |
| `itsm.integration.import_failed` | import_run | `import_run_id, instance_id, error{code,message,retryable}` | sync / adapter |
| `itsm.webhook.received` (proposed) | integration_instance | `instance_id, webhook_id, event_type, verified (bool)` | adapter |
| `itsm.webhook.rejected` (proposed) | integration_instance | `instance_id, reason (bad_signature/unknown_source/replay)` | adapter |

Inbound external events are *normalized* into this catalogue (see
Normalization doc) — adapters never inject foreign event names into the
core stream. The `source` field on the envelope records the origin
platform; the `event_type` stays Molecule-canonical.

## 10. AAA / security / network events (existing surface, proposed ITSM-era names)

These are not ITSM records, but the event architecture must carry them:
workflows, sync, and audit consumers need them, and the existing audit
log already records them in another form. **[RECOMMENDATION]** Do not
rename existing audit actions; emit these as events *in addition* to
audit rows where listed, reusing the audit action vocabulary.

| Event | Notes |
|---|---|
| `molecule.security.login_succeeded` / `login_failed` / `account_locked` | From existing `auth.login` audit records; failed logins already counted per account [VERIFIED]. |
| `molecule.security.session_revoked` | Revocation is a fact consumers (sync, UI feed) need promptly. |
| `molecule.security.approval_requested` / `.approved` / `.rejected` | AAA approvals [VERIFIED analogue: `aaa.approvals.*`]. |
| `molecule.security.policy_changed` | Auth/AAA policy mutations (`policies.setAuth`, `aaa.policies.*`). |
| `molecule.security.secret_rotated` | Metadata only: secret id/name/rotated_at. Never the value. |
| `molecule.network.device_backup_completed` / `.failed` (proposed) | AWX-mediated device work is out of scope for this phase per the Molecule AAA brief (no vendor adapters yet); these events are reserved names for when device execution lands, not a promise of it. |
| `molecule.network.aaa_client_changed` (proposed) | Client registry mutations (add/update/disable/rotate-metadata). |

## 11. Kafka topics [RECOMMENDATION]

| Topic | Events | Key | Retention / compaction |
|---|---|---|---|
| `molecule.itsm.incidents.v1` | §3 | `incident id` | 30 days (recommendation; see below) |
| `molecule.itsm.changes.v1` | §4 | `change id` | 30 days |
| `molecule.itsm.problems.v1` | §5 | `problem id` | 30 days |
| `molecule.itsm.requests.v1` | §6 | `request/task id` | 30 days |
| `molecule.itsm.cmdb.v1` | §7 | `CI id` | **Compacted** (latest state per CI) + 30-day floor — CMDB replay needs current state, not full history |
| `molecule.itsm.sla.v1` | §8 SLA | `entity id` | 30 days |
| `molecule.itsm.approvals.v1` | §8 approvals | `approval id` | 90 days (approval records are audit-adjacent) |
| `molecule.itsm.integrations.v1` | §9 | `instance id` | 30 days |
| `molecule.itsm.sync.v1` | §9 sync | `sync_run id` / record id | 30 days — **Kafka expansion (2026-12-02, §18)**: split from integrations; mapped in `kafka.rs::topic_for` |
| `molecule.itsm.catalog.v1` | §18 catalog | `catalog_item id` | 30 days — **Kafka expansion (2026-12-02, §18)**: split from CMDB; mapped in `kafka.rs::topic_for` |
| `molecule.itsm.knowledge.v1` | §18 knowledge | `article id` | 30 days — **Kafka expansion (2026-12-02, §18)**: previously unmapped; mapped in `kafka.rs::topic_for` |
| `molecule.itsm.customfields.v1` | §18 custom fields | `definition id` | 30 days — **Kafka expansion (2026-12-02, §18)**: previously unmapped; mapped in `kafka.rs::topic_for` |
| `molecule.network.events.v1` | §10 network | `device/CI id` | 30 days |
| `molecule.security.events.v1` | §10 security | `actor id` / aggregate | **90 days** (security retention; never compacted away — deletion only by retention policy) |
| `molecule.itsm.notifications.v1` | §16 notification events | `notification id` | 30 days — **APPROVED DIRECTION (2026-12-01 resolution, decision 8); topic named, producer NOT built, implementation NOT authorized; mapped in `kafka.rs::topic_for` by the Kafka expansion (2026-12-02, §18) — registration only, no notification service emits yet** |
| `molecule.itsm.webhooks.v1` | §18 webhooks | `webhook_event id` | 30 days — **Kafka expansion (2026-12-02, §18)**: previously unmapped; mapped in `kafka.rs::topic_for`; no webhook listener in v1 |
| `molecule.workflow.events.v1` | §17 workflow events | `instance id` | 30 days — **Step 14 (DONE 2026-12-02)**: mapped in `kafka.rs::topic_for`; Kafka mirrors workflow events outward and is never on a workflow's critical path |

Rules:

- **One topic per family, not one topic per event type.** Per-type topics
  fragment ordering and multiply ACLs; per-family topics keep the topic
  count manageable while `event_type` filtering happens at the consumer.
- **Key = aggregate ID.** Guarantees per-aggregate order within a
  partition. Never key by `event_id` (destroys ordering) or leave the
  key null (random partition assignment).
- **Retention: [UNRESOLVED] numbers.** 30/90 days above are
  recommendations, chosen to align with the proposed outbox/DLQ/audit
  retention (§5.6 of the Architecture doc). The user must confirm,
  because retention is also a compliance decision. Replay beyond
  retention is honestly unavailable (§5.5).
- **Compaction:** only `molecule.itsm.cmdb.v1` is proposed compacted
  (latest CI state is the useful replay artifact). All other topics are
  delete-retention (history matters: an approval history must not be
  compacted into "latest approval only").
- **Encryption:** TLS in transit (required); at-rest encryption is a
  broker/deployment property — the design requires the deployment to
  enable it where the host supports it, and to document when it cannot
  (honest `degraded` health, in the Phase C spirit). Payloads contain
  no secrets regardless of broker encryption (§2.6).
- **ACLs:** producers (engine dispatcher) write-only on `molecule.*`;
  each consumer group reads only its topics; no consumer writes to
  event topics (replies go through the API, not through events —
  prevents event-loop injection). ACLs are per deployment and must be
  part of the deployment checklist, not code.
- **Schema compatibility:** backward-compatible evolution only
  (additive optional fields). `schema_id` in the envelope identifies
  the schema; a registry is recommended when Kafka is deployed, with a
  local schema store as fallback — **[UNRESOLVED]** (Architecture doc
  §11.3). Breaking changes mint a new topic version (`*.v2`) and run
  both in parallel during migration; consumers cut over explicitly.
- **Local-only deployments have no topics at all.** Topic existence is
  not a precondition for local operation; the dispatcher simply has no
  Kafka sink configured.

## 12. What this catalogue deliberately excludes

- No event for reading data (`*.read` / `*.viewed`): reads are not domain
  facts and would flood the stream. Audit logging of sensitive reads is
  a separate (audit-policy) concern.
- No event carrying a full record snapshot by default; snapshots belong
  to sync/import payloads by reference.
- No event carrying credentials, tokens, or secret values — ever.
- No `itsm.*.deleted` for aggregates that must be retained for audit
  (approvals, audit-derived facts): those are closed/expired, not deleted.

## 13. Unresolved decisions (consolidated)

1. ~~Diff this catalogue against master-spec §10.3 verbatim; add/rename
   anything the spec names that is missing here.~~ **[VERIFIED
   2026-12-01]** Done: §10.3 diffed verbatim against the
   coordinator-supplied list; every §10.3 event is Present, Added, or
   Aliased — see §15. Re-check if the full master-spec text ever lands
   in the repo.
2. `(proposed)` events: confirm, rename, or drop each one at plan approval.
3. ITSM approvals: reuse the AAA approval store or a new store.
4. Kafka retention numbers (30/90 days proposed) and compaction scope.
5. Schema registry vs. local schema store.
6. CMDB coalescing window for discovery bursts.
7. SLA evaluator placement (in-engine vs. local consumer).
8. Tombstoning/redaction of event payloads on record deletion.
9. **[APPROVED DIRECTION — 2026-12-01 resolution, decision 8 +
   notification events]** The five notification events (§16) and the
   `molecule.itsm.notifications.v1` topic are approved direction
   only — NOT YET IMPLEMENTED. The fan-out/inbox question (whether
   group references expand to individual members; whether an in-app
   inbox or delivery channel consumes the events) remains OPEN
   (permission matrix OPEN-10).
10. **[GATE — 2026-12-01 resolution]** Canonical topic mapping
    reconciliation is a precondition for the Kafka producer: reconcile
    the `itsm.sync.*` → integrations-topic and `itsm.catalog.*` →
    CMDB-topic divergence before the producer ships. No producer
    implementation is authorized until the reconciliation is done and
    recorded.
11. **[UNVERIFIED — 2026-12-01 resolution]** Do not claim verified
    interoperability without tenant evidence for: ManageEngine
    `authtoken` acceptance, Jira approvals payload shape, Ivanti
    field names, SolarWinds pagination parameters. Kill-mid-write
    transaction crash test and Kafka retry exhaustion wall-clock test
    remain UNVERIFIED.

## 14. Sources

- **[VERIFIED]** `README.md`, `docs/phase-c-contract.md`,
  `src/shared/ipc.ts` (approvals, audit, TACACS/RADIUS scope), `rust/`
  layout — read 2026-12-01.
- Master spec §§8–10 as summarized in the commissioning task (full spec
  text not in repo — see §1 coverage note).

## 15. §10.3 conformance [VERIFIED 2026-12-01]

Every event named in master spec §10.3, checked against this catalogue
after the 2026-12-01 correction pass. Status meanings: **Present** —
the §10.3 name was already in the catalogue unchanged; **Added in this
correction** — the §10.3 name was missing and has been added (§§3–9);
**Alias of `<name>`** — the §10.3 name is now the canonical row and the
named previous proposal is retained in the same table for traceability.
No §10.3 event is missing. (65 events total.)

### Incidents (9/9)

| §10.3 event | Status |
|---|---|
| `itsm.incident.created` | Present |
| `itsm.incident.updated` | Present |
| `itsm.incident.assigned` | Present |
| `itsm.incident.priority_changed` | Present |
| `itsm.incident.escalated` | Present |
| `itsm.incident.major_declared` | Added in this correction (§3) |
| `itsm.incident.resolved` | Present |
| `itsm.incident.closed` | Present |
| `itsm.incident.reopened` | Present |

### Changes (20/20)

| §10.3 event | Status |
|---|---|
| `itsm.change.created` | Present |
| `itsm.change.imported` | Added in this correction (§4) |
| `itsm.change.updated` | Present |
| `itsm.change.assessment_completed` | Added in this correction (§4) |
| `itsm.change.approval_requested` | Present |
| `itsm.change.approved` | Present |
| `itsm.change.rejected` | Present |
| `itsm.change.approval_revoked` | Added in this correction (§4) |
| `itsm.change.scheduled` | Present |
| `itsm.change.precheck_started` | Added in this correction (§4) |
| `itsm.change.precheck_completed` | Added in this correction (§4) |
| `itsm.change.execution_started` | Present |
| `itsm.change.execution_completed` | Alias of `itsm.change.executed` (§4) |
| `itsm.change.execution_failed` | Present |
| `itsm.change.rollback_started` | Added in this correction (§4) — previous proposal `itsm.change.rolled_back` covered start + completion in one event; retained as previous proposal |
| `itsm.change.rollback_completed` | Added in this correction (§4) — see `rollback_started` |
| `itsm.change.verification_passed` | Alias of `itsm.change.verified` (§4) |
| `itsm.change.verification_failed` | Present |
| `itsm.change.closed` | Present |
| `itsm.change.cancelled` | Present |

### Problems (6/6)

| §10.3 event | Status |
|---|---|
| `itsm.problem.created` | Present |
| `itsm.problem.root_cause_identified` | Present |
| `itsm.problem.workaround_added` | Present |
| `itsm.problem.known_error_created` | Present |
| `itsm.problem.resolved` | Present |
| `itsm.problem.closed` | Present |

### Requests (7/7)

| §10.3 event | Status |
|---|---|
| `itsm.request.created` | Present |
| `itsm.request.approval_requested` | Present |
| `itsm.request.approved` | Present |
| `itsm.request.rejected` | Present |
| `itsm.request.fulfilment_started` | Added in this correction (§6) |
| `itsm.request.fulfilled` | Present |
| `itsm.request.cancelled` | Present |

### CMDB (6/6)

| §10.3 event | Status |
|---|---|
| `itsm.cmdb.ci.created` | Alias of `itsm.cmdb.ci_created` (§7) |
| `itsm.cmdb.ci.updated` | Alias of `itsm.cmdb.ci_updated` (§7) |
| `itsm.cmdb.ci.retired` | Added in this correction (§7) — distinct from tombstone `itsm.cmdb.ci_deleted`, which is retained as a separate event |
| `itsm.cmdb.relationship.created` | Alias of `itsm.cmdb.relationship_created` (§7) |
| `itsm.cmdb.relationship.updated` | Added in this correction (§7) |
| `itsm.cmdb.relationship.deleted` | Alias of `itsm.cmdb.relationship_deleted` (§7) |

### SLA and approvals (7/7)

| §10.3 event | Status |
|---|---|
| `itsm.sla.warning` | Alias of `itsm.sla.at_risk` (§8) |
| `itsm.sla.breached` | Present |
| `itsm.approval.requested` | Present |
| `itsm.approval.approved` | Present |
| `itsm.approval.rejected` | Present |
| `itsm.approval.expired` | Present |
| `itsm.approval.revoked` | Added in this correction (§8) |

### Integrations (10/10)

| §10.3 event | Status |
|---|---|
| `itsm.integration.connected` | Present |
| `itsm.integration.disconnected` | Present |
| `itsm.integration.capabilities_discovered` | Added in this correction (§9) |
| `itsm.integration.import_started` | Alias of `itsm.import.started` (§9) |
| `itsm.integration.import_completed` | Alias of `itsm.import.completed` (§9) |
| `itsm.integration.import_failed` | Alias of `itsm.import.failed` (§9) |
| `itsm.integration.sync_started` | Alias of `itsm.sync.started` (§9) |
| `itsm.integration.sync_completed` | Alias of `itsm.sync.completed` (§9) |
| `itsm.integration.sync_conflict` | Alias of `itsm.sync.conflict_detected` (§9) |
| `itsm.integration.sync_failed` | Alias of `itsm.sync.failed` (§9) |

## 16. Notification events — APPROVED DIRECTION (2026-12-01 resolution)

**Status: APPROVED DIRECTION — NOT YET IMPLEMENTED.** Source: user
record dated 2026-12-01, "Molecule — Open Decisions Resolution"
(decision 8 + "Notification events"). These names are approved for
inclusion; no schema change, migration, or implementation is authorized
by that record. Until implementation is separately approved, no code
path emits these events and they are not seeded in `event_schemas`.

| Event | Aggregate | Payload (approved shape — ids/references only) | Producer |
|---|---|---|---|
| `notification.requested` | notification | `notification_id, subject_ref, recipient_refs[], channel, requested_by, requested_at` | engine (notification service, when built) |
| `notification.delivery.started` | notification | `notification_id, recipient_ref, channel, attempt, started_at` | engine (notification service, when built) |
| `notification.delivery.completed` | notification | `notification_id, recipient_ref, channel, attempt, completed_at` | engine (notification service, when built) |
| `notification.delivery.failed` | notification | `notification_id, recipient_ref, channel, attempt, error{code,message,retryable}, failed_at` | engine (notification service, when built) |
| `notification.delivery.retry_scheduled` | notification | `notification_id, recipient_ref, channel, attempt, next_attempt_at, reason` | engine (notification service, when built) |

**Constraints (part of the decision, not guidance):**

- Notification events must **not** be authoritative — they record
  that a notification was requested / delivered / failed; they never
  decide an ITSM outcome. A consumer must never treat a
  `notification.delivery.completed` as proof that the underlying
  ITSM state changed.
- Notification events must **avoid sensitive content** — payloads
  carry ids and references only (recipient references, never secret
  values, tokens, or message bodies that could carry secrets). The
  Step 5 payload rules (ids/states/codes only, no free text, no
  secrets) apply to these events as to all others.
- Notification events must **not roll back ITSM transactions** —
  a notification failure never undoes the domain change that caused
  it; delivery failure is recorded (`delivery.failed` /
  `delivery.retry_scheduled`), never compensated by reversing the
  ITSM record.

**Relation to the existing `itsm.notification.sent`:** Step 5's ECA
action `notification.send` emits `itsm.notification.sent` into the
outbox (event-only, per the Domain Model). That event is unchanged by
this record. The five events above are the delivery-lifecycle
companions for a future notification service; how `itsm.notification.sent`
relates to `notification.requested` (same event renamed, or a distinct
request record) is decided at implementation time, not by this record.

**Kafka topic:** `molecule.itsm.notifications.v1` (§11) — approved
direction, producer not built. Key: `notification id`. Retention:
30 days (recommendation, same as §11 — the user must confirm
retention numbers, §13 item 4).

**Permission boundaries (planned, NOT implemented):** see permission
matrix §7.7 — `events:replay` separate if implemented,
`events:admin` only if justified by a distinct boundary. Notification
delivery itself runs as an internal engine service when built; whether
a standalone `itsm.notification:send` permission is needed remains
OPEN (permission matrix OPEN-10).

## 17. Workflows (Step 14 — DONE 2026-12-02)

**Status: IMPLEMENTED.** Source: migration v16 seeds all 20 types
at v1 in `event_schemas` (registry total 148 → 168); the emitter
is `rust/src/workflow.rs` (`emit_instance_event`); the Kafka
topic is `molecule.workflow.events.v1` (§11), keyed by instance
id. Design doc: `docs/itsm/MOLECULE_ITSM_STEP14_WORKFLOW.md`.

| Event | Aggregate | Payload (ids/states/codes only) | Producer |
|---|---|---|---|
| `molecule.workflow.definition_created` | definition | `definitionId, definitionVersion, createdBy` | `workflow.definition.create` |
| `molecule.workflow.definition_updated` | definition | `definitionId, definitionVersion, createdBy` | `workflow.definition.update` (new version) |
| `molecule.workflow.enabled` | definition | `definitionId, definitionVersion` | `workflow.definition.enable` |
| `molecule.workflow.disabled` | definition | `definitionId, definitionVersion` | `workflow.definition.disable` |
| `molecule.workflow.trigger_matched` | instance | `instanceId, definitionId, definitionVersion, triggerEventId, triggerEventType` | outbox consumer `workflow` |
| `molecule.workflow.trigger_skipped_duplicate` | instance | `instanceId, definitionId, definitionVersion, triggerEventId, triggerEventType` | `start_from_event` (redelivered trigger) |
| `molecule.workflow.started` | instance | `instanceId, definitionId, definitionVersion, triggerEventId, triggerEventType, status` | `workflow.start` / consumer / ECA `workflow.start` |
| `molecule.workflow.step_started` | step | `instanceId, stepKey, attempt` | `advance_instance` (step lock) |
| `molecule.workflow.step_completed` | step | `instanceId, stepKey, attempt` | `advance_instance` (step outcome) |
| `molecule.workflow.step_failed` | step | `instanceId, stepKey, attempt, errorCode` | `advance_instance` (step outcome) |
| `molecule.workflow.step_retried` | step | `instanceId, stepKey, attempt` | `advance_instance` (retry) |
| `molecule.workflow.waiting` | instance | `instanceId, stepKey, waitKind` (`signal` / `timer` / `window`) | `advance_instance` (waiting transition) |
| `molecule.workflow.signal_received` | instance | `instanceId, stepKey, signalName` | `workflow.signal` |
| `molecule.workflow.timer_fired` | instance | `instanceId, stepKey, timerId` | `workflow.processTimers` |
| `molecule.workflow.compensation_started` | instance | `instanceId, definitionId, definitionVersion` | `run_compensation` |
| `molecule.workflow.compensation_completed` | instance | `instanceId, outcome` (`completed` / `partial`) | `run_compensation` |
| `molecule.workflow.completed` | instance | `instanceId, definitionId, definitionVersion` | `advance_instance` |
| `molecule.workflow.failed` | instance | `instanceId, definitionId, definitionVersion, errorCode` | `advance_instance` (failure; free-text reason stays in the audit row, NOT the payload) |
| `molecule.workflow.cancelled` | instance | `instanceId, definitionId, definitionVersion, cancelledBy` | `workflow.cancel` |
| `molecule.workflow.resumed_after_restart` | instance | `instanceId, definitionId, definitionVersion, uncertainSteps` (count) | `restart_recovery` on engine startup |

**Constraints (enforced, not guidance):**

- Payloads carry ids/states/codes/counts only — no configs,
  command text, device output, credentials or free text (same
  Step 5 payload rules as §1; the `failed` event's free-text
  reason is deliberately excluded).
- Every event is emitted in the same transaction as the state
  change it describes; rollback removes the event
  (unit test `outbox_emission_is_atomic_with_rollback`).
- `trigger_skipped_duplicate` is the idempotency record: a
  redelivered trigger emits it instead of creating a second
  instance (UNIQUE `(definition_id, trigger_event_id)` is the
  backstop). The loop guard checks the causation chain's
  ANCESTORS only, so a redelivery is not mistaken for a loop
  (Step 14 doc §5).
- The simulated Relay's outcomes are never workflow events:
  `relay.job.submit` in production emits only the refusal
  (`step_failed`, `errorCode: RELAY_NOT_IMPLEMENTED`); the
  `#[cfg(test)]` simulated relay is labelled SIMULATED in every
  result it produces and is unreachable from production RPC.

## 18. Kafka event catalogue expansion (DONE 2026-12-02)

**Status: IMPLEMENTED.** Source: migration v17 seeds 181 new
types at v1 in `event_schemas` (registry total 168 → 349) and adds
three nullable envelope columns to `itsm_outbox` (`trace_id`,
`idempotency_key`, `data_classification` — NULL = absent /
unclassified, no backfill). The machine-checkable source is
`rust/event_catalogue.json` (502 entries: 349 registered + 153
§5 proposed), generated mechanically by
`scripts/generate-event-catalogue.py`; the Rust test
`kafka::tests::catalogue_matches_registry_and_topics` fails if the
registry and the catalogue diverge. Proposal: the Kafka expansion
proposal (2026-12-02); audit decisions: the coordinator's
`kafka-expansion-audit.md` (the authority — deviations are
recorded at the end of this section, none so far).

### 18.1 Audit decisions applied

- **4 drops (NOT registered):** `itsm.cmdb.ci.discovered` →
  keep `itsm.cmdb.ci_discovered`; `itsm.cmdb.ci.reconciliation_conflict`
  → keep `itsm.cmdb.ci_conflict_detected`;
  `itsm.sync.record_quarantined` → keep `itsm.sync.quarantined`;
  `itsm.customfield.definition_deprecated` → keep
  `itsm.customfield.deprecated`. Each drop is asserted absent from
  both the registry and the catalogue by the Rust test.
- **Keep-both records** (same words, different concepts): incident
  vs problem workaround; change execution-step vs whole-execution;
  task lifecycle vs created/completed; CMDB reconciliation
  started/resolved vs completed; catalog item published/retired/
  versioned vs created/updated; approval vs change revalidation;
  change rollback decision/outcome vs execution; API credential
  vs engine secret; knowledge lifecycle vs CRUD; webhook
  processing stages vs receipt.
- **§5 canonical names:** the 8 Relay job names are ONE family
  with the Step 15/16 plan; plan underscore group names win
  (`group_created/updated/member_added/member_removed` —
  proposal `group.created` and `membership_changed` NOT adopted);
  `molecule.relay.node.capability_changed` and plan
  `molecule.relay.capability_changed` BOTH stand with distinct
  meanings; `job.progressed` NOT adopted (plan volume rule);
  `job.result_received` NOT adopted (covered by plan
  `job.evaluated`); `job.evidence_uploaded` NOT adopted (covered
  by plan `evidence_stored`); `job.result_rejected`,
  `job.offline_buffered`, `job.reconciled`,
  `job.credential_lease_issued/revoked` KEEP as proposed;
  `molecule.automation.diff_computed` wins over `diff.generated`;
  `drift.detected/accepted` are catalogue-only awaiting the A4
  baseline-rule decision (plan E-5); the monitoring topic is
  `molecule.observability.events.v1` carrying
  `molecule.monitoring.*` (alerts only, not metric samples).
  §5 entries keep their proposal name as `event` with
  `canonical_event` recorded where a decision renames or does
  not adopt it (e.g. `diff.generated` → `canonical_event:
  molecule.automation.diff_computed`; `job.progressed` has no
  `canonical_event`, note "Not adopted"); plan-only names are NOT
  separate entries, so the §5 count stays 153.

### 18.2 New topic map (11 → 17 topics)

| Topic | Family | Notes |
|---|---|---|
| `molecule.itsm.sync.v1` | `itsm.sync.*` | Split from integrations |
| `molecule.itsm.catalog.v1` | `itsm.catalog.*` | Split from CMDB |
| `molecule.itsm.knowledge.v1` | `itsm.knowledge.*` | Previously unmapped |
| `molecule.itsm.customfields.v1` | `itsm.customfield.*` | Previously unmapped |
| `molecule.itsm.notifications.v1` | `itsm.notification.*` | Previously explicit `None` in `topic_for()`; now mapped — registration only, no notification service emits yet |
| `molecule.itsm.webhooks.v1` | `itsm.webhook.*` | Previously unmapped; no webhook listener in v1 |

All existing topic names are unchanged. The splits move 6
already-registered events to new topics: sync `quarantined`,
`record_created`, `record_synchronized`, `conflict_resolved`;
catalog `created`, `updated`. This is safe because no producer
and no broker exist yet — nothing has ever published those
events to a topic, so no consumer can be broken by the move.
After this step every registered event maps to exactly one topic
(`local_only` is empty — asserted by the Rust test); the 10
§5 families are NOT in `topic_for()`.

### 18.3 Envelope mapping (proposal §7 Table 23)

Only the three new nullable columns were added (see the status
line above). Every other proposed field already has a current
equivalent; no field was renamed:

| Proposed field | Current equivalent |
|---|---|
| `event_id` | `event_id` |
| `event_type` | `event_type` |
| `schema_version` | `event_version` + `schema_id` (`"<type>/v1"`) |
| `occurred_at` | `occurred_at` |
| `recorded_at` | `created_at` |
| `workspace_id` | `workspace` |
| `aggregate_type` | `entity_type` |
| `aggregate_id` | `entity_id` |
| `aggregate_version` | `aggregate_sequence` |
| `actor` | `actor_json` |
| `source` | `source` + `producer` |
| `correlation_id` | `correlation_id` |
| `causation_id` | `causation_id` |
| `payload` | `payload_json` |
| `trace_id` | **NEW** nullable column (v17) |
| `idempotency_key` | **NEW** nullable column (v17) |
| `data_classification` | **NEW** nullable column (v17) |

### 18.4 Emission-status summary counts

| Set | Emitted | Registered, not yet emitted | Proposed (catalogue only) | Total |
|---|---|---|---|---|
| Baseline (pre-expansion) | 147 | 21 | — | 168 |
| New §4 registrations | 9 | 172 | — | 181 |
| **Registered total** | **156** | **193** | — | **349** |
| §5 proposed | — | — | 153 | 153 |
| **Catalogue total** | | | | **502** |

The 9 newly wired emissions (each replaces the broad event it
refines for that call — never both for the same call):

| Event | Backing operation |
|---|---|
| `itsm.sla.paused` / `itsm.sla.resumed` | `itsm.sla.pause` / `resume` (replaces `itsm.sla.updated`) |
| `itsm.knowledge.submitted_for_review` / `archived` / `expired` | `submitForReview` / `archive` / `expire` via `set_kb_revision_state` (replaces `itsm.knowledge.updated`) |
| `itsm.knowledge.feedback_recorded` | `itsm.knowledge.addFeedback` (replaces `itsm.knowledge.updated`) |
| `molecule.security.session_created` | `auth.login` and the pending-password-change completion (session issuance is its own fact, distinct from `login_succeeded`) |
| `itsm.approval.delegated` | `itsm.approval.decide` `delegateTo` branch, in the same transaction |
| `itsm.integration.instance_updated` | `integration.instance.update` (field updates wrapped in `itsm::in_tx`; empty-changes check inside the tx before the emit) |

Not wired, with reasons in the catalogue entries: all
`molecule.network.aaa_*` (no device AAA execution exists); all
`itsm.webhook.*` new (no webhook listener in v1); all 6
notification events (no notification service emits yet);
`itsm.sync.batch_*` (sync runs already emit
`itsm.integration.sync_started/completed/failed`); incident
field-change events (covered by `itsm.incident.updated`);
`itsm.task.*` lifecycle (task state changes go through
`update_request_task`, which emits `itsm.request.updated`);
`molecule.security.user_disabled/user_enabled` (status change
covered by `molecule.security.user_updated`); change execution
steps (no distinct step ops); CMDB/catalog/sync remainder (no
distinct backing ops found). `molecule.workflow.step_skipped`
is registered but NEVER wired (OPEN-14-5: no skip outcome
exists in the engine).

### 18.5 What is still open

- §5 (153 proposed entries): awaiting domain state-machine
  approval — the gate note on every §5 entry. No §5 domain
  model was built.
- Retention classes in the catalogue are RECOMMENDATIONS, not
  approved policy (same standing position as §11).
- Kafka producer is NOT built (OPEN-13 stands); no broker, no
  rdkafka, no producer code. The registry and topics are a
  contract the future producer will honour.
- Migration v17 is taken by this expansion; Relay Step 16's
  migration becomes v18.
