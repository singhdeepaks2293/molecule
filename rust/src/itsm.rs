//! ITSM Step 2 — native incident management (Track C).
//!
//! Rust engine implementation of the native domain model
//! (`docs/itsm/MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §1) for incidents
//! only. Changes, problems, requests, and CMDB are later steps and are
//! NOT built here.
//!
//! Rules enforced here (all engine-side, never UI-only):
//!
//! * Lifecycle state machine per the domain model: `new → triaged →
//!   in-progress → pending → in-progress → resolved → closed`, plus
//!   `cancelled` from any non-terminal state, reopen from `resolved`
//!   (→ `in-progress`) and from `closed` (→ `new`, per the Step 2
//!   commission — this differs from the domain model's recommendation
//!   that a closed reopen spawn a new incident; the reopen is audited
//!   and the original SLA history is preserved in audit + activities,
//!   never rewritten). Illegal transitions are refused with
//!   `VALIDATION_FAILED` naming the current state and the legal next
//!   states; never silently accepted.
//! * Priority is derived by the engine from impact × urgency (§1.4
//!   matrix), never typed in by hand; override only via an audited
//!   `priorityOverride` with a reason.
//! * Approval, execution, and verification are SEPARATE states.
//!   Step 2 has no execution, so `executionState` stays
//!   `not-applicable` and `verificationState` stays `not-applicable`;
//!   no Step 2 method can advance them (caller-supplied values for
//!   these fields are refused).
//! * Escalation is notification/assignment, not a lifecycle state
//!   change (domain model §5.1): `itsm.incident.escalate` raises the
//!   priority (via an audited override) and optionally reassigns; the
//!   lifecycle state is untouched.
//! * Every mutation runs inside one SQLite SAVEPOINT together with its
//!   outbox event insert and its audit row: if any part fails, all of
//!   it rolls back. (Handlers hold `&Engine`, so a real `Transaction`
//!   guard — which needs `&mut Connection` — is unavailable; SAVEPOINT
//!   / RELEASE / ROLLBACK TO on the same connection is the equivalent
//!   mechanism and is what the atomicity tests exercise.)
//! * Provenance (S-01) on every record from the start: `origin_system`,
//!   `origin_instance`, `external_id`, `ownership`. All Step 2 records
//!   are Molecule-owned (`ownership = "molecule"`); an external-owned
//!   mirror row is refused any write, naming the owner system.
//! * Attachments are metadata only (S-05): an external reference/URL,
//!   name, size, content hash — never file contents, never bulk
//!   download, never in outbox payloads.
//! * No SLA evaluation engine/scheduler (Step 4): SLA targets, due
//!   dates, and breach flags are stored as data only. `slaPolicyId`
//!   must be null in Step 2 because no SLA policies exist yet; a
//!   non-null value is refused rather than dangling.
//! * No secrets in events, logs, or audit: event payloads carry ids,
//!   states, codes, and reasons — never free-text bodies (title is
//!   included; description / comment bodies / resolution notes are
//!   NOT, and are fetched via an authorized `itsm.incident.get`).

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::{
    crypto,
    engine::{now_str, Engine, SessionCtx},
    error::ApiError,
};

// ---------------------------------------------------------------------------
// Domain constants (domain model §1.3, §1.4, §1.5; field dictionary §2)
// ---------------------------------------------------------------------------

/// Managed incident categories (domain model §1.3). Not free text.
pub const CATEGORIES: &[&str] = &[
    "network.device-down",
    "network.link-down",
    "network.latency-loss",
    "network.vpn",
    "network.wireless",
    "network.dns-dhcp",
    "network.aaa-auth",
    "network.firewall",
    "network.routing-switching",
    "network.capacity",
    "service.application",
    "service.security-event",
    "other",
];

/// Resolution codes (domain model §1.5). Closed list, no free text.
pub const RESOLUTION_CODES: &[&str] = &[
    "fixed",
    "fixed-by-change",
    "workaround-applied",
    "duplicate",
    "not-an-incident",
    "resolved-by-requester",
    "vendor-fix",
    "no-fault-found",
    "known-error",
];

/// Pending reasons (domain model §1.2). `awaiting-change` additionally
/// requires a linked change record — which cannot exist in Step 2, so
/// it is refused with an explanation until Step 3.
pub const PENDING_REASONS: &[&str] = &[
    "awaiting-requester",
    "awaiting-vendor",
    "awaiting-change",
    "awaiting-maintenance",
];

/// Resolution codes allowed when resolving straight from `new` or
/// `triaged` without any diagnosis having happened (§1.2).
pub const EARLY_RESOLUTION_CODES: &[&str] =
    &["duplicate", "not-an-incident", "resolved-by-requester"];

/// Incident link types (field dictionary §9). `duplicate-of` and
/// `related-to` only; `child-of` is represented by the
/// `parentIncidentId` column, not by a link row.
pub const LINK_TYPES: &[&str] = &["duplicate-of", "related-to"];

/// Record types that may carry custom-field definitions (Step 4).
pub const CUSTOM_FIELD_RECORD_TYPES: &[&str] = &[
    "incident",
    "change",
    "problem",
    "request",
    "ci",
    "catalog",
    "knowledge",
];

/// Custom-field types (D-06). Step 2 shipped five; Step 4 adds the
/// network types the CMDB genuinely needs (ip-address, subnet,
/// mac-address, hostname, ci-reference) plus user-reference,
/// record-reference, duration, url, email, textarea, multi-choice,
/// decimal, integer, datetime. Still deferred: computed (no formula
/// language agreed), attachment (metadata store exists per record),
/// secret-reference (needs secret-store read integration).
pub const CUSTOM_FIELD_TYPES: &[&str] = &[
    "text",
    "textarea",
    "number",
    "integer",
    "decimal",
    "date",
    "datetime",
    "enum",
    "multi-choice",
    "boolean",
    "duration",
    "url",
    "email",
    "ip-address",
    "subnet",
    "mac-address",
    "hostname",
    "ci-reference",
    "user-reference",
    "record-reference",
];

/// Incident event types emitted to the outbox (event catalogue §3).
/// `itsm.incident.cancelled`, `itsm.incident.major_cleared`,
/// `itsm.incident.comment_added`, `itsm.incident.linked`, and
/// `itsm.incident.deleted` are catalogue-consistent additions to the
/// nine events named in the Step 2 commission, so that every Step 2
/// mutation has a corresponding event.
pub const EVENT_CREATED: &str = "itsm.incident.created";
pub const EVENT_UPDATED: &str = "itsm.incident.updated";
pub const EVENT_ASSIGNED: &str = "itsm.incident.assigned";
pub const EVENT_PRIORITY_CHANGED: &str = "itsm.incident.priority_changed";
pub const EVENT_STATUS_CHANGED: &str = "itsm.incident.status_changed";
pub const EVENT_ESCALATED: &str = "itsm.incident.escalated";
pub const EVENT_MAJOR_DECLARED: &str = "itsm.incident.major_declared";
pub const EVENT_MAJOR_CLEARED: &str = "itsm.incident.major_cleared";
pub const EVENT_RESOLVED: &str = "itsm.incident.resolved";
pub const EVENT_CLOSED: &str = "itsm.incident.closed";
pub const EVENT_REOPENED: &str = "itsm.incident.reopened";
pub const EVENT_CANCELLED: &str = "itsm.incident.cancelled";
pub const EVENT_COMMENT_ADDED: &str = "itsm.incident.comment_added";
pub const EVENT_LINKED: &str = "itsm.incident.linked";
pub const EVENT_DELETED: &str = "itsm.incident.deleted";

/// Permissions (D-01 minimal additive set; see the permission matrix
/// note). `itsm.change:approve` is NOT seeded here — changes are
/// Step 3, and the Approver role therefore holds no ITSM permission
/// in Step 2 (it cannot read or write incidents).
pub const PERM_INCIDENT_READ: &str = "itsm.incident:read";
pub const PERM_INCIDENT_WRITE: &str = "itsm.incident:write";
/// Step 4 permissions (D-01 minimal additive set; assignment in the
/// permission matrix note, Step 4 section).
pub const PERM_PROBLEM_READ: &str = "itsm.problem:read";
pub const PERM_PROBLEM_WRITE: &str = "itsm.problem:write";
pub const PERM_REQUEST_READ: &str = "itsm.request:read";
pub const PERM_REQUEST_WRITE: &str = "itsm.request:write";
pub const PERM_CMDB_READ: &str = "itsm.cmdb:read";
pub const PERM_CMDB_WRITE: &str = "itsm.cmdb:write";
pub const PERM_CATALOG_READ: &str = "itsm.catalog:read";
pub const PERM_CATALOG_WRITE: &str = "itsm.catalog:write";
pub const PERM_SLA_READ: &str = "itsm.sla:read";
pub const PERM_SLA_MANAGE: &str = "itsm.sla:manage";
pub const PERM_KNOWLEDGE_READ: &str = "itsm.knowledge:read";
pub const PERM_KNOWLEDGE_WRITE: &str = "itsm.knowledge:write";
pub const PERM_APPROVAL_READ: &str = "itsm.approval:read";
pub const PERM_APPROVAL_DECIDE: &str = "itsm.approval:decide";
pub const PERM_CUSTOM_FIELDS_MANAGE: &str = "itsm.custom-fields:manage";
pub const PERM_RECORD_DELETE: &str = "itsm.record:delete";

/// Canonical field names (camelCase) that a custom-field key may never
/// collide with (custom-fields doc §3: the canonical namespace is
/// reserved). Compared lower-cased.
const RESERVED_KEYS: &[&str] = &[
    "id",
    "number",
    "version",
    "recordtype",
    "title",
    "description",
    "category",
    "subcategory",
    "service",
    "configurationitemid",
    "impact",
    "urgency",
    "priority",
    "priorityoverride",
    "priorityoverrideby",
    "priorityoverridereason",
    "reporterid",
    "reportedforid",
    "assigneeid",
    "assignmentgroup",
    "watchers",
    "lifecyclestate",
    "approvalstate",
    "executionstate",
    "verificationstate",
    "syncstate",
    "resolutioncode",
    "resolutionnotes",
    "duplicateofid",
    "workstartedat",
    "firstresponseat",
    "resolvedat",
    "closedat",
    "cancelledreason",
    "reopencount",
    "majorincident",
    "majorincidentmanagerid",
    "parentincidentid",
    "linkedproblemid",
    "linkedchangeids",
    "linkedincidentids",
    "linkedknowledgeids",
    "slapolicyid",
    "responsedueat",
    "resolutiondueat",
    "responsebreached",
    "resolutionbreached",
    "slapaused",
    "totalpausedminutes",
    "pendingreason",
    "tags",
    "source",
    "externalid",
    "originsystem",
    "origininstance",
    "ownership",
    "createdby",
    "createdat",
    "updatedby",
    "updatedat",
    "deletedat",
    "deletedby",
    "customfields",
];

/// Max attachment size per file (field dictionary §9 recommendation).
pub const MAX_ATTACHMENT_BYTES: i64 = 25 * 1024 * 1024;

// ---------------------------------------------------------------------------
// State machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncidentState {
    New,
    Triaged,
    InProgress,
    Pending,
    Resolved,
    Closed,
    Cancelled,
}

impl IncidentState {
    pub fn as_str(self) -> &'static str {
        match self {
            IncidentState::New => "new",
            IncidentState::Triaged => "triaged",
            IncidentState::InProgress => "in-progress",
            IncidentState::Pending => "pending",
            IncidentState::Resolved => "resolved",
            IncidentState::Closed => "closed",
            IncidentState::Cancelled => "cancelled",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "new" => Some(IncidentState::New),
            "triaged" => Some(IncidentState::Triaged),
            "in-progress" => Some(IncidentState::InProgress),
            "pending" => Some(IncidentState::Pending),
            "resolved" => Some(IncidentState::Resolved),
            "closed" => Some(IncidentState::Closed),
            "cancelled" => Some(IncidentState::Cancelled),
            _ => None,
        }
    }

    #[allow(dead_code)] // Part of the domain API; used by tests and future steps.
    pub fn is_terminal(self) -> bool {
        matches!(self, IncidentState::Closed | IncidentState::Cancelled)
    }

    /// Legal next states from this state (domain model §1.2).
    pub fn allowed_next(self) -> &'static [IncidentState] {
        match self {
            IncidentState::New => &[
                IncidentState::Triaged,
                IncidentState::Resolved,
                IncidentState::Cancelled,
            ],
            IncidentState::Triaged => &[
                IncidentState::InProgress,
                IncidentState::Resolved,
                IncidentState::Cancelled,
            ],
            IncidentState::InProgress => &[
                IncidentState::Pending,
                IncidentState::Resolved,
                IncidentState::Cancelled,
            ],
            IncidentState::Pending => &[
                IncidentState::InProgress,
                IncidentState::Resolved,
                IncidentState::Cancelled,
            ],
            IncidentState::Resolved => &[
                IncidentState::Closed,
                IncidentState::InProgress,
                IncidentState::Cancelled,
            ],
            IncidentState::Closed => &[IncidentState::New],
            IncidentState::Cancelled => &[],
        }
    }

    /// True when this move is a reopen (reopen count increments).
    pub fn is_reopen(from: IncidentState, to: IncidentState) -> bool {
        matches!(
            (from, to),
            (IncidentState::Resolved, IncidentState::InProgress)
                | (IncidentState::Closed, IncidentState::New)
        )
    }
}

/// Priority derived from impact × urgency (domain model §1.4 matrix).
/// Impact and urgency are 1–4; anything else is a validation error.
pub fn derive_priority(impact: i64, urgency: i64) -> Result<&'static str, ApiError> {
    if !(1..=4).contains(&impact) || !(1..=4).contains(&urgency) {
        return Err(ApiError::validation("impact and urgency must each be 1-4"));
    }
    Ok(match (impact, urgency) {
        (1, 1) | (1, 2) | (2, 1) => "P1",
        (1, 3) | (2, 2) | (3, 1) => "P2",
        (1, 4) | (2, 3) | (3, 2) | (4, 1) => "P3",
        (2, 4) | (3, 3) | (4, 2) => "P4",
        _ => "P5",
    })
}

/// Priority ordering: lower number = higher priority. `None` means the
/// priority string is not a known P1–P5 value.
pub fn priority_rank(p: &str) -> Option<u8> {
    match p {
        "P1" => Some(1),
        "P2" => Some(2),
        "P3" => Some(3),
        "P4" => Some(4),
        "P5" => Some(5),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Small parameter / validation helpers (mirrors handlers.rs conventions)
// ---------------------------------------------------------------------------

pub(crate) fn p_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::validation(format!("Missing or empty parameter: {key}")))
}

pub(crate) fn p_opt_str<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(|v| v.as_str())
}

pub(crate) fn p_opt_i64(params: &Value, key: &str) -> Option<i64> {
    params.get(key).and_then(|v| v.as_i64())
}

pub(crate) fn p_bool(params: &Value, key: &str, default: bool) -> bool {
    params.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

/// A nullable-string parameter: absent = unchanged, null = clear,
/// string = set. Returns `Ok(None)` only when the key is absent.
pub(crate) fn p_nullable_str(
    params: &Value,
    key: &str,
) -> Result<Option<Option<String>>, ApiError> {
    match params.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.clone()))),
        Some(_) => Err(ApiError::validation(format!(
            "Parameter {key} must be a string or null"
        ))),
    }
}

pub(crate) fn valid_text(s: &str, field: &str, max_len: usize) -> Result<String, ApiError> {
    let t = s.trim();
    if t.is_empty() {
        return Err(ApiError::validation(format!("{field} must not be empty")));
    }
    if t.chars().count() > max_len {
        return Err(ApiError::validation(format!(
            "{field} must be at most {max_len} characters"
        )));
    }
    // Control characters are rejected — except line breaks and tabs,
    // which multi-line text legitimately contains (knowledge bodies,
    // incident descriptions, change plans). A knowledge body that
    // cannot contain a newline is unusable, and the Step 4
    // known-error draft builder emits one.
    if t.chars()
        .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
    {
        return Err(ApiError::validation(format!(
            "{field} must not contain control characters (line breaks and tabs are allowed)"
        )));
    }
    Ok(t.to_string())
}

pub(crate) fn is_valid_date(s: &str) -> bool {
    if s.len() != 10 {
        return false;
    }
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

pub(crate) fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------
// Savepoint transactions (see module docs: handlers hold &Engine)
// ---------------------------------------------------------------------------

fn tx_begin(conn: &Connection) -> Result<(), ApiError> {
    conn.execute_batch("SAVEPOINT itsm_txn")
        .map_err(ApiError::from)
}

fn tx_commit(conn: &Connection) -> Result<(), ApiError> {
    conn.execute_batch("RELEASE SAVEPOINT itsm_txn")
        .map_err(ApiError::from)
}

fn tx_rollback(conn: &Connection) {
    let _ = conn.execute_batch("ROLLBACK TO SAVEPOINT itsm_txn; RELEASE SAVEPOINT itsm_txn");
}

/// Run `f` inside a savepoint; on error everything rolls back.
pub(crate) fn in_tx<T, F: FnOnce(&Engine) -> Result<T, ApiError>>(
    engine: &Engine,
    f: F,
) -> Result<T, ApiError> {
    tx_begin(&engine.conn)?;
    match f(engine) {
        Ok(v) => {
            tx_commit(&engine.conn)?;
            Ok(v)
        }
        Err(e) => {
            tx_rollback(&engine.conn);
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// Outbox (versioned event envelope, event architecture doc §4)
// ---------------------------------------------------------------------------

/// Insert one outbox event inside the caller's transaction. Returns the
/// `event_id`. The envelope follows the architecture doc §4: snake_case
/// wire names, `event_version` 1 per event type, `aggregate_sequence`
/// starting at 1 per aggregate and incrementing by exactly 1, assigned
/// inside the same transaction as the domain write. `entity_type` is
/// the aggregate family (`incident` for Step 2, `change` for Step 3);
/// the Step 2 wrapper below keeps the incident call sites unchanged.
///
/// Step 5 (fail-closed emission): the event type must be registered in
/// `event_schemas` at v1 (an unknown/future version is refused, never
/// silently accepted); the payload must pass the per-event-type
/// allow-list in `crate::events` (only declared fields are emitted);
/// any secret-named key in the payload is refused at emission time
/// (never stripped silently); payloads are capped at 256 KiB. The
/// envelope carries the stored `source` / `workspace` / `schema_id`
/// (migration v7 backfills existing rows in place).
#[allow(clippy::too_many_arguments)]
pub(crate) fn enqueue_event_for(
    conn: &Connection,
    instance_id: &str,
    entity_type: &str,
    event_type: &str,
    entity_id: &str,
    aggregate_id: &str,
    actor: &SessionCtx,
    correlation_id: Option<&str>,
    causation_id: Option<&str>,
    payload: Value,
) -> Result<String, ApiError> {
    let actor_json = json!({
        "type": "user",
        "id": actor.username,
        "roles": actor.roles,
    });
    enqueue_event_for_actor(
        conn,
        instance_id,
        entity_type,
        event_type,
        entity_id,
        aggregate_id,
        actor_json,
        correlation_id,
        causation_id,
        payload,
    )
}

/// Same as [`enqueue_event_for`] but with an explicit actor JSON
/// object, for emitters that have no session: AAA login attempts (the
/// actor is the attempted username), the ECA service identity
/// (`system:eca`), and other service actors. `actor_json` must carry
/// `type` / `id` (and `roles` when known); it is stored verbatim.
#[allow(clippy::too_many_arguments)]
pub(crate) fn enqueue_event_for_actor(
    conn: &Connection,
    instance_id: &str,
    entity_type: &str,
    event_type: &str,
    entity_id: &str,
    aggregate_id: &str,
    actor_json: Value,
    correlation_id: Option<&str>,
    causation_id: Option<&str>,
    payload: Value,
) -> Result<String, ApiError> {
    enqueue_event_for_actor_with_envelope(
        conn,
        instance_id,
        entity_type,
        event_type,
        entity_id,
        aggregate_id,
        actor_json,
        correlation_id,
        causation_id,
        payload,
        None,
        None,
        None,
    )
}

/// Like [`enqueue_event_for_actor`] but also accepts the three
/// Kafka-expansion envelope fields (migration v17, all nullable).
/// Every field is optional and defaults to `None` (stored NULL):
/// `trace_id` is an observability trace correlation, `idempotency_key`
/// a stable deduplication key for external requests/retries, and
/// `data_classification` the export-policy label. Existing callers
/// keep passing nothing — no emitter is required to set them, and
/// old rows read back as `None`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn enqueue_event_for_actor_with_envelope(
    conn: &Connection,
    instance_id: &str,
    entity_type: &str,
    event_type: &str,
    entity_id: &str,
    aggregate_id: &str,
    actor_json: Value,
    correlation_id: Option<&str>,
    causation_id: Option<&str>,
    payload: Value,
    trace_id: Option<&str>,
    idempotency_key: Option<&str>,
    data_classification: Option<&str>,
) -> Result<String, ApiError> {
    // Docker adapter #35 (D6): outbox emission is an ordinary
    // persistent write; refused while gated at the persistence
    // helper so no internal caller can bypass dispatch.
    if crate::docker_gate::thread_gate_active() {
        return Err(ApiError::maintenance_mode(
            "Event emission refused while the engine is gated for a self-update",
        ));
    }
    // Registry lookup, fail-closed: an event type with no v1 row in
    // `event_schemas` is refused. (Pre-v7 databases cannot reach this
    // code — Engine::open runs migrations first.)
    let registered: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM event_schemas WHERE event_type = ?1 AND version = 1",
            params![event_type],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if registered == 0 {
        return Err(ApiError::validation(format!(
            "Unknown event type '{event_type}': not registered in the event schema registry (refused, never silently accepted)"
        )));
    }
    crate::events::validate_payload(event_type, &payload)?;
    let event_id = format!("evt_{}", crypto::new_uuid());
    let seq: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(aggregate_sequence), 0) + 1 FROM itsm_outbox WHERE entity_id = ?1",
            params![entity_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let corr = correlation_id
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("corr_{}", crypto::new_uuid()));
    let schema_id = format!("{event_type}/v1");
    let now = now_str();
    conn.execute(
        "INSERT INTO itsm_outbox(event_id, event_type, event_version, occurred_at, producer, source, workspace, schema_id, entity_type, entity_id, aggregate_id, actor_json, correlation_id, causation_id, aggregate_sequence, payload_json, status, attempts, created_at, trace_id, idempotency_key, data_classification) VALUES (?1, ?2, 1, ?3, 'molecule-engine', 'molecule', 'default', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'pending', 0, ?3, ?13, ?14, ?15)",
        params![
            event_id,
            event_type,
            now,
            schema_id,
            entity_type,
            entity_id,
            aggregate_id,
            actor_json.to_string(),
            corr,
            causation_id,
            seq,
            payload.to_string(),
            trace_id,
            idempotency_key,
            data_classification,
        ],
    )
    .map_err(ApiError::from)?;
    let _ = instance_id;
    Ok(event_id)
}

#[allow(clippy::too_many_arguments)]
fn enqueue_event(
    conn: &Connection,
    instance_id: &str,
    event_type: &str,
    entity_id: &str,
    aggregate_id: &str,
    actor: &SessionCtx,
    correlation_id: Option<&str>,
    causation_id: Option<&str>,
    payload: Value,
) -> Result<String, ApiError> {
    enqueue_event_for(
        conn,
        instance_id,
        "incident",
        event_type,
        entity_id,
        aggregate_id,
        actor,
        correlation_id,
        causation_id,
        payload,
    )
}

/// Change outbox events (Step 3): same envelope, entity_type `change`.
fn enqueue_change_event(
    conn: &Connection,
    instance_id: &str,
    event_type: &str,
    entity_id: &str,
    actor: &SessionCtx,
    correlation_id: Option<&str>,
    payload: Value,
) -> Result<String, ApiError> {
    enqueue_event_for(
        conn,
        instance_id,
        "change",
        event_type,
        entity_id,
        entity_id,
        actor,
        correlation_id,
        None,
        payload,
    )
}

pub(crate) fn correlation_from(params: &Value) -> Option<String> {
    p_opt_str(params, "correlationId").map(|s| s.to_string())
}

// ---------------------------------------------------------------------------
// Incident row
// ---------------------------------------------------------------------------

const INCIDENT_COLS: &str = "id, number, version, title, description, category, subcategory, service, configuration_item_id, impact, urgency, priority, priority_override, priority_override_by, priority_override_reason, reporter_id, reported_for_id, assignee_id, assignment_group, lifecycle_state, approval_state, execution_state, verification_state, sync_state_json, resolution_code, resolution_notes, duplicate_of_id, work_started_at, first_response_at, resolved_at, closed_at, cancelled_reason, reopen_count, major_incident, major_incident_manager_id, parent_incident_id, linked_problem_id, sla_policy_id, response_due_at, resolution_due_at, response_breached, resolution_breached, sla_paused, total_paused_minutes, pending_reason, tags_json, source, external_id, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at, deleted_at, deleted_by";

#[derive(Debug, Clone)]
pub struct IncidentRow {
    pub id: String,
    pub number: String,
    pub version: i64,
    pub title: String,
    pub description: String,
    pub category: String,
    pub subcategory: Option<String>,
    pub service: Option<String>,
    pub configuration_item_id: Option<String>,
    pub impact: i64,
    pub urgency: i64,
    pub priority: String,
    pub priority_override: Option<String>,
    pub priority_override_by: Option<String>,
    pub priority_override_reason: Option<String>,
    pub reporter_id: String,
    pub reported_for_id: Option<String>,
    pub assignee_id: Option<String>,
    pub assignment_group: Option<String>,
    pub lifecycle_state: String,
    pub approval_state: String,
    pub execution_state: String,
    pub verification_state: String,
    pub sync_state_json: String,
    pub resolution_code: Option<String>,
    pub resolution_notes: Option<String>,
    pub duplicate_of_id: Option<String>,
    pub work_started_at: Option<String>,
    pub first_response_at: Option<String>,
    pub resolved_at: Option<String>,
    pub closed_at: Option<String>,
    pub cancelled_reason: Option<String>,
    pub reopen_count: i64,
    pub major_incident: bool,
    pub major_incident_manager_id: Option<String>,
    pub parent_incident_id: Option<String>,
    pub linked_problem_id: Option<String>,
    pub sla_policy_id: Option<String>,
    pub response_due_at: Option<String>,
    pub resolution_due_at: Option<String>,
    pub response_breached: bool,
    pub resolution_breached: bool,
    pub sla_paused: bool,
    pub total_paused_minutes: i64,
    pub pending_reason: Option<String>,
    pub tags_json: String,
    pub source: String,
    pub external_id: Option<String>,
    pub origin_system: String,
    pub origin_instance: String,
    pub ownership: String,
    pub created_by: String,
    pub created_at: String,
    pub updated_by: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
    pub deleted_by: Option<String>,
}

impl IncidentRow {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            number: r.get(1)?,
            version: r.get(2)?,
            title: r.get(3)?,
            description: r.get(4)?,
            category: r.get(5)?,
            subcategory: r.get(6)?,
            service: r.get(7)?,
            configuration_item_id: r.get(8)?,
            impact: r.get(9)?,
            urgency: r.get(10)?,
            priority: r.get(11)?,
            priority_override: r.get(12)?,
            priority_override_by: r.get(13)?,
            priority_override_reason: r.get(14)?,
            reporter_id: r.get(15)?,
            reported_for_id: r.get(16)?,
            assignee_id: r.get(17)?,
            assignment_group: r.get(18)?,
            lifecycle_state: r.get(19)?,
            approval_state: r.get(20)?,
            execution_state: r.get(21)?,
            verification_state: r.get(22)?,
            sync_state_json: r.get(23)?,
            resolution_code: r.get(24)?,
            resolution_notes: r.get(25)?,
            duplicate_of_id: r.get(26)?,
            work_started_at: r.get(27)?,
            first_response_at: r.get(28)?,
            resolved_at: r.get(29)?,
            closed_at: r.get(30)?,
            cancelled_reason: r.get(31)?,
            reopen_count: r.get(32)?,
            major_incident: r.get::<_, i64>(33)? != 0,
            major_incident_manager_id: r.get(34)?,
            parent_incident_id: r.get(35)?,
            linked_problem_id: r.get(36)?,
            sla_policy_id: r.get(37)?,
            response_due_at: r.get(38)?,
            resolution_due_at: r.get(39)?,
            response_breached: r.get::<_, i64>(40)? != 0,
            resolution_breached: r.get::<_, i64>(41)? != 0,
            sla_paused: r.get::<_, i64>(42)? != 0,
            total_paused_minutes: r.get(43)?,
            pending_reason: r.get(44)?,
            tags_json: r.get(45)?,
            source: r.get(46)?,
            external_id: r.get(47)?,
            origin_system: r.get(48)?,
            origin_instance: r.get(49)?,
            ownership: r.get(50)?,
            created_by: r.get(51)?,
            created_at: r.get(52)?,
            updated_by: r.get(53)?,
            updated_at: r.get(54)?,
            deleted_at: r.get(55)?,
            deleted_by: r.get(56)?,
        })
    }

    pub fn state(&self) -> IncidentState {
        IncidentState::from_str(&self.lifecycle_state).unwrap_or(IncidentState::New)
    }

    /// Effective priority: the override when one is set, else derived.
    pub fn effective_priority(&self) -> &str {
        self.priority_override.as_deref().unwrap_or(&self.priority)
    }

    pub fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }
}

/// Load an incident by id or by number. `include_deleted` controls
/// whether soft-deleted rows are visible at all.
pub(crate) fn load_incident(
    conn: &Connection,
    id_or_number: &str,
    include_deleted: bool,
) -> Result<IncidentRow, ApiError> {
    let sql = format!("SELECT {INCIDENT_COLS} FROM itsm_incidents WHERE id = ?1 OR number = ?1");
    let row = conn
        .query_row(&sql, params![id_or_number], IncidentRow::from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Incident not found: {id_or_number}")))?;
    if row.is_deleted() && !include_deleted {
        return Err(ApiError::validation(format!(
            "Incident not found: {id_or_number}"
        )));
    }
    Ok(row)
}

/// S-01: an external-owned mirror is read-only for every role,
/// including Admin, until ownership is declared. The refusal names
/// the owner system and instance.
fn check_molecule_owned(row: &IncidentRow) -> Result<(), ApiError> {
    if row.ownership != "molecule" {
        return Err(ApiError::denied(format!(
            "Incident {} is owned by external system '{}' (instance '{}') and is a read-only mirror; Molecule edits are disabled until ownership is declared",
            row.number, row.origin_system, row.origin_instance
        )));
    }
    Ok(())
}

/// Optimistic concurrency (domain model common rule 4): update calls
/// must pass the version read or receive CONFLICT.
fn check_version(row: &IncidentRow, params: &Value) -> Result<(), ApiError> {
    let want = params
        .get("version")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| {
            ApiError::validation(
                "Parameter version is required (optimistic concurrency: pass the version you read)",
            )
        })?;
    if want != row.version {
        return Err(ApiError::new(
            crate::error::ErrorCode::Conflict,
            format!(
                "Version conflict: incident {} is at version {}, caller passed {want}; re-read and retry",
                row.number, row.version
            ),
        ));
    }
    Ok(())
}

pub(crate) fn user_exists(conn: &Connection, username: &str) -> Result<bool, ApiError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM users WHERE username = ?1",
            params![username],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(n > 0)
}

/// Field dictionary §2: an assignee must be an existing, non-suspended
/// user holding incident-write permission.
fn validate_assignee(engine: &Engine, username: &str) -> Result<(), ApiError> {
    let user = engine
        .get_user(username)
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Assignee not found: {username}")))?;
    if user.status != "active" {
        return Err(ApiError::validation(format!(
            "Assignee {username} is not active (status: {})",
            user.status
        )));
    }
    let perms = engine
        .permissions_for_roles(&user.roles)
        .map_err(ApiError::from)?;
    if !perms.iter().any(|p| p == PERM_INCIDENT_WRITE) {
        return Err(ApiError::validation(format!(
            "Assignee {username} does not hold {PERM_INCIDENT_WRITE}"
        )));
    }
    Ok(())
}

fn validate_reported_user(engine: &Engine, username: &str) -> Result<(), ApiError> {
    if !user_exists(&engine.conn, username)? {
        return Err(ApiError::validation(format!("User not found: {username}")));
    }
    Ok(())
}

/// Refuse caller-supplied derived state values (field dictionary
/// §11.1: refuse for approval/execution/verification state — those
/// protect the five-state separation). `id` / `number` are NOT in this
/// list: they are the lookup keys for update/transition methods.
/// Create methods refuse them separately (the engine assigns them).
fn refuse_derived_state_fields(params: &Value) -> Result<(), ApiError> {
    for key in ["approvalState", "executionState", "verificationState"] {
        if params.get(key).is_some() {
            return Err(ApiError::validation(format!(
                "{key} is engine-managed and cannot be set by a caller (approval, execution and verification are separate states)"
            )));
        }
    }
    for key in ["createdAt", "priority", "responseDueAt", "resolutionDueAt"] {
        if params.get(key).is_some() {
            return Err(ApiError::validation(format!(
                "{key} is engine-managed and cannot be supplied by a caller"
            )));
        }
    }
    Ok(())
}

fn parse_tags(params: &Value) -> Result<Vec<String>, ApiError> {
    let Some(v) = params.get("tags") else {
        return Ok(Vec::new());
    };
    let arr = v
        .as_array()
        .ok_or_else(|| ApiError::validation("tags must be an array of strings"))?;
    if arr.len() > 20 {
        return Err(ApiError::validation("tags: at most 20 tags"));
    }
    let mut out: Vec<String> = Vec::new();
    for t in arr {
        let s = t
            .as_str()
            .ok_or_else(|| ApiError::validation("tags must be strings"))?;
        let s = valid_text(s, "tag", 50)?;
        if !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

/// Next human-readable incident number, from a per-type sequence that
/// is never reused (domain model common rule 1). Called inside the
/// caller's transaction so the number and the row commit together.
pub(crate) fn next_incident_number(conn: &Connection) -> Result<String, ApiError> {
    let cur: Option<String> =
        Engine::get_setting(conn, "itsm_seq_incident").map_err(ApiError::from)?;
    let next = cur
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| ApiError::unknown("Incident number sequence exhausted"))?;
    Engine::set_setting(conn, "itsm_seq_incident", &next.to_string()).map_err(ApiError::from)?;
    Ok(format!("INC-{next:06}"))
}

fn add_activity(
    conn: &Connection,
    incident_id: &str,
    kind: &str,
    actor: &str,
    body: &str,
    visibility: &str,
) -> Result<String, ApiError> {
    let id = crypto::new_uuid();
    conn.execute(
        "INSERT INTO itsm_incident_activities(id, incident_id, kind, actor, body, visibility, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![id, incident_id, kind, actor, body, visibility, now_str()],
    )
    .map_err(ApiError::from)?;
    Ok(id)
}

/// Bump version + updated stamps after a mutation of the aggregate.
fn bump_version(conn: &Connection, row: &IncidentRow, actor: &str) -> Result<(), ApiError> {
    conn.execute(
        "UPDATE itsm_incidents SET version = version + 1, updated_by = ?1, updated_at = ?2 WHERE id = ?3",
        params![actor, now_str(), row.id],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

fn set_first_response_if_unset(conn: &Connection, row: &IncidentRow) -> Result<(), ApiError> {
    if row.first_response_at.is_none() {
        conn.execute(
            "UPDATE itsm_incidents SET first_response_at = ?1 WHERE id = ?2",
            params![now_str(), row.id],
        )
        .map_err(ApiError::from)?;
    }
    Ok(())
}

fn watchers_of(conn: &Connection, incident_id: &str) -> Result<Vec<String>, ApiError> {
    let mut stmt = conn
        .prepare("SELECT user_id FROM itsm_incident_watchers WHERE incident_id = ?1 ORDER BY added_at ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![incident_id], |r| r.get::<_, String>(0))
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(out)
}

fn outgoing_links_of(conn: &Connection, incident_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, to_incident_id, link_type, created_by, created_at FROM itsm_incident_links WHERE from_incident_id = ?1 ORDER BY created_at ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![incident_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, to_id, link_type, created_by, created_at) = row.map_err(ApiError::from)?;
        let to_number: Option<String> = conn
            .query_row(
                "SELECT number FROM itsm_incidents WHERE id = ?1",
                params![to_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        out.push(json!({
            "id": id,
            "toIncidentId": to_id,
            "toIncidentNumber": to_number,
            "linkType": link_type,
            "createdBy": created_by,
            "createdAt": created_at,
        }));
    }
    Ok(out)
}

struct CustomFieldValueOut {
    key: String,
    value: Value,
    definition_version: i64,
    option_retired: bool,
}

fn custom_field_values_of(
    conn: &Connection,
    record_id: &str,
) -> Result<Vec<CustomFieldValueOut>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT d.key, d.field_type, d.options_json, d.status, v.value_json, v.definition_version FROM itsm_custom_field_values v JOIN itsm_custom_field_defs d ON d.id = v.definition_id WHERE v.record_type = 'incident' AND v.record_id = ?1 ORDER BY d.key ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![record_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (key, field_type, options_json, _status, value_json, def_version) =
            row.map_err(ApiError::from)?;
        let value: Value = serde_json::from_str(&value_json).unwrap_or(Value::Null);
        // Values validated against an older definition version whose
        // enum option has since been retired are kept and flagged,
        // never deleted or coerced (data-model note §3.3).
        let mut option_retired = false;
        if field_type == "enum" {
            if let Some(s) = value.as_str() {
                let options: Vec<String> = serde_json::from_str(&options_json).unwrap_or_default();
                if !options.contains(&s.to_string()) {
                    option_retired = true;
                }
            }
        }
        out.push(CustomFieldValueOut {
            key,
            value,
            definition_version: def_version,
            option_retired,
        });
    }
    Ok(out)
}

/// Full incident JSON (camelCase, renderer-facing). Includes watchers,
/// outgoing links, and custom-field values with the definition version
/// each value was validated against.
fn incident_json(engine: &Engine, row: &IncidentRow) -> Result<Value, ApiError> {
    let watchers = watchers_of(&engine.conn, &row.id)?;
    let links = outgoing_links_of(&engine.conn, &row.id)?;
    let linked_incident_ids: Vec<Value> = links
        .iter()
        .filter_map(|l| l.get("toIncidentId").cloned())
        .collect();
    let cf_values = custom_field_values_of(&engine.conn, &row.id)?;
    let mut cf_map = Map::new();
    for v in cf_values {
        cf_map.insert(
            v.key,
            json!({
                "value": v.value,
                "definitionVersion": v.definition_version,
                "optionRetired": v.option_retired,
            }),
        );
    }
    let tags: Vec<String> = serde_json::from_str(&row.tags_json).unwrap_or_default();
    let sync_state: Value = serde_json::from_str(&row.sync_state_json).unwrap_or(json!({}));
    // Built incrementally (not one giant json! literal) to stay under
    // the serde_json macro recursion limit.
    let mut out = Map::new();
    let put = |out: &mut Map<String, Value>, k: &str, v: Value| {
        out.insert(k.to_string(), v);
    };
    put(&mut out, "id", json!(row.id));
    put(&mut out, "number", json!(row.number));
    put(&mut out, "version", json!(row.version));
    put(&mut out, "title", json!(row.title));
    put(&mut out, "description", json!(row.description));
    put(&mut out, "category", json!(row.category));
    put(&mut out, "subcategory", json!(row.subcategory));
    put(&mut out, "service", json!(row.service));
    put(
        &mut out,
        "configurationItemId",
        json!(row.configuration_item_id),
    );
    put(&mut out, "impact", json!(row.impact));
    put(&mut out, "urgency", json!(row.urgency));
    put(&mut out, "priority", json!(row.priority));
    put(
        &mut out,
        "effectivePriority",
        json!(row.effective_priority()),
    );
    put(&mut out, "priorityOverride", json!(row.priority_override));
    put(
        &mut out,
        "priorityOverrideBy",
        json!(row.priority_override_by),
    );
    put(
        &mut out,
        "priorityOverrideReason",
        json!(row.priority_override_reason),
    );
    put(&mut out, "reporterId", json!(row.reporter_id));
    put(&mut out, "reportedForId", json!(row.reported_for_id));
    put(&mut out, "assigneeId", json!(row.assignee_id));
    put(&mut out, "assignmentGroup", json!(row.assignment_group));
    put(&mut out, "watchers", json!(watchers));
    put(&mut out, "lifecycleState", json!(row.lifecycle_state));
    put(&mut out, "approvalState", json!(row.approval_state));
    put(&mut out, "executionState", json!(row.execution_state));
    put(&mut out, "verificationState", json!(row.verification_state));
    put(&mut out, "syncState", sync_state);
    put(&mut out, "resolutionCode", json!(row.resolution_code));
    put(&mut out, "resolutionNotes", json!(row.resolution_notes));
    put(&mut out, "duplicateOfId", json!(row.duplicate_of_id));
    put(&mut out, "workStartedAt", json!(row.work_started_at));
    put(&mut out, "firstResponseAt", json!(row.first_response_at));
    put(&mut out, "resolvedAt", json!(row.resolved_at));
    put(&mut out, "closedAt", json!(row.closed_at));
    put(&mut out, "cancelledReason", json!(row.cancelled_reason));
    put(&mut out, "reopenCount", json!(row.reopen_count));
    put(&mut out, "majorIncident", json!(row.major_incident));
    put(
        &mut out,
        "majorIncidentManagerId",
        json!(row.major_incident_manager_id),
    );
    put(&mut out, "parentIncidentId", json!(row.parent_incident_id));
    put(&mut out, "linkedProblemId", json!(row.linked_problem_id));
    put(&mut out, "linkedIncidentIds", json!(linked_incident_ids));
    put(&mut out, "links", json!(links));
    put(&mut out, "slaPolicyId", json!(row.sla_policy_id));
    put(&mut out, "responseDueAt", json!(row.response_due_at));
    put(&mut out, "resolutionDueAt", json!(row.resolution_due_at));
    put(&mut out, "responseBreached", json!(row.response_breached));
    put(
        &mut out,
        "resolutionBreached",
        json!(row.resolution_breached),
    );
    put(&mut out, "slaPaused", json!(row.sla_paused));
    put(
        &mut out,
        "totalPausedMinutes",
        json!(row.total_paused_minutes),
    );
    put(&mut out, "pendingReason", json!(row.pending_reason));
    // v32 SLA verdict columns; absent on a pre-v32 fixture DB.
    let (sla_status, sla_evaluated_at, sla_pause_started_at): (
        Option<String>,
        Option<String>,
        Option<String>,
    ) = engine
        .conn
        .query_row(
            "SELECT sla_status, sla_evaluated_at, sla_pause_started_at FROM itsm_incidents WHERE id = ?1",
            rusqlite::params![row.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or((None, None, None));
    put(&mut out, "slaStatus", json!(sla_status));
    put(&mut out, "slaEvaluatedAt", json!(sla_evaluated_at));
    put(&mut out, "slaPauseStartedAt", json!(sla_pause_started_at));
    put(&mut out, "tags", json!(tags));
    put(&mut out, "source", json!(row.source));
    put(&mut out, "externalId", json!(row.external_id));
    put(&mut out, "originSystem", json!(row.origin_system));
    put(&mut out, "originInstance", json!(row.origin_instance));
    put(&mut out, "ownership", json!(row.ownership));
    put(&mut out, "createdBy", json!(row.created_by));
    put(&mut out, "createdAt", json!(row.created_at));
    put(&mut out, "updatedBy", json!(row.updated_by));
    put(&mut out, "updatedAt", json!(row.updated_at));
    put(&mut out, "deletedAt", json!(row.deleted_at));
    put(&mut out, "deletedBy", json!(row.deleted_by));
    put(&mut out, "customFields", Value::Object(cf_map));
    Ok(Value::Object(out))
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------

pub fn get_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.incident.get", Some(PERM_INCIDENT_READ))?;
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let include_deleted = p_bool(params, "includeDeleted", false);
    let row = load_incident(&engine.conn, &id_or_number, include_deleted)?;
    incident_json(engine, &row)
}

pub fn list_incidents(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.incident.list", Some(PERM_INCIDENT_READ))?;
    if let Some(s) = p_opt_str(params, "lifecycleState") {
        if IncidentState::from_str(s).is_none() {
            return Err(ApiError::validation(format!("Unknown lifecycleState: {s}")));
        }
    }
    if let Some(s) = p_opt_str(params, "priority") {
        if priority_rank(s).is_none() {
            return Err(ApiError::validation(format!("Unknown priority: {s}")));
        }
    }
    if let Some(s) = p_opt_str(params, "category") {
        if !CATEGORIES.contains(&s) {
            return Err(ApiError::validation(format!("Unknown category: {s}")));
        }
    }
    let limit = p_opt_i64(params, "limit").unwrap_or(50).clamp(1, 200);
    let offset = p_opt_i64(params, "offset").unwrap_or(0).max(0);
    let include_deleted = p_bool(params, "includeDeleted", false);

    let mut where_sql = String::from("1 = 1");
    let mut args: Vec<String> = Vec::new();
    let bind = |where_sql: &mut String, args: &mut Vec<String>, clause: &str, v: &str| {
        where_sql.push_str(" AND ");
        where_sql.push_str(clause);
        args.push(v.to_string());
    };
    if let Some(s) = p_opt_str(params, "lifecycleState") {
        bind(&mut where_sql, &mut args, "lifecycle_state = ?", s);
    }
    if let Some(s) = p_opt_str(params, "priority") {
        bind(
            &mut where_sql,
            &mut args,
            "(priority_override IS NOT NULL AND priority_override = ? OR priority_override IS NULL AND priority = ?)",
            s,
        );
        // The priority filter above needs the value twice; push a second copy.
        args.push(s.to_string());
    }
    if let Some(s) = p_opt_str(params, "category") {
        bind(&mut where_sql, &mut args, "category = ?", s);
    }
    if let Some(s) = p_opt_str(params, "assigneeId") {
        bind(&mut where_sql, &mut args, "assignee_id = ?", s);
    }
    if let Some(v) = params.get("majorIncident").and_then(|v| v.as_bool()) {
        bind(
            &mut where_sql,
            &mut args,
            "major_incident = ?",
            if v { "1" } else { "0" },
        );
    }
    if !include_deleted {
        where_sql.push_str(" AND deleted_at IS NULL");
    }

    let total: i64 = {
        let sql = format!("SELECT COUNT(*) FROM itsm_incidents WHERE {where_sql}");
        let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
        let params_ref: Vec<&dyn rusqlite::types::ToSql> = args
            .iter()
            .map(|a| a as &dyn rusqlite::types::ToSql)
            .collect();
        stmt.query_row(&params_ref[..], |r| r.get(0))
            .map_err(ApiError::from)?
    };
    let sql = format!(
        "SELECT id FROM itsm_incidents WHERE {where_sql} ORDER BY created_at DESC LIMIT {limit} OFFSET {offset}"
    );
    let ids: Vec<String> = {
        let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
        let params_ref: Vec<&dyn rusqlite::types::ToSql> = args
            .iter()
            .map(|a| a as &dyn rusqlite::types::ToSql)
            .collect();
        let rows = stmt
            .query_map(&params_ref[..], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(ApiError::from)?);
        }
        out
    };
    let mut items = Vec::new();
    for id in ids {
        let row = load_incident(&engine.conn, &id, true)?;
        items.push(incident_json(engine, &row)?);
    }
    Ok(json!({"incidents": items, "total": total, "limit": limit, "offset": offset}))
}

pub fn list_activities(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "itsm.incident.listActivities",
        Some(PERM_INCIDENT_READ),
    )?;
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let row = load_incident(&engine.conn, &id_or_number, false)?;
    let limit = p_opt_i64(params, "limit").unwrap_or(100).clamp(1, 500);
    let offset = p_opt_i64(params, "offset").unwrap_or(0).max(0);
    let sql = format!(
        "SELECT id, kind, actor, body, visibility, created_at FROM itsm_incident_activities WHERE incident_id = ?1 ORDER BY created_at ASC, rowid ASC LIMIT {limit} OFFSET {offset}"
    );
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![row.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        let (id, kind, actor, body, visibility, created_at) = r.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "incidentId": row.id, "incidentNumber": row.number,
            "kind": kind, "actor": actor, "body": body,
            "visibility": visibility, "createdAt": created_at,
        }));
    }
    Ok(Value::Array(out))
}

pub fn list_attachments(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "itsm.incident.listAttachments",
        Some(PERM_INCIDENT_READ),
    )?;
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let row = load_incident(&engine.conn, &id_or_number, false)?;
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT id, file_name, size_bytes, content_hash, external_ref, uploaded_by, uploaded_at FROM itsm_incident_attachments WHERE incident_id = ?1 ORDER BY uploaded_at ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![row.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        let (id, file_name, size_bytes, content_hash, external_ref, uploaded_by, uploaded_at) =
            r.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "incidentId": row.id, "incidentNumber": row.number,
            "fileName": file_name, "sizeBytes": size_bytes,
            "contentHash": content_hash, "externalRef": external_ref,
            "uploadedBy": uploaded_by, "uploadedAt": uploaded_at,
        }));
    }
    Ok(Value::Array(out))
}

// ---------------------------------------------------------------------------
// Create
// ---------------------------------------------------------------------------

pub fn create_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.incident.create", Some(PERM_INCIDENT_WRITE))?;
    refuse_derived_state_fields(params)?;
    // The engine assigns id and number; a caller-supplied value would
    // be misleading (field dictionary §11.1).
    if params.get("id").is_some() || params.get("number").is_some() {
        return Err(ApiError::validation(
            "id and number are engine-assigned and cannot be supplied by a caller",
        ));
    }
    let title = valid_text(p_str(params, "title")?, "title", 200)?;
    let description = match p_opt_str(params, "description") {
        Some(d) => {
            if d.chars().count() > 65_536 {
                return Err(ApiError::validation("description must be at most 64 KiB"));
            }
            d.trim().to_string()
        }
        None => String::new(),
    };
    let category = p_str(params, "category")?.to_string();
    if !CATEGORIES.contains(&category.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown category: {category}. Must be one of: {}",
            CATEGORIES.join(", ")
        )));
    }
    let impact = p_opt_i64(params, "impact")
        .ok_or_else(|| ApiError::validation("Missing parameter: impact (1-4)"))?;
    let urgency = p_opt_i64(params, "urgency")
        .ok_or_else(|| ApiError::validation("Missing parameter: urgency (1-4)"))?;
    let priority = derive_priority(impact, urgency)?.to_string();
    let subcategory = p_opt_str(params, "subcategory")
        .map(|s| valid_text(s, "subcategory", 100))
        .transpose()?;
    let service = p_opt_str(params, "service")
        .map(|s| valid_text(s, "service", 100))
        .transpose()?;
    // Step 4: CIs and SLA policies exist, so the references resolve
    // against real records (a dangling reference is refused and the
    // canonical id is stored). The Step 2 refusal is superseded.
    let configuration_item_id = match p_opt_str(params, "configurationItemId") {
        Some(ci) if !ci.is_empty() => Some(resolve_ci_ref(&engine.conn, ci)?),
        _ => None,
    };
    let sla_policy_id = match p_opt_str(params, "slaPolicyId") {
        Some(sla) if !sla.is_empty() => Some(resolve_incident_sla_policy_ref(&engine.conn, sla)?),
        _ => None,
    };
    let source = p_opt_str(params, "source").unwrap_or("api");
    if !matches!(source, "ui" | "api" | "sdk") {
        return Err(ApiError::validation(
            "source must be ui, api, or sdk in Step 2 (adapter/import sources need an adapter, which does not exist yet)",
        ));
    }
    let reported_for = p_opt_str(params, "reportedForId").map(|s| s.to_string());
    if let Some(rf) = &reported_for {
        validate_reported_user(engine, rf)?;
    }
    let assignee = p_opt_str(params, "assigneeId").map(|s| s.to_string());
    if let Some(a) = &assignee {
        validate_assignee(engine, a)?;
    }
    let group = p_opt_str(params, "assignmentGroup")
        .map(|s| valid_text(s, "assignmentGroup", 100))
        .transpose()?;
    let tags = parse_tags(params)?;
    // Custom-field values supplied at creation, validated here.
    let cf_values = match params.get("customFields") {
        None => Vec::new(),
        Some(Value::Object(map)) => {
            let mut out = Vec::new();
            for (key, value) in map {
                let def = load_custom_field_def_by_key(&engine.conn, "incident", key)?
                    .ok_or_else(|| ApiError::validation(format!("Unknown custom field: {key}")))?;
                if def.status != "active" {
                    return Err(ApiError::validation(format!(
                        "Custom field {key} is deprecated and accepts no new values"
                    )));
                }
                let normalized = validate_custom_value(&engine.conn, &def, value)?;
                out.push((def, normalized));
            }
            out
        }
        Some(_) => {
            return Err(ApiError::validation(
                "customFields must be an object of field key to value",
            ));
        }
    };
    // Required custom fields (data-model note §3.3): enforced at create.
    for def in list_custom_field_defs_rows(&engine.conn, "incident", false)? {
        if def.required && !cf_values.iter().any(|(d, _)| d.id == def.id) {
            return Err(ApiError::validation(format!(
                "Required custom field '{}' has no value",
                def.key
            )));
        }
    }

    let created = in_tx(engine, |engine| {
        let conn = &engine.conn;
        let now = now_str();
        let id = crypto::new_uuid();
        let number = next_incident_number(conn)?;
        conn.execute(
            "INSERT INTO itsm_incidents(id, number, version, title, description, category, subcategory, service, configuration_item_id, sla_policy_id, impact, urgency, priority, reporter_id, reported_for_id, assignee_id, assignment_group, lifecycle_state, approval_state, execution_state, verification_state, sync_state_json, reopen_count, major_incident, tags_json, source, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 'new', 'not-required', 'not-applicable', 'not-applicable', '{}', 0, 0, ?17, ?18, 'molecule', ?19, 'molecule', ?13, ?20, ?13, ?20)",
            params![
                id,
                number,
                title,
                description,
                category,
                subcategory,
                service,
                configuration_item_id,
                sla_policy_id,
                impact,
                urgency,
                priority,
                ctx.username,
                reported_for,
                assignee,
                group,
                serde_json::to_string(&tags).unwrap(),
                source,
                engine.instance_id,
                now,
            ],
        )
        .map_err(ApiError::from)?;
        for (def, value) in &cf_values {
            store_custom_field_value(conn, "incident", &id, def, value, &ctx.username)?;
        }
        add_activity(
            conn,
            &id,
            "system",
            &ctx.username,
            "Incident created",
            "internal",
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_CREATED,
            &id,
            &id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({
                "number": number,
                "title": title,
                "priority": priority,
                "category": category,
                "impact": impact,
                "urgency": urgency,
                "reporterId": ctx.username,
                "assigneeId": assignee,
                "assignmentGroup": group,
            }),
        )?;
        Ok(id)
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.create",
        &created,
        "success",
        "",
    );
    let row = load_incident(&engine.conn, &created, false)?;
    incident_json(engine, &row)
}

// ---------------------------------------------------------------------------
// Update (field edits; transitions go through the state machine below)
// ---------------------------------------------------------------------------

pub fn update_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.incident.update", Some(PERM_INCIDENT_WRITE))?;
    refuse_derived_state_fields(params)?;
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let row = load_incident(&engine.conn, &id_or_number, false)?;
    check_molecule_owned(&row)?;
    check_version(&row, params)?;

    // Validate every supplied field before opening the transaction.
    let mut changes: Vec<(String, Value, Value)> = Vec::new(); // (field, old, new)
    let mut new_title = row.title.clone();
    let mut new_description = row.description.clone();
    let mut new_category = row.category.clone();
    let mut new_subcategory = row.subcategory.clone();
    let mut new_service = row.service.clone();
    let mut new_impact = row.impact;
    let mut new_urgency = row.urgency;
    let mut new_reported_for = row.reported_for_id.clone();
    let mut new_assignee = row.assignee_id.clone();
    let mut new_group = row.assignment_group.clone();
    let mut new_parent = row.parent_incident_id.clone();
    let mut new_tags: Vec<String> = serde_json::from_str(&row.tags_json).unwrap_or_default();
    let mut override_change: Option<Option<(String, String)>> = None; // None=unchanged, Some(None)=clear, Some(Some)=set

    if let Some(v) = p_opt_str(params, "title") {
        new_title = valid_text(v, "title", 200)?;
        if new_title != row.title {
            changes.push(("title".into(), json!(row.title), json!(new_title.clone())));
        }
    }
    if let Some(v) = params.get("description").and_then(|v| v.as_str()) {
        if v.chars().count() > 65_536 {
            return Err(ApiError::validation("description must be at most 64 KiB"));
        }
        new_description = v.trim().to_string();
        if new_description != row.description {
            changes.push((
                "description".into(),
                json!(row.description),
                json!(new_description.clone()),
            ));
        }
    }
    if let Some(v) = p_opt_str(params, "category") {
        if !CATEGORIES.contains(&v) {
            return Err(ApiError::validation(format!("Unknown category: {v}")));
        }
        new_category = v.to_string();
        if new_category != row.category {
            changes.push((
                "category".into(),
                json!(row.category),
                json!(new_category.clone()),
            ));
        }
    }
    if let Some(v) = p_nullable_str(params, "subcategory")? {
        new_subcategory = v.map(|s| valid_text(&s, "subcategory", 100)).transpose()?;
        if new_subcategory != row.subcategory {
            changes.push((
                "subcategory".into(),
                json!(row.subcategory),
                json!(new_subcategory.clone()),
            ));
        }
    }
    if let Some(v) = p_nullable_str(params, "service")? {
        new_service = v.map(|s| valid_text(&s, "service", 100)).transpose()?;
        if new_service != row.service {
            changes.push((
                "service".into(),
                json!(row.service),
                json!(new_service.clone()),
            ));
        }
    }
    if let Some(v) = p_opt_i64(params, "impact") {
        if !(1..=4).contains(&v) {
            return Err(ApiError::validation("impact must be 1-4"));
        }
        new_impact = v;
        if new_impact != row.impact {
            changes.push(("impact".into(), json!(row.impact), json!(new_impact)));
        }
    }
    if let Some(v) = p_opt_i64(params, "urgency") {
        if !(1..=4).contains(&v) {
            return Err(ApiError::validation("urgency must be 1-4"));
        }
        new_urgency = v;
        if new_urgency != row.urgency {
            changes.push(("urgency".into(), json!(row.urgency), json!(new_urgency)));
        }
    }
    if let Some(v) = p_nullable_str(params, "reportedForId")? {
        if let Some(u) = &v {
            validate_reported_user(engine, u)?;
        }
        new_reported_for = v;
        if new_reported_for != row.reported_for_id {
            changes.push((
                "reportedForId".into(),
                json!(row.reported_for_id),
                json!(new_reported_for.clone()),
            ));
        }
    }
    if let Some(v) = p_nullable_str(params, "assigneeId")? {
        if let Some(u) = &v {
            validate_assignee(engine, u)?;
        }
        new_assignee = v;
        if new_assignee != row.assignee_id {
            changes.push((
                "assigneeId".into(),
                json!(row.assignee_id),
                json!(new_assignee.clone()),
            ));
        }
    }
    if let Some(v) = p_nullable_str(params, "assignmentGroup")? {
        new_group = v
            .map(|s| valid_text(&s, "assignmentGroup", 100))
            .transpose()?;
        if new_group != row.assignment_group {
            changes.push((
                "assignmentGroup".into(),
                json!(row.assignment_group),
                json!(new_group.clone()),
            ));
        }
    }
    if let Some(v) = p_nullable_str(params, "parentIncidentId")? {
        new_parent = match v {
            Some(pid) => {
                let parent = load_incident(&engine.conn, &pid, false)?;
                if parent.id == row.id {
                    return Err(ApiError::validation("An incident cannot be its own parent"));
                }
                if !parent.major_incident {
                    return Err(ApiError::validation(format!(
                        "Parent incident {} is not a major incident; only major incidents can have child incidents",
                        parent.number
                    )));
                }
                // Cycle check: walk the parent's ancestor chain.
                let mut cursor = parent.parent_incident_id.clone();
                while let Some(pid) = cursor {
                    if pid == row.id {
                        return Err(ApiError::validation(
                            "parentIncidentId would create a parent/child cycle",
                        ));
                    }
                    cursor = engine
                        .conn
                        .query_row(
                            "SELECT parent_incident_id FROM itsm_incidents WHERE id = ?1",
                            params![pid],
                            |r| r.get::<_, Option<String>>(0),
                        )
                        .optional()
                        .map_err(ApiError::from)?
                        .flatten();
                }
                Some(parent.id)
            }
            None => None,
        };
        if new_parent != row.parent_incident_id {
            changes.push((
                "parentIncidentId".into(),
                json!(row.parent_incident_id),
                json!(new_parent.clone()),
            ));
        }
    }
    if params.get("tags").is_some() {
        new_tags = parse_tags(params)?;
        let old_tags: Vec<String> = serde_json::from_str(&row.tags_json).unwrap_or_default();
        if new_tags != old_tags {
            changes.push(("tags".into(), json!(old_tags), json!(new_tags.clone())));
        }
    }
    // Step 4: CIs and SLA policies exist, so the references resolve
    // against real records (a dangling reference is refused and the
    // canonical id is stored); explicit null clears the field. The
    // Step 2 refusal is superseded.
    let mut new_ci = row.configuration_item_id.clone();
    if let Some(v) = p_nullable_str(params, "configurationItemId")? {
        new_ci = match v {
            Some(s) if !s.is_empty() => Some(resolve_ci_ref(&engine.conn, &s)?),
            _ => None,
        };
        if new_ci != row.configuration_item_id {
            changes.push((
                "configurationItemId".into(),
                json!(row.configuration_item_id),
                json!(new_ci.clone()),
            ));
        }
    }
    let mut new_sla = row.sla_policy_id.clone();
    if let Some(v) = p_nullable_str(params, "slaPolicyId")? {
        new_sla = match v {
            Some(s) if !s.is_empty() => Some(resolve_incident_sla_policy_ref(&engine.conn, &s)?),
            _ => None,
        };
        if new_sla != row.sla_policy_id {
            changes.push((
                "slaPolicyId".into(),
                json!(row.sla_policy_id),
                json!(new_sla.clone()),
            ));
        }
    }
    // Priority override: set (requires reason) or clear (null).
    if let Some(v) = p_nullable_str(params, "priorityOverride")? {
        match v {
            Some(p) => {
                if priority_rank(&p).is_none() {
                    return Err(ApiError::validation(format!(
                        "Unknown priorityOverride: {p} (P1-P5)"
                    )));
                }
                let reason = valid_text(
                    p_str(params, "priorityOverrideReason")?,
                    "priorityOverrideReason",
                    500,
                )?;
                override_change = Some(Some((p.clone(), reason)));
                if row.priority_override.as_deref() != Some(p.as_str()) {
                    changes.push((
                        "priorityOverride".into(),
                        json!(row.priority_override),
                        json!(p),
                    ));
                }
            }
            None => {
                override_change = Some(None);
                if row.priority_override.is_some() {
                    changes.push((
                        "priorityOverride".into(),
                        json!(row.priority_override),
                        Value::Null,
                    ));
                }
            }
        }
    }
    if changes.is_empty() {
        // Nothing to do — return the current record without a version bump.
        return incident_json(engine, &row);
    }

    // Derived priority after the edit (unless an override is in force).
    let derived = derive_priority(new_impact, new_urgency)?.to_string();
    let old_effective = row.effective_priority().to_string();
    let new_override = match &override_change {
        Some(Some((p, _))) => Some(p.clone()),
        Some(None) => None,
        None => row.priority_override.clone(),
    };
    let new_effective = new_override.clone().unwrap_or_else(|| derived.clone());
    let priority_changed = new_effective != old_effective;

    let changes_json = {
        let mut m = Map::new();
        for (field, old, new) in &changes {
            m.insert(field.clone(), json!({"old": old, "new": new}));
        }
        Value::Object(m)
    };
    let changed_fields: Vec<String> = changes.iter().map(|(f, _, _)| f.clone()).collect();

    let row_id = row.id.clone();
    let row_number = row.number.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let now = now_str();
        conn.execute(
            "UPDATE itsm_incidents SET title = ?1, description = ?2, category = ?3, subcategory = ?4, service = ?5, configuration_item_id = ?6, sla_policy_id = ?7, impact = ?8, urgency = ?9, priority = ?10, priority_override = ?11, priority_override_by = ?12, priority_override_reason = ?13, reported_for_id = ?14, assignee_id = ?15, assignment_group = ?16, parent_incident_id = ?17, tags_json = ?18, updated_by = ?19, updated_at = ?20 WHERE id = ?21",
            params![
                new_title,
                new_description,
                new_category,
                new_subcategory,
                new_service,
                new_ci,
                new_sla,
                new_impact,
                new_urgency,
                derived,
                new_override,
                match &override_change {
                    Some(Some(_)) => Some(ctx.username.clone()),
                    Some(None) => None,
                    None => row.priority_override_by.clone(),
                },
                match &override_change {
                    Some(Some((_, reason))) => Some(reason.clone()),
                    Some(None) => None,
                    None => row.priority_override_reason.clone(),
                },
                new_reported_for,
                new_assignee,
                new_group,
                new_parent,
                serde_json::to_string(&new_tags).unwrap(),
                ctx.username,
                now,
                row_id,
            ],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        set_first_response_if_unset(conn, &row)?;
        add_activity(
            conn,
            &row_id,
            "system",
            &ctx.username,
            &format!("Fields updated: {}", changed_fields.join(", ")),
            "internal",
        )?;
        if priority_changed {
            enqueue_event(
                conn,
                &engine.instance_id,
                EVENT_PRIORITY_CHANGED,
                &row_id,
                &row_id,
                &ctx,
                correlation_from(params).as_deref(),
                None,
                json!({
                    "number": row_number,
                    "fromPriority": old_effective,
                    "toPriority": new_effective,
                    "reason": "field edit (impact/urgency change or priority override)",
                }),
            )?;
        }
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_UPDATED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"number": row_number, "changes": changes_json, "updatedBy": ctx.username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.update",
        &row_id,
        "success",
        &format!("fields: {}", changed_fields.join(", ")),
    );
    let row = load_incident(&engine.conn, &row_id, false)?;
    incident_json(engine, &row)
}

// ---------------------------------------------------------------------------
// Transitions (the state machine)
// ---------------------------------------------------------------------------

/// Inputs a transition may need. Collected by the caller methods so the
/// shared `apply_transition` stays the single enforcement point.
#[derive(Default)]
struct TransitionInput {
    to: Option<IncidentState>,
    reason: Option<String>,
    resolution_code: Option<String>,
    resolution_notes: Option<String>,
    duplicate_of_id: Option<String>,
    pending_reason: Option<String>,
    /// Change linked by this transition (Step 3): required for
    /// pendingReason `awaiting-change` and resolutionCode
    /// `fixed-by-change`. Accepts a change id or number
    /// (`changeId` or `changeNumber` param).
    change_id: Option<String>,
    assignee_id: Option<Option<String>>,
    assignment_group: Option<Option<String>>,
}

fn transition_legal_next(from: IncidentState) -> String {
    from.allowed_next()
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The single enforcement point for every lifecycle move. Validates the
/// transition and its per-target requirements, applies side effects,
/// writes the activity row, emits the outbox event(s), and bumps the
/// version — all in one transaction with the audit row.
fn apply_transition(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
    row: &IncidentRow,
    input: TransitionInput,
    audit_action: &str,
) -> Result<IncidentRow, ApiError> {
    let from = row.state();
    let to = input.to.ok_or_else(|| {
        ApiError::validation(
            "Missing parameter: toState (or use a dedicated resolve/close/reopen method)",
        )
    })?;
    if from == to {
        return Err(ApiError::validation(format!(
            "Incident {} is already in state '{}'",
            row.number,
            from.as_str()
        )));
    }
    if !from.allowed_next().contains(&to) {
        return Err(ApiError::validation(format!(
            "Illegal transition for incident {}: '{}' -> '{}' is not allowed (from '{}', legal next states are: {})",
            row.number,
            from.as_str(),
            to.as_str(),
            from.as_str(),
            transition_legal_next(from)
        )));
    }
    let reason = input.reason.clone();
    // Per-target requirements (domain model §1.2).
    let mut new_assignee = row.assignee_id.clone();
    let mut new_group = row.assignment_group.clone();
    // Assignment params on any transition are applied when supplied
    // (Some(value) = set, Some(null) = clear, absent = unchanged).
    if let Some(v) = &input.assignee_id {
        match v {
            Some(a) => {
                validate_assignee(engine, a)?;
                new_assignee = Some(a.clone());
            }
            None => new_assignee = None,
        }
    }
    if let Some(v) = &input.assignment_group {
        new_group = match v {
            Some(g) => Some(valid_text(g, "assignmentGroup", 100)?),
            None => None,
        };
    }
    if to == IncidentState::Triaged && new_assignee.is_none() && new_group.is_none() {
        return Err(ApiError::validation(
            "Triaging requires an assignee or an assignment group (domain model §1.2: new → triaged)",
        ));
    }
    let mut pending_reason: Option<String> = row.pending_reason.clone();
    let mut resolution_code: Option<String> = row.resolution_code.clone();
    let mut resolution_notes: Option<String> = row.resolution_notes.clone();
    let mut duplicate_of_id: Option<String> = row.duplicate_of_id.clone();
    // Change linked by this transition, if any (Step 3): the loaded
    // change row plus the link type to record on the change side.
    let mut linked_change: Option<(ChangeRow, &'static str)> = None;
    if to == IncidentState::Pending {
        let pr = input.pending_reason.clone().ok_or_else(|| {
            ApiError::validation(
                "Pending requires a pendingReason: awaiting-requester, awaiting-vendor, awaiting-change, or awaiting-maintenance",
            )
        })?;
        if !PENDING_REASONS.contains(&pr.as_str()) {
            return Err(ApiError::validation(format!("Unknown pendingReason: {pr}")));
        }
        if pr == "awaiting-change" {
            // Changes exist since Step 3: the reason now requires a
            // linked change record (domain model §1.2), which must
            // exist and not be terminal — an incident cannot wait on
            // a change that will never run.
            let key = input.change_id.clone().ok_or_else(|| {
                ApiError::validation(
                    "pendingReason awaiting-change requires a linked change record: pass changeId or changeNumber of an existing change",
                )
            })?;
            let ch = load_change(&engine.conn, &key, false)
                .map_err(|_| ApiError::validation(format!("Linked change not found: {key}")))?;
            if ch.state().is_terminal() {
                return Err(ApiError::validation(format!(
                    "Linked change {} is terminal ({}) and cannot be awaited",
                    ch.number, ch.lifecycle_state
                )));
            }
            linked_change = Some((ch, "relates-to"));
        }
        pending_reason = Some(pr);
    }
    if to == IncidentState::Resolved {
        let code = input
            .resolution_code
            .clone()
            .ok_or_else(|| ApiError::validation("Resolving requires a resolutionCode"))?;
        if !RESOLUTION_CODES.contains(&code.as_str()) {
            return Err(ApiError::validation(format!(
                "Unknown resolutionCode: {code}"
            )));
        }
        if matches!(from, IncidentState::New | IncidentState::Triaged)
            && !EARLY_RESOLUTION_CODES.contains(&code.as_str())
        {
            return Err(ApiError::validation(format!(
                "Cannot resolve incident {} straight from '{}' with resolution code '{code}': nothing was diagnosed yet (allowed codes from this state: {})",
                row.number,
                from.as_str(),
                EARLY_RESOLUTION_CODES.join(", ")
            )));
        }
        let notes = match input.resolution_notes.clone() {
            Some(n) => Some(valid_text(&n, "resolutionNotes", 16_384)?),
            None => None,
        };
        if code != "duplicate" && notes.is_none() {
            return Err(ApiError::validation(
                "Resolving requires resolutionNotes (except when the resolution code is 'duplicate')",
            ));
        }
        if code == "duplicate" {
            let dup = input.duplicate_of_id.clone().ok_or_else(|| {
                ApiError::validation(
                    "resolutionCode 'duplicate' requires duplicateOfId (the incident this duplicates)",
                )
            })?;
            let target = load_incident(&engine.conn, &dup, false)?;
            if target.id == row.id {
                return Err(ApiError::validation("An incident cannot duplicate itself"));
            }
            duplicate_of_id = Some(target.id.clone());
        }
        if code == "known-error" {
            // Step 4: problems exist. The code requires a linked
            // problem that is itself a known error.
            let pid = row.linked_problem_id.clone().ok_or_else(|| {
                ApiError::validation(
                    "resolutionCode 'known-error' requires a linked problem record: link the incident to a problem first (itsm.incident.addLink)",
                )
            })?;
            let is_ke: bool = engine
                .conn
                .query_row(
                    "SELECT known_error FROM itsm_problems WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
                    params![pid],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(ApiError::from)?
                .map(|v| v != 0)
                .unwrap_or(false);
            if !is_ke {
                return Err(ApiError::validation(format!(
                    "resolutionCode 'known-error' requires the linked problem to be a known error; problem '{pid}' is not one (or does not exist)"
                )));
            }
        }
        if code == "fixed-by-change" {
            // Changes exist since Step 3: the code now requires the
            // change that fixed this incident, which must exist and
            // have run — only an executed, verified or closed change
            // can have fixed anything.
            let key = input.change_id.clone().ok_or_else(|| {
                ApiError::validation(
                    "resolutionCode 'fixed-by-change' requires a linked change record: pass changeId or changeNumber of the change that fixed this incident",
                )
            })?;
            let ch = load_change(&engine.conn, &key, false)
                .map_err(|_| ApiError::validation(format!("Linked change not found: {key}")))?;
            if !matches!(
                ch.state(),
                ChangeState::Executed | ChangeState::Verified | ChangeState::Closed
            ) {
                return Err(ApiError::validation(format!(
                    "Linked change {} is '{}' — only an executed, verified or closed change can have fixed this incident",
                    ch.number, ch.lifecycle_state
                )));
            }
            linked_change = Some((ch, "fixed-by-change"));
        }
        resolution_code = Some(code);
        resolution_notes = notes;
    }
    if to == IncidentState::Closed && reason.as_deref().unwrap_or("").trim().is_empty() {
        return Err(ApiError::validation(
            "Closing requires a reason (closure is a separate step from resolution: resolving is the fix, closing is the confirmation)",
        ));
    }
    if to == IncidentState::Cancelled && reason.as_deref().unwrap_or("").trim().is_empty() {
        return Err(ApiError::validation("Cancelling requires a reason"));
    }
    if IncidentState::is_reopen(from, to) && reason.as_deref().unwrap_or("").trim().is_empty() {
        return Err(ApiError::validation("Reopening requires a reason"));
    }
    // Required custom fields are enforced on resolve/close transitions
    // (data-model note §3.3: enforced on next create/transition).
    if matches!(to, IncidentState::Resolved | IncidentState::Closed) {
        let defs = list_custom_field_defs_rows(&engine.conn, "incident", false)?;
        for def in defs {
            if def.required {
                let has = engine
                    .conn
                    .query_row(
                        "SELECT COUNT(*) FROM itsm_custom_field_values WHERE record_type = 'incident' AND record_id = ?1 AND definition_id = ?2",
                        params![row.id, def.id],
                        |r| r.get::<_, i64>(0),
                    )
                    .map_err(ApiError::from)?;
                if has == 0 {
                    return Err(ApiError::validation(format!(
                        "Required custom field '{}' has no value; set it before {}",
                        def.key,
                        to.as_str()
                    )));
                }
            }
        }
    }

    let is_reopen = IncidentState::is_reopen(from, to);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let event_type = match to {
        IncidentState::Resolved => EVENT_RESOLVED,
        IncidentState::Closed => EVENT_CLOSED,
        IncidentState::Cancelled => EVENT_CANCELLED,
        _ if is_reopen => EVENT_REOPENED,
        _ => EVENT_STATUS_CHANGED,
    };
    let audit_action = audit_action.to_string();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let now = now_str();
        // Side effects per target state.
        let mut work_started_at = row.work_started_at.clone();
        let mut resolved_at = row.resolved_at.clone();
        let mut closed_at = row.closed_at.clone();
        let mut cancelled_reason = row.cancelled_reason.clone();
        let mut reopen_count = row.reopen_count;
        if to == IncidentState::InProgress && work_started_at.is_none() {
            work_started_at = Some(now.clone());
        }
        // SLA pause clock (domain model §5.1, #58 P0): pending
        // awaiting-requester pauses ONLY when the applicable
        // policy's pauseOnPendingRequester says so — the flag is
        // engine behaviour, not decoration. Leaving pending ends
        // a pending-source pause (accumulating working minutes);
        // a manual pause survives. The pause helpers run after
        // the row update below, inside this transaction.
        let pause_for_pending = to == IncidentState::Pending
            && pending_reason.as_deref() == Some("awaiting-requester")
            && crate::itsm_step4::applicable_policy(
                conn,
                "incident",
                row.sla_policy_id.as_deref(),
                Some(&row.category),
                None,
            )
            .map(|(pol, _)| {
                pol.map(|p| p.pause_on_pending_requester).unwrap_or(false)
            })
            .unwrap_or(false);
        let resume_pending_pause =
            from == IncidentState::Pending && to != IncidentState::Pending;
        if to == IncidentState::InProgress && from == IncidentState::Pending {
            pending_reason = None;
        }
        if to == IncidentState::Resolved {
            resolved_at = Some(now.clone());
        }
        if to == IncidentState::Closed {
            closed_at = Some(now.clone());
        }
        if to == IncidentState::Cancelled {
            cancelled_reason = reason.clone();
        }
        if is_reopen {
            reopen_count += 1;
            resolved_at = None;
            closed_at = None;
            resolution_code = None;
            resolution_notes = None;
            duplicate_of_id = None;
            cancelled_reason = None;
        }
        if to != IncidentState::Pending {
            pending_reason = None;
        }
        conn.execute(
            "UPDATE itsm_incidents SET lifecycle_state = ?1, assignee_id = ?2, assignment_group = ?3, pending_reason = ?4, resolution_code = ?5, resolution_notes = ?6, duplicate_of_id = ?7, work_started_at = ?8, resolved_at = ?9, closed_at = ?10, cancelled_reason = ?11, reopen_count = ?12, updated_by = ?13, updated_at = ?14 WHERE id = ?15",
            params![
                to.as_str(),
                new_assignee,
                new_group,
                pending_reason,
                resolution_code,
                resolution_notes,
                duplicate_of_id,
                work_started_at,
                resolved_at,
                closed_at,
                cancelled_reason,
                reopen_count,
                ctx.username,
                now,
                row_id,
            ],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, row, &ctx.username)?;
        if pause_for_pending {
            let at = crate::itsm_step4::parse_instant_pub(&now)?;
            crate::itsm_step4::start_sla_pause(
                conn,
                "incident",
                &row_id,
                "pending-requester",
                at,
            )?;
        } else if resume_pending_pause {
            let at = crate::itsm_step4::parse_instant_pub(&now)?;
            crate::itsm_step4::stop_sla_pause(
                conn,
                "incident",
                &row_id,
                at,
                Some("pending-requester"),
            )?;
        }
        set_first_response_if_unset(conn, row)?;
        // A duplicate resolution also records the duplicate link, so
        // the link table and the duplicateOfId column stay consistent.
        if to == IncidentState::Resolved {
            if let Some(dup) = &duplicate_of_id {
                conn.execute(
                    "INSERT OR IGNORE INTO itsm_incident_links(id, from_incident_id, to_incident_id, link_type, created_by, created_at) VALUES (?1, ?2, ?3, 'duplicate-of', ?4, ?5)",
                    params![crypto::new_uuid(), row_id, dup, ctx.username, now],
                )
                .map_err(ApiError::from)?;
            }
        }
        // A linked change is recorded on the change side, so the link
        // table and the change's denormalised id list stay consistent
        // (same shape as createFromIncident / addChangeLink).
        if let Some((ch, link_type)) = &linked_change {
            let ch_id = ch.id.clone();
            let ch_number = ch.number.clone();
            conn.execute(
                "INSERT OR IGNORE INTO itsm_change_links(id, change_id, target_type, target_id, link_type, created_by, created_at) VALUES (?1, ?2, 'incident', ?3, ?4, ?5, ?6)",
                params![crypto::new_uuid(), ch_id, row_id, link_type, ctx.username, now],
            )
            .map_err(ApiError::from)?;
            let mut ids = parse_str_array_json(&ch.linked_incident_ids_json);
            if !ids.contains(&row_id) {
                ids.push(row_id.clone());
                conn.execute(
                    "UPDATE itsm_changes SET linked_incident_ids_json = ?1 WHERE id = ?2",
                    params![to_json_array(&ids), ch_id],
                )
                .map_err(ApiError::from)?;
            }
            bump_change_version(conn, ch, &ctx.username)?;
            enqueue_change_event(
                conn,
                &engine.instance_id,
                CHG_EVENT_UPDATED,
                &ch_id,
                ctx,
                correlation_from(params).as_deref(),
                json!({"number": ch_number, "changedFields": ["links"], "updatedBy": ctx.username}),
            )?;
        }
        add_activity(
            conn,
            &row_id,
            "state-change",
            &ctx.username,
            &format!(
                "State changed: {} → {}{}{}",
                from.as_str(),
                to.as_str(),
                reason
                    .as_ref()
                    .map(|r| format!(" (reason: {r})"))
                    .unwrap_or_default(),
                linked_change
                    .as_ref()
                    .map(|(ch, _)| format!(" (change: {})", ch.number))
                    .unwrap_or_default()
            ),
            "internal",
        )?;
        let mut payload = json!({
            "number": row_number,
            "fromLifecycleState": from.as_str(),
            "toLifecycleState": to.as_str(),
            "reason": reason,
        });
        if to == IncidentState::Resolved {
            payload["resolutionCode"] = json!(resolution_code);
            payload["resolvedBy"] = json!(ctx.username);
        }
        if let Some((ch, _)) = &linked_change {
            payload["changeId"] = json!(ch.id);
            payload["changeNumber"] = json!(ch.number);
        }
        if to == IncidentState::Closed {
            payload["closedBy"] = json!(ctx.username);
        }
        if is_reopen {
            payload["reopenedBy"] = json!(ctx.username);
            payload["reopenCount"] = json!(reopen_count);
        }
        if to == IncidentState::Cancelled {
            payload["cancelledBy"] = json!(ctx.username);
        }
        enqueue_event(
            conn,
            &engine.instance_id,
            event_type,
            &row_id,
            &row_id,
            ctx,
            correlation_from(params).as_deref(),
            None,
            payload,
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        &audit_action,
        &row_id,
        "success",
        &format!("{} → {}", from.as_str(), to.as_str()),
    );
    load_incident(&engine.conn, &row_id, false)
}

fn load_for_write(
    engine: &Engine,
    params: &Value,
    method: &str,
) -> Result<(SessionCtx, IncidentRow), ApiError> {
    let ctx = engine.require_session(params, method, Some(PERM_INCIDENT_WRITE))?;
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let row = load_incident(&engine.conn, &id_or_number, false)?;
    check_molecule_owned(&row)?;
    Ok((ctx, row))
}

pub fn transition_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.transition")?;
    check_version(&row, params)?;
    let to_s = p_str(params, "toState")?.to_string();
    let to = IncidentState::from_str(&to_s)
        .ok_or_else(|| ApiError::validation(format!("Unknown toState: {to_s}")))?;
    let input = TransitionInput {
        to: Some(to),
        reason: p_opt_str(params, "reason").map(|s| s.to_string()),
        resolution_code: p_opt_str(params, "resolutionCode").map(|s| s.to_string()),
        resolution_notes: p_opt_str(params, "resolutionNotes").map(|s| s.to_string()),
        duplicate_of_id: p_opt_str(params, "duplicateOfId").map(|s| s.to_string()),
        pending_reason: p_opt_str(params, "pendingReason").map(|s| s.to_string()),
        change_id: p_opt_str(params, "changeId")
            .or_else(|| p_opt_str(params, "changeNumber"))
            .map(|s| s.to_string()),
        assignee_id: p_nullable_str(params, "assigneeId")?,
        assignment_group: p_nullable_str(params, "assignmentGroup")?,
    };
    let out = apply_transition(
        engine,
        &ctx,
        params,
        &row,
        input,
        "itsm.incident.transition",
    )?;
    incident_json(engine, &out)
}

pub fn resolve_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.resolve")?;
    check_version(&row, params)?;
    let input = TransitionInput {
        to: Some(IncidentState::Resolved),
        reason: p_opt_str(params, "reason").map(|s| s.to_string()),
        resolution_code: Some(p_str(params, "resolutionCode")?.to_string()),
        resolution_notes: p_opt_str(params, "resolutionNotes").map(|s| s.to_string()),
        duplicate_of_id: p_opt_str(params, "duplicateOfId").map(|s| s.to_string()),
        change_id: p_opt_str(params, "changeId")
            .or_else(|| p_opt_str(params, "changeNumber"))
            .map(|s| s.to_string()),
        ..Default::default()
    };
    let out = apply_transition(engine, &ctx, params, &row, input, "itsm.incident.resolve")?;
    incident_json(engine, &out)
}

pub fn close_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.close")?;
    check_version(&row, params)?;
    let input = TransitionInput {
        to: Some(IncidentState::Closed),
        reason: Some(p_str(params, "reason")?.to_string()),
        ..Default::default()
    };
    let out = apply_transition(engine, &ctx, params, &row, input, "itsm.incident.close")?;
    incident_json(engine, &out)
}

pub fn reopen_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.reopen")?;
    check_version(&row, params)?;
    let to = match row.state() {
        IncidentState::Resolved => IncidentState::InProgress,
        IncidentState::Closed => IncidentState::New,
        other => {
            return Err(ApiError::validation(format!(
                "Only resolved or closed incidents can be reopened; incident {} is '{}' (legal next states: {})",
                row.number,
                other.as_str(),
                transition_legal_next(other)
            )));
        }
    };
    let input = TransitionInput {
        to: Some(to),
        reason: Some(p_str(params, "reason")?.to_string()),
        ..Default::default()
    };
    let out = apply_transition(engine, &ctx, params, &row, input, "itsm.incident.reopen")?;
    incident_json(engine, &out)
}

pub fn cancel_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.cancel")?;
    check_version(&row, params)?;
    let input = TransitionInput {
        to: Some(IncidentState::Cancelled),
        reason: Some(p_str(params, "reason")?.to_string()),
        ..Default::default()
    };
    let out = apply_transition(engine, &ctx, params, &row, input, "itsm.incident.cancel")?;
    incident_json(engine, &out)
}

// ---------------------------------------------------------------------------
// Assign / escalate / major incidents
// ---------------------------------------------------------------------------

pub fn assign_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.assign")?;
    check_version(&row, params)?;
    let assignee = p_nullable_str(params, "assigneeId")?;
    let group = p_nullable_str(params, "assignmentGroup")?;
    if assignee.is_none() && group.is_none() {
        return Err(ApiError::validation(
            "Assign requires assigneeId and/or assignmentGroup",
        ));
    }
    let mut new_assignee = row.assignee_id.clone();
    let mut new_group = row.assignment_group.clone();
    if let Some(v) = assignee {
        if let Some(u) = &v {
            validate_assignee(engine, u)?;
        }
        new_assignee = v;
    }
    if let Some(v) = group {
        new_group = v
            .map(|s| valid_text(&s, "assignmentGroup", 100))
            .transpose()?;
    }
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let from_assignee = row.assignee_id.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let now = now_str();
        conn.execute(
            "UPDATE itsm_incidents SET assignee_id = ?1, assignment_group = ?2, updated_by = ?3, updated_at = ?4 WHERE id = ?5",
            params![new_assignee, new_group, ctx.username, now, row_id],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        set_first_response_if_unset(conn, &row)?;
        add_activity(
            conn,
            &row_id,
            "assignment",
            &ctx.username,
            &format!(
                "Assigned to {}",
                new_assignee
                    .clone()
                    .or(new_group.clone())
                    .unwrap_or_default()
            ),
            "internal",
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_ASSIGNED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({
                "number": row_number,
                "assigneeId": new_assignee,
                "assignmentGroup": new_group,
                "fromAssigneeId": from_assignee,
                "assignedBy": ctx.username,
            }),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.assign",
        &row_id,
        "success",
        "",
    );
    let row = load_incident(&engine.conn, &row_id, false)?;
    incident_json(engine, &row)
}

pub fn escalate_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.escalate")?;
    check_version(&row, params)?;
    let reason = valid_text(p_str(params, "reason")?, "reason", 500)?;
    let current = row.effective_priority().to_string();
    let current_rank = priority_rank(&current).unwrap_or(5);
    let to_priority = match p_opt_str(params, "toPriority") {
        Some(p) => {
            let rank = priority_rank(p)
                .ok_or_else(|| ApiError::validation(format!("Unknown toPriority: {p} (P1-P5)")))?;
            if rank >= current_rank {
                return Err(ApiError::validation(format!(
                    "Escalation must raise the priority above the current {current}; '{p}' is not higher"
                )));
            }
            p.to_string()
        }
        None => {
            if current_rank <= 1 {
                return Err(ApiError::validation(
                    "Incident is already at the highest priority P1; nothing to escalate to",
                ));
            }
            format!("P{}", current_rank - 1)
        }
    };
    let mut new_assignee = row.assignee_id.clone();
    let mut new_group = row.assignment_group.clone();
    if let Some(v) = p_nullable_str(params, "assigneeId")? {
        if let Some(u) = &v {
            validate_assignee(engine, u)?;
        }
        new_assignee = v;
    }
    if let Some(v) = p_nullable_str(params, "assignmentGroup")? {
        new_group = v
            .map(|s| valid_text(&s, "assignmentGroup", 100))
            .transpose()?;
    }
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let now = now_str();
        conn.execute(
            "UPDATE itsm_incidents SET priority_override = ?1, priority_override_by = ?2, priority_override_reason = ?3, assignee_id = ?4, assignment_group = ?5, updated_by = ?6, updated_at = ?7 WHERE id = ?8",
            params![to_priority, ctx.username, reason, new_assignee, new_group, ctx.username, now, row_id],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        add_activity(
            conn,
            &row_id,
            "system",
            &ctx.username,
            &format!("Escalated: priority {current} → {to_priority} (reason: {reason})"),
            "internal",
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_PRIORITY_CHANGED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({
                "number": row_number,
                "fromPriority": current,
                "toPriority": to_priority,
                "reason": reason,
            }),
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_ESCALATED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({
                "number": row_number,
                "fromPriority": current,
                "toPriority": to_priority,
                "reason": reason,
                "escalatedBy": ctx.username,
            }),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.escalate",
        &row_id,
        "success",
        &format!("{current} → {to_priority}"),
    );
    let row = load_incident(&engine.conn, &row_id, false)?;
    incident_json(engine, &row)
}

pub fn declare_major_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.declareMajor")?;
    check_version(&row, params)?;
    if row.major_incident {
        return Err(ApiError::validation(format!(
            "Incident {} is already a major incident",
            row.number
        )));
    }
    let manager = p_str(params, "managerId")?.to_string();
    validate_assignee(engine, &manager)?;
    let reason = valid_text(p_str(params, "reason")?, "reason", 500)?;
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let now = now_str();
        conn.execute(
            "UPDATE itsm_incidents SET major_incident = 1, major_incident_manager_id = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
            params![manager, ctx.username, now, row_id],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        add_activity(
            conn,
            &row_id,
            "system",
            &ctx.username,
            &format!("Major incident declared (manager: {manager}; reason: {reason})"),
            "internal",
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_MAJOR_DECLARED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({
                "number": row_number,
                "managerId": manager,
                "reason": reason,
                "declaredBy": ctx.username,
            }),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.major.declare",
        &row_id,
        "success",
        "",
    );
    let row = load_incident(&engine.conn, &row_id, false)?;
    incident_json(engine, &row)
}

pub fn clear_major_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.clearMajor")?;
    check_version(&row, params)?;
    if !row.major_incident {
        return Err(ApiError::validation(format!(
            "Incident {} is not a major incident",
            row.number
        )));
    }
    let reason = valid_text(p_str(params, "reason")?, "reason", 500)?;
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let now = now_str();
        conn.execute(
            "UPDATE itsm_incidents SET major_incident = 0, major_incident_manager_id = NULL, updated_by = ?1, updated_at = ?2 WHERE id = ?3",
            params![ctx.username, now, row_id],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        add_activity(
            conn,
            &row_id,
            "system",
            &ctx.username,
            &format!("Major incident cleared (reason: {reason})"),
            "internal",
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_MAJOR_CLEARED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({
                "number": row_number,
                "reason": reason,
                "clearedBy": ctx.username,
            }),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.major.clear",
        &row_id,
        "success",
        "",
    );
    let row = load_incident(&engine.conn, &row_id, false)?;
    incident_json(engine, &row)
}

// ---------------------------------------------------------------------------
// Comments / work notes (append-only; never edited in place)
// ---------------------------------------------------------------------------

pub fn add_comment(engine: &Engine, params: &Value, work_note: bool) -> Result<Value, ApiError> {
    let method = if work_note {
        "itsm.incident.addWorkNote"
    } else {
        "itsm.incident.addComment"
    };
    let (ctx, row) = load_for_write(engine, params, method)?;
    let body = valid_text(p_str(params, "body")?, "body", 16_384)?;
    let visibility = if work_note {
        "internal".to_string()
    } else {
        match p_opt_str(params, "visibility").unwrap_or("internal") {
            "internal" | "requester-visible" => p_opt_str(params, "visibility")
                .unwrap_or("internal")
                .to_string(),
            other => {
                return Err(ApiError::validation(format!(
                    "Unknown visibility: {other} (internal or requester-visible)"
                )));
            }
        }
    };
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let kind = if work_note { "work-note" } else { "comment" };
    let comment_id = in_tx(engine, |engine| {
        let conn = &engine.conn;
        let id = add_activity(conn, &row_id, kind, &ctx.username, &body, &visibility)?;
        bump_version(conn, &row, &ctx.username)?;
        set_first_response_if_unset(conn, &row)?;
        if !work_note {
            enqueue_event(
                conn,
                &engine.instance_id,
                EVENT_COMMENT_ADDED,
                &row_id,
                &row_id,
                &ctx,
                correlation_from(params).as_deref(),
                None,
                json!({
                    "number": row_number,
                    "commentId": id,
                    "authorId": ctx.username,
                    "visibility": visibility,
                }),
            )?;
        } else {
            // Work notes are state too: they bump the version, so they
            // get an updated event (comment text is never emitted).
            enqueue_event(
                conn,
                &engine.instance_id,
                EVENT_UPDATED,
                &row_id,
                &row_id,
                &ctx,
                correlation_from(params).as_deref(),
                None,
                json!({
                    "number": row_number,
                    "commentId": id,
                    "authorId": ctx.username,
                    "visibility": visibility,
                    "kind": "work-note",
                }),
            )?;
        }
        Ok(id)
    })?;
    let _ = engine.audit(
        &ctx.username,
        if work_note {
            "itsm.incident.worknote"
        } else {
            "itsm.incident.comment"
        },
        &row_id,
        "success",
        "",
    );
    Ok(json!({
        "id": comment_id,
        "incidentId": row_id,
        "incidentNumber": row_number,
        "kind": kind,
        "actor": ctx.username,
        "body": body,
        "visibility": visibility,
        "createdAt": now_str(),
    }))
}

// ---------------------------------------------------------------------------
// Watchers, attachments, links
// ---------------------------------------------------------------------------

pub fn add_watcher(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.addWatcher")?;
    let user_id = p_str(params, "userId")?.to_string();
    validate_reported_user(engine, &user_id)?;
    let row_id = row.id.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "INSERT OR IGNORE INTO itsm_incident_watchers(incident_id, user_id, added_by, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![row_id, user_id, ctx.username, now_str()],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        add_activity(
            conn,
            &row_id,
            "system",
            &ctx.username,
            &format!("Watcher added: {user_id}"),
            "internal",
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_UPDATED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"number": row.number, "changes": {"watchers": {"added": user_id}}, "updatedBy": ctx.username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.watcher.add",
        &row_id,
        "success",
        "",
    );
    let row = load_incident(&engine.conn, &row_id, false)?;
    incident_json(engine, &row)
}

pub fn remove_watcher(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.removeWatcher")?;
    let user_id = p_str(params, "userId")?.to_string();
    let row_id = row.id.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "DELETE FROM itsm_incident_watchers WHERE incident_id = ?1 AND user_id = ?2",
            params![row_id, user_id],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        add_activity(
            conn,
            &row_id,
            "system",
            &ctx.username,
            &format!("Watcher removed: {user_id}"),
            "internal",
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_UPDATED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"number": row.number, "changes": {"watchers": {"removed": user_id}}, "updatedBy": ctx.username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.watcher.remove",
        &row_id,
        "success",
        "",
    );
    let row = load_incident(&engine.conn, &row_id, false)?;
    incident_json(engine, &row)
}

pub fn add_attachment(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.addAttachment")?;
    let file_name = valid_text(p_str(params, "fileName")?, "fileName", 255)?;
    if file_name.contains('/') || file_name.contains('\\') {
        return Err(ApiError::validation(
            "fileName must not contain path separators",
        ));
    }
    let size_bytes = p_opt_i64(params, "sizeBytes").unwrap_or(0);
    if !(0..=MAX_ATTACHMENT_BYTES).contains(&size_bytes) {
        return Err(ApiError::validation(format!(
            "sizeBytes must be 0-{MAX_ATTACHMENT_BYTES} (25 MiB per file)"
        )));
    }
    let content_hash = p_opt_str(params, "contentHash").unwrap_or("").to_string();
    if !content_hash.is_empty() && !is_sha256_hex(&content_hash) {
        return Err(ApiError::validation(
            "contentHash must be a SHA-256 hex string (64 hex chars) or empty",
        ));
    }
    // S-05: attachments are referenced remotely. The caller supplies a
    // reference (https URL or external-system reference); the engine
    // never receives, stores, or fetches file contents.
    let external_ref = valid_text(p_str(params, "externalRef")?, "externalRef", 2000)?;
    if external_ref.contains("://") && !external_ref.starts_with("https://") {
        return Err(ApiError::validation(
            "externalRef URLs must use https:// (opaque external references without a scheme are also accepted)",
        ));
    }
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let attachment_id = in_tx(engine, |engine| {
        let conn = &engine.conn;
        let id = crypto::new_uuid();
        conn.execute(
            "INSERT INTO itsm_incident_attachments(id, incident_id, file_name, size_bytes, content_hash, external_ref, uploaded_by, uploaded_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![id, row_id, file_name, size_bytes, content_hash, external_ref, ctx.username, now_str()],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        add_activity(
            conn,
            &row_id,
            "system",
            &ctx.username,
            &format!("Attachment added: {file_name} (reference only)"),
            "internal",
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_UPDATED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"number": row_number, "changes": {"attachments": {"added": file_name}}, "updatedBy": ctx.username}),
        )?;
        Ok(id)
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.attachment.add",
        &row_id,
        "success",
        "",
    );
    Ok(json!({
        "id": attachment_id,
        "incidentId": row_id,
        "incidentNumber": row_number,
        "fileName": file_name,
        "sizeBytes": size_bytes,
        "contentHash": content_hash,
        "externalRef": external_ref,
        "uploadedBy": ctx.username,
    }))
}

pub fn add_link(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.addLink")?;
    let link_type = p_str(params, "linkType")?.to_string();
    if !LINK_TYPES.contains(&link_type.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown linkType: {link_type} (duplicate-of or related-to)"
        )));
    }
    let to_id_or_number = p_str(params, "toIncidentId")
        .or_else(|_| p_str(params, "toIncidentNumber"))?
        .to_string();
    let target = load_incident(&engine.conn, &to_id_or_number, false)?;
    if target.id == row.id {
        return Err(ApiError::validation("An incident cannot link to itself"));
    }
    if link_type == "duplicate-of" {
        // One canonical duplicate target per incident.
        let existing: Option<String> = engine
            .conn
            .query_row(
                "SELECT to_incident_id FROM itsm_incident_links WHERE from_incident_id = ?1 AND link_type = 'duplicate-of'",
                params![row.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        if let Some(e) = existing {
            if e != target.id {
                return Err(ApiError::validation(
                    "Incident already has a duplicate-of link to a different incident; remove it first",
                ));
            }
        }
        // Cycle check: walk the target's duplicate chain.
        let mut cursor = Some(target.id.clone());
        while let Some(cur) = cursor {
            if cur == row.id {
                return Err(ApiError::validation(
                    "duplicate-of link would create a cycle",
                ));
            }
            cursor = engine
                .conn
                .query_row(
                    "SELECT to_incident_id FROM itsm_incident_links WHERE from_incident_id = ?1 AND link_type = 'duplicate-of'",
                    params![cur],
                    |r| r.get(0),
                )
                .optional()
                .map_err(ApiError::from)?;
        }
    }
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let target_id = target.id.clone();
    let target_number = target.number.clone();
    let link_id = in_tx(engine, |engine| {
        let conn = &engine.conn;
        let id = crypto::new_uuid();
        conn.execute(
            "INSERT INTO itsm_incident_links(id, from_incident_id, to_incident_id, link_type, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, row_id, target_id, link_type, ctx.username, now_str()],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        add_activity(
            conn,
            &row_id,
            "system",
            &ctx.username,
            &format!("Linked ({link_type}) to incident {target_number}"),
            "internal",
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_LINKED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({
                "number": row_number,
                "linkType": link_type,
                "targetIncidentId": target_id,
                "targetIncidentNumber": target_number,
            }),
        )?;
        Ok(id)
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.link.add",
        &row_id,
        "success",
        "",
    );
    Ok(json!({
        "id": link_id,
        "fromIncidentId": row_id,
        "fromIncidentNumber": row_number,
        "toIncidentId": target_id,
        "toIncidentNumber": target_number,
        "linkType": link_type,
        "createdBy": ctx.username,
    }))
}

pub fn remove_link(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.removeLink")?;
    let link_id = p_str(params, "linkId")?.to_string();
    let exists: Option<(String, String)> = engine
        .conn
        .query_row(
            "SELECT to_incident_id, link_type FROM itsm_incident_links WHERE id = ?1 AND from_incident_id = ?2",
            params![link_id, row.id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    let (to_id, link_type) =
        exists.ok_or_else(|| ApiError::validation(format!("Link not found: {link_id}")))?;
    // Removing a duplicate-of link that backs a duplicate resolution is
    // refused: the resolution record says this incident duplicates that
    // one, and the link is its evidence. Reopen the incident first.
    if link_type == "duplicate-of" && row.duplicate_of_id.as_deref() == Some(to_id.as_str()) {
        return Err(ApiError::validation(
            "Cannot remove the duplicate-of link that backs this incident's duplicate resolution; reopen the incident first",
        ));
    }
    let row_id = row.id.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "DELETE FROM itsm_incident_links WHERE id = ?1",
            params![link_id],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        add_activity(
            conn,
            &row_id,
            "system",
            &ctx.username,
            &format!("Link removed ({link_type})"),
            "internal",
        )?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_UPDATED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"number": row.number, "changes": {"links": {"removed": link_id}}, "updatedBy": ctx.username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.link.remove",
        &row_id,
        "success",
        "",
    );
    let row = load_incident(&engine.conn, &row_id, false)?;
    incident_json(engine, &row)
}

// ---------------------------------------------------------------------------
// Soft delete (D-21: explicit, permission-gated, audited; no hard delete)
// ---------------------------------------------------------------------------

pub fn delete_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.incident.delete", Some(PERM_RECORD_DELETE))?;
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let row = load_incident(&engine.conn, &id_or_number, false)?;
    check_molecule_owned(&row)?;
    if row.is_deleted() {
        return Err(ApiError::validation(format!(
            "Incident {} is already deleted",
            row.number
        )));
    }
    let reason = valid_text(p_str(params, "reason")?, "reason", 500)?;
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let now = now_str();
        conn.execute(
            "UPDATE itsm_incidents SET deleted_at = ?1, deleted_by = ?2, updated_by = ?2, updated_at = ?1 WHERE id = ?3",
            params![now, ctx.username, row_id],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, &row, &ctx.username)?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_DELETED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"number": row_number, "deletedBy": ctx.username, "reason": reason}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.delete",
        &row_id,
        "success",
        &reason,
    );
    Ok(json!({"id": row_id, "number": row_number, "deleted": true}))
}

// ---------------------------------------------------------------------------
// Custom-field engine (D-06: Admin-only definitions, typed values,
// versioned definitions, old values preserved on definition change)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CustomFieldDef {
    pub id: String,
    pub record_type: String,
    pub key: String,
    pub label: String,
    pub field_type: String,
    pub required: bool,
    pub options: Vec<String>,
    pub min_value: Option<String>,
    pub max_value: Option<String>,
    pub max_length: Option<i64>,
    pub status: String,
    pub version: i64,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
}

impl CustomFieldDef {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        let options_json: String = r.get(6)?;
        Ok(Self {
            id: r.get(0)?,
            record_type: r.get(1)?,
            key: r.get(2)?,
            label: r.get(3)?,
            field_type: r.get(4)?,
            required: r.get::<_, i64>(5)? != 0,
            options: serde_json::from_str(&options_json).unwrap_or_default(),
            min_value: r.get(7)?,
            max_value: r.get(8)?,
            max_length: r.get(9)?,
            status: r.get(10)?,
            version: r.get(11)?,
            created_by: r.get(12)?,
            created_at: r.get(13)?,
            updated_at: r.get(14)?,
        })
    }
}

const CUSTOM_FIELD_DEF_COLS: &str = "id, record_type, key, label, field_type, required, options_json, min_value, max_value, max_length, status, version, created_by, created_at, updated_at";

fn custom_field_def_json(def: &CustomFieldDef) -> Value {
    json!({
        "id": def.id,
        "recordType": def.record_type,
        "key": def.key,
        "label": def.label,
        "fieldType": def.field_type,
        "required": def.required,
        "options": def.options,
        "minValue": def.min_value,
        "maxValue": def.max_value,
        "maxLength": def.max_length,
        "status": def.status,
        "version": def.version,
        "createdBy": def.created_by,
        "createdAt": def.created_at,
        "updatedAt": def.updated_at,
    })
}

pub(crate) fn load_custom_field_def_by_key(
    conn: &Connection,
    record_type: &str,
    key: &str,
) -> Result<Option<CustomFieldDef>, ApiError> {
    let sql = format!(
        "SELECT {CUSTOM_FIELD_DEF_COLS} FROM itsm_custom_field_defs WHERE record_type = ?1 AND key = ?2"
    );
    conn.query_row(&sql, params![record_type, key], CustomFieldDef::from_row)
        .optional()
        .map_err(ApiError::from)
}

pub(crate) fn load_custom_field_def_by_id(
    conn: &Connection,
    id: &str,
) -> Result<CustomFieldDef, ApiError> {
    let sql = format!("SELECT {CUSTOM_FIELD_DEF_COLS} FROM itsm_custom_field_defs WHERE id = ?1");
    conn.query_row(&sql, params![id], CustomFieldDef::from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Custom-field definition not found: {id}")))
}

pub(crate) fn list_custom_field_defs_rows(
    conn: &Connection,
    record_type: &str,
    include_deprecated: bool,
) -> Result<Vec<CustomFieldDef>, ApiError> {
    let sql = if include_deprecated {
        format!("SELECT {CUSTOM_FIELD_DEF_COLS} FROM itsm_custom_field_defs WHERE record_type = ?1 ORDER BY key ASC")
    } else {
        format!("SELECT {CUSTOM_FIELD_DEF_COLS} FROM itsm_custom_field_defs WHERE record_type = ?1 AND status = 'active' ORDER BY key ASC")
    };
    let mut stmt = conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![record_type], CustomFieldDef::from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(out)
}

fn valid_custom_key(key: &str) -> Result<String, ApiError> {
    let k = key.trim().to_lowercase();
    if k.is_empty() || k.len() > 64 {
        return Err(ApiError::validation(
            "Custom-field key must be 1-64 characters",
        ));
    }
    let mut chars = k.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_lowercase() {
        return Err(ApiError::validation(
            "Custom-field key must start with a lowercase letter",
        ));
    }
    if !k
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(ApiError::validation(
            "Custom-field key may contain only lowercase letters, digits, and underscore",
        ));
    }
    if RESERVED_KEYS.contains(&k.as_str()) {
        return Err(ApiError::validation(format!(
            "Custom-field key '{k}' collides with a canonical incident field and is reserved"
        )));
    }
    Ok(k)
}

/// Numeric min/max bounds shared by number/integer/decimal/duration.
fn check_num_bounds(
    def: &CustomFieldDef,
    n: f64,
    fail: &dyn Fn(String) -> ApiError,
) -> Result<(), ApiError> {
    if let Some(min) = &def.min_value {
        if let Ok(min_n) = min.parse::<f64>() {
            if n < min_n {
                return Err(fail(format!("must be >= {min}")));
            }
        }
    }
    if let Some(max) = &def.max_value {
        if let Ok(max_n) = max.parse::<f64>() {
            if n > max_n {
                return Err(fail(format!("must be <= {max}")));
            }
        }
    }
    Ok(())
}

/// Validate + normalize an IP address (custom-fields doc §2.1):
/// real parser, IPv4 leading zeros refused (ambiguous octal), IPv6
/// zone ids refused, stored canonical form. Returns the canonical
/// string, or None when invalid.
pub(crate) fn validate_ip_address(s: &str) -> Option<String> {
    let t = s.trim();
    if t.contains('%') {
        return None;
    }
    // Reject IPv4 leading zeros (e.g. 010.0.0.1).
    if t.contains('.') && !t.contains(':') {
        for octet in t.split('.') {
            if octet.len() > 1 && octet.starts_with('0') {
                return None;
            }
        }
    }
    t.parse::<std::net::IpAddr>().ok().map(|ip| ip.to_string())
}

/// Validate + normalize a CIDR subnet (custom-fields doc §2.1): the
/// stored value is the network address with host bits cleared, and
/// the caller sees the normalised value in the response.
pub(crate) fn validate_subnet(s: &str) -> Option<String> {
    let t = s.trim();
    let (addr_s, prefix_s) = t.split_once('/')?;
    let prefix: u32 = prefix_s.parse().ok()?;
    let ip: std::net::IpAddr = addr_s.parse().ok()?;
    match ip {
        std::net::IpAddr::V4(v4) => {
            if prefix > 32 {
                return None;
            }
            let bits = u32::from(v4);
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            let net = std::net::Ipv4Addr::from(bits & mask);
            Some(format!("{net}/{prefix}"))
        }
        std::net::IpAddr::V6(v6) => {
            if prefix > 128 {
                return None;
            }
            let bits = u128::from(v6);
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            let net = std::net::Ipv6Addr::from(bits & mask);
            Some(format!("{net}/{prefix}"))
        }
    }
}

/// Validate + normalize a MAC address: colon, hyphen, or dot-separated
/// input accepted; stored lowercase colon-separated.
pub(crate) fn validate_mac_address(s: &str) -> Option<String> {
    let t = s.trim().to_lowercase();
    let hex: String = t.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 12
        || t.chars()
            .any(|c| !(c.is_ascii_hexdigit() || c == ':' || c == '-' || c == '.'))
    {
        return None;
    }
    let parts: Vec<String> = (0..6).map(|i| hex[i * 2..i * 2 + 2].to_string()).collect();
    Some(parts.join(":"))
}

/// Validate + normalize a DNS hostname (RFC 1034/1035 LDH): labels
/// 1-63 chars, total <= 253, not an IP; a trailing dot is stripped.
pub(crate) fn validate_hostname(s: &str) -> Option<String> {
    let t = s.trim().trim_end_matches('.');
    if t.is_empty() || t.chars().count() > 253 {
        return None;
    }
    if t.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    for label in t.split('.') {
        if label.is_empty() || label.chars().count() > 63 {
            return None;
        }
        if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            || label.starts_with('-')
            || label.ends_with('-')
        {
            return None;
        }
    }
    Some(t.to_string())
}

/// Validate + normalize a value against a definition. Returns the
/// stored (normalized) JSON value, or a validation error naming the
/// field and the rule.
pub(crate) fn validate_custom_value(
    conn: &Connection,
    def: &CustomFieldDef,
    value: &Value,
) -> Result<Value, ApiError> {
    let fail = |msg: String| ApiError::validation(format!("Custom field '{}': {msg}", def.key));
    match def.field_type.as_str() {
        "text" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a string".into()))?;
            let max = def.max_length.unwrap_or(500);
            if !(1..=4000).contains(&max) {
                return Err(fail("definition maxLength is out of range".into()));
            }
            Ok(json!(valid_text(
                s,
                &format!("custom field '{}'", def.key),
                max as usize
            )?))
        }
        "number" => {
            let n = value
                .as_f64()
                .filter(|_| value.is_number())
                .ok_or_else(|| fail("must be a number".into()))?;
            if let Some(min) = &def.min_value {
                if let Ok(min_n) = min.parse::<f64>() {
                    if n < min_n {
                        return Err(fail(format!("must be >= {min}")));
                    }
                }
            }
            if let Some(max) = &def.max_value {
                if let Ok(max_n) = max.parse::<f64>() {
                    if n > max_n {
                        return Err(fail(format!("must be <= {max}")));
                    }
                }
            }
            Ok(value.clone())
        }
        "date" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a YYYY-MM-DD date string".into()))?;
            if !is_valid_date(s) {
                return Err(fail(format!(
                    "'{s}' is not a valid calendar date (YYYY-MM-DD)"
                )));
            }
            if let Some(min) = &def.min_value {
                if s < min.as_str() {
                    return Err(fail(format!("must be on or after {min}")));
                }
            }
            if let Some(max) = &def.max_value {
                if s > max.as_str() {
                    return Err(fail(format!("must be on or before {max}")));
                }
            }
            Ok(json!(s))
        }
        "enum" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a string".into()))?;
            if !def.options.iter().any(|o| o == s) {
                return Err(fail(format!(
                    "'{s}' is not one of the allowed options: {}",
                    def.options.join(", ")
                )));
            }
            Ok(json!(s))
        }
        "boolean" => {
            let b = value
                .as_bool()
                .ok_or_else(|| fail("must be a real boolean (true/false), not a string".into()))?;
            Ok(json!(b))
        }
        "textarea" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a string".into()))?;
            let max = def.max_length.unwrap_or(16_384);
            Ok(json!(valid_text(
                s,
                &format!("custom field '{}'", def.key),
                max as usize
            )?))
        }
        "integer" => {
            let n = value
                .as_i64()
                .ok_or_else(|| fail("must be an integer".into()))?;
            check_num_bounds(def, n as f64, &fail)?;
            Ok(json!(n))
        }
        "decimal" => {
            let n = value
                .as_f64()
                .filter(|_| value.is_number())
                .ok_or_else(|| fail("must be a number".into()))?;
            check_num_bounds(def, n, &fail)?;
            Ok(value.clone())
        }
        "datetime" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be an RFC 3339 instant string".into()))?;
            chrono::DateTime::parse_from_rfc3339(s)
                .map_err(|_| fail(format!("'{s}' is not a valid RFC 3339 instant")))?;
            Ok(json!(s))
        }
        "multi-choice" => {
            let arr = value
                .as_array()
                .ok_or_else(|| fail("must be an array of strings".into()))?;
            if arr.len() > 50 {
                return Err(fail("at most 50 selections".into()));
            }
            let mut out: Vec<String> = Vec::new();
            for item in arr {
                let s = item
                    .as_str()
                    .ok_or_else(|| fail("selections must be strings".into()))?;
                if !def.options.iter().any(|o| o == s) {
                    return Err(fail(format!(
                        "'{s}' is not one of the allowed options: {}",
                        def.options.join(", ")
                    )));
                }
                if !out.contains(&s.to_string()) {
                    out.push(s.to_string());
                }
            }
            Ok(json!(out))
        }
        "duration" => {
            let n = value
                .as_i64()
                .ok_or_else(|| fail("must be an integer (minutes)".into()))?;
            if n < 0 {
                return Err(fail("must be >= 0 minutes".into()));
            }
            check_num_bounds(def, n as f64, &fail)?;
            Ok(json!(n))
        }
        "url" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a string".into()))?;
            if s.chars().count() > 2000
                || !s.starts_with("https://")
                || s.contains(char::is_whitespace)
            {
                return Err(fail(
                    "must be an absolute https:// URL (max 2000 chars)".into(),
                ));
            }
            Ok(json!(s))
        }
        "email" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a string".into()))?;
            if s.chars().count() > 254
                || s.split('@').count() != 2
                || s.contains(char::is_whitespace)
            {
                return Err(fail(
                    "must be an email address (local@domain, max 254 chars)".into(),
                ));
            }
            let mut parts = s.split('@');
            let (local, domain) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            if local.is_empty() || domain.is_empty() || !domain.contains('.') {
                return Err(fail("must be an email address (local@domain)".into()));
            }
            Ok(json!(s))
        }
        "ip-address" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a string".into()))?;
            let canon = validate_ip_address(s)
                .ok_or_else(|| fail(format!("'{s}' is not a valid IPv4/IPv6 address")))?;
            Ok(json!(canon))
        }
        "subnet" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a string".into()))?;
            let canon = validate_subnet(s).ok_or_else(|| {
                fail(format!("'{s}' is not valid CIDR notation (address/prefix)"))
            })?;
            Ok(json!(canon))
        }
        "mac-address" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a string".into()))?;
            let canon = validate_mac_address(s)
                .ok_or_else(|| fail(format!("'{s}' is not a valid MAC address (6 octets)")))?;
            Ok(json!(canon))
        }
        "hostname" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a string".into()))?;
            let canon = validate_hostname(s)
                .ok_or_else(|| fail(format!("'{s}' is not a valid DNS hostname")))?;
            Ok(json!(canon))
        }
        "ci-reference" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a CI id (UUID) string".into()))?;
            if uuid::Uuid::parse_str(s).is_err() {
                return Err(fail("must be a CI id (UUID)".into()));
            }
            // The CMDB exists from Step 4 (migration v4 runs at
            // startup); a reference to a missing/deleted CI is refused.
            // A database without the table (pre-v4 fixture) skips the
            // check rather than failing the write.
            if crate::itsm_step4::ci_exists_count(conn, s)? == 0 {
                return Err(fail(format!("references a CI that does not exist: {s}")));
            }
            Ok(json!(s))
        }
        "user-reference" => {
            let s = value
                .as_str()
                .ok_or_else(|| fail("must be a username string".into()))?;
            let user = crate::itsm_step4::user_lookup(conn, s)?;
            if user.is_none() {
                return Err(fail(format!("references a user that does not exist: {s}")));
            }
            if user.as_deref() == Some("suspended") {
                return Err(fail(format!("references a suspended user: {s}")));
            }
            Ok(json!(s))
        }
        "record-reference" => {
            let obj = value
                .as_object()
                .ok_or_else(|| fail("must be an object {recordType, recordId}".into()))?;
            let rt = obj
                .get("recordType")
                .and_then(|v| v.as_str())
                .ok_or_else(|| fail("recordType is required".into()))?;
            let rid = obj
                .get("recordId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| fail("recordId is required".into()))?;
            if ![
                "incident",
                "change",
                "problem",
                "request",
                "ci",
                "knowledge",
            ]
            .contains(&rt)
            {
                return Err(fail(format!("unknown recordType '{rt}'")));
            }
            if !crate::itsm_step4::record_reference_exists(conn, rt, rid)? {
                return Err(fail(format!(
                    "references a {rt} record that does not exist: {rid}"
                )));
            }
            Ok(json!({"recordType": rt, "recordId": rid}))
        }
        other => Err(ApiError::validation(format!(
            "Unknown custom-field type in definition: {other}"
        ))),
    }
}

pub(crate) fn store_custom_field_value(
    conn: &Connection,
    record_type: &str,
    record_id: &str,
    def: &CustomFieldDef,
    value: &Value,
    actor: &str,
) -> Result<(), ApiError> {
    conn.execute(
        "INSERT INTO itsm_custom_field_values(id, record_type, record_id, definition_id, definition_version, value_json, created_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT(record_type, record_id, definition_id) DO UPDATE SET definition_version = excluded.definition_version, value_json = excluded.value_json, updated_at = excluded.updated_at",
        params![
            crypto::new_uuid(),
            record_type,
            record_id,
            def.id,
            def.version,
            value.to_string(),
            actor,
            now_str(),
        ],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

fn parse_options(params: &Value) -> Result<Vec<String>, ApiError> {
    let Some(v) = params.get("options") else {
        return Ok(Vec::new());
    };
    let arr = v
        .as_array()
        .ok_or_else(|| ApiError::validation("options must be an array of strings"))?;
    if arr.len() > 50 {
        return Err(ApiError::validation("options: at most 50 options"));
    }
    let mut out: Vec<String> = Vec::new();
    for o in arr {
        let s = o
            .as_str()
            .ok_or_else(|| ApiError::validation("options must be strings"))?;
        let s = valid_text(s, "option", 100)?;
        if !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

fn parse_optional_number_param(params: &Value, key: &str) -> Result<Option<String>, ApiError> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) if v.is_number() => Ok(Some(v.to_string())),
        Some(_) => Err(ApiError::validation(format!("{key} must be a number"))),
    }
}

pub fn list_custom_field_defs(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    // Any ITSM reader may view definitions; manage permission is not
    // needed to read them.
    let _ctx = engine.require_any(
        params,
        "itsm.customField.listDefinitions",
        &[
            PERM_CUSTOM_FIELDS_MANAGE,
            PERM_INCIDENT_READ,
            PERM_CHANGE_READ,
        ],
    )?;
    let record_type = p_opt_str(params, "recordType").unwrap_or("incident");
    if !CUSTOM_FIELD_RECORD_TYPES.contains(&record_type) {
        return Err(ApiError::validation(
            "Unknown recordType for custom-field definitions (incident, change, problem, request, ci, catalog, knowledge)",
        ));
    }
    let include_deprecated = p_bool(params, "includeDeprecated", false);
    let defs = list_custom_field_defs_rows(&engine.conn, record_type, include_deprecated)?;
    Ok(Value::Array(
        defs.iter().map(custom_field_def_json).collect(),
    ))
}

pub fn create_custom_field_def(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.customField.createDefinition",
        Some(PERM_CUSTOM_FIELDS_MANAGE),
    )?;
    let record_type = p_opt_str(params, "recordType").unwrap_or("incident");
    if !CUSTOM_FIELD_RECORD_TYPES.contains(&record_type) {
        return Err(ApiError::validation(
            "Unknown recordType for custom-field definitions (incident, change, problem, request, ci, catalog, knowledge)",
        ));
    }
    let key = valid_custom_key(p_str(params, "key")?)?;
    let label = valid_text(p_str(params, "label")?, "label", 100)?;
    let field_type = p_str(params, "fieldType")?.to_string();
    if !CUSTOM_FIELD_TYPES.contains(&field_type.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown fieldType: {field_type} (D-06 Step 4 list: {})",
            CUSTOM_FIELD_TYPES.join(", ")
        )));
    }
    let required = p_bool(params, "required", false);
    let options = parse_options(params)?;
    if (field_type == "enum" || field_type == "multi-choice") && options.is_empty() {
        return Err(ApiError::validation(
            "enum / multi-choice fields require a non-empty options list",
        ));
    }
    if field_type != "enum" && field_type != "multi-choice" && !options.is_empty() {
        return Err(ApiError::validation(
            "options are only allowed for enum / multi-choice fields",
        ));
    }
    let max_length = match p_opt_i64(params, "maxLength") {
        Some(m) => {
            if field_type != "text" && field_type != "textarea" {
                return Err(ApiError::validation(
                    "maxLength is only allowed for text / textarea fields",
                ));
            }
            let cap = if field_type == "textarea" {
                65_536
            } else {
                4000
            };
            if !(1..=cap).contains(&m) {
                return Err(ApiError::validation(format!("maxLength must be 1-{cap}")));
            }
            Some(m)
        }
        None => None,
    };
    // Bounds are type-specific: numbers take numeric min/max, dates
    // take YYYY-MM-DD strings, other types take none.
    let (min_value, max_value) = match field_type.as_str() {
        "number" | "integer" | "decimal" | "duration" => (
            parse_optional_number_param(params, "minValue")?,
            parse_optional_number_param(params, "maxValue")?,
        ),
        "date" => {
            let min_d = p_opt_str(params, "minValue").map(|s| s.to_string());
            let max_d = p_opt_str(params, "maxValue").map(|s| s.to_string());
            for d in min_d.iter().chain(max_d.iter()) {
                if !is_valid_date(d) {
                    return Err(ApiError::validation(format!(
                        "minValue/maxValue '{d}' is not a valid YYYY-MM-DD date"
                    )));
                }
            }
            (min_d, max_d)
        }
        _ => {
            if params.get("minValue").is_some() || params.get("maxValue").is_some() {
                return Err(ApiError::validation(
                    "minValue/maxValue are only allowed for number/integer/decimal/duration and date fields",
                ));
            }
            (None, None)
        }
    };
    create_custom_field_def_with_bounds(
        engine,
        &ctx,
        params,
        record_type,
        &key,
        &label,
        &field_type,
        required,
        &options,
        min_value,
        max_value,
        max_length,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_custom_field_def_with_bounds(
    engine: &Engine,
    ctx: &SessionCtx,
    _params: &Value,
    record_type: &str,
    key: &str,
    label: &str,
    field_type: &str,
    required: bool,
    options: &[String],
    min_value: Option<String>,
    max_value: Option<String>,
    max_length: Option<i64>,
) -> Result<Value, ApiError> {
    if load_custom_field_def_by_key(&engine.conn, record_type, key)?.is_some() {
        return Err(ApiError::validation(format!(
            "Custom field '{key}' already exists for recordType '{record_type}' (rename = new field + migration, never a silent rename)"
        )));
    }
    let id = crypto::new_uuid();
    let now = now_str();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO itsm_custom_field_defs(id, record_type, key, label, field_type, required, options_json, min_value, max_value, max_length, status, version, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'active', 1, ?11, ?12, ?12)",
                params![
                    id,
                    record_type,
                    key,
                    label,
                    field_type,
                    if required { 1 } else { 0 },
                    serde_json::to_string(options).unwrap(),
                    min_value,
                    max_value,
                    max_length,
                    ctx.username,
                    now,
                ],
            )
            .map_err(ApiError::from)?;
        enqueue_event_for(
            &engine.conn,
            &engine.instance_id,
            "customfield",
            "itsm.customfield.created",
            &id,
            &id,
            ctx,
            correlation_from(_params).as_deref(),
            None,
            json!({"definitionId": id, "fieldKey": key, "label": label, "fieldType": field_type, "recordType": record_type, "required": required}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.customfield.create",
        &id,
        "success",
        &format!("{record_type}.{key} ({field_type})"),
    );
    let def = load_custom_field_def_by_id(&engine.conn, &id)?;
    Ok(custom_field_def_json(&def))
}

pub fn update_custom_field_def(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.customField.updateDefinition",
        Some(PERM_CUSTOM_FIELDS_MANAGE),
    )?;
    let id = p_str(params, "id")?.to_string();
    let def = load_custom_field_def_by_id(&engine.conn, &id)?;
    if def.status != "active" {
        return Err(ApiError::validation(
            "A deprecated definition cannot be updated; create a new field instead",
        ));
    }
    // The type and key are immutable: changing a type would silently
    // invalidate stored values. A new field + explicit migration is
    // the path (data-model note §3).
    if let Some(t) = p_opt_str(params, "fieldType") {
        if t != def.field_type {
            return Err(ApiError::validation(
                "A custom field's type cannot be changed; create a new field and migrate values explicitly",
            ));
        }
    }
    if let Some(k) = p_opt_str(params, "key") {
        if k != def.key {
            return Err(ApiError::validation(
                "A custom field's key cannot be changed (rename = new field + migration of values, never a silent rename)",
            ));
        }
    }
    let mut new_label = def.label.clone();
    let mut new_required = def.required;
    let mut new_options = def.options.clone();
    let mut new_min = def.min_value.clone();
    let mut new_max = def.max_value.clone();
    let mut new_max_length = def.max_length;
    if let Some(v) = p_opt_str(params, "label") {
        new_label = valid_text(v, "label", 100)?;
    }
    if let Some(v) = params.get("required").and_then(|v| v.as_bool()) {
        new_required = v;
    }
    if params.get("options").is_some() {
        new_options = parse_options(params)?;
    }
    if def.field_type == "enum" && new_options.is_empty() {
        return Err(ApiError::validation(
            "enum fields require a non-empty options list",
        ));
    }
    if def.field_type != "enum" && !new_options.is_empty() {
        return Err(ApiError::validation(
            "options are only allowed for enum fields",
        ));
    }
    if let Some(v) = p_opt_i64(params, "maxLength") {
        if def.field_type != "text" {
            return Err(ApiError::validation(
                "maxLength is only allowed for text fields",
            ));
        }
        if !(1..=4000).contains(&v) {
            return Err(ApiError::validation("maxLength must be 1-4000"));
        }
        new_max_length = Some(v);
    }
    if def.field_type == "number" {
        if let Some(v) = parse_optional_number_param(params, "minValue")? {
            new_min = Some(v);
        }
        if let Some(v) = parse_optional_number_param(params, "maxValue")? {
            new_max = Some(v);
        }
    }
    if def.field_type == "date" {
        if let Some(v) = p_opt_str(params, "minValue") {
            if !is_valid_date(v) {
                return Err(ApiError::validation(format!(
                    "minValue '{v}' is not a valid YYYY-MM-DD date"
                )));
            }
            new_min = Some(v.to_string());
        }
        if let Some(v) = p_opt_str(params, "maxValue") {
            if !is_valid_date(v) {
                return Err(ApiError::validation(format!(
                    "maxValue '{v}' is not a valid YYYY-MM-DD date"
                )));
            }
            new_max = Some(v.to_string());
        }
    }
    // Definition change = new version; existing values are untouched
    // and keep the version they were validated against (D-06).
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_custom_field_defs SET label = ?1, required = ?2, options_json = ?3, min_value = ?4, max_value = ?5, max_length = ?6, version = version + 1, updated_at = ?7 WHERE id = ?8",
                params![
                    new_label,
                    if new_required { 1 } else { 0 },
                    serde_json::to_string(&new_options).unwrap(),
                    new_min,
                    new_max,
                    new_max_length,
                    now_str(),
                    id,
                ],
            )
            .map_err(ApiError::from)?;
        enqueue_event_for(
            &engine.conn,
            &engine.instance_id,
            "customfield",
            "itsm.customfield.updated",
            &id,
            &id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"definitionId": id, "fieldKey": def.key, "label": new_label, "fieldType": def.field_type, "recordType": def.record_type, "definitionVersion": def.version + 1}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.customfield.update",
        &id,
        "success",
        &format!("{} now at version {}", def.key, def.version + 1),
    );
    let def = load_custom_field_def_by_id(&engine.conn, &id)?;
    Ok(custom_field_def_json(&def))
}

pub fn deprecate_custom_field_def(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.customField.deprecateDefinition",
        Some(PERM_CUSTOM_FIELDS_MANAGE),
    )?;
    let id = p_str(params, "id")?.to_string();
    let def = load_custom_field_def_by_id(&engine.conn, &id)?;
    if def.status == "deprecated" {
        return Err(ApiError::validation(format!(
            "Custom field '{}' is already deprecated",
            def.key
        )));
    }
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_custom_field_defs SET status = 'deprecated', version = version + 1, updated_at = ?1 WHERE id = ?2",
                params![now_str(), id],
            )
            .map_err(ApiError::from)?;
        enqueue_event_for(
            &engine.conn,
            &engine.instance_id,
            "customfield",
            "itsm.customfield.deprecated",
            &id,
            &id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"definitionId": id, "fieldKey": def.key, "fieldType": def.field_type, "recordType": def.record_type, "deprecatedBy": ctx.username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.customfield.deprecate",
        &id,
        "success",
        &format!("{} (values preserved, no new values accepted)", def.key),
    );
    let def = load_custom_field_def_by_id(&engine.conn, &id)?;
    Ok(custom_field_def_json(&def))
}

/// Explicit migration path (data-model note §5): re-validate every
/// stored value against the definition's CURRENT version and report.
/// Nothing is rewritten, deleted, or coerced — values that fail the
/// new version are listed as `invalid`, values using a retired enum
/// option are listed separately as `retiredOptions`. The operator
/// then fixes values explicitly via `itsm.incident.setCustomFieldValue`.
pub fn migrate_custom_field_values(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.customField.migrateValues",
        Some(PERM_CUSTOM_FIELDS_MANAGE),
    )?;
    let id = p_str(params, "id")?.to_string();
    let def = load_custom_field_def_by_id(&engine.conn, &id)?;
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT record_id, value_json, definition_version FROM itsm_custom_field_values WHERE definition_id = ?1",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut checked = 0i64;
    let mut valid = 0i64;
    let mut invalid: Vec<Value> = Vec::new();
    let mut retired: Vec<Value> = Vec::new();
    for r in rows {
        let (record_id, value_json, def_version) = r.map_err(ApiError::from)?;
        checked += 1;
        let value: Value = serde_json::from_str(&value_json).unwrap_or(Value::Null);
        match validate_custom_value(&engine.conn, &def, &value) {
            Ok(_) => {
                // Valid under the current version — but still flag a
                // retired enum option separately (kept, never coerced).
                if def.field_type == "enum" {
                    if let Some(s) = value.as_str() {
                        if !def.options.iter().any(|o| o == s) {
                            retired.push(json!({
                                "recordId": record_id,
                                "value": value,
                                "definitionVersion": def_version,
                                "reason": "option retired in current definition version; value kept",
                            }));
                            continue;
                        }
                    }
                }
                valid += 1;
            }
            Err(e) => invalid.push(json!({
                "recordId": record_id,
                "value": value,
                "definitionVersion": def_version,
                "reason": e.message,
            })),
        }
    }
    let _ = engine.audit(
        &ctx.username,
        "itsm.customfield.migrate",
        &id,
        "success",
        &format!(
            "checked {checked}, valid {valid}, invalid {}, retired {}",
            invalid.len(),
            retired.len()
        ),
    );
    Ok(json!({
        "definitionId": def.id,
        "key": def.key,
        "definitionVersion": def.version,
        "checked": checked,
        "valid": valid,
        "invalid": invalid,
        "retiredOptions": retired,
        "note": "Report only: no values were rewritten, deleted, or coerced. Fix invalid values explicitly via itsm.incident.setCustomFieldValue.",
    }))
}

pub fn set_custom_field_value(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_for_write(engine, params, "itsm.incident.setCustomFieldValue")?;
    let key = p_str(params, "key")?.to_string();
    let value = params
        .get("value")
        .cloned()
        .ok_or_else(|| ApiError::validation("Missing parameter: value"))?;
    let def = load_custom_field_def_by_key(&engine.conn, "incident", &key)?
        .ok_or_else(|| ApiError::validation(format!("Unknown custom field: {key}")))?;
    if def.status != "active" {
        return Err(ApiError::validation(format!(
            "Custom field {key} is deprecated and accepts no new values"
        )));
    }
    let normalized = validate_custom_value(&engine.conn, &def, &value)?;
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let def_version = def.version;
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        store_custom_field_value(conn, "incident", &row_id, &def, &normalized, &ctx.username)?;
        bump_version(conn, &row, &ctx.username)?;
        enqueue_event(
            conn,
            &engine.instance_id,
            EVENT_UPDATED,
            &row_id,
            &row_id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            // Step 5: the value itself is never emitted (arbitrary
            // user data — may hold a secret or free text). The nested
            // key also used to be the raw field key, which the secret
            // scan refuses when a key ends in `_key`.
            json!({"number": row_number, "changes": {"customFields": {"fieldKey": key, "definitionVersion": def_version}}, "updatedBy": ctx.username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.incident.customfield.set",
        &row_id,
        "success",
        &format!("{key} (definition v{def_version})"),
    );
    let row = load_incident(&engine.conn, &row_id, false)?;
    incident_json(engine, &row)
}

// ===========================================================================
// ITSM Step 3 — change management (Track A)
//
// Change Management doc §§1–9; native domain model §7 (shared approval
// service); SoD note (R1–R7); permission matrix §3.2; event catalogue §4.
// Numbers are CHG-000001 sequential, never reused. Approval, execution,
// and verification are SEPARATE states, each advanced only by its own
// operation. Execution / verification are INTERFACES only: the engine
// records results reported by a real executor/verifier; where no
// executor exists the state is honestly `not-executed` / `not-supported`
// — the engine NEVER simulates successful execution and NEVER promises
// a rollback the target cannot support (`rollbackState: not-supported`).
//
// Decisions recorded in code (need user confirmation — see report):
// * "High-risk" for SoD R2 = riskLevel high or critical (top two values
//   of the risk scale). Alternative considered: R4 (approver != executor
//   for the execution-approval step of ANY change, Change Management
//   §5.2) — NOT implemented: D-05 (binding) says "high-risk changes
//   only", and the stricter R4 reading changes behaviour for low-risk
//   changes without a user decision (SoD note §4, OPEN-2).
// * `change:approve` (AAA) and `itsm.change:approve` are DISTINCT
//   permissions (permission-matrix OPEN-6 recommendation); the AAA
//   approval store is untouched.
// * Approver holds `itsm.change:read` as a companion to
//   `itsm.change:approve` (D-01 literal would blind the approver);
//   Approver does NOT get `itsm.incident:read` in Step 3 (open item).
// * Quorum policies are NOT creatable (SoD R7 deferred): requesting
//   approval with policy type `quorum` is refused with an explanation.
// * CI references are opaque strings: no CMDB exists in Step 3, so the
//   engine cannot resolve them to real CIs (Step 4 dependency).
// * Problems do NOT exist yet: a problem reference is format-validated
//   and stored, never resolved to a real record (Step 4 dependency).
// * Delegation has no dedicated method in the Step 3 method list, so
//   it is carried on `itsm.change.decideApproval` as an optional
//   `delegateTo` parameter (records the delegation, no decision).
// * Calendar entries are created via `itsm.change.addCalendarEntry`
//   (additive extra method — the Step 3 list names only listCalendar).
// ===========================================================================

/// Change types (Change Management §3).
pub const CHANGE_TYPES: &[&str] = &["standard", "normal", "emergency"];
/// Risk levels (Change Management §4.1). `critical` requires a CAB
/// policy in the design; the engine checks the policy record exists
/// as data (a policy object supplied at approval request), not the
/// judgement.
pub const RISK_LEVELS: &[&str] = &["low", "medium", "high", "critical"];
/// Rollback states (Change Management §4.1 / §6.5).
#[allow(dead_code)] // Canonical list; rollback outcomes are validated against it in tests.
pub const ROLLBACK_STATES: &[&str] = &[
    "not-required",
    "pending",
    "in-progress",
    "completed",
    "failed",
    "not-supported",
];
/// Failure kinds (Step 3 commission §7): separate codes, never one
/// generic failure.
pub const FAILURE_KINDS: &[&str] = &[
    "connectivity",
    "protocol-response",
    "authentication",
    "authorization",
    "command-acceptance",
    "resulting-state",
];
/// Material fields (Change Management §5.6 default list). A material
/// edit after approval sets `revalidation-required` and the execution
/// gate refuses until re-approval.
#[allow(dead_code)] // Canonical list; update_change checks the same fields explicitly.
pub const MATERIAL_FIELDS: &[&str] = &[
    "configurationItemIds",
    "scheduledStart",
    "scheduledEnd",
    "implementationPlan",
    "riskLevel",
    "changeType",
];
/// Change link types.
pub const CHANGE_LINK_TYPES: &[&str] = &[
    "relates-to",
    "fixed-by-change",
    "caused-by",
    "blocks",
    "depends-on",
];
/// Calendar entry kinds (Change Management §7).
pub const CALENDAR_KINDS: &[&str] = &["maintenance", "blackout", "freeze"];

/// Step 3 change permissions (D-01 minimal additive set, extended).
pub const PERM_CHANGE_READ: &str = "itsm.change:read";
pub const PERM_CHANGE_WRITE: &str = "itsm.change:write";
pub const PERM_CHANGE_APPROVE: &str = "itsm.change:approve";
pub const PERM_CHANGE_EXECUTE: &str = "itsm.change:execute";
pub const PERM_CHANGE_VERIFY: &str = "itsm.change:verify";

/// Change event types (event catalogue §4 + Step 3 commission §11).
/// `itsm.change.approval_expired` (catalogue, proposed) and
/// `itsm.change.deleted` (catalogue-consistent addition, as for
/// incidents) are emitted in addition to the commissioned list so
/// every Step 3 mutation has a corresponding event.
/// `itsm.change.imported` is NOT emitted in Step 3 — no adapter
/// writes changes yet.
pub const CHG_EVENT_CREATED: &str = "itsm.change.created";
pub const CHG_EVENT_UPDATED: &str = "itsm.change.updated";
pub const CHG_EVENT_ASSESSMENT_COMPLETED: &str = "itsm.change.assessment_completed";
pub const CHG_EVENT_APPROVAL_REQUESTED: &str = "itsm.change.approval_requested";
pub const CHG_EVENT_APPROVED: &str = "itsm.change.approved";
pub const CHG_EVENT_REJECTED: &str = "itsm.change.rejected";
pub const CHG_EVENT_APPROVAL_REVOKED: &str = "itsm.change.approval_revoked";
pub const CHG_EVENT_APPROVAL_EXPIRED: &str = "itsm.change.approval_expired";
pub const CHG_EVENT_SCHEDULED: &str = "itsm.change.scheduled";
pub const CHG_EVENT_PRECHECK_STARTED: &str = "itsm.change.precheck_started";
pub const CHG_EVENT_PRECHECK_COMPLETED: &str = "itsm.change.precheck_completed";
pub const CHG_EVENT_EXECUTION_STARTED: &str = "itsm.change.execution_started";
pub const CHG_EVENT_EXECUTION_COMPLETED: &str = "itsm.change.execution_completed";
pub const CHG_EVENT_EXECUTION_FAILED: &str = "itsm.change.execution_failed";
pub const CHG_EVENT_ROLLBACK_STARTED: &str = "itsm.change.rollback_started";
pub const CHG_EVENT_ROLLBACK_COMPLETED: &str = "itsm.change.rollback_completed";
pub const CHG_EVENT_VERIFICATION_PASSED: &str = "itsm.change.verification_passed";
pub const CHG_EVENT_VERIFICATION_FAILED: &str = "itsm.change.verification_failed";
pub const CHG_EVENT_CLOSED: &str = "itsm.change.closed";
pub const CHG_EVENT_CANCELLED: &str = "itsm.change.cancelled";
pub const CHG_EVENT_DELETED: &str = "itsm.change.deleted";

/// Lifecycle states (Change Management §4). Terminal: closed,
/// cancelled, rejected. No transition leaves a terminal state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeState {
    Draft,
    PendingApproval,
    Approved,
    Scheduled,
    InExecution,
    Executed,
    Verified,
    Closed,
    Rejected,
    Cancelled,
    Failed,
}

impl ChangeState {
    #[allow(dead_code)] // State strings are stored/read as &str; kept for symmetry with IncidentState.
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeState::Draft => "draft",
            ChangeState::PendingApproval => "pending-approval",
            ChangeState::Approved => "approved",
            ChangeState::Scheduled => "scheduled",
            ChangeState::InExecution => "in-execution",
            ChangeState::Executed => "executed",
            ChangeState::Verified => "verified",
            ChangeState::Closed => "closed",
            ChangeState::Rejected => "rejected",
            ChangeState::Cancelled => "cancelled",
            ChangeState::Failed => "failed",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "draft" => Some(ChangeState::Draft),
            "pending-approval" => Some(ChangeState::PendingApproval),
            "approved" => Some(ChangeState::Approved),
            "scheduled" => Some(ChangeState::Scheduled),
            "in-execution" => Some(ChangeState::InExecution),
            "executed" => Some(ChangeState::Executed),
            "verified" => Some(ChangeState::Verified),
            "closed" => Some(ChangeState::Closed),
            "rejected" => Some(ChangeState::Rejected),
            "cancelled" => Some(ChangeState::Cancelled),
            "failed" => Some(ChangeState::Failed),
            _ => None,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            ChangeState::Closed | ChangeState::Cancelled | ChangeState::Rejected
        )
    }
}

/// Risk rank for ceiling comparisons (template risk ceiling, R2).
pub fn risk_rank(level: &str) -> Option<u8> {
    match level {
        "low" => Some(1),
        "medium" => Some(2),
        "high" => Some(3),
        "critical" => Some(4),
        _ => None,
    }
}

/// "High-risk" for SoD R2: riskLevel high or critical (top two values
/// of the risk scale). Recorded choice — see the section header.
pub fn is_high_risk(level: Option<&str>) -> bool {
    matches!(level, Some("high") | Some("critical"))
}

pub(crate) fn parse_instant(s: &str) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&chrono::Utc))
        .map_err(|_| ApiError::validation(format!("Invalid RFC 3339 instant: {s}")))
}

pub(crate) fn valid_timezone(tz: &str) -> Result<String, ApiError> {
    let t = tz.trim();
    if t.is_empty() || t.chars().count() > 64 {
        return Err(ApiError::validation(
            "windowTimezone must be a non-empty IANA timezone name (e.g. UTC or Asia/Kolkata)",
        ));
    }
    // No chrono-tz in the approved crate set, so the engine validates
    // shape only (region/city or UTC) and stores the name; DST math is
    // a Step 4 SLA concern, not a Step 3 gate.
    if t != "UTC" && !t.contains('/') {
        return Err(ApiError::validation(format!(
            "windowTimezone '{t}' is not a valid IANA timezone name"
        )));
    }
    Ok(t.to_string())
}

/// Parse a string array parameter (max 100 items, each 1–200 chars).
pub(crate) fn parse_str_array(params: &Value, key: &str) -> Result<Vec<String>, ApiError> {
    let Some(v) = params.get(key) else {
        return Ok(Vec::new());
    };
    let arr = v
        .as_array()
        .ok_or_else(|| ApiError::validation(format!("{key} must be an array of strings")))?;
    if arr.len() > 100 {
        return Err(ApiError::validation(format!("{key}: at most 100 items")));
    }
    let mut out = Vec::new();
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| ApiError::validation(format!("{key} must contain only strings")))?;
        out.push(valid_text(s, key, 200)?);
    }
    Ok(out)
}

pub(crate) fn parse_str_array_json(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

pub(crate) fn to_json_array(items: &[String]) -> String {
    serde_json::to_string(items).unwrap_or_else(|_| "[]".to_string())
}

/// Resolve a problem reference (PRB- number or UUID) to the real
/// problem id. Step 4: problems exist, so a reference to a
/// nonexistent problem is refused, never stored dangling. On a
/// database without the v4 table (pre-v4 fixture) the format check
/// is the only gate.
pub(crate) fn resolve_problem_ref(conn: &Connection, s: &str) -> Result<String, ApiError> {
    if !valid_problem_ref(s) {
        return Err(ApiError::validation(format!(
            "Problem reference '{s}' is not valid (expected PRB-000001 or a UUID)"
        )));
    }
    if !crate::itsm_step4::table_exists(conn, "itsm_problems") {
        return Ok(s.to_string());
    }
    conn.query_row(
        "SELECT id FROM itsm_problems WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
        params![s],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Problem not found: {s}")))
}

/// Resolve a request reference (REQ- number or UUID) to the real
/// request id. Same rule as problems (Step 4: requests exist).
pub(crate) fn resolve_request_ref(conn: &Connection, s: &str) -> Result<String, ApiError> {
    if !valid_request_ref(s) {
        return Err(ApiError::validation(format!(
            "Request reference '{s}' is not valid (expected REQ-000001 or a UUID)"
        )));
    }
    if !crate::itsm_step4::table_exists(conn, "itsm_requests") {
        return Ok(s.to_string());
    }
    conn.query_row(
        "SELECT id FROM itsm_requests WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
        params![s],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Request not found: {s}")))
}

/// CI reference (CIs do not exist until Step 4): accept a CI id or a
/// `CI-…` number and resolve it to the canonical CI id. A reference to
/// a nonexistent (or deleted) CI is refused. Pre-v4 fixtures (no CMDB
/// table) skip the check, matching the problem/request resolvers.
pub(crate) fn resolve_ci_ref(conn: &Connection, s: &str) -> Result<String, ApiError> {
    if !crate::itsm_step4::table_exists(conn, "itsm_cmdb_cis") {
        return Ok(s.to_string());
    }
    conn.query_row(
        "SELECT id FROM itsm_cmdb_cis WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
        params![s],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Configuration item not found: {s}")))
}

/// SLA policy reference for an incident: the policy must exist, be an
/// incident policy, and be active. (An inactive or wrong-type policy
/// assigned to a record would silently fall back to scope matching in
/// `applicable_policy`, so the assignment is refused here instead.)
/// Pre-v4 fixtures (no SLA table) skip the check.
pub(crate) fn resolve_incident_sla_policy_ref(
    conn: &Connection,
    s: &str,
) -> Result<String, ApiError> {
    if !crate::itsm_step4::table_exists(conn, "itsm_sla_policies") {
        return Ok(s.to_string());
    }
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT record_type, active FROM itsm_sla_policies WHERE id = ?1",
            params![s],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    match row {
        None => Err(ApiError::validation(format!("SLA policy not found: {s}"))),
        Some((record_type, _active)) if record_type != "incident" => Err(ApiError::validation(
            format!("SLA policy '{s}' is a '{record_type}' policy, not an incident policy"),
        )),
        Some((_, 0)) => Err(ApiError::validation(format!(
            "SLA policy '{s}' is not active"
        ))),
        Some(_) => Ok(s.to_string()),
    }
}

/// Problem references: accept `PRB-000001` numbers or UUIDs only;
/// anything else is refused. Since Step 4 the reference is resolved
/// to the canonical problem id (a nonexistent problem is refused);
/// see `resolve_problem_ref`.
pub(crate) fn valid_problem_ref(s: &str) -> bool {
    let t = s.trim();
    if t.len() == 10 && t.starts_with("PRB-") && t[4..].chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    uuid::Uuid::parse_str(t).is_ok()
}

/// Request references (requests do not exist until Step 4): same
/// honest-reference rule as problems.
pub(crate) fn valid_request_ref(s: &str) -> bool {
    let t = s.trim();
    if t.len() == 10 && t.starts_with("REQ-") && t[4..].chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    uuid::Uuid::parse_str(t).is_ok()
}

/// Active users holding a permission (SoD eligibility sets). Sorted.
pub(crate) fn users_with_permission(engine: &Engine, perm: &str) -> Result<Vec<String>, ApiError> {
    let mut stmt = engine
        .conn
        .prepare("SELECT username, roles_json, status FROM users ORDER BY username ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (username, roles_json, status) = row.map_err(ApiError::from)?;
        if status != "active" {
            continue;
        }
        let roles: Vec<String> = serde_json::from_str(&roles_json).unwrap_or_default();
        let perms = engine
            .permissions_for_roles(&roles)
            .map_err(ApiError::from)?;
        if perms.iter().any(|p| p == perm) {
            out.push(username);
        }
    }
    Ok(out)
}

const CHANGE_COLS: &str = "id, number, version, title, description, change_type, origin, template_id, template_version, requester_id, lifecycle_state, approval_state, execution_state, verification_state, rollback_state, risk_level, risk_assessment, impact_assessment, implementation_plan, verification_plan, backout_plan, backout_not_applicable, backout_not_applicable_reason, configuration_item_ids_json, no_ci, no_ci_reason, scheduled_start, scheduled_end, window_timezone, unscheduled, executed_at, executed_by, verified_at, verified_by, approval_policy_json, approval_instance_id, conflict_checked_at, dry_run_result_json, backup_ref, policy_violation_json, cancelled_reason, closed_reason, closure_notes, failure_kind, failure_note, linked_incident_ids_json, linked_problem_ids_json, linked_request_ids_json, deviation_from_template, source, external_id, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at, deleted_at, deleted_by, check_pack_id, check_pack_version, check_parameters_json, check_baseline_snapshot_id, check_pre_verdict, check_pre_run_id, check_post_verdict, check_post_run_id, check_final_verdict, check_final_run_id, verification_failure_reason, rollback_lifecycle_state, rollback_offered_at, rollback_authorized_by, rollback_authorized_at, rollback_delegation_id, rollback_executed_at, rollback_verified_at, rollback_outcome, rollback_targets_json, rollback_per_device_json, rollback_verification_run_id";

#[derive(Debug, Clone)]
pub struct ChangeRow {
    pub id: String,
    pub number: String,
    pub version: i64,
    pub title: String,
    pub description: String,
    pub change_type: String,
    pub origin: String,
    pub template_id: Option<String>,
    pub template_version: Option<i64>,
    pub requester_id: String,
    pub lifecycle_state: String,
    pub approval_state: String,
    pub execution_state: String,
    pub verification_state: String,
    pub rollback_state: String,
    pub risk_level: Option<String>,
    pub risk_assessment: Option<String>,
    pub impact_assessment: Option<String>,
    pub implementation_plan: Option<String>,
    pub verification_plan: Option<String>,
    pub backout_plan: Option<String>,
    pub backout_not_applicable: bool,
    pub backout_not_applicable_reason: Option<String>,
    pub configuration_item_ids_json: String,
    pub no_ci: bool,
    pub no_ci_reason: Option<String>,
    pub scheduled_start: Option<String>,
    pub scheduled_end: Option<String>,
    pub window_timezone: Option<String>,
    pub unscheduled: bool,
    pub executed_at: Option<String>,
    pub executed_by: Option<String>,
    pub verified_at: Option<String>,
    pub verified_by: Option<String>,
    pub approval_policy_json: String,
    pub approval_instance_id: Option<String>,
    pub conflict_checked_at: Option<String>,
    pub dry_run_result_json: Option<String>,
    pub backup_ref: Option<String>,
    pub policy_violation_json: Option<String>,
    pub cancelled_reason: Option<String>,
    pub closed_reason: Option<String>,
    pub closure_notes: Option<String>,
    pub failure_kind: Option<String>,
    pub failure_note: Option<String>,
    pub linked_incident_ids_json: String,
    pub linked_problem_ids_json: String,
    pub linked_request_ids_json: String,
    pub deviation_from_template: Option<String>,
    pub source: String,
    pub external_id: Option<String>,
    pub origin_system: String,
    pub origin_instance: String,
    pub ownership: String,
    pub created_by: String,
    pub created_at: String,
    pub updated_by: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
    pub deleted_by: Option<String>,
    // ITSM Step 17 (§4): the pinned pre/post check pack, its
    // version, the parameter values the run used, the baseline
    // snapshot, and the latest pre-check verdict/run. NULL pack =
    // no gate (all three gate paths behave exactly as before).
    pub check_pack_id: Option<String>,
    pub check_pack_version: Option<i64>,
    pub check_parameters_json: String,
    pub check_baseline_snapshot_id: Option<String>,
    pub check_pre_verdict: Option<String>,
    pub check_pre_run_id: Option<String>,
    // Verification loop (#1, migration v30): immediate post run,
    // authoritative final verdict, structured failure reason, and
    // the rollback ("Restore pre-change configuration") lifecycle.
    pub check_post_verdict: Option<String>,
    pub check_post_run_id: Option<String>,
    pub check_final_verdict: Option<String>,
    pub check_final_run_id: Option<String>,
    pub verification_failure_reason: Option<String>,
    pub rollback_lifecycle_state: Option<String>,
    pub rollback_offered_at: Option<String>,
    pub rollback_authorized_by: Option<String>,
    pub rollback_authorized_at: Option<String>,
    pub rollback_delegation_id: Option<String>,
    pub rollback_executed_at: Option<String>,
    pub rollback_verified_at: Option<String>,
    pub rollback_outcome: Option<String>,
    pub rollback_targets_json: String,
    pub rollback_per_device_json: String,
    pub rollback_verification_run_id: Option<String>,
}

impl ChangeRow {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            number: r.get(1)?,
            version: r.get(2)?,
            title: r.get(3)?,
            description: r.get(4)?,
            change_type: r.get(5)?,
            origin: r.get(6)?,
            template_id: r.get(7)?,
            template_version: r.get(8)?,
            requester_id: r.get(9)?,
            lifecycle_state: r.get(10)?,
            approval_state: r.get(11)?,
            execution_state: r.get(12)?,
            verification_state: r.get(13)?,
            rollback_state: r.get(14)?,
            risk_level: r.get(15)?,
            risk_assessment: r.get(16)?,
            impact_assessment: r.get(17)?,
            implementation_plan: r.get(18)?,
            verification_plan: r.get(19)?,
            backout_plan: r.get(20)?,
            backout_not_applicable: r.get::<_, i64>(21)? != 0,
            backout_not_applicable_reason: r.get(22)?,
            configuration_item_ids_json: r.get(23)?,
            no_ci: r.get::<_, i64>(24)? != 0,
            no_ci_reason: r.get(25)?,
            scheduled_start: r.get(26)?,
            scheduled_end: r.get(27)?,
            window_timezone: r.get(28)?,
            unscheduled: r.get::<_, i64>(29)? != 0,
            executed_at: r.get(30)?,
            executed_by: r.get(31)?,
            verified_at: r.get(32)?,
            verified_by: r.get(33)?,
            approval_policy_json: r.get(34)?,
            approval_instance_id: r.get(35)?,
            conflict_checked_at: r.get(36)?,
            dry_run_result_json: r.get(37)?,
            backup_ref: r.get(38)?,
            policy_violation_json: r.get(39)?,
            cancelled_reason: r.get(40)?,
            closed_reason: r.get(41)?,
            closure_notes: r.get(42)?,
            failure_kind: r.get(43)?,
            failure_note: r.get(44)?,
            linked_incident_ids_json: r.get(45)?,
            linked_problem_ids_json: r.get(46)?,
            linked_request_ids_json: r.get(47)?,
            deviation_from_template: r.get(48)?,
            source: r.get(49)?,
            external_id: r.get(50)?,
            origin_system: r.get(51)?,
            origin_instance: r.get(52)?,
            ownership: r.get(53)?,
            created_by: r.get(54)?,
            created_at: r.get(55)?,
            updated_by: r.get(56)?,
            updated_at: r.get(57)?,
            deleted_at: r.get(58)?,
            deleted_by: r.get(59)?,
            check_pack_id: r.get(60)?,
            check_pack_version: r.get(61)?,
            check_parameters_json: r.get(62)?,
            check_baseline_snapshot_id: r.get(63)?,
            check_pre_verdict: r.get(64)?,
            check_pre_run_id: r.get(65)?,
            check_post_verdict: r.get(66)?,
            check_post_run_id: r.get(67)?,
            check_final_verdict: r.get(68)?,
            check_final_run_id: r.get(69)?,
            verification_failure_reason: r.get(70)?,
            rollback_lifecycle_state: r.get(71)?,
            rollback_offered_at: r.get(72)?,
            rollback_authorized_by: r.get(73)?,
            rollback_authorized_at: r.get(74)?,
            rollback_delegation_id: r.get(75)?,
            rollback_executed_at: r.get(76)?,
            rollback_verified_at: r.get(77)?,
            rollback_outcome: r.get(78)?,
            rollback_targets_json: r.get(79)?,
            rollback_per_device_json: r.get(80)?,
            rollback_verification_run_id: r.get(81)?,
        })
    }

    pub fn state(&self) -> ChangeState {
        ChangeState::from_str(&self.lifecycle_state).unwrap_or(ChangeState::Draft)
    }

    pub fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }

    pub fn ci_ids(&self) -> Vec<String> {
        parse_str_array_json(&self.configuration_item_ids_json)
    }

    pub fn policy(&self) -> Value {
        serde_json::from_str(&self.approval_policy_json).unwrap_or(json!({}))
    }
}

fn load_change(
    conn: &Connection,
    id_or_number: &str,
    include_deleted: bool,
) -> Result<ChangeRow, ApiError> {
    let sql = format!("SELECT {CHANGE_COLS} FROM itsm_changes WHERE id = ?1 OR number = ?1");
    let row = conn
        .query_row(&sql, params![id_or_number], ChangeRow::from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Change not found: {id_or_number}")))?;
    if row.is_deleted() && !include_deleted {
        return Err(ApiError::validation(format!(
            "Change not found: {id_or_number}"
        )));
    }
    Ok(row)
}

fn check_change_version(row: &ChangeRow, params: &Value) -> Result<(), ApiError> {
    let want = params
        .get("version")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| {
            ApiError::validation(
                "Parameter version is required (optimistic concurrency: pass the version you read)",
            )
        })?;
    if want != row.version {
        return Err(ApiError::new(
            crate::error::ErrorCode::Conflict,
            format!(
                "Version conflict: change {} is at version {}, caller passed {want}; re-read and retry",
                row.number, row.version
            ),
        ));
    }
    Ok(())
}

fn check_change_owned(row: &ChangeRow) -> Result<(), ApiError> {
    if row.ownership != "molecule" {
        return Err(ApiError::denied(format!(
            "Change {} is owned by external system '{}' (instance '{}') and is a read-only mirror; Molecule edits are disabled until ownership is declared",
            row.number, row.origin_system, row.origin_instance
        )));
    }
    Ok(())
}

fn next_change_number(conn: &Connection) -> Result<String, ApiError> {
    let cur: Option<String> =
        Engine::get_setting(conn, "itsm_seq_change").map_err(ApiError::from)?;
    let next = cur
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| ApiError::unknown("Change number sequence exhausted"))?;
    Engine::set_setting(conn, "itsm_seq_change", &next.to_string()).map_err(ApiError::from)?;
    Ok(format!("CHG-{next:06}"))
}

fn bump_change_version(conn: &Connection, row: &ChangeRow, actor: &str) -> Result<(), ApiError> {
    conn.execute(
        "UPDATE itsm_changes SET version = version + 1, updated_by = ?1, updated_at = ?2 WHERE id = ?3",
        params![actor, now_str(), row.id],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

fn add_change_activity(
    conn: &Connection,
    change_id: &str,
    kind: &str,
    actor: &str,
    body: &str,
    visibility: &str,
) -> Result<String, ApiError> {
    let id = crypto::new_uuid();
    conn.execute(
        "INSERT INTO itsm_change_activities(id, change_id, kind, actor, body, visibility, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![id, change_id, kind, actor, body, visibility, now_str()],
    )
    .map_err(ApiError::from)?;
    Ok(id)
}

fn change_steps_of(conn: &Connection, change_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare("SELECT id, position, title, ci_id, action, expected_outcome, state, dry_run_supported, backup_supported, lockout_risk, detail FROM itsm_change_steps WHERE change_id = ?1 ORDER BY position ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![change_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, String>(10)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, pos, title, ci_id, action, expected, state, dry, backup, lockout, detail) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "position": pos, "title": title, "ciId": ci_id,
            "action": action, "expectedOutcome": expected, "state": state,
            "dryRunSupported": dry != 0, "backupSupported": backup != 0,
            "lockoutRisk": lockout != 0, "detail": detail,
        }));
    }
    Ok(out)
}

fn change_checks_of(
    conn: &Connection,
    change_id: &str,
    kind: Option<&str>,
) -> Result<Vec<Value>, ApiError> {
    let (sql, param): (String, Vec<String>) = match kind {
        Some(k) => (
            "SELECT id, kind, name, required, result, evidence, checked_by, checked_at FROM itsm_change_checks WHERE change_id = ?1 AND kind = ?2 ORDER BY name ASC".to_string(),
            vec![change_id.to_string(), k.to_string()],
        ),
        None => (
            "SELECT id, kind, name, required, result, evidence, checked_by, checked_at FROM itsm_change_checks WHERE change_id = ?1 ORDER BY kind ASC, name ASC".to_string(),
            vec![change_id.to_string()],
        ),
    };
    let mut stmt = conn.prepare(&sql).map_err(ApiError::from)?;
    let mut q = stmt
        .query(rusqlite::params_from_iter(param.iter()))
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    while let Some(r) = q.next().map_err(ApiError::from)? {
        out.push(json!({
            "id": r.get::<_, String>(0).map_err(ApiError::from)?,
            "kind": r.get::<_, String>(1).map_err(ApiError::from)?,
            "name": r.get::<_, String>(2).map_err(ApiError::from)?,
            "required": r.get::<_, i64>(3).map_err(ApiError::from)? != 0,
            "result": r.get::<_, String>(4).map_err(ApiError::from)?,
            "evidence": r.get::<_, Option<String>>(5).map_err(ApiError::from)?,
            "checkedBy": r.get::<_, Option<String>>(6).map_err(ApiError::from)?,
            "checkedAt": r.get::<_, Option<String>>(7).map_err(ApiError::from)?,
        }));
    }
    Ok(out)
}

fn change_links_of(conn: &Connection, change_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare("SELECT id, target_type, target_id, link_type, created_by, created_at FROM itsm_change_links WHERE change_id = ?1 ORDER BY created_at ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![change_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, target_type, target_id, link_type, created_by, created_at) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "targetType": target_type, "targetId": target_id,
            "linkType": link_type, "createdBy": created_by, "createdAt": created_at,
        }));
    }
    Ok(out)
}

fn change_execution_log_of(conn: &Connection, change_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare("SELECT id, step_position, step_title, started_at, finished_at, outcome, failure_kind, detail, actor, created_at FROM itsm_change_execution_log WHERE change_id = ?1 ORDER BY created_at ASC, rowid ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![change_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, pos, title, started, finished, outcome, kind, detail, actor, created) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "stepPosition": pos, "stepTitle": title,
            "startedAt": started, "finishedAt": finished, "outcome": outcome,
            "failureKind": kind, "detail": detail, "actor": actor, "createdAt": created,
        }));
    }
    Ok(out)
}

fn change_custom_fields_of(conn: &Connection, record_id: &str) -> Result<Value, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT d.key, d.field_type, d.options_json, v.value_json, v.definition_version FROM itsm_custom_field_values v JOIN itsm_custom_field_defs d ON d.id = v.definition_id WHERE v.record_type = 'change' AND v.record_id = ?1 ORDER BY d.key ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![record_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut map = Map::new();
    for row in rows {
        let (key, field_type, options_json, value_json, def_version) =
            row.map_err(ApiError::from)?;
        let value: Value = serde_json::from_str(&value_json).unwrap_or(Value::Null);
        let mut option_retired = false;
        if field_type == "enum" {
            if let Some(s) = value.as_str() {
                let options: Vec<String> = serde_json::from_str(&options_json).unwrap_or_default();
                if !options.contains(&s.to_string()) {
                    option_retired = true;
                }
            }
        }
        map.insert(
            key,
            json!({
                "value": value,
                "definitionVersion": def_version,
                "optionRetired": option_retired,
            }),
        );
    }
    Ok(Value::Object(map))
}

/// Current approval instance for a change (latest by request time),
/// if any.
fn load_approval(conn: &Connection, approval_id: &str) -> Result<Option<Value>, ApiError> {
    let row = conn
        .query_row(
            "SELECT id, change_id, policy_type, policy_json, state, current_step, deciders_json, delegations_json, expires_at, requested_by, requested_at, decided_at, decided_by, revoked_by, revoked_reason, pre_approved_template, template_id, template_version, revalidation_reason, version FROM itsm_change_approvals WHERE id = ?1",
            params![approval_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, Option<String>>(12)?,
                    r.get::<_, Option<String>>(13)?,
                    r.get::<_, Option<String>>(14)?,
                    r.get::<_, i64>(15)?,
                    r.get::<_, Option<String>>(16)?,
                    r.get::<_, Option<i64>>(17)?,
                    r.get::<_, Option<String>>(18)?,
                r.get::<_, i64>(19)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some((
        id,
        change_id,
        policy_type,
        policy_json,
        state,
        current_step,
        deciders_json,
        delegations_json,
        expires_at,
        requested_by,
        requested_at,
        decided_at,
        decided_by,
        revoked_by,
        revoked_reason,
        pre_approved,
        template_id,
        template_version,
        revalidation_reason,
        version,
    )) = row
    else {
        return Ok(None);
    };
    let decisions = approval_decisions_of(conn, &id)?;
    Ok(Some(json!({
        "id": id, "changeId": change_id, "policyType": policy_type,
        "policy": serde_json::from_str::<Value>(&policy_json).unwrap_or(json!({})),
        "state": state, "currentStep": current_step,
        "deciders": serde_json::from_str::<Value>(&deciders_json).unwrap_or(json!([])),
        "delegations": serde_json::from_str::<Value>(&delegations_json).unwrap_or(json!([])),
        "expiresAt": expires_at, "requestedBy": requested_by,
        "requestedAt": requested_at, "decidedAt": decided_at,
        "decidedBy": decided_by, "revokedBy": revoked_by,
        "revokedReason": revoked_reason,
        "preApprovedTemplate": pre_approved != 0,
        "templateId": template_id, "templateVersion": template_version,
        "revalidationReason": revalidation_reason,
        "decisions": decisions, "version": version,
    })))
}

fn approval_decisions_of(conn: &Connection, approval_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare("SELECT id, step_index, decider, decision, reason, delegated_from, decided_at FROM itsm_change_approval_decisions WHERE approval_id = ?1 ORDER BY decided_at ASC, rowid ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![approval_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, step, decider, decision, reason, delegated_from, decided_at) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "stepIndex": step, "decider": decider,
            "decision": decision, "reason": reason,
            "delegatedFrom": delegated_from, "decidedAt": decided_at,
        }));
    }
    Ok(out)
}

fn latest_approval_of(conn: &Connection, change_id: &str) -> Result<Option<Value>, ApiError> {
    let id: Option<String> = conn
        .query_row(
            "SELECT id FROM itsm_change_approvals WHERE change_id = ?1 ORDER BY requested_at DESC, rowid DESC LIMIT 1",
            params![change_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    match id {
        Some(id) => load_approval(conn, &id),
        None => Ok(None),
    }
}

/// Full change JSON (camelCase, renderer-facing).
fn change_json(engine: &Engine, row: &ChangeRow) -> Result<Value, ApiError> {
    let steps = change_steps_of(&engine.conn, &row.id)?;
    let checks = change_checks_of(&engine.conn, &row.id, None)?;
    let links = change_links_of(&engine.conn, &row.id)?;
    let exec_log = change_execution_log_of(&engine.conn, &row.id)?;
    let custom_fields = change_custom_fields_of(&engine.conn, &row.id)?;
    let approval = latest_approval_of(&engine.conn, &row.id)?;
    let policy_violation: Value = row
        .policy_violation_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let dry_run: Value = row
        .dry_run_result_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let mut out = Map::new();
    let mut put = |k: &str, v: Value| {
        out.insert(k.to_string(), v);
    };
    put("id", json!(row.id));
    put("number", json!(row.number));
    put("version", json!(row.version));
    put("title", json!(row.title));
    put("description", json!(row.description));
    put("changeType", json!(row.change_type));
    put("origin", json!(row.origin));
    put("templateId", json!(row.template_id));
    put("templateVersion", json!(row.template_version));
    put("requesterId", json!(row.requester_id));
    put("lifecycleState", json!(row.lifecycle_state));
    put("approvalState", json!(row.approval_state));
    put("executionState", json!(row.execution_state));
    put("verificationState", json!(row.verification_state));
    put("rollbackState", json!(row.rollback_state));
    put("riskLevel", json!(row.risk_level));
    put("riskAssessment", json!(row.risk_assessment));
    put("impactAssessment", json!(row.impact_assessment));
    put("implementationPlan", json!(row.implementation_plan));
    put("verificationPlan", json!(row.verification_plan));
    put("backoutPlan", json!(row.backout_plan));
    put("backoutNotApplicable", json!(row.backout_not_applicable));
    put(
        "backoutNotApplicableReason",
        json!(row.backout_not_applicable_reason),
    );
    put(
        "configurationItemIds",
        json!(parse_str_array_json(&row.configuration_item_ids_json)),
    );
    put("noCi", json!(row.no_ci));
    put("noCiReason", json!(row.no_ci_reason));
    put("scheduledStart", json!(row.scheduled_start));
    put("scheduledEnd", json!(row.scheduled_end));
    put("windowTimezone", json!(row.window_timezone));
    put("unscheduled", json!(row.unscheduled));
    put("executedAt", json!(row.executed_at));
    put("executedBy", json!(row.executed_by));
    put("verifiedAt", json!(row.verified_at));
    put("verifiedBy", json!(row.verified_by));
    put("approvalPolicy", row.policy());
    put("approvalInstanceId", json!(row.approval_instance_id));
    put("approval", approval.unwrap_or(Value::Null));
    put("conflictCheckedAt", json!(row.conflict_checked_at));
    put("dryRunResult", dry_run);
    put("backupRef", json!(row.backup_ref));
    put("policyViolation", policy_violation);
    put("cancelledReason", json!(row.cancelled_reason));
    put("closedReason", json!(row.closed_reason));
    put("closureNotes", json!(row.closure_notes));
    put("failureKind", json!(row.failure_kind));
    put("failureNote", json!(row.failure_note));
    put(
        "linkedIncidentIds",
        json!(parse_str_array_json(&row.linked_incident_ids_json)),
    );
    put(
        "linkedProblemIds",
        json!(parse_str_array_json(&row.linked_problem_ids_json)),
    );
    put(
        "linkedRequestIds",
        json!(parse_str_array_json(&row.linked_request_ids_json)),
    );
    put("deviationFromTemplate", json!(row.deviation_from_template));
    put("source", json!(row.source));
    put("externalId", json!(row.external_id));
    put("originSystem", json!(row.origin_system));
    put("originInstance", json!(row.origin_instance));
    put("ownership", json!(row.ownership));
    put("createdBy", json!(row.created_by));
    put("createdAt", json!(row.created_at));
    put("updatedBy", json!(row.updated_by));
    put("updatedAt", json!(row.updated_at));
    put("deletedAt", json!(row.deleted_at));
    put("deletedBy", json!(row.deleted_by));
    // ITSM Step 17 (§4): the pinned check pack + latest pre-check
    // verdict, so the approver sees it on the change record.
    put("checkPackId", json!(row.check_pack_id));
    put("checkPackVersion", json!(row.check_pack_version));
    put(
        "checkParameters",
        serde_json::from_str::<Value>(&row.check_parameters_json).unwrap_or(json!({})),
    );
    put(
        "checkBaselineSnapshotId",
        json!(row.check_baseline_snapshot_id),
    );
    put("checkPreVerdict", json!(row.check_pre_verdict));
    put("checkPreRunId", json!(row.check_pre_run_id));
    // Verification loop (#1): immediate post verdict is NOT the
    // final verdict while a required soak pends (D-V11).
    put("checkPostVerdict", json!(row.check_post_verdict));
    put("checkPostRunId", json!(row.check_post_run_id));
    put("checkFinalVerdict", json!(row.check_final_verdict));
    put("checkFinalRunId", json!(row.check_final_run_id));
    put(
        "verificationFailureReason",
        json!(row.verification_failure_reason),
    );
    put(
        "rollbackLifecycleState",
        json!(row.rollback_lifecycle_state),
    );
    put("rollbackLabel", json!("Restore pre-change configuration"));
    put("rollbackOfferedAt", json!(row.rollback_offered_at));
    put("rollbackAuthorizedBy", json!(row.rollback_authorized_by));
    put("rollbackAuthorizedAt", json!(row.rollback_authorized_at));
    put("rollbackDelegationId", json!(row.rollback_delegation_id));
    put("rollbackExecutedAt", json!(row.rollback_executed_at));
    put("rollbackVerifiedAt", json!(row.rollback_verified_at));
    put("rollbackOutcome", json!(row.rollback_outcome));
    put(
        "rollbackTargets",
        serde_json::from_str::<Value>(&row.rollback_targets_json).unwrap_or(json!([])),
    );
    put(
        "rollbackPerDevice",
        serde_json::from_str::<Value>(&row.rollback_per_device_json).unwrap_or(json!([])),
    );
    put(
        "rollbackVerificationRunId",
        json!(row.rollback_verification_run_id),
    );
    put("steps", json!(steps));
    put("checks", json!(checks));
    put("links", json!(links));
    put("executionLog", json!(exec_log));
    put("customFields", custom_fields);
    Ok(Value::Object(out))
}

/// Load a change for a mutating call that carries no optimistic-
/// concurrency version (comments, links, attachments): ownership is
/// still enforced, version is not.
fn load_change_simple(engine: &Engine, params: &Value) -> Result<ChangeRow, ApiError> {
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let row = load_change(&engine.conn, &id_or_number, false)?;
    check_change_owned(&row)?;
    Ok(row)
}

/// Has an `itsm.change.assessment_completed` event already been
/// emitted for this change? (Assessment completes once, at the first
/// approval request.)
fn assessment_already_completed(conn: &Connection, change_id: &str) -> Result<bool, ApiError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = ?2",
            params![change_id, CHG_EVENT_ASSESSMENT_COMPLETED],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(n > 0)
}

// ---------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct TemplateRow {
    id: String,
    version: i64,
    name: String,
    description: String,
    steps_json: String,
    verification_plan: String,
    backout_plan: String,
    risk_level: String,
    allowed_ci_scope_json: String,
    allowed_windows_json: String,
    approval_policy_id: Option<String>,
    active: bool,
    created_by: String,
    created_at: String,
}

impl TemplateRow {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            version: r.get(1)?,
            name: r.get(2)?,
            description: r.get(3)?,
            steps_json: r.get(4)?,
            verification_plan: r.get(5)?,
            backout_plan: r.get(6)?,
            risk_level: r.get(7)?,
            allowed_ci_scope_json: r.get(8)?,
            allowed_windows_json: r.get(9)?,
            approval_policy_id: r.get(10)?,
            active: r.get::<_, i64>(11)? != 0,
            created_by: r.get(12)?,
            created_at: r.get(13)?,
        })
    }

    fn json(&self) -> Value {
        json!({
            "id": self.id, "version": self.version, "name": self.name,
            "description": self.description,
            "steps": serde_json::from_str::<Value>(&self.steps_json).unwrap_or(json!([])),
            "verificationPlan": self.verification_plan,
            "backoutPlan": self.backout_plan,
            "riskLevel": self.risk_level,
            "allowedCiScope": serde_json::from_str::<Value>(&self.allowed_ci_scope_json).unwrap_or(json!([])),
            "allowedWindows": serde_json::from_str::<Value>(&self.allowed_windows_json).unwrap_or(json!([])),
            "approvalPolicyId": self.approval_policy_id,
            "active": self.active,
            "createdBy": self.created_by, "createdAt": self.created_at,
        })
    }

    fn steps(&self) -> Vec<Value> {
        serde_json::from_str(&self.steps_json).unwrap_or_default()
    }
}

const TEMPLATE_COLS: &str = "id, version, name, description, steps_json, verification_plan, backout_plan, risk_level, allowed_ci_scope_json, allowed_windows_json, approval_policy_id, active, created_by, created_at";

fn load_template(
    conn: &Connection,
    id: &str,
    version: Option<i64>,
) -> Result<TemplateRow, ApiError> {
    let row = match version {
        Some(v) => conn
            .query_row(
                &format!("SELECT {TEMPLATE_COLS} FROM itsm_change_templates WHERE id = ?1 AND version = ?2"),
                params![id, v],
                TemplateRow::from_row,
            )
            .optional()
            .map_err(ApiError::from)?,
        None => conn
            .query_row(
                &format!("SELECT {TEMPLATE_COLS} FROM itsm_change_templates WHERE id = ?1 ORDER BY version DESC LIMIT 1"),
                params![id],
                TemplateRow::from_row,
            )
            .optional()
            .map_err(ApiError::from)?,
    };
    row.ok_or_else(|| ApiError::validation(format!("Change template not found: {id}")))
}

/// Deviation of a Standard instance from its template (Change
/// Management §2 path C / §3): a different CI set, a window outside
/// the template's allowed windows, extra/different steps, or a risk
/// above the template ceiling. Returns a description, or None.
fn template_deviation(
    template: &TemplateRow,
    ci_ids: &[String],
    scheduled_start: Option<&str>,
    scheduled_end: Option<&str>,
    steps: &[Value],
    risk_level: Option<&str>,
) -> Option<String> {
    let scope: Vec<String> =
        serde_json::from_str(&template.allowed_ci_scope_json).unwrap_or_default();
    if !scope.is_empty() {
        for ci in ci_ids {
            if !scope.contains(ci) {
                return Some(format!(
                    "configuration item '{ci}' is outside the template's allowed CI scope"
                ));
            }
        }
    }
    if let Some(risk) = risk_level {
        if let (Some(a), Some(b)) = (risk_rank(risk), risk_rank(&template.risk_level)) {
            if a > b {
                return Some(format!(
                    "risk level '{risk}' exceeds the template ceiling '{}'",
                    template.risk_level
                ));
            }
        }
    }
    let windows: Vec<Value> =
        serde_json::from_str(&template.allowed_windows_json).unwrap_or_default();
    if !windows.is_empty() {
        if let (Some(s), Some(e)) = (scheduled_start, scheduled_end) {
            {
                let (Ok(cs), Ok(ce)) = (parse_instant(s), parse_instant(e)) else {
                    return Some("scheduled window is not a valid instant".to_string());
                };
                let mut inside = false;
                for w in &windows {
                    let (Some(ws), Some(we)) = (
                        w.get("start").and_then(|v| v.as_str()),
                        w.get("end").and_then(|v| v.as_str()),
                    ) else {
                        continue;
                    };
                    if let (Ok(ws), Ok(we)) = (parse_instant(ws), parse_instant(we)) {
                        if cs >= ws && ce <= we {
                            inside = true;
                        }
                    }
                }
                if !inside {
                    return Some(
                        "scheduled window is outside the template's allowed windows".to_string(),
                    );
                }
            }
        }
    }
    let template_steps = template.steps();
    if steps.len() > template_steps.len() {
        return Some(format!(
            "instance has {} steps, template has {} (extra steps void pre-approval)",
            steps.len(),
            template_steps.len()
        ));
    }
    for (i, step) in steps.iter().enumerate() {
        let title = step.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let t_title = template_steps
            .get(i)
            .and_then(|v| v.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if title != t_title {
            return Some(format!(
                "step {} title '{title}' differs from the template step '{t_title}'",
                i + 1
            ));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Approval policy parsing + SoD eligibility
// ---------------------------------------------------------------------------

/// Approval policy supplied inline at approval-request time (no
/// managed policy CRUD in Step 3). Shape:
/// `{ "type": "single"|"sequential"|"parallel",
///    "deciders": ["user", ...],            // single / parallel
///    "steps": [["u1"], ["u2"]],            // sequential
///    "expiryMinutes": 1440, "allowsRetrospective": false,
///    "materialFields": [...] }`
/// `quorum` is refused (SoD R7 deferred).
fn parse_policy(params: &Value) -> Result<Value, ApiError> {
    let policy = params.get("policy").cloned().ok_or_else(|| {
        ApiError::validation("Missing parameter: policy (approval policy object)")
    })?;
    let ptype = policy
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::validation("policy.type is required"))?;
    match ptype {
        "quorum" => {
            return Err(ApiError::validation(
                "Quorum approval policies cannot be created: quorum rules are deferred (SoD R7) and no quorum threshold or procedure is decided yet. Use single, sequential, or parallel.",
            ));
        }
        "single" | "sequential" | "parallel" => {}
        other => {
            return Err(ApiError::validation(format!(
                "Unknown policy type: {other} (expected single, sequential, or parallel)"
            )));
        }
    }
    if ptype == "sequential" {
        let steps = policy
            .get("steps")
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                ApiError::validation(
                    "Sequential policy requires policy.steps (array of decider arrays)",
                )
            })?;
        if steps.is_empty() || steps.len() > 10 {
            return Err(ApiError::validation(
                "Sequential policy requires 1-10 steps",
            ));
        }
        for step in steps {
            let deciders = step.as_array().ok_or_else(|| {
                ApiError::validation("Each sequential step must be an array of decider usernames")
            })?;
            if deciders.is_empty() {
                return Err(ApiError::validation(
                    "Each sequential step needs at least one decider",
                ));
            }
        }
    } else {
        let deciders = policy
            .get("deciders")
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                ApiError::validation(format!(
                    "{ptype} policy requires policy.deciders (array of usernames)"
                ))
            })?;
        if deciders.is_empty() || deciders.len() > 50 {
            return Err(ApiError::validation(
                "policy.deciders requires 1-50 deciders",
            ));
        }
    }
    if let Some(exp) = policy.get("expiryMinutes") {
        let minutes = exp.as_i64().ok_or_else(|| {
            ApiError::validation("policy.expiryMinutes must be an integer number of minutes")
        })?;
        if !(1..=60 * 24 * 30).contains(&minutes) {
            return Err(ApiError::validation(
                "policy.expiryMinutes must be between 1 and 43200",
            ));
        }
    }
    Ok(policy)
}

/// Decider usernames for a given step of a policy.
fn policy_step_deciders(policy: &Value, step: i64) -> Vec<String> {
    match policy.get("type").and_then(|v| v.as_str()) {
        Some("sequential") => policy
            .get("steps")
            .and_then(|v| v.as_array())
            .and_then(|s| s.get(step as usize))
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default(),
        _ => policy
            .get("deciders")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn policy_step_count(policy: &Value) -> i64 {
    match policy.get("type").and_then(|v| v.as_str()) {
        Some("sequential") => policy
            .get("steps")
            .and_then(|v| v.as_array())
            .map(|a| a.len() as i64)
            .unwrap_or(1),
        _ => 1,
    }
}

fn policy_expiry_minutes(policy: &Value) -> i64 {
    policy
        .get("expiryMinutes")
        .and_then(|v| v.as_i64())
        .unwrap_or(24 * 60)
}

fn policy_allows_retrospective(policy: &Value) -> bool {
    policy
        .get("allowsRetrospective")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Eligible deciders for a step: policy deciders who are active users
/// holding `itsm.change:approve`, excluding the requester (SoD R1).
/// Returns (eligible, ineligible-or-unknown deciders named).
fn eligible_deciders(
    engine: &Engine,
    policy: &Value,
    step: i64,
    requester: &str,
) -> Result<(Vec<String>, Vec<String>), ApiError> {
    let deciders = policy_step_deciders(policy, step);
    let holders = users_with_permission(engine, PERM_CHANGE_APPROVE)?;
    let mut eligible = Vec::new();
    let mut excluded = Vec::new();
    for d in deciders {
        if d == requester {
            excluded.push(format!("{d} (requester — SoD R1)"));
        } else if !holders.contains(&d) {
            excluded.push(format!(
                "{d} (not an active user holding itsm.change:approve)"
            ));
        } else {
            eligible.push(d);
        }
    }
    Ok((eligible, excluded))
}

/// Lazy expiry: a pending approval instance past its expiry becomes
/// `expired`, the change returns to `draft` with a note (NOT
/// rejected), and the expiry is audited + emitted. Called at the
/// start of every approval-gated operation. Returns true when an
/// expiry was applied.
fn refresh_approval_expiry(engine: &Engine, row: &ChangeRow) -> Result<bool, ApiError> {
    let Some(instance_id) = &row.approval_instance_id else {
        return Ok(false);
    };
    let Some(inst) = load_approval(&engine.conn, instance_id)? else {
        return Ok(false);
    };
    if inst["state"] != "pending" {
        return Ok(false);
    }
    let Some(expires_at) = inst["expiresAt"].as_str() else {
        return Ok(false);
    };
    let Ok(exp) = parse_instant(expires_at) else {
        return Ok(false);
    };
    if chrono::Utc::now() <= exp {
        return Ok(false);
    }
    let corr = format!("corr_{}", crypto::new_uuid());
    let actor = SessionCtx {
        id: String::new(),
        username: "engine".to_string(),
        roles: vec![],
        permissions: vec![],
        mfa_verified: false,
    };
    let change_id = row.id.clone();
    let change_number = row.number.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "UPDATE itsm_change_approvals SET version = version + 1, state = 'expired' WHERE id = ?1",
            params![instance_id],
        )
        .map_err(ApiError::from)?;
        conn.execute(
            "UPDATE itsm_changes SET lifecycle_state = 'draft', approval_state = 'expired', approval_instance_id = ?1, version = version + 1, updated_by = 'engine', updated_at = ?2 WHERE id = ?3",
            params![instance_id, now_str(), change_id],
        )
        .map_err(ApiError::from)?;
        add_change_activity(
            conn,
            &change_id,
            "approval-expired",
            "engine",
            "Approval expired; change returned to draft (not rejected). A fresh approval may be requested.",
            "internal",
        )?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_APPROVAL_EXPIRED,
            &change_id,
            &actor,
            Some(&corr),
            json!({"number": change_number, "approvalId": instance_id, "expiredAt": expires_at}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        "engine",
        "itsm.change.approval.expired",
        &change_id,
        "success",
        "Approval instance expired; change returned to draft",
    );
    Ok(true)
}

// ---------------------------------------------------------------------------
// Conflict detection (Change Management §7)
// ---------------------------------------------------------------------------

/// One detected conflict (also stored in `itsm_change_conflicts`).
#[derive(Debug, Clone)]
struct ConflictInfo {
    other_type: String,
    other_id: String,
    other_number: Option<String>,
    shared_ci: Vec<String>,
    overlap_start: String,
    overlap_end: String,
    kind: String,
}

fn windows_overlap(a_start: &str, a_end: &str, b_start: &str, b_end: &str) -> bool {
    let (Ok(a_s), Ok(a_e), Ok(b_s), Ok(b_e)) = (
        parse_instant(a_start),
        parse_instant(a_end),
        parse_instant(b_start),
        parse_instant(b_end),
    ) else {
        return false;
    };
    a_s < b_e && b_s < a_e
}

/// Compute conflicts for a change window: overlapping changes on
/// shared CIs, maintenance/blackout/freeze overlap, and approval
/// deadlines. No CMDB exists, so CI-dependency conflicts (a CI that
/// *depends on* a shared CI) cannot be computed — recorded as a
/// Step 4 dependency, never faked.
fn compute_conflicts(
    conn: &Connection,
    change: &ChangeRow,
    start: &str,
    end: &str,
) -> Result<Vec<ConflictInfo>, ApiError> {
    let mut out: Vec<ConflictInfo> = Vec::new();
    let cis = change.ci_ids();
    // Other changes with overlapping windows.
    let mut stmt = conn
        .prepare(
            "SELECT id, number, scheduled_start, scheduled_end, configuration_item_ids_json, lifecycle_state FROM itsm_changes WHERE id != ?1 AND deleted_at IS NULL AND scheduled_start IS NOT NULL AND scheduled_end IS NOT NULL",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![change.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    for row in rows {
        let (id, number, o_start, o_end, o_cis_json, state) = row.map_err(ApiError::from)?;
        if matches!(state.as_str(), "closed" | "cancelled" | "rejected") {
            continue;
        }
        if !windows_overlap(start, end, &o_start, &o_end) {
            continue;
        }
        let o_cis: Vec<String> = parse_str_array_json(&o_cis_json);
        let shared: Vec<String> = cis.iter().filter(|c| o_cis.contains(c)).cloned().collect();
        if shared.is_empty() {
            continue;
        }
        let (os, oe) = overlap_bounds(start, end, &o_start, &o_end);
        out.push(ConflictInfo {
            other_type: "change".to_string(),
            other_id: id,
            other_number: Some(number),
            shared_ci: shared,
            overlap_start: os,
            overlap_end: oe,
            kind: "ci-overlap".to_string(),
        });
    }
    // CI-dependency conflicts (Step 4): an overlapping change on a CI
    // that transitively depends-on / is hosted-on one of this change's
    // CIs (or vice versa) conflicts even with no shared CI. The
    // closure is bounded (depth 10); a change with no CIs, or a
    // database without the CMDB, yields no dependency conflicts.
    if !cis.is_empty() && crate::itsm_step4::table_exists(conn, "itsm_cmdb_rels") {
        let my_closure = crate::itsm_step4::ci_dependency_closure(conn, &cis, 10)?;
        let mut stmt2 = conn
            .prepare(
                "SELECT id, number, scheduled_start, scheduled_end, configuration_item_ids_json, lifecycle_state FROM itsm_changes WHERE id != ?1 AND deleted_at IS NULL AND scheduled_start IS NOT NULL AND scheduled_end IS NOT NULL",
            )
            .map_err(ApiError::from)?;
        let rows2 = stmt2
            .query_map(params![change.id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(ApiError::from)?;
        for row in rows2 {
            let (id, number, o_start, o_end, o_cis_json, state) = row.map_err(ApiError::from)?;
            if matches!(state.as_str(), "closed" | "cancelled" | "rejected") {
                continue;
            }
            if !windows_overlap(start, end, &o_start, &o_end) {
                continue;
            }
            let o_cis: Vec<String> = parse_str_array_json(&o_cis_json);
            if o_cis.is_empty() {
                continue;
            }
            // Direct overlap already reported above; skip it here.
            if cis.iter().any(|c| o_cis.contains(c)) {
                continue;
            }
            let other_closure = crate::itsm_step4::ci_dependency_closure(conn, &o_cis, 10)?;
            let mut related: Vec<String> =
                my_closure.intersection(&other_closure).cloned().collect();
            related.sort();
            if related.is_empty() {
                continue;
            }
            let (os, oe) = overlap_bounds(start, end, &o_start, &o_end);
            out.push(ConflictInfo {
                other_type: "change".to_string(),
                other_id: id,
                other_number: Some(number),
                shared_ci: related,
                overlap_start: os,
                overlap_end: oe,
                kind: "ci-dependency-overlap".to_string(),
            });
        }
    }
    // Calendar entries (maintenance / blackout / freeze).
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, name, ci_scope_json, start_at, end_at FROM itsm_change_calendar WHERE active = 1",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    for row in rows {
        let (id, kind, name, scope_json, c_start, c_end) = row.map_err(ApiError::from)?;
        if !windows_overlap(start, end, &c_start, &c_end) {
            continue;
        }
        let scope: Vec<String> = parse_str_array_json(&scope_json);
        let in_scope = scope.is_empty() || cis.iter().any(|c| scope.contains(c));
        if !in_scope {
            continue;
        }
        let (os, oe) = overlap_bounds(start, end, &c_start, &c_end);
        let conflict_kind = match kind.as_str() {
            "maintenance" => "maintenance-overlap",
            "blackout" => "freeze-overlap",
            "freeze" => "freeze-overlap",
            _ => "calendar-overlap",
        };
        out.push(ConflictInfo {
            other_type: format!("calendar:{kind}"),
            other_id: id,
            other_number: Some(name),
            shared_ci: cis
                .iter()
                .filter(|c| scope.is_empty() || scope.contains(c))
                .cloned()
                .collect(),
            overlap_start: os,
            overlap_end: oe,
            kind: conflict_kind.to_string(),
        });
    }
    // Approval deadline: a pending approval expiring before the window
    // starts is a conflict (the approval cannot cover the window).
    if let Some(instance_id) = &change.approval_instance_id {
        if let Some(inst) = load_approval(conn, instance_id)? {
            if inst["state"] == "pending" {
                if let Some(exp) = inst["expiresAt"].as_str() {
                    if let Ok(exp_dt) = parse_instant(exp) {
                        if let Ok(start_dt) = parse_instant(start) {
                            if exp_dt < start_dt {
                                out.push(ConflictInfo {
                                    other_type: "approval".to_string(),
                                    other_id: instance_id.clone(),
                                    other_number: None,
                                    shared_ci: vec![],
                                    overlap_start: exp.to_string(),
                                    overlap_end: start.to_string(),
                                    kind: "approval-deadline".to_string(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

fn overlap_bounds(a_start: &str, a_end: &str, b_start: &str, b_end: &str) -> (String, String) {
    let start = if a_start > b_start { a_start } else { b_start };
    let end = if a_end < b_end { a_end } else { b_end };
    (start.to_string(), end.to_string())
}

/// Persist freshly computed conflicts (open state), replacing any
/// previously stored open conflicts for this change. Returns the
/// stored conflicts as JSON.
fn store_conflicts(
    conn: &Connection,
    change_id: &str,
    conflicts: &[ConflictInfo],
) -> Result<Vec<Value>, ApiError> {
    conn.execute(
        "DELETE FROM itsm_change_conflicts WHERE change_id = ?1 AND state = 'open'",
        params![change_id],
    )
    .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for c in conflicts {
        let id = crypto::new_uuid();
        conn.execute(
            "INSERT INTO itsm_change_conflicts(id, change_id, other_type, other_id, other_number, shared_ci_json, overlap_start, overlap_end, conflict_kind, state, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'open', ?10)",
            params![id, change_id, c.other_type, c.other_id, c.other_number, to_json_array(&c.shared_ci), c.overlap_start, c.overlap_end, c.kind, now_str()],
        )
        .map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "otherType": c.other_type, "otherId": c.other_id,
            "otherNumber": c.other_number, "sharedCiIds": c.shared_ci,
            "overlapStart": c.overlap_start, "overlapEnd": c.overlap_end,
            "kind": c.kind, "state": "open",
        }));
    }
    Ok(out)
}

fn open_conflicts_of(conn: &Connection, change_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare("SELECT id, other_type, other_id, other_number, shared_ci_json, overlap_start, overlap_end, conflict_kind, state FROM itsm_change_conflicts WHERE change_id = ?1 AND state = 'open' ORDER BY created_at ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![change_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, other_type, other_id, other_number, shared_json, os, oe, kind, state) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "otherType": other_type, "otherId": other_id,
            "otherNumber": other_number,
            "sharedCiIds": parse_str_array_json(&shared_json),
            "overlapStart": os, "overlapEnd": oe, "kind": kind, "state": state,
        }));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Creation (three paths, one model)
// ---------------------------------------------------------------------------

/// A validated scheduled window: (start, end, timezone).
type ScheduledWindow = (Option<String>, Option<String>, Option<String>);

/// Validate a scheduled window from params. Returns
/// (start, end, timezone); both-or-neither; end must be after start.
fn validate_window(params: &Value) -> Result<ScheduledWindow, ApiError> {
    let start = p_opt_str(params, "scheduledStart").map(|s| s.to_string());
    let end = p_opt_str(params, "scheduledEnd").map(|s| s.to_string());
    match (&start, &end) {
        (None, None) => Ok((None, None, None)),
        (Some(_), None) | (None, Some(_)) => Err(ApiError::validation(
            "scheduledStart and scheduledEnd must be supplied together",
        )),
        (Some(s), Some(e)) => {
            let s_dt = parse_instant(s)?;
            let e_dt = parse_instant(e)?;
            if e_dt <= s_dt {
                return Err(ApiError::validation(
                    "scheduledEnd must be after scheduledStart",
                ));
            }
            let tz = match p_opt_str(params, "windowTimezone") {
                Some(t) => valid_timezone(t)?,
                None => "UTC".to_string(),
            };
            Ok((Some(s.clone()), Some(e.clone()), Some(tz)))
        }
    }
}

/// Steps supplied at creation: [{title, ciId?, action?,
/// expectedOutcome?, dryRunSupported?, backupSupported?,
/// lockoutRisk?}]. Titles are required; positions are assigned in
/// order. A step that touches AAA / management access / firewall
/// rules that could sever the operator's own access must be flagged
/// `lockoutRisk: true` (Change Management §6.4) — the flag is the
/// operator's declaration; the engine cannot detect it semantically.
fn parse_steps(params: &Value) -> Result<Vec<Value>, ApiError> {
    let Some(v) = params.get("steps") else {
        return Ok(Vec::new());
    };
    let arr = v
        .as_array()
        .ok_or_else(|| ApiError::validation("steps must be an array"))?;
    if arr.len() > 200 {
        return Err(ApiError::validation("steps: at most 200 steps"));
    }
    let mut out = Vec::new();
    for (i, s) in arr.iter().enumerate() {
        let obj = s
            .as_object()
            .ok_or_else(|| ApiError::validation(format!("steps[{}] must be an object", i)))?;
        let title = obj
            .get("title")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::validation(format!("steps[{}].title is required", i)))?;
        let title = valid_text(title, "step title", 500)?;
        out.push(json!({
            "title": title,
            "ciId": obj.get("ciId").and_then(|v| v.as_str()).unwrap_or(""),
            "action": obj.get("action").and_then(|v| v.as_str()).unwrap_or(""),
            "expectedOutcome": obj.get("expectedOutcome").and_then(|v| v.as_str()).unwrap_or(""),
            "dryRunSupported": obj.get("dryRunSupported").and_then(|v| v.as_bool()).unwrap_or(true),
            "backupSupported": obj.get("backupSupported").and_then(|v| v.as_bool()).unwrap_or(true),
            "lockoutRisk": obj.get("lockoutRisk").and_then(|v| v.as_bool()).unwrap_or(false),
        }));
    }
    Ok(out)
}

fn insert_steps(conn: &Connection, change_id: &str, steps: &[Value]) -> Result<(), ApiError> {
    for (i, step) in steps.iter().enumerate() {
        conn.execute(
            "INSERT INTO itsm_change_steps(id, change_id, position, title, ci_id, action, expected_outcome, state, dry_run_supported, backup_supported, lockout_risk, detail, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8, ?9, ?10, '', ?11, ?11)",
            params![
                crypto::new_uuid(),
                change_id,
                (i + 1) as i64,
                step["title"].as_str().unwrap_or(""),
                {
                    let ci = step["ciId"].as_str().unwrap_or("");
                    if ci.is_empty() { None::<String> } else { Some(ci.to_string()) }
                },
                step["action"].as_str().unwrap_or(""),
                step["expectedOutcome"].as_str().unwrap_or(""),
                if step["dryRunSupported"].as_bool().unwrap_or(true) { 1 } else { 0 },
                if step["backupSupported"].as_bool().unwrap_or(true) { 1 } else { 0 },
                if step["lockoutRisk"].as_bool().unwrap_or(false) { 1 } else { 0 },
                now_str(),
            ],
        )
        .map_err(ApiError::from)?;
    }
    Ok(())
}

fn insert_link_row(
    conn: &Connection,
    change_id: &str,
    target_type: &str,
    target_id: &str,
    link_type: &str,
    actor: &str,
) -> Result<(), ApiError> {
    conn.execute(
        "INSERT OR IGNORE INTO itsm_change_links(id, change_id, target_type, target_id, link_type, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![crypto::new_uuid(), change_id, target_type, target_id, link_type, actor, now_str()],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// Shared creation core for all three paths. `origin` is set by the
/// caller and is immutable afterwards.
#[allow(clippy::too_many_arguments)]
fn create_change_inner(
    engine: &Engine,
    params: &Value,
    ctx: &SessionCtx,
    origin: &str,
    incident_prefill: Option<&IncidentRow>,
) -> Result<Value, ApiError> {
    if params.get("id").is_some() || params.get("number").is_some() {
        return Err(ApiError::validation(
            "id and number are engine-assigned and cannot be supplied by a caller",
        ));
    }
    for key in [
        "lifecycleState",
        "approvalState",
        "executionState",
        "verificationState",
        "rollbackState",
    ] {
        if params.get(key).is_some() {
            return Err(ApiError::validation(format!(
                "{key} is engine-managed and cannot be set by a caller (approval, execution and verification are separate states)"
            )));
        }
    }
    // ITSM Step 17 (§4a): an optional check-pack pin. The pack and
    // version must exist and the version must be published; the pre
    // phase runs after the change row is created (below).
    let check_pack_id: Option<String> = p_opt_str(params, "checkPackId").map(|s| s.to_string());
    let check_pack_version: Option<i64> = params.get("checkPackVersion").and_then(|v| v.as_i64());
    let check_parameters: Value = params.get("checkParameters").cloned().unwrap_or(json!({}));
    if let Some(pack_id) = &check_pack_id {
        let version_no = check_pack_version.unwrap_or(1);
        crate::checks::validate_pack_pin(engine, pack_id, version_no)?;
    }
    let title = valid_text(p_str(params, "title")?, "title", 500)?;
    let description = match p_opt_str(params, "description") {
        Some(d) => valid_text(d, "description", 16 * 1024).unwrap_or_else(|_| d.trim().to_string()),
        None => String::new(),
    };
    let mut change_type = p_str(params, "changeType")
        .map_err(|_| {
            ApiError::validation(
                "Missing or empty parameter: changeType (standard, normal, emergency)",
            )
        })?
        .to_string();
    if !CHANGE_TYPES.contains(&change_type.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown changeType: {change_type} (expected standard, normal, or emergency)"
        )));
    }
    let risk_level = match p_opt_str(params, "riskLevel") {
        Some(r) => {
            if !RISK_LEVELS.contains(&r) {
                return Err(ApiError::validation(format!("Unknown riskLevel: {r}")));
            }
            Some(r.to_string())
        }
        None => None,
    };
    let risk_assessment = p_opt_str(params, "riskAssessment").map(|s| s.trim().to_string());
    let impact_assessment = p_opt_str(params, "impactAssessment").map(|s| s.trim().to_string());
    let implementation_plan = p_opt_str(params, "implementationPlan").map(|s| s.trim().to_string());
    let verification_plan = p_opt_str(params, "verificationPlan").map(|s| s.trim().to_string());
    let backout_plan = p_opt_str(params, "backoutPlan").map(|s| s.trim().to_string());
    let backout_na = p_bool(params, "backoutNotApplicable", false);
    let backout_na_reason = p_opt_str(params, "backoutNotApplicableReason").map(|s| s.to_string());
    if backout_na
        && backout_na_reason
            .as_deref()
            .map(|s| s.trim().is_empty())
            .unwrap_or(true)
    {
        return Err(ApiError::validation(
            "backoutNotApplicableReason is required when backoutNotApplicable is true",
        ));
    }
    let no_ci = p_bool(params, "noCi", false);
    let no_ci_reason = p_opt_str(params, "noCiReason").map(|s| s.to_string());
    if no_ci
        && no_ci_reason
            .as_deref()
            .map(|s| s.trim().is_empty())
            .unwrap_or(true)
    {
        return Err(ApiError::validation(
            "noCiReason is required when noCi is true",
        ));
    }
    let mut ci_ids = parse_str_array(params, "configurationItemIds")?;
    if let Some(inc) = incident_prefill {
        if let Some(ci) = &inc.configuration_item_id {
            if !ci_ids.contains(ci) {
                ci_ids.push(ci.clone());
            }
        }
    }
    if !ci_ids.is_empty() && no_ci {
        return Err(ApiError::validation(
            "configurationItemIds must be empty when noCi is true",
        ));
    }
    let (scheduled_start, scheduled_end, window_tz) = validate_window(params)?;
    let unscheduled = p_bool(params, "unscheduled", false);
    if unscheduled && scheduled_start.is_some() {
        return Err(ApiError::validation(
            "unscheduled changes must not carry a scheduled window",
        ));
    }
    // Linked records. Incidents must exist; problems and requests are
    // resolved to real records in Step 4 (a dangling reference is
    // refused, never stored).
    let mut linked_incidents = parse_str_array(params, "linkedIncidentIds")?;
    if let Some(inc) = incident_prefill {
        if !linked_incidents.contains(&inc.id) {
            linked_incidents.insert(0, inc.id.clone());
        }
    }
    for inc_id in &linked_incidents {
        load_incident(&engine.conn, inc_id, false)
            .map_err(|_| ApiError::validation(format!("Linked incident not found: {inc_id}")))?;
    }
    let mut linked_problems = parse_str_array(params, "linkedProblemIds")?;
    if let Some(pid) = p_opt_str(params, "problemId") {
        let resolved = resolve_problem_ref(&engine.conn, pid)?;
        if !linked_problems.contains(&resolved) {
            linked_problems.push(resolved);
        }
    }
    let mut linked_problems_resolved: Vec<String> = Vec::new();
    for pr in &linked_problems {
        linked_problems_resolved.push(resolve_problem_ref(&engine.conn, pr)?);
    }
    let linked_problems = linked_problems_resolved;
    let linked_requests_raw = parse_str_array(params, "linkedRequestIds")?;
    let mut linked_requests: Vec<String> = Vec::new();
    for rq in &linked_requests_raw {
        linked_requests.push(resolve_request_ref(&engine.conn, rq)?);
    }
    let mut steps = parse_steps(params)?;
    // Approval policy, if supplied at creation (inline policy object).
    let policy_json: Value = match params.get("policy") {
        Some(_) => parse_policy(params)?,
        None => json!({}),
    };
    // Standard changes: template is mandatory, must exist and be
    // active; fields are copied from it.
    let mut template_id: Option<String> = p_opt_str(params, "templateId").map(|s| s.to_string());
    let mut template_version: Option<i64> = p_opt_i64(params, "templateVersion");
    let mut template_row: Option<TemplateRow> = None;
    let mut deviation: Option<String> = None;
    let mut verification_plan_final = verification_plan.clone();
    let mut backout_plan_final = backout_plan.clone();
    if change_type == "standard" || template_id.is_some() {
        let tid = template_id.clone().ok_or_else(|| {
            ApiError::validation("Standard changes require templateId (and templateVersion) of an existing active template")
        })?;
        let tpl = load_template(&engine.conn, &tid, template_version)?;
        if !tpl.active {
            return Err(ApiError::validation(format!(
                "Change template {tid} is deactivated and cannot be instantiated"
            )));
        }
        template_version = Some(tpl.version);
        if verification_plan_final.is_none() {
            verification_plan_final = Some(tpl.verification_plan.clone());
        }
        if backout_plan_final.is_none() {
            backout_plan_final = Some(tpl.backout_plan.clone());
        }
        if steps.is_empty() {
            steps = tpl.steps();
        }
        if risk_level.is_none() {
            // Template risk is a ceiling, not a default: an instance
            // with no assessed risk stays unassessed (null) and must
            // be assessed before approval.
        }
        deviation = template_deviation(
            &tpl,
            &ci_ids,
            scheduled_start.as_deref(),
            scheduled_end.as_deref(),
            &steps,
            risk_level.as_deref(),
        );
        if deviation.is_some() {
            // Deviation voids pre-approval: the instance routes as
            // Normal (Change Management §2 path C).
            change_type = "normal".to_string();
        }
        template_row = Some(tpl);
        template_id = Some(tid);
    }
    let origin_final = if template_id.is_some() && origin == "standalone" {
        "standard-template".to_string()
    } else if !linked_problems.is_empty() && origin == "standalone" {
        // Problem-driven creation: the problem reference was resolved
        // to a real problem record above (Step 4); a dangling
        // reference is refused, never stored.
        "problem".to_string()
    } else {
        origin.to_string()
    };
    let id = crypto::new_uuid();
    let now = now_str();
    let pre_approved = template_row.is_some() && deviation.is_none() && change_type == "standard";
    let approval_state = if pre_approved {
        "approved"
    } else {
        "not-required"
    };
    let change_id = id.clone();
    let change_number_holder: std::cell::Cell<String> = std::cell::Cell::new(String::new());
    let title_c = title.clone();
    let description_c = description.clone();
    let change_type_c = change_type.clone();
    let risk_level_c = risk_level.clone();
    let risk_assessment_c = risk_assessment.clone();
    let impact_assessment_c = impact_assessment.clone();
    let implementation_plan_c = implementation_plan.clone();
    let ci_ids_c = ci_ids.clone();
    let linked_incidents_c = linked_incidents.clone();
    let linked_problems_c = linked_problems.clone();
    let linked_requests_c = linked_requests.clone();
    let steps_c = steps.clone();
    let policy_json_c = policy_json.clone();
    let template_id_c = template_id.clone();
    let deviation_c = deviation.clone();
    let ctx_username = ctx.username.clone();
    let corr = correlation_from(params);
    let instance_id_holder: std::cell::Cell<Option<String>> = std::cell::Cell::new(None);
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let number = next_change_number(conn)?;
        change_number_holder.set(number.clone());
        let mut approval_instance_id: Option<String> = None;
        // The approval instance id is minted first (the change row
        // references it), but the approval row itself is inserted
        // AFTER the change row: itsm_change_approvals.change_id is a
        // foreign key, and inserting it first fails the FK check.
        if pre_approved {
            approval_instance_id = Some(crypto::new_uuid());
        }
        instance_id_holder.set(approval_instance_id.clone());
        conn.execute(
            "INSERT INTO itsm_changes(id, number, version, title, description, change_type, origin, template_id, template_version, requester_id, lifecycle_state, approval_state, execution_state, verification_state, rollback_state, risk_level, risk_assessment, impact_assessment, implementation_plan, verification_plan, backout_plan, backout_not_applicable, backout_not_applicable_reason, configuration_item_ids_json, no_ci, no_ci_reason, scheduled_start, scheduled_end, window_timezone, unscheduled, approval_policy_json, approval_instance_id, linked_incident_ids_json, linked_problem_ids_json, linked_request_ids_json, deviation_from_template, source, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'draft', ?10, 'not-executed', 'not-verified', 'not-required', ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, 'api', ?32, ?33, ?32, ?33)",
            params![
                change_id, number, title_c, description_c, change_type_c, origin_final,
                template_id_c, template_version, ctx_username, approval_state,
                risk_level_c, risk_assessment_c, impact_assessment_c, implementation_plan_c,
                verification_plan_final, backout_plan_final,
                if backout_na { 1 } else { 0 }, backout_na_reason,
                to_json_array(&ci_ids_c), if no_ci { 1 } else { 0 }, no_ci_reason,
                scheduled_start, scheduled_end, window_tz,
                if unscheduled { 1 } else { 0 },
                policy_json_c.to_string(), approval_instance_id,
                to_json_array(&linked_incidents_c), to_json_array(&linked_problems_c), to_json_array(&linked_requests_c),
                deviation_c, ctx_username, now,
            ],
        )
        .map_err(ApiError::from)?;
        if pre_approved {
            // Pre-approved-template instance (Change Management §5.1):
            // the audit trail shows WHY no human approved this
            // instance — a standard change with no approval instance
            // at all would be indistinguishable from a bypass.
            let tpl = template_row.as_ref().unwrap();
            let inst_id = approval_instance_id.clone().unwrap();
            let policy = json!({
                "type": "pre-approved-template",
                "templateId": tpl.id,
                "templateVersion": tpl.version,
                "preApprovedBy": tpl.created_by,
                "approvalPolicyId": tpl.approval_policy_id,
            });
            conn.execute(
                "INSERT INTO itsm_change_approvals(id, change_id, policy_type, policy_json, state, current_step, deciders_json, delegations_json, requested_by, requested_at, decided_at, decided_by, pre_approved_template, template_id, template_version) VALUES (?1, ?2, 'pre-approved-template', ?3, 'approved', 0, '[]', '[]', ?4, ?5, ?5, ?6, 1, ?7, ?8)",
                params![inst_id, change_id, policy.to_string(), ctx_username, now, tpl.created_by, tpl.id, tpl.version],
            )
            .map_err(ApiError::from)?;
        }
        // Backout declared not-applicable: rollback is honestly
        // not-supported from the start (never promised later).
        if backout_na {
            conn.execute(
                "UPDATE itsm_changes SET rollback_state = 'not-supported' WHERE id = ?1",
                params![change_id],
            )
            .map_err(ApiError::from)?;
        }
        insert_steps(conn, &change_id, &steps_c)?;
        for inc_id in &linked_incidents_c {
            let link_type = if incident_prefill.map(|i| i.id.as_str()) == Some(inc_id.as_str()) {
                "fixed-by-change"
            } else {
                "relates-to"
            };
            insert_link_row(
                conn,
                &change_id,
                "incident",
                inc_id,
                link_type,
                &ctx_username,
            )?;
        }
        for pr in &linked_problems_c {
            insert_link_row(conn, &change_id, "problem", pr, "relates-to", &ctx_username)?;
        }
        for rq in &linked_requests_c {
            insert_link_row(conn, &change_id, "request", rq, "relates-to", &ctx_username)?;
        }
        for ci in &ci_ids_c {
            insert_link_row(conn, &change_id, "ci", ci, "depends-on", &ctx_username)?;
        }
        add_change_activity(
            conn,
            &change_id,
            "created",
            &ctx_username,
            "Change created",
            "internal",
        )?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_CREATED,
            &change_id,
            ctx,
            corr.as_deref(),
            json!({
                "number": change_number_holder.take(),
                "changeType": change_type_c,
                "origin": origin_final,
                "riskLevel": risk_level_c,
                "templateId": template_id_c,
                "linkedIncidentIds": linked_incidents_c,
                "linkedProblemIds": linked_problems_c,
                "deviationFromTemplate": deviation_c,
            }),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.create",
        &change_id,
        "success",
        &format!("{origin_final} {change_type}"),
    );
    // ITSM Step 17 (§4a): a pack attached at creation runs its pre
    // phase read-only and the verdict is recorded on the change so
    // the approver sees it. A dispatch failure does not fail the
    // creation — the change is created with verdict 'unevaluated'
    // and the approval gate refuses until a passing run lands.
    if let Some(pack_id) = &check_pack_id {
        let version_no = check_pack_version.unwrap_or(1);
        crate::checks::run_precheck_for_change(
            engine,
            ctx,
            &change_id,
            pack_id,
            version_no,
            &check_parameters,
            &ci_ids,
        );
    }
    let row = load_change(&engine.conn, &change_id, false)?;
    change_json(engine, &row)
}

pub fn create_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.create", Some(PERM_CHANGE_WRITE))?;
    // Origin is engine-assigned: the only caller-supplied origin the
    // public create accepts is "request", from
    // `itsm.request.createChange`, which builds its params on top of
    // the caller's session and routes through this same path (normal
    // approval path, never bypassed). Any other supplied origin is
    // refused rather than stored.
    let origin = match p_opt_str(params, "origin") {
        Some("request") => "request",
        Some(other) => {
            return Err(ApiError::validation(format!(
                "origin is engine-assigned and cannot be set to '{other}' by a caller"
            )))
        }
        None => "standalone",
    };
    create_change_inner(engine, params, &ctx, origin, None)
}

pub fn create_change_from_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.createFromIncident",
        Some(PERM_CHANGE_WRITE),
    )?;
    let incident_id = p_str(params, "incidentId")
        .or_else(|_| p_str(params, "incidentNumber"))?
        .to_string();
    let inc = load_incident(&engine.conn, &incident_id, false)?;
    // Pre-fill title/description/link/CI context from the incident.
    // The link is evidence, not approval: the change still needs its
    // own approval for its type.
    let mut merged = params.clone();
    if merged.get("title").is_none() {
        merged["title"] = json!(format!("Change to resolve {}: {}", inc.number, inc.title));
    }
    if merged.get("description").is_none() {
        merged["description"] = json!(inc.description.clone());
    }
    create_change_inner(engine, &merged, &ctx, "incident", Some(&inc))
}

pub fn get_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.change.get", Some(PERM_CHANGE_READ))?;
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let include_deleted = p_bool(params, "includeDeleted", false);
    let row = load_change(&engine.conn, &id_or_number, include_deleted)?;
    change_json(engine, &row)
}


/// Rust-authoritative change-approval eligibility for the caller.
fn change_approval_eligibility(ctx: &SessionCtx, row: &ChangeRow, inst: &Value) -> (bool, Option<String>) {
    if !ctx.has(PERM_CHANGE_APPROVE) {
        return (false, Some(format!("Requires the {PERM_CHANGE_APPROVE} permission.")));
    }
    if row.approval_state != "pending" || inst["state"] != "pending" {
        return (false, Some("This change has no pending approval to decide.".into()));
    }
    if ctx.username == row.requester_id || ctx.username == row.created_by {
        return (false, Some("You requested this change — the requester cannot approve their own change (separation of duties, rule R1).".into()));
    }
    let policy = &inst["policy"];
    let current_step = inst["currentStep"].as_i64().unwrap_or(0);
    let step_deciders = policy_step_deciders(policy, current_step);
    let delegations: Vec<Value> = inst["delegations"].as_array().cloned().unwrap_or_default();
    let is_step = step_deciders.contains(&ctx.username);
    let delegate_from = delegations.iter().find(|d| d["to"].as_str() == Some(ctx.username.as_str()) && d["stepIndex"].as_i64() == Some(current_step) && step_deciders.iter().any(|s| Some(s.as_str()) == d["from"].as_str())).and_then(|d| d["from"].as_str().map(|x| x.to_string()));
    if !is_step && delegate_from.is_none() {
        return (false, Some("You are not a decider on this change's current approval step.".into()));
    }
    let slot = if is_step { ctx.username.clone() } else { delegate_from.unwrap() };
    let decisions: Vec<Value> = inst["decisions"].as_array().cloned().unwrap_or_default();
    if slot_decided(&decisions, &slot, current_step).is_some() {
        return (false, Some("You have already recorded a decision on this approval.".into()));
    }
    (true, None)
}

pub fn list_changes(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.list", Some(PERM_CHANGE_READ))?;
    // Expiry reconcile on read: pending approvals past expiry are
    // expired (change back to draft) before listing/counting, so
    // the pending queue never shows dead approvals.
    {
        let mut stmt = engine.conn.prepare(&format!("SELECT {CHANGE_COLS} FROM itsm_changes WHERE approval_state = 'pending' AND deleted_at IS NULL")).map_err(ApiError::from)?;
        let rows = stmt.query_map([], ChangeRow::from_row).map_err(ApiError::from)?;
        let mut pending_rows = Vec::new();
        for r in rows { pending_rows.push(r.map_err(ApiError::from)?); }
        drop(stmt);
        for r in &pending_rows { let _ = refresh_approval_expiry(engine, r)?; }
    }
    if let Some(s) = p_opt_str(params, "lifecycleState") {
        if ChangeState::from_str(s).is_none() {
            return Err(ApiError::validation(format!("Unknown lifecycleState: {s}")));
        }
    }
    if let Some(s) = p_opt_str(params, "changeType") {
        if !CHANGE_TYPES.contains(&s) {
            return Err(ApiError::validation(format!("Unknown changeType: {s}")));
        }
    }
    if let Some(s) = p_opt_str(params, "riskLevel") {
        if !RISK_LEVELS.contains(&s) {
            return Err(ApiError::validation(format!("Unknown riskLevel: {s}")));
        }
    }
    let limit = p_opt_i64(params, "limit").unwrap_or(50).clamp(1, 200);
    let offset = p_opt_i64(params, "offset").unwrap_or(0).max(0);
    let include_deleted = p_bool(params, "includeDeleted", false);
    let mut conds: Vec<String> = Vec::new();
    let mut args: Vec<String> = Vec::new();
    if !include_deleted {
        conds.push("deleted_at IS NULL".to_string());
    }
    for (key, col) in [
        ("lifecycleState", "lifecycle_state"),
        ("changeType", "change_type"),
        ("riskLevel", "risk_level"),
        ("requesterId", "requester_id"),
        ("approvalState", "approval_state"),
        ("executionState", "execution_state"),
        ("verificationState", "verification_state"),
    ] {
        if let Some(v) = p_opt_str(params, key) {
            conds.push(format!("{col} = ?{}", args.len() + 1));
            args.push(v.to_string());
        }
    }
    let where_sql = if conds.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conds.join(" AND "))
    };
    let total: i64 = engine
        .conn
        .query_row(
            &format!("SELECT COUNT(*) FROM itsm_changes {where_sql}"),
            rusqlite::params_from_iter(args.iter()),
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let sql = format!(
        "SELECT {CHANGE_COLS} FROM itsm_changes {where_sql} ORDER BY created_at DESC, number DESC LIMIT {limit} OFFSET {offset}"
    );
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), ChangeRow::from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let row = row.map_err(ApiError::from)?;
        let mut v = change_json(engine, &row)?;
        // Rust-authoritative eligibility for the caller.
        if let Some(ap) = v.get_mut("approval").and_then(|a| a.as_object_mut()) {
            let (eligible, reason) = change_approval_eligibility(&ctx, &row, &Value::Object(ap.clone()));
            ap.insert("eligible".into(), json!(eligible));
            ap.insert("blockReason".into(), json!(reason));
        }
        out.push(v);
    }
    Ok(json!({"changes": out, "total": total, "limit": limit, "offset": offset}))
}

// ---------------------------------------------------------------------------
// Update (material edits trigger revalidation; see §5.6)
// ---------------------------------------------------------------------------

/// Required fields that must be complete before a change may leave
/// `draft` for `pending-approval` (Change Management §4). Emergency
/// changes may be created with a reduced set, but must complete these
/// before closure (enforced in `close_change`).
fn pending_approval_requirements(row: &ChangeRow) -> Result<(), ApiError> {
    let mut missing: Vec<&str> = Vec::new();
    if row.risk_level.is_none() {
        missing.push("riskLevel");
    }
    if row
        .risk_assessment
        .as_deref()
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
    {
        missing.push("riskAssessment");
    }
    if row
        .impact_assessment
        .as_deref()
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
    {
        missing.push("impactAssessment");
    }
    if row
        .implementation_plan
        .as_deref()
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
    {
        missing.push("implementationPlan");
    }
    if row
        .verification_plan
        .as_deref()
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
    {
        missing.push("verificationPlan");
    }
    if row
        .backout_plan
        .as_deref()
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
        && !row.backout_not_applicable
    {
        missing.push("backoutPlan (or backoutNotApplicable with a reason)");
    }
    if row.ci_ids().is_empty() && !row.no_ci {
        missing.push("configurationItemIds (or noCi with a reason)");
    }
    if !missing.is_empty() {
        return Err(ApiError::validation(format!(
            "Cannot request approval: missing required fields: {}",
            missing.join(", ")
        )));
    }
    Ok(())
}

fn closure_requirements(row: &ChangeRow) -> Result<(), ApiError> {
    pending_approval_requirements(row)?;
    if row.change_type == "emergency" {
        // Emergency creation allows a reduced set; closure does not.
        if row.description.trim().is_empty() {
            return Err(ApiError::validation(
                "Cannot close: emergency change is missing description (required before closure)",
            ));
        }
    }
    if !row.unscheduled && (row.scheduled_start.is_none() || row.scheduled_end.is_none()) {
        return Err(ApiError::validation(
            "Cannot close: change has no scheduled window and is not marked unscheduled",
        ));
    }
    Ok(())
}

pub fn update_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.update", Some(PERM_CHANGE_WRITE))?;
    let row = load_change(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_change_owned(&row)?;
    check_change_version(&row, params)?;
    for key in [
        "lifecycleState",
        "approvalState",
        "executionState",
        "verificationState",
        "rollbackState",
        "origin",
        "templateId",
        "templateVersion",
        "requesterId",
    ] {
        if params.get(key).is_some() {
            return Err(ApiError::validation(format!(
                "{key} is engine-managed or immutable and cannot be set by update"
            )));
        }
    }
    let state = row.state();
    if state.is_terminal() {
        return Err(ApiError::validation(format!(
            "Change {} is terminal ({}) and cannot be edited",
            row.number, row.lifecycle_state
        )));
    }
    if matches!(
        state,
        ChangeState::InExecution
            | ChangeState::Executed
            | ChangeState::Verified
            | ChangeState::Failed
    ) {
        return Err(ApiError::validation(format!(
            "Change {} is {} and cannot be edited directly; use rework (executed → in-execution) or a new change",
            row.number, row.lifecycle_state
        )));
    }
    // New values (absent = unchanged).
    let new_title = match p_opt_str(params, "title") {
        Some(t) => Some(valid_text(t, "title", 500)?),
        None => None,
    };
    let new_description = p_opt_str(params, "description").map(|d| d.trim().to_string());
    let new_risk = match p_opt_str(params, "riskLevel") {
        Some(r) => {
            if !RISK_LEVELS.contains(&r) {
                return Err(ApiError::validation(format!("Unknown riskLevel: {r}")));
            }
            Some(r.to_string())
        }
        None => None,
    };
    let new_change_type = match p_opt_str(params, "changeType") {
        Some(t) => {
            if !CHANGE_TYPES.contains(&t) {
                return Err(ApiError::validation(format!("Unknown changeType: {t}")));
            }
            Some(t.to_string())
        }
        None => None,
    };
    let new_ci_ids = match params.get("configurationItemIds") {
        Some(_) => Some(parse_str_array(params, "configurationItemIds")?),
        None => None,
    };
    let new_no_ci = params.get("noCi").and_then(|v| v.as_bool());
    let new_no_ci_reason = p_opt_str(params, "noCiReason").map(|s| s.to_string());
    let new_impl = p_opt_str(params, "implementationPlan").map(|s| s.trim().to_string());
    let new_risk_assessment = p_opt_str(params, "riskAssessment").map(|s| s.trim().to_string());
    let new_impact = p_opt_str(params, "impactAssessment").map(|s| s.trim().to_string());
    let new_verif_plan = p_opt_str(params, "verificationPlan").map(|s| s.trim().to_string());
    let new_backout = p_opt_str(params, "backoutPlan").map(|s| s.trim().to_string());
    let new_backout_na = params.get("backoutNotApplicable").and_then(|v| v.as_bool());
    let new_backout_na_reason =
        p_opt_str(params, "backoutNotApplicableReason").map(|s| s.to_string());
    let (new_start, new_end, new_tz) =
        match (params.get("scheduledStart"), params.get("scheduledEnd")) {
            (None, None) => (
                None,
                None,
                p_opt_str(params, "windowTimezone").map(|s| s.to_string()),
            ),
            _ => {
                let start = p_opt_str(params, "scheduledStart").map(|s| s.to_string());
                let end = p_opt_str(params, "scheduledEnd").map(|s| s.to_string());
                // A partial window edit reuses the stored other end.
                let start = start.or_else(|| row.scheduled_start.clone());
                let end = end.or_else(|| row.scheduled_end.clone());
                let mut merged = params.clone();
                if let Some(s) = &start {
                    merged["scheduledStart"] = json!(s);
                }
                if let Some(e) = &end {
                    merged["scheduledEnd"] = json!(e);
                }
                let (s, e, _) = validate_window(&merged)?;
                (
                    s,
                    e,
                    p_opt_str(params, "windowTimezone").map(|s| s.to_string()),
                )
            }
        };
    let new_unscheduled = params.get("unscheduled").and_then(|v| v.as_bool());
    let new_steps = match params.get("steps") {
        Some(_) => {
            if state != ChangeState::Draft {
                return Err(ApiError::validation(
                    "Steps may only be replaced while the change is in draft; after that, use rework or a new change",
                ));
            }
            Some(parse_steps(params)?)
        }
        None => None,
    };
    let new_policy = match params.get("policy") {
        Some(_) => Some(parse_policy(params)?),
        None => None,
    };
    // Material-field detection (Change Management §5.6).
    let mut material_changed: Vec<&str> = Vec::new();
    if let Some(v) = &new_ci_ids {
        if *v != row.ci_ids() {
            material_changed.push("configurationItemIds");
        }
    }
    if let Some(v) = &new_start {
        if Some(v) != row.scheduled_start.as_ref() {
            material_changed.push("scheduledStart");
        }
    }
    if let Some(v) = &new_end {
        if Some(v) != row.scheduled_end.as_ref() {
            material_changed.push("scheduledEnd");
        }
    }
    if let Some(v) = &new_impl {
        if Some(v) != row.implementation_plan.as_ref() {
            material_changed.push("implementationPlan");
        }
    }
    if let Some(v) = &new_risk {
        if Some(v) != row.risk_level.as_ref() {
            material_changed.push("riskLevel");
        }
    }
    if let Some(v) = &new_change_type {
        if *v != row.change_type {
            material_changed.push("changeType");
        }
    }
    if state == ChangeState::PendingApproval && !material_changed.is_empty() {
        return Err(ApiError::validation(format!(
            "Material fields ({}) cannot be edited while approval is pending; revoke the pending approval first, edit, then request approval again",
            material_changed.join(", ")
        )));
    }
    if let Some(t) = &new_change_type {
        if *t != row.change_type && state != ChangeState::Draft {
            // Changing type after approval voids the approval; the
            // revalidation path below handles it (material edit).
        }
        if *t == "standard" && row.template_id.is_none() {
            return Err(ApiError::validation(
                "changeType cannot become standard without a templateId; standard changes require an existing active template",
            ));
        }
    }
    // Standard-template deviation on the edited values.
    let mut deviation: Option<String> = row.deviation_from_template.clone();
    let mut becomes_normal = false;
    if row.change_type == "standard" || new_change_type.as_deref() == Some("standard") {
        if let Some(tid) = &row.template_id {
            if let Ok(tpl) = load_template(&engine.conn, tid, row.template_version) {
                let eff_ci = new_ci_ids.clone().unwrap_or_else(|| row.ci_ids());
                let eff_start = new_start.clone().or_else(|| row.scheduled_start.clone());
                let eff_end = new_end.clone().or_else(|| row.scheduled_end.clone());
                let eff_risk = new_risk.clone().or_else(|| row.risk_level.clone());
                let eff_steps: Vec<Value> = match &new_steps {
                    Some(s) => s.clone(),
                    None => change_steps_of(&engine.conn, &row.id)?
                        .into_iter()
                        .map(|s| json!({"title": s["title"]}))
                        .collect(),
                };
                deviation = template_deviation(
                    &tpl,
                    &eff_ci,
                    eff_start.as_deref(),
                    eff_end.as_deref(),
                    &eff_steps,
                    eff_risk.as_deref(),
                );
                if deviation.is_some() && row.change_type == "standard" {
                    becomes_normal = true;
                }
            }
        }
    }
    let changed_fields: Vec<String> = {
        let mut f: Vec<String> = Vec::new();
        if new_title.is_some() {
            f.push("title".to_string());
        }
        if new_description.is_some() {
            f.push("description".to_string());
        }
        if new_risk.is_some() {
            f.push("riskLevel".to_string());
        }
        if new_change_type.is_some() {
            f.push("changeType".to_string());
        }
        if new_ci_ids.is_some() {
            f.push("configurationItemIds".to_string());
        }
        if new_no_ci.is_some() {
            f.push("noCi".to_string());
        }
        if new_impl.is_some() {
            f.push("implementationPlan".to_string());
        }
        if new_risk_assessment.is_some() {
            f.push("riskAssessment".to_string());
        }
        if new_impact.is_some() {
            f.push("impactAssessment".to_string());
        }
        if new_verif_plan.is_some() {
            f.push("verificationPlan".to_string());
        }
        if new_backout.is_some() {
            f.push("backoutPlan".to_string());
        }
        if new_start.is_some() {
            f.push("scheduledStart".to_string());
        }
        if new_end.is_some() {
            f.push("scheduledEnd".to_string());
        }
        if new_steps.is_some() {
            f.push("steps".to_string());
        }
        if new_policy.is_some() {
            f.push("approvalPolicy".to_string());
        }
        f
    };
    if changed_fields.is_empty()
        && new_tz.is_none()
        && new_no_ci_reason.is_none()
        && new_backout_na.is_none()
        && new_backout_na_reason.is_none()
        && new_unscheduled.is_none()
    {
        return Err(ApiError::validation(
            "update_change: no editable fields supplied",
        ));
    }
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let revalidation_needed = !material_changed.is_empty()
        && matches!(state, ChangeState::Approved | ChangeState::Scheduled);
    let material_list = material_changed.join(", ");
    let corr = correlation_from(params);
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        if let Some(v) = &new_title {
            conn.execute(
                "UPDATE itsm_changes SET title = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_description {
            conn.execute(
                "UPDATE itsm_changes SET description = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_risk {
            conn.execute(
                "UPDATE itsm_changes SET risk_level = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_change_type {
            conn.execute(
                "UPDATE itsm_changes SET change_type = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_ci_ids {
            conn.execute(
                "UPDATE itsm_changes SET configuration_item_ids_json = ?1 WHERE id = ?2",
                params![to_json_array(v), row_id],
            )
            .map_err(ApiError::from)?;
            conn.execute(
                "DELETE FROM itsm_change_links WHERE change_id = ?1 AND target_type = 'ci'",
                params![row_id],
            )
            .map_err(ApiError::from)?;
            for ci in v {
                insert_link_row(conn, &row_id, "ci", ci, "depends-on", &ctx_username)?;
            }
        }
        if let Some(v) = new_no_ci {
            conn.execute(
                "UPDATE itsm_changes SET no_ci = ?1 WHERE id = ?2",
                params![if v { 1 } else { 0 }, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_no_ci_reason {
            conn.execute(
                "UPDATE itsm_changes SET no_ci_reason = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_impl {
            conn.execute(
                "UPDATE itsm_changes SET implementation_plan = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_risk_assessment {
            conn.execute(
                "UPDATE itsm_changes SET risk_assessment = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_impact {
            conn.execute(
                "UPDATE itsm_changes SET impact_assessment = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_verif_plan {
            conn.execute(
                "UPDATE itsm_changes SET verification_plan = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_backout {
            conn.execute(
                "UPDATE itsm_changes SET backout_plan = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = new_backout_na {
            conn.execute(
                "UPDATE itsm_changes SET backout_not_applicable = ?1 WHERE id = ?2",
                params![if v { 1 } else { 0 }, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_backout_na_reason {
            conn.execute(
                "UPDATE itsm_changes SET backout_not_applicable_reason = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_start {
            conn.execute(
                "UPDATE itsm_changes SET scheduled_start = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_end {
            conn.execute(
                "UPDATE itsm_changes SET scheduled_end = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_tz {
            conn.execute(
                "UPDATE itsm_changes SET window_timezone = ?1 WHERE id = ?2",
                params![valid_timezone(v)?, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = new_unscheduled {
            conn.execute(
                "UPDATE itsm_changes SET unscheduled = ?1 WHERE id = ?2",
                params![if v { 1 } else { 0 }, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &new_policy {
            conn.execute(
                "UPDATE itsm_changes SET approval_policy_json = ?1 WHERE id = ?2",
                params![v.to_string(), row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(s) = &new_steps {
            conn.execute(
                "DELETE FROM itsm_change_steps WHERE change_id = ?1",
                params![row_id],
            )
            .map_err(ApiError::from)?;
            insert_steps(conn, &row_id, s)?;
        }
        if becomes_normal {
            conn.execute(
                "UPDATE itsm_changes SET change_type = 'normal', deviation_from_template = ?1 WHERE id = ?2",
                params![deviation.clone(), row_id],
            )
            .map_err(ApiError::from)?;
            // The pre-approved instance is void: revoke it, and the
            // change loses its approved state.
            if let Some(inst_id) = &row.approval_instance_id {
                conn.execute(
                    "UPDATE itsm_change_approvals SET version = version + 1, state = 'revoked', revoked_by = ?1, revoked_reason = 'template deviation: instance routes as Normal' WHERE id = ?2 AND state = 'approved'",
                    params![ctx_username, inst_id],
                )
                .map_err(ApiError::from)?;
            }
            conn.execute(
                "UPDATE itsm_changes SET approval_state = 'not-required', approval_instance_id = NULL WHERE id = ?1",
                params![row_id],
            )
            .map_err(ApiError::from)?;
            add_change_activity(
                conn,
                &row_id,
                "deviation",
                &ctx_username,
                "Instance deviated from its standard template; pre-approval voided, change routes as Normal.",
                "internal",
            )?;
            enqueue_change_event(
                conn,
                &engine.instance_id,
                CHG_EVENT_APPROVAL_REVOKED,
                &row_id,
                &ctx,
                corr.as_deref(),
                json!({"number": row_number, "approvalId": row.approval_instance_id, "reason": "template-deviation"}),
            )?;
        } else if let Some(d) = &deviation {
            conn.execute(
                "UPDATE itsm_changes SET deviation_from_template = ?1 WHERE id = ?2",
                params![d, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if revalidation_needed {
            let reason = format!("Material fields changed after approval: {material_list}");
            if let Some(inst_id) = &row.approval_instance_id {
                conn.execute(
                    "UPDATE itsm_change_approvals SET version = version + 1, state = 'revalidation-required', revalidation_reason = ?1 WHERE id = ?2 AND state = 'approved'",
                    params![reason, inst_id],
                )
                .map_err(ApiError::from)?;
            }
            conn.execute(
                "UPDATE itsm_changes SET approval_state = 'revalidation-required' WHERE id = ?1",
                params![row_id],
            )
            .map_err(ApiError::from)?;
            add_change_activity(
                conn,
                &row_id,
                "revalidation-required",
                &ctx_username,
                &reason,
                "internal",
            )?;
        }
        bump_change_version(conn, &row, &ctx_username)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_UPDATED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "changedFields": changed_fields, "updatedBy": ctx_username, "revalidationRequired": revalidation_needed, "deviationFromTemplate": deviation}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.update",
        &row_id,
        "success",
        &format!("fields: {}", changed_fields.join(",")),
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

// ---------------------------------------------------------------------------
// Shared lifecycle helpers (used by both .transition and the dedicated
// methods, so the rules live in exactly one place)
// ---------------------------------------------------------------------------

/// Schedule an approved change. Freeze/blackout overlap is a hard
/// refusal; CI/maintenance/approval-deadline conflicts are refusals
/// unless explicitly overridden with a reason (audited, conflict
/// marked overridden-with-reason).
fn do_schedule(
    engine: &Engine,
    ctx: &SessionCtx,
    row: &ChangeRow,
    params: &Value,
) -> Result<(), ApiError> {
    if row.unscheduled {
        return Err(ApiError::validation(
            "Standard on-demand changes skip scheduling (approved → in-execution); use itsm.change.execute directly",
        ));
    }
    let (Some(start), Some(end)) = (row.scheduled_start.clone(), row.scheduled_end.clone()) else {
        return Err(ApiError::validation(
            "Cannot schedule: no scheduled window set (set scheduledStart/scheduledEnd first, or mark the change unscheduled for standard on-demand execution)",
        ));
    };
    let conflicts = compute_conflicts(&engine.conn, row, &start, &end)?;
    let stored = store_conflicts(&engine.conn, &row.id, &conflicts)?;
    let has_freeze = conflicts.iter().any(|c| c.kind == "freeze-overlap");
    if has_freeze {
        return Err(ApiError::validation(
            "Cannot schedule: change window overlaps a freeze/blackout period (hard refusal; emergency freeze override is an unresolved decision — see Change Management §7.3)",
        ));
    }
    let blocking: Vec<&ConflictInfo> = conflicts
        .iter()
        .filter(|c| c.kind != "freeze-overlap")
        .collect();
    let override_ok = p_bool(params, "overrideConflicts", false);
    let override_reason = p_opt_str(params, "overrideReason").unwrap_or("").trim();
    if !blocking.is_empty() && !override_ok {
        let names: Vec<String> = blocking
            .iter()
            .map(|c| {
                format!(
                    "{} ({})",
                    c.kind,
                    c.other_number.clone().unwrap_or_default()
                )
            })
            .collect();
        return Err(ApiError::validation(format!(
            "Cannot schedule: unresolved conflicts: {}. Pass overrideConflicts=true with overrideReason to accept them explicitly (audited).",
            names.join("; ")
        )));
    }
    if !blocking.is_empty() && override_reason.is_empty() {
        return Err(ApiError::validation(
            "overrideReason is required when overriding conflicts",
        ));
    }
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        if override_ok {
            conn.execute(
                "UPDATE itsm_change_conflicts SET state = 'overridden-with-reason', resolver = ?1, reason = ?2, resolved_at = ?3 WHERE change_id = ?4 AND state = 'open'",
                params![ctx_username, override_reason, now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        }
        conn.execute(
            "UPDATE itsm_changes SET lifecycle_state = 'scheduled', conflict_checked_at = ?1 WHERE id = ?2",
            params![now_str(), row_id],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, row, &ctx_username)?;
        add_change_activity(
            conn,
            &row_id,
            "scheduled",
            &ctx_username,
            "Change scheduled",
            "internal",
        )?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_SCHEDULED,
            &row_id,
            ctx,
            corr.as_deref(),
            json!({"number": row_number, "scheduledStart": start, "scheduledEnd": end, "conflictsOverridden": override_ok, "conflicts": stored}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.schedule",
        &row_id,
        "success",
        &format!("window {start} to {end}"),
    );
    Ok(())
}

fn do_cancel(
    engine: &Engine,
    ctx: &SessionCtx,
    row: &ChangeRow,
    params: &Value,
) -> Result<(), ApiError> {
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        // Cancelling revokes the approval automatically (§5.6). The
        // change's approvalState follows the instance: when an
        // approved/pending/revalidation-required instance is revoked
        // here, the change reads `revoked` instead of still claiming
        // `approved` while its instance is revoked.
        let revoked = if let Some(inst_id) = &row.approval_instance_id {
            conn.execute(
                "UPDATE itsm_change_approvals SET version = version + 1, state = 'revoked', revoked_by = ?1, revoked_reason = 'change cancelled' WHERE id = ?2 AND state IN ('approved', 'pending', 'revalidation-required')",
                params![ctx_username, inst_id],
            )
            .map_err(ApiError::from)?
        } else {
            0
        };
        if revoked > 0 {
            conn.execute(
                "UPDATE itsm_changes SET approval_state = 'revoked' WHERE id = ?1",
                params![row_id],
            )
            .map_err(ApiError::from)?;
        }
        conn.execute(
            "UPDATE itsm_changes SET lifecycle_state = 'cancelled', cancelled_reason = ?1 WHERE id = ?2",
            params![reason, row_id],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, row, &ctx_username)?;
        add_change_activity(
            conn,
            &row_id,
            "cancelled",
            &ctx_username,
            "Change cancelled",
            "internal",
        )?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_CANCELLED,
            &row_id,
            ctx,
            corr.as_deref(),
            json!({"number": row_number, "reasonCode": "cancelled", "cancelledBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.cancel",
        &row_id,
        "success",
        "cancelled",
    );
    Ok(())
}

fn do_close(
    engine: &Engine,
    ctx: &SessionCtx,
    row: &ChangeRow,
    params: &Value,
) -> Result<(), ApiError> {
    closure_requirements(row)?;
    if !matches!(
        row.rollback_state.as_str(),
        "not-required" | "completed" | "not-supported"
    ) {
        return Err(ApiError::validation(format!(
            "Cannot close: rollback state is '{}' — resolve the rollback (completed, or confirmed not needed) before closure",
            row.rollback_state
        )));
    }
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let notes = p_opt_str(params, "closureNotes").unwrap_or("").to_string();
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "UPDATE itsm_changes SET lifecycle_state = 'closed', closed_reason = ?1, closure_notes = ?2 WHERE id = ?3",
            params![reason, notes, row_id],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, row, &ctx_username)?;
        add_change_activity(
            conn,
            &row_id,
            "closed",
            &ctx_username,
            "Change closed",
            "internal",
        )?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_CLOSED,
            &row_id,
            ctx,
            corr.as_deref(),
            json!({"number": row_number, "closedBy": ctx_username, "closureCode": "verified-closed"}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.close",
        &row_id,
        "success",
        "closed",
    );
    Ok(())
}

pub fn transition_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.transition", Some(PERM_CHANGE_WRITE))?;
    let row = load_change(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_change_owned(&row)?;
    check_change_version(&row, params)?;
    let _ = refresh_approval_expiry(engine, &row)?;
    let row = load_change(&engine.conn, &row.id, false)?;
    let to = p_str(params, "toState")?.to_string();
    let to_state = ChangeState::from_str(&to)
        .ok_or_else(|| ApiError::validation(format!("Unknown toState: {to}")))?;
    let from = row.state();
    if from.is_terminal() {
        return Err(ApiError::validation(format!(
            "Change {} is terminal ({}) — no transition leaves a terminal state",
            row.number, row.lifecycle_state
        )));
    }
    match (from, to_state) {
        (ChangeState::Draft, ChangeState::PendingApproval) => {
            let Some(inst_id) = &row.approval_instance_id else {
                return Err(ApiError::validation(
                    "Cannot move to pending-approval: no approval has been requested — use itsm.change.requestApproval first",
                ));
            };
            let inst = load_approval(&engine.conn, inst_id)?
                .ok_or_else(|| ApiError::validation("Approval instance not found"))?;
            if inst["state"] != "pending" {
                return Err(ApiError::validation(format!(
                    "Cannot move to pending-approval: approval instance is '{}'",
                    inst["state"].as_str().unwrap_or("?")
                )));
            }
            // requestApproval already moved the lifecycle; this is a
            // no-op confirmation.
            return change_json(engine, &row);
        }
        (ChangeState::Approved, ChangeState::Scheduled) => {
            do_schedule(engine, &ctx, &row, params)?;
        }
        (ChangeState::Executed, ChangeState::InExecution) => {
            let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
            let corr = correlation_from(params);
            let row_id = row.id.clone();
            let row_number = row.number.clone();
            let ctx_username = ctx.username.clone();
            in_tx(engine, |engine| {
                let conn = &engine.conn;
                conn.execute(
                    "UPDATE itsm_changes SET lifecycle_state = 'in-execution', execution_state = 'in-execution', verification_state = 'not-verified' WHERE id = ?1",
                    params![row_id],
                )
                .map_err(ApiError::from)?;
                bump_change_version(conn, &row, &ctx_username)?;
                add_change_activity(
                    conn,
                    &row_id,
                    "rework",
                    &ctx_username,
                    "Rework after failed verification",
                    "internal",
                )?;
                enqueue_change_event(
                    conn,
                    &engine.instance_id,
                    CHG_EVENT_UPDATED,
                    &row_id,
                    &ctx,
                    corr.as_deref(),
                    json!({"number": row_number, "fromLifecycle": "executed", "toLifecycle": "in-execution", "updatedBy": ctx_username}),
                )?;
                Ok(())
            })?;
            let _ = engine.audit(
                &ctx.username,
                "itsm.change.rework",
                &row_id,
                "success",
                &reason,
            );
        }
        (ChangeState::Failed, ChangeState::Draft) => {
            // Re-plan: return to draft as a new planning round; the
            // change needs a fresh approval (approvalState reset).
            let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
            let corr = correlation_from(params);
            let row_id = row.id.clone();
            let row_number = row.number.clone();
            let ctx_username = ctx.username.clone();
            in_tx(engine, |engine| {
                let conn = &engine.conn;
                if let Some(inst_id) = &row.approval_instance_id {
                    conn.execute(
                        "UPDATE itsm_change_approvals SET version = version + 1, state = 'superseded' WHERE id = ?1 AND state IN ('approved', 'pending', 'revalidation-required')",
                        params![inst_id],
                    )
                    .map_err(ApiError::from)?;
                }
                conn.execute(
                    "UPDATE itsm_changes SET lifecycle_state = 'draft', approval_state = 'not-required', execution_state = 'not-executed', approval_instance_id = NULL WHERE id = ?1",
                    params![row_id],
                )
                .map_err(ApiError::from)?;
                bump_change_version(conn, &row, &ctx_username)?;
                add_change_activity(
                    conn,
                    &row_id,
                    "replan",
                    &ctx_username,
                    "Re-planned from failed",
                    "internal",
                )?;
                enqueue_change_event(
                    conn,
                    &engine.instance_id,
                    CHG_EVENT_UPDATED,
                    &row_id,
                    &ctx,
                    corr.as_deref(),
                    json!({"number": row_number, "fromLifecycle": "failed", "toLifecycle": "draft", "updatedBy": ctx_username}),
                )?;
                Ok(())
            })?;
            let _ = engine.audit(
                &ctx.username,
                "itsm.change.replan",
                &row_id,
                "success",
                &reason,
            );
        }
        (ChangeState::Verified, ChangeState::Closed) => {
            do_close(engine, &ctx, &row, params)?;
        }
        (_, ChangeState::Cancelled) => {
            do_cancel(engine, &ctx, &row, params)?;
        }
        _ => {
            return Err(ApiError::validation(format!(
                "Illegal transition for change {}: {} → {} is not a legal move (use the dedicated method for approval, execution, verification, close, or cancel)",
                row.number, row.lifecycle_state, to
            )));
        }
    }
    let row = load_change(&engine.conn, &row.id, false)?;
    change_json(engine, &row)
}

// ---------------------------------------------------------------------------
// Approval service (Change Management §5; domain model §7)
// ---------------------------------------------------------------------------

pub fn request_approval(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.requestApproval",
        Some(PERM_CHANGE_WRITE),
    )?;
    request_approval_as(engine, &ctx, params)
}

/// Same operation as [`request_approval`] but with a caller-supplied
/// session context, so the workflow engine can invoke it as
/// `system:workflow` (request-only — the workflow never decides an
/// approval). The public wrapper enforces `itsm.change:write` for
/// human callers; the workflow dispatcher enforces the workflow
/// identity's fixed permission set instead. One code path,
/// permissions enforced once — never a back door.
pub(crate) fn request_approval_as(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    let row = load_change(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_change_owned(&row)?;
    check_change_version(&row, params)?;
    let _ = refresh_approval_expiry(engine, &row)?;
    let row = load_change(&engine.conn, &row.id, false)?;
    // One instance per gating point: a pending instance is returned,
    // not duplicated (domain model §7.3).
    if let Some(inst_id) = &row.approval_instance_id {
        if let Some(inst) = load_approval(&engine.conn, inst_id)? {
            if inst["state"] == "pending" {
                return change_json(engine, &row);
            }
        }
    }
    if row.change_type == "standard" && row.approval_state == "approved" {
        if let Some(inst_id) = &row.approval_instance_id {
            if let Some(inst) = load_approval(&engine.conn, inst_id)? {
                if inst["preApprovedTemplate"] == true {
                    return Err(ApiError::validation(
                        "Change is already pre-approved by its standard template; no per-instance approval is needed (unless the instance deviates, in which case it routes as Normal)",
                    ));
                }
            }
        }
    }
    let state = row.state();
    let reapproval = row.approval_state == "revalidation-required"
        && matches!(state, ChangeState::Approved | ChangeState::Scheduled);
    if !(state == ChangeState::Draft || reapproval) {
        return Err(ApiError::validation(format!(
            "Approval can only be requested from draft (or for re-approval after revalidation); change {} is {}",
            row.number, row.lifecycle_state
        )));
    }
    if state == ChangeState::Draft {
        pending_approval_requirements(&row)?;
    }
    let policy = match params.get("policy") {
        Some(_) => parse_policy(params)?,
        None => {
            let stored = row.policy();
            if stored.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                return Err(ApiError::validation(
                    "An approval policy is required (policy object: type single|sequential|parallel, deciders/steps, expiryMinutes, allowsRetrospective)",
                ));
            }
            stored
        }
    };
    if policy.get("type").and_then(|v| v.as_str()) == Some("pre-approved-template") {
        return Err(ApiError::validation(
            "pre-approved-template is an engine-recorded instance kind, not a requestable policy",
        ));
    }
    // Zero-eligible-approver check at request time (SoD §3.2): the
    // eligible set excluding the requester must be non-empty, or the
    // request is refused and the record stays pre-approval.
    let (eligible, excluded) = eligible_deciders(engine, &policy, 0, &ctx.username)?;
    if eligible.is_empty() {
        let _ = engine.audit(
            &ctx.username,
            "itsm.change.approval.request.denied",
            &row.id,
            "denied",
            "no eligible approver (SoD zero-eligible check)",
        );
        return Err(ApiError::validation(format!(
            "No eligible approver for this change (SoD zero-eligible check): the requester cannot approve their own record (R1), and no other decider is an active user holding itsm.change:approve. Excluded deciders: {}. Add another eligible decider to the policy first.",
            if excluded.is_empty() { "none named".to_string() } else { excluded.join("; ") }
        )));
    }
    let expiry_minutes = policy_expiry_minutes(&policy);
    let expires_at = (chrono::Utc::now() + chrono::Duration::minutes(expiry_minutes))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let first_assessment = !assessment_already_completed(&engine.conn, &row.id)?;
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let inst_id = crypto::new_uuid();
    let now = now_str();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "INSERT INTO itsm_change_approvals(id, change_id, policy_type, policy_json, state, current_step, deciders_json, delegations_json, expires_at, requested_by, requested_at) VALUES (?1, ?2, ?3, ?4, 'pending', 0, ?5, '[]', ?6, ?7, ?8)",
            params![
                inst_id,
                row_id,
                policy["type"].as_str().unwrap_or("single"),
                policy.to_string(),
                serde_json::to_string(&policy_step_deciders(&policy, 0)).unwrap_or_else(|_| "[]".to_string()),
                expires_at,
                ctx_username,
                now,
            ],
        )
        .map_err(ApiError::from)?;
        conn.execute(
            "UPDATE itsm_changes SET lifecycle_state = 'pending-approval', approval_state = 'pending', approval_instance_id = ?1, approval_policy_json = ?2 WHERE id = ?3",
            params![inst_id, policy.to_string(), row_id],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, &row, &ctx_username)?;
        add_change_activity(
            conn,
            &row_id,
            "approval-requested",
            &ctx_username,
            "Approval requested",
            "internal",
        )?;
        if first_assessment {
            enqueue_change_event(
                conn,
                &engine.instance_id,
                CHG_EVENT_ASSESSMENT_COMPLETED,
                &row_id,
                ctx,
                corr.as_deref(),
                json!({"number": row_number, "riskLevel": row.risk_level, "assessedBy": ctx_username}),
            )?;
        }
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_APPROVAL_REQUESTED,
            &row_id,
            ctx,
            corr.as_deref(),
            json!({"number": row_number, "approvalId": inst_id, "approvers": eligible, "requestedBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.approval.request",
        &row_id,
        "success",
        &format!("approval {inst_id}"),
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

/// Is a decider slot decided in the given step? A slot counts as
/// decided when the named decider decided, or when their recorded
/// delegate decided. Scoped to the step: a decision from an earlier
/// sequential step must not satisfy a later step.
fn slot_decided(decisions: &[Value], slot_user: &str, step: i64) -> Option<Value> {
    for d in decisions {
        if d["stepIndex"].as_i64() != Some(step) {
            continue;
        }
        if d["decider"].as_str() == Some(slot_user) {
            return Some(d.clone());
        }
        if d["delegatedFrom"].as_str() == Some(slot_user) {
            return Some(d.clone());
        }
    }
    None
}

pub fn decide_approval(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.decideApproval",
        Some(PERM_CHANGE_APPROVE),
    )?;
    let change_id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))
        .ok()
        .map(|s| s.to_string());
    let approval_id_param = p_opt_str(params, "approvalId").map(|s| s.to_string());
    let (row, inst) = if let Some(aid) = &approval_id_param {
        let inst = load_approval(&engine.conn, aid)?
            .ok_or_else(|| ApiError::validation(format!("Approval instance not found: {aid}")))?;
        let change_id = inst["changeId"].as_str().unwrap_or("").to_string();
        let row = load_change(&engine.conn, &change_id, false)?;
        (row, inst)
    } else {
        let key = change_id_or_number
            .ok_or_else(|| ApiError::validation("Missing parameter: id/number or approvalId"))?;
        let row = load_change(&engine.conn, &key, false)?;
        check_change_owned(&row)?;
        let _ = refresh_approval_expiry(engine, &row)?;
        let row = load_change(&engine.conn, &row.id, false)?;
        let inst_id = row.approval_instance_id.clone().ok_or_else(|| {
            ApiError::validation(format!("Change {} has no approval instance", row.number))
        })?;
        let inst = load_approval(&engine.conn, &inst_id)?
            .ok_or_else(|| ApiError::validation("Approval instance not found"))?;
        (row, inst)
    };
    check_change_owned(&row)?;
    // Lazy expiry applies whichever way the instance was addressed.
    let inst_id_tmp = inst["id"].as_str().unwrap_or("").to_string();
    let _ = refresh_approval_expiry(engine, &row)?;
    let row = load_change(&engine.conn, &row.id, false)?;
    let inst = load_approval(&engine.conn, &inst_id_tmp)?
        .ok_or_else(|| ApiError::validation("Approval instance not found"))?;
    if inst["state"] != "pending" {
        return Err(ApiError::validation(format!(
            "Approval instance is '{}' — only a pending instance can be decided",
            inst["state"].as_str().unwrap_or("?")
        )));
    }
    let inst_id = inst["id"].as_str().unwrap_or("").to_string();
    {
        // P0: expectedVersion is MANDATORY for decide/delegate.
        let v = params.get("expectedVersion").and_then(|v| v.as_i64()).filter(|v| *v > 0)
            .ok_or_else(|| ApiError::validation("expectedVersion must be a positive integer (required — the approval version you reviewed)"))?;
        let cur = inst["version"].as_i64().unwrap_or(1);
        if v != cur {
            return Err(ApiError::conflict(format!("Approval changed since it was loaded (expected version {v}, current {cur}); refresh and retry")));
        }
    }
    let policy: Value = inst["policy"].clone();
    let current_step = inst["currentStep"].as_i64().unwrap_or(0);
    let step_deciders = policy_step_deciders(&policy, current_step);
    let delegations: Vec<Value> =
        serde_json::from_str(inst["delegations"].to_string().as_str()).unwrap_or_default();
    // --- Delegation (SoD R5) -----------------------------------------
    // Carried on decideApproval as `delegateTo` (no dedicated method
    // in the Step 3 list): records the delegation, decides nothing.
    if let Some(delegate_to) = p_opt_str(params, "delegateTo") {
        let delegator = ctx.username.clone();
        if !step_deciders.contains(&delegator)
            && !delegations.iter().any(|d| {
                d["to"].as_str() == Some(&delegator)
                    && d["stepIndex"].as_i64() == Some(current_step)
            })
        {
            return Err(ApiError::denied(
                "Only a decider of the current step may delegate this approval (SoD R5)",
            ));
        }
        if delegate_to == row.requester_id {
            let _ = engine.audit(
                &ctx.username,
                "itsm.change.approval.delegate.denied",
                &row.id,
                "denied",
                "delegation to requester refused (SoD R5)",
            );
            return Err(ApiError::validation(
                "Delegation to the requester is refused (SoD R5: delegation never defeats separation of duties)",
            ));
        }
        let delegate_user = engine
            .get_user(delegate_to)
            .map_err(ApiError::from)?
            .ok_or_else(|| ApiError::validation(format!("Delegate not found: {delegate_to}")))?;
        if delegate_user.status != "active" {
            return Err(ApiError::validation(format!(
                "Delegate {delegate_to} is not active"
            )));
        }
        let delegate_perms = engine
            .permissions_for_roles(&delegate_user.roles)
            .map_err(ApiError::from)?;
        if !delegate_perms.iter().any(|p| p == PERM_CHANGE_APPROVE) {
            return Err(ApiError::validation(format!(
                "Delegate {delegate_to} does not hold {PERM_CHANGE_APPROVE} (SoD R5: a delegate must satisfy the same eligibility as the delegator)"
            )));
        }
        let mut new_delegations = delegations.clone();
        new_delegations.push(json!({"from": delegator, "to": delegate_to, "at": now_str(), "stepIndex": current_step}));
        let row_id = row.id.clone();
        let ctx_username = ctx.username.clone();
        in_tx(engine, |engine| {
            engine
                .conn
                .execute(
                    "UPDATE itsm_change_approvals SET version = version + 1, delegations_json = ?1 WHERE id = ?2",
                    params![
                        serde_json::to_string(&new_delegations)
                            .unwrap_or_else(|_| "[]".to_string()),
                        inst_id
                    ],
                )
                .map_err(ApiError::from)?;
            add_change_activity(
                &engine.conn,
                &row_id,
                "approval-delegated",
                &ctx_username,
                "Approval decision delegated",
                "internal",
            )?;
            Ok(())
        })?;
        let _ = engine.audit(
            &ctx.username,
            "itsm.change.approval.delegate",
            &row_id,
            "success",
            &format!("delegated to {delegate_to}"),
        );
        let row = load_change(&engine.conn, &row_id, false)?;
        return change_json(engine, &row);
    }
    // --- Decision ------------------------------------------------------
    let decision = p_str(params, "decision")?.to_string();
    if decision != "approve" && decision != "reject" {
        return Err(ApiError::validation("decision must be approve or reject"));
    }
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let decider = ctx.username.clone();
    // SoD R1: the requester can never approve their own record.
    if decider == row.requester_id {
        let _ = engine.audit(
            &decider,
            "itsm.change.approval.decide.denied",
            &row.id,
            "denied",
            "SoD R1: requester cannot approve own record",
        );
        return Err(ApiError::denied(
            "SoD R1: the requester cannot approve their own change",
        ));
    }
    // Eligibility: current-step decider, or a recorded delegate of one.
    let is_step_decider = step_deciders.contains(&decider);
    let is_delegate = delegations.iter().any(|d| {
        d["to"].as_str() == Some(decider.as_str())
            && d["stepIndex"].as_i64() == Some(current_step)
            && step_deciders
                .iter()
                .any(|s| Some(s.as_str()) == d["from"].as_str())
    });
    if !is_step_decider && !is_delegate {
        let _ = engine.audit(
            &decider,
            "itsm.change.approval.decide.denied",
            &row.id,
            "denied",
            "decider is not eligible for the current approval step",
        );
        return Err(ApiError::denied(
            "You are not an eligible decider for the current approval step",
        ));
    }
    let decisions: Vec<Value> =
        serde_json::from_str(inst["decisions"].to_string().as_str()).unwrap_or_default();
    let slot_user = if is_step_decider {
        decider.clone()
    } else {
        delegations
            .iter()
            .find(|d| d["to"].as_str() == Some(decider.as_str()) && d["stepIndex"].as_i64() == Some(current_step))
            .and_then(|d| d["from"].as_str().map(|s| s.to_string()))
            .unwrap_or_else(|| decider.clone())
    };
    if slot_decided(&decisions, &slot_user, current_step).is_some() {
        return Err(ApiError::validation(format!(
            "Approval step already decided by {slot_user}"
        )));
    }
    // ITSM Step 17 (§4c): a change may not be approved while a
    // block pre-check is failing or unevaluated, or while no
    // pre-check run is on record for its pinned pack. No pack
    // attached = this path behaves exactly as before.
    if decision == "approve" {
        let (has_pack, verdict, check_name, reason, evidence) =
            crate::checks::blocking_precheck_state(engine, &row.id)?;
        if has_pack {
            // Blocked only by a BLOCK-severity failing/unevaluated
            // check, or by having no pre-check run on record at all.
            // A warn-only failure/unevaluated never blocks.
            let blocked = check_name.is_some() || verdict.is_none();
            if blocked {
                return Err(ApiError::validation(crate::checks::blocking_message(
                    check_name, reason, &evidence,
                )));
            }
        }
    }
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let decided_at = now_str();
    let step_count = policy_step_count(&policy);
    let ptype = policy
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("single");
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "INSERT INTO itsm_change_approval_decisions(id, approval_id, step_index, decider, decision, reason, delegated_from, decided_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                crypto::new_uuid(), inst_id, current_step, decider, decision, reason,
                if is_delegate { Some(slot_user.clone()) } else { None::<String> },
                decided_at,
            ],
        )
        .map_err(ApiError::from)?;
        // Re-read decisions including the one just recorded.
        let all_decisions = approval_decisions_of(conn, &inst_id)?;
        let outcome: Option<&str> = match ptype {
            "sequential" => {
                if decision == "reject" {
                    Some("rejected")
                } else if current_step + 1 >= step_count {
                    Some("approved")
                } else {
                    None // advance to the next step
                }
            }
            "parallel" => {
                if decision == "reject" {
                    Some("rejected")
                } else if step_deciders.iter().all(|s| {
                    slot_decided(&all_decisions, s, current_step)
                        .map(|d| d["decision"].as_str() == Some("approve"))
                        .unwrap_or(false)
                }) {
                    Some("approved")
                } else {
                    None
                }
            }
            _ => Some(if decision == "approve" {
                "approved"
            } else {
                "rejected"
            }),
        };
        match outcome {
            Some("approved") => {
                conn.execute(
                    "UPDATE itsm_change_approvals SET version = version + 1, state = 'approved', decided_at = ?1, decided_by = ?2 WHERE id = ?3",
                    params![decided_at, decider, inst_id],
                )
                .map_err(ApiError::from)?;
                conn.execute(
                    "UPDATE itsm_changes SET lifecycle_state = 'approved', approval_state = 'approved' WHERE id = ?1",
                    params![row_id],
                )
                .map_err(ApiError::from)?;
                enqueue_change_event(
                    conn,
                    &engine.instance_id,
                    CHG_EVENT_APPROVED,
                    &row_id,
                    &ctx,
                    corr.as_deref(),
                    json!({"number": row_number, "approvalId": inst_id, "decidedBy": decider, "scheduledStart": row.scheduled_start, "scheduledEnd": row.scheduled_end, "requesterId": row.requester_id}),
                )?;
            }
            Some("rejected") => {
                conn.execute(
                    "UPDATE itsm_change_approvals SET version = version + 1, state = 'rejected', decided_at = ?1, decided_by = ?2 WHERE id = ?3",
                    params![decided_at, decider, inst_id],
                )
                .map_err(ApiError::from)?;
                if row.approval_state == "retrospective-pending" {
                    // Retrospective rejection (Change Management §3.1):
                    // the change was already executed, so rejection
                    // does NOT terminally reject it — it is marked
                    // verification-failed and stays executed pending a
                    // follow-up change or rollback.
                    conn.execute(
                        "UPDATE itsm_changes SET approval_state = 'rejected', verification_state = 'verification-failed' WHERE id = ?1",
                        params![row_id],
                    )
                    .map_err(ApiError::from)?;
                } else {
                    conn.execute(
                        "UPDATE itsm_changes SET lifecycle_state = 'rejected', approval_state = 'rejected' WHERE id = ?1",
                        params![row_id],
                    )
                    .map_err(ApiError::from)?;
                }
                enqueue_change_event(
                    conn,
                    &engine.instance_id,
                    CHG_EVENT_REJECTED,
                    &row_id,
                    &ctx,
                    corr.as_deref(),
                    json!({"number": row_number, "approvalId": inst_id, "decidedBy": decider, "scheduledStart": row.scheduled_start, "scheduledEnd": row.scheduled_end, "requesterId": row.requester_id}),
                )?;
            }
            Some(_) => unreachable!(),
            None => {
                // Sequential: advance to the next step.
                let next = current_step + 1;
                let next_deciders = policy_step_deciders(&policy, next);
                conn.execute(
                    "UPDATE itsm_change_approvals SET version = version + 1, current_step = ?1, deciders_json = ?2 WHERE id = ?3",
                    params![next, serde_json::to_string(&next_deciders).unwrap_or_else(|_| "[]".to_string()), inst_id],
                )
                .map_err(ApiError::from)?;
                enqueue_change_event(
                    conn,
                    &engine.instance_id,
                    CHG_EVENT_UPDATED,
                    &row_id,
                    &ctx,
                    corr.as_deref(),
                    json!({"number": row_number, "changedFields": ["approvalStep"], "updatedBy": decider}),
                )?;
            }
        }
        bump_change_version(conn, &row, &decider)?;
        add_change_activity(
            conn,
            &row_id,
            "approval-decision",
            &decider,
            "Approval decision recorded",
            "internal",
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.approval.decide",
        &row_id,
        "success",
        &format!("{decision} by {}", ctx.username),
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn revoke_approval(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.revokeApproval",
        Some(PERM_CHANGE_APPROVE),
    )?;
    let approval_id_param = p_opt_str(params, "approvalId").map(|s| s.to_string());
    let (row, inst) = if let Some(aid) = &approval_id_param {
        let inst = load_approval(&engine.conn, aid)?
            .ok_or_else(|| ApiError::validation(format!("Approval instance not found: {aid}")))?;
        let change_id = inst["changeId"].as_str().unwrap_or("").to_string();
        (load_change(&engine.conn, &change_id, false)?, inst)
    } else {
        let key = p_str(params, "id")
            .or_else(|_| p_str(params, "number"))?
            .to_string();
        let row = load_change(&engine.conn, &key, false)?;
        let inst_id = row.approval_instance_id.clone().ok_or_else(|| {
            ApiError::validation(format!("Change {} has no approval instance", row.number))
        })?;
        let inst = load_approval(&engine.conn, &inst_id)?
            .ok_or_else(|| ApiError::validation("Approval instance not found"))?;
        (row, inst)
    };
    check_change_owned(&row)?;
    let state = inst["state"].as_str().unwrap_or("?");
    if !matches!(state, "approved" | "pending" | "revalidation-required") {
        return Err(ApiError::validation(format!(
            "Approval instance is '{state}' and cannot be revoked",
        )));
    }
    if row.state().is_terminal()
        || matches!(
            row.state(),
            ChangeState::InExecution | ChangeState::Executed | ChangeState::Verified
        )
    {
        return Err(ApiError::validation(format!(
            "Change {} is {} — its approval can no longer be revoked (execution has begun or the change is terminal)",
            row.number, row.lifecycle_state
        )));
    }
    {
        // P0: expectedVersion is MANDATORY for revoke too.
        let v = params.get("expectedVersion").and_then(|v| v.as_i64()).filter(|v| *v > 0)
            .ok_or_else(|| ApiError::validation("expectedVersion must be a positive integer (required — the approval version you reviewed)"))?;
        let cur = inst["version"].as_i64().unwrap_or(1);
        if v != cur {
            return Err(ApiError::conflict(format!("Approval changed since it was loaded (expected version {v}, current {cur}); refresh and retry")));
        }
    }
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let return_to = p_opt_str(params, "returnTo").unwrap_or("draft");
    if return_to != "draft" && return_to != "pending-approval" {
        return Err(ApiError::validation(
            "returnTo must be draft or pending-approval",
        ));
    }
    let inst_id = inst["id"].as_str().unwrap_or("").to_string();
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "UPDATE itsm_change_approvals SET version = version + 1, state = 'revoked', revoked_by = ?1, revoked_reason = ?2 WHERE id = ?3",
            params![ctx_username, reason, inst_id],
        )
        .map_err(ApiError::from)?;
        let approval_state = if return_to == "draft" {
            "not-required"
        } else {
            "pending"
        };
        conn.execute(
            "UPDATE itsm_changes SET lifecycle_state = ?1, approval_state = ?2 WHERE id = ?3",
            params![return_to, approval_state, row_id],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, &row, &ctx_username)?;
        add_change_activity(
            conn,
            &row_id,
            "approval-revoked",
            &ctx_username,
            "Approval revoked",
            "internal",
        )?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_APPROVAL_REVOKED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "approvalId": inst_id, "revokedBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.approval.revoke",
        &row_id,
        "success",
        &format!("revoked, return to {return_to}"),
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn schedule_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.schedule", Some(PERM_CHANGE_WRITE))?;
    schedule_change_as(engine, &ctx, params)
}

/// Same operation as [`schedule_change`] with a caller-supplied
/// session context (see [`request_approval_as`]).
pub(crate) fn schedule_change_as(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    let row = load_change(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_change_owned(&row)?;
    check_change_version(&row, params)?;
    let _ = refresh_approval_expiry(engine, &row)?;
    let row = load_change(&engine.conn, &row.id, false)?;
    if row.state() != ChangeState::Approved {
        return Err(ApiError::validation(format!(
            "Only an approved change can be scheduled; change {} is {}",
            row.number, row.lifecycle_state
        )));
    }
    if row.approval_state == "revalidation-required" {
        return Err(ApiError::validation(
            "Change approval is revalidation-required (a material field changed after approval); request a fresh approval before scheduling",
        ));
    }
    // Optional window supplied at schedule time.
    if params.get("scheduledStart").is_some() || params.get("scheduledEnd").is_some() {
        let mut merged = params.clone();
        let (s, e, tz) = validate_window(&merged)?;
        merged["scheduledStart"] = json!(s);
        merged["scheduledEnd"] = json!(e);
        let _ = tz;
        // Apply the window first (same rules as update, non-material
        // here because the window is being set, not changed post-hoc).
        let row_id = row.id.clone();
        let ctx_username = ctx.username.clone();
        in_tx(engine, |engine| {
            engine.conn.execute(
                "UPDATE itsm_changes SET scheduled_start = ?1, scheduled_end = ?2, window_timezone = ?3 WHERE id = ?4",
                params![s, e, merged["windowTimezone"].as_str().unwrap_or("UTC"), row_id],
            )
            .map_err(ApiError::from)?;
            bump_change_version(&engine.conn, &row, &ctx_username)?;
            Ok(())
        })?;
    }
    let row = load_change(&engine.conn, &row.id, false)?;
    do_schedule(engine, ctx, &row, params)?;
    let row = load_change(&engine.conn, &row.id, false)?;
    change_json(engine, &row)
}

pub fn check_conflicts(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "itsm.change.checkConflicts", Some(PERM_CHANGE_READ))?;
    check_conflicts_as(engine, &ctx, params)
}

/// Same operation as [`check_conflicts`] with a caller-supplied
/// session context (see [`request_approval_as`]).
pub(crate) fn check_conflicts_as(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    let row = load_change(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let (start, end) = match (
        p_opt_str(params, "scheduledStart"),
        p_opt_str(params, "scheduledEnd"),
    ) {
        (Some(s), Some(e)) => {
            parse_instant(s)?;
            parse_instant(e)?;
            (s.to_string(), e.to_string())
        }
        _ => match (&row.scheduled_start, &row.scheduled_end) {
            (Some(s), Some(e)) => (s.clone(), e.clone()),
            _ => {
                return Err(ApiError::validation(
                    "No window to check: supply scheduledStart/scheduledEnd, or set a window on the change first",
                ));
            }
        },
    };
    let conflicts = compute_conflicts(&engine.conn, &row, &start, &end)?;
    let stored = store_conflicts(&engine.conn, &row.id, &conflicts)?;
    let ctx_username = ctx.username.clone();
    let row_id = row.id.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_changes SET conflict_checked_at = ?1 WHERE id = ?2",
                params![now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        bump_change_version(&engine.conn, &row, &ctx_username)?;
        enqueue_change_event(
            &engine.conn,
            &engine.instance_id,
            CHG_EVENT_UPDATED,
            &row_id,
            ctx,
            correlation_from(params).as_deref(),
            json!({"number": row.number, "changedFields": ["conflictCheckedAt"]}),
        )?;
        Ok(())
    })?;
    let blocked = conflicts.iter().any(|c| c.kind == "freeze-overlap")
        || conflicts.iter().any(|c| {
            c.kind == "ci-overlap"
                || c.kind == "ci-dependency-overlap"
                || c.kind == "maintenance-overlap"
                || c.kind == "approval-deadline"
        });
    Ok(json!({
        "changeId": row.id,
        "number": row.number,
        "windowStart": start,
        "windowEnd": end,
        "conflicts": stored,
        "blocked": blocked,
        "checkedAt": now_str(),
    }))
}

/// Read-only facts about a change that the workflow engine needs
/// for delegated-execution validation (Step 14): lifecycle and
/// approval state, type, optimistic-concurrency version, whether
/// the policy allows an emergency retrospective, and the usernames
/// that approved it (SoD R2). Deliberately read-only — validation
/// must never mutate the change (no conflict re-check write, no
/// gate side effects).
pub(crate) struct ChangeExecutionFacts {
    pub number: String,
    pub version: i64,
    pub lifecycle_state: String,
    pub approval_state: String,
    pub change_type: String,
    pub allows_retrospective: bool,
    pub approvers: Vec<String>,
}

pub(crate) fn change_execution_facts(
    engine: &Engine,
    change_id: &str,
) -> Result<ChangeExecutionFacts, ApiError> {
    let row = load_change(&engine.conn, change_id, false)?;
    let allows_retrospective = policy_allows_retrospective(&row.policy());
    let mut approvers: Vec<String> = Vec::new();
    if let Some(inst_id) = &row.approval_instance_id {
        if load_approval(&engine.conn, inst_id)?.is_some() {
            for d in approval_decisions_of(&engine.conn, inst_id)? {
                if d["decision"].as_str() == Some("approve") {
                    if let Some(decider) = d["decider"].as_str() {
                        approvers.push(decider.to_string());
                    }
                }
            }
        }
    }
    Ok(ChangeExecutionFacts {
        number: row.number,
        version: row.version,
        lifecycle_state: row.lifecycle_state,
        approval_state: row.approval_state,
        change_type: row.change_type,
        allows_retrospective,
        approvers,
    })
}

// ---------------------------------------------------------------------------
// Execution safety (Change Management §6)
// ---------------------------------------------------------------------------

/// The execution gate (Change Management §6.1), evaluated at
/// execution time, not approval time. Returns Ok(()) when the gate
/// opens, or a named refusal (the change stays approved/scheduled —
/// a refused execution is not a failed execution).
///
/// Emergency retrospective path: an emergency change may execute
/// before approval ONLY when its policy explicitly allows it
/// (`allowsRetrospective: true`); otherwise executing without any
/// approval and without a covering policy is a recorded policy
/// violation (audited, flagged — never pretended approved).
fn execution_gate(
    engine: &Engine,
    ctx: &SessionCtx,
    row: &ChangeRow,
    params: &Value,
) -> Result<Option<String>, ApiError> {
    // Executor holds itsm.change:execute AND aaa.apply:request
    // (permission matrix §3.2).
    if !ctx.has(PERM_CHANGE_EXECUTE) {
        return Err(ApiError::denied(format!(
            "Missing permission: {PERM_CHANGE_EXECUTE}"
        )));
    }
    if !ctx.has("aaa.apply:request") {
        return Err(ApiError::denied(
            "Missing permission: aaa.apply:request (required alongside itsm.change:execute)",
        ));
    }
    let state = row.state();
    let is_emergency = row.change_type == "emergency";
    let mut retrospective: Option<String> = None;
    match row.approval_state.as_str() {
        "approved" => {
            // Approval still valid (not revoked/expired/revalidation).
            if let Some(inst_id) = &row.approval_instance_id {
                if let Some(inst) = load_approval(&engine.conn, inst_id)? {
                    if inst["state"] != "approved" {
                        return Err(ApiError::validation(format!(
                            "Execution refused: approval instance is '{}' (approval must still be valid at execution time)",
                            inst["state"].as_str().unwrap_or("?")
                        )));
                    }
                }
            }
        }
        "revalidation-required" => {
            return Err(ApiError::validation(
                "Execution refused: approval is revalidation-required (a material field changed after approval); request a fresh approval first",
            ));
        }
        _ => {
            if is_emergency {
                let policy = row.policy();
                if policy_allows_retrospective(&policy) {
                    let reason = valid_text(
                        p_str(params, "retrospectiveReason")?,
                        "retrospectiveReason",
                        2000,
                    )?;
                    retrospective = Some(reason);
                } else {
                    // Policy violation path: recorded, audited, flagged
                    // — the execution proceeds (history cannot be
                    // un-executed) but is never presented as approved.
                    let reason = p_opt_str(params, "retrospectiveReason")
                        .unwrap_or("executed without approval and without a covering policy")
                        .to_string();
                    retrospective = Some(format!("POLICY-VIOLATION: {reason}"));
                }
            } else {
                return Err(ApiError::validation(format!(
                    "Execution refused: change {} is not approved (approvalState '{}'); request approval first",
                    row.number, row.approval_state
                )));
            }
        }
    }
    if !matches!(
        state,
        ChangeState::Scheduled
            | ChangeState::Approved
            | ChangeState::Draft
            | ChangeState::PendingApproval
    ) {
        return Err(ApiError::validation(format!(
            "Execution refused: change {} is {} (execution runs from scheduled/approved, or draft/pending-approval for an emergency retrospective)",
            row.number, row.lifecycle_state
        )));
    }
    if !is_emergency && state == ChangeState::Draft {
        return Err(ApiError::validation(
            "Execution refused: change is still in draft",
        ));
    }
    // Window open (standard on-demand excepted).
    if !row.unscheduled {
        let (Some(start), Some(end)) = (&row.scheduled_start, &row.scheduled_end) else {
            return Err(ApiError::validation(
                "Execution refused: no scheduled window (schedule the change first, or mark it unscheduled for standard on-demand execution)",
            ));
        };
        let now = chrono::Utc::now();
        let s_dt = parse_instant(start)?;
        let e_dt = parse_instant(end)?;
        if now < s_dt || now > e_dt {
            return Err(ApiError::validation(format!(
                "Execution refused: scheduled window is not open (window {start} to {end}); re-schedule first — executing outside the window is refused",
            )));
        }
    }
    // Conflict re-check at the gate.
    if let (Some(start), Some(end)) = (&row.scheduled_start, &row.scheduled_end) {
        let conflicts = compute_conflicts(&engine.conn, row, start, end)?;
        store_conflicts(&engine.conn, &row.id, &conflicts)?;
        if conflicts.iter().any(|c| c.kind == "freeze-overlap") {
            return Err(ApiError::validation(
                "Execution refused: window now overlaps a freeze/blackout period",
            ));
        }
        let open_other: Vec<&ConflictInfo> = conflicts
            .iter()
            .filter(|c| c.kind != "freeze-overlap")
            .collect();
        if !open_other.is_empty() {
            let names: Vec<String> = open_other
                .iter()
                .map(|c| {
                    format!(
                        "{} ({})",
                        c.kind,
                        c.other_number.clone().unwrap_or_default()
                    )
                })
                .collect();
            return Err(ApiError::validation(format!(
                "Execution refused: conflicts appeared after scheduling: {}",
                names.join("; ")
            )));
        }
        let conn = &engine.conn;
        conn.execute(
            "UPDATE itsm_changes SET conflict_checked_at = ?1 WHERE id = ?2",
            params![now_str(), row.id],
        )
        .map_err(ApiError::from)?;
    }
    // Dry-run passed where applicable: required when any step declares
    // dry-run support; a failed dry-run blocks execution.
    let steps = change_steps_of(&engine.conn, &row.id)?;
    let dry_applies = steps
        .iter()
        .any(|s| s["dryRunSupported"].as_bool().unwrap_or(true));
    if dry_applies {
        match &row.dry_run_result_json {
            Some(j) => {
                let dr: Value = serde_json::from_str(j).unwrap_or(json!({}));
                if dr["notSupported"] == true {
                    // Recorded as not-supported with a reason; the
                    // approval reviewed it — gate passes.
                } else if dr["passed"] != true {
                    return Err(ApiError::validation(
                        "Execution refused: dry-run did not pass (a failed dry-run blocks execution)",
                    ));
                }
            }
            None => {
                return Err(ApiError::validation(
                    "Execution refused: dry-run has not been recorded (dry-run first is the default where it applies)",
                ));
            }
        }
    }
    // Backup taken where applicable.
    let backup_applies = steps
        .iter()
        .any(|s| s["backupSupported"].as_bool().unwrap_or(true));
    if backup_applies
        && row
            .backup_ref
            .as_deref()
            .map(|s| s.trim().is_empty())
            .unwrap_or(true)
    {
        return Err(ApiError::validation(
            "Execution refused: no backup recorded (backup before apply is the default where it applies — use itsm.change.recordBackup first)",
        ));
    }
    // Precheck must have passed where it was started.
    if row.execution_state == "precheck-failed" {
        return Err(ApiError::validation(
            "Execution refused: precheck failed — resolve the failing checks first",
        ));
    }
    if row.execution_state == "precheck-in-progress" {
        return Err(ApiError::validation(
            "Execution refused: precheck is still in progress — complete it first",
        ));
    }
    // SoD R2: approver != executor for high-risk changes. The
    // zero-eligible-executor backstop: if no eligible executor
    // distinct from the approvers exists, refuse with
    // VALIDATION_FAILED (the change is not auto-reassigned).
    if is_high_risk(row.risk_level.as_deref()) {
        if let Some(inst_id) = &row.approval_instance_id {
            if load_approval(&engine.conn, inst_id)?.is_some() {
                let decisions = approval_decisions_of(&engine.conn, inst_id)?;
                let approvers: Vec<String> = decisions
                    .iter()
                    .filter(|d| d["decision"].as_str() == Some("approve"))
                    .filter_map(|d| d["decider"].as_str().map(|s| s.to_string()))
                    .collect();
                // Zero-eligible check FIRST: if no executor distinct
                // from the approvers exists at all, the refusal is
                // VALIDATION_FAILED (configuration repair needed),
                // not a denial of this caller. (Checked before the
                // caller-approver denial, or it would be unreachable:
                // a non-approver caller holding execute permission is
                // itself a distinct executor.)
                let executors = users_with_permission(engine, PERM_CHANGE_EXECUTE)?;
                let distinct: Vec<&String> = executors
                    .iter()
                    .filter(|e| !approvers.contains(e))
                    .collect();
                if distinct.is_empty() {
                    return Err(ApiError::validation(
                        "No eligible executor distinct from the approvers exists for this high-risk change (SoD R2 zero-eligible check); an Admin must add an executor or re-approve with a different approver set",
                    ));
                }
                if approvers.contains(&ctx.username) {
                    let _ = engine.audit(
                        &ctx.username,
                        "itsm.change.execute.denied",
                        &row.id,
                        "denied",
                        "SoD R2: approver cannot execute a high-risk change",
                    );
                    return Err(ApiError::denied(
                        "SoD R2: an approver of this high-risk change cannot execute it",
                    ));
                }
            }
        }
    }
    Ok(retrospective)
}

pub fn start_precheck(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.startPrecheck",
        Some(PERM_CHANGE_EXECUTE),
    )?;
    start_precheck_as(engine, &ctx, params)
}

/// Same operation as [`start_precheck`] with a caller-supplied
/// session context (see [`request_approval_as`]). Workflow callers
/// pass the DELEGATED executor's context (validated at dispatch
/// time), never `system:workflow` itself — precheck is part of the
/// execution phase, which runs under a human delegation.
pub(crate) fn start_precheck_as(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    let row = load_change_simple(engine, params)?;
    if !matches!(row.state(), ChangeState::Approved | ChangeState::Scheduled) {
        return Err(ApiError::validation(format!(
            "Precheck can only start from approved/scheduled; change {} is {}",
            row.number, row.lifecycle_state
        )));
    }
    let checks = params
        .get("checks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if checks.is_empty() || checks.len() > 100 {
        return Err(ApiError::validation(
            "startPrecheck requires 1-100 checks [{name, required?}]",
        ));
    }
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        for c in &checks {
            let name = c
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ApiError::validation("each precheck check requires a name"))?;
            let name = valid_text(name, "check name", 200)?;
            let required = c.get("required").and_then(|v| v.as_bool()).unwrap_or(true);
            conn.execute(
                "INSERT INTO itsm_change_checks(id, change_id, kind, name, required, result) VALUES (?1, ?2, 'precheck', ?3, ?4, 'pending') ON CONFLICT(change_id, kind, name) DO UPDATE SET required = excluded.required, result = 'pending'",
                params![crypto::new_uuid(), row_id, name, if required { 1 } else { 0 }],
            )
            .map_err(ApiError::from)?;
        }
        conn.execute(
            "UPDATE itsm_changes SET execution_state = 'precheck-in-progress' WHERE id = ?1",
            params![row_id],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, &row, &ctx_username)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_PRECHECK_STARTED,
            &row_id,
            ctx,
            corr.as_deref(),
            json!({"number": row_number, "checks": checks.len()}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.precheck.start",
        &row_id,
        "success",
        "",
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn complete_precheck(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.completePrecheck",
        Some(PERM_CHANGE_EXECUTE),
    )?;
    complete_precheck_as(engine, &ctx, params)
}

/// Same operation as [`complete_precheck`] with a caller-supplied
/// session context (see [`start_precheck_as`]).
pub(crate) fn complete_precheck_as(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    let row = load_change_simple(engine, params)?;
    if row.execution_state != "precheck-in-progress" {
        return Err(ApiError::validation(format!(
            "No precheck in progress for change {} (executionState '{}')",
            row.number, row.execution_state
        )));
    }
    let results = params
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .ok_or_else(|| {
            ApiError::validation("completePrecheck requires results [{name, result, evidence?}]")
        })?;
    if results.is_empty() {
        return Err(ApiError::validation(
            "completePrecheck requires at least one result",
        ));
    }
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let mut failed_required: Vec<String> = Vec::new();
    let mut recorded: Vec<Value> = Vec::new();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        for r in &results {
            let name = r
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ApiError::validation("each precheck result requires a name"))?;
            let result = r.get("result").and_then(|v| v.as_str()).ok_or_else(|| {
                ApiError::validation(
                    "each precheck result requires result (passed|failed|not-applicable)",
                )
            })?;
            if !["passed", "failed", "not-applicable"].contains(&result) {
                return Err(ApiError::validation(format!(
                    "Unknown precheck result: {result}"
                )));
            }
            let evidence = r.get("evidence").and_then(|v| v.as_str()).unwrap_or("");
            let required: i64 = conn
                .query_row(
                    "SELECT required FROM itsm_change_checks WHERE change_id = ?1 AND kind = 'precheck' AND name = ?2",
                    params![row_id, name],
                    |r| r.get(0),
                )
                .optional()
                .map_err(ApiError::from)?
                .ok_or_else(|| ApiError::validation(format!("Unknown precheck check: {name} (start it with itsm.change.startPrecheck first)")))?;
            if result == "failed" && required != 0 {
                failed_required.push(name.to_string());
            }
            conn.execute(
                "UPDATE itsm_change_checks SET result = ?1, evidence = ?2, checked_by = ?3, checked_at = ?4 WHERE change_id = ?5 AND kind = 'precheck' AND name = ?6",
                params![result, evidence, ctx_username, now_str(), row_id, name],
            )
            .map_err(ApiError::from)?;
            recorded.push(json!({"name": name, "result": result}));
        }
        let passed = failed_required.is_empty();
        conn.execute(
            "UPDATE itsm_changes SET execution_state = ?1 WHERE id = ?2",
            params![
                if passed {
                    "precheck-passed"
                } else {
                    "precheck-failed"
                },
                row_id
            ],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, &row, &ctx_username)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_PRECHECK_COMPLETED,
            &row_id,
            ctx,
            corr.as_deref(),
            json!({"number": row_number, "result": if passed { "pass" } else { "fail" }, "checks": recorded}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.precheck.complete",
        &row_id,
        "success",
        if failed_required.is_empty() {
            "pass"
        } else {
            "fail"
        },
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn record_backup(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.recordBackup",
        Some(PERM_CHANGE_EXECUTE),
    )?;
    let row = load_change_simple(engine, params)?;
    if row.state().is_terminal() {
        return Err(ApiError::validation(format!(
            "Change {} is terminal and cannot record a backup",
            row.number
        )));
    }
    let backup_ref = valid_text(p_str(params, "backupRef")?, "backupRef", 500)?;
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "UPDATE itsm_changes SET backup_ref = ?1 WHERE id = ?2",
            params![backup_ref, row_id],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, &row, &ctx_username)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_UPDATED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "changedFields": ["backupRef"], "updatedBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.backup.record",
        &row_id,
        "success",
        "",
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn dry_run_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.dryRun", Some(PERM_CHANGE_EXECUTE))?;
    let row = load_change_simple(engine, params)?;
    if !matches!(
        row.state(),
        ChangeState::Approved | ChangeState::Scheduled | ChangeState::Draft
    ) {
        return Err(ApiError::validation(format!(
            "Dry-run can only run from draft/approved/scheduled; change {} is {}",
            row.number, row.lifecycle_state
        )));
    }
    let not_supported = p_bool(params, "notSupported", false);
    let result = if not_supported {
        let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
        json!({"passed": false, "notSupported": true, "reasonCode": "dry-run-not-supported", "reason": reason, "runAt": now_str(), "runBy": ctx.username})
    } else {
        let passed = params
            .get("passed")
            .and_then(|v| v.as_bool())
            .ok_or_else(|| {
                ApiError::validation(
                    "dryRun requires passed (boolean) or notSupported=true with a reason",
                )
            })?;
        let diff = p_opt_str(params, "diff").unwrap_or("").to_string();
        json!({"passed": passed, "notSupported": false, "diff": diff, "runAt": now_str(), "runBy": ctx.username})
    };
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "UPDATE itsm_changes SET dry_run_result_json = ?1 WHERE id = ?2",
            params![result.to_string(), row_id],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, &row, &ctx_username)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_UPDATED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "changedFields": ["dryRunResult"], "updatedBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.dryrun",
        &row_id,
        "success",
        if not_supported {
            "not-supported"
        } else if result["passed"] == true {
            "passed"
        } else {
            "failed"
        },
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn execute_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.execute", Some(PERM_CHANGE_EXECUTE))?;
    let row = load_change(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_change_owned(&row)?;
    let _ = refresh_approval_expiry(engine, &row)?;
    let row = load_change(&engine.conn, &row.id, false)?;
    // ITSM Step 17 (§4b): immediately before apply, re-run the pre
    // phase for a pinned pack; a failing or unevaluated block check
    // stops the apply with the check named + evidence id, entering
    // the `precheck-failed` execution-gate state (the tree's
    // existing vocabulary — the design doc writes it
    // `pre_check_failed`; the execution_gate below already refuses
    // `precheck-failed`, so this is defense in depth as well as the
    // refusal itself). No override except a fresh approval after a
    // passing re-run.
    if let Some(pack_id) = &row.check_pack_id {
        let pack_version = row.check_pack_version.unwrap_or(1);
        let parameters: Value =
            serde_json::from_str(&row.check_parameters_json).unwrap_or(json!({}));
        let verdict = crate::checks::run_precheck_for_change(
            engine,
            &ctx,
            &row.id,
            pack_id,
            pack_version,
            &parameters,
            &row.ci_ids(),
        );
        if verdict != "pass" {
            let (_, _, check_name, reason, evidence) =
                crate::checks::blocking_precheck_state(engine, &row.id)?;
            let msg =
                crate::checks::blocking_message(check_name.clone(), reason.clone(), &evidence);
            // The re-run above recorded a NEW run id; re-read it
            // (the in-memory row predates the run).
            let run_id: String = engine
                .conn
                .query_row(
                    "SELECT COALESCE(check_pre_run_id, '') FROM itsm_changes WHERE id = ?1",
                    params![row.id],
                    |r| r.get(0),
                )
                .unwrap_or_default();
            let pack_id_c = pack_id.clone();
            let msg_c = msg.clone();
            let check_name_c = check_name.clone();
            let reason_c = reason.clone();
            let evidence_c = evidence.clone();
            let row_id_c = row.id.clone();
            let _ = in_tx(engine, |engine| {
                engine
                    .conn
                    .execute(
                        "UPDATE itsm_changes SET failure_note = ?1 WHERE id = ?2",
                        params![msg_c, row_id_c],
                    )
                    .map_err(ApiError::from)?;
                enqueue_event_for(
                    &engine.conn,
                    "",
                    "check_run",
                    crate::checks::CHECKS_RUN_BLOCKED,
                    &run_id,
                    &row_id_c,
                    &ctx,
                    None,
                    None,
                    json!({"packId": pack_id_c, "packVersion": pack_version, "phase": "pre", "checkName": check_name_c, "reason": reason_c, "evidenceIds": evidence_c}),
                )?;
                Ok(())
            });
            return Err(ApiError::validation(msg));
        }
    }
    let retrospective = execution_gate(engine, &ctx, &row, params)?;
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let is_violation = retrospective
        .as_deref()
        .map(|s| s.starts_with("POLICY-VIOLATION"))
        .unwrap_or(false);
    let retrospective_clean = retrospective.clone().map(|s| {
        s.strip_prefix("POLICY-VIOLATION: ")
            .unwrap_or(&s)
            .to_string()
    });
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        // Retrospective approval: a fresh ECAB-style instance is
        // requested immediately after execution (policy deadline:
        // instance expiry from the policy, default 24 h).
        let mut approval_instance_id = row.approval_instance_id.clone();
        let mut approval_state = row.approval_state.clone();
        if let Some(reason) = &retrospective_clean {
            if !is_violation {
                let policy = row.policy();
                let expiry_minutes = policy_expiry_minutes(&policy);
                let expires_at = (chrono::Utc::now() + chrono::Duration::minutes(expiry_minutes))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                let inst_id = crypto::new_uuid();
                conn.execute(
                    "INSERT INTO itsm_change_approvals(id, change_id, policy_type, policy_json, state, current_step, deciders_json, delegations_json, expires_at, requested_by, requested_at) VALUES (?1, ?2, ?3, ?4, 'pending', 0, ?5, '[]', ?6, ?7, ?8)",
                    params![
                        inst_id, row_id,
                        policy["type"].as_str().unwrap_or("single"),
                        policy.to_string(),
                        serde_json::to_string(&policy_step_deciders(&policy, 0)).unwrap_or_else(|_| "[]".to_string()),
                        expires_at, ctx_username, now_str(),
                    ],
                )
                .map_err(ApiError::from)?;
                approval_instance_id = Some(inst_id.clone());
                approval_state = "retrospective-pending".to_string();
                enqueue_change_event(
                    conn,
                    &engine.instance_id,
                    CHG_EVENT_APPROVAL_REQUESTED,
                    &row_id,
                    &ctx,
                    corr.as_deref(),
                    json!({"number": row_number, "approvalId": inst_id, "requestedBy": ctx_username, "retrospective": true}),
                )?;
                let _ = reason;
            } else {
                let violation = json!({
                    "kind": "executed-without-approval",
                    "reasonCode": "no-approval-no-policy",
                    "recordedAt": now_str(),
                    "recordedBy": ctx_username,
                });
                conn.execute(
                    "UPDATE itsm_changes SET policy_violation_json = ?1 WHERE id = ?2",
                    params![violation.to_string(), row_id],
                )
                .map_err(ApiError::from)?;
            }
        }
        conn.execute(
            "UPDATE itsm_changes SET lifecycle_state = 'in-execution', execution_state = 'in-execution', executed_by = ?1, approval_state = ?2, approval_instance_id = ?3 WHERE id = ?4",
            params![ctx_username, approval_state, approval_instance_id, row_id],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, &row, &ctx_username)?;
        add_change_activity(
            conn,
            &row_id,
            "execution-started",
            &ctx_username,
            "Execution started",
            "internal",
        )?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_EXECUTION_STARTED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "executor": ctx_username, "policyViolation": is_violation}),
        )?;
        Ok(())
    })?;
    if is_violation {
        let _ = engine.audit(
            &ctx.username,
            "itsm.change.policy_violation",
            &row_id,
            "success",
            "executed without approval and without a covering policy (recorded violation)",
        );
    }
    let _ = engine.audit(&ctx.username, "itsm.change.execute", &row_id, "success", "");
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn record_execution(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.recordExecution",
        Some(PERM_CHANGE_EXECUTE),
    )?;
    let row = load_change_simple(engine, params)?;
    if row.state() != ChangeState::InExecution {
        return Err(ApiError::validation(format!(
            "Execution outcomes can only be recorded while in-execution; change {} is {}",
            row.number, row.lifecycle_state
        )));
    }
    // Only the executor who started the execution reports outcomes —
    // nobody records execution on another's behalf.
    if row.executed_by.as_deref() != Some(ctx.username.as_str()) {
        return Err(ApiError::denied(
            "Only the executor who started this execution may record its outcomes",
        ));
    }
    let steps = params
        .get("steps")
        .and_then(|v| v.as_array())
        .cloned()
        .ok_or_else(|| {
            ApiError::validation(
                "recordExecution requires steps [{position, outcome, detail?, failureKind?}]",
            )
        })?;
    if steps.is_empty() {
        return Err(ApiError::validation(
            "recordExecution requires at least one step outcome",
        ));
    }
    let mut any_failed = false;
    let mut first_failure_kind: Option<String> = None;
    let mut first_failure_note: Option<String> = None;
    for s in &steps {
        let outcome = s.get("outcome").and_then(|v| v.as_str()).ok_or_else(|| {
            ApiError::validation(
                "each step outcome requires outcome (success|failed|skipped-with-reason)",
            )
        })?;
        if !["success", "failed", "skipped-with-reason"].contains(&outcome) {
            return Err(ApiError::validation(format!(
                "Unknown step outcome: {outcome}"
            )));
        }
        if outcome == "failed" {
            any_failed = true;
            let kind = s
                .get("failureKind")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    ApiError::validation(
                        "A failed step requires failureKind (connectivity | protocol-response | authentication | authorization | command-acceptance | resulting-state)",
                    )
                })?;
            if !FAILURE_KINDS.contains(&kind) {
                return Err(ApiError::validation(format!("Unknown failureKind: {kind}")));
            }
            if first_failure_kind.is_none() {
                first_failure_kind = Some(kind.to_string());
                first_failure_note = Some(
                    s.get("detail")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                );
            }
        }
    }
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let now = now_str();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        for s in &steps {
            let position = s.get("position").and_then(|v| v.as_i64());
            let outcome = s["outcome"].as_str().unwrap_or("success");
            let detail = s.get("detail").and_then(|v| v.as_str()).unwrap_or("");
            let kind = s.get("failureKind").and_then(|v| v.as_str());
            let title: Option<String> = match position {
                Some(p) => conn
                    .query_row(
                        "SELECT title FROM itsm_change_steps WHERE change_id = ?1 AND position = ?2",
                        params![row_id, p],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(ApiError::from)?,
                None => None,
            };
            conn.execute(
                "INSERT INTO itsm_change_execution_log(id, change_id, step_position, step_title, started_at, finished_at, outcome, failure_kind, detail, actor, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8, ?9, ?5)",
                params![crypto::new_uuid(), row_id, position, title, now, outcome, kind, detail, ctx_username],
            )
            .map_err(ApiError::from)?;
            if let Some(p) = position {
                let state = match outcome {
                    "success" => "done",
                    "failed" => "failed",
                    _ => "skipped",
                };
                conn.execute(
                    "UPDATE itsm_change_steps SET state = ?1, detail = ?2, updated_at = ?3 WHERE change_id = ?4 AND position = ?5",
                    params![state, detail, now, row_id, p],
                )
                .map_err(ApiError::from)?;
            }
        }
        if any_failed {
            conn.execute(
                "UPDATE itsm_changes SET lifecycle_state = 'failed', execution_state = 'failed', failure_kind = ?1, failure_note = ?2, executed_at = ?3 WHERE id = ?4",
                params![first_failure_kind, first_failure_note, now, row_id],
            )
            .map_err(ApiError::from)?;
            enqueue_change_event(
                conn,
                &engine.instance_id,
                CHG_EVENT_EXECUTION_FAILED,
                &row_id,
                &ctx,
                corr.as_deref(),
                json!({"number": row_number, "executedBy": ctx_username, "failureKind": first_failure_kind}),
            )?;
        } else {
            conn.execute(
                "UPDATE itsm_changes SET lifecycle_state = 'executed', execution_state = 'executed', executed_at = ?1 WHERE id = ?2",
                params![now, row_id],
            )
            .map_err(ApiError::from)?;
            enqueue_change_event(
                conn,
                &engine.instance_id,
                CHG_EVENT_EXECUTION_COMPLETED,
                &row_id,
                &ctx,
                corr.as_deref(),
                json!({"number": row_number, "executedBy": ctx_username, "result": "success"}),
            )?;
        }
        bump_change_version(conn, &row, &ctx_username)?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.record_execution",
        &row_id,
        "success",
        if any_failed { "failed" } else { "completed" },
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn rollback_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.rollback", Some(PERM_CHANGE_EXECUTE))?;
    let row = load_change_simple(engine, params)?;
    if row.rollback_state == "not-supported" {
        return Err(ApiError::validation(
            "Rollback is not supported for this change (rollbackState: not-supported) — the backout plan declared no rollback and the approval accepted that; no rollback is promised",
        ));
    }
    if !matches!(row.state(), ChangeState::Failed | ChangeState::Executed) {
        return Err(ApiError::validation(format!(
            "Rollback can only run from failed or executed; change {} is {}",
            row.number, row.lifecycle_state
        )));
    }
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let outcome = p_str(params, "outcome")?.to_string();
    if outcome != "completed" && outcome != "failed" {
        return Err(ApiError::validation(
            "rollback outcome must be completed or failed",
        ));
    }
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "UPDATE itsm_changes SET rollback_state = 'in-progress' WHERE id = ?1",
            params![row_id],
        )
        .map_err(ApiError::from)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_ROLLBACK_STARTED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "startedBy": ctx_username}),
        )?;
        conn.execute(
            "UPDATE itsm_changes SET rollback_state = ?1 WHERE id = ?2",
            params![outcome, row_id],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, &row, &ctx_username)?;
        add_change_activity(
            conn,
            &row_id,
            "rollback",
            &ctx_username,
            "Rollback executed",
            "internal",
        )?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_ROLLBACK_COMPLETED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "completedBy": ctx_username, "result": outcome}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.rollback",
        &row_id,
        "success",
        &reason,
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn verify_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.verify", Some(PERM_CHANGE_VERIFY))?;
    let row = load_change_simple(engine, params)?;
    if row.state() != ChangeState::Executed {
        return Err(ApiError::validation(format!(
            "Verification runs on executed changes; change {} is {}",
            row.number, row.lifecycle_state
        )));
    }
    // SoD R3: executor != verifier, always.
    if row.executed_by.as_deref() == Some(ctx.username.as_str()) {
        let _ = engine.audit(
            &ctx.username,
            "itsm.change.verify.denied",
            &row.id,
            "denied",
            "SoD R3: executor cannot verify own execution",
        );
        return Err(ApiError::denied(
            "SoD R3: the executor cannot verify their own execution",
        ));
    }
    let checks = params
        .get("checks")
        .and_then(|v| v.as_array())
        .cloned()
        .ok_or_else(|| {
            ApiError::validation("verify requires checks [{name, result, evidence?, reason?}]")
        })?;
    if checks.is_empty() {
        return Err(ApiError::validation(
            "verify requires at least one check result",
        ));
    }
    let mut failed: Vec<String> = Vec::new();
    let mut recorded: Vec<Value> = Vec::new();
    for c in &checks {
        let result = c.get("result").and_then(|v| v.as_str()).ok_or_else(|| {
            ApiError::validation(
                "each verification check requires result (passed|failed|not-applicable)",
            )
        })?;
        if !["passed", "failed", "not-applicable"].contains(&result) {
            return Err(ApiError::validation(format!(
                "Unknown verification result: {result}"
            )));
        }
        if result == "failed" {
            failed.push(
                c.get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?")
                    .to_string(),
            );
        }
        if result == "not-applicable"
            && c.get("reason")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
        {
            return Err(ApiError::validation(
                "A check marked not-applicable requires a reason (a failed check cannot be marked not-applicable after the fact)",
            ));
        }
        recorded.push(json!({"name": c.get("name"), "result": result}));
    }
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let passed = failed.is_empty();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        for c in &checks {
            let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let result = c["result"].as_str().unwrap_or("failed");
            let evidence = c.get("evidence").and_then(|v| v.as_str()).unwrap_or("");
            conn.execute(
                "INSERT INTO itsm_change_checks(id, change_id, kind, name, required, result, evidence, checked_by, checked_at) VALUES (?1, ?2, 'verification', ?3, 1, ?4, ?5, ?6, ?7) ON CONFLICT(change_id, kind, name) DO UPDATE SET result = excluded.result, evidence = excluded.evidence, checked_by = excluded.checked_by, checked_at = excluded.checked_at",
                params![crypto::new_uuid(), row_id, name, result, evidence, ctx_username, now_str()],
            )
            .map_err(ApiError::from)?;
        }
        if passed {
            conn.execute(
                "UPDATE itsm_changes SET lifecycle_state = 'verified', verification_state = 'verified', verified_at = ?1, verified_by = ?2 WHERE id = ?3",
                params![now_str(), ctx_username, row_id],
            )
            .map_err(ApiError::from)?;
            enqueue_change_event(
                conn,
                &engine.instance_id,
                CHG_EVENT_VERIFICATION_PASSED,
                &row_id,
                &ctx,
                corr.as_deref(),
                json!({"number": row_number, "verifiedBy": ctx_username, "checks": recorded}),
            )?;
        } else {
            // Failed verification: back to in-execution (rework) or
            // failed — rework here, per Change Management §6.6.
            conn.execute(
                "UPDATE itsm_changes SET lifecycle_state = 'in-execution', execution_state = 'in-execution', verification_state = 'verification-failed' WHERE id = ?1",
                params![row_id],
            )
            .map_err(ApiError::from)?;
            enqueue_change_event(
                conn,
                &engine.instance_id,
                CHG_EVENT_VERIFICATION_FAILED,
                &row_id,
                &ctx,
                corr.as_deref(),
                json!({"number": row_number, "verifiedBy": ctx_username, "failedChecks": failed}),
            )?;
        }
        bump_change_version(conn, &row, &ctx_username)?;
        add_change_activity(
            conn,
            &row_id,
            "verification",
            &ctx_username,
            "Verification recorded",
            "internal",
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.verify",
        &row_id,
        "success",
        if passed { "passed" } else { "failed" },
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn close_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.close", Some(PERM_CHANGE_WRITE))?;
    let row = load_change(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_change_owned(&row)?;
    check_change_version(&row, params)?;
    if row.state() != ChangeState::Verified {
        return Err(ApiError::validation(format!(
            "Only a verified change can be closed; change {} is {} (closure is a separate step from verification)",
            row.number, row.lifecycle_state
        )));
    }
    do_close(engine, &ctx, &row, params)?;
    let row = load_change(&engine.conn, &row.id, false)?;
    change_json(engine, &row)
}

pub fn cancel_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.cancel", Some(PERM_CHANGE_WRITE))?;
    let row = load_change(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_change_owned(&row)?;
    check_change_version(&row, params)?;
    if row.state().is_terminal() {
        return Err(ApiError::validation(format!(
            "Change {} is already terminal ({})",
            row.number, row.lifecycle_state
        )));
    }
    do_cancel(engine, &ctx, &row, params)?;
    let row = load_change(&engine.conn, &row.id, false)?;
    change_json(engine, &row)
}

// ---------------------------------------------------------------------------
// Comments / work notes / links / attachments / custom fields
// ---------------------------------------------------------------------------

pub fn add_change_comment(
    engine: &Engine,
    params: &Value,
    work_note: bool,
) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        if work_note {
            "itsm.change.addWorkNote"
        } else {
            "itsm.change.addComment"
        },
        Some(PERM_CHANGE_WRITE),
    )?;
    let row = load_change_simple(engine, params)?;
    if row.state().is_terminal() {
        return Err(ApiError::validation(format!(
            "Change {} is terminal; no further comments",
            row.number
        )));
    }
    let body = valid_text(p_str(params, "body")?, "body", 16 * 1024)?;
    let visibility = if work_note {
        "internal".to_string()
    } else {
        match p_opt_str(params, "visibility") {
            Some(v) if v == "internal" || v == "requester-visible" => v.to_string(),
            Some(v) => return Err(ApiError::validation(format!("Unknown visibility: {v}"))),
            None => "internal".to_string(),
        }
    };
    let kind = if work_note { "work-note" } else { "comment" };
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let activity_id = std::cell::Cell::new(String::new());
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let id = add_change_activity(conn, &row_id, kind, &ctx_username, &body, &visibility)?;
        activity_id.set(id.clone());
        bump_change_version(conn, &row, &ctx_username)?;
        // Comment bodies are never placed in outbox payloads (no free
        // text in events); the event carries ids only.
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_UPDATED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "changedFields": ["comments"], "updatedBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.comment.add",
        &row_id,
        "success",
        kind,
    );
    Ok(json!({
        "id": activity_id.take(),
        "changeId": row.id,
        "changeNumber": row.number,
        "kind": kind,
        "actor": ctx.username,
        "body": body,
        "visibility": visibility,
        "createdAt": now_str(),
    }))
}

pub fn list_change_activities(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx =
        engine.require_session(params, "itsm.change.listActivities", Some(PERM_CHANGE_READ))?;
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let row = load_change(&engine.conn, &id_or_number, false)?;
    let limit = p_opt_i64(params, "limit").unwrap_or(100).clamp(1, 500);
    let offset = p_opt_i64(params, "offset").unwrap_or(0).max(0);
    let sql = format!(
        "SELECT id, kind, actor, body, visibility, created_at FROM itsm_change_activities WHERE change_id = ?1 ORDER BY created_at ASC, rowid ASC LIMIT {limit} OFFSET {offset}"
    );
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![row.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        let (id, kind, actor, body, visibility, created_at) = r.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "changeId": row.id, "changeNumber": row.number,
            "kind": kind, "actor": actor, "body": body,
            "visibility": visibility, "createdAt": created_at,
        }));
    }
    Ok(Value::Array(out))
}

pub fn add_change_link(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.addLink", Some(PERM_CHANGE_WRITE))?;
    let row = load_change_simple(engine, params)?;
    let target_type = p_str(params, "targetType")?.to_string();
    if !["incident", "problem", "request", "ci"].contains(&target_type.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown targetType: {target_type} (incident, problem, request, ci)"
        )));
    }
    let target_id = valid_text(p_str(params, "targetId")?, "targetId", 200)?;
    let link_type = p_str(params, "linkType")?.to_string();
    if !CHANGE_LINK_TYPES.contains(&link_type.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown linkType: {link_type}"
        )));
    }
    // Resolve the reference to the record's canonical id first: a
    // dangling reference is refused, never stored — and the stored
    // id is always the UUID, matching the create path (which resolves
    // problem/request references the same way).
    let resolved_id = match target_type.as_str() {
        "incident" => {
            let inc = load_incident(&engine.conn, &target_id, false).map_err(|_| {
                ApiError::validation(format!("Linked incident not found: {target_id}"))
            })?;
            inc.id
        }
        "problem" => resolve_problem_ref(&engine.conn, &target_id)?,
        "request" => resolve_request_ref(&engine.conn, &target_id)?,
        "ci" => {
            // Step 4: the CMDB exists; a CI link must name a real CI
            // (id or CI- number). The CI id is resolved here so the
            // stored link is the canonical id.
            if crate::itsm_step4::table_exists(&engine.conn, "itsm_cmdb_cis") {
                let row: Option<String> = engine
                    .conn
                    .query_row(
                        "SELECT id FROM itsm_cmdb_cis WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
                        params![target_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(ApiError::from)?;
                row.ok_or_else(|| {
                    ApiError::validation(format!("Linked CI not found: {target_id}"))
                })?
            } else {
                target_id.clone()
            }
        }
        _ => target_id.clone(),
    };
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let link_id = std::cell::Cell::new(String::new());
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let id = crypto::new_uuid();
        conn.execute(
            "INSERT INTO itsm_change_links(id, change_id, target_type, target_id, link_type, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, row_id, target_type, resolved_id, link_type, ctx_username, now_str()],
        )
        .map_err(ApiError::from)?;
        link_id.set(id);
        // Keep the denormalised id lists in sync for incident/problem/
        // request links.
        let (col, arr): (&str, Vec<String>) = match target_type.as_str() {
            "incident" => (
                "linked_incident_ids_json",
                parse_str_array_json(&row.linked_incident_ids_json),
            ),
            "problem" => (
                "linked_problem_ids_json",
                parse_str_array_json(&row.linked_problem_ids_json),
            ),
            "request" => (
                "linked_request_ids_json",
                parse_str_array_json(&row.linked_request_ids_json),
            ),
            _ => ("", Vec::new()),
        };
        if !col.is_empty() && !arr.contains(&resolved_id) {
            let mut next = arr.clone();
            next.push(resolved_id.clone());
            conn.execute(
                &format!("UPDATE itsm_changes SET {col} = ?1 WHERE id = ?2"),
                params![to_json_array(&next), row_id],
            )
            .map_err(ApiError::from)?;
        }
        bump_change_version(conn, &row, &ctx_username)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_UPDATED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "changedFields": ["links"], "updatedBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.link.add",
        &row_id,
        "success",
        &format!("{target_type}:{target_id}"),
    );
    Ok(json!({
        "id": link_id.take(), "targetType": target_type, "targetId": resolved_id,
        "linkType": link_type, "createdBy": ctx.username, "createdAt": now_str(),
    }))
}

pub fn remove_change_link(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.removeLink", Some(PERM_CHANGE_WRITE))?;
    let row = load_change_simple(engine, params)?;
    let link_id = p_str(params, "linkId")?.to_string();
    let (target_type, target_id): (String, String) = engine
        .conn
        .query_row(
            "SELECT target_type, target_id FROM itsm_change_links WHERE id = ?1 AND change_id = ?2",
            params![link_id, row.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Link not found: {link_id}")))?;
    // The creation-path link is provenance and immutable: the link
    // created by createFromIncident (fixed-by-change) cannot be
    // removed while the change exists.
    if target_type == "incident" {
        let is_origin_link: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_change_links WHERE id = ?1 AND link_type = 'fixed-by-change'",
                params![link_id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if is_origin_link > 0 && row.origin == "incident" {
            return Err(ApiError::validation(
                "The incident link created by createFromIncident is provenance and cannot be removed",
            ));
        }
    }
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "DELETE FROM itsm_change_links WHERE id = ?1",
            params![link_id],
        )
        .map_err(ApiError::from)?;
        let (col, arr): (&str, Vec<String>) = match target_type.as_str() {
            "incident" => (
                "linked_incident_ids_json",
                parse_str_array_json(&row.linked_incident_ids_json),
            ),
            "problem" => (
                "linked_problem_ids_json",
                parse_str_array_json(&row.linked_problem_ids_json),
            ),
            "request" => (
                "linked_request_ids_json",
                parse_str_array_json(&row.linked_request_ids_json),
            ),
            _ => ("", Vec::new()),
        };
        if !col.is_empty() {
            let next: Vec<String> = arr.into_iter().filter(|v| v != &target_id).collect();
            conn.execute(
                &format!("UPDATE itsm_changes SET {col} = ?1 WHERE id = ?2"),
                params![to_json_array(&next), row_id],
            )
            .map_err(ApiError::from)?;
        }
        bump_change_version(conn, &row, &ctx_username)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_UPDATED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "changedFields": ["links"], "updatedBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.link.remove",
        &row_id,
        "success",
        "",
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn add_change_attachment(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "itsm.change.addAttachment", Some(PERM_CHANGE_WRITE))?;
    let row = load_change_simple(engine, params)?;
    let file_name = valid_text(p_str(params, "fileName")?, "fileName", 255)?;
    let size_bytes = p_opt_i64(params, "sizeBytes").unwrap_or(0);
    if !(0..=MAX_ATTACHMENT_BYTES).contains(&size_bytes) {
        return Err(ApiError::validation(format!(
            "sizeBytes must be between 0 and {MAX_ATTACHMENT_BYTES}"
        )));
    }
    let content_hash = p_opt_str(params, "contentHash").unwrap_or("").to_string();
    if !content_hash.is_empty() && !is_sha256_hex(&content_hash) {
        return Err(ApiError::validation(
            "contentHash must be a SHA-256 hex string",
        ));
    }
    // Metadata only (S-05): never file contents, never in outbox.
    let external_ref = valid_text(p_str(params, "externalRef")?, "externalRef", 2000)?;
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let att_id = crypto::new_uuid();
    let att_id_c = att_id.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "INSERT INTO itsm_change_attachments(id, change_id, file_name, size_bytes, content_hash, external_ref, uploaded_by, uploaded_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![att_id_c, row_id, file_name, size_bytes, content_hash, external_ref, ctx_username, now_str()],
        )
        .map_err(ApiError::from)?;
        bump_change_version(conn, &row, &ctx_username)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_UPDATED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "changedFields": ["attachments"], "updatedBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.attachment.add",
        &row_id,
        "success",
        "",
    );
    Ok(json!({
        "id": att_id, "changeId": row.id, "changeNumber": row.number,
        "fileName": file_name, "sizeBytes": size_bytes,
        "contentHash": content_hash, "externalRef": external_ref,
        "uploadedBy": ctx.username, "uploadedAt": now_str(),
    }))
}

pub fn list_change_attachments(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "itsm.change.listAttachments",
        Some(PERM_CHANGE_READ),
    )?;
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let row = load_change(&engine.conn, &id_or_number, false)?;
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT id, file_name, size_bytes, content_hash, external_ref, uploaded_by, uploaded_at FROM itsm_change_attachments WHERE change_id = ?1 ORDER BY uploaded_at ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![row.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        let (id, file_name, size_bytes, content_hash, external_ref, uploaded_by, uploaded_at) =
            r.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "changeId": row.id, "changeNumber": row.number,
            "fileName": file_name, "sizeBytes": size_bytes,
            "contentHash": content_hash, "externalRef": external_ref,
            "uploadedBy": uploaded_by, "uploadedAt": uploaded_at,
        }));
    }
    Ok(Value::Array(out))
}

pub fn set_change_custom_field_value(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.setCustomFieldValue",
        Some(PERM_CHANGE_WRITE),
    )?;
    let row = load_change_simple(engine, params)?;
    let key = p_str(params, "key")?.to_string();
    let value = params
        .get("value")
        .cloned()
        .ok_or_else(|| ApiError::validation("Missing parameter: value"))?;
    let def = load_custom_field_def_by_key(&engine.conn, "change", &key)?
        .ok_or_else(|| ApiError::validation(format!("Unknown custom field: {key}")))?;
    if def.status != "active" {
        return Err(ApiError::validation(format!(
            "Custom field {key} is deprecated and accepts no new values"
        )));
    }
    let normalized = validate_custom_value(&engine.conn, &def, &value)?;
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let def_version = def.version;
    let corr = correlation_from(params);
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        store_custom_field_value(conn, "change", &row_id, &def, &normalized, &ctx_username)?;
        bump_change_version(conn, &row, &ctx_username)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_UPDATED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "changedFields": [format!("customFields.{key}")], "updatedBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.customfield.set",
        &row_id,
        "success",
        &format!("{key} (definition v{def_version})"),
    );
    let row = load_change(&engine.conn, &row_id, false)?;
    change_json(engine, &row)
}

pub fn delete_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.change.delete", Some(PERM_RECORD_DELETE))?;
    let row = load_change(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_change_owned(&row)?;
    check_change_version(&row, params)?;
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let corr = correlation_from(params);
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "UPDATE itsm_changes SET deleted_at = ?1, deleted_by = ?2 WHERE id = ?3",
            params![now_str(), ctx_username, row_id],
        )
        .map_err(ApiError::from)?;
        enqueue_change_event(
            conn,
            &engine.instance_id,
            CHG_EVENT_DELETED,
            &row_id,
            &ctx,
            corr.as_deref(),
            json!({"number": row_number, "deletedBy": ctx_username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.delete",
        &row_id,
        "success",
        "soft-delete",
    );
    let _ = reason;
    Ok(json!({"id": row_id, "number": row_number, "deleted": true}))
}

// ---------------------------------------------------------------------------
// Calendar (data only — UI is Track B)
// ---------------------------------------------------------------------------

/// Additive extra method (the Step 3 list names only listCalendar):
/// creates a maintenance window, blackout period, or freeze period.
pub fn add_calendar_entry(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.addCalendarEntry",
        Some(PERM_CHANGE_WRITE),
    )?;
    let kind = p_str(params, "kind")?.to_string();
    if !CALENDAR_KINDS.contains(&kind.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown kind: {kind} (maintenance, blackout, freeze)"
        )));
    }
    let name = valid_text(p_str(params, "name")?, "name", 200)?;
    let start = p_str(params, "start")?.to_string();
    let end = p_str(params, "end")?.to_string();
    let s_dt = parse_instant(&start)?;
    let e_dt = parse_instant(&end)?;
    if e_dt <= s_dt {
        return Err(ApiError::validation("end must be after start"));
    }
    let tz = match p_opt_str(params, "timezone") {
        Some(t) => valid_timezone(t)?,
        None => "UTC".to_string(),
    };
    let ci_scope = parse_str_array(params, "ciScope")?;
    let owner = p_opt_str(params, "owner").unwrap_or("").to_string();
    let reason = p_opt_str(params, "reason").unwrap_or("").to_string();
    let id = crypto::new_uuid();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine.conn.execute(
            "INSERT INTO itsm_change_calendar(id, kind, name, ci_scope_json, start_at, end_at, timezone, owner, reason, active, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?11)",
            params![id, kind, name, to_json_array(&ci_scope), start, end, tz, owner, reason, ctx_username, now_str()],
        )
        .map_err(ApiError::from)?;
        enqueue_event_for(
            &engine.conn,
            &engine.instance_id,
            "change-calendar",
            "itsm.change.calendar_entry_created",
            &id,
            &id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"id": id, "kind": kind, "name": name, "windowTimezone": tz}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.calendar.add",
        &id,
        "success",
        &format!("{kind} {name}"),
    );
    Ok(json!({
        "id": id, "kind": kind, "name": name, "ciScope": ci_scope,
        "start": start, "end": end, "timezone": tz,
        "owner": owner, "reason": reason, "active": true,
        "createdBy": ctx.username,
    }))
}

pub fn list_change_calendar(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx =
        engine.require_session(params, "itsm.change.listCalendar", Some(PERM_CHANGE_READ))?;
    let now = chrono::Utc::now();
    let from = p_opt_str(params, "from")
        .map(|s| s.to_string())
        .unwrap_or_else(|| now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    let to = p_opt_str(params, "to")
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            (now + chrono::Duration::days(30)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        });
    parse_instant(&from)?;
    parse_instant(&to)?;
    // Changes with a window overlapping the range.
    let mut stmt = engine
        .conn
        .prepare(
            &format!("SELECT {CHANGE_COLS} FROM itsm_changes WHERE deleted_at IS NULL AND scheduled_start IS NOT NULL AND scheduled_start < ?1 AND scheduled_end > ?2 ORDER BY scheduled_start ASC"),
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![to, from], ChangeRow::from_row)
        .map_err(ApiError::from)?;
    let mut changes = Vec::new();
    for row in rows {
        let row = row.map_err(ApiError::from)?;
        changes.push(change_json(engine, &row)?);
    }
    // Calendar entries overlapping the range, grouped by kind.
    let mut stmt = engine
        .conn
        .prepare("SELECT id, kind, name, ci_scope_json, start_at, end_at, timezone, owner, reason, active, created_by, created_at FROM itsm_change_calendar WHERE active = 1 AND start_at < ?1 AND end_at > ?2 ORDER BY start_at ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![to, from], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, String>(11)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut maintenance = Vec::new();
    let mut blackout = Vec::new();
    let mut freeze = Vec::new();
    for row in rows {
        let (id, kind, name, scope, start, end, tz, owner, reason, active, created_by, created_at) =
            row.map_err(ApiError::from)?;
        let entry = json!({
            "id": id, "kind": kind, "name": name,
            "ciScope": parse_str_array_json(&scope),
            "start": start, "end": end, "timezone": tz,
            "owner": owner, "reason": reason, "active": active != 0,
            "createdBy": created_by, "createdAt": created_at,
        });
        match kind.as_str() {
            "maintenance" => maintenance.push(entry),
            "blackout" => blackout.push(entry),
            "freeze" => freeze.push(entry),
            _ => {}
        }
    }
    // Open conflicts for the changes in range.
    let mut conflicts = Vec::new();
    for ch in &changes {
        if let Some(cid) = ch["id"].as_str() {
            conflicts.extend(open_conflicts_of(&engine.conn, cid)?);
        }
    }
    Ok(json!({
        "from": from, "to": to,
        "changes": changes,
        "maintenanceWindows": maintenance,
        "blackoutPeriods": blackout,
        "freezePeriods": freeze,
        "conflicts": conflicts,
    }))
}

// ---------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------

pub fn create_change_template(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.createTemplate",
        Some(PERM_CHANGE_WRITE),
    )?;
    let name = valid_text(p_str(params, "name")?, "name", 200)?;
    let description = p_opt_str(params, "description").unwrap_or("").to_string();
    let steps = parse_steps(params)?;
    if steps.is_empty() {
        return Err(ApiError::validation(
            "A standard-change template requires at least one step",
        ));
    }
    let verification_plan = p_opt_str(params, "verificationPlan")
        .unwrap_or("")
        .to_string();
    let backout_plan = p_opt_str(params, "backoutPlan").unwrap_or("").to_string();
    let risk_level = p_opt_str(params, "riskLevel").unwrap_or("medium");
    if !RISK_LEVELS.contains(&risk_level) {
        return Err(ApiError::validation(format!(
            "Unknown riskLevel: {risk_level}"
        )));
    }
    let allowed_ci_scope = parse_str_array(params, "allowedCiScope")?;
    let allowed_windows: Vec<Value> = params
        .get("allowedWindows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for w in &allowed_windows {
        let (Some(s), Some(e)) = (
            w.get("start").and_then(|v| v.as_str()),
            w.get("end").and_then(|v| v.as_str()),
        ) else {
            return Err(ApiError::validation(
                "Each allowedWindow requires start and end instants",
            ));
        };
        if parse_instant(e)? <= parse_instant(s)? {
            return Err(ApiError::validation(
                "allowedWindow end must be after start",
            ));
        }
    }
    let approval_policy_id = p_opt_str(params, "approvalPolicyId").map(|s| s.to_string());
    let id = format!("tpl_{}", crypto::new_uuid());
    let ctx_username = ctx.username.clone();
    let now = now_str();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO itsm_change_templates(id, version, name, description, steps_json, verification_plan, backout_plan, risk_level, allowed_ci_scope_json, allowed_windows_json, approval_policy_id, active, created_by, created_at) VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11, ?12)",
                params![
                    id, name, description,
                    serde_json::to_string(&steps).unwrap_or_else(|_| "[]".to_string()),
                    verification_plan, backout_plan, risk_level,
                    to_json_array(&allowed_ci_scope),
                    serde_json::to_string(&allowed_windows).unwrap_or_else(|_| "[]".to_string()),
                    approval_policy_id, ctx_username, now,
                ],
            )
            .map_err(ApiError::from)?;
        enqueue_event_for(
            &engine.conn,
            &engine.instance_id,
            "change-template",
            "itsm.change.template_created",
            &id,
            &id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"id": id, "name": name, "riskLevel": risk_level}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.template.create",
        &id,
        "success",
        &format!("v1 {name}"),
    );
    let tpl = load_template(&engine.conn, &id, Some(1))?;
    Ok(tpl.json())
}

pub fn list_change_templates(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx =
        engine.require_session(params, "itsm.change.listTemplates", Some(PERM_CHANGE_READ))?;
    let include_inactive = p_bool(params, "includeInactive", false);
    let sql = if include_inactive {
        format!("SELECT {TEMPLATE_COLS} FROM itsm_change_templates t WHERE t.version = (SELECT MAX(version) FROM itsm_change_templates WHERE id = t.id) ORDER BY t.name ASC")
    } else {
        format!("SELECT {TEMPLATE_COLS} FROM itsm_change_templates t WHERE t.active = 1 AND t.version = (SELECT MAX(version) FROM itsm_change_templates WHERE id = t.id) ORDER BY t.name ASC")
    };
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], TemplateRow::from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?.json());
    }
    Ok(json!({"templates": out, "total": out.len()}))
}

pub fn get_change_template(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.change.getTemplate", Some(PERM_CHANGE_READ))?;
    let id = p_str(params, "id")?.to_string();
    let version = p_opt_i64(params, "version");
    let tpl = load_template(&engine.conn, &id, version)?;
    Ok(tpl.json())
}

pub fn deactivate_change_template(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.change.deactivateTemplate",
        Some(PERM_CHANGE_WRITE),
    )?;
    let id = p_str(params, "id")?.to_string();
    let tpl = load_template(&engine.conn, &id, None)?;
    if !tpl.active {
        return Err(ApiError::validation(format!(
            "Template {id} is already deactivated"
        )));
    }
    let tpl_name = tpl.name.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_change_templates SET active = 0, deactivated_at = ?1, deactivated_by = ?2 WHERE id = ?3",
                params![now_str(), ctx.username, id],
            )
            .map_err(ApiError::from)?;
        enqueue_event_for(
            &engine.conn,
            &engine.instance_id,
            "change-template",
            "itsm.change.template_deactivated",
            &id,
            &id,
            &ctx,
            correlation_from(params).as_deref(),
            None,
            json!({"id": id, "name": tpl_name}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.change.template.deactivate",
        &id,
        "success",
        "",
    );
    let tpl = load_template(&engine.conn, &id, None)?;
    Ok(tpl.json())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handlers::dispatch;
    use rusqlite::params as sqlparams;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Fresh engine in a temp data dir (real migrations, real seeding).
    /// Users are inserted directly with a dummy password hash — no
    /// login is exercised here; sessions are inserted directly with a
    /// known token, so tests run the real `dispatch` permission path.
    struct Fixture {
        engine: Engine,
        dir: std::path::PathBuf,
        admin: String,
        operator: String,
        readonly: String,
        approver: String,
    }

    impl Fixture {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "molecule-itsm-test-{}-{}",
                std::process::id(),
                n
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let engine = Engine::open(&dir).expect("Engine::open in test");
            let mut f = Self {
                engine,
                dir,
                admin: String::new(),
                operator: String::new(),
                readonly: String::new(),
                approver: String::new(),
            };
            f.admin = f.mk_user("alice-admin", &["Admin"]);
            f.operator = f.mk_user("bob-operator", &["Network Engineer-Operator"]);
            f.readonly = f.mk_user("carol-readonly", &["Read-Only"]);
            f.approver = f.mk_user("dan-approver", &["Approver"]);
            f
        }

        fn mk_user(&mut self, username: &str, roles: &[&str]) -> String {
            let roles_json = serde_json::to_string(roles).unwrap();
            self.engine
                .conn
                .execute(
                    "INSERT INTO users(username, display_name, password_hash, recovery_codes_json, status, roles_json, created_at) VALUES (?1, ?2, 'dummy-hash', '[]', 'active', ?3, ?4)",
                    sqlparams![username, username, roles_json, now_str()],
                )
                .unwrap();
            let token = format!("tok-{username}");
            let now = now_str();
            // Far-future expiry; last activity now (no idle timeout).
            let expires = "2999-01-01T00:00:00Z";
            self.engine
                .conn
                .execute(
                    "INSERT INTO sessions(id, token_hash, username, created_at, last_activity_at, expires_at, auth_method, mfa_verified, state, pending) VALUES (?1, ?2, ?3, ?4, ?4, ?5, 'password', 0, 'active', 0)",
                    sqlparams![crypto::new_uuid(), crypto::token_hash(&token), username, now, expires],
                )
                .unwrap();
            token
        }

        fn call(&self, method: &str, params: Value) -> Result<Value, ApiError> {
            dispatch(&self.engine, method, &params)
        }

        fn create(&self, token: &str, title: &str) -> Value {
            self.call(
                "itsm.incident.create",
                json!({
                    "sessionId": token,
                    "title": title,
                    "description": "test incident",
                    "category": "network.link-down",
                    "impact": 2,
                    "urgency": 2,
                }),
            )
            .expect("create incident in test")
        }

        fn get(&self, token: &str, id: &str) -> Value {
            self.call("itsm.incident.get", json!({"sessionId": token, "id": id}))
                .expect("get incident in test")
        }

        fn outbox_count(&self, status: &str) -> i64 {
            self.engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM itsm_outbox WHERE status = ?1",
                    sqlparams![status],
                    |r| r.get(0),
                )
                .unwrap()
        }

        fn incident_count(&self) -> i64 {
            self.engine
                .conn
                .query_row("SELECT COUNT(*) FROM itsm_incidents", [], |r| r.get(0))
                .unwrap()
        }

        fn audit_count(&self, action: &str) -> i64 {
            self.engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM audit WHERE action = ?1",
                    sqlparams![action],
                    |r| r.get(0),
                )
                .unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn err_code(e: &ApiError) -> String {
        serde_json::to_string(&e.code).unwrap()
    }

    #[test]
    fn priority_matrix_matches_domain_model() {
        assert_eq!(derive_priority(1, 1).unwrap(), "P1");
        assert_eq!(derive_priority(1, 2).unwrap(), "P1");
        assert_eq!(derive_priority(2, 1).unwrap(), "P1");
        assert_eq!(derive_priority(1, 3).unwrap(), "P2");
        assert_eq!(derive_priority(2, 2).unwrap(), "P2");
        assert_eq!(derive_priority(3, 1).unwrap(), "P2");
        assert_eq!(derive_priority(1, 4).unwrap(), "P3");
        assert_eq!(derive_priority(2, 3).unwrap(), "P3");
        assert_eq!(derive_priority(3, 2).unwrap(), "P3");
        assert_eq!(derive_priority(4, 1).unwrap(), "P3");
        assert_eq!(derive_priority(2, 4).unwrap(), "P4");
        assert_eq!(derive_priority(3, 3).unwrap(), "P4");
        assert_eq!(derive_priority(4, 2).unwrap(), "P4");
        assert_eq!(derive_priority(3, 4).unwrap(), "P5");
        assert_eq!(derive_priority(4, 3).unwrap(), "P5");
        assert_eq!(derive_priority(4, 4).unwrap(), "P5");
        assert!(derive_priority(0, 2).is_err());
        assert!(derive_priority(2, 5).is_err());
    }

    #[test]
    fn state_machine_shape() {
        assert_eq!(
            IncidentState::New.allowed_next(),
            &[
                IncidentState::Triaged,
                IncidentState::Resolved,
                IncidentState::Cancelled
            ]
        );
        assert_eq!(
            IncidentState::Resolved.allowed_next(),
            &[
                IncidentState::Closed,
                IncidentState::InProgress,
                IncidentState::Cancelled
            ]
        );
        assert!(IncidentState::Closed.allowed_next() == [IncidentState::New]);
        assert!(IncidentState::Cancelled.allowed_next().is_empty());
        assert!(IncidentState::is_reopen(
            IncidentState::Resolved,
            IncidentState::InProgress
        ));
        assert!(IncidentState::is_reopen(
            IncidentState::Closed,
            IncidentState::New
        ));
        assert!(!IncidentState::is_reopen(
            IncidentState::New,
            IncidentState::Triaged
        ));
        assert!(IncidentState::Closed.is_terminal());
        assert!(IncidentState::Cancelled.is_terminal());
        assert!(!IncidentState::Resolved.is_terminal());
    }

    #[test]
    fn create_incident_happy_path() {
        let f = Fixture::new();
        let inc = f.create(&f.operator.clone(), "Uplink flapping");
        assert_eq!(inc["number"], "INC-000001");
        assert_eq!(inc["lifecycleState"], "new");
        assert_eq!(inc["priority"], "P2");
        assert_eq!(inc["effectivePriority"], "P2");
        assert_eq!(inc["version"], 1);
        assert_eq!(inc["approvalState"], "not-required");
        assert_eq!(inc["executionState"], "not-applicable");
        assert_eq!(inc["verificationState"], "not-applicable");
        assert_eq!(inc["ownership"], "molecule");
        assert_eq!(inc["originSystem"], "molecule");
        assert_eq!(inc["reporterId"], "bob-operator");
        assert_eq!(inc["reopenCount"], 0);
        assert_eq!(inc["majorIncident"], false);
        // Second incident gets the next number, never reused.
        let inc2 = f.create(&f.operator.clone(), "Second");
        assert_eq!(inc2["number"], "INC-000002");
        // Outbox: one created event per incident, sequence starts at 1.
        assert_eq!(f.outbox_count("pending"), 2);
        let seq: i64 = f
            .engine
            .conn
            .query_row(
                "SELECT aggregate_sequence FROM itsm_outbox WHERE event_type = 'itsm.incident.created' ORDER BY created_at ASC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(seq, 1);
        assert_eq!(f.audit_count("itsm.incident.create"), 2);
        // Timeline has the creation activity.
        let acts = f
            .call(
                "itsm.incident.listActivities",
                json!({"sessionId": f.operator, "id": inc["id"]}),
            )
            .unwrap();
        assert_eq!(acts.as_array().unwrap().len(), 1);
    }

    #[test]
    fn create_validation_rejects_bad_input_with_no_side_effects() {
        let f = Fixture::new();
        let bad = |params: Value| f.call("itsm.incident.create", params);
        // Unknown category.
        let e = bad(json!({"sessionId": f.operator, "title": "x", "category": "nope", "impact": 2, "urgency": 2})).unwrap_err();
        assert_eq!(err_code(&e), "\"VALIDATION_FAILED\"");
        // Impact out of range.
        assert!(bad(json!({"sessionId": f.operator, "title": "x", "category": "other", "impact": 5, "urgency": 2})).is_err());
        // Missing title.
        assert!(bad(
            json!({"sessionId": f.operator, "category": "other", "impact": 2, "urgency": 2})
        )
        .is_err());
        // Caller-supplied derived state is refused, not silently stored.
        assert!(bad(json!({"sessionId": f.operator, "title": "x", "category": "other", "impact": 2, "urgency": 2, "executionState": "executed"})).is_err());
        // No SLA policy may be referenced (none exist in Step 2).
        assert!(bad(json!({"sessionId": f.operator, "title": "x", "category": "other", "impact": 2, "urgency": 2, "slaPolicyId": "sla-1"})).is_err());
        // CI reference dangles (no CMDB in Step 2).
        assert!(bad(json!({"sessionId": f.operator, "title": "x", "category": "other", "impact": 2, "urgency": 2, "configurationItemId": "ci-1"})).is_err());
        // Nothing persisted: no incident rows, no outbox rows.
        assert_eq!(f.incident_count(), 0);
        assert_eq!(f.outbox_count("pending"), 0);
    }

    #[test]
    fn lifecycle_full_walk_with_illegal_transitions_refused() {
        let f = Fixture::new();
        let op = f.operator.clone();
        let inc = f.create(&op, "Walk");
        let id = inc["id"].as_str().unwrap().to_string();
        let v = |inc: &Value| inc["version"].as_i64().unwrap();

        // new -> closed is illegal.
        let e = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "closed", "reason": "x"}),
            )
            .unwrap_err();
        assert!(e.message.contains("not allowed"));
        assert!(e.message.contains("triaged, resolved, cancelled"));
        // new -> resolved with 'fixed' is refused (nothing diagnosed).
        let e = f
            .call(
                "itsm.incident.resolve",
                json!({"sessionId": op, "id": id, "version": v(&inc), "resolutionCode": "fixed", "resolutionNotes": "fixed it"}),
            )
            .unwrap_err();
        assert!(e.message.contains("nothing was diagnosed"));
        // new -> triaged without assignee/group is refused.
        let e = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "triaged"}),
            )
            .unwrap_err();
        assert!(e.message.contains("assignee"));
        // Assign to a user without incident-write (read-only user) refused.
        let e = f
            .call(
                "itsm.incident.assign",
                json!({"sessionId": op, "id": id, "version": v(&inc), "assigneeId": "carol-readonly"}),
            )
            .unwrap_err();
        assert!(e.message.contains("does not hold"));
        // Assign to the operator, then triage.
        let inc = f
            .call(
                "itsm.incident.assign",
                json!({"sessionId": op, "id": id, "version": v(&inc), "assigneeId": "bob-operator"}),
            )
            .unwrap();
        assert_eq!(inc["assigneeId"], "bob-operator");
        assert!(inc["firstResponseAt"].is_string());
        let inc = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "triaged"}),
            )
            .unwrap();
        assert_eq!(inc["lifecycleState"], "triaged");
        // triaged -> in-progress sets workStartedAt.
        let inc = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "in-progress"}),
            )
            .unwrap();
        assert_eq!(inc["lifecycleState"], "in-progress");
        assert!(inc["workStartedAt"].is_string());
        // in-progress -> pending without a reason is refused.
        let e = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "pending"}),
            )
            .unwrap_err();
        assert!(e.message.contains("pendingReason"));
        // awaiting-change without a linked change is refused (Step 3:
        // the reason now requires an existing change record).
        let e = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "pending", "pendingReason": "awaiting-change"}),
            )
            .unwrap_err();
        assert!(e.message.contains("requires a linked change record"));
        // pending with awaiting-requester pauses the SLA clock (as data).
        let inc = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "pending", "pendingReason": "awaiting-requester"}),
            )
            .unwrap();
        assert_eq!(inc["lifecycleState"], "pending");
        assert_eq!(inc["slaPaused"], true);
        // pending -> in-progress resumes.
        let inc = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "in-progress"}),
            )
            .unwrap();
        assert_eq!(inc["slaPaused"], false);
        assert_eq!(inc["pendingReason"], Value::Null);
        // Resolve without notes is refused.
        let e = f
            .call(
                "itsm.incident.resolve",
                json!({"sessionId": op, "id": id, "version": v(&inc), "resolutionCode": "fixed"}),
            )
            .unwrap_err();
        assert!(e.message.contains("resolutionNotes"));
        // known-error is refused without a linked known-error
        // problem (Step 4: problems exist; the code now resolves the
        // link instead of refusing outright).
        let e = f
            .call(
                "itsm.incident.resolve",
                json!({"sessionId": op, "id": id, "version": v(&inc), "resolutionCode": "known-error", "resolutionNotes": "n"}),
            )
            .unwrap_err();
        assert!(e.message.contains("requires a linked problem record"));
        let e = f
            .call(
                "itsm.incident.resolve",
                json!({"sessionId": op, "id": id, "version": v(&inc), "resolutionCode": "fixed-by-change", "resolutionNotes": "n"}),
            )
            .unwrap_err();
        assert!(e.message.contains("requires a linked change record"));
        // Resolve for real, then close, then reopen from closed.
        let inc = f
            .call(
                "itsm.incident.resolve",
                json!({"sessionId": op, "id": id, "version": v(&inc), "resolutionCode": "fixed", "resolutionNotes": "Replaced the optic."}),
            )
            .unwrap();
        assert_eq!(inc["lifecycleState"], "resolved");
        assert!(inc["resolvedAt"].is_string());
        // resolved -> in-progress is a reopen (count increments).
        let inc = f
            .call(
                "itsm.incident.reopen",
                json!({"sessionId": op, "id": id, "version": v(&inc), "reason": "Still flapping"}),
            )
            .unwrap();
        assert_eq!(inc["lifecycleState"], "in-progress");
        assert_eq!(inc["reopenCount"], 1);
        assert_eq!(inc["resolvedAt"], Value::Null);
        let inc = f
            .call(
                "itsm.incident.resolve",
                json!({"sessionId": op, "id": id, "version": v(&inc), "resolutionCode": "fixed", "resolutionNotes": "Replaced the line card."}),
            )
            .unwrap();
        let inc = f
            .call(
                "itsm.incident.close",
                json!({"sessionId": op, "id": id, "version": v(&inc), "reason": "Requester confirmed"}),
            )
            .unwrap();
        assert_eq!(inc["lifecycleState"], "closed");
        assert!(inc["closedAt"].is_string());
        // closed -> triaged is illegal; closed -> new via reopen works.
        let e = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "triaged"}),
            )
            .unwrap_err();
        assert!(e.message.contains("not allowed"));
        let inc = f
            .call(
                "itsm.incident.reopen",
                json!({"sessionId": op, "id": id, "version": v(&inc), "reason": "Recurred after closure"}),
            )
            .unwrap();
        assert_eq!(inc["lifecycleState"], "new");
        assert_eq!(inc["reopenCount"], 2);
        // Cancel from new, then nothing may leave cancelled.
        let inc = f
            .call(
                "itsm.incident.cancel",
                json!({"sessionId": op, "id": id, "version": v(&inc), "reason": "Not an incident after all"}),
            )
            .unwrap();
        assert_eq!(inc["lifecycleState"], "cancelled");
        let e = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "new"}),
            )
            .unwrap_err();
        assert!(e.message.contains("not allowed"));
        // Outbox holds one event per mutation, in aggregate order.
        let seqs: Vec<i64> = {
            let mut stmt = f
                .engine
                .conn
                .prepare(
                    "SELECT aggregate_sequence FROM itsm_outbox WHERE entity_id = ?1 ORDER BY aggregate_sequence ASC",
                )
                .unwrap();
            let rows = stmt
                .query_map(sqlparams![id], |r| r.get::<_, i64>(0))
                .unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        assert!(!seqs.is_empty());
        for (i, s) in seqs.iter().enumerate() {
            assert_eq!(
                *s,
                (i + 1) as i64,
                "aggregate_sequence must be gapless from 1"
            );
        }
        let types: Vec<String> = {
            let mut stmt = f
                .engine
                .conn
                .prepare(
                    "SELECT event_type FROM itsm_outbox WHERE entity_id = ?1 ORDER BY aggregate_sequence ASC",
                )
                .unwrap();
            let rows = stmt
                .query_map(sqlparams![id], |r| r.get::<_, String>(0))
                .unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        assert!(types.contains(&"itsm.incident.created".to_string()));
        assert!(types.contains(&"itsm.incident.assigned".to_string()));
        assert!(types.contains(&"itsm.incident.resolved".to_string()));
        assert!(types.contains(&"itsm.incident.closed".to_string()));
        assert!(types.contains(&"itsm.incident.reopened".to_string()));
        assert!(types.contains(&"itsm.incident.cancelled".to_string()));
    }

    #[test]
    fn permission_enforcement_per_role() {
        let f = Fixture::new();
        // Read-Only cannot create.
        let e = f
            .call(
                "itsm.incident.create",
                json!({"sessionId": f.readonly, "title": "x", "category": "other", "impact": 1, "urgency": 1}),
            )
            .unwrap_err();
        assert_eq!(err_code(&e), "\"PERMISSION_DENIED\"");
        // Approver cannot create (D-01: itsm.change:approve only, Step 3).
        let e = f
            .call(
                "itsm.incident.create",
                json!({"sessionId": f.approver, "title": "x", "category": "other", "impact": 1, "urgency": 1}),
            )
            .unwrap_err();
        assert_eq!(err_code(&e), "\"PERMISSION_DENIED\"");
        // Approver cannot even read incidents in Step 2.
        let e = f
            .call("itsm.incident.list", json!({"sessionId": f.approver}))
            .unwrap_err();
        assert_eq!(err_code(&e), "\"PERMISSION_DENIED\"");
        // Operator creates; Read-Only reads; Read-Only cannot mutate.
        let inc = f.create(&f.operator.clone(), "Perm test");
        let id = inc["id"].as_str().unwrap().to_string();
        let got = f.get(&f.readonly.clone(), &id);
        assert_eq!(got["number"], "INC-000001");
        let listed = f
            .call("itsm.incident.list", json!({"sessionId": f.readonly}))
            .unwrap();
        assert_eq!(listed["total"], 1);
        let e = f
            .call(
                "itsm.incident.update",
                json!({"sessionId": f.readonly, "id": id, "version": 1, "title": "nope"}),
            )
            .unwrap_err();
        assert_eq!(err_code(&e), "\"PERMISSION_DENIED\"");
        let e = f
            .call(
                "itsm.incident.addComment",
                json!({"sessionId": f.readonly, "id": id, "body": "nope"}),
            )
            .unwrap_err();
        assert_eq!(err_code(&e), "\"PERMISSION_DENIED\"");
        // Custom-field definitions are Admin-only.
        let e = f
            .call(
                "itsm.customField.createDefinition",
                json!({"sessionId": f.operator, "key": "circuit_id", "label": "Circuit", "fieldType": "text"}),
            )
            .unwrap_err();
        assert_eq!(err_code(&e), "\"PERMISSION_DENIED\"");
        let def = f
            .call(
                "itsm.customField.createDefinition",
                json!({"sessionId": f.admin, "key": "circuit_id", "label": "Circuit", "fieldType": "text"}),
            )
            .unwrap();
        assert_eq!(def["version"], 1);
        // Operator cannot delete (needs itsm.record:delete, Admin-only).
        let e = f
            .call(
                "itsm.incident.delete",
                json!({"sessionId": f.operator, "id": id, "reason": "x"}),
            )
            .unwrap_err();
        assert_eq!(err_code(&e), "\"PERMISSION_DENIED\"");
        // No session at all is refused.
        let e = f.call("itsm.incident.list", json!({})).unwrap_err();
        assert_eq!(err_code(&e), "\"SESSION_EXPIRED\"");
    }

    #[test]
    fn optimistic_concurrency_conflict() {
        let f = Fixture::new();
        let inc = f.create(&f.operator.clone(), "Versioned");
        let id = inc["id"].as_str().unwrap().to_string();
        let e = f
            .call(
                "itsm.incident.update",
                json!({"sessionId": f.operator, "id": id, "version": 99, "title": "stale"}),
            )
            .unwrap_err();
        assert_eq!(err_code(&e), "\"CONFLICT\"");
        let e = f
            .call(
                "itsm.incident.update",
                json!({"sessionId": f.operator, "id": id, "title": "no version"}),
            )
            .unwrap_err();
        assert_eq!(err_code(&e), "\"VALIDATION_FAILED\"");
        let inc = f
            .call(
                "itsm.incident.update",
                json!({"sessionId": f.operator, "id": id, "version": 1, "title": "fresh"}),
            )
            .unwrap();
        assert_eq!(inc["version"], 2);
        assert_eq!(inc["title"], "fresh");
    }

    #[test]
    fn outbox_atomicity_rollback() {
        let f = Fixture::new();
        // Mechanism test: open a savepoint, write a domain row + an
        // outbox event, force a failure (duplicate event_id), roll
        // back — neither row may survive.
        let conn = &f.engine.conn;
        tx_begin(conn).unwrap();
        let incident_id = crypto::new_uuid();
        conn.execute(
            "INSERT INTO itsm_incidents(id, number, version, title, description, category, impact, urgency, priority, reporter_id, lifecycle_state, approval_state, execution_state, verification_state, sync_state_json, reopen_count, major_incident, tags_json, source, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES (?1, 'INC-999999', 1, 'atomic', '', 'other', 1, 1, 'P3', 'bob-operator', 'new', 'not-required', 'not-applicable', 'not-applicable', '{}', 0, 0, '[]', 'api', 'molecule', '', 'molecule', 'bob-operator', '2026-12-01T00:00:00Z', 'bob-operator', '2026-12-01T00:00:00Z')",
            sqlparams![incident_id],
        )
        .unwrap();
        let ctx = SessionCtx {
            id: "s".into(),
            username: "bob-operator".into(),
            roles: vec!["Network Engineer-Operator".into()],
            permissions: vec![PERM_INCIDENT_WRITE.into()],
            mfa_verified: false,
        };
        let event_id = enqueue_event(
            conn,
            "test-instance",
            EVENT_CREATED,
            &incident_id,
            &incident_id,
            &ctx,
            None,
            None,
            json!({"number": "INC-999999"}),
        )
        .unwrap();
        // Forced failure: the same event_id again violates the PK.
        let dup = conn.execute(
            "INSERT INTO itsm_outbox(event_id, event_type, event_version, occurred_at, producer, entity_type, entity_id, aggregate_id, actor_json, aggregate_sequence, payload_json, status, attempts, created_at) VALUES (?1, 'itsm.incident.created', 1, '2026-12-01T00:00:00Z', 'molecule-engine', 'incident', ?2, ?2, '{}', 2, '{}', 'pending', 0, '2026-12-01T00:00:00Z')",
            sqlparams![event_id, incident_id],
        );
        assert!(dup.is_err(), "duplicate event_id must fail");
        tx_rollback(conn);
        assert_eq!(
            f.incident_count(),
            0,
            "rolled-back incident must not survive"
        );
        assert_eq!(
            f.outbox_count("pending"),
            0,
            "rolled-back event must not survive"
        );
        // Integration check: a rejected create leaves no trace either.
        let e = f
            .call(
                "itsm.incident.create",
                json!({"sessionId": f.operator, "title": "bad", "category": "nope", "impact": 1, "urgency": 1}),
            )
            .unwrap_err();
        assert_eq!(err_code(&e), "\"VALIDATION_FAILED\"");
        assert_eq!(f.incident_count(), 0);
        assert_eq!(f.outbox_count("pending"), 0);
        // Step 5: a successful commit carries the v7 envelope columns —
        // state + event commit together, with source/workspace/schema_id.
        let inc = f
            .call(
                "itsm.incident.create",
                json!({"sessionId": f.operator, "title": "envelope", "category": "other", "impact": 1, "urgency": 1}),
            )
            .unwrap();
        assert_eq!(f.incident_count(), 1);
        assert_eq!(f.outbox_count("pending"), 1);
        let (source, workspace, schema_id): (String, String, String) = f
            .engine
            .conn
            .query_row(
                "SELECT source, workspace, schema_id FROM itsm_outbox WHERE entity_id = ?1",
                sqlparams![inc["id"].as_str().unwrap()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(source, "molecule");
        assert_eq!(workspace, "default");
        assert_eq!(schema_id, "itsm.incident.created/v1");
    }

    #[test]
    fn custom_field_engine() {
        let f = Fixture::new();
        let admin = f.admin.clone();
        let op = f.operator.clone();
        // Reserved canonical key refused; bad key shape refused.
        assert!(f
            .call(
                "itsm.customField.createDefinition",
                json!({"sessionId": admin, "key": "title", "label": "Title", "fieldType": "text"}),
            )
            .is_err());
        assert!(f
            .call(
                "itsm.customField.createDefinition",
                json!({"sessionId": admin, "key": "Bad Key", "label": "Bad", "fieldType": "text"}),
            )
            .is_err());
        // enum without options refused.
        assert!(f
            .call(
                "itsm.customField.createDefinition",
                json!({"sessionId": admin, "key": "sev", "label": "Sev", "fieldType": "enum"}),
            )
            .is_err());
        // Create one of each D-06 type.
        for (key, ft, extra) in [
            ("circuit_id", "text", json!({})),
            (
                "vlan_id",
                "number",
                json!({"minValue": 1, "maxValue": 4094}),
            ),
            ("maint_date", "date", json!({})),
            ("site", "enum", json!({"options": ["site-a", "site-b"]})),
            ("is_outage", "boolean", json!({})),
        ] {
            let mut p = json!({"sessionId": admin, "key": key, "label": key, "fieldType": ft});
            if let Some(o) = extra.as_object() {
                for (k, v) in o {
                    p[k] = v.clone();
                }
            }
            let def = f.call("itsm.customField.createDefinition", p).unwrap();
            assert_eq!(def["fieldType"], ft);
        }
        // Duplicate key refused.
        assert!(f
            .call(
                "itsm.customField.createDefinition",
                json!({"sessionId": admin, "key": "site", "label": "Site 2", "fieldType": "text"}),
            )
            .is_err());
        let inc = f.create(&op, "CF test");
        let id = inc["id"].as_str().unwrap().to_string();
        // Valid values accepted; invalid ones refused per type.
        let set = |key: &str, value: Value| {
            f.call(
                "itsm.incident.setCustomFieldValue",
                json!({"sessionId": op, "id": id, "key": key, "value": value}),
            )
        };
        assert!(set("vlan_id", json!(100)).is_ok());
        assert!(set("vlan_id", json!(5000)).is_err(), "above max");
        assert!(
            set("vlan_id", json!("100")).is_err(),
            "string is not a number"
        );
        assert!(set("maint_date", json!("2026-13-01")).is_err(), "bad date");
        assert!(set("maint_date", json!("2026-12-15")).is_ok());
        assert!(set("site", json!("site-c")).is_err(), "not an option");
        assert!(set("site", json!("site-a")).is_ok());
        assert!(
            set("is_outage", json!("true")).is_err(),
            "string is not a boolean"
        );
        assert!(set("is_outage", json!(true)).is_ok());
        assert!(set("nope", json!("x")).is_err(), "unknown field");
        // Stored with the definition version they were validated against.
        let got = f.get(&op, &id);
        assert_eq!(got["customFields"]["vlan_id"]["value"], 100);
        assert_eq!(got["customFields"]["vlan_id"]["definitionVersion"], 1);
        assert_eq!(got["customFields"]["site"]["optionRetired"], false);
        // Update the enum definition: remove site-a. Old value is
        // preserved and flagged as retired, never deleted/coerced.
        let defs = f
            .call(
                "itsm.customField.listDefinitions",
                json!({"sessionId": admin, "recordType": "incident", "includeDeprecated": true}),
            )
            .unwrap();
        let site_def = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["key"] == "site")
            .unwrap()
            .clone();
        let updated = f
            .call(
                "itsm.customField.updateDefinition",
                json!({"sessionId": admin, "id": site_def["id"], "options": ["site-b", "site-c"]}),
            )
            .unwrap();
        assert_eq!(updated["version"], 2);
        // Type change refused; key change refused.
        assert!(f
            .call(
                "itsm.customField.updateDefinition",
                json!({"sessionId": admin, "id": site_def["id"], "fieldType": "text"}),
            )
            .is_err());
        assert!(f
            .call(
                "itsm.customField.updateDefinition",
                json!({"sessionId": admin, "id": site_def["id"], "key": "site2"}),
            )
            .is_err());
        let got = f.get(&op, &id);
        assert_eq!(got["customFields"]["site"]["value"], "site-a");
        assert_eq!(got["customFields"]["site"]["definitionVersion"], 1);
        assert_eq!(got["customFields"]["site"]["optionRetired"], true);
        // New values must use a current option.
        assert!(
            set("site", json!("site-a")).is_err(),
            "retired option rejected for new values"
        );
        assert!(set("site", json!("site-b")).is_ok());
        // migrateValues reports the retired value and no invalid ones.
        let report = f
            .call(
                "itsm.customField.migrateValues",
                json!({"sessionId": admin, "id": site_def["id"]}),
            )
            .unwrap();
        assert_eq!(report["checked"], 1);
        assert_eq!(report["invalid"].as_array().unwrap().len(), 0);
        // Deprecate: no new values, old values still readable.
        let dep = f
            .call(
                "itsm.customField.deprecateDefinition",
                json!({"sessionId": admin, "id": site_def["id"]}),
            )
            .unwrap();
        assert_eq!(dep["status"], "deprecated");
        assert!(
            set("site", json!("site-c")).is_err(),
            "deprecated def takes no new values"
        );
        let got = f.get(&op, &id);
        assert_eq!(got["customFields"]["site"]["value"], "site-b");
        // Required field: enforced at create.
        f.call(
            "itsm.customField.createDefinition",
            json!({"sessionId": admin, "key": "rca_owner", "label": "RCA owner", "fieldType": "text", "required": true}),
        )
        .unwrap();
        let e = f
            .call(
                "itsm.incident.create",
                json!({"sessionId": op, "title": "needs rca", "category": "other", "impact": 1, "urgency": 1}),
            )
            .unwrap_err();
        assert!(e.message.contains("rca_owner"));
        let inc2 = f
            .call(
                "itsm.incident.create",
                json!({"sessionId": op, "title": "has rca", "category": "other", "impact": 1, "urgency": 1, "customFields": {"rca_owner": "bob-operator"}}),
            )
            .unwrap();
        assert_eq!(inc2["customFields"]["rca_owner"]["value"], "bob-operator");
    }

    #[test]
    fn links_duplicates_and_parent_child() {
        let f = Fixture::new();
        let op = f.operator.clone();
        let a = f.create(&op, "Original");
        let b = f.create(&op, "Suspected duplicate");
        let aid = a["id"].as_str().unwrap().to_string();
        let bid = b["id"].as_str().unwrap().to_string();
        // Self-link refused; link to unknown incident refused.
        assert!(f
            .call(
                "itsm.incident.addLink",
                json!({"sessionId": op, "id": bid, "toIncidentId": bid, "linkType": "related-to"}),
            )
            .is_err());
        assert!(f
            .call(
                "itsm.incident.addLink",
                json!({"sessionId": op, "id": bid, "toIncidentId": "nope", "linkType": "related-to"}),
            )
            .is_err());
        // Related link works.
        let link = f
            .call(
                "itsm.incident.addLink",
                json!({"sessionId": op, "id": bid, "toIncidentId": aid, "linkType": "related-to"}),
            )
            .unwrap();
        assert_eq!(link["linkType"], "related-to");
        // Resolve B as a duplicate of A: sets duplicateOfId + link row.
        let bv = f.get(&op, &bid)["version"].as_i64().unwrap();
        let resolved = f
            .call(
                "itsm.incident.resolve",
                json!({"sessionId": op, "id": bid, "version": bv, "resolutionCode": "duplicate", "duplicateOfId": aid}),
            )
            .unwrap();
        assert_eq!(resolved["resolutionCode"], "duplicate");
        assert_eq!(resolved["duplicateOfId"], aid);
        // The duplicate-of link backing the resolution cannot be removed.
        let links = f.get(&op, &bid)["links"].clone();
        let dup_link = links
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["linkType"] == "duplicate-of")
            .unwrap()
            .clone();
        assert!(f
            .call(
                "itsm.incident.removeLink",
                json!({"sessionId": op, "id": bid, "linkId": dup_link["id"]}),
            )
            .is_err());
        // Parent must be a major incident; non-major parent refused.
        let bv = f.get(&op, &bid)["version"].as_i64().unwrap();
        assert!(f
            .call(
                "itsm.incident.update",
                json!({"sessionId": op, "id": bid, "version": bv, "parentIncidentId": aid}),
            )
            .is_err());
        // Make A major, then parenting works; a cycle is refused.
        let av = f.get(&op, &aid)["version"].as_i64().unwrap();
        let major = f
            .call(
                "itsm.incident.declareMajor",
                json!({"sessionId": op, "id": aid, "version": av, "managerId": "bob-operator", "reason": "P1 outage"}),
            )
            .unwrap();
        assert_eq!(major["majorIncident"], true);
        let bv = f.get(&op, &bid)["version"].as_i64().unwrap();
        let updated = f
            .call(
                "itsm.incident.update",
                json!({"sessionId": op, "id": bid, "version": bv, "parentIncidentId": aid}),
            )
            .unwrap();
        assert_eq!(updated["parentIncidentId"], aid);
        // A cannot become a child of B (cycle through B's parent A).
        let av = f.get(&op, &aid)["version"].as_i64().unwrap();
        assert!(f
            .call(
                "itsm.incident.update",
                json!({"sessionId": op, "id": aid, "version": av, "parentIncidentId": bid}),
            )
            .is_err());
    }

    #[test]
    fn escalate_and_major() {
        let f = Fixture::new();
        let op = f.operator.clone();
        // P3 incident (impact 3, urgency 2).
        let inc = f
            .call(
                "itsm.incident.create",
                json!({"sessionId": op, "title": "esc", "category": "other", "impact": 3, "urgency": 2}),
            )
            .unwrap();
        assert_eq!(inc["priority"], "P3");
        let id = inc["id"].as_str().unwrap().to_string();
        // Escalate one level: override P2, lifecycle state untouched.
        let inc = f
            .call(
                "itsm.incident.escalate",
                json!({"sessionId": op, "id": id, "version": 1, "reason": "Customer impact growing"}),
            )
            .unwrap();
        assert_eq!(inc["effectivePriority"], "P2");
        assert_eq!(inc["priorityOverride"], "P2");
        assert_eq!(inc["priorityOverrideBy"], "bob-operator");
        assert_eq!(inc["lifecycleState"], "new");
        // Escalating down or sideways is refused.
        let v = inc["version"].as_i64().unwrap();
        assert!(f
            .call(
                "itsm.incident.escalate",
                json!({"sessionId": op, "id": id, "version": v, "reason": "x", "toPriority": "P3"}),
            )
            .is_err());
        // Explicit jump to P1 works.
        let inc = f
            .call(
                "itsm.incident.escalate",
                json!({"sessionId": op, "id": id, "version": v, "reason": "Now enterprise-wide", "toPriority": "P1"}),
            )
            .unwrap();
        assert_eq!(inc["effectivePriority"], "P1");
        // Already P1: nothing to escalate to.
        let v = inc["version"].as_i64().unwrap();
        assert!(f
            .call(
                "itsm.incident.escalate",
                json!({"sessionId": op, "id": id, "version": v, "reason": "x"}),
            )
            .is_err());
        // Major declaration needs a manager; then clears.
        let v = inc["version"].as_i64().unwrap();
        assert!(f
            .call(
                "itsm.incident.declareMajor",
                json!({"sessionId": op, "id": id, "version": v, "reason": "x"}),
            )
            .is_err());
        let inc = f
            .call(
                "itsm.incident.declareMajor",
                json!({"sessionId": op, "id": id, "version": v, "managerId": "alice-admin", "reason": "Major outage"}),
            )
            .unwrap();
        assert_eq!(inc["majorIncident"], true);
        assert_eq!(inc["majorIncidentManagerId"], "alice-admin");
        let v = inc["version"].as_i64().unwrap();
        assert!(f
            .call(
                "itsm.incident.declareMajor",
                json!({"sessionId": op, "id": id, "version": v, "managerId": "alice-admin", "reason": "again"}),
            )
            .is_err());
        let inc = f
            .call(
                "itsm.incident.clearMajor",
                json!({"sessionId": op, "id": id, "version": v, "reason": "Contained"}),
            )
            .unwrap();
        assert_eq!(inc["majorIncident"], false);
        assert_eq!(inc["majorIncidentManagerId"], Value::Null);
    }

    #[test]
    fn comments_watchers_attachments() {
        let f = Fixture::new();
        let op = f.operator.clone();
        let inc = f.create(&op, "Timeline");
        let id = inc["id"].as_str().unwrap().to_string();
        // Comment (requester-visible) and work note (forced internal).
        let c = f
            .call(
                "itsm.incident.addComment",
                json!({"sessionId": op, "id": id, "body": "Customer updated", "visibility": "requester-visible"}),
            )
            .unwrap();
        assert_eq!(c["visibility"], "requester-visible");
        let w = f
            .call(
                "itsm.incident.addWorkNote",
                json!({"sessionId": op, "id": id, "body": "Internal only", "visibility": "requester-visible"}),
            )
            .unwrap();
        assert_eq!(w["kind"], "work-note");
        assert_eq!(
            w["visibility"], "internal",
            "work notes are always internal"
        );
        let acts = f
            .call(
                "itsm.incident.listActivities",
                json!({"sessionId": op, "id": id}),
            )
            .unwrap();
        let kinds: Vec<&str> = acts
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["kind"].as_str().unwrap())
            .collect();
        assert!(kinds.contains(&"comment"));
        assert!(kinds.contains(&"work-note"));
        // Watchers.
        let inc = f
            .call(
                "itsm.incident.addWatcher",
                json!({"sessionId": op, "id": id, "userId": "carol-readonly"}),
            )
            .unwrap();
        assert_eq!(inc["watchers"], json!(["carol-readonly"]));
        assert!(f
            .call(
                "itsm.incident.addWatcher",
                json!({"sessionId": op, "id": id, "userId": "ghost"}),
            )
            .is_err());
        let inc = f
            .call(
                "itsm.incident.removeWatcher",
                json!({"sessionId": op, "id": id, "userId": "carol-readonly"}),
            )
            .unwrap();
        assert_eq!(inc["watchers"], json!([]));
        // Attachments are metadata only: a reference, never contents.
        let att = f
            .call(
                "itsm.incident.addAttachment",
                json!({"sessionId": op, "id": id, "fileName": "capture.pcap", "sizeBytes": 1234, "contentHash": "a".repeat(64), "externalRef": "https://files.example.internal/capture.pcap"}),
            )
            .unwrap();
        assert_eq!(
            att["externalRef"],
            "https://files.example.internal/capture.pcap"
        );
        // http (non-TLS) references and path separators are refused.
        assert!(f
            .call(
                "itsm.incident.addAttachment",
                json!({"sessionId": op, "id": id, "fileName": "x.txt", "externalRef": "http://insecure/x.txt"}),
            )
            .is_err());
        assert!(f
            .call(
                "itsm.incident.addAttachment",
                json!({"sessionId": op, "id": id, "fileName": "../x.txt", "externalRef": "https://x/y"}),
            )
            .is_err());
        let atts = f
            .call(
                "itsm.incident.listAttachments",
                json!({"sessionId": op, "id": id}),
            )
            .unwrap();
        assert_eq!(atts.as_array().unwrap().len(), 1);
    }

    #[test]
    fn external_owned_mirror_is_read_only_for_everyone() {
        let f = Fixture::new();
        // Simulate a Step 7 import: an external-owned mirror row.
        f.engine
            .conn
            .execute(
                "INSERT INTO itsm_incidents(id, number, version, title, description, category, impact, urgency, priority, reporter_id, lifecycle_state, approval_state, execution_state, verification_state, sync_state_json, reopen_count, major_incident, tags_json, source, external_id, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES ('ext-1', 'INC-000099', 1, 'mirrored', '', 'other', 1, 1, 'P3', 'system', 'new', 'not-required', 'not-applicable', 'not-applicable', '{}', 0, 0, '[]', 'adapter', 'SN-123', 'servicenow', 'prod-eu', 'external', 'system', '2026-12-01T00:00:00Z', 'system', '2026-12-01T00:00:00Z')",
                [],
            )
            .unwrap();
        // Even Admin cannot edit it.
        let e = f
            .call(
                "itsm.incident.update",
                json!({"sessionId": f.admin, "id": "ext-1", "version": 1, "title": "edited"}),
            )
            .unwrap_err();
        assert_eq!(err_code(&e), "\"PERMISSION_DENIED\"");
        assert!(e.message.contains("servicenow"));
        assert!(e.message.contains("prod-eu"));
        // But it can still be read.
        let got = f.get(&f.readonly.clone(), "ext-1");
        assert_eq!(got["ownership"], "external");
    }

    #[test]
    fn soft_delete_rules() {
        let f = Fixture::new();
        let inc = f.create(&f.operator.clone(), "To delete");
        let id = inc["id"].as_str().unwrap().to_string();
        let del = f
            .call(
                "itsm.incident.delete",
                json!({"sessionId": f.admin, "id": id, "reason": "Created in error"}),
            )
            .unwrap();
        assert_eq!(del["deleted"], true);
        // Hidden from get and list by default; visible with includeDeleted.
        assert!(f
            .call("itsm.incident.get", json!({"sessionId": f.admin, "id": id}))
            .is_err());
        let got = f
            .call(
                "itsm.incident.get",
                json!({"sessionId": f.admin, "id": id, "includeDeleted": true}),
            )
            .unwrap();
        assert!(got["deletedAt"].is_string());
        let listed = f
            .call("itsm.incident.list", json!({"sessionId": f.admin}))
            .unwrap();
        assert_eq!(listed["total"], 0);
        let listed = f
            .call(
                "itsm.incident.list",
                json!({"sessionId": f.admin, "includeDeleted": true}),
            )
            .unwrap();
        assert_eq!(listed["total"], 1);
        // Deleting again is refused; the tombstone event exists.
        assert!(f
            .call(
                "itsm.incident.delete",
                json!({"sessionId": f.admin, "id": id, "reason": "again"}),
            )
            .is_err());
        assert_eq!(
            f.engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'itsm.incident.deleted'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
    }

    #[test]
    fn outbox_dispatch_and_status() {
        let f = Fixture::new();
        let inc = f.create(&f.operator.clone(), "Dispatch me");
        let id = inc["id"].as_str().unwrap().to_string();
        let status = f
            .call("itsm.outbox.status", json!({"sessionId": f.operator}))
            .unwrap();
        assert_eq!(status["pending"], 1);
        assert_eq!(status["deadLetter"], 0);
        assert!(status["oldestPending"]["eventType"] == "itsm.incident.created");
        // Envelope shape (event arch §4) via list.
        let events = f
            .call("itsm.outbox.list", json!({"sessionId": f.operator}))
            .unwrap();
        let ev = &events.as_array().unwrap()[0];
        assert_eq!(ev["event_type"], "itsm.incident.created");
        assert_eq!(ev["event_version"], 1);
        assert_eq!(ev["producer"], "molecule-engine");
        assert_eq!(ev["source"], "molecule");
        assert_eq!(ev["workspace"], "default");
        assert_eq!(ev["entity"]["type"], "incident");
        assert_eq!(ev["entity"]["id"], id);
        assert_eq!(ev["aggregate_sequence"], 1);
        assert!(ev["metadata"]["schema_id"] == "itsm.incident.created/v1");
        assert_eq!(ev["status"], "pending");
        // No secrets in any event payload.
        let all_payloads: String = events.to_string();
        assert!(!all_payloads.to_lowercase().contains("password"));
        assert!(!all_payloads.to_lowercase().contains("token"));
        // Dispatch marks delivered with attempts + dispatched_at.
        let res = f
            .call("itsm.outbox.dispatch", json!({"sessionId": f.operator}))
            .unwrap();
        assert_eq!(res["dispatchedCount"], 1);
        assert_eq!(res["remainingPending"], 0);
        assert_eq!(f.outbox_count("dispatched"), 1);
        let status = f
            .call("itsm.outbox.status", json!({"sessionId": f.operator}))
            .unwrap();
        assert_eq!(status["pending"], 0);
        assert_eq!(status["dispatched"], 1);
        // Second dispatch is a no-op.
        let res = f
            .call("itsm.outbox.dispatch", json!({"sessionId": f.operator}))
            .unwrap();
        assert_eq!(res["dispatchedCount"], 0);
    }

    #[test]
    fn list_filters() {
        let f = Fixture::new();
        let op = f.operator.clone();
        f.create(&op, "P1 one");
        let _ = f.call(
            "itsm.incident.create",
            json!({"sessionId": op, "title": "P5 one", "category": "service.application", "impact": 4, "urgency": 4}),
        )
        .unwrap();
        let p1 = f
            .call(
                "itsm.incident.list",
                json!({"sessionId": op, "priority": "P1"}),
            )
            .unwrap();
        assert_eq!(p1["total"], 0); // impact 2/urgency 2 is P2, not P1
        let p2 = f
            .call(
                "itsm.incident.list",
                json!({"sessionId": op, "priority": "P2"}),
            )
            .unwrap();
        assert_eq!(p2["total"], 1);
        let cat = f
            .call(
                "itsm.incident.list",
                json!({"sessionId": op, "category": "service.application"}),
            )
            .unwrap();
        assert_eq!(cat["total"], 1);
        let bad = f.call(
            "itsm.incident.list",
            json!({"sessionId": op, "lifecycleState": "bogus"}),
        );
        assert!(bad.is_err());
    }

    // ----- ITSM Step 3 (change management) unit tests -----

    fn change_fixture_window() -> (String, String) {
        let now = chrono::Utc::now();
        let fmt =
            |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        (
            fmt(now - chrono::Duration::hours(1)),
            fmt(now + chrono::Duration::hours(3)),
        )
    }

    fn create_test_change(f: &Fixture, token: &str, risk: &str) -> Value {
        let (start, end) = change_fixture_window();
        f.call(
            "itsm.change.create",
            json!({
                "sessionId": token,
                "title": "Test change",
                "description": "Test change body.",
                "changeType": "normal",
                "riskLevel": risk,
                "riskAssessment": "Low blast radius.",
                "impactAssessment": "Minimal.",
                "implementationPlan": "Step one.",
                "verificationPlan": "Check it.",
                "backoutPlan": "Undo it.",
                "configurationItemIds": ["ci-test-01"],
                "scheduledStart": start,
                "scheduledEnd": end,
                "windowTimezone": "UTC",
                "steps": [{"title": "Do it"}],
            }),
        )
        .expect("create change in test")
    }

    #[test]
    fn change_state_shape() {
        assert_eq!(ChangeState::from_str("draft"), Some(ChangeState::Draft));
        assert_eq!(
            ChangeState::from_str("pending-approval"),
            Some(ChangeState::PendingApproval)
        );
        assert_eq!(ChangeState::from_str("bogus"), None);
        assert!(ChangeState::Closed.is_terminal());
        assert!(ChangeState::Cancelled.is_terminal());
        assert!(ChangeState::Rejected.is_terminal());
        assert!(!ChangeState::Approved.is_terminal());
        assert!(!ChangeState::Executed.is_terminal());
        assert_eq!(risk_rank("low"), Some(1));
        assert_eq!(risk_rank("critical"), Some(4));
        assert_eq!(risk_rank("bogus"), None);
        assert!(is_high_risk(Some("high")));
        assert!(is_high_risk(Some("critical")));
        assert!(!is_high_risk(Some("medium")));
        assert!(!is_high_risk(None));
    }

    #[test]
    fn change_approval_expiry_returns_change_to_draft_not_rejected() {
        let f = Fixture::new();
        let op = f.operator.clone();
        let appr = f.approver.clone();
        let ch = create_test_change(&f, &op, "low");
        assert_eq!(ch["number"], "CHG-000001");
        let ch = f
            .call(
                "itsm.change.requestApproval",
                json!({"sessionId": op, "id": ch["id"], "version": ch["version"],
                    "policy": {"type": "single", "deciders": ["dan-approver"], "expiryMinutes": 1440}}),
            )
            .expect("request approval");
        assert_eq!(ch["lifecycleState"], "pending-approval");
        // Force the instance past its expiry (no wall-clock wait).
        f.engine
            .conn
            .execute(
                "UPDATE itsm_change_approvals SET expires_at = '2000-01-01T00:00:00Z' WHERE change_id = ?1",
                sqlparams![ch["id"].as_str().unwrap()],
            )
            .unwrap();
        // Any approval-gated operation triggers the lazy expiry.
        let err = f
            .call(
                "itsm.change.decideApproval",
                json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "decision": "approve", "reason": "Too late."}),
            )
            .unwrap_err();
        assert_eq!(err_code(&err), "\"VALIDATION_FAILED\"");
        assert!(err.to_string().contains("expired"));
        let ch = f
            .call("itsm.change.get", json!({"sessionId": op, "id": ch["id"]}))
            .expect("get change after expiry");
        assert_eq!(ch["lifecycleState"], "draft");
        assert_eq!(ch["approvalState"], "expired");
        assert_eq!(ch["approval"]["state"], "expired");
        // A fresh approval may be requested from draft.
        let ch = f
            .call(
                "itsm.change.requestApproval",
                json!({"sessionId": op, "id": ch["id"], "version": ch["version"],
                    "policy": {"type": "single", "deciders": ["dan-approver"], "expiryMinutes": 1440}}),
            )
            .expect("fresh approval after expiry");
        assert_eq!(ch["lifecycleState"], "pending-approval");
    }

    #[test]
    fn change_zero_eligible_executor_refused_for_high_risk() {
        let f = Fixture::new();
        let op = f.operator.clone();
        let admin = f.admin.clone();
        // Remove execute permission from the Operator role, so the
        // only remaining execute holder is Admin.
        f.engine
            .conn
            .execute(
                "DELETE FROM role_permissions WHERE role = 'Network Engineer-Operator' AND permission = 'itsm.change:execute'",
                [],
            )
            .unwrap();
        let ch = create_test_change(&f, &op, "high");
        let ch = f
            .call(
                "itsm.change.requestApproval",
                json!({"sessionId": op, "id": ch["id"], "version": ch["version"],
                    "policy": {"type": "single", "deciders": ["alice-admin"], "expiryMinutes": 1440}}),
            )
            .expect("request approval");
        let ch = f
            .call(
                "itsm.change.decideApproval",
                json!({"expectedVersion": 1, "sessionId": admin, "id": ch["id"], "decision": "approve", "reason": "Approved."}),
            )
            .expect("admin approves");
        assert_eq!(ch["lifecycleState"], "approved");
        let ch = f
            .call(
                "itsm.change.schedule",
                json!({"sessionId": op, "id": ch["id"], "version": ch["version"]}),
            )
            .expect("schedule");
        // Dry-run + backup as admin (still holds execute).
        f.call(
            "itsm.change.dryRun",
            json!({"sessionId": admin, "id": ch["id"], "passed": true}),
        )
        .expect("dry run");
        f.call(
            "itsm.change.recordBackup",
            json!({"sessionId": admin, "id": ch["id"], "backupRef": "backup://x/1"}),
        )
        .expect("backup");
        // Admin is the approver AND the only executor: the
        // zero-eligible-executor check fires (VALIDATION_FAILED),
        // not a silent reassignment.
        let err = f
            .call(
                "itsm.change.execute",
                json!({"sessionId": admin, "id": ch["id"]}),
            )
            .unwrap_err();
        assert_eq!(err_code(&err), "\"VALIDATION_FAILED\"");
        assert!(err.to_string().contains("No eligible executor distinct"));
    }

    #[test]
    fn change_reject_is_terminal_and_reopen_is_refused() {
        let f = Fixture::new();
        let op = f.operator.clone();
        let appr = f.approver.clone();
        let ch = create_test_change(&f, &op, "low");
        let ch = f
            .call(
                "itsm.change.requestApproval",
                json!({"sessionId": op, "id": ch["id"], "version": ch["version"],
                    "policy": {"type": "single", "deciders": ["dan-approver"], "expiryMinutes": 1440}}),
            )
            .expect("request approval");
        let ch = f
            .call(
                "itsm.change.decideApproval",
                json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "decision": "reject", "reason": "Too risky."}),
            )
            .expect("reject");
        assert_eq!(ch["lifecycleState"], "rejected");
        assert_eq!(ch["approvalState"], "rejected");
        let err = f
            .call(
                "itsm.change.update",
                json!({"sessionId": op, "id": ch["id"], "version": ch["version"], "description": "edit after reject"}),
            )
            .unwrap_err();
        assert_eq!(err_code(&err), "\"VALIDATION_FAILED\"");
    }
}
