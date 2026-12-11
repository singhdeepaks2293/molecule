//! ITSM Step 5 — universal event envelope, schema registry, dispatcher
//! / DLQ / replay, ECA rules engine, Kafka config (Track A).
//!
//! One shared emission path for every module (the Kafka mandate,
//! S-10/S-11 decision update 2026-12-01): every domain operation
//! writes a versioned event to the SQLite outbox in the same
//! transaction as the state change. The emitter itself lives in
//! `crate::itsm::enqueue_event_for` / `enqueue_event_for_actor`;
//! this module owns the fail-closed checks around it (registry,
//! allow-list, secret scan, size cap), the read side (`events.*`,
//! `itsm.outbox.*`), the dispatcher with per-consumer delivery
//! tracking and dead-letter, the in-engine ECA rules engine, and the
//! Kafka configuration surface (trait lives in `crate::kafka`).
//!
//! Rules enforced here (all engine-side, never UI-only):
//!
//! * Unknown/future schema versions are refused/quarantined, never
//!   silently accepted: emission requires a v1 row in `event_schemas`.
//! * Payload allow-list per event type (declared fields only, per
//!   family base set + per-type additions); any secret-named key
//!   (`token`/`password`/`secret`/`seed`, or a bare/`*_key` key) is
//!   refused at emission time — never stripped silently. Payloads
//!   carry ids/states/codes only: no free text, no secrets, no
//!   Layer-3 snapshots, attachments by reference only. 256 KiB cap.
//! * Delivery is at-least-once, per-aggregate order preserved by the
//!   single-threaded sweep (creation order; `aggregate_sequence` is
//!   assigned in the domain transaction). Bounded retry: exponential
//!   backoff with jitter, 60 s cap, max 10 attempts, then
//!   `dead_letter`. Terminal errors dead-letter immediately.
//! * Replay re-emits the *same* `event_id`s (idempotent consumers
//!   dedupe naturally); it never mints new IDs for old facts.
//! * ECA rules evaluate on dispatch (consumer `eca`), never inline in
//!   the domain transaction. Service identity for rule actions is
//!   `system:eca`. Loop guard: max chain depth 5, and a rule never
//!   fires on an event whose causation chain already contains a run
//!   of the same rule. Kafka is NEVER the workflow engine.
//! * No broker is ever contacted: the only producer is
//!   `NoopProducer`; a configured broker honestly reports
//!   `configured-no-client`, never `connected`.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::{
    engine::{now_str, Engine, SessionCtx},
    error::ApiError,
    itsm::{p_opt_i64, p_opt_str, p_str},
    kafka::{KafkaProducer, NoopProducer},
};

/// Step 5 permissions (minimal additive set; see the permission
/// matrix — Track B owns it). Admin holds all; Operator, Read-Only
/// and Approver hold `events:read` only.
pub const PERM_EVENTS_READ: &str = "events:read";
pub const PERM_EVENTS_MANAGE: &str = "events:manage";

/// Soft cap on a single event payload (architecture doc §4).
pub const MAX_PAYLOAD_BYTES: usize = 256 * 1024;
/// Max delivery attempts before dead-letter (architecture doc §5.6).
pub const MAX_DELIVERY_ATTEMPTS: i64 = 10;
/// Backoff cap in seconds (architecture doc §5.6).
pub const BACKOFF_CAP_SECS: i64 = 60;
/// Max ECA causation-chain depth (architecture doc §7.3).
pub const MAX_CHAIN_DEPTH: usize = 5;
/// Max events per replay batch (architecture doc §5.6).
pub const MAX_REPLAY_BATCH: i64 = 100;

/// Consumers in this phase. `kafka` is created only when a Kafka
/// broker is configured — otherwise no kafka deliveries exist.
/// `search-indexer` (Step 6) and `intel` (Step 9) are always
/// registered: the FTS5 indexer and the intelligence foundation
/// consume the event stream like any other local consumer.
/// `workflow` (Step 14) is always registered: workflows trigger
/// from the outbox via this local consumer; per-aggregate ordering
/// comes from the single-threaded sweep, and a gap pauses delivery
/// per the consumer contract. Kafka mirrors the same events outward
/// and is NEVER on a workflow's critical path.
pub const CONSUMER_ECA: &str = "eca";
pub const CONSUMER_LOCAL_SWEEP: &str = "local-sweep";
pub const CONSUMER_KAFKA: &str = "kafka";
pub const CONSUMER_WORKFLOW: &str = crate::workflow::CONSUMER_WORKFLOW;
pub const CONSUMER_SEARCH_INDEXER: &str = crate::search::CONSUMER_SEARCH_INDEXER;
pub const CONSUMER_INTEL: &str = crate::itsm_step9::CONSUMER_INTEL;

/// Service identity for ECA rule actions (the full identity /
/// authorization model is Track B's design note; this string plus
/// the minimal permissions it needs are Step 5's scope).
pub const ECA_ACTOR_ID: &str = "system:eca";

// ---------------------------------------------------------------------------
// Outbox row + envelope (architecture doc §4)
// ---------------------------------------------------------------------------

pub(crate) struct OutboxRow {
    pub event_id: String,
    pub event_type: String,
    pub event_version: i64,
    pub occurred_at: String,
    pub producer: String,
    pub source: String,
    pub workspace: String,
    pub schema_id: String,
    pub entity_type: String,
    pub entity_id: String,
    pub aggregate_id: String,
    pub actor_json: String,
    pub correlation_id: Option<String>,
    pub causation_id: Option<String>,
    pub aggregate_sequence: i64,
    pub payload_json: String,
    pub status: String,
    pub attempts: i64,
    pub dispatched_at: Option<String>,
    pub last_error: Option<String>,
    /// Kafka-expansion envelope fields (migration v17, all nullable).
    /// `None` for rows written before v17 and for emitters that do
    /// not set them; no backfill, no NOT NULL.
    pub trace_id: Option<String>,
    pub idempotency_key: Option<String>,
    pub data_classification: Option<String>,
}

pub(crate) const OUTBOX_COLS: &str = "event_id, event_type, event_version, occurred_at, producer, source, workspace, schema_id, entity_type, entity_id, aggregate_id, actor_json, correlation_id, causation_id, aggregate_sequence, payload_json, status, attempts, dispatched_at, last_error, trace_id, idempotency_key, data_classification";

pub(crate) fn outbox_row_from(r: &rusqlite::Row) -> rusqlite::Result<OutboxRow> {
    Ok(OutboxRow {
        event_id: r.get(0)?,
        event_type: r.get(1)?,
        event_version: r.get(2)?,
        occurred_at: r.get(3)?,
        producer: r.get(4)?,
        source: r.get(5)?,
        workspace: r.get(6)?,
        schema_id: r.get(7)?,
        entity_type: r.get(8)?,
        entity_id: r.get(9)?,
        aggregate_id: r.get(10)?,
        actor_json: r.get(11)?,
        correlation_id: r.get(12)?,
        causation_id: r.get(13)?,
        aggregate_sequence: r.get(14)?,
        payload_json: r.get(15)?,
        status: r.get(16)?,
        attempts: r.get(17)?,
        dispatched_at: r.get(18)?,
        last_error: r.get(19)?,
        trace_id: r.get(20)?,
        idempotency_key: r.get(21)?,
        data_classification: r.get(22)?,
    })
}

/// Rebuild the full versioned envelope for an outbox row.
pub(crate) fn outbox_envelope(row: &OutboxRow, instance_id: &str) -> Value {
    let actor: Value = serde_json::from_str(&row.actor_json).unwrap_or(json!({}));
    let payload: Value = serde_json::from_str(&row.payload_json).unwrap_or(json!({}));
    json!({
        "event_id": row.event_id,
        "event_type": row.event_type,
        "event_version": row.event_version,
        "occurred_at": row.occurred_at,
        "producer": row.producer,
        "source": row.source,
        "workspace": row.workspace,
        "entity": {"type": row.entity_type, "id": row.entity_id, "aggregate_id": row.aggregate_id},
        "actor": actor,
        "correlation_id": row.correlation_id,
        "causation_id": row.causation_id,
        "aggregate_sequence": row.aggregate_sequence,
        "payload": payload,
        // Kafka-expansion envelope fields (v17, nullable): null for
        // old rows and for emitters that do not set them.
        "trace_id": row.trace_id,
        "idempotency_key": row.idempotency_key,
        "data_classification": row.data_classification,
        "metadata": {
            "schema_id": row.schema_id,
            "instance_id": instance_id,
            "api_version": crate::engine::API_VERSION,
        },
        "status": row.status,
        "attempts": row.attempts,
        "dispatched_at": row.dispatched_at,
        "last_error": row.last_error,
    })
}

pub(crate) fn load_outbox_row(conn: &Connection, event_id: &str) -> Result<OutboxRow, ApiError> {
    let row = conn
        .query_row(
            &format!("SELECT {OUTBOX_COLS} FROM itsm_outbox WHERE event_id = ?1"),
            params![event_id],
            outbox_row_from,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::unknown(format!("Event not found: {event_id}")))?;
    Ok(row)
}

// ---------------------------------------------------------------------------
// Payload validation: registry (DB) + allow-list + secret scan + cap
// ---------------------------------------------------------------------------

/// Declared payload fields, per event-type family (base set) plus
/// per-type additions. Only these fields may be emitted for an event
/// of the family; anything else is refused at emission time. The
/// lists are the union of the catalogue payload tables (§§3–10) and
/// the fields the engine actually emits today — a field the engine
/// emits is therefore always declared, and a field nobody declares
/// can never slip into an event by accident. Free-text keys (`body`,
/// `description`, `notes`, …) are deliberately absent from every
/// list: payloads carry ids, states, codes, and reasons only
/// (titles are the single documented exception — Step 2 contract).
fn allowed_fields(event_type: &str) -> &'static [&'static str] {
    // Family base sets. Fields common to every event live in
    // COMMON_KEYS (checked by validate_payload alongside the family
    // list); these slices hold the family-specific declarations.
    const INCIDENT: &[&str] = &[
        "title",
        "category",
        "subcategory",
        "impact",
        "urgency",
        "priority",
        "reporterId",
        "reportedForId",
        "assigneeId",
        "assignmentGroup",
        "fromAssigneeId",
        "assignedBy",
        "fromPriority",
        "toPriority",
        "escalatedBy",
        "declaredBy",
        "managerId",
        "clearedBy",
        "commentId",
        "authorId",
        "visibility",
        "kind",
        "linkType",
        "fromIncidentId",
        "toIncidentId",
        "targetIncidentId",
        "targetIncidentNumber",
        "fromIncidentNumber",
        "toIncidentNumber",
        "incidentId",
        "incidentNumber",
        "added",
        "removed",
        "watchers",
        "links",
        "attachments",
        "fileName",
        "sizeBytes",
        "contentHash",
        "externalRef",
        "uploadedBy",
        "uploadedAt",
        "duplicateOfId",
        "changeId",
        "resolutionCode",
        "pendingReason",
        "slaPolicyId",
        "configurationItemId",
        "assignmentGroup",
    ];
    const CHANGE: &[&str] = &[
        "title",
        "changeType",
        "type",
        "origin",
        "templateId",
        "templateVersion",
        "deviationFromTemplate",
        "linkedIncidentIds",
        "linkedProblemIds",
        "linkedRequestIds",
        "preApprovedBy",
        "approvalPolicyId",
        "riskLevel",
        "riskAssessment",
        "impactAssessment",
        "implementationPlan",
        "verificationPlan",
        "backoutPlan",
        "configurationItemIds",
        "scheduledStart",
        "scheduledEnd",
        "windowTimezone",
        "requesterId",
        "approvalId",
        "approvers",
        "assessedBy",
        "decidedBy",
        "revokedBy",
        "expiredAt",
        "conflicts",
        "conflictsOverridden",
        "cancelledBy",
        "reasonCode",
        "closedBy",
        "closureCode",
        "revalidationRequired",
        "approvalStep",
        "checks",
        "name",
        "passed",
        "failedChecks",
        "verifiedBy",
        "executedBy",
        "failureKind",
        "executor",
        "retrospective",
        "policyViolation",
        "kind",
        "runAt",
        "runBy",
        "notSupported",
        "diff",
        "backupRef",
        "completedBy",
        "startedBy",
        "targetId",
        "targetType",
        "linkId",
        "executionId",
        "precheckId",
        "verificationId",
        "rollbackReason",
        "summary",
        "stepPosition",
        "stepTitle",
        "outcome",
    ];
    const PROBLEM_REQUEST: &[&str] = &[
        "title",
        "lifecycleState",
        "linkedIncidentIds",
        "assigneeId",
        "causeCategory",
        "knownErrorId",
        "workaround",
        "catalogItemId",
        "catalogItemVersion",
        "requesterId",
        "requestedForId",
        "approvalId",
        "taskIds",
        "evidence",
        "fulfilmentEvidence",
        "fulfilledBy",
        "fulfilmentNote",
        "taskId",
        "taskTitle",
        "taskState",
        "dependsOn",
        "skippedReason",
        "commentId",
        "authorId",
        "visibility",
        "fileName",
        "sizeBytes",
        "contentHash",
        "externalRef",
        "uploadedBy",
        "attachmentId",
        "actionItemId",
        "actionItemTitle",
        "actionItemState",
        "evidenceKind",
        "evidenceRef",
        "linkedChangeId",
        "linkedProblemId",
        "linkedIncidentId",
        "linkedRequestId",
        "rootCause",
        "analysis",
        "identifiedBy",
        "resolution",
        "resolvedBy",
        "verifiedBy",
        "fromState",
        "toState",
    ];
    const CMDB_CATALOG: &[&str] = &[
        "ciClass",
        "ciId",
        "fromCiId",
        "toCiId",
        "type",
        "attributes",
        "matchRule",
        "agreements",
        "conflicts",
        "conflictsCreated",
        "discoverySource",
        "incoming",
        "incomingSource",
        "local",
        "outcome",
        "serialNumber",
        "assetTag",
        "site",
        "ci",
        "chosenSource",
        "chosenValue",
        "conflictId",
        "resolution",
        "attribute",
        "itemId",
        "dependsOn",
        "name",
        "field",
        "localValue",
        "externalValue",
        "ownership",
        "fromStatus",
        "toStatus",
        "retiredBy",
        "retiredAt",
        "discoverySource",
        "confidence",
        "ownerId",
        "supersededBy",
        "ownerGroup",
        "criticality",
        "className",
        "parentClass",
        "version",
        // Step 16 Relay device records (itsm.cmdb.endpoint_* /
        // device_platform_facts_updated / device_credential_*):
        // endpoint + credential references and platform facts are
        // CMDB data; ids/states/codes only, never secret values.
        "endpointId",
        "credentialId",
        "platform",
        "source",
        "kind",
        "privilege",
    ];
    const SLA_APPROVAL_KNOWLEDGE: &[&str] = &[
        "policyId",
        "target",
        "dueAt",
        "elapsedMinutes",
        "targetMinutes",
        "warnedAt",
        "breachedAt",
        "calendarId",
        "calendarTimezone",
        "evaluatedAt",
        "note",
        "slaPolicyId",
        "policyName",
        "targets",
        "approvalId",
        "approvers",
        "cabRequired",
        "quorumMet",
        "expiredAt",
        "revokedBy",
        "publishedBy",
        "authorId",
        "linkedRecordIds",
        "reviewerId",
        "category",
        "reviewDueAt",
        "feedbackId",
        "helpful",
        "assignmentGroup",
        "managerId",
        "warningPercent",
        "warningThresholdPercent",
        "riskThresholdPercent",
        "pausedMinutes",
        "pauseStartedAt",
        "slaPaused",
        "resumeAt",
        "entityId",
        "entityType",
    ];
    const SECURITY_NETWORK: &[&str] = &[
        "username",
        "roles",
        "displayName",
        "service",
        "name",
        "address",
        "enabled",
        "clientId",
        "secretId",
        "secretName",
        "rotatedAt",
        "kind",
        "reference",
        "groupId",
        "members",
        "reasonCode",
        "sessionId",
        "actorId",
        "policyKind",
        "policyId",
        "policyName",
        "mfaMethod",
        "lockoutMinutes",
        "failedAttempts",
        "threshold",
        "permissions",
        // Vault Phase 1: metadata-only consumer/outcome fields.
        "consumerType",
        "consumerId",
        "outcome",
    ];
    const NOTIFICATION: &[&str] = &[
        "recipientType",
        "recipientId",
        "subjectRef",
        "triggerEventType",
        "triggerEventId",
        "channel",
    ];
    const CUSTOMFIELD: &[&str] = &[
        "definitionId",
        "fieldKey",
        "label",
        "fieldType",
        "recordType",
        "definitionVersion",
        "checked",
        "valid",
        "invalidCount",
        "required",
        "options",
        "minValue",
        "maxValue",
        "deprecatedBy",
    ];
    // Step 14 workflow events (molecule.workflow.*): ids, states,
    // codes, counts, hashes only — never configs, command text,
    // device output, credentials, or free text.
    const WORKFLOW: &[&str] = &[
        "definitionId",
        "definitionVersion",
        "instanceId",
        "stepKey",
        "actionType",
        "attempt",
        "maxAttempts",
        "errorCode",
        "triggerEventId",
        "triggerEventType",
        // Automation Studio Phase 2 W8 (issue #26): the recovery
        // pass kind (Gate 1 doc D §7) — "startup" | "maintenance" |
        // "on_demand" — on the per-instance recovery events
        // (`molecule.workflow.resumed_after_restart` for startup
        // passes, `molecule.workflow.recovered` for maintenance /
        // on-demand passes). A closed 3-value enum, never free text.
        "trigger",
        "signalName",
        "timerId",
        "purpose",
        "expiredLeases",
        "uncertainStepCount",
        // Automation Studio Phase 2 W4 (issue #26): restart
        // recovery's exec-node quarantine — `uncertain` vs
        // `state-check` node paths and counts on the per-instance
        // recovery event (`resumed_after_restart` for startup
        // passes, `recovered` for maintenance / on-demand passes —
        // W8), and the limbo marker + run id on the
        // recovery-completed `molecule.workflow.failed`.
        "uncertainNodes",
        "uncertainNodeCount",
        "stateCheckNodes",
        "stateCheckNodeCount",
        "limboCompleted",
        "recoveryRunId",
        // Automation Studio Phase 2 W5 (issue #26): failed-first
        // ordering — the compensation phase (+ the
        // DEFINITION_UNAVAILABLE marker when the definition could
        // not be loaded/parsed) on `molecule.workflow.failed`.
        "compensationPhase",
        "compensationError",
        "stepCount",
        "failedSteps",
        "outcome",
        // Automation Studio Phase 2 W7 (issue #26): the
        // reconciliation verdict on
        // `molecule.workflow.node.reconciled` — the node path, the
        // verdict (one of Gate 2 §3.4's six), and whether the
        // evidence came from the adapter or an operator (NB-2).
        "nodePath",
        "verdict",
        "evidenceSource",
        "authorizedBy",
        "executorId",
        "changeId",
        "aggregateId",
        "aggregateType",
    ];
    // Step 16: Relay (local/lab-only) lifecycle events. Ids, states,
    // codes, counts, hashes and booleans only — never secrets,
    // configs, command text, device output, or free text. Every key
    // below is one the engine actually emits (relay.rs emit sites);
    // a key nobody emits cannot slip into an event by accident.
    // NOTE: no `secretRef` / `password` / `*key` key may ever be
    // added here — the secret scan refuses those at emission time.
    const RELAY: &[&str] = &[
        "jobId",
        "capability",
        "ciId",
        "groupId",
        "relayNodeId",
        "relayId",
        "endpointId",
        "credentialId",
        // Step 17 release (v20): rotation lineage — ids only,
        // never secret material. The rotation event names both
        // sides; every other relay event keeps using credentialId.
        "oldCredentialId",
        "newCredentialId",
        "platform",
        "source",
        "phase",
        "failureKind",
        "failureCode",
        "restarts",
        "rolloutStage",
        "labOnly",
        "fingerprint",
        "algorithm",
        "host",
        "sha256",
        "evidenceId",
        "kind",
        "sizeBytes",
        "redacted",
        "privilege",
        "confidence",
        "supported",
    ];
    // Step 17: Checks (pre/post check packs, check runs, TextFSM
    // templates). Ids, names, versions, verdicts, codes and counts
    // only — never secrets, configs, command text, template bodies
    // or device output. NOTE: the field is `templateCommand`, never
    // `command` — `command` is forbidden in catalogue payload
    // allow-lists (kafka.rs catalogue_field_forbidden).
    const CHECKS: &[&str] = &[
        "packId",
        "packVersion",
        "phase",
        "changeId",
        "verdict",
        "checkName",
        "name",
        "platform",
        "templateCommand",
        "scope",
        "scopeId",
        "baseBuiltinVersion",
        "newBuiltinVersion",
        "failureCode",
        "error",
        "testRunId",
        "evidenceIds",
    ];
    const QAPP: &[&str] = &[
        "sourceSha256",
        "inputSha256",
        "runId",
        "errorCode",
        "origin",
    ];
    // Per-type additions are folded into the family list; the match
    // below is the per-type declaration point (a new event type adds
    // an arm here, never a silent fallback).
    match event_type {
        _ if event_type.starts_with("itsm.incident.") => INCIDENT,
        _ if event_type.starts_with("itsm.change.") => CHANGE,
        _ if event_type.starts_with("itsm.problem.")
            || event_type.starts_with("itsm.request.")
            || event_type.starts_with("itsm.task.") =>
        {
            PROBLEM_REQUEST
        }
        _ if event_type.starts_with("itsm.cmdb.") || event_type.starts_with("itsm.catalog.") => {
            CMDB_CATALOG
        }
        _ if event_type.starts_with("itsm.sla.")
            || event_type.starts_with("itsm.approval.")
            || event_type.starts_with("itsm.knowledge.") =>
        {
            SLA_APPROVAL_KNOWLEDGE
        }
        _ if event_type.starts_with("molecule.security.")
            || event_type.starts_with("molecule.network.") =>
        {
            SECURITY_NETWORK
        }
        _ if event_type.starts_with("itsm.notification.") => NOTIFICATION,
        _ if event_type.starts_with("itsm.customfield.") => CUSTOMFIELD,
        // Step 14: workflow lifecycle events (ids/states/codes only).
        _ if event_type.starts_with("molecule.workflow.") => WORKFLOW,
        // Step 16: Relay lifecycle events (ids/states/codes/hashes only).
        _ if event_type.starts_with("molecule.relay.") => RELAY,
        // Step 17: Checks events (ids/names/versions/verdicts/codes only).
        _ if event_type.starts_with("molecule.checks.")
            || event_type.starts_with("molecule.textfsm.") =>
        {
            CHECKS
        }
        // Step 7: integration/sync events carry ids, states, codes and
        // counts only — never secrets, never free-text bodies, never
        // Layer-3 snapshots, attachments by reference only (S-05).
        // Qapp (#31): ids, versions, hashes, status, codes only —
        // never source, input, or output bodies.
        _ if event_type.starts_with("molecule.qapp.") => QAPP,
        _ if event_type.starts_with("molecule.assurance.") => QAPP,
        // Git #78: ids/slug/refs/shas/actor only, never contents.
        _ if event_type.starts_with("git.") => GIT,
        // SoT #83 T1: ids/kind/field/source/hash only, never values.
        _ if event_type.starts_with("sot.") => SOT,
        // Spine #83 T2: ids/state/driver/hash only, never payloads.
        _ if event_type.starts_with("spine.") => SPINE,
        // Adapters #83 T3: ids/type/slug/state/field only.
        _ if event_type.starts_with("adapter.") => ADAPTER,
        // Config #83 T4: state/hash only, never vars or content.
        _ if event_type.starts_with("config.") => CONFIG,
        // Config-push #83 T5: state/platform/mode/hash only.
        _ if event_type.starts_with("push.") => CONFIG,
        _ if event_type.starts_with("itsm.integration.")
            || event_type.starts_with("itsm.sync.")
            || event_type.starts_with("itsm.webhook.") =>
        {
            INTEGRATION
        }
        _ => &[],
    }
}

/// Step 7 integration/sync event fields (catalogue §9 + the three Step 7
/// additions: `itsm.integration.connection_tested`,
/// `itsm.integration.mapping_changed`,
/// `itsm.integration.review_required`). `errorCode`/`errorMessage` are
/// the typed adapter error code and a user-safe message (never a
/// credential, never a URL carrying one).
const GIT: &[&str] = &[
    "repoId", "slug", "operationId", "ref", "oldSha", "newSha",
    "consumerKind", "consumerId", "pinnedCommit", "pattern",
    "quarantined", "result", "state",
    // S4 (#78): diverged head, restore journals, purge size.
    "headSha", "backupJournalId", "restoreJournalId", "sizeBytes",
];

const SOT: &[&str] = &[
    "entityKind", "field", "source", "sourceSystem", "tagId", "hash",
];

const SPINE: &[&str] = &[
    "state", "driver", "manifestHash", "runId",
];

const ADAPTER: &[&str] = &[
    "adapterType", "slug", "state", "field",
];

const CONFIG: &[&str] = &[
    "state", "manifestHash",
];

const INTEGRATION: &[&str] = &[
    "instanceId",
    "adapterKey",
    "vendor",
    "product",
    "deployment",
    "apiVersion",
    "syncRunId",
    "importRunId",
    "mappingId",
    "mappingVersion",
    "definitionId",
    "definitionVersion",
    "correlationId",
    "recordId",
    "externalId",
    "direction",
    "scope",
    "capability",
    "capabilities",
    "fromHealth",
    "toHealth",
    "fromState",
    "toState",
    "outcome",
    "reachable",
    "authOk",
    "versionOk",
    "checks",
    "reachable",
    "authOk",
    "versionOk",
    "versionReported",
    "latencyMs",
    "durationMs",
    "created",
    "updated",
    "skipped",
    "failed",
    "conflicts",
    "needsReview",
    "blocked",
    "rejected",
    "counts",
    "field",
    "ownership",
    "proposedResolution",
    "resolution",
    "errorCode",
    "errorMessage",
    "retryable",
    "retryAfterSeconds",
    "kind",
    "reviewId",
    "quarantinedFields",
    "imported",
    "mirrored",
];

/// True when a payload key names secret material. Matched on the key
/// only (values are never inspected for content — a value that *is* a
/// secret under an innocent key is the caller's bug, and the
/// allow-list is the backstop). `key` matches only as a bare key or a
/// `*_key` suffix, so innocent words containing "key" are not refused.
/// Shared with `secret_scan` (Automation Studio Phase 1) so the
/// workflow definition scan and the outbox scan use one key rule.
pub(crate) fn is_secret_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.contains("password")
        || k.contains("secret")
        || k.contains("token")
        || k.contains("seed")
        || k.contains("apikey")
        || k == "key"
        || k.ends_with("_key")
        || k.ends_with("key_id")
}

fn scan_for_secrets(value: &Value) -> Result<(), ApiError> {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if is_secret_key(k) {
                    return Err(ApiError::validation(format!(
                        "Refused to emit event payload containing secret-named key '{k}' (fail-closed; never stripped silently)"
                    )));
                }
                scan_for_secrets(v)?;
            }
            Ok(())
        }
        Value::Array(items) => {
            for v in items {
                scan_for_secrets(v)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Validate one payload against its event type's allow-list, the
/// secret scan, and the size cap. Called by the emitter before the
/// insert, inside the domain transaction — a refusal rolls the whole
/// transaction back.
pub fn validate_payload(event_type: &str, payload: &Value) -> Result<(), ApiError> {
    let obj = payload
        .as_object()
        .ok_or_else(|| ApiError::validation("Event payload must be a JSON object"))?;
    let allowed = allowed_fields(event_type);
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) && !COMMON_KEYS.contains(&key.as_str()) {
            return Err(ApiError::validation(format!(
                "Refused to emit event '{event_type}': payload field '{key}' is not declared for this event type"
            )));
        }
    }
    scan_for_secrets(payload)?;
    // Gate 4 G4-OD-4: values-inclusive scan of the payload before
    // enqueue. The keys-only scan above cannot see a secret carried
    // as a VALUE under an innocent key — and an event payload reaches
    // the outbox, Kafka, and every subscriber, the widest blast
    // radius of any boundary. A detected value refuses the enqueue
    // (the emitting transaction rolls back). The error names the
    // field path only, never the value.
    crate::secret_scan::scan_json(payload, "payload")?;
    let bytes = payload.to_string().len();
    if bytes > MAX_PAYLOAD_BYTES {
        return Err(ApiError::validation(format!(
            "Refused to emit event '{event_type}': payload is {bytes} bytes, over the {MAX_PAYLOAD_BYTES} byte cap (attachments travel by reference only)"
        )));
    }
    Ok(())
}

/// Fields allowed on every event type, in addition to the family list.
const COMMON_KEYS: &[&str] = &[
    "id",
    "number",
    "version",
    "reason",
    "updatedBy",
    "recordId",
    "recordType",
    "entityId",
    "entityType",
    "changes",
    "changedFields",
    "from",
    "to",
    "at",
    "state",
    "fromState",
    "toState",
    "fromLifecycle",
    "toLifecycle",
    "fromLifecycleState",
    "toLifecycleState",
    "deleted",
    "deletedBy",
    "createdBy",
    "createdAt",
    "updatedAt",
    "action",
    "operation",
    "status",
    "result",
    "resolvedBy",
    "closedBy",
    "cancelledBy",
    "reopenedBy",
    "requestedBy",
    "changeId",
    "changeNumber",
    "reopenCount",
    "resolutionCode",
    "decidedBy",
    "fieldKey",
    "definitionId",
    "definitionVersion",
];

// ---------------------------------------------------------------------------
// Actor helpers (AAA emission without a session; ECA service identity)
// ---------------------------------------------------------------------------

/// Actor JSON for an attempted username (login success/failure/
/// lockout happen before any session exists).
pub fn actor_for_username(username: &str) -> Value {
    json!({"type": "user", "id": username, "roles": []})
}

/// Actor JSON for the ECA service identity.
pub fn eca_actor_json() -> Value {
    json!({"type": "service", "id": ECA_ACTOR_ID, "roles": ["eca"]})
}

/// A `SessionCtx` for the ECA service identity, for internal calls
/// that take a context (SLA evaluation from a rule action). It carries
/// no user session and no user permissions beyond what the action
/// itself needs; the engine functions it calls do not re-check
/// permissions (the public IPC wrapper does that for human callers).
pub fn eca_session_ctx() -> SessionCtx {
    SessionCtx {
        id: ECA_ACTOR_ID.to_string(),
        username: ECA_ACTOR_ID.to_string(),
        roles: vec!["eca".to_string()],
        permissions: vec![crate::itsm::PERM_SLA_READ.to_string()],
        mfa_verified: true,
    }
}

/// Emit one AAA/security/network event from a handler that holds a
/// session context. The caller must already be inside the domain
/// transaction (`in_tx`) so the state change and the event commit or
/// roll back together.
pub fn emit_aaa(
    engine: &Engine,
    event_type: &str,
    entity_type: &str,
    entity_id: &str,
    actor: &SessionCtx,
    payload: Value,
) -> Result<String, ApiError> {
    crate::itsm::enqueue_event_for(
        &engine.conn,
        &engine.instance_id,
        entity_type,
        event_type,
        entity_id,
        entity_id,
        actor,
        None,
        None,
        payload,
    )
}

/// Emit one AAA/security/network event with an explicit actor JSON
/// (no session — login attempts, lockout). Same-transaction rule as
/// [`emit_aaa`]: call inside `in_tx`.
pub fn emit_aaa_actor(
    engine: &Engine,
    event_type: &str,
    entity_type: &str,
    entity_id: &str,
    actor_json: Value,
    payload: Value,
) -> Result<String, ApiError> {
    crate::itsm::enqueue_event_for_actor(
        &engine.conn,
        &engine.instance_id,
        entity_type,
        event_type,
        entity_id,
        entity_id,
        actor_json,
        None,
        None,
        payload,
    )
}

// ---------------------------------------------------------------------------
// Event reads: events.list / events.get / events.schema.*
// ---------------------------------------------------------------------------

/// `events.list` — the full event stream, filtered. Read permission
/// only; events are the audit-adjacent record of what happened.
pub fn list_events(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "events.list", Some(PERM_EVENTS_READ))?;
    // The WHERE clause is built once so the total count uses exactly
    // the same filters as the page (verification fix, 2026-12-01).
    let mut where_sql = " WHERE 1=1".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(m) = p_opt_str(params, "module") {
        // Module filter: documented module names map to event-type
        // prefixes. ITSM events are `itsm.*`; AAA/security/network
        // events are `molecule.security.*` / `molecule.network.*`
        // (there is no `aaa.*` or `secrets.*` namespace in the
        // registry). Unknown values keep the historical prefix-match
        // behaviour so arbitrary prefixes still work.
        let patterns: Vec<String> = match m {
            "itsm" => vec!["itsm.%".to_string()],
            "molecule" => vec!["molecule.%".to_string()],
            "security" => vec!["molecule.security.%".to_string()],
            "network" => vec!["molecule.network.%".to_string()],
            "aaa" => vec![
                "molecule.security.%".to_string(),
                "molecule.network.%".to_string(),
            ],
            "secrets" => vec!["molecule.security.secret_%".to_string()],
            other => vec![format!("{other}%")],
        };
        let ors: Vec<String> = patterns
            .iter()
            .map(|_| "event_type LIKE ?".to_string())
            .collect();
        where_sql.push_str(&format!(" AND ({})", ors.join(" OR ")));
        args.extend(patterns);
    }
    if let Some(t) = p_opt_str(params, "eventType") {
        where_sql.push_str(" AND event_type = ?");
        args.push(t.to_string());
    }
    if let Some(a) = p_opt_str(params, "aggregateId") {
        where_sql.push_str(" AND aggregate_id = ?");
        args.push(a.to_string());
    }
    if let Some(a) = p_opt_str(params, "actorId") {
        where_sql.push_str(" AND actor_json LIKE ?");
        args.push(format!("%\"id\":\"{a}\"%"));
    }
    if let Some(f) = p_opt_str(params, "from") {
        where_sql.push_str(" AND occurred_at >= ?");
        args.push(f.to_string());
    }
    if let Some(t) = p_opt_str(params, "to") {
        where_sql.push_str(" AND occurred_at <= ?");
        args.push(t.to_string());
    }
    let limit = p_opt_i64(params, "limit").unwrap_or(50).clamp(1, 200);
    let offset = p_opt_i64(params, "offset").unwrap_or(0).max(0);
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let total: i64 = {
        let count_sql = format!("SELECT COUNT(*) FROM itsm_outbox{where_sql}");
        let mut stmt = engine.conn.prepare(&count_sql).map_err(ApiError::from)?;
        stmt.query_row(&arg_refs[..], |r| r.get(0))
            .map_err(ApiError::from)?
    };
    let sql = format!(
        "SELECT {OUTBOX_COLS} FROM itsm_outbox{where_sql} ORDER BY created_at DESC, aggregate_sequence DESC LIMIT {limit} OFFSET {offset}"
    );
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(&arg_refs[..], outbox_row_from)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(outbox_envelope(
            &r.map_err(ApiError::from)?,
            &engine.instance_id,
        ));
    }
    Ok(json!({"events": out, "total": total, "limit": limit, "offset": offset}))
}

/// `events.get` — one event by event_id.
pub fn get_event(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "events.get", Some(PERM_EVENTS_READ))?;
    let id = p_str(params, "eventId")?;
    let row = load_outbox_row(&engine.conn, id)?;
    Ok(outbox_envelope(&row, &engine.instance_id))
}

/// `events.schema.list` — the registry, optionally filtered by
/// event_type prefix.
pub fn list_schemas(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "events.schema.list", Some(PERM_EVENTS_READ))?;
    let mut sql =
        "SELECT event_type, version, schema_id, compatibility, created_at, superseded_by FROM event_schemas WHERE 1=1"
            .to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(t) = p_opt_str(params, "eventType") {
        sql.push_str(" AND event_type = ?");
        args.push(t.to_string());
    }
    if let Some(p) = p_opt_str(params, "prefix") {
        sql.push_str(" AND event_type LIKE ?");
        args.push(format!("{p}%"));
    }
    sql.push_str(" ORDER BY event_type ASC, version ASC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&arg_refs[..], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        let (event_type, version, schema_id, compatibility, created_at, superseded_by) =
            r.map_err(ApiError::from)?;
        out.push(json!({
            "eventType": event_type, "version": version, "schemaId": schema_id,
            "compatibility": compatibility, "createdAt": created_at, "supersededBy": superseded_by,
        }));
    }
    Ok(Value::Array(out))
}

/// `events.schema.get` — one schema by event type (+ optional
/// version, default 1). An unregistered type/version is a
/// `NOT_FOUND`-style validation refusal, never a synthesized schema.
/// Declared payload fields for an event type: the family slice plus
/// the cross-family COMMON_KEYS, i.e. exactly the set
/// `validate_payload` accepts. Returning only the family slice would
/// under-declare the schema (e.g. `number` is a COMMON_KEY, so
/// `itsm.incident.created` accepts it but the family slice omits it).
fn declared_fields(event_type: &str) -> Vec<String> {
    let mut out: Vec<String> = allowed_fields(event_type)
        .iter()
        .chain(COMMON_KEYS.iter())
        .map(|s| s.to_string())
        .collect();
    out.sort();
    out.dedup();
    out
}

pub fn get_schema(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "events.schema.get", Some(PERM_EVENTS_READ))?;
    let event_type = p_str(params, "eventType")?.to_string();
    let version = p_opt_i64(params, "version").unwrap_or(1);
    let row = engine
        .conn
        .query_row(
            "SELECT event_type, version, schema_id, compatibility, created_at, superseded_by FROM event_schemas WHERE event_type = ?1 AND version = ?2",
            params![event_type, version],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::validation(format!(
                "No schema registered for event type '{event_type}' version {version} (unknown/future versions are refused, never silently accepted)"
            ))
        })?;
    let (event_type, version, schema_id, compatibility, created_at, superseded_by) = row;
    Ok(json!({
        "eventType": event_type, "version": version, "schemaId": schema_id,
        "compatibility": compatibility, "createdAt": created_at, "supersededBy": superseded_by,
        "fields": declared_fields(&event_type),
    }))
}

// ---------------------------------------------------------------------------
// Outbox: status / list / dispatcher / retry / discard / replay / DLQ
// ---------------------------------------------------------------------------

/// Counts + lag for the outbox, shared by `itsm.outbox.status` and
/// `health.list`. The tuple is (pending, dispatched, failed,
/// dead_letter, oldest-pending (event_id, event_type, occurred_at)).
type OutboxCounts = (i64, i64, i64, i64, Option<(String, String, String)>);

pub fn outbox_stats(conn: &Connection) -> OutboxCounts {
    let count = |status: &str| -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE status = ?1",
            params![status],
            |r| r.get(0),
        )
        .unwrap_or(0)
    };
    let oldest: Option<(String, String, String)> = conn
        .query_row(
            "SELECT event_id, event_type, occurred_at FROM itsm_outbox WHERE status = 'pending' ORDER BY created_at ASC LIMIT 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
        )
        .optional()
        .unwrap_or(None);
    (
        count("pending"),
        count("dispatched"),
        count("failed"),
        count("dead_letter"),
        oldest,
    )
}

pub fn oldest_pending_age_seconds(oldest: &Option<(String, String, String)>) -> Option<i64> {
    oldest.as_ref().and_then(|(_, _, at)| {
        chrono::DateTime::parse_from_rfc3339(at).ok().map(|d| {
            (chrono::Utc::now() - d.with_timezone(&chrono::Utc))
                .num_seconds()
                .max(0)
        })
    })
}

/// `itsm.outbox.status` — counts, per-consumer lag, oldest pending.
/// Extended in Step 5 (was pending/dispatched/failed/dead_letter +
/// oldest pending only).
pub fn outbox_status(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.outbox.status", Some(PERM_EVENTS_READ))?;
    let (pending, dispatched, failed, dead_letter, oldest) = outbox_stats(&engine.conn);
    let total: i64 = engine
        .conn
        .query_row("SELECT COUNT(*) FROM itsm_outbox", [], |r| r.get(0))
        .map_err(ApiError::from)?;
    // Per-consumer lag: pending deliveries per consumer + oldest.
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT consumer, COUNT(*) FROM event_deliveries WHERE status = 'pending' GROUP BY consumer",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map_err(ApiError::from)?;
    let mut lag = Map::new();
    for r in rows {
        let (consumer, n) = r.map_err(ApiError::from)?;
        lag.insert(consumer, json!(n));
    }
    let dlq: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM event_deliveries WHERE status = 'dead_letter'",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(json!({
        "pending": pending,
        "dispatched": dispatched,
        "failed": failed,
        "deadLetter": dead_letter,
        "total": total,
        "oldestPending": oldest.as_ref().map(|(id, t, at)| json!({"eventId": id, "eventType": t, "occurredAt": at})),
        "oldestPendingAgeSeconds": oldest_pending_age_seconds(&oldest),
        "perConsumerPending": lag,
        "deadLetterDeliveries": dlq,
    }))
}

/// `itsm.outbox.list` — envelopes with filters (status, event type,
/// entity, consumer delivery status) + limit/offset.
pub fn outbox_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.outbox.list", Some(PERM_EVENTS_READ))?;
    let status = p_opt_str(params, "status").map(|s| s.to_string());
    if let Some(s) = &status {
        if !matches!(
            s.as_str(),
            "pending" | "dispatched" | "failed" | "dead_letter"
        ) {
            return Err(ApiError::validation(format!("Unknown outbox status: {s}")));
        }
    }
    let limit = p_opt_i64(params, "limit").unwrap_or(50).clamp(1, 200);
    let offset = p_opt_i64(params, "offset").unwrap_or(0).max(0);
    let mut sql = format!("SELECT {OUTBOX_COLS} FROM itsm_outbox WHERE 1=1");
    let mut args: Vec<String> = Vec::new();
    if let Some(s) = &status {
        sql.push_str(" AND status = ?");
        args.push(s.clone());
    }
    if let Some(t) = p_opt_str(params, "eventType") {
        sql.push_str(" AND event_type = ?");
        args.push(t.to_string());
    }
    if let Some(e) = p_opt_str(params, "entityId") {
        sql.push_str(" AND entity_id = ?");
        args.push(e.to_string());
    }
    if let Some(a) = p_opt_str(params, "aggregateId") {
        sql.push_str(" AND aggregate_id = ?");
        args.push(a.to_string());
    }
    sql.push_str(&format!(
        " ORDER BY created_at DESC LIMIT {limit} OFFSET {offset}"
    ));
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&arg_refs[..], outbox_row_from)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(outbox_envelope(
            &r.map_err(ApiError::from)?,
            &engine.instance_id,
        ));
    }
    // Shape preserved from Step 2 (bare array) so existing callers
    // and tests keep working; limit/offset are applied server-side.
    Ok(Value::Array(out))
}

// ---------------------------------------------------------------------------
// Dispatcher + DLQ + replay
// ---------------------------------------------------------------------------

fn kafka_configured(conn: &Connection) -> bool {
    conn.query_row("SELECT COUNT(*) FROM kafka_config", [], |r| {
        r.get::<_, i64>(0)
    })
    .unwrap_or(0)
        > 0
}

fn consumers_for(conn: &Connection) -> Vec<&'static str> {
    let mut out = vec![
        CONSUMER_ECA,
        CONSUMER_LOCAL_SWEEP,
        CONSUMER_WORKFLOW,
        CONSUMER_SEARCH_INDEXER,
        CONSUMER_INTEL,
    ];
    if kafka_configured(conn) {
        out.push(CONSUMER_KAFKA);
    }
    out
}

fn ensure_deliveries(conn: &Connection, event_id: &str) -> Result<(), ApiError> {
    let now = now_str();
    for consumer in consumers_for(conn) {
        conn.execute(
            "INSERT OR IGNORE INTO event_deliveries(event_id, consumer, status, attempts, next_attempt_at, last_error, created_at, updated_at) VALUES (?1, ?2, 'pending', 0, NULL, NULL, ?3, ?3)",
            params![event_id, consumer, now],
        )
        .map_err(ApiError::from)?;
    }
    Ok(())
}

/// Exponential backoff with jitter, 60 s cap (architecture doc §5.3):
/// 1 s, 2 s, 4 s, … capped at 60 s. Jitter is deterministic per
/// (event, attempt) so a sweep is reproducible in tests.
fn backoff_delay_secs(event_id: &str, attempts: i64) -> i64 {
    let base = 1i64 << attempts.saturating_sub(1).min(6);
    let base = base.min(BACKOFF_CAP_SECS);
    let hash: i64 = event_id.bytes().fold(0i64, |a, b| a.wrapping_add(b as i64)) + attempts;
    base + (hash.rem_euclid(3))
}

fn next_attempt_at(event_id: &str, attempts: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(backoff_delay_secs(event_id, attempts)))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

enum DeliveryOutcome {
    Ok,
    Retryable(String),
    Terminal(String),
}

/// One delivery attempt for one consumer. Rule-action failures are
/// recorded in `eca_rule_runs`, not as delivery failures (a failed
/// notification must not re-fire the rule on retry and spam).
fn process_delivery(engine: &Engine, row: &OutboxRow, consumer: &str) -> DeliveryOutcome {
    match consumer {
        CONSUMER_ECA => match run_eca_rules(engine, row) {
            Ok(_) => DeliveryOutcome::Ok,
            Err(e) => DeliveryOutcome::Retryable(e.message),
        },
        CONSUMER_WORKFLOW => match crate::workflow::apply_event(engine, row) {
            Ok(()) => DeliveryOutcome::Ok,
            Err(e) => DeliveryOutcome::Retryable(e.message),
        },
        CONSUMER_LOCAL_SWEEP => DeliveryOutcome::Ok,
        CONSUMER_SEARCH_INDEXER => match crate::search::apply_event(engine, row) {
            Ok(()) => DeliveryOutcome::Ok,
            Err(crate::search::SearchIndexError::Retryable(m)) => DeliveryOutcome::Retryable(m),
            Err(crate::search::SearchIndexError::Terminal(m)) => DeliveryOutcome::Terminal(m),
        },
        CONSUMER_INTEL => match crate::itsm_step9::apply_event(engine, row) {
            Ok(()) => DeliveryOutcome::Ok,
            Err(crate::itsm_step9::IntelConsumerError::Retryable(m)) => {
                DeliveryOutcome::Retryable(m)
            }
            Err(crate::itsm_step9::IntelConsumerError::Terminal(m)) => DeliveryOutcome::Terminal(m),
        },
        CONSUMER_KAFKA => {
            let topic = match crate::kafka::topic_for(&row.event_type) {
                Some(t) => t,
                None => {
                    return DeliveryOutcome::Terminal(format!(
                        "No Kafka topic assigned to event type '{}' (catalogue §11); not retried",
                        row.event_type
                    ))
                }
            };
            let envelope = serde_json::to_string(&outbox_envelope(row, &engine.instance_id))
                .unwrap_or_default();
            match NoopProducer.publish(topic, &row.aggregate_id, &envelope) {
                Ok(()) => DeliveryOutcome::Ok,
                Err(e) => DeliveryOutcome::Retryable(e.to_string()),
            }
        }
        _ => DeliveryOutcome::Terminal(format!("Unknown consumer '{consumer}'")),
    }
}

fn refresh_outbox_status(conn: &Connection, event_id: &str) -> Result<(), ApiError> {
    let (dead, failed, pending): (i64, i64, i64) = (
        conn.query_row(
            "SELECT COUNT(*) FROM event_deliveries WHERE event_id = ?1 AND status = 'dead_letter'",
            params![event_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?,
        conn.query_row(
            "SELECT COUNT(*) FROM event_deliveries WHERE event_id = ?1 AND status = 'failed'",
            params![event_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?,
        conn.query_row(
            "SELECT COUNT(*) FROM event_deliveries WHERE event_id = ?1 AND status = 'pending'",
            params![event_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?,
    );
    let (status, dispatched_at) = if dead > 0 {
        ("dead_letter", None)
    } else if failed > 0 || pending > 0 {
        ("failed", None)
    } else {
        ("dispatched", Some(now_str()))
    };
    // `failed` here covers "still has pending deliveries after a
    // sweep" only when a delivery failed; a never-swept event stays
    // `pending` (refresh is only called after a sweep touches it).
    let status = if status == "failed" && failed == 0 && pending > 0 {
        "pending"
    } else {
        status
    };
    conn.execute(
        "UPDATE itsm_outbox SET status = ?1, dispatched_at = COALESCE(?2, dispatched_at), attempts = attempts + 1 WHERE event_id = ?3",
        params![status, dispatched_at, event_id],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// `itsm.outbox.dispatch` — the real dispatcher (Step 5). Processes
/// pending/failed-due events in creation order (single-threaded sweep
/// preserves per-aggregate sequence order), one delivery attempt per
/// consumer per event. Step 2's "empty consumer set" honesty note is
/// superseded: consumers are now `eca` + `local-sweep` +
/// `workflow` (Step 14) + `search-indexer` (Step 6) + `intel`
/// (Step 9) (+ `kafka` when configured).
pub fn outbox_dispatch(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_any(
        params,
        "itsm.outbox.dispatch",
        &[PERM_EVENTS_MANAGE, crate::itsm::PERM_INCIDENT_WRITE],
    )?;
    let limit = p_opt_i64(params, "limit").unwrap_or(100).clamp(1, 1000);
    let only_consumer = p_opt_str(params, "consumer").map(|s| s.to_string());
    if let Some(c) = &only_consumer {
        if !matches!(
            c.as_str(),
            "eca" | "local-sweep" | "kafka" | "search-indexer" | "intel" | "workflow"
        ) {
            return Err(ApiError::validation(format!("Unknown consumer: {c}")));
        }
    }
    dispatch_events(engine, limit, only_consumer, Some(&ctx.username), None)
}

/// Internal dispatch for one consumer, without a permission check
/// and without an audit row — used by the search catch-up in
/// `search.query` (a read must not require `events:manage`, and a
/// query must not flood the audit log with a dispatch row).
/// Same delivery-status transitions as [`outbox_dispatch`].
pub(crate) fn dispatch_for_consumer(
    engine: &Engine,
    limit: i64,
    consumer: &str,
) -> Result<Value, ApiError> {
    dispatch_events(engine, limit, Some(consumer.to_string()), None, None)
}

/// Deadline-bounded variant for search catch-up (#79): stops before
/// starting a new event once the deadline passes, leaving the rest
/// pending for the next call. One in-flight delivery can still take
/// its own bounded time (e.g. an ES mirror timeout).
pub(crate) fn dispatch_for_consumer_deadline(
    engine: &Engine,
    limit: i64,
    consumer: &str,
    deadline: std::time::Instant,
) -> Result<Value, ApiError> {
    dispatch_events(engine, limit, Some(consumer.to_string()), None, Some(deadline))
}

/// The dispatcher sweep itself (shared by `outbox_dispatch` and
/// `dispatch_for_consumer`): processes pending/failed-due events in
/// creation order (single-threaded sweep preserves per-aggregate
/// sequence order), one delivery attempt per consumer per event.
/// `audit_actor` is `Some` for the audited public dispatch and
/// `None` for internal (search catch-up) dispatches.
fn dispatch_events(
    engine: &Engine,
    limit: i64,
    only_consumer: Option<String>,
    audit_actor: Option<&str>,
    deadline: Option<std::time::Instant>,
) -> Result<Value, ApiError> {
    let now = now_str();
    let pending_ids: Vec<String> = {
        // #79 follow-up: a single-consumer sweep must select events
        // THAT consumer still owes, not the oldest pending outbox
        // rows. Other consumers' pending deliveries keep the outbox
        // row `pending`, so the old selection re-picked the same
        // first `limit` events forever once their search delivery
        // was dispatched — lag beyond one batch never drained.
        let (sql, consumer) = match &only_consumer {
            Some(c) => (
                format!(
                    "SELECT o.event_id FROM itsm_outbox o WHERE o.status IN ('pending', 'failed') AND NOT EXISTS (SELECT 1 FROM event_deliveries d WHERE d.event_id = o.event_id AND d.consumer = ?2 AND d.status IN ('dispatched', 'dead_letter')) AND NOT EXISTS (SELECT 1 FROM event_deliveries d WHERE d.event_id = o.event_id AND d.consumer = ?2 AND d.status = 'failed' AND d.next_attempt_at IS NOT NULL AND d.next_attempt_at > ?1) ORDER BY o.created_at ASC, o.event_id ASC LIMIT {limit}"
                ),
                c.clone(),
            ),
            None => (
                format!(
                    "SELECT event_id FROM itsm_outbox WHERE status IN ('pending', 'failed') AND (status = 'pending' OR event_id IN (SELECT event_id FROM event_deliveries WHERE status = 'failed' AND (next_attempt_at IS NULL OR next_attempt_at <= ?1))) ORDER BY created_at ASC, event_id ASC LIMIT {limit}"
                ),
                String::new(),
            ),
        };
        let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
        let rows = stmt
            .query_map(params![now, consumer], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(ApiError::from)?);
        }
        out
    };
    let mut dispatched: Vec<String> = Vec::new();
    let mut dead_lettered: Vec<String> = Vec::new();
    let mut per_consumer: Map<String, Value> = Map::new();
    for event_id in &pending_ids {
        if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
            break;
        }
        let row = load_outbox_row(&engine.conn, event_id)?;
        ensure_deliveries(&engine.conn, event_id)?;
        let consumers: Vec<&str> = match &only_consumer {
            Some(c) => vec![c.as_str()],
            None => consumers_for(&engine.conn),
        };
        for consumer in consumers {
            // Skip deliveries that are not due yet (backoff) or
            // already terminal.
            let delivery: Option<(String, i64)> = engine
                .conn
                .query_row(
                    "SELECT status, attempts FROM event_deliveries WHERE event_id = ?1 AND consumer = ?2",
                    params![event_id, consumer],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()
                .map_err(ApiError::from)?;
            let (dstatus, attempts) = match delivery {
                Some(d) => d,
                None => continue,
            };
            if dstatus == "dispatched" || dstatus == "dead_letter" {
                continue;
            }
            if dstatus == "failed" {
                let due: Option<String> = engine
                    .conn
                    .query_row(
                        "SELECT next_attempt_at FROM event_deliveries WHERE event_id = ?1 AND consumer = ?2",
                        params![event_id, consumer],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(ApiError::from)?
                    .flatten();
                if let Some(next) = due {
                    if next > now {
                        continue;
                    }
                }
            }
            let outcome = process_delivery(engine, &row, consumer);
            let now2 = now_str();
            match outcome {
                DeliveryOutcome::Ok => {
                    engine
                        .conn
                        .execute(
                            "UPDATE event_deliveries SET status = 'dispatched', attempts = attempts + 1, last_error = NULL, updated_at = ?1 WHERE event_id = ?2 AND consumer = ?3",
                            params![now2, event_id, consumer],
                        )
                        .map_err(ApiError::from)?;
                    let entry = per_consumer.entry(consumer.to_string()).or_insert(json!(0));
                    let n = entry.as_i64().unwrap_or(0) + 1;
                    *entry = json!(n);
                }
                DeliveryOutcome::Retryable(err) => {
                    let attempts = attempts + 1;
                    if attempts >= MAX_DELIVERY_ATTEMPTS {
                        engine.conn.execute(
                            "UPDATE event_deliveries SET status = 'dead_letter', attempts = ?1, last_error = ?2, updated_at = ?3 WHERE event_id = ?4 AND consumer = ?5",
                            params![attempts, err, now2, event_id, consumer],
                        ).map_err(ApiError::from)?;
                    } else {
                        let next = next_attempt_at(event_id, attempts);
                        engine.conn.execute(
                            "UPDATE event_deliveries SET status = 'failed', attempts = ?1, next_attempt_at = ?2, last_error = ?3, updated_at = ?4 WHERE event_id = ?5 AND consumer = ?6",
                            params![attempts, next, err, now2, event_id, consumer],
                        ).map_err(ApiError::from)?;
                    }
                }
                DeliveryOutcome::Terminal(err) => {
                    engine
                        .conn
                        .execute(
                            "UPDATE event_deliveries SET status = 'dead_letter', attempts = attempts + 1, last_error = ?1, updated_at = ?2 WHERE event_id = ?3 AND consumer = ?4",
                            params![err, now2, event_id, consumer],
                        )
                        .map_err(ApiError::from)?;
                }
            }
        }
        refresh_outbox_status(&engine.conn, event_id)?;
        let status: String = engine
            .conn
            .query_row(
                "SELECT status FROM itsm_outbox WHERE event_id = ?1",
                params![event_id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if status == "dispatched" {
            dispatched.push(event_id.clone());
        } else if status == "dead_letter" {
            dead_lettered.push(event_id.clone());
        }
    }
    let remaining: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE status = 'pending'",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if let Some(actor) = audit_actor {
        let _ = engine.audit(
            actor,
            "itsm.outbox.dispatch",
            "itsm.outbox",
            "success",
            &format!(
                "dispatched {} events ({} dead-lettered)",
                dispatched.len(),
                dead_lettered.len()
            ),
        );
    }
    Ok(json!({
        "dispatched": dispatched,
        "dispatchedCount": dispatched.len(),
        "deadLettered": dead_lettered,
        "remainingPending": remaining,
        "consumers": consumers_for(&engine.conn),
        "perConsumer": per_consumer,
        "note": "Single-threaded sweep in creation order; per-aggregate sequence order is preserved. Kafka deliveries are created only when a broker is configured.",
    }))
}

/// `itsm.outbox.retry` — requeue a failed/dead_letter event (reason
/// required). The event keeps its `event_id`; deliveries go back to
/// pending with the backoff cleared.
pub fn outbox_retry(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.outbox.retry", Some(PERM_EVENTS_MANAGE))?;
    let event_id = p_str(params, "eventId")?.to_string();
    let reason = p_str(params, "reason")?.to_string();
    let row = load_outbox_row(&engine.conn, &event_id)?;
    if row.status != "failed" && row.status != "dead_letter" {
        return Err(ApiError::validation(format!(
            "Event {} is '{}'; only failed/dead_letter events can be retried",
            event_id, row.status
        )));
    }
    engine
        .conn
        .execute(
            "UPDATE itsm_outbox SET status = 'pending', dispatched_at = NULL, last_error = NULL WHERE event_id = ?1",
            params![event_id],
        )
        .map_err(ApiError::from)?;
    engine
        .conn
        .execute(
            "UPDATE event_deliveries SET status = 'pending', next_attempt_at = NULL, last_error = NULL, updated_at = ?1 WHERE event_id = ?2 AND status IN ('failed', 'dead_letter')",
            params![now_str(), event_id],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.outbox.retry",
        &event_id,
        "success",
        &reason,
    );
    Ok(json!({"eventId": event_id, "retried": true, "status": "pending"}))
}

/// `itsm.outbox.discard` — terminal discard of a failed/dead_letter
/// event (reason required, audited). The event and its deliveries go
/// to `dead_letter` with the discard recorded as the last error; the
/// row itself is never deleted.
pub fn outbox_discard(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.outbox.discard", Some(PERM_EVENTS_MANAGE))?;
    let event_id = p_str(params, "eventId")?.to_string();
    let reason = p_str(params, "reason")?.to_string();
    let row = load_outbox_row(&engine.conn, &event_id)?;
    if row.status != "failed" && row.status != "dead_letter" && row.status != "pending" {
        return Err(ApiError::validation(format!(
            "Event {} is '{}'; only pending/failed/dead_letter events can be discarded",
            event_id, row.status
        )));
    }
    let note = format!("discarded by {}: {}", ctx.username, reason);
    // Materialize delivery rows first: a never-dispatched event has
    // none yet, and the DLQ browser reads deliveries — without this a
    // discarded pending event would be invisible in the DLQ even
    // though its outbox row is dead_letter (verification fix,
    // 2026-12-01).
    ensure_deliveries(&engine.conn, &event_id)?;
    engine
        .conn
        .execute(
            "UPDATE itsm_outbox SET status = 'dead_letter', last_error = ?1 WHERE event_id = ?2",
            params![note, event_id],
        )
        .map_err(ApiError::from)?;
    engine
        .conn
        .execute(
            "UPDATE event_deliveries SET status = 'dead_letter', last_error = ?1, updated_at = ?2 WHERE event_id = ?3",
            params![note, now_str(), event_id],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.outbox.discard",
        &event_id,
        "success",
        &reason,
    );
    Ok(json!({"eventId": event_id, "discarded": true, "status": "dead_letter"}))
}

/// `itsm.outbox.replay` — re-emit events by aggregate / event type /
/// time window with the SAME `event_id`s (reason required, bounded
/// batch of 100). Closes the Step 2 "no dead-letter producer" open
/// item together with retry/discard: dead-lettered events are now
/// producible (by the dispatcher) and replayable.
pub fn outbox_replay(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.outbox.replay", Some(PERM_EVENTS_MANAGE))?;
    let reason = p_str(params, "reason")?.to_string();
    if p_opt_str(params, "aggregateId").is_none()
        && p_opt_str(params, "eventType").is_none()
        && p_opt_str(params, "from").is_none()
        && p_opt_str(params, "to").is_none()
    {
        return Err(ApiError::validation(
            "Replay needs a scope: aggregateId, eventType, from, or to (there is no replay-everything button without a scope)",
        ));
    }
    let limit = p_opt_i64(params, "limit")
        .unwrap_or(MAX_REPLAY_BATCH)
        .clamp(1, MAX_REPLAY_BATCH);
    let mut sql =
        "SELECT event_id FROM itsm_outbox WHERE status IN ('dispatched', 'failed', 'dead_letter')"
            .to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(a) = p_opt_str(params, "aggregateId") {
        sql.push_str(" AND aggregate_id = ?");
        args.push(a.to_string());
    }
    if let Some(t) = p_opt_str(params, "eventType") {
        sql.push_str(" AND event_type = ?");
        args.push(t.to_string());
    }
    if let Some(f) = p_opt_str(params, "from") {
        sql.push_str(" AND occurred_at >= ?");
        args.push(f.to_string());
    }
    if let Some(t) = p_opt_str(params, "to") {
        sql.push_str(" AND occurred_at <= ?");
        args.push(t.to_string());
    }
    sql.push_str(&format!(" ORDER BY created_at ASC LIMIT {limit}"));
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&arg_refs[..], |r| r.get::<_, String>(0))
        .map_err(ApiError::from)?;
    let mut ids = Vec::new();
    for r in rows {
        ids.push(r.map_err(ApiError::from)?);
    }
    for id in &ids {
        engine
            .conn
            .execute(
                "UPDATE itsm_outbox SET status = 'pending', dispatched_at = NULL, last_error = NULL WHERE event_id = ?1",
                params![id],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE event_deliveries SET status = 'pending', next_attempt_at = NULL, last_error = NULL, updated_at = ?1 WHERE event_id = ?2",
                params![now_str(), id],
            )
            .map_err(ApiError::from)?;
    }
    let _ = engine.audit(
        &ctx.username,
        "itsm.outbox.replay",
        "itsm.outbox",
        "success",
        &format!("replayed {} events: {reason}", ids.len()),
    );
    Ok(
        json!({"replayed": ids, "replayedCount": ids.len(), "note": "Same event_ids re-emitted; idempotent consumers dedupe naturally."}),
    )
}

/// `events.dlq.list` — dead-letter deliveries, filterable by
/// consumer / event type.
pub fn dlq_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "events.dlq.list", Some(PERM_EVENTS_READ))?;
    let mut sql = "SELECT d.event_id, d.consumer, d.status, d.attempts, d.last_error, d.created_at, o.event_type FROM event_deliveries d JOIN itsm_outbox o ON o.event_id = d.event_id WHERE d.status = 'dead_letter'".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(c) = p_opt_str(params, "consumer") {
        sql.push_str(" AND d.consumer = ?");
        args.push(c.to_string());
    }
    if let Some(t) = p_opt_str(params, "eventType") {
        sql.push_str(" AND o.event_type = ?");
        args.push(t.to_string());
    }
    let limit = p_opt_i64(params, "limit").unwrap_or(50).clamp(1, 200);
    sql.push_str(&format!(" ORDER BY d.created_at DESC LIMIT {limit}"));
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&arg_refs[..], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        let (event_id, consumer, status, attempts, last_error, created_at, event_type) =
            r.map_err(ApiError::from)?;
        out.push(json!({
            "eventId": event_id, "consumer": consumer, "status": status,
            "attempts": attempts, "lastError": last_error,
            "createdAt": created_at, "eventType": event_type,
        }));
    }
    Ok(Value::Array(out))
}

// ---------------------------------------------------------------------------
// ECA rules engine (in-engine, ITSM aggregates only)
// ---------------------------------------------------------------------------

struct EcaRule {
    id: String,
    name: String,
    version: i64,
    trigger_event_type: String,
    condition_json: String,
    actions_json: String,
    enabled: bool,
    created_by: String,
    created_at: String,
    updated_at: String,
}

fn eca_rule_from_row(r: &rusqlite::Row) -> rusqlite::Result<EcaRule> {
    Ok(EcaRule {
        id: r.get(0)?,
        name: r.get(1)?,
        version: r.get(2)?,
        trigger_event_type: r.get(3)?,
        condition_json: r.get(4)?,
        actions_json: r.get(5)?,
        enabled: r.get::<_, i64>(6)? != 0,
        created_by: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
    })
}

const ECA_RULE_COLS: &str =
    "id, name, version, trigger_event_type, condition_json, actions_json, enabled, created_by, created_at, updated_at";

fn eca_rule_json(rule: &EcaRule) -> Value {
    json!({
        "id": rule.id, "name": rule.name, "version": rule.version,
        "triggerEventType": rule.trigger_event_type,
        "condition": serde_json::from_str::<Value>(&rule.condition_json).unwrap_or(json!({})),
        "actions": serde_json::from_str::<Value>(&rule.actions_json).unwrap_or(json!([])),
        "enabled": rule.enabled, "createdBy": rule.created_by,
        "createdAt": rule.created_at, "updatedAt": rule.updated_at,
    })
}

fn load_eca_rule(conn: &Connection, id: &str) -> Result<EcaRule, ApiError> {
    conn.query_row(
        &format!("SELECT {ECA_RULE_COLS} FROM eca_rules WHERE id = ?1"),
        params![id],
        eca_rule_from_row,
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::unknown(format!("ECA rule not found: {id}")))
}

/// Time-window / correlation conditions are parsed but EXPLICITLY
/// refused (later shared phase): the in-engine ECA of Step 5 has no
/// windowed state. Refusal is a typed `UnsupportedCapability` with an
/// explanation, recorded as a limitation — never a silent partial
/// evaluation.
fn condition_uses_time_window(cond: &Value) -> bool {
    match cond {
        Value::Object(map) => {
            if map.keys().any(|k| {
                matches!(
                    k.as_str(),
                    "window" | "within" | "timeWindow" | "countWithin" | "correlation"
                )
            }) {
                return true;
            }
            if let Some(Value::String(op)) = map.get("op") {
                if op == "within" {
                    return true;
                }
            }
            if let Some(Value::String(f)) = map.get("field") {
                if f.starts_with("window.") || f.starts_with("correlation.") {
                    return true;
                }
            }
            map.values().any(condition_uses_time_window)
        }
        Value::Array(items) => items.iter().any(condition_uses_time_window),
        _ => false,
    }
}

/// Shared with the workflow engine (Step 14): workflow triggers
/// use the same condition language and save-time validation.
pub(crate) fn validate_condition(cond: &Value) -> Result<(), ApiError> {
    if condition_uses_time_window(cond) {
        return Err(ApiError::unsupported(
            "Time-window / correlation conditions (e.g. 'N events of type T within W', 'event B within W after event A') are not supported by the Step 5 in-engine ECA rules engine: it evaluates one event at a time with no windowed state. They are a later shared-phase capability; use a single-event condition instead.",
        ));
    }
    let obj = cond
        .as_object()
        .ok_or_else(|| ApiError::validation("ECA condition must be a JSON object"))?;
    if let Some(all) = obj.get("all") {
        let arr = all.as_array().ok_or_else(|| {
            ApiError::validation("ECA condition 'all' must be an array of conditions")
        })?;
        for c in arr {
            validate_condition(c)?;
        }
        return Ok(());
    }
    if let Some(any) = obj.get("any") {
        let arr = any.as_array().ok_or_else(|| {
            ApiError::validation("ECA condition 'any' must be an array of conditions")
        })?;
        for c in arr {
            validate_condition(c)?;
        }
        return Ok(());
    }
    if let Some(not) = obj.get("not") {
        validate_condition(not)?;
        return Ok(());
    }
    // Leaf clause: {field, op, value?}
    let field = obj.get("field").and_then(|v| v.as_str()).ok_or_else(|| {
        ApiError::validation(
            "ECA condition clause needs a 'field' (dot path over event fields or payload.*)",
        )
    })?;
    let ok_field = field.starts_with("payload.")
        || matches!(
            field,
            "event_type"
                | "entity.type"
                | "entity.id"
                | "entity.aggregate_id"
                | "actor.id"
                | "actor.type"
                | "aggregate_sequence"
                | "occurred_at"
                | "correlation_id"
        );
    if !ok_field {
        return Err(ApiError::validation(format!(
            "ECA condition field '{field}' is not a known event field (use payload.* or event_type/entity.*/actor.*/aggregate_sequence)"
        )));
    }
    let op = obj
        .get("op")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::validation("ECA condition clause needs an 'op'"))?;
    if !matches!(
        op,
        "==" | "!=" | "<" | "<=" | ">" | ">=" | "in" | "contains" | "exists"
    ) {
        return Err(ApiError::validation(format!(
            "ECA condition operator '{op}' is not supported (==, !=, <, <=, >, >=, in, contains, exists)"
        )));
    }
    if op == "in" && !obj.get("value").map(|v| v.is_array()).unwrap_or(false) {
        return Err(ApiError::validation(
            "ECA condition 'in' needs a 'value' array",
        ));
    }
    if op == "exists" {
        if let Some(v) = obj.get("value") {
            if !v.is_boolean() {
                return Err(ApiError::validation(
                    "ECA condition 'exists' takes an optional boolean 'value' (default true)",
                ));
            }
        }
    }
    Ok(())
}

/// Shared with the workflow engine (Step 14): recipient and
/// parameter resolution over the trigger event envelope.
pub(crate) fn resolve_field(event: &Value, field: &str) -> Value {
    let mut cur = event.clone();
    for part in field.split('.') {
        match cur {
            Value::Object(ref map) => match map.get(part) {
                Some(v) => cur = v.clone(),
                None => return Value::Null,
            },
            _ => return Value::Null,
        }
    }
    cur
}

fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x
            .as_f64()
            .zip(y.as_f64())
            .map(|(x, y)| x == y)
            .unwrap_or(false),
        _ => a == b,
    }
}

/// Shared with the workflow engine (Step 14).
pub(crate) fn eval_condition(cond: &Value, event: &Value) -> bool {
    let Some(obj) = cond.as_object() else {
        return false;
    };
    if let Some(all) = obj.get("all").and_then(|v| v.as_array()) {
        return all.iter().all(|c| eval_condition(c, event));
    }
    if let Some(any) = obj.get("any").and_then(|v| v.as_array()) {
        return any.iter().any(|c| eval_condition(c, event));
    }
    if let Some(not) = obj.get("not") {
        return !eval_condition(not, event);
    }
    let (Some(field), Some(op)) = (
        obj.get("field").and_then(|v| v.as_str()),
        obj.get("op").and_then(|v| v.as_str()),
    ) else {
        return false;
    };
    let actual = resolve_field(event, field);
    let want = obj.get("value").cloned().unwrap_or(Value::Null);
    match op {
        "==" => json_eq(&actual, &want),
        "!=" => !json_eq(&actual, &want),
        "exists" => {
            let exists = !actual.is_null();
            if want.as_bool().unwrap_or(true) {
                exists
            } else {
                !exists
            }
        }
        "in" => want
            .as_array()
            .map(|arr| arr.iter().any(|v| json_eq(&actual, v)))
            .unwrap_or(false),
        "contains" => match (&actual, &want) {
            (Value::String(h), Value::String(n)) => h.contains(n.as_str()),
            (Value::Array(items), v) => items.iter().any(|i| json_eq(i, v)),
            _ => false,
        },
        "<" | "<=" | ">" | ">=" => {
            let ord = match (&actual, &want) {
                (Value::Number(a), Value::Number(b)) => a
                    .as_f64()
                    .zip(b.as_f64())
                    .and_then(|(a, b)| a.partial_cmp(&b)),
                (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
                _ => None,
            };
            matches!(
                (ord, op),
                (Some(std::cmp::Ordering::Less), "<" | "<=")
                    | (Some(std::cmp::Ordering::Equal), "<=" | ">=")
                    | (Some(std::cmp::Ordering::Greater), ">" | ">=")
            )
        }
        _ => false,
    }
}

fn validate_actions(actions: &Value) -> Result<(), ApiError> {
    let arr = actions
        .as_array()
        .ok_or_else(|| ApiError::validation("ECA actions must be a JSON array"))?;
    if arr.is_empty() {
        return Err(ApiError::validation("ECA rule needs at least one action"));
    }
    for a in arr {
        let obj = a
            .as_object()
            .ok_or_else(|| ApiError::validation("ECA action must be a JSON object"))?;
        match obj.get("type").and_then(|v| v.as_str()) {
            Some("sla.evaluate") => {}
            Some("notification.send") => {
                let to = obj.get("to").and_then(|v| v.as_array()).ok_or_else(|| {
                    ApiError::validation(
                        "notification.send needs a 'to' array of recipient references (payload.* paths or literal ids)",
                    )
                })?;
                if to.is_empty() {
                    return Err(ApiError::validation(
                        "notification.send 'to' must not be empty",
                    ));
                }
            }
            // Step 14: an ECA rule may launch a workflow. The
            // definition is validated at fire time (it must exist
            // and be enabled); an unknown/disabled definition is
            // refused with a clear error, never silently skipped.
            Some("workflow.start") => {
                let def_id = obj.get("definitionId").and_then(|v| v.as_str()).ok_or_else(|| {
                    ApiError::validation(
                        "workflow.start needs a 'definitionId' (the workflow definition to launch)",
                    )
                })?;
                if def_id.trim().is_empty() {
                    return Err(ApiError::validation(
                        "workflow.start 'definitionId' must not be empty",
                    ));
                }
            }
            Some(other) => {
                return Err(ApiError::validation(format!(
                    "ECA action type '{other}' is not supported in this phase (only sla.evaluate, notification.send, and workflow.start)"
                )))
            }
            None => {
                return Err(ApiError::validation("ECA action needs a 'type'"))
            }
        }
    }
    Ok(())
}

/// The causation chain of an event: the event itself, then each
/// `causation_id` hop, oldest last. Bounded at 20 hops so a corrupt
/// chain cannot loop the reader.
pub fn causation_chain(conn: &Connection, event_id: &str) -> Vec<String> {
    let mut chain = vec![event_id.to_string()];
    let mut cur = event_id.to_string();
    for _ in 0..20 {
        let next: Option<Option<String>> = conn
            .query_row(
                "SELECT causation_id FROM itsm_outbox WHERE event_id = ?1",
                params![cur],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None);
        match next.flatten() {
            Some(id) if !chain.contains(&id) => {
                chain.push(id.clone());
                cur = id;
            }
            _ => break,
        }
    }
    chain
}

fn rule_already_in_chain(conn: &Connection, rule_id: &str, chain: &[String]) -> bool {
    if chain.is_empty() {
        return false;
    }
    let placeholders = chain.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT COUNT(*) FROM eca_rule_runs WHERE rule_id = ?1 AND triggering_event_id IN ({placeholders})"
    );
    let mut args: Vec<String> = vec![rule_id.to_string()];
    args.extend(chain.iter().cloned());
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    conn.query_row(&sql, &arg_refs[..], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        > 0
}

fn recipient_type_for(path: &str) -> &'static str {
    match path {
        "payload.assignmentGroup" => "assignment-group",
        "payload.managerId" => "manager",
        "payload.linkedRecordIds" => "record",
        _ => "user",
    }
}

fn resolve_recipients(action: &Value, event: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let Some(to) = action.get("to").and_then(|v| v.as_array()) else {
        return out;
    };
    for entry in to {
        let Some(spec) = entry.as_str() else {
            continue;
        };
        if let Some(path) = spec.strip_prefix("payload.") {
            let v = resolve_field(event, spec);
            match v {
                Value::String(s) if !s.is_empty() => {
                    out.push((recipient_type_for(spec).to_string(), s));
                }
                Value::Array(items) => {
                    for i in items {
                        if let Value::String(s) = i {
                            if !s.is_empty() {
                                out.push((recipient_type_for(spec).to_string(), s));
                            }
                        }
                    }
                }
                _ => {}
            }
            let _ = path;
        } else if !spec.is_empty() {
            out.push(("user".to_string(), spec.to_string()));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Execute one action for a rule run. Returns (ok, detail).
fn execute_action(
    engine: &Engine,
    action: &Value,
    row: &OutboxRow,
    event: &Value,
) -> (bool, String) {
    match action.get("type").and_then(|v| v.as_str()) {
        Some("sla.evaluate") => {
            if row.entity_type != "incident" && row.entity_type != "request" {
                return (
                    false,
                    format!(
                        "sla.evaluate only applies to incident/request aggregates, not '{}'",
                        row.entity_type
                    ),
                );
            }
            match crate::itsm_step4::evaluate_sla_internal(
                engine,
                &row.entity_type,
                &row.entity_id,
                chrono::Utc::now(),
                &eca_session_ctx(),
                row.correlation_id.as_deref(),
                Some(&row.event_id),
                false,
            ) {
                Ok(v) => (
                    true,
                    format!(
                        "sla.evaluate: {} target(s)",
                        v.get("targets")
                            .and_then(|t| t.as_array())
                            .map(|a| a.len())
                            .unwrap_or(0)
                    ),
                ),
                Err(e) => (false, format!("sla.evaluate failed: {}", e.message)),
            }
        }
        Some("notification.send") => {
            let recipients = resolve_recipients(action, event);
            if recipients.is_empty() {
                return (
                    false,
                    "notification.send: no recipients resolved from the triggering event payload"
                        .to_string(),
                );
            }
            let subject_ref = match action.get("subjectRef") {
                Some(Value::String(s)) => s.clone(),
                _ => row.event_type.clone(),
            };
            let mut sent = 0;
            for (rtype, rid) in &recipients {
                let payload = json!({
                    "recipientType": rtype,
                    "recipientId": rid,
                    "subjectRef": subject_ref,
                    "triggerEventType": row.event_type,
                    "triggerEventId": row.event_id,
                });
                let r = crate::itsm::enqueue_event_for_actor(
                    &engine.conn,
                    &engine.instance_id,
                    &row.entity_type,
                    "itsm.notification.sent",
                    &row.entity_id,
                    &row.aggregate_id,
                    eca_actor_json(),
                    row.correlation_id.as_deref(),
                    Some(&row.event_id),
                    payload,
                );
                match r {
                    Ok(_) => sent += 1,
                    Err(e) => {
                        return (
                            false,
                            format!("notification.send failed for {rid}: {}", e.message),
                        )
                    }
                }
            }
            (
                true,
                format!("notification.send: {sent} notification event(s)"),
            )
        }
        Some("workflow.start") => {
            let (ok, detail) = crate::workflow::start_from_eca(engine, action, row);
            (ok, detail)
        }
        _ => (
            false,
            "unknown action type (rejected at rule-save time)".to_string(),
        ),
    }
}

/// Run every enabled rule whose trigger matches this event. Called
/// by the dispatcher for the `eca` consumer — never inline in a
/// domain transaction. Returns an error only for infrastructure
/// failures (DB); rule/action failures are recorded in
/// `eca_rule_runs` and do not fail the delivery.
pub fn run_eca_rules(engine: &Engine, row: &OutboxRow) -> Result<(), ApiError> {
    let event = outbox_envelope(row, &engine.instance_id);
    let chain = causation_chain(&engine.conn, &row.event_id);
    if chain.len() > MAX_CHAIN_DEPTH {
        // Loop guard: chain too deep — no rule fires on this event.
        return Ok(());
    }
    let mut stmt = engine
        .conn
        .prepare(&format!(
            "SELECT {ECA_RULE_COLS} FROM eca_rules WHERE trigger_event_type = ?1 AND enabled = 1 ORDER BY id ASC"
        ))
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![row.event_type], eca_rule_from_row)
        .map_err(ApiError::from)?;
    let mut rules: Vec<EcaRule> = Vec::new();
    for r in rows {
        rules.push(r.map_err(ApiError::from)?);
    }
    for rule in rules {
        // Loop guard: a rule never fires on an event whose causation
        // chain already contains a run of the same rule.
        if rule_already_in_chain(&engine.conn, &rule.id, &chain) {
            continue;
        }
        let started = std::time::Instant::now();
        let condition: Value = serde_json::from_str(&rule.condition_json).unwrap_or(json!({}));
        let matched = eval_condition(&condition, &event);
        let mut outcomes: Vec<Value> = Vec::new();
        if matched {
            let actions: Value = serde_json::from_str(&rule.actions_json).unwrap_or(json!([]));
            if let Some(arr) = actions.as_array() {
                for action in arr {
                    let (ok, detail) = execute_action(engine, action, row, &event);
                    outcomes.push(json!({
                        "type": action.get("type").and_then(|v| v.as_str()).unwrap_or("?"),
                        "ok": ok, "detail": detail,
                    }));
                }
            }
        }
        let duration_ms = started.elapsed().as_millis() as i64;
        engine
            .conn
            .execute(
                "INSERT INTO eca_rule_runs(id, rule_id, rule_version, triggering_event_id, correlation_id, condition_result, actions_json, duration_ms, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    crate::crypto::new_uuid(),
                    rule.id,
                    rule.version,
                    row.event_id,
                    row.correlation_id,
                    if matched { 1 } else { 0 },
                    serde_json::to_string(&outcomes).unwrap_or_else(|_| "[]".to_string()),
                    duration_ms,
                    now_str(),
                ],
            )
            .map_err(ApiError::from)?;
    }
    Ok(())
}

// ----- ECA rule IPC -----

pub fn list_rules(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "events.rules.list", Some(PERM_EVENTS_READ))?;
    let mut stmt = engine
        .conn
        .prepare(&format!(
            "SELECT {ECA_RULE_COLS} FROM eca_rules ORDER BY id ASC"
        ))
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], eca_rule_from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(eca_rule_json(&r.map_err(ApiError::from)?));
    }
    Ok(Value::Array(out))
}

pub fn get_rule(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "events.rules.get", Some(PERM_EVENTS_READ))?;
    let id = p_str(params, "ruleId")?;
    let rule = load_eca_rule(&engine.conn, id)?;
    // Recent runs ride on the detail response (verification fix,
    // 2026-12-01: the brief's `get` returns rule + recent runs).
    // Latest 10, newest first.
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT id, rule_id, rule_version, triggering_event_id, correlation_id, condition_result, actions_json, duration_ms, created_at FROM eca_rule_runs WHERE rule_id = ?1 ORDER BY created_at DESC LIMIT 10",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![rule.id], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "ruleId": r.get::<_, String>(1)?,
                "ruleVersion": r.get::<_, i64>(2)?,
                "triggeringEventId": r.get::<_, String>(3)?,
                "correlationId": r.get::<_, Option<String>>(4)?,
                "conditionResult": r.get::<_, i64>(5)? != 0,
                "actions": serde_json::from_str::<Value>(&r.get::<_, String>(6)?).unwrap_or(json!([])),
                "durationMs": r.get::<_, i64>(7)?,
                "createdAt": r.get::<_, String>(8)?,
            }))
        })
        .map_err(ApiError::from)?;
    let mut runs = Vec::new();
    for r in rows {
        runs.push(r.map_err(ApiError::from)?);
    }
    let mut out = eca_rule_json(&rule);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("recentRuns".to_string(), Value::Array(runs));
    }
    Ok(out)
}

/// Shared with the workflow engine (Step 14): a trigger event type
/// must be registered before a rule or workflow may subscribe to it.
pub(crate) fn validate_trigger_registered(
    conn: &Connection,
    trigger: &str,
) -> Result<(), ApiError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM event_schemas WHERE event_type = ?1 AND version = 1",
            params![trigger],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if n == 0 {
        return Err(ApiError::validation(format!(
            "ECA trigger event type '{trigger}' is not registered in the event schema registry"
        )));
    }
    Ok(())
}

pub fn create_rule(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "events.rules.create", Some(PERM_EVENTS_MANAGE))?;
    let id = p_opt_str(params, "id")
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("rule-{}", crate::crypto::new_uuid()));
    if id.trim().is_empty() || id.len() > 128 {
        return Err(ApiError::validation("Rule id must be 1-128 characters"));
    }
    let trigger = p_str(params, "triggerEventType")?.to_string();
    validate_trigger_registered(&engine.conn, &trigger)?;
    let condition = params.get("condition").cloned().unwrap_or(json!({}));
    validate_condition(&condition)?;
    let actions = params.get("actions").cloned().unwrap_or(json!([]));
    validate_actions(&actions)?;
    let name = p_opt_str(params, "name").unwrap_or(&id).to_string();
    let enabled = params
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let now = now_str();
    let r = engine.conn.execute(
        &format!(
            "INSERT INTO eca_rules({ECA_RULE_COLS}) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
        ),
        params![
            id,
            name,
            trigger,
            condition.to_string(),
            actions.to_string(),
            if enabled { 1 } else { 0 },
            ctx.username,
            now,
            now
        ],
    );
    if r.is_err() {
        return Err(ApiError::validation(format!(
            "ECA rule already exists: {id}"
        )));
    }
    engine
        .conn
        .execute(
            "INSERT INTO eca_rule_versions(id, rule_id, version, condition_json, actions_json, created_by, created_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6)",
            params![crate::crypto::new_uuid(), id, condition.to_string(), actions.to_string(), ctx.username, now],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(&ctx.username, "events.rules.create", &id, "success", "");
    Ok(eca_rule_json(&load_eca_rule(&engine.conn, &id)?))
}

pub fn update_rule(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "events.rules.update", Some(PERM_EVENTS_MANAGE))?;
    let id = p_str(params, "ruleId")?.to_string();
    let rule = load_eca_rule(&engine.conn, &id)?;
    let trigger = p_opt_str(params, "triggerEventType")
        .map(|s| s.to_string())
        .unwrap_or(rule.trigger_event_type.clone());
    validate_trigger_registered(&engine.conn, &trigger)?;
    let condition: Value = params
        .get("condition")
        .cloned()
        .unwrap_or_else(|| serde_json::from_str(&rule.condition_json).unwrap_or(json!({})));
    validate_condition(&condition)?;
    let actions: Value = params
        .get("actions")
        .cloned()
        .unwrap_or_else(|| serde_json::from_str(&rule.actions_json).unwrap_or(json!([])));
    validate_actions(&actions)?;
    // Retain the old version before overwriting.
    engine
        .conn
        .execute(
            "INSERT INTO eca_rule_versions(id, rule_id, version, condition_json, actions_json, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![crate::crypto::new_uuid(), id, rule.version, rule.condition_json, rule.actions_json, ctx.username, now_str()],
        )
        .map_err(ApiError::from)?;
    engine
        .conn
        .execute(
            "UPDATE eca_rules SET version = version + 1, trigger_event_type = ?1, condition_json = ?2, actions_json = ?3, updated_at = ?4 WHERE id = ?5",
            params![trigger, condition.to_string(), actions.to_string(), now_str(), id],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(&ctx.username, "events.rules.update", &id, "success", "");
    Ok(eca_rule_json(&load_eca_rule(&engine.conn, &id)?))
}

fn set_rule_enabled(
    engine: &Engine,
    params: &Value,
    method: &str,
    enabled: bool,
) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, method, Some(PERM_EVENTS_MANAGE))?;
    let id = p_str(params, "ruleId")?.to_string();
    let changed = engine
        .conn
        .execute(
            "UPDATE eca_rules SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
            params![if enabled { 1 } else { 0 }, now_str(), id],
        )
        .map_err(ApiError::from)?;
    if changed == 0 {
        return Err(ApiError::unknown(format!("ECA rule not found: {id}")));
    }
    let _ = engine.audit(&ctx.username, method, &id, "success", "");
    Ok(eca_rule_json(&load_eca_rule(&engine.conn, &id)?))
}

pub fn enable_rule(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    set_rule_enabled(engine, params, "events.rules.enable", true)
}

pub fn disable_rule(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    set_rule_enabled(engine, params, "events.rules.disable", false)
}

/// `events.rules.test` — dry-run a rule (by id, or an inline rule)
/// against an event: matched? + actions that WOULD fire, WITHOUT
/// executing them and without writing a run row.
pub fn test_rule(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "events.rules.test", Some(PERM_EVENTS_READ))?;
    let event_id = p_str(params, "eventId")?.to_string();
    let row = load_outbox_row(&engine.conn, &event_id)?;
    let event = outbox_envelope(&row, &engine.instance_id);
    let (rule_id, condition, actions) = if let Some(id) = p_opt_str(params, "ruleId") {
        let rule = load_eca_rule(&engine.conn, id)?;
        (
            Some(rule.id.clone()),
            serde_json::from_str::<Value>(&rule.condition_json).unwrap_or(json!({})),
            serde_json::from_str::<Value>(&rule.actions_json).unwrap_or(json!([])),
        )
    } else {
        let inline = params.get("rule").cloned().ok_or_else(|| {
            ApiError::validation("events.rules.test needs ruleId or an inline rule")
        })?;
        let trigger = inline
            .get("triggerEventType")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::validation("Inline rule needs triggerEventType"))?;
        if trigger != row.event_type {
            return Ok(json!({
                "ruleId": Value::Null, "eventId": event_id,
                "matched": false, "actionsWouldFire": [],
                "note": format!("Inline rule triggers on '{trigger}' but the event is '{}'", row.event_type),
            }));
        }
        let condition = inline.get("condition").cloned().unwrap_or(json!({}));
        validate_condition(&condition)?;
        let actions = inline.get("actions").cloned().unwrap_or(json!([]));
        validate_actions(&actions)?;
        (None, condition, actions)
    };
    if let Some(id) = &rule_id {
        // A stored rule's trigger must match the event, else no match.
        let rule = load_eca_rule(&engine.conn, id)?;
        if rule.trigger_event_type != row.event_type {
            return Ok(json!({
                "ruleId": id, "eventId": event_id, "matched": false,
                "actionsWouldFire": [],
                "note": format!("Rule triggers on '{}' but the event is '{}'", rule.trigger_event_type, row.event_type),
            }));
        }
    }
    validate_condition(&condition)?;
    validate_actions(&actions)?;
    let matched = eval_condition(&condition, &event);
    let would: Vec<Value> = if matched {
        actions.as_array().cloned().unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(json!({
        "ruleId": rule_id, "eventId": event_id, "matched": matched,
        "actionsWouldFire": would,
        "note": "Dry run only: no action was executed and no run row was written.",
    }))
}

// ---------------------------------------------------------------------------
// Kafka config / status
// ---------------------------------------------------------------------------

/// `events.kafka.status` — honest states only. With no client crate
/// approved, a configured broker reports `configured-no-client`,
/// never `connected`.
pub fn kafka_status(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "events.kafka.status", Some(PERM_EVENTS_READ))?;
    let row: Option<(String, i64, String, String, Option<String>)> = engine
        .conn
        .query_row(
            "SELECT broker, tls, sasl_mechanism, sasl_username, password_secret_ref FROM kafka_config WHERE id = 'default'",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?;
    match row {
        None => Ok(json!({
            "state": crate::kafka::KafkaHealth::NotConfigured.as_str(), "configured": false,
            "note": "No Kafka broker is configured. Local operation is unaffected; events accumulate in the outbox.",
        })),
        Some((broker, tls, mechanism, username, secret_ref)) => Ok(json!({
            "state": crate::kafka::NoopProducer.health().as_str(), "configured": true,
            "broker": broker, "tls": tls != 0,
            "saslMechanism": mechanism, "saslUsername": username,
            "passwordSecretRef": secret_ref,
            "note": "Broker is configured but no Kafka client crate is compiled into this build, so nothing is published and the state is never reported as connected. Events accumulate in the outbox; kafka deliveries fail retryably until a client lands.",
        })),
    }
}

/// `events.kafka.configure` — Admin / `events:manage`. Stores the
/// broker shape; validates it; never claims connectivity, and never
/// stores a password value (a secret *reference* only).
pub fn kafka_configure(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "events.kafka.configure", Some(PERM_EVENTS_MANAGE))?;
    let broker = p_str(params, "broker")?.to_string();
    if broker.contains("://") {
        return Err(ApiError::validation(
            "broker must be host:port (no URL scheme)",
        ));
    }
    let (host, port) = broker
        .split_once(':')
        .ok_or_else(|| ApiError::validation("broker must be host:port"))?;
    if host.trim().is_empty() {
        return Err(ApiError::validation("broker host must not be empty"));
    }
    let port: u16 = port
        .parse()
        .map_err(|_| ApiError::validation("broker port must be a number 1-65535"))?;
    if port == 0 {
        return Err(ApiError::validation("broker port must be 1-65535"));
    }
    let tls = params.get("tls").and_then(|v| v.as_bool()).unwrap_or(false);
    let mechanism = p_opt_str(params, "saslMechanism")
        .unwrap_or("none")
        .to_string();
    if !matches!(
        mechanism.as_str(),
        "none" | "plain" | "scram-sha-256" | "scram-sha-512"
    ) {
        return Err(ApiError::validation(
            "saslMechanism must be none, plain, scram-sha-256 or scram-sha-512",
        ));
    }
    let username = p_opt_str(params, "saslUsername").unwrap_or("").to_string();
    if mechanism != "none" && username.trim().is_empty() {
        return Err(ApiError::validation(
            "saslUsername is required when a SASL mechanism is set",
        ));
    }
    if params.get("password").is_some() || params.get("passwordValue").is_some() {
        return Err(ApiError::validation(
            "Kafka passwords are never stored as values; pass passwordSecretRef (a secret reference) instead",
        ));
    }
    let secret_ref = p_opt_str(params, "passwordSecretRef").map(|s| s.to_string());
    // Vault: reference changes respect the binding-migration fence
    // and create a binding for the kafka consumer.
    crate::vault::check_migration_fence(&engine.conn)?;
    let previous_secret_ref: Option<String> = engine
        .conn
        .query_row(
            "SELECT password_secret_ref FROM kafka_config WHERE id = 'default'",
            [],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    engine
        .conn
        .execute(
            "INSERT INTO kafka_config(id, broker, tls, sasl_mechanism, sasl_username, password_secret_ref, updated_by, updated_at) VALUES ('default', ?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(id) DO UPDATE SET broker = excluded.broker, tls = excluded.tls, sasl_mechanism = excluded.sasl_mechanism, sasl_username = excluded.sasl_username, password_secret_ref = excluded.password_secret_ref, updated_by = excluded.updated_by, updated_at = excluded.updated_at",
            params![broker, if tls { 1 } else { 0 }, mechanism, username, secret_ref, ctx.username, now_str()],
        )
        .map_err(ApiError::from)?;
    if let Some(secret_id) = secret_ref.as_deref().filter(|v| !v.is_empty()) {
        crate::vault::bind(engine, &ctx.username, secret_id, "kafka", "default")?;
    }
    if let Some(prev) = previous_secret_ref.as_deref() {
        if !prev.is_empty() && Some(prev) != secret_ref.as_deref() {
            crate::vault::unbind(engine, &ctx.username, prev, "kafka", "default")?;
        }
    }
    let _ = engine.audit(
        &ctx.username,
        "events.kafka.configure",
        &broker,
        "success",
        "",
    );
    kafka_status(engine, params)
}

// ---------------------------------------------------------------------------
// Health helpers (used by handlers::health.list)
// ---------------------------------------------------------------------------

/// `event-dispatcher` health entry: running when the sweep can run
/// (always, locally), with pending/DLQ counts in the detail.
pub fn dispatcher_health(conn: &Connection) -> Value {
    let (pending, _dispatched, _failed, dead_letter, oldest) = outbox_stats(conn);
    let age = oldest_pending_age_seconds(&oldest);
    json!({
        "service": "event-dispatcher",
        "state": "running",
        "detail": format!(
            "Local event dispatcher (single-threaded sweep): {pending} pending events, {dead_letter} dead-letter. Oldest pending age: {}s.",
            age.unwrap_or(0)
        ),
        "lastCheckedAt": now_str(),
    })
}

/// `kafka-producer` health entry: `not-configured` when no broker is
/// set (never alarming for a local-only user); `degraded` when a
/// broker is configured but no client exists.
pub fn kafka_health(conn: &Connection) -> Value {
    let configured = kafka_configured(conn);
    if !configured {
        return json!({
            "service": "kafka-producer",
            "state": "not-configured",
            "detail": "Kafka is not configured; local operation is unaffected and events accumulate in the outbox.",
            "lastCheckedAt": now_str(),
        });
    }
    json!({
        "service": "kafka-producer",
        "state": "degraded",
        "detail": "Kafka broker is configured but no Kafka client crate is compiled into this build (configured-no-client); nothing is published.",
        "lastCheckedAt": now_str(),
    })
}

/// Extended `itsm-outbox` detail: pending / dead-letter counts +
/// oldest pending age (Step 5 extension of the Step 2 entry).
pub fn outbox_health_detail(conn: &Connection) -> String {
    let (pending, _d, _f, dead_letter, oldest) = outbox_stats(conn);
    let age = oldest_pending_age_seconds(&oldest);
    format!(
        "ITSM local outbox: {pending} pending events, {dead_letter} dead-letter. Oldest pending age: {}s.",
        age.unwrap_or(0)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_shaped_payload_refused_fail_closed() {
        // A secret-named key is refused, never stripped silently —
        // for every spelling the scanner knows (bare key, *_key,
        // password/secret/token/seed/apikey substrings), including
        // nested objects and arrays.
        for payload in [
            json!({"username": "alice", "apiKey": "x"}),
            json!({"username": "alice", "password": "x"}),
            json!({"username": "alice", "token": "x"}),
            json!({"username": "alice", "secretId": "sec_1"}),
            json!({"username": "alice", "key": "x"}),
            json!({"username": "alice", "auth_key": "x"}),
            json!({"username": "alice", "nested": {"seed": "x"}}),
            json!({"username": "alice", "items": [{"token": "x"}]}),
        ] {
            let err = validate_payload("molecule.security.login_succeeded", &payload).unwrap_err();
            assert!(
                err.message.contains("Refused to emit"),
                "unexpected error: {}",
                err.message
            );
        }
        // The new §4 session_created event is scanned the same way.
        assert!(validate_payload(
            "molecule.security.session_created",
            &json!({"username": "alice", "sessionId": "sess_1"}),
        )
        .is_ok());
        assert!(validate_payload(
            "molecule.security.session_created",
            &json!({"username": "alice", "sessionId": "sess_1", "token": "x"}),
        )
        .is_err());
    }

    #[test]
    fn w9_secret_shaped_value_refused_before_enqueue() {
        // Gate 4 G4-OD-4: the values-inclusive scan refuses a secret
        // carried as a VALUE under an innocent key — the keys-only
        // scan cannot see it. Each shape the value scanner knows is
        // refused (PEM, JWT, AKIA id, credential assignment, long
        // token), nested or top-level; the error names the field path
        // only and never echoes the value (A4).
        for (name, value) in [
            ("pem", "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n-----END PRIVATE KEY-----"),
            ("jwt", "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"),
            ("akia", "AKIAIOSFODNN7EXAMPLE"),
            ("assignment", "password=hunter2hunter"),
            ("long-token", "ghp_abcdefghij1234567890ABCDEFGHIJ1234567890"),
        ] {
            // `reason` is a COMMON_KEYS field, so the allow-list
            // passes and the refusal must come from the value scan.
            let payload = json!({"username": "alice", "reason": value});
            let err =
                validate_payload("molecule.security.login_succeeded", &payload).unwrap_err();
            assert!(
                err.message.contains("Refused"),
                "{name}: unexpected error: {}",
                err.message
            );
            assert!(
                !err.message.contains(value),
                "{name}: refusal echoed the secret value"
            );
            // Nested under an allowed field is refused too.
            let payload = json!({"username": "alice", "changes": {"note": value}});
            assert!(
                validate_payload("molecule.security.login_succeeded", &payload).is_err(),
                "{name}: nested secret-shaped value must be refused"
            );
        }
        // Innocent values still pass: UUIDs, hostnames, prose, and
        // the workflow payloads the engine actually emits (instance
        // ids, error codes, hashes).
        assert!(validate_payload(
            "molecule.security.login_succeeded",
            &json!({"username": "alice", "reason": "wf-inst-550e8400-e29b-41d4-a716-446655440000"}),
        )
        .is_ok());
        assert!(validate_payload(
            "molecule.workflow.step_failed",
            &json!({"instanceId": "wf-inst-550e8400-e29b-41d4-a716-446655440000", "definitionId": "wf-1", "definitionVersion": 1, "stepKey": "n", "actionType": "notification.send", "attempt": 1, "errorCode": "CONDITION_EVAL_FAILED"}),
        )
        .is_ok());
    }

    #[test]
    fn payload_allow_list_and_size_cap() {
        // Declared fields pass; an undeclared field is refused.
        assert!(validate_payload(
            "itsm.sla.paused",
            &json!({"entityType": "incident", "entityId": "INC-1", "slaPaused": true, "reason": "vendor"}),
        )
        .is_ok());
        assert!(validate_payload(
            "itsm.sla.paused",
            &json!({"entityType": "incident", "entityId": "INC-1", "slaPaused": true, "body": "free text"}),
        )
        .is_err());
        // Additive optional changes are accepted: a payload with an
        // extra *declared* optional field still validates (schema
        // compatibility is additive-only).
        assert!(validate_payload(
            "itsm.knowledge.feedback_recorded",
            &json!({"number": "KB-1", "version": 1, "feedbackId": "fb_1", "helpful": true}),
        )
        .is_ok());
        // Over the 256 KiB cap is refused fail-closed.
        let big = "x".repeat(MAX_PAYLOAD_BYTES + 1);
        assert!(validate_payload("itsm.incident.created", &json!({"title": big}),).is_err());
        // A non-object payload is refused.
        assert!(validate_payload("itsm.incident.created", &json!("nope")).is_err());
    }

    #[test]
    fn backoff_caps_at_sixty_seconds() {
        // Deterministic per (event, attempt); the cap holds for large
        // attempt counts so a sweep never waits unboundedly.
        for attempts in [1, 5, 10, 100] {
            assert!(backoff_delay_secs("evt_x", attempts) <= BACKOFF_CAP_SECS + 2);
        }
        assert!(backoff_delay_secs("evt_x", 1) >= 1);
    }
}
