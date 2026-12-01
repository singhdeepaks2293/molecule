# Molecule ITSM — Event Emission Checklist (Step 5, Track A)

Every mutating operation writes a versioned event to the SQLite outbox
in the **same transaction** as the state change (Kafka mandate,
S-10/S-11 decision update 2026-12-01). This file is the per-module
checklist: operation → event(s) → how it is verified. Any operation
that mutates state without an event is a defect — fix it, don't note it.

**How to read the "Verified by" column**

- **Step 5 direct** — `rust/tests/itsm_step5_tests.rs` asserts the event
  exists (with payload/causation checks) immediately after the operation.
- **Module suite** — the module's own integration suite exercises the
  operation; event presence is spot-checked by the outbox tests
  (`outbox_step4_events_no_free_text` for problems/requests,
  `outbox_atomicity_rollback` for the same-transaction rule) and by the
  Step 5 dispatch tests, which deliver every pending event.
- **Call-site audit** — verified by reading the emission call site
  (function → event literal/constant) during the Step 5 audit
  (2026-12-01). The audit covered every `enqueue_*` / `emit_aaa*` call
  site in `rust/src/itsm.rs`, `rust/src/itsm_step4.rs` and
  `rust/src/handlers.rs` (63 + 63 + 38 sites).

**Rules every row obeys** (enforced in `rust/src/events.rs` +
`rust/src/itsm.rs::enqueue_event_for_actor`)

- Unknown event types are refused at emission (`VALIDATION_FAILED`),
  never silently accepted (registry lookup, `event_schemas` v1).
- Payload allow-list per family; any secret-named key
  (`password`/`secret`/`token`/`seed`/`apikey` substring, bare `key`,
  `*_key`, `key_id`) is refused at emission — never stripped silently.
- Payloads carry ids/states/codes only: no free text, no secrets, no
  Layer-3 snapshots, attachments by reference only. 256 KiB soft cap.
- A fresh `corr_<uuid>` correlation_id is minted when none is supplied;
  `causation_id` is null except for events an ECA action emits, where it
  is the triggering event's id.

## AAA / security / network (`handlers.rs`)

| Operation (IPC method) | Event(s) emitted | Verified by |
|---|---|---|
| `auth.setupFirstAdmin` | `molecule.security.user_created` | Step 5 direct (`aaa_emission_checklist`) |
| `auth.login` — success (no MFA) | `molecule.security.login_succeeded` (`mfaMethod: "password"`) | Step 5 direct |
| `auth.login` — success via MFA | `molecule.security.login_succeeded` (`mfaMethod: "totp"` / `"recovery-code"`, at `mfa_challenge`) | Step 5 direct (login path) |
| `auth.login` — wrong password | `molecule.security.login_failed` (`reasonCode: "invalid-credentials"`, `failedAttempts`) — best-effort, audit is authoritative | Step 5 direct |
| `auth.login` — unknown user / disabled / locked attempt | `molecule.security.login_failed` (`reasonCode: "invalid-credentials"` / `"account-disabled"` / `"account-locked"`) — best-effort, no state change to transact with | Step 5 direct |
| `auth.login` — lockout threshold reached | `molecule.security.login_failed` + `molecule.security.account_locked` (`reasonCode: "lockout-threshold"`, `failedAttempts`, `threshold`, `lockoutMinutes`), same tx | Step 5 direct (`lockout_emits_account_locked`) |
| `auth.logout` | `molecule.security.session_revoked` (session id, username) | Step 5 direct |
| `auth.mfaChallenge` — expired pending session | `molecule.security.session_revoked` | Call-site audit |
| `auth.mfaChallenge` — failure | `molecule.security.login_failed` (`reasonCode: "mfa-invalid"`) — best-effort | Call-site audit |
| `auth.changePassword` | `molecule.security.password_changed` + one `molecule.security.session_revoked` per revoked session | Call-site audit |
| `auth.setupMfa` / `auth.verifyMfaSetup` / `auth.regenerateRecoveryCodes` | `molecule.security.mfa_changed` (`setup-started` / `enabled`) / `molecule.security.recovery_codes_regenerated` | Call-site audit |
| `users.create` | `molecule.security.user_created` (username, roles, displayName) | Step 5 direct |
| `users.update` (incl. role / status change) | `molecule.security.user_updated` (`changedFields`, roles/status when changed) + per-session `session_revoked` when roles change or the user is deactivated | Step 5 direct |
| `users.suspend` / `users.reactivate` | `molecule.security.user_updated` (`changedFields: ["status"]`, status) + per-session `session_revoked` on suspend | Step 5 direct |
| `users.revokeSessions` / `sessions.revoke` / `sessions.revokeAll` | one `molecule.security.session_revoked` per revoked session | Call-site audit |
| `roles.create` / `roles.update` / `roles.delete` | `molecule.security.role_created` / `role_updated` / `role_deleted` (name, permissions when changed) | Step 5 direct (create/update) |
| `policies.setAuth` | `molecule.security.policy_changed` (`policyKind: "auth"`, `policyId: "auth"`) | Step 5 direct |
| `aaa.policies.create` / `aaa.policies.update` | `molecule.security.policy_changed` (`policyKind: "aaa"`, `policyId`, `policyName`) | Step 5 direct (create) |
| `aaa.approvals.request` | `molecule.security.approval_requested` (`requestedBy`) | Step 5 direct |
| `aaa.approvals.approve` / `aaa.approvals.reject` | `molecule.security.approval_approved` / `approval_rejected` (`requestedBy`, `decidedBy`) | Step 5 direct (approve) |
| `settings.set` | `molecule.security.settings_changed` (setting name only — value never emitted) | Call-site audit |
| `aaa.tacacs.setConfig` / `aaa.radius.setConfig` | `molecule.network.aaa_config_changed` (service only — config values never emitted, may hold shared secrets) | Step 5 direct (tacacs) |
| `aaa.tacacs.addClient` / `aaa.radius.addClient` | `molecule.network.aaa_client_changed` (`action: "added"`) | Step 5 direct (tacacs) |
| `aaa.tacacs.updateClient` / `aaa.radius.updateClient` | `molecule.network.aaa_client_changed` (`action: "updated"`, `changedFields`) | Call-site audit |
| `aaa.tacacs.disableClient` / `aaa.radius.disableClient` | `molecule.network.aaa_client_changed` (`action: "disabled"`) | Call-site audit |
| `aaa.tacacs.rotateClientSecret` / `aaa.radius.rotateClientSecret` | `molecule.network.aaa_client_changed` (`action: "secret-rotated"`, `rotatedAt` — metadata only) | Call-site audit |
| `aaa.groups.create` / `update` / `delete` | `molecule.network.server_group_changed` (`action: "created"` / `"updated"` / `"deleted"`, members array) | Step 5 direct (create) |
| `aaa.secrets.create` | `molecule.security.secret_created` (id + name only) | Step 5 direct |
| `aaa.secrets.rotate` | `molecule.security.secret_rotated` (id + name + `rotatedAt` — metadata only, value never emitted) | Step 5 direct |
| `aaa.secrets.delete` | `molecule.security.secret_deleted` (id + name) | Call-site audit |

Deliberately **not** emitted: `molecule.network.device_backup_completed` /
`device_backup_failed` — reserved names; device execution does not exist,
so they are never faked. They are not seeded in the registry either.

## Incidents (`itsm.rs`)

| Operation (IPC method) | Event(s) emitted | Verified by |
|---|---|---|
| `itsm.incident.create` | `itsm.incident.created` | Step 5 direct (`envelope_and_schema_registry`, `per_aggregate_ordering_gapless`) |
| `itsm.incident.update` | `itsm.incident.updated`; `itsm.incident.priority_changed` when the priority changes | Module suite |
| `itsm.incident.transition` | `itsm.incident.status_changed` | Step 5 direct (`per_aggregate_ordering_gapless`) |
| `itsm.incident.assign` | `itsm.incident.assigned` | Call-site audit |
| `itsm.incident.escalate` | `itsm.incident.escalated` (+ `priority_changed` when the priority changes) | Call-site audit |
| `itsm.incident.declareMajor` / `clearMajor` | `itsm.incident.major_declared` / `major_cleared` | Call-site audit |
| `itsm.incident.addComment` | `itsm.incident.comment_added` | Step 5 direct (`per_aggregate_ordering_gapless`) |
| `itsm.incident.addWorkNote` | `itsm.incident.updated` (`kind: "work-note"`) | Step 5 direct (`per_aggregate_ordering_gapless`) |
| `itsm.incident.addWatcher` / `removeWatcher` | `itsm.incident.updated` | Call-site audit |
| `itsm.incident.addAttachment` | `itsm.incident.updated` (file reference only) | Call-site audit |
| `itsm.incident.addLink` / `removeLink` | `itsm.incident.linked` / `itsm.incident.updated` | Call-site audit |
| `itsm.incident.resolve` / `close` / `reopen` / `cancel` | `itsm.incident.resolved` / `closed` / `reopened` / `cancelled` | Call-site audit |
| `itsm.incident.delete` | `itsm.incident.deleted` | Call-site audit |
| `itsm.incident.setCustomFieldValue` | `itsm.incident.updated` (`changes.customFields: {fieldKey, definitionVersion}` — the value itself is never emitted) | Module suite |
| `itsm.customField.createDefinition` / `updateDefinition` / `deprecateDefinition` | `itsm.customfield.created` / `updated` / `deprecated` | Module suite |

Note (Step 5 fix): incident `setCustomFieldValue` used to emit the old/new
field values and the raw field key; it now emits only the field key and
definition version. `checkConflicts`' `conflict_checked_at` write side
effect emits `itsm.change.updated` (`changedFields: ["conflictCheckedAt"]`).

## Changes (`itsm.rs`)

| Operation (IPC method) | Event(s) emitted | Verified by |
|---|---|---|
| `itsm.change.create` (+ `createFromIncident`) | `itsm.change.created` | Module suite; Step 5 direct (approved flow drives `create` first) |
| `itsm.change.update` | `itsm.change.updated`; `itsm.change.approval_revoked` when an approval is revoked by the update | Module suite |
| `itsm.change.transition` | `itsm.change.updated` | Module suite |
| `itsm.change.requestApproval` | `itsm.change.approval_requested` (+ `assessment_completed` when the assessment step runs) | Module suite; Step 5 direct (approved flow) |
| `itsm.change.decideApproval` | `itsm.change.approved` / `rejected` (+ `updated` for the decision bookkeeping) | Step 5 direct (`eca_seed_rule_3`, `dlq_retry_discard_replay`) |
| `itsm.change.revokeApproval` | `itsm.change.approval_revoked` (Step 5 gap fill) | Call-site audit |
| `itsm.change.schedule` | `itsm.change.scheduled` | Module suite |
| `itsm.change.checkConflicts` | `itsm.change.updated` (`changedFields: ["conflictCheckedAt"]`) — the check writes `conflict_checked_at` | Call-site audit |
| `itsm.change.startPrecheck` / `completePrecheck` | `itsm.change.precheck_started` / `precheck_completed` | Call-site audit |
| `itsm.change.execute` | `itsm.change.approval_requested` (when execution needs approval) / `execution_started` | Call-site audit |
| `itsm.change.recordExecution` | `itsm.change.execution_completed` / `execution_failed` | Call-site audit |
| `itsm.change.rollback` | `itsm.change.rollback_started` / `rollback_completed` | Call-site audit |
| `itsm.change.verify` | `itsm.change.verification_passed` / `verification_failed` | Call-site audit |
| `itsm.change.cancel` / `close` / `delete` | `itsm.change.cancelled` / `closed` / `deleted` | Call-site audit |
| `itsm.change.addComment` / `addWorkNote` / `addLink` / `removeLink` / `addAttachment` | `itsm.change.updated` | Call-site audit |
| `itsm.change.recordBackup` | `itsm.change.updated` (backup reference only) | Call-site audit |
| `itsm.change.dryRun` | `itsm.change.updated` | Call-site audit |
| `itsm.change.setCustomFieldValue` | `itsm.change.updated` | Module suite |
| `itsm.change.addCalendarEntry` | `itsm.change.calendar_entry_created` | Call-site audit |
| `itsm.change.createTemplate` / `deactivateTemplate` | `itsm.change.template_created` / `template_deactivated` | Call-site audit |
| Approval expiry refresh (internal — runs when a change is read/checked, not an IPC method) | `itsm.change.approval_expired` | Call-site audit |

## Problems (`itsm_step4.rs`)

| Operation (IPC method) | Event(s) emitted | Verified by |
|---|---|---|
| `itsm.problem.create` / `createFromIncidents` | `itsm.problem.created` | Module suite (`outbox_step4_events_no_free_text` asserts presence + no free text) |
| `itsm.problem.update` | `itsm.problem.updated` | Module suite |
| `itsm.problem.transition` | state event per transition (`assigned` / `root_cause_identified` / `known_error_created` / `workaround_added` / `resolved` / `closed` / `reopened` / `cancelled`, else `updated`) | Module suite |
| `itsm.problem.assign` | `itsm.problem.assigned` | Module suite |
| `itsm.problem.recordRootCause` | `itsm.problem.root_cause_identified` | Module suite |
| `itsm.problem.markKnownError` | `itsm.problem.known_error_created` (+ `updated`) | Module suite |
| `itsm.problem.addWorkaround` | `itsm.problem.workaround_added` | Module suite |
| `itsm.problem.linkIncident` / `unlinkIncident` | `itsm.problem.updated` (`linkedIncidentId`, `changedFields: ["links"]`) — Step 5 gap fill | Call-site audit |
| `itsm.problem.addActionItem` / `updateActionItem` | `itsm.problem.updated` (`actionItemId`, `actionItemState`) — Step 5 gap fill | Call-site audit |
| `itsm.problem.addEvidence` | `itsm.problem.updated` (`evidenceKind`, `evidenceRef` — reference only) — Step 5 gap fill | Call-site audit |
| `itsm.problem.linkChange` | `itsm.problem.updated` (`linkedChangeId`) — Step 5 gap fill | Call-site audit |
| `itsm.problem.addComment` | `itsm.problem.updated` (`commentId`, `authorId`, `visibility` — text never emitted) — Step 5 gap fill | Call-site audit |
| `itsm.problem.delete` | `itsm.problem.deleted` | Module suite |
| `itsm.problem.createKnowledgeDraft` | `itsm.knowledge.created` (draft) | Module suite |

## Service requests + catalog (`itsm_step4.rs`)

| Operation (IPC method) | Event(s) emitted | Verified by |
|---|---|---|
| `itsm.request.create` | `itsm.request.created` | Module suite (`outbox_step4_events_no_free_text`) |
| `itsm.request.transition` / `triage` / `fulfil` / `cancel` / `close` / `reopen` | state event per transition (`approved` / `rejected` / `cancelled` / `closed` / `fulfilled`, else `updated`) | Module suite |
| `itsm.request.requestApproval` | `itsm.request.approval_requested` + `itsm.approval.requested` | Module suite |
| `itsm.request.startFulfilment` | `itsm.request.fulfilment_started` | Module suite |
| `itsm.request.updateTask` / `addComment` / `addAttachment` | `itsm.request.updated` (`taskId`/`taskState`; `commentId`; `attachmentId` + file reference only) — Step 5 gap fill | Call-site audit |
| `itsm.request.createChange` (`createChangeFromRequest`) | `itsm.change.created` (via the change path) + `itsm.request.updated` (`linkedChangeId`) — Step 5 gap fill | Call-site audit |
| `itsm.request.delete` | `itsm.request.deleted` | Module suite |
| `itsm.catalog.create` | `itsm.catalog.created` | Module suite |
| `itsm.catalog.update` | `itsm.catalog.updated` | Module suite |
| `itsm.catalog.activate` / `deactivate` | `itsm.catalog.updated` (`fromStatus`/`toStatus`) — Step 5 gap fill | Call-site audit |
| `itsm.catalog.order` | `itsm.request.created` (the order becomes a request) | Module suite (`outbox_step4_events_no_free_text`) |

## CMDB (`itsm_step4.rs`)

| Operation (IPC method) | Event(s) emitted | Verified by |
|---|---|---|
| `itsm.cmdb.createClass` | `itsm.cmdb.class_created` (`className`, `parentClass`) — Step 5 gap fill | Call-site audit |
| `itsm.cmdb.createCi` | `itsm.cmdb.ci.created` | Module suite |
| `itsm.cmdb.updateCi` | `itsm.cmdb.ci.updated` | Module suite |
| `itsm.cmdb.transitionCi` | `itsm.cmdb.ci.updated` / `itsm.cmdb.ci.retired` (retire transition) | Module suite |
| `itsm.cmdb.deleteCi` | `itsm.cmdb.ci_deleted` | Module suite |
| `itsm.cmdb.addRelationship` / `removeRelationship` | `itsm.cmdb.relationship.created` / `deleted` | Module suite |
| `itsm.cmdb.mergeCis` | two `itsm.cmdb.ci.updated` (winner: `mergedFrom`; loser: `toStatus: "superseded"`, `supersededBy`) — Step 5 gap fill | Call-site audit |
| `itsm.cmdb.reconcile` | `itsm.cmdb.reconciliation_completed` | Module suite |
| `itsm.cmdb.resolveReconConflict` | `itsm.cmdb.ci_conflict_detected` | Module suite |
| `itsm.cmdb.setCustomFieldValue` | per-record `updated` event (`recordId`, `recordType`, `fieldKey`, `definitionId`, `definitionVersion` — value never emitted) — Step 5 gap fill | Call-site audit |

## SLA (`itsm_step4.rs`)

| Operation (IPC method) | Event(s) emitted | Verified by |
|---|---|---|
| `itsm.sla.createPolicy` | `itsm.sla.defined` | Step 5 direct (ECA tests create policies first) |
| `itsm.sla.updatePolicy` / `deactivatePolicy` | `itsm.sla.updated` — Step 5 gap fill | Call-site audit |
| `itsm.sla.createCalendar` | `itsm.sla.defined` (`calendarId`, `calendarTimezone`) — Step 5 gap fill | Call-site audit |
| `itsm.sla.updateCalendar` | `itsm.sla.updated` — Step 5 gap fill | Call-site audit |
| `itsm.sla.evaluate` (direct call) | `itsm.sla.warning` / `breached` / `met` — only on transition into the state; re-evaluation never re-emits | Module suite; Step 5 direct (via rule 1) |
| `itsm.sla.evaluate` (as ECA `sla.evaluate` action) | same three events, with `causation_id` = triggering event and the triggering correlation_id | Step 5 direct (`eca_seed_rule_1…`) |
| `itsm.sla.pause` / `resume` | `itsm.sla.updated` (`slaPaused`) on the incident/request aggregate — Step 5 gap fill | Call-site audit |

## Knowledge (`itsm_step4.rs`)

| Operation (IPC method) | Event(s) emitted | Verified by |
|---|---|---|
| `itsm.knowledge.create` | `itsm.knowledge.created` | Module suite |
| `itsm.knowledge.update` | `itsm.knowledge.updated` | Module suite |
| `itsm.knowledge.submitForReview` / `archive` / `expire` | `itsm.knowledge.updated` (`fromState`/`toState`) — Step 5 gap fill | Call-site audit |
| `itsm.knowledge.publish` | `itsm.knowledge.published` (`authorId`, `linkedRecordIds`) | Step 5 direct (`eca_seed_rule_4…`) |
| `itsm.knowledge.requestApproval` | `itsm.approval.requested` | Module suite |
| `itsm.knowledge.addFeedback` | `itsm.knowledge.updated` (`feedbackId`, `helpful`) — Step 5 gap fill | Call-site audit |
| `itsm.knowledge.linkRecord` | `itsm.knowledge.updated` (`linkedRecordIds`, `targetType`) — Step 5 gap fill | Call-site audit |
| `itsm.knowledge.delete` | `itsm.knowledge.deleted` | Module suite |

## Approvals — generic service (`itsm_step4.rs`)

| Operation (IPC method) | Event(s) emitted | Verified by |
|---|---|---|
| `itsm.approval.request` (generic, incl. request/knowledge flows) | `itsm.approval.requested` | Module suite |
| `itsm.approval.decide` (approve, quorum met) | the record-specific approved event (`itsm.request.approved`, `itsm.change.approved`, …) — there is no generic `decided` event | Module suite |
| `itsm.approval.decide` (deny) | `itsm.approval.decide.denied` | Call-site audit |
| `itsm.approval.decide` (delegate to another decider) | `itsm.approval.delegate` | Call-site audit |
| `itsm.approval.revoke` | `itsm.approval.revoked` | Call-site audit |

## ECA rule actions (emitted by the dispatcher, not by IPC)

| Action | Event(s) emitted | Verified by |
|---|---|---|
| `sla.evaluate` | `itsm.sla.warning` / `breached` / `met` on transition, `causation_id` = triggering event, same `correlation_id`, actor `system:eca` | Step 5 direct (`eca_seed_rule_1…`) |
| `notification.send` | one `itsm.notification.sent` per resolved recipient (`recipientType`, `recipientId`, `subjectRef`, `triggerEventType`, `triggerEventId`), `causation_id` = triggering event, same `correlation_id`, actor `system:eca` | Step 5 direct (rules 2, 3, 4 + loop-guard test) |
| `workflow.start` | `molecule.workflow.started` (+ the instance's own step/lifecycle events as it advances), `causation_id` = triggering event, actor `system:workflow` (via `system:eca`); unknown/disabled definition = refused, recorded in `eca_rule_runs`, no instance | Step 14 unit (`eca_workflow_start_launches_and_unknown_definition_refused`) |

## Workflows — Step 14 (`workflow.rs`)

Every row emits in the same transaction as the state change;
rollback removes the event (unit test
`outbox_emission_is_atomic_with_rollback`). Payloads are
ids/states/codes/counts only; the `failed` event's free-text
reason lives in the audit row, not the payload.

| Operation (IPC method) | Event(s) emitted | Verified by |
|---|---|---|
| `workflow.definition.create` | `molecule.workflow.definition_created` | Step 14 integration (`workflow_seeds_permissions_and_registry`, `workflow_start_signal_cancel_happy_path`) |
| `workflow.definition.update` | `molecule.workflow.definition_updated` | Step 14 integration (`workflow_definition_immutability_and_versioning`) |
| `workflow.definition.enable` / `.disable` | `molecule.workflow.enabled` / `.disabled` | Call-site audit (`set_definition_enabled` in `workflow.rs`) — no dedicated test; the seed definitions arrive enabled via the migration |
| `workflow.start` | `molecule.workflow.started` (+ `trigger_matched` from the consumer path); re-start with the same trigger event id returns the existing instance with `duplicate:true` and emits `molecule.workflow.trigger_skipped_duplicate` | Step 14 integration (`workflow_idempotent_start_and_replay_safety`, `workflow_start_signal_cancel_happy_path`) + smoke |
| `workflow.signal` | `molecule.workflow.signal_received`, then the instance's step/lifecycle events as it advances | Step 14 integration + smoke |
| `workflow.cancel` | `molecule.workflow.cancelled` | Step 14 integration + smoke |
| `workflow.advance` / synchronous advance | `molecule.workflow.step_started` / `step_completed` / `step_failed` / `step_retried` / `waiting` / `completed` / `failed` as the instance moves | Step 14 integration + smoke |
| `workflow.processTimers` | `molecule.workflow.timer_fired` per fired timer, then the instance's step/lifecycle events | Step 14 integration (`workflow_timer_fires_via_process_timers`) + smoke |
| `workflow.checkStep` | `molecule.workflow.step_retried` (on `retry`) / step outcome events; the only way past `state-check` | Step 14 integration (`workflow_restart_recovery_marks_state_check_not_blind_retry`) + smoke |
| Engine startup (`restart_recovery`) | `molecule.workflow.resumed_after_restart` per non-terminal instance with a stale lease (idempotent — second run emits nothing) | Step 14 integration + smoke |
| Instance failure (any cause) | `molecule.workflow.compensation_started` / `compensation_completed` (`outcome: completed` / `partial`) when the definition has compensation steps | Step 14 unit (`unsupported_actions_refuse_honestly` — compensation path) |
| `relay.job.submit` (production) | `molecule.workflow.step_failed` (`errorCode: RELAY_NOT_IMPLEMENTED`) — and NOTHING else: no execution evidence, no `itsm.change.execution_completed` | Step 14 integration (`workflow_relay_refuses_and_delegation_failure_closes_step`) + smoke |
| Delegation refusal (any step) | no workflow event for the refusal itself — the refusal is an **audit** row (`workflow.delegation.refused`, result `denied`); the step fails and the instance emits `step_failed` / `failed` | Step 14 integration + smoke |
| NEVER-list denial (save time or dispatch) | no workflow event — the denial is an **audit** row (rule `workflow.never-list`, result `denied`) | Step 14 unit (`never_list_refused_at_save_time_and_at_dispatch`) + integration |

## Operations that deliberately emit nothing

- **Reads** (`*.list`, `*.get`, `events.list/get`, `events.schema.*`,
  `itsm.outbox.status/list`, `events.dlq.list`, `events.rules.list/get/test`,
  `events.kafka.status`, `health.list`, `itsm.sla.evaluate` when no
  transition occurs, `itsm.change.checkConflicts` except for its
  `conflict_checked_at` write — see the Changes table).
- **`itsm.customField.migrateValues`** — read-only validation pass; no
  state change, no event.
- **Login attempts with no state change** (unknown user, disabled account,
  locked-account attempt, MFA failure) — best-effort `login_failed` only;
  the audit row is authoritative. State-changing login paths emit inside
  the same transaction as the change.
- **`molecule.network.device_backup_completed/failed`** — reserved, never
  emitted (no device execution exists).
- **Outbox housekeeping itself** (`dispatch`/`retry`/`discard`/`replay`)
  emits no outbox event; the three mutations are permission-gated
  (`events:manage`) and written to the **audit trail** with the reason.
