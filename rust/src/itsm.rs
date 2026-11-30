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

/// Custom-field types (D-06, binding decision). Exactly these five in
/// Step 2; the wider type list in the custom-fields doc is deferred.
pub const CUSTOM_FIELD_TYPES: &[&str] = &["text", "number", "date", "enum", "boolean"];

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

fn p_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::validation(format!("Missing or empty parameter: {key}")))
}

fn p_opt_str<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(|v| v.as_str())
}

fn p_opt_i64(params: &Value, key: &str) -> Option<i64> {
    params.get(key).and_then(|v| v.as_i64())
}

fn p_bool(params: &Value, key: &str, default: bool) -> bool {
    params.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

/// A nullable-string parameter: absent = unchanged, null = clear,
/// string = set. Returns `Ok(None)` only when the key is absent.
fn p_nullable_str(params: &Value, key: &str) -> Result<Option<Option<String>>, ApiError> {
    match params.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.clone()))),
        Some(_) => Err(ApiError::validation(format!(
            "Parameter {key} must be a string or null"
        ))),
    }
}

fn valid_text(s: &str, field: &str, max_len: usize) -> Result<String, ApiError> {
    let t = s.trim();
    if t.is_empty() {
        return Err(ApiError::validation(format!("{field} must not be empty")));
    }
    if t.chars().count() > max_len {
        return Err(ApiError::validation(format!(
            "{field} must be at most {max_len} characters"
        )));
    }
    if t.chars().any(|c| c.is_control()) {
        return Err(ApiError::validation(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(t.to_string())
}

fn is_valid_date(s: &str) -> bool {
    if s.len() != 10 {
        return false;
    }
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

fn is_sha256_hex(s: &str) -> bool {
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
fn in_tx<T, F: FnOnce(&Engine) -> Result<T, ApiError>>(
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
/// inside the same transaction as the domain write.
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
    let actor_json = json!({
        "type": "user",
        "id": actor.username,
        "roles": actor.roles,
    });
    let now = now_str();
    conn.execute(
        "INSERT INTO itsm_outbox(event_id, event_type, event_version, occurred_at, producer, entity_type, entity_id, aggregate_id, actor_json, correlation_id, causation_id, aggregate_sequence, payload_json, status, attempts, created_at) VALUES (?1, ?2, 1, ?3, 'molecule-engine', 'incident', ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'pending', 0, ?3)",
        params![
            event_id,
            event_type,
            now,
            entity_id,
            aggregate_id,
            actor_json.to_string(),
            corr,
            causation_id,
            seq,
            payload.to_string(),
        ],
    )
    .map_err(ApiError::from)?;
    let _ = instance_id;
    Ok(event_id)
}

fn correlation_from(params: &Value) -> Option<String> {
    p_opt_str(params, "correlationId").map(|s| s.to_string())
}

/// Rebuild the full versioned envelope for an outbox row, for
/// `itsm.outbox.list` responses.
fn outbox_envelope(row: &OutboxRow, instance_id: &str) -> Value {
    let actor: Value = serde_json::from_str(&row.actor_json).unwrap_or(json!({}));
    let payload: Value = serde_json::from_str(&row.payload_json).unwrap_or(json!({}));
    json!({
        "event_id": row.event_id,
        "event_type": row.event_type,
        "event_version": row.event_version,
        "occurred_at": row.occurred_at,
        "producer": row.producer,
        "source": "molecule",
        "workspace": "default",
        "entity": {"type": row.entity_type, "id": row.entity_id, "aggregate_id": row.aggregate_id},
        "actor": actor,
        "correlation_id": row.correlation_id,
        "causation_id": row.causation_id,
        "aggregate_sequence": row.aggregate_sequence,
        "payload": payload,
        "metadata": {
            "schema_id": format!("{}/v{}", row.event_type, row.event_version),
            "instance_id": instance_id,
            "api_version": crate::engine::API_VERSION,
        },
        "status": row.status,
        "attempts": row.attempts,
        "dispatched_at": row.dispatched_at,
    })
}

struct OutboxRow {
    event_id: String,
    event_type: String,
    event_version: i64,
    occurred_at: String,
    producer: String,
    entity_type: String,
    entity_id: String,
    aggregate_id: String,
    actor_json: String,
    correlation_id: Option<String>,
    causation_id: Option<String>,
    aggregate_sequence: i64,
    payload_json: String,
    status: String,
    attempts: i64,
    dispatched_at: Option<String>,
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
fn load_incident(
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

fn user_exists(conn: &Connection, username: &str) -> Result<bool, ApiError> {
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
fn next_incident_number(conn: &Connection) -> Result<String, ApiError> {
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
    if let Some(ci) = p_opt_str(params, "configurationItemId") {
        if !ci.is_empty() {
            return Err(ApiError::validation(
                "configurationItemId cannot be set in Step 2: no CMDB exists yet, so any CI reference would dangle (CMDB is Step 4)",
            ));
        }
    }
    if let Some(sla) = p_opt_str(params, "slaPolicyId") {
        if !sla.is_empty() {
            return Err(ApiError::validation(
                "slaPolicyId cannot be set in Step 2: no SLA policies exist yet (SLA management is Step 4); leave it null for 'no SLA applies'",
            ));
        }
    }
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
                let normalized = validate_custom_value(&def, value)?;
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
            "INSERT INTO itsm_incidents(id, number, version, title, description, category, subcategory, service, configuration_item_id, impact, urgency, priority, reporter_id, reported_for_id, assignee_id, assignment_group, lifecycle_state, approval_state, execution_state, verification_state, sync_state_json, reopen_count, major_incident, tags_json, source, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 'new', 'not-required', 'not-applicable', 'not-applicable', '{}', 0, 0, ?15, ?16, 'molecule', ?17, 'molecule', ?11, ?18, ?11, ?18)",
            params![
                id,
                number,
                title,
                description,
                category,
                subcategory,
                service,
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
    if let Some(v) = p_opt_str(params, "configurationItemId") {
        if !v.is_empty() {
            return Err(ApiError::validation(
                "configurationItemId cannot be set in Step 2: no CMDB exists yet (Step 4)",
            ));
        }
    }
    if let Some(v) = p_opt_str(params, "slaPolicyId") {
        if !v.is_empty() {
            return Err(ApiError::validation(
                "slaPolicyId cannot be set in Step 2: no SLA policies exist yet (Step 4)",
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
            "UPDATE itsm_incidents SET title = ?1, description = ?2, category = ?3, subcategory = ?4, service = ?5, impact = ?6, urgency = ?7, priority = ?8, priority_override = ?9, priority_override_by = ?10, priority_override_reason = ?11, reported_for_id = ?12, assignee_id = ?13, assignment_group = ?14, parent_incident_id = ?15, tags_json = ?16, updated_by = ?17, updated_at = ?18 WHERE id = ?19",
            params![
                new_title,
                new_description,
                new_category,
                new_subcategory,
                new_service,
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
            return Err(ApiError::validation(
                "pendingReason awaiting-change requires a linked change record, and no change records exist in Step 2 (changes are Step 3)",
            ));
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
            return Err(ApiError::validation(
                "resolutionCode 'known-error' requires a linked problem record, and no problem records exist in Step 2 (problems are Step 4)",
            ));
        }
        if code == "fixed-by-change" {
            return Err(ApiError::validation(
                "resolutionCode 'fixed-by-change' requires a linked change record, and no change records exist in Step 2 (changes are Step 3)",
            ));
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
        let mut sla_paused = row.sla_paused;
        if to == IncidentState::InProgress && work_started_at.is_none() {
            work_started_at = Some(now.clone());
        }
        if to == IncidentState::Pending {
            // SLA clock pauses only for awaiting-requester by default
            // (domain model §5.1); stored as data, no evaluation here.
            sla_paused = pending_reason.as_deref() == Some("awaiting-requester");
        }
        if to == IncidentState::InProgress && from == IncidentState::Pending {
            sla_paused = false;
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
            "UPDATE itsm_incidents SET lifecycle_state = ?1, assignee_id = ?2, assignment_group = ?3, pending_reason = ?4, resolution_code = ?5, resolution_notes = ?6, duplicate_of_id = ?7, work_started_at = ?8, resolved_at = ?9, closed_at = ?10, cancelled_reason = ?11, reopen_count = ?12, sla_paused = ?13, updated_by = ?14, updated_at = ?15 WHERE id = ?16",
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
                if sla_paused { 1 } else { 0 },
                ctx.username,
                now,
                row_id,
            ],
        )
        .map_err(ApiError::from)?;
        bump_version(conn, row, &ctx.username)?;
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
        add_activity(
            conn,
            &row_id,
            "state-change",
            &ctx.username,
            &format!(
                "State changed: {} → {}{}",
                from.as_str(),
                to.as_str(),
                reason
                    .as_ref()
                    .map(|r| format!(" (reason: {r})"))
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

fn load_custom_field_def_by_key(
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

fn load_custom_field_def_by_id(conn: &Connection, id: &str) -> Result<CustomFieldDef, ApiError> {
    let sql = format!("SELECT {CUSTOM_FIELD_DEF_COLS} FROM itsm_custom_field_defs WHERE id = ?1");
    conn.query_row(&sql, params![id], CustomFieldDef::from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Custom-field definition not found: {id}")))
}

fn list_custom_field_defs_rows(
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

/// Validate + normalize a value against a definition. Returns the
/// stored (normalized) JSON value, or a validation error naming the
/// field and the rule.
fn validate_custom_value(def: &CustomFieldDef, value: &Value) -> Result<Value, ApiError> {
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
        other => Err(ApiError::validation(format!(
            "Unknown custom-field type in definition: {other}"
        ))),
    }
}

fn store_custom_field_value(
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
        &[PERM_CUSTOM_FIELDS_MANAGE, PERM_INCIDENT_READ],
    )?;
    let record_type = p_opt_str(params, "recordType").unwrap_or("incident");
    if record_type != "incident" {
        return Err(ApiError::validation(
            "Only recordType 'incident' exists in Step 2",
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
    if record_type != "incident" {
        return Err(ApiError::validation(
            "Only recordType 'incident' exists in Step 2 (changes/problems/requests/CMDB are later steps)",
        ));
    }
    let key = valid_custom_key(p_str(params, "key")?)?;
    let label = valid_text(p_str(params, "label")?, "label", 100)?;
    let field_type = p_str(params, "fieldType")?.to_string();
    if !CUSTOM_FIELD_TYPES.contains(&field_type.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown fieldType: {field_type} (text, number, date, enum, boolean — D-06)"
        )));
    }
    let required = p_bool(params, "required", false);
    let options = parse_options(params)?;
    if field_type == "enum" && options.is_empty() {
        return Err(ApiError::validation(
            "enum fields require a non-empty options list",
        ));
    }
    if field_type != "enum" && !options.is_empty() {
        return Err(ApiError::validation(
            "options are only allowed for enum fields",
        ));
    }
    let max_length = match p_opt_i64(params, "maxLength") {
        Some(m) => {
            if field_type != "text" {
                return Err(ApiError::validation(
                    "maxLength is only allowed for text fields",
                ));
            }
            if !(1..=4000).contains(&m) {
                return Err(ApiError::validation("maxLength must be 1-4000"));
            }
            Some(m)
        }
        None => None,
    };
    // Bounds are type-specific: numbers take numeric min/max, dates
    // take YYYY-MM-DD strings, other types take none.
    let (min_value, max_value) = match field_type.as_str() {
        "number" => (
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
                    "minValue/maxValue are only allowed for number and date fields",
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
    engine
        .conn
        .execute(
            "UPDATE itsm_custom_field_defs SET status = 'deprecated', version = version + 1, updated_at = ?1 WHERE id = ?2",
            params![now_str(), id],
        )
        .map_err(ApiError::from)?;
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
        match validate_custom_value(&def, &value) {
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
    let normalized = validate_custom_value(&def, &value)?;
    let old_value: Option<Value> = engine
        .conn
        .query_row(
            "SELECT value_json FROM itsm_custom_field_values WHERE record_type = 'incident' AND record_id = ?1 AND definition_id = ?2",
            params![row.id, def.id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .map(|s| serde_json::from_str(&s).unwrap_or(Value::Null));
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
            json!({"number": row_number, "changes": {format!("customFields.{key}"): {"old": old_value, "new": normalized}}, "updatedBy": ctx.username}),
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

// ---------------------------------------------------------------------------
// Outbox: status / list / local dispatcher
// ---------------------------------------------------------------------------

pub fn outbox_status(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.outbox.status", Some(PERM_INCIDENT_READ))?;
    let count = |status: &str| -> Result<i64, ApiError> {
        engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE status = ?1",
                params![status],
                |r| r.get(0),
            )
            .map_err(ApiError::from)
    };
    let total: i64 = engine
        .conn
        .query_row("SELECT COUNT(*) FROM itsm_outbox", [], |r| r.get(0))
        .map_err(ApiError::from)?;
    let oldest: Option<(String, String, String)> = engine
        .conn
        .query_row(
            "SELECT event_id, event_type, occurred_at FROM itsm_outbox WHERE status = 'pending' ORDER BY created_at ASC LIMIT 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    let oldest_age_seconds = oldest.as_ref().and_then(|(_, _, at)| {
        chrono::DateTime::parse_from_rfc3339(at).ok().map(|d| {
            (chrono::Utc::now() - d.with_timezone(&chrono::Utc))
                .num_seconds()
                .max(0)
        })
    });
    Ok(json!({
        "pending": count("pending")?,
        "dispatched": count("dispatched")?,
        "failed": count("failed")?,
        "deadLetter": count("dead_letter")?,
        "total": total,
        "oldestPending": oldest.as_ref().map(|(id, t, at)| json!({"eventId": id, "eventType": t, "occurredAt": at})),
        "oldestPendingAgeSeconds": oldest_age_seconds,
    }))
}

pub fn outbox_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.outbox.list", Some(PERM_INCIDENT_READ))?;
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
    let sql = match &status {
        Some(_) => format!(
            "SELECT event_id, event_type, event_version, occurred_at, producer, entity_type, entity_id, aggregate_id, actor_json, correlation_id, causation_id, aggregate_sequence, payload_json, status, attempts, dispatched_at FROM itsm_outbox WHERE status = ?1 ORDER BY created_at DESC LIMIT {limit}"
        ),
        None => format!(
            "SELECT event_id, event_type, event_version, occurred_at, producer, entity_type, entity_id, aggregate_id, actor_json, correlation_id, causation_id, aggregate_sequence, payload_json, status, attempts, dispatched_at FROM itsm_outbox ORDER BY created_at DESC LIMIT {limit}"
        ),
    };
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = match &status {
        Some(s) => stmt.query_map(params![s], outbox_row_from),
        None => stmt.query_map([], outbox_row_from),
    }
    .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        let row = r.map_err(ApiError::from)?;
        out.push(outbox_envelope(&row, &engine.instance_id));
    }
    Ok(Value::Array(out))
}

fn outbox_row_from(r: &rusqlite::Row) -> rusqlite::Result<OutboxRow> {
    Ok(OutboxRow {
        event_id: r.get(0)?,
        event_type: r.get(1)?,
        event_version: r.get(2)?,
        occurred_at: r.get(3)?,
        producer: r.get(4)?,
        entity_type: r.get(5)?,
        entity_id: r.get(6)?,
        aggregate_id: r.get(7)?,
        actor_json: r.get(8)?,
        correlation_id: r.get(9)?,
        causation_id: r.get(10)?,
        aggregate_sequence: r.get(11)?,
        payload_json: r.get(12)?,
        status: r.get(13)?,
        attempts: r.get(14)?,
        dispatched_at: r.get(15)?,
    })
}

/// Local dispatcher (event architecture doc §3/§5): delivers pending
/// outbox events to local consumers and marks them delivered
/// (`dispatched_at` + `attempts`). No Kafka (Step 5 scope); works
/// fully offline. Step 2 honesty note: no local consumers are
/// registered yet (workflow/search/sync land in later steps), so the
/// sweep marks events dispatched to an empty consumer set — the
/// delivery bookkeeping is real, and outbox rows are never deleted,
/// so a future consumer can replay from `itsm.outbox.list`.
pub fn outbox_dispatch(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.outbox.dispatch", Some(PERM_INCIDENT_WRITE))?;
    let limit = p_opt_i64(params, "limit").unwrap_or(100).clamp(1, 1000);
    let pending_ids: Vec<String> = {
        let sql = format!(
            "SELECT event_id FROM itsm_outbox WHERE status = 'pending' ORDER BY created_at ASC LIMIT {limit}"
        );
        let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(ApiError::from)?);
        }
        out
    };
    let now = now_str();
    for id in &pending_ids {
        engine
            .conn
            .execute(
                "UPDATE itsm_outbox SET status = 'dispatched', attempts = attempts + 1, dispatched_at = ?1 WHERE event_id = ?2 AND status = 'pending'",
                params![now, id],
            )
            .map_err(ApiError::from)?;
    }
    let remaining: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE status = 'pending'",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "itsm.outbox.dispatch",
        "itsm.outbox",
        "success",
        &format!("dispatched {} events", pending_ids.len()),
    );
    Ok(json!({
        "dispatched": pending_ids,
        "dispatchedCount": pending_ids.len(),
        "remainingPending": remaining,
        "consumers": [],
        "note": "No local consumers are registered in Step 2; events were marked dispatched by the local sweep. Outbox rows are retained for replay by future consumers.",
    }))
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
        // awaiting-change is refused (no changes in Step 2).
        let e = f
            .call(
                "itsm.incident.transition",
                json!({"sessionId": op, "id": id, "version": v(&inc), "toState": "pending", "pendingReason": "awaiting-change"}),
            )
            .unwrap_err();
        assert!(e.message.contains("no change records exist"));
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
        // known-error and fixed-by-change are refused (no problems/changes).
        let e = f
            .call(
                "itsm.incident.resolve",
                json!({"sessionId": op, "id": id, "version": v(&inc), "resolutionCode": "known-error", "resolutionNotes": "n"}),
            )
            .unwrap_err();
        assert!(e.message.contains("no problem records exist"));
        let e = f
            .call(
                "itsm.incident.resolve",
                json!({"sessionId": op, "id": id, "version": v(&inc), "resolutionCode": "fixed-by-change", "resolutionNotes": "n"}),
            )
            .unwrap_err();
        assert!(e.message.contains("no change records exist"));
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
}
