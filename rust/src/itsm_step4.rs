//! ITSM Step 4 — problems, service requests, CMDB, service catalog,
//! SLA evaluation, knowledge (Track A).
//!
//! Rust engine implementation of the native domain model
//! (`docs/itsm/MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §§2–6) and the
//! CMDB model (`MOLECULE_ITSM_CMDB_MODEL.md`), migration v4.
//!
//! Rules enforced here (all engine-side, never UI-only):
//!
//! * One module, one state machine per record type; approval,
//!   execution, and verification stay SEPARATE states (domain model
//!   common rule 2). A problem is never "fixed" by an unrecorded
//!   action: `fix-in-progress` requires a linked change, and
//!   `resolved` requires verification by someone other than the
//!   resolver.
//! * Every mutation runs inside one SQLite SAVEPOINT together with its
//!   outbox event insert and its audit row (same mechanism as Steps
//!   2–3): if any part fails, all of it rolls back.
//! * Outbox payloads carry ids, states, and codes only — never
//!   free-text bodies, never secrets (event catalogue).
//! * D-04 reconciliation (see the CMDB scope note, Step 4 section):
//!   the five D-04 classes (device, server, service, network,
//!   application) are the only creatable CI classes in Step 4, with
//!   the CMDB model's children under them. Endpoint, OperatingSystem,
//!   Location, Organisation, and Document/Policy branches are
//!   deferred — the class table can carry them later without a code
//!   change, but no CI of those classes may be created now. Location
//!   is a plain-text `site` attribute; `located-in` is deferred with
//!   the Location classes. Stored relationship types are the D-04
//!   four (depends-on, hosted-on, connected-to, member-of); `runs`
//!   is a derived inverse view of `hosted-on`, never stored;
//!   `managed-by`, `provides`, `uses`, and `redundant-with` are
//!   deferred (no Step 4 consumer distinguishes them from
//!   `depends-on`, and `managed-by`/`located-in` have no endpoint
//!   classes to anchor to yet).
//! * D-06: the custom-field types that ship in Step 4 are the ones
//!   the CMDB genuinely needs (ip-address, subnet, mac-address,
//!   hostname, ci-reference) plus user-reference, record-reference,
//!   duration, url, email, textarea, multi-choice, decimal, integer,
//!   datetime. Still deferred: computed (no formula language agreed),
//!   attachment (per-record metadata stores already exist),
//!   secret-reference (needs secret-store read integration).
//! * SLA time math: NO chrono-tz (not in the approved crate set, and
//!   no new crate may be added silently). A calendar carries a fixed
//!   UTC offset plus an explicit, admin-supplied list of DST
//!   transition instants (`dstTransitions`: `{at, offsetMinutesAfter}`).
//!   When transitions are supplied, business-hours arithmetic is
//!   DST-correct across them; when none are supplied the calendar is
//!   honestly fixed-offset and says so. A DST-boundary test proves
//!   the transition path with real 2026 US transition instants.
//! * No Kafka, no Elasticsearch, no Laya/ML, no external services, no
//!   live-device execution anywhere in this module.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::{
    crypto,
    engine::{now_str, Engine, SessionCtx},
    error::ApiError,
    itsm::{
        self, correlation_from, enqueue_event_for, in_tx, is_valid_date,
        load_custom_field_def_by_key, p_bool, p_nullable_str, p_opt_i64, p_opt_str, p_str,
        parse_instant, parse_str_array, store_custom_field_value, to_json_array, valid_text,
        validate_custom_value, CustomFieldDef, PERM_APPROVAL_DECIDE, PERM_APPROVAL_READ, PERM_CATALOG_READ,
        PERM_CATALOG_WRITE, PERM_CMDB_READ, PERM_CMDB_WRITE, PERM_KNOWLEDGE_READ,
        PERM_KNOWLEDGE_WRITE, PERM_PROBLEM_READ, PERM_PROBLEM_WRITE, PERM_RECORD_DELETE,
        PERM_REQUEST_READ, PERM_REQUEST_WRITE, PERM_SLA_MANAGE, PERM_SLA_READ,
    },
};

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// True when a table exists in this database.
pub(crate) fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![name],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .unwrap_or(false)
}

/// Count of non-deleted CIs matching an id or a CI- number. Returns 1
/// (skip the check) when the CMDB table does not exist yet (pre-v4
/// fixture), so reference validation degrades instead of failing.
pub(crate) fn ci_exists_count(conn: &Connection, id_or_number: &str) -> Result<i64, ApiError> {
    if !table_exists(conn, "itsm_cmdb_cis") {
        return Ok(1);
    }
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM itsm_cmdb_cis WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
            params![id_or_number],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(n)
}

/// Look up a user by username; returns the user's status when found.
pub(crate) fn user_lookup(conn: &Connection, username: &str) -> Result<Option<String>, ApiError> {
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM users WHERE username = ?1",
            params![username],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    Ok(status)
}

/// True when a record reference names a real, non-deleted record.
/// Unknown tables (pre-v4 fixtures) skip the check.
pub(crate) fn record_reference_exists(
    conn: &Connection,
    record_type: &str,
    record_id: &str,
) -> Result<bool, ApiError> {
    let table = match record_type {
        "incident" => "itsm_incidents",
        "change" => "itsm_changes",
        "problem" => "itsm_problems",
        "request" => "itsm_requests",
        "ci" => "itsm_cmdb_cis",
        "knowledge" => "itsm_knowledge_articles",
        _ => return Ok(false),
    };
    if !table_exists(conn, table) {
        return Ok(true);
    }
    let n: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM {table} WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL"
            ),
            params![record_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(n > 0)
}

/// Transitive closure of `seeds` over `depends-on` and `hosted-on`
/// relationships, traversed in BOTH directions (a change on A
/// conflicts with a change on B when B depends on A, A depends on B,
/// or they share a dependency). Bounded by `depth`; the returned set
/// includes the seeds. Used by Step 3 conflict detection and by
/// topology / blast-radius queries.
pub(crate) fn ci_dependency_closure(
    conn: &Connection,
    seeds: &[String],
    depth: usize,
) -> Result<HashSet<String>, ApiError> {
    let mut seen: HashSet<String> = seeds.iter().cloned().collect();
    let mut frontier: Vec<String> = seeds.to_vec();
    for _ in 0..depth {
        if frontier.is_empty() {
            break;
        }
        let mut next: Vec<String> = Vec::new();
        for ci in &frontier {
            let mut stmt = conn
                .prepare(
                    "SELECT CASE WHEN from_ci_id = ?1 THEN to_ci_id ELSE from_ci_id END FROM itsm_cmdb_rels WHERE (from_ci_id = ?1 OR to_ci_id = ?1) AND rel_type IN ('depends-on', 'hosted-on')",
                )
                .map_err(ApiError::from)?;
            let rows = stmt
                .query_map(params![ci], |r| r.get::<_, String>(0))
                .map_err(ApiError::from)?;
            for row in rows {
                let other = row.map_err(ApiError::from)?;
                if seen.insert(other.clone()) {
                    next.push(other);
                }
            }
        }
        frontier = next;
    }
    Ok(seen)
}

/// Next human-readable number from a per-type sequence (never reused).
fn next_number(conn: &Connection, setting: &str, prefix: &str) -> Result<String, ApiError> {
    let cur: Option<String> = Engine::get_setting(conn, setting).map_err(ApiError::from)?;
    let next = cur
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| ApiError::unknown(format!("{prefix} number sequence exhausted")))?;
    Engine::set_setting(conn, setting, &next.to_string()).map_err(ApiError::from)?;
    Ok(format!("{prefix}-{next:06}"))
}

/// Optimistic concurrency for a Step 4 table row.
fn check_version_generic(
    conn: &Connection,
    table: &str,
    id: &str,
    params: &Value,
    label: &str,
) -> Result<i64, ApiError> {
    let want = params
        .get("version")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| {
            ApiError::validation(
                "Parameter version is required (optimistic concurrency: pass the version you read)",
            )
        })?;
    let current: i64 = conn
        .query_row(
            &format!("SELECT version FROM {table} WHERE id = ?1"),
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("{label} not found: {id}")))?;
    if want != current {
        return Err(ApiError::new(
            crate::error::ErrorCode::Conflict,
            format!("Version conflict: {label} is at version {current}, caller passed {want}; re-read and retry"),
        ));
    }
    Ok(current)
}

/// Enqueue one outbox event for a Step 4 aggregate.
fn enqueue(
    conn: &Connection,
    entity_type: &str,
    event_type: &str,
    entity_id: &str,
    actor: &SessionCtx,
    params: &Value,
    payload: Value,
) -> Result<String, ApiError> {
    enqueue_event_for(
        conn,
        "",
        entity_type,
        event_type,
        entity_id,
        entity_id,
        actor,
        correlation_from(params).as_deref(),
        None,
        payload,
    )
}

/// Like `enqueue`, but with explicit correlation + causation instead of
/// reading them from IPC params. Used only by `evaluate_sla_internal`,
/// so SLA events emitted by an ECA `sla.evaluate` action carry
/// causation_id = the triggering event (Step 5 contract); direct
/// `itsm.sla.evaluate` calls pass `causation: None`.
#[allow(clippy::too_many_arguments)]
fn enqueue_caused(
    conn: &Connection,
    entity_type: &str,
    event_type: &str,
    entity_id: &str,
    actor: &SessionCtx,
    correlation: Option<&str>,
    causation: Option<&str>,
    payload: Value,
) -> Result<String, ApiError> {
    enqueue_event_for(
        conn,
        "",
        entity_type,
        event_type,
        entity_id,
        entity_id,
        actor,
        correlation,
        causation,
        payload,
    )
}

fn audit(engine: &Engine, actor: &str, action: &str, resource: &str, result: &str, detail: &str) {
    let _ = engine.audit(actor, action, resource, result, detail);
}

/// The caller must hold the record's write permission AND the record
/// must be Molecule-owned (S-01 mirrors are read-only for every role).
fn check_owned(ownership: &str, number: &str, kind: &str) -> Result<(), ApiError> {
    if ownership != "molecule" {
        return Err(ApiError::denied(format!(
            "{kind} {number} is owned by an external system and is a read-only mirror; Molecule edits are disabled until ownership is declared"
        )));
    }
    Ok(())
}

fn parse_str_array_json_value(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

/// Custom-field values attached to a Step 4 record.
fn cf_values_of(
    conn: &Connection,
    record_type: &str,
    record_id: &str,
) -> Result<Map<String, Value>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT d.key, v.value_json, v.definition_version FROM itsm_custom_field_values v JOIN itsm_custom_field_defs d ON d.id = v.definition_id WHERE v.record_type = ?1 AND v.record_id = ?2 ORDER BY d.key ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![record_type, record_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut map = Map::new();
    for row in rows {
        let (key, value_json, def_version) = row.map_err(ApiError::from)?;
        let value: Value = serde_json::from_str(&value_json).unwrap_or(Value::Null);
        map.insert(
            key,
            json!({"value": value, "definitionVersion": def_version}),
        );
    }
    Ok(map)
}

/// A synthetic custom-field definition built from a catalog item's
/// inline form field (or a CMDB class attribute), so both validate
/// through the same `validate_custom_value` as managed definitions.
fn synthetic_def(key: &str, field: &Value) -> Result<CustomFieldDef, ApiError> {
    let field_type = field
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::validation(format!("Form field '{key}' has no type")))?;
    // Catalog form fields additionally allow secret-reference: the
    // answer is a vault secret NAME only, never a secret value, and
    // is validated in validate_answers (not a custom-field type).
    if field_type != "secret-reference" && !itsm::CUSTOM_FIELD_TYPES.contains(&field_type) {
        return Err(ApiError::validation(format!(
            "Form field '{key}' has unknown type '{field_type}'"
        )));
    }
    let options: Vec<String> = field
        .get("options")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if (field_type == "enum" || field_type == "multi-choice") && options.is_empty() {
        return Err(ApiError::validation(format!(
            "Form field '{key}' of type {field_type} requires options"
        )));
    }
    Ok(CustomFieldDef {
        id: format!("synthetic:{key}"),
        record_type: "synthetic".to_string(),
        key: key.to_string(),
        label: field
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or(key)
            .to_string(),
        field_type: field_type.to_string(),
        required: field
            .get("required")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        options,
        min_value: field
            .get("minValue")
            .map(|v| v.to_string().trim_matches('"').to_string()),
        max_value: field
            .get("maxValue")
            .map(|v| v.to_string().trim_matches('"').to_string()),
        max_length: field.get("maxLength").and_then(|v| v.as_i64()),
        status: "active".to_string(),
        version: 1,
        created_by: "system".to_string(),
        created_at: now_str(),
        updated_at: now_str(),
    })
}

/// Validate an object of answers against inline field definitions
/// (catalog form fields / class attributes). Returns the normalized
/// answers object. Unknown keys are refused; required keys missing
/// are refused.
fn validate_answers(
    conn: &Connection,
    fields: &[Value],
    answers: &Value,
    label: &str,
) -> Result<Value, ApiError> {
    let obj = answers
        .as_object()
        .ok_or_else(|| ApiError::validation(format!("{label} must be an object")))?;
    let mut out = Map::new();
    for field in fields {
        let key = field
            .get("key")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::validation(format!("{label} field has no key")))?;
        let def = synthetic_def(key, field)?;
        match obj.get(key) {
            Some(v) => {
                let normalized = if def.field_type == "secret-reference" {
                    let name = v.as_str().ok_or_else(|| {
                        ApiError::validation(format!(
                            "{label} field '{key}' must be a secret-reference name string, never a secret value"
                        ))
                    })?;
                    if !crate::secret_scan::is_valid_secret_ref_name(name) {
                        return Err(ApiError::validation(format!(
                            "{label} field '{key}' must be a valid secret-reference name (letters, digits, underscore, dot, hyphen), never a secret value"
                        )));
                    }
                    // Picker validation is engine-enforced too: the
                    // name must identify an existing, active secret.
                    // A syntactically valid but invented/revoked name
                    // must never be stored as if it were usable.
                    let active: i64 = conn
                        .query_row(
                            "SELECT COUNT(*) FROM secrets WHERE name = ?1 AND status = 'active' AND current_version_id IS NOT NULL",
                            params![name],
                            |r| r.get(0),
                        )
                        .map_err(ApiError::from)?;
                    if active == 0 {
                        return Err(ApiError::validation(format!(
                            "{label} field '{key}' must select an existing active secret reference"
                        )));
                    }
                    json!(name)
                } else {
                    validate_custom_value(conn, &def, v)?
                };
                out.insert(key.to_string(), normalized);
            }
            None => {
                if def.required {
                    return Err(ApiError::validation(format!(
                        "{label} field '{key}' is required"
                    )));
                }
            }
        }
    }
    for key in obj.keys() {
        if !fields
            .iter()
            .any(|f| f.get("key").and_then(|v| v.as_str()) == Some(key.as_str()))
        {
            return Err(ApiError::validation(format!(
                "{label} has unknown field '{key}'"
            )));
        }
    }
    Ok(Value::Object(out))
}

fn valid_form_key(key: &str) -> Result<String, ApiError> {
    let k = key.trim().to_lowercase();
    if k.is_empty()
        || k.len() > 64
        || !k
            .chars()
            .next()
            .map(|c| c.is_ascii_lowercase())
            .unwrap_or(false)
        || !k
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(ApiError::validation(format!(
            "Field key '{key}' must start with a lowercase letter and contain only lowercase letters, digits, and underscore (max 64 chars)"
        )));
    }
    Ok(k)
}

/// Record ids (catalog items, CMDB classes, SLA policies/calendars):
/// the same shape as the seeded ids (`cat-vlan`,
/// `sla-incident-default`, `wireless-controller`) — lowercase
/// letters, digits, hyphens, and underscores, starting with a
/// letter. Form-field keys stay on the stricter `valid_form_key`
/// (no hyphens), because they are referenced as JSON keys.
fn valid_id(id: &str) -> Result<String, ApiError> {
    let k = id.trim().to_lowercase();
    if k.is_empty()
        || k.len() > 64
        || !k
            .chars()
            .next()
            .map(|c| c.is_ascii_lowercase())
            .unwrap_or(false)
        || !k
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err(ApiError::validation(format!(
            "Id '{id}' must start with a lowercase letter and contain only lowercase letters, digits, hyphens, and underscores (max 64 chars)"
        )));
    }
    Ok(k)
}

fn validate_form_fields(params: &Value, key: &str) -> Result<Vec<Value>, ApiError> {
    let Some(v) = params.get(key) else {
        return Ok(Vec::new());
    };
    let arr = v.as_array().ok_or_else(|| {
        ApiError::validation(format!("{key} must be an array of field definitions"))
    })?;
    if arr.len() > 100 {
        return Err(ApiError::validation(format!("{key}: at most 100 fields")));
    }
    let mut out = Vec::new();
    for (i, f) in arr.iter().enumerate() {
        let obj = f
            .as_object()
            .ok_or_else(|| ApiError::validation(format!("{key}[{i}] must be an object")))?;
        let raw_key = obj
            .get("key")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::validation(format!("{key}[{i}] has no key")))?;
        let k = valid_form_key(raw_key)?;
        if out
            .iter()
            .any(|o: &Value| o.get("key").and_then(|v| v.as_str()) == Some(k.as_str()))
        {
            return Err(ApiError::validation(format!(
                "{key}: duplicate field key '{k}'"
            )));
        }
        let mut field = Map::new();
        field.insert("key".to_string(), json!(k));
        field.insert(
            "label".to_string(),
            json!(valid_text(
                obj.get("label").and_then(|v| v.as_str()).unwrap_or(&k),
                "label",
                100
            )?),
        );
        let ftype = obj
            .get("type")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::validation(format!("{key}[{i}] has no type")))?;
        if ftype != "secret-reference" && !itsm::CUSTOM_FIELD_TYPES.contains(&ftype) {
            return Err(ApiError::validation(format!(
                "{key}[{i}] has unknown type '{ftype}'"
            )));
        }
        field.insert("type".to_string(), json!(ftype));
        field.insert(
            "required".to_string(),
            json!(obj
                .get("required")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)),
        );
        if let Some(opts) = obj.get("options") {
            let arr = opts.as_array().ok_or_else(|| {
                ApiError::validation(format!("{key}[{i}].options must be an array"))
            })?;
            if arr.is_empty() || arr.len() > 100 {
                return Err(ApiError::validation(format!(
                    "{key}[{i}].options must be 1-100 items"
                )));
            }
            let mut options = Vec::new();
            for o in arr {
                options.push(valid_text(
                    o.as_str()
                        .ok_or_else(|| ApiError::validation("options must be strings"))?,
                    "option",
                    100,
                )?);
            }
            field.insert("options".to_string(), json!(options));
        }
        for bound in ["minValue", "maxValue", "maxLength"] {
            if let Some(b) = obj.get(bound) {
                field.insert(bound.to_string(), b.clone());
            }
        }
        // Validate the definition itself through the shared validator.
        let def = synthetic_def(&k, &Value::Object(field.clone()))?;
        let _ = def;
        out.push(Value::Object(field));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Generic approval service (domain model §7, shared by requests and
// knowledge; the change approval service in itsm.rs is change-bound
// and is NOT reused — same semantics, separate tables per D-02).
// ---------------------------------------------------------------------------

const APPROVAL_TYPES: &[&str] = &["single", "sequential", "parallel", "quorum"];

/// Validate an approval policy object. Returns the normalized policy.
fn parse_approval_policy(params: &Value) -> Result<Value, ApiError> {
    let policy = params.get("policy").cloned().unwrap_or_else(
        || json!({"type": "single", "steps": [{"deciders": {"roles": ["Approver"]}}]}),
    );
    let obj = policy
        .as_object()
        .ok_or_else(|| ApiError::validation("policy must be an object"))?;
    let ptype = obj.get("type").and_then(|v| v.as_str()).unwrap_or("single");
    if !APPROVAL_TYPES.contains(&ptype) {
        return Err(ApiError::validation(format!(
            "Unknown approval policy type '{ptype}' (single, sequential, parallel, quorum)"
        )));
    }
    let steps = obj
        .get("steps")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::validation("policy.steps must be a non-empty array"))?;
    if steps.is_empty() || steps.len() > 20 {
        return Err(ApiError::validation("policy.steps must be 1-20 steps"));
    }
    for (i, step) in steps.iter().enumerate() {
        let deciders = step
            .get("deciders")
            .and_then(|v| v.as_object())
            .ok_or_else(|| {
                ApiError::validation(format!("policy.steps[{i}].deciders is required"))
            })?;
        let roles: Vec<String> = deciders
            .get("roles")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let users: Vec<String> = deciders
            .get("users")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if roles.is_empty() && users.is_empty() {
            return Err(ApiError::validation(format!(
                "policy.steps[{i}].deciders must name at least one role or user"
            )));
        }
    }
    if ptype == "quorum" {
        let threshold = obj
            .get("quorumThreshold")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| {
                ApiError::validation("quorum policies require quorumThreshold (k of n)")
            })?;
        if threshold < 1 || threshold as usize > steps.len() {
            return Err(ApiError::validation(
                "quorumThreshold must be 1..=number of steps",
            ));
        }
    }
    let mut out = policy.clone();
    if out.get("expiryMinutes").is_none() {
        out["expiryMinutes"] = json!(4320);
    }
    Ok(out)
}

/// Create a pending approval instance for a record. Refused when a
/// pending instance already exists for the same record (one instance
/// per gating point, domain model §7.3).
fn create_approval_instance(
    conn: &Connection,
    record_type: &str,
    record_id: &str,
    record_number: &str,
    policy: &Value,
    requested_by: &str,
) -> Result<String, ApiError> {
    let pending: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM itsm_approvals WHERE record_type = ?1 AND record_id = ?2 AND state = 'pending'",
            params![record_type, record_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if pending > 0 {
        return Err(ApiError::validation(format!(
            "An approval is already pending for this {record_type}; decide or revoke it first"
        )));
    }
    let id = crypto::new_uuid();
    let steps = policy
        .get("steps")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let expiry_minutes = policy
        .get("expiryMinutes")
        .and_then(|v| v.as_i64())
        .unwrap_or(4320);
    let expires_at = chrono::Utc::now() + chrono::Duration::minutes(expiry_minutes);
    conn.execute(
        "INSERT INTO itsm_approvals(id, record_type, record_id, record_number, policy_type, policy_json, state, current_step, deciders_json, delegations_json, expires_at, requested_by, requested_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', 0, ?7, '[]', ?8, ?9, ?10)",
        params![
            id,
            record_type,
            record_id,
            record_number,
            policy.get("type").and_then(|v| v.as_str()).unwrap_or("single"),
            policy.to_string(),
            serde_json::to_string(&steps).unwrap_or_else(|_| "[]".to_string()),
            expires_at.to_rfc3339(),
            requested_by,
            now_str(),
        ],
    )
    .map_err(ApiError::from)?;
    Ok(id)
}

struct ApprovalRow {
    id: String,
    record_type: String,
    record_id: String,
    record_number: Option<String>,
    policy_type: String,
    policy_json: String,
    state: String,
    current_step: i64,
    deciders_json: String,
    delegations_json: String,
    expires_at: Option<String>,
    requested_by: String,
    requested_at: String,
    decided_at: Option<String>,
    decided_by: Option<String>,
    revoked_by: Option<String>,
    revoked_reason: Option<String>,
    version: i64,
}

fn load_approval(conn: &Connection, approval_id: &str) -> Result<ApprovalRow, ApiError> {
    conn.query_row(
        "SELECT id, record_type, record_id, record_number, policy_type, policy_json, state, current_step, deciders_json, delegations_json, expires_at, requested_by, requested_at, decided_at, decided_by, revoked_by, revoked_reason, version FROM itsm_approvals WHERE id = ?1",
        params![approval_id],
        |r| {
            Ok(ApprovalRow {
                id: r.get(0)?,
                record_type: r.get(1)?,
                record_id: r.get(2)?,
                record_number: r.get(3)?,
                policy_type: r.get(4)?,
                policy_json: r.get(5)?,
                state: r.get(6)?,
                current_step: r.get(7)?,
                deciders_json: r.get(8)?,
                delegations_json: r.get(9)?,
                expires_at: r.get(10)?,
                requested_by: r.get(11)?,
                requested_at: r.get(12)?,
                decided_at: r.get(13)?,
                decided_by: r.get(14)?,
                revoked_by: r.get(15)?,
                revoked_reason: r.get(16)?,
                version: r.get(17)?,
            })
        },
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Approval not found: {approval_id}")))
}

fn approval_json(row: &ApprovalRow, conn: &Connection) -> Result<Value, ApiError> {
    let mut stmt = conn
        .prepare("SELECT id, step_index, decider, decision, reason, delegated_from, decided_at FROM itsm_approval_decisions WHERE approval_id = ?1 ORDER BY decided_at ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![row.id], |r| {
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
    let mut decisions = Vec::new();
    for r in rows {
        let (id, step, decider, decision, reason, delegated_from, decided_at) =
            r.map_err(ApiError::from)?;
        decisions.push(json!({
            "id": id, "stepIndex": step, "decider": decider, "decision": decision,
            "reason": reason, "delegatedFrom": delegated_from, "decidedAt": decided_at,
        }));
    }
    let policy: Value = serde_json::from_str(&row.policy_json).unwrap_or(json!({}));
    let deciders: Value = serde_json::from_str(&row.deciders_json).unwrap_or(json!([]));
    let delegations: Value = serde_json::from_str(&row.delegations_json).unwrap_or(json!([]));
    Ok(json!({
        "id": row.id, "recordType": row.record_type, "recordId": row.record_id,
        "recordNumber": row.record_number, "policyType": row.policy_type,
        "policy": policy, "state": row.state, "currentStep": row.current_step,
        "deciders": deciders, "delegations": delegations,
        "expiresAt": row.expires_at, "requestedBy": row.requested_by,
        "requestedAt": row.requested_at, "decidedAt": row.decided_at,
        "decidedBy": row.decided_by, "revokedBy": row.revoked_by,
        "revokedReason": row.revoked_reason, "decisions": decisions, "version": row.version,
    }))
}

/// Mark an approval expired when its deadline passed. Returns true
/// when it expired here. Unknown/missing/expired is never approval.
fn refresh_approval_expiry(conn: &Connection, row: &ApprovalRow) -> Result<bool, ApiError> {
    if row.state != "pending" {
        return Ok(false);
    }
    let Some(exp) = &row.expires_at else {
        return Ok(false);
    };
    let Ok(exp_dt) = parse_instant(exp) else {
        return Ok(false);
    };
    if chrono::Utc::now() <= exp_dt {
        return Ok(false);
    }
    let n = conn
        .execute(
            "UPDATE itsm_approvals SET state = 'expired', version = version + 1 WHERE id = ?1 AND version = ?2 AND state = 'pending'",
            params![row.id, row.version],
        )
        .map_err(ApiError::from)?;
    if n == 0 {
        return Ok(false);
    }
    // Reconcile the gated record so it never stays pending-approval
    // behind an expired instance (request returns to triaged).
    if row.record_type == "request" {
        set_record_approval_state(conn, "request", &row.record_id, "expired", Some("triaged"), None)?;
    }
    Ok(true)
}

/// The record's requester/author (for SoD: they can never approve
/// their own record). Returns None when the record type has no
/// requester concept.
fn record_requester(
    conn: &Connection,
    record_type: &str,
    record_id: &str,
) -> Result<Option<String>, ApiError> {
    let (table, col) = match record_type {
        "request" => ("itsm_requests", "requester_id"),
        "knowledge" => ("itsm_knowledge_revisions", "author_id"),
        // Problems have no requester column; the creator is the
        // SoD principal. Returning None here would silently skip
        // SoD for problem approvals (fail-open) — never do that.
        "problem" => ("itsm_problems", "created_by"),
        _ => return Ok(None),
    };
    let sql = if record_type == "knowledge" {
        "SELECT author_id FROM itsm_knowledge_revisions WHERE article_id = ?1 ORDER BY version DESC LIMIT 1".to_string()
    } else {
        format!("SELECT {col} FROM {table} WHERE id = ?1")
    };
    let v: Option<String> = conn
        .query_row(&sql, params![record_id], |r| r.get(0))
        .optional()
        .map_err(ApiError::from)?;
    Ok(v)
}

/// Set a record's approval state (+ lifecycle when given) after an
/// approval outcome. Tables: itsm_requests, itsm_knowledge_articles.
fn set_record_approval_state(
    conn: &Connection,
    record_type: &str,
    record_id: &str,
    approval_state: &str,
    lifecycle_state: Option<&str>,
    approval_instance_id: Option<&str>,
) -> Result<(), ApiError> {
    match record_type {
        "request" => {
            if let Some(lc) = lifecycle_state {
                conn.execute(
                    "UPDATE itsm_requests SET approval_state = ?1, lifecycle_state = ?2, approval_instance_id = ?3, version = version + 1, updated_at = ?4 WHERE id = ?5",
                    params![approval_state, lc, approval_instance_id, now_str(), record_id],
                )
                .map_err(ApiError::from)?;
            } else {
                conn.execute(
                    "UPDATE itsm_requests SET approval_state = ?1, approval_instance_id = ?2, version = version + 1, updated_at = ?3 WHERE id = ?4",
                    params![approval_state, approval_instance_id, now_str(), record_id],
                )
                .map_err(ApiError::from)?;
            }
        }
        "knowledge" => {
            // Knowledge articles carry no approval_state column; the
            // approval outcome lives on the instance, and publish
            // checks it. Only the timestamp moves here.
            let _ = lifecycle_state;
            let _ = approval_instance_id;
            let _ = approval_state;
            conn.execute(
                "UPDATE itsm_knowledge_articles SET updated_at = ?1 WHERE id = ?2",
                params![now_str(), record_id],
            )
            .map_err(ApiError::from)?;
        }
        _ => {}
    }
    Ok(())
}


/// Decider spec of one policy step: (roles, users).
fn step_decider_spec(step: &Value) -> (Vec<String>, Vec<String>) {
    let deciders = step.get("deciders").cloned().unwrap_or(json!({}));
    let list = |key: &str| -> Vec<String> {
        deciders
            .get(key)
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(|x| x.to_string())).collect())
            .unwrap_or_default()
    };
    (list("roles"), list("users"))
}

/// Is `username` (with `user_roles`) a direct decider of this step?
fn is_direct_decider(username: &str, user_roles: &[String], step: &Value) -> bool {
    let (roles, users) = step_decider_spec(step);
    users.iter().any(|u| u == username)
        || roles.iter().any(|r| user_roles.iter().any(|ur| ur == r))
}

/// Re-validate a delegation's decider slot at use time (eligibility
/// AND decide): the delegator must STILL be a direct decider of the
/// step they delegated — active account, still holding the decide
/// permission, still named/role-matched for that step, and never the
/// record requester. A delegation whose slot no longer validates
/// (role removed, account disabled, chain from a non-decider, legacy
/// unbound entry) confers no eligibility — fail closed.
fn delegation_slot_valid(
    engine: &Engine,
    delegator: &str,
    step: &Value,
    requester: &str,
) -> Result<bool, ApiError> {
    if delegator == requester {
        return Ok(false);
    }
    let Some(user) = engine.get_user(delegator).map_err(ApiError::from)? else {
        return Ok(false);
    };
    if user.status != "active" {
        return Ok(false);
    }
    let perms = engine.permissions_for_roles(&user.roles).map_err(ApiError::from)?;
    if !perms.iter().any(|p| p == PERM_APPROVAL_DECIDE) {
        return Ok(false);
    }
    Ok(is_direct_decider(delegator, &user.roles, step))
}

/// Has this decider slot already decided the step — personally, or
/// through a delegate recorded against the slot?
fn slot_decided(engine: &Engine, approval_id: &str, step_index: i64, slot: &str) -> Result<bool, ApiError> {
    let n: i64 = engine.conn.query_row(
        "SELECT COUNT(*) FROM itsm_approval_decisions WHERE approval_id = ?1 AND step_index = ?2 AND (decider = ?3 OR delegated_from = ?3)",
        params![approval_id, step_index, slot], |r| r.get(0),
    ).map_err(ApiError::from)?;
    Ok(n > 0)
}

/// Resolve the decider slots the caller could act on for one step,
/// in precedence order: valid step-bound delegations to the caller
/// (slot = delegator, re-validated now) first so a delegated
/// decision consumes the delegated slot, then the caller's own
/// direct slot. Each entry is (slot, delegated_from).
fn caller_slots_for_step(
    engine: &Engine,
    ctx: &SessionCtx,
    row: &ApprovalRow,
    step_index: usize,
    step: &Value,
    requester: &str,
) -> Result<Vec<(String, Option<String>)>, ApiError> {
    let delegations: Vec<Value> = serde_json::from_str(&row.delegations_json).unwrap_or_default();
    let mut slots: Vec<(String, Option<String>)> = Vec::new();
    for d in &delegations {
        if d["to"].as_str() != Some(ctx.username.as_str())
            || d["stepIndex"].as_i64() != Some(step_index as i64)
        {
            continue;
        }
        let Some(from) = d["from"].as_str() else { continue };
        if from == ctx.username || slots.iter().any(|(slot, _)| slot == from) {
            continue;
        }
        if delegation_slot_valid(engine, from, step, requester)? {
            slots.push((from.to_string(), Some(from.to_string())));
        }
    }
    if is_direct_decider(&ctx.username, &ctx.roles, step)
        && !slots.iter().any(|(slot, _)| slot == &ctx.username)
    {
        slots.push((ctx.username.clone(), None));
    }
    Ok(slots)
}

/// Rust-authoritative eligibility for the caller (Pending Approvals
/// P0): renderer must not recompute decider/SoD/already-decided.
/// Returns (eligible, block_reason, eligible_step_index).
fn approval_eligibility(engine: &Engine, ctx: &SessionCtx, row: &ApprovalRow) -> Result<(bool, Option<String>, Option<i64>), ApiError> {
    if !ctx.has(PERM_APPROVAL_DECIDE) {
        return Ok((false, Some(format!("Requires the {PERM_APPROVAL_DECIDE} permission.")), None));
    }
    if row.state != "pending" {
        return Ok((false, Some(format!("Approval is '{}', not pending.", row.state)), None));
    }
    let requester = record_requester(&engine.conn, &row.record_type, &row.record_id)?;
    let requester = match requester {
        None => return Ok((false, Some("Record requester is unknown; deciding is refused (fail-closed).".into()), None)),
        Some(r) if r == ctx.username => return Ok((false, Some("You requested this record — the requester cannot approve their own record.".into()), None)),
        Some(r) => r,
    };
    let policy: Value = serde_json::from_str(&row.policy_json).unwrap_or(json!({}));
    let steps: Vec<Value> = policy.get("steps").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let candidate_steps: Vec<usize> = match row.policy_type.as_str() {
        "sequential" | "single" => vec![row.current_step as usize],
        _ => (0..steps.len()).collect(),
    };
    let mut already = false;
    for step_index in candidate_steps {
        let Some(step) = steps.get(step_index) else { continue };
        // Delegation is bound to the step it was granted for and its
        // slot is re-validated against the delegator's CURRENT
        // decider status; an invalid/legacy delegation is no slot.
        // One decision per slot: the slot is spent whether the
        // delegator or any delegate decided it, and the caller
        // personally deciding any slot also spends their decision.
        // A spent delegated slot does not block the caller's own
        // undecided direct slot.
        if slot_decided(engine, &row.id, step_index as i64, &ctx.username)? {
            already = true;
            continue;
        }
        let slots = caller_slots_for_step(engine, ctx, row, step_index, step, &requester)?;
        if slots.is_empty() { continue; }
        let mut step_already = false;
        for (slot, _) in &slots {
            if slot_decided(engine, &row.id, step_index as i64, slot)? {
                step_already = true;
                continue;
            }
            return Ok((true, None, Some(step_index as i64)));
        }
        if step_already { already = true; }
    }
    if already {
        return Ok((false, Some("This decider slot has already recorded a decision on this approval.".into()), None));
    }
    Ok((false, Some("You are not an eligible decider for this approval.".into()), None))
}

fn approval_json_for(engine: &Engine, ctx: &SessionCtx, row: &ApprovalRow) -> Result<Value, ApiError> {
    let mut out = approval_json(row, &engine.conn)?;
    let (eligible, reason, step) = approval_eligibility(engine, ctx, row)?;
    out["eligible"] = json!(eligible);
    out["blockReason"] = json!(reason);
    out["eligibleStepIndex"] = json!(step);
    Ok(out)
}

fn check_expected_version(params: &Value, current: i64) -> Result<(), ApiError> {
    // P0: expectedVersion is MANDATORY for decide/delegate/revoke —
    // the caller must name the approval version they reviewed.
    let v = params
        .get("expectedVersion")
        .and_then(|v| v.as_i64())
        .filter(|v| *v > 0)
        .ok_or_else(|| ApiError::validation("expectedVersion must be a positive integer (required — the approval version you reviewed)"))?;
    if v != current {
        return Err(ApiError::conflict(format!("Approval changed since it was loaded (expected version {v}, current {current}); refresh and retry")));
    }
    Ok(())
}

/// Decide (or delegate) a generic approval instance. `on_approved`
/// / `on_rejected` are applied by the caller after the decision is
/// recorded, inside the same transaction.
fn decide_approval_inner(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    let approval_id = p_str(params, "approvalId")?.to_string();
    let row = load_approval(&engine.conn, &approval_id)?;
    if refresh_approval_expiry(&engine.conn, &row)? {
        return Err(ApiError::validation(
            "Approval has expired; request a fresh approval",
        ));
    }
    if row.state != "pending" {
        return Err(ApiError::validation(format!(
            "Approval is '{}', not pending",
            row.state
        )));
    }
    check_expected_version(params, row.version)?;
    // Delegation: records the delegation, no decision (Step 3 pattern).
    if let Some(delegate_to) = p_opt_str(params, "delegateTo") {
        if !ctx.has(PERM_APPROVAL_DECIDE) {
            return Err(ApiError::denied(format!(
                "Missing permission: {PERM_APPROVAL_DECIDE}"
            )));
        }
        let delegate = valid_text(delegate_to, "delegateTo", 200)?;
        let (eligible, reason, eligible_step) = approval_eligibility(engine, ctx, &row)?;
        if !eligible {
            return Err(ApiError::denied(reason.unwrap_or_else(|| "Only an eligible decider may delegate".into())));
        }
        if delegate == ctx.username {
            return Err(ApiError::validation("Cannot delegate to yourself"));
        }
        let delegate_user = engine.get_user(&delegate).map_err(ApiError::from)?.ok_or_else(|| ApiError::validation(format!("Delegate not found: {delegate}")))?;
        if delegate_user.status != "active" {
            return Err(ApiError::validation(format!("Delegate {delegate} is not active")));
        }
        let delegate_perms = engine.permissions_for_roles(&delegate_user.roles).map_err(ApiError::from)?;
        if !delegate_perms.iter().any(|p| p == PERM_APPROVAL_DECIDE) {
            return Err(ApiError::validation(format!("Delegate {delegate} does not hold {PERM_APPROVAL_DECIDE}")));
        }
        let requester = record_requester(&engine.conn, &row.record_type, &row.record_id)?;
        if requester.is_none() {
            return Err(ApiError::denied(
                "SoD: record requester is unknown, so delegation is refused (fail-closed)",
            ));
        }
        if requester.as_deref() == Some(delegate.as_str()) {
            return Err(ApiError::denied(
                "SoD: the requester cannot be delegated an approval decision on their own record",
            ));
        }
        // The delegation carries the decider SLOT, not merely the
        // caller: a delegate handing the slot onward preserves the
        // original slot so use-time re-validation still checks the
        // original delegator, never a chain of non-deciders.
        let step_index = eligible_step.unwrap_or(row.current_step);
        let policy: Value = serde_json::from_str(&row.policy_json).unwrap_or(json!({}));
        let step = policy
            .get("steps")
            .and_then(|v| v.as_array())
            .and_then(|steps| steps.get(step_index as usize))
            .cloned()
            .unwrap_or(json!({}));
        let mut slot = None;
        for (candidate, _) in caller_slots_for_step(
            engine, ctx, &row, step_index as usize, &step,
            requester.as_deref().unwrap_or_default(),
        )? {
            if !slot_decided(engine, &row.id, step_index, &candidate)? {
                slot = Some(candidate);
                break;
            }
        }
        let slot = slot
            .ok_or_else(|| ApiError::denied("Only an eligible decider may delegate"))?;
        if delegate == slot {
            return Err(ApiError::validation("Cannot delegate a slot back to its decider"));
        }
        let mut delegations: Vec<Value> =
            serde_json::from_str(&row.delegations_json).unwrap_or_default();
        delegations.push(json!({
            "from": slot, "to": delegate, "at": now_str(),
            "delegatedBy": ctx.username,
            "stepIndex": step_index,
        }));
        let row_id = row.id.clone();
        let approval_id_for_event = approval_id.clone();
        let delegate_for_event = delegate.clone();
        let delegator_username = ctx.username.clone();
        in_tx(engine, |engine| {
            engine
                .conn
                .execute(
                    "UPDATE itsm_approvals SET delegations_json = ?1, version = version + 1 WHERE id = ?2 AND version = ?3 AND state = 'pending'",
                    params![
                        serde_json::to_string(&delegations).unwrap_or_else(|_| "[]".to_string()),
                        row_id,
                        row.version
                    ],
                )
                .map_err(ApiError::from)?;
            // Kafka expansion (2026-12-02): delegation is a distinct
            // transition with its own event, in the same transaction
            // as the delegation row. No event was emitted here before.
            enqueue(
                &engine.conn,
                "approval",
                "itsm.approval.delegated",
                &approval_id_for_event,
                ctx,
                params,
                json!({"approvalId": approval_id_for_event, "from": delegator_username, "to": delegate_for_event}),
            )?;
            Ok(())
        })?;
        audit(
            engine,
            &ctx.username,
            "itsm.approval.delegate",
            &row.id,
            "success",
            &format!("delegated to {delegate}"),
        );
        let row = load_approval(&engine.conn, &approval_id)?;
        return approval_json(&row, &engine.conn);
    }
    // A decision requires the decide permission and step eligibility.
    if !ctx.has(PERM_APPROVAL_DECIDE) {
        return Err(ApiError::denied(format!(
            "Missing permission: {PERM_APPROVAL_DECIDE}"
        )));
    }
    let decision = p_str(params, "decision")?.to_string();
    if decision != "approve" && decision != "reject" {
        return Err(ApiError::validation(
            "decision must be 'approve' or 'reject'",
        ));
    }
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    // SoD: the requester can never approve their own record.
    let requester = record_requester(&engine.conn, &row.record_type, &row.record_id)?;
    if requester.is_none() {
        // Fail closed: without a known requester/creator/author we
        // cannot prove this is not self-approval.
        let _ = engine.audit(
            &ctx.username,
            "itsm.approval.decide.denied",
            &row.id,
            "denied",
            "SoD: record requester unknown",
        );
        return Err(ApiError::denied(
            "SoD: record requester is unknown, so deciding is refused (fail-closed)",
        ));
    }
    if requester.as_deref() == Some(ctx.username.as_str()) {
        let _ = engine.audit(
            &ctx.username,
            "itsm.approval.decide.denied",
            &row.id,
            "denied",
            "SoD: requester cannot approve their own record",
        );
        return Err(ApiError::denied(
            "SoD: the requester cannot approve their own record",
        ));
    }
    let policy: Value = serde_json::from_str(&row.policy_json).unwrap_or(json!({}));
    let steps: Vec<Value> = policy
        .get("steps")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let step_index: usize = match row.policy_type.as_str() {
        "sequential" | "single" => row.current_step as usize,
        _ => {
            // parallel / quorum: the caller names the step they decide.
            params
                .get("stepIndex")
                .and_then(|v| v.as_i64())
                .unwrap_or(0) as usize
        }
    };
    if step_index >= steps.len() {
        return Err(ApiError::validation(format!(
            "stepIndex {step_index} is out of range for this approval policy"
        )));
    }
    let step = &steps[step_index];
    // Same slot resolution as eligibility: a delegated decision
    // re-validates the delegator's slot NOW (still a direct decider
    // of this step, active, holding the decide permission, not the
    // requester) — a stale delegation decides nothing.
    let slots = caller_slots_for_step(
        engine, ctx, &row, step_index, step,
        requester.as_deref().unwrap_or_default(),
    )?;
    if slots.is_empty() {
        return Err(ApiError::denied(format!(
            "User {} is not an eligible decider for step {step_index} of this approval",
            ctx.username
        )));
    }
    // One decision per decider slot per step: delegator and delegate
    // share the slot, so either deciding spends it for both (and a
    // caller who already decided personally cannot decide again
    // through a delegation). Decisions are immutable.
    let mut chosen = None;
    if !slot_decided(engine, &row.id, step_index as i64, &ctx.username)? {
        for (slot, delegated_from) in slots {
            if !slot_decided(engine, &row.id, step_index as i64, &slot)? {
                chosen = Some((slot, delegated_from));
                break;
            }
        }
    }
    let Some((_slot, delegated_from)) = chosen else {
        return Err(ApiError::validation(
            "This decider slot has already decided this step (decisions are immutable)",
        ));
    };
    let record_type = row.record_type.clone();
    let record_id = row.record_id.clone();
    let approval_id2 = row.id.clone();
    let ctx_username = ctx.username.clone();
    let outcome = in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "INSERT INTO itsm_approval_decisions(id, approval_id, step_index, decider, decision, reason, delegated_from, decided_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![crypto::new_uuid(), approval_id2, step_index as i64, ctx_username, decision, reason, delegated_from, now_str()],
        )
        .map_err(ApiError::from)?;
        // Evaluate the policy outcome.
        let decisions: Vec<(i64, String)> = {
            let mut stmt = conn
                .prepare("SELECT step_index, decision FROM itsm_approval_decisions WHERE approval_id = ?1")
                .map_err(ApiError::from)?;
            let rows = stmt
                .query_map(params![approval_id2], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(ApiError::from)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(ApiError::from)?);
            }
            out
        };
        let any_reject = decisions.iter().any(|(_, d)| d == "reject");
        let state: Option<&str> = match row.policy_type.as_str() {
            "single" => Some(if decision == "approve" {
                "approved"
            } else {
                "rejected"
            }),
            "sequential" => {
                if decision == "reject" {
                    Some("rejected")
                } else if step_index + 1 >= steps.len() {
                    Some("approved")
                } else {
                    None
                }
            }
            "parallel" => {
                if any_reject {
                    Some("rejected")
                } else {
                    let approved_steps: HashSet<i64> = decisions
                        .iter()
                        .filter(|(_, d)| d == "approve")
                        .map(|(s, _)| *s)
                        .collect();
                    if (0..steps.len() as i64).all(|i| approved_steps.contains(&i)) {
                        Some("approved")
                    } else {
                        None
                    }
                }
            }
            "quorum" => {
                let threshold = policy
                    .get("quorumThreshold")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(1);
                let approvals = decisions.iter().filter(|(_, d)| d == "approve").count() as i64;
                if decision == "reject" && (steps.len() as i64 - approvals) < threshold {
                    // Approval is now mathematically impossible.
                    Some("rejected")
                } else if approvals >= threshold {
                    Some("approved")
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(final_state) = state {
            let n = conn.execute(
                "UPDATE itsm_approvals SET state = ?1, decided_at = ?2, decided_by = ?3, version = version + 1 WHERE id = ?4 AND version = ?5 AND state = 'pending'",
                params![final_state, now_str(), ctx_username, approval_id2, row.version],
            )
            .map_err(ApiError::from)?;
            if n == 0 { return Err(ApiError::conflict("Approval changed concurrently; refresh and retry")); }
            // Mirror onto the record.
            match (record_type.as_str(), final_state) {
                ("request", "approved") => {
                    set_record_approval_state(
                        conn,
                        "request",
                        &record_id,
                        "approved",
                        Some("approved"),
                        Some(&approval_id2),
                    )?;
                }
                ("request", "rejected") => {
                    set_record_approval_state(
                        conn,
                        "request",
                        &record_id,
                        "rejected",
                        Some("rejected"),
                        Some(&approval_id2),
                    )?;
                }
                ("knowledge", "approved") | ("knowledge", "rejected") => {
                    // Knowledge publish is a separate explicit step;
                    // the approval outcome is recorded on the instance
                    // only, and publish checks it.
                }
                _ => {}
            }
            // Outbox: approval outcome on the record aggregate.
            let event = match (record_type.as_str(), final_state) {
                ("request", "approved") => Some("itsm.request.approved"),
                ("request", "rejected") => Some("itsm.request.rejected"),
                _ => None,
            };
            if let Some(ev) = event {
                enqueue(
                    conn,
                    &record_type,
                    ev,
                    &record_id,
                    ctx,
                    params,
                    json!({"approvalId": approval_id2, "decidedBy": ctx_username, "recordId": record_id}),
                )?;
            }
            Ok(Some(final_state.to_string()))
        } else {
            if row.policy_type != "sequential" {
                let n = conn.execute("UPDATE itsm_approvals SET version = version + 1 WHERE id = ?1 AND version = ?2 AND state = 'pending'", params![approval_id2, row.version]).map_err(ApiError::from)?;
                if n == 0 { return Err(ApiError::conflict("Approval changed concurrently; refresh and retry")); }
            }
            if row.policy_type == "sequential" {
                let n = conn.execute(
                    "UPDATE itsm_approvals SET current_step = ?1, version = version + 1 WHERE id = ?2 AND version = ?3 AND state = 'pending'",
                    params![step_index as i64 + 1, approval_id2, row.version],
                )
                .map_err(ApiError::from)?;
                if n == 0 { return Err(ApiError::conflict("Approval changed concurrently; refresh and retry")); }
            }
            Ok(None)
        }
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.approval.decide",
        &approval_id,
        "success",
        &format!("{decision} step {step_index}"),
    );
    let row = load_approval(&engine.conn, &approval_id)?;
    let mut out = approval_json(&row, &engine.conn)?;
    out["outcome"] = json!(outcome);
    Ok(out)
}

pub fn list_approvals(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.approval.list", None)?;
    if !ctx.has(PERM_APPROVAL_READ) && !ctx.has(PERM_APPROVAL_DECIDE) {
        return Err(ApiError::denied(format!("Missing permission: {PERM_APPROVAL_READ}")));
    }
    let record_type = p_opt_str(params, "recordType");
    let state = p_opt_str(params, "state");
    let mut sql = "SELECT id FROM itsm_approvals WHERE 1=1".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(rt) = record_type {
        sql.push_str(" AND record_type = ?");
        args.push(rt.to_string());
    }
    if let Some(st) = state {
        sql.push_str(" AND state = ?");
        args.push(st.to_string());
    }
    sql.push_str(" ORDER BY requested_at DESC LIMIT 200");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            r.get::<_, String>(0)
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let id = row.map_err(ApiError::from)?;
        let ap = load_approval(&engine.conn, &id)?;
        // Expiry reconcile on read: expired never stays pending.
        let _ = refresh_approval_expiry(&engine.conn, &ap)?;
        let ap = load_approval(&engine.conn, &id)?;
        if let Some(st) = state {
            if ap.state != st { continue; }
        }
        out.push(approval_json_for(engine, &ctx, &ap)?);
    }
    Ok(Value::Array(out))
}

pub fn get_approval(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.approval.get", None)?;
    if !ctx.has(PERM_APPROVAL_READ) && !ctx.has(PERM_APPROVAL_DECIDE) {
        return Err(ApiError::denied(format!("Missing permission: {PERM_APPROVAL_READ}")));
    }
    let row = load_approval(&engine.conn, p_str(params, "id")?)?;
    let _ = refresh_approval_expiry(&engine.conn, &row)?;
    let row = load_approval(&engine.conn, &row.id)?;
    approval_json_for(engine, &ctx, &row)
}

pub fn decide_approval(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.approval.decide", None)?;
    decide_approval_inner(engine, &ctx, params)
}

pub fn revoke_approval(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.approval.revoke", Some(PERM_APPROVAL_DECIDE))?;
    let approval_id = p_str(params, "approvalId")?.to_string();
    let row = load_approval(&engine.conn, &approval_id)?;
    let _ = refresh_approval_expiry(&engine.conn, &row)?;
    let row = load_approval(&engine.conn, &approval_id)?;
    if row.state != "pending" {
        return Err(ApiError::validation(format!(
            "Only a pending approval can be revoked (this one is '{}')",
            row.state
        )));
    }
    check_expected_version(params, row.version)?;
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let ctx_username = ctx.username.clone();
    let record_type = row.record_type.clone();
    let record_id = row.record_id.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_approvals SET state = 'revoked', revoked_by = ?1, revoked_reason = ?2, version = version + 1 WHERE id = ?3 AND version = ?4 AND state = 'pending'",
                params![ctx_username, reason, approval_id, row.version],
            )
            .map_err(ApiError::from)?;
        if record_type == "request" {
            set_record_approval_state(
                &engine.conn,
                "request",
                &record_id,
                "not-required",
                Some("triaged"),
                None,
            )?;
        }
        enqueue(
            &engine.conn,
            "approval",
            "itsm.approval.revoked",
            &approval_id,
            &ctx,
            params,
            json!({"approvalId": approval_id, "recordId": record_id, "recordType": record_type, "revokedBy": ctx_username, "reason": reason}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.approval.revoke",
        &approval_id,
        "success",
        &reason,
    );
    let row = load_approval(&engine.conn, &approval_id)?;
    approval_json(&row, &engine.conn)
}

// ---------------------------------------------------------------------------
// Problems (domain model §2)
// ---------------------------------------------------------------------------

pub const PROBLEM_STATES: &[&str] = &[
    "new",
    "investigating",
    "root-cause-identified",
    "known-error",
    "fix-in-progress",
    "resolved",
    "closed",
    "cancelled",
];

pub const PROBLEM_CAUSE_CATEGORIES: &[&str] = &[
    "hardware",
    "software-bug",
    "configuration",
    "capacity",
    "process",
    "vendor",
    "environmental",
    "unknown",
];

pub const PROBLEM_RESOLUTION_CODES: &[&str] = &[
    "fixed",
    "workaround-applied",
    "known-error",
    "vendor-fix",
    "no-fault-found",
];

pub const PROBLEM_EVENT_CREATED: &str = "itsm.problem.created";
pub const PROBLEM_EVENT_UPDATED: &str = "itsm.problem.updated";
pub const PROBLEM_EVENT_ASSIGNED: &str = "itsm.problem.assigned";
pub const PROBLEM_EVENT_ROOT_CAUSE: &str = "itsm.problem.root_cause_identified";
pub const PROBLEM_EVENT_KNOWN_ERROR: &str = "itsm.problem.known_error_created";
pub const PROBLEM_EVENT_WORKAROUND: &str = "itsm.problem.workaround_added";
pub const PROBLEM_EVENT_RESOLVED: &str = "itsm.problem.resolved";
pub const PROBLEM_EVENT_CLOSED: &str = "itsm.problem.closed";
pub const PROBLEM_EVENT_REOPENED: &str = "itsm.problem.reopened";
pub const PROBLEM_EVENT_CANCELLED: &str = "itsm.problem.cancelled";

const PROBLEM_COLS: &str = "id, number, version, title, description, lifecycle_state, approval_state, execution_state, verification_state, owner_id, assignment_group, investigation_team_json, cause_category, root_cause, workaround, known_error, impact_assessment, trend_notes, fix_change_id, resolution_code, resolution_notes, resolved_at, closed_at, cancelled_reason, reopen_count, review_cadence_days, next_review_at, ci_ids_json, affected_services_json, source, external_id, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at, deleted_at, deleted_by";

#[derive(Debug, Clone)]
pub struct ProblemRow {
    pub id: String,
    pub number: String,
    pub version: i64,
    pub title: String,
    pub description: String,
    pub lifecycle_state: String,
    pub approval_state: String,
    pub execution_state: String,
    pub verification_state: String,
    pub owner_id: Option<String>,
    pub assignment_group: Option<String>,
    pub investigation_team_json: String,
    pub cause_category: Option<String>,
    pub root_cause: Option<String>,
    pub workaround: Option<String>,
    pub known_error: bool,
    pub impact_assessment: Option<String>,
    pub trend_notes: Option<String>,
    pub fix_change_id: Option<String>,
    pub resolution_code: Option<String>,
    pub resolution_notes: Option<String>,
    pub resolved_at: Option<String>,
    pub closed_at: Option<String>,
    pub cancelled_reason: Option<String>,
    pub reopen_count: i64,
    pub review_cadence_days: i64,
    pub next_review_at: Option<String>,
    pub ci_ids_json: String,
    pub affected_services_json: String,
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

impl ProblemRow {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            number: r.get(1)?,
            version: r.get(2)?,
            title: r.get(3)?,
            description: r.get(4)?,
            lifecycle_state: r.get(5)?,
            approval_state: r.get(6)?,
            execution_state: r.get(7)?,
            verification_state: r.get(8)?,
            owner_id: r.get(9)?,
            assignment_group: r.get(10)?,
            investigation_team_json: r.get(11)?,
            cause_category: r.get(12)?,
            root_cause: r.get(13)?,
            workaround: r.get(14)?,
            known_error: r.get::<_, i64>(15)? != 0,
            impact_assessment: r.get(16)?,
            trend_notes: r.get(17)?,
            fix_change_id: r.get(18)?,
            resolution_code: r.get(19)?,
            resolution_notes: r.get(20)?,
            resolved_at: r.get(21)?,
            closed_at: r.get(22)?,
            cancelled_reason: r.get(23)?,
            reopen_count: r.get(24)?,
            review_cadence_days: r.get(25)?,
            next_review_at: r.get(26)?,
            ci_ids_json: r.get(27)?,
            affected_services_json: r.get(28)?,
            source: r.get(29)?,
            external_id: r.get(30)?,
            origin_system: r.get(31)?,
            origin_instance: r.get(32)?,
            ownership: r.get(33)?,
            created_by: r.get(34)?,
            created_at: r.get(35)?,
            updated_by: r.get(36)?,
            updated_at: r.get(37)?,
            deleted_at: r.get(38)?,
            deleted_by: r.get(39)?,
        })
    }
}

pub(crate) fn load_problem(
    conn: &Connection,
    id_or_number: &str,
    include_deleted: bool,
) -> Result<ProblemRow, ApiError> {
    let sql = format!("SELECT {PROBLEM_COLS} FROM itsm_problems WHERE id = ?1 OR number = ?1");
    let row = conn
        .query_row(&sql, params![id_or_number], ProblemRow::from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Problem not found: {id_or_number}")))?;
    if row.deleted_at.is_some() && !include_deleted {
        return Err(ApiError::validation(format!(
            "Problem not found: {id_or_number}"
        )));
    }
    Ok(row)
}

fn problem_linked_incidents(conn: &Connection, problem_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT i.id, i.number, i.title, i.lifecycle_state FROM itsm_problem_incidents pi JOIN itsm_incidents i ON i.id = pi.incident_id WHERE pi.problem_id = ?1 ORDER BY pi.linked_at ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![problem_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, number, title, state) = row.map_err(ApiError::from)?;
        out.push(json!({"id": id, "number": number, "title": title, "lifecycleState": state}));
    }
    Ok(out)
}

fn problem_action_items(conn: &Connection, problem_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, title, owner_id, state, due_date, evidence, created_by, created_at, updated_at FROM itsm_problem_action_items WHERE problem_id = ?1 ORDER BY created_at ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![problem_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, title, owner, state, due, evidence, by, at, updated) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "title": title, "ownerId": owner, "state": state,
            "dueDate": due, "evidence": evidence, "createdBy": by,
            "createdAt": at, "updatedAt": updated,
        }));
    }
    Ok(out)
}

fn problem_evidence(conn: &Connection, problem_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, reference, note, created_by, created_at FROM itsm_problem_evidence WHERE problem_id = ?1 ORDER BY created_at ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![problem_id], |r| {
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
        let (id, kind, reference, note, by, at) = row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "kind": kind, "reference": reference, "note": note,
            "createdBy": by, "createdAt": at,
        }));
    }
    Ok(out)
}

fn problem_activities(conn: &Connection, problem_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, actor, body, visibility, created_at FROM itsm_problem_activities WHERE problem_id = ?1 ORDER BY created_at ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![problem_id], |r| {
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
        let (id, kind, actor, body, visibility, at) = row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "kind": kind, "actor": actor, "body": body,
            "visibility": visibility, "createdAt": at,
        }));
    }
    Ok(out)
}

fn add_problem_activity(
    conn: &Connection,
    problem_id: &str,
    kind: &str,
    actor: &str,
    body: &str,
) -> Result<(), ApiError> {
    conn.execute(
        "INSERT INTO itsm_problem_activities(id, problem_id, kind, actor, body, visibility, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 'internal', ?6)",
        params![crypto::new_uuid(), problem_id, kind, actor, body, now_str()],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

fn problem_json(engine: &Engine, row: &ProblemRow) -> Result<Value, ApiError> {
    let mut out = Map::new();
    let mut put = |k: &str, v: Value| {
        out.insert(k.to_string(), v);
    };
    put("id", json!(row.id));
    put("number", json!(row.number));
    put("version", json!(row.version));
    put("title", json!(row.title));
    put("description", json!(row.description));
    put("lifecycleState", json!(row.lifecycle_state));
    put("approvalState", json!(row.approval_state));
    put("executionState", json!(row.execution_state));
    put("verificationState", json!(row.verification_state));
    put("ownerId", json!(row.owner_id));
    put("assignmentGroup", json!(row.assignment_group));
    put(
        "investigationTeam",
        serde_json::from_str(&row.investigation_team_json).unwrap_or(json!([])),
    );
    put("causeCategory", json!(row.cause_category));
    put("rootCause", json!(row.root_cause));
    put("workaround", json!(row.workaround));
    put("knownError", json!(row.known_error));
    put("impactAssessment", json!(row.impact_assessment));
    put("trendNotes", json!(row.trend_notes));
    put("fixChangeId", json!(row.fix_change_id));
    put("resolutionCode", json!(row.resolution_code));
    put("resolutionNotes", json!(row.resolution_notes));
    put("resolvedAt", json!(row.resolved_at));
    put("closedAt", json!(row.closed_at));
    put("cancelledReason", json!(row.cancelled_reason));
    put("reopenCount", json!(row.reopen_count));
    put("reviewCadenceDays", json!(row.review_cadence_days));
    put("nextReviewAt", json!(row.next_review_at));
    put(
        "configurationItemIds",
        json!(parse_str_array_json_value(&row.ci_ids_json)),
    );
    put(
        "affectedServices",
        serde_json::from_str(&row.affected_services_json).unwrap_or(json!([])),
    );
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
    put(
        "linkedIncidents",
        json!(problem_linked_incidents(&engine.conn, &row.id)?),
    );
    put(
        "actionItems",
        json!(problem_action_items(&engine.conn, &row.id)?),
    );
    put("evidence", json!(problem_evidence(&engine.conn, &row.id)?));
    put(
        "customFields",
        Value::Object(cf_values_of(&engine.conn, "problem", &row.id)?),
    );
    Ok(Value::Object(out))
}

fn validate_problem_owner(engine: &Engine, owner: &str) -> Result<(), ApiError> {
    let status = user_lookup(&engine.conn, owner)?
        .ok_or_else(|| ApiError::validation(format!("Owner not found: {owner}")))?;
    if status != "active" {
        return Err(ApiError::validation(format!(
            "Owner {owner} is not active (status: {status})"
        )));
    }
    Ok(())
}

fn link_incidents_to_problem(
    conn: &Connection,
    problem_id: &str,
    incident_ids: &[String],
    actor: &str,
) -> Result<(), ApiError> {
    for inc_id in incident_ids {
        // The incident must exist and not be deleted.
        let exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_incidents WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
                params![inc_id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if exists == 0 {
            return Err(ApiError::validation(format!(
                "Incident not found: {inc_id}"
            )));
        }
        let inc_uuid: String = conn
            .query_row(
                "SELECT id FROM itsm_incidents WHERE id = ?1 OR number = ?1",
                params![inc_id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        conn.execute(
            "INSERT OR IGNORE INTO itsm_problem_incidents(id, problem_id, incident_id, linked_by, linked_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![crypto::new_uuid(), problem_id, inc_uuid, actor, now_str()],
        )
        .map_err(ApiError::from)?;
        conn.execute(
            "UPDATE itsm_incidents SET linked_problem_id = ?1 WHERE id = ?2",
            params![problem_id, inc_uuid],
        )
        .map_err(ApiError::from)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn insert_problem_row(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
    title: &str,
    description: &str,
    owner_id: Option<String>,
    assignment_group: Option<String>,
    investigation_team: Vec<String>,
    ci_ids: Vec<String>,
    affected_services: Vec<String>,
    trend_notes: Option<String>,
    impact_assessment: Option<String>,
    review_cadence_days: i64,
) -> Result<(String, String), ApiError> {
    let id = crypto::new_uuid();
    let number = next_number(&engine.conn, "itsm_seq_problem", "PRB")?;
    let next_review = (chrono::Utc::now() + chrono::Duration::days(review_cadence_days))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    engine
        .conn
        .execute(
            "INSERT INTO itsm_problems(id, number, version, title, description, lifecycle_state, approval_state, execution_state, verification_state, owner_id, assignment_group, investigation_team_json, impact_assessment, trend_notes, review_cadence_days, next_review_at, ci_ids_json, affected_services_json, source, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, 1, ?3, ?4, 'new', 'not-required', 'not-applicable', 'not-verified', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'api', 'molecule', '', 'molecule', ?14, ?15, ?14, ?15)",
            params![
                id,
                number,
                title,
                description,
                owner_id,
                assignment_group,
                serde_json::to_string(&investigation_team).unwrap_or_else(|_| "[]".to_string()),
                impact_assessment,
                trend_notes,
                review_cadence_days,
                next_review,
                to_json_array(&ci_ids),
                serde_json::to_string(&affected_services).unwrap_or_else(|_| "[]".to_string()),
                ctx.username,
                now_str(),
            ],
        )
        .map_err(ApiError::from)?;
    let _ = params;
    Ok((id, number))
}

pub fn create_problem(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.problem.create", Some(PERM_PROBLEM_WRITE))?;
    for key in [
        "approvalState",
        "executionState",
        "verificationState",
        "id",
        "number",
    ] {
        if params.get(key).is_some() {
            return Err(ApiError::validation(format!(
                "{key} is engine-managed and cannot be supplied by a caller"
            )));
        }
    }
    let title = valid_text(p_str(params, "title")?, "title", 500)?;
    let description = valid_text(
        p_opt_str(params, "description").unwrap_or(""),
        "description",
        16_384,
    )
    .unwrap_or_default();
    let owner_id = match p_opt_str(params, "ownerId") {
        Some(o) => {
            validate_problem_owner(engine, o)?;
            Some(o.to_string())
        }
        None => None,
    };
    let assignment_group = p_opt_str(params, "assignmentGroup").map(|s| s.to_string());
    let investigation_team = parse_str_array(params, "investigationTeam")?;
    let ci_ids = parse_str_array(params, "configurationItemIds")?;
    for ci in &ci_ids {
        if ci_exists_count(&engine.conn, ci)? == 0 {
            return Err(ApiError::validation(format!(
                "Configuration item not found: {ci}"
            )));
        }
    }
    let affected_services = parse_str_array(params, "affectedServices")?;
    let trend_notes = p_opt_str(params, "trendNotes").map(|s| s.to_string());
    let impact_assessment = p_opt_str(params, "impactAssessment").map(|s| s.to_string());
    let review_cadence_days = p_opt_i64(params, "reviewCadenceDays").unwrap_or(30);
    if !(1..=365).contains(&review_cadence_days) {
        return Err(ApiError::validation("reviewCadenceDays must be 1-365"));
    }
    let incident_ids = parse_str_array(params, "linkedIncidentIds")?;
    let ctx_username = ctx.username.clone();
    let (id, number) = in_tx(engine, |engine| {
        let (id, number) = insert_problem_row(
            engine,
            &ctx,
            params,
            &title,
            &description,
            owner_id,
            assignment_group,
            investigation_team,
            ci_ids,
            affected_services,
            trend_notes,
            impact_assessment,
            review_cadence_days,
        )?;
        link_incidents_to_problem(&engine.conn, &id, &incident_ids, &ctx_username)?;
        add_problem_activity(&engine.conn, &id, "created", &ctx_username, &title)?;
        enqueue(
            &engine.conn,
            "problem",
            PROBLEM_EVENT_CREATED,
            &id,
            &ctx,
            params,
            json!({"number": number, "lifecycleState": "new"}),
        )?;
        Ok((id, number))
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.create",
        &id,
        "success",
        &number,
    );
    let row = load_problem(&engine.conn, &id, false)?;
    problem_json(engine, &row)
}

pub fn create_problem_from_incidents(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.problem.createFromIncidents",
        Some(PERM_PROBLEM_WRITE),
    )?;
    let incident_ids = parse_str_array(params, "incidentIds")?;
    if incident_ids.is_empty() {
        return Err(ApiError::validation(
            "createFromIncidents requires at least one incidentId",
        ));
    }
    let title = valid_text(p_str(params, "title")?, "title", 500)?;
    let description = p_opt_str(params, "description").unwrap_or("").to_string();
    let owner_id = match p_opt_str(params, "ownerId") {
        Some(o) => {
            validate_problem_owner(engine, o)?;
            Some(o.to_string())
        }
        None => None,
    };
    let assignment_group = p_opt_str(params, "assignmentGroup").map(|s| s.to_string());
    let ctx_username = ctx.username.clone();
    let id = in_tx(engine, |engine| {
        let (id, _number) = insert_problem_row(
            engine,
            &ctx,
            params,
            &title,
            &description,
            owner_id,
            assignment_group,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
            None,
            30,
        )?;
        link_incidents_to_problem(&engine.conn, &id, &incident_ids, &ctx_username)?;
        add_problem_activity(
            &engine.conn,
            &id,
            "created-from-incidents",
            &ctx_username,
            &format!("Created from {} incident(s)", incident_ids.len()),
        )?;
        let row = load_problem(&engine.conn, &id, false)?;
        enqueue(
            &engine.conn,
            "problem",
            PROBLEM_EVENT_CREATED,
            &id,
            &ctx,
            params,
            json!({"number": row.number, "lifecycleState": "new", "linkedIncidentIds": incident_ids}),
        )?;
        Ok(id)
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.createFromIncidents",
        &id,
        "success",
        "",
    );
    let row = load_problem(&engine.conn, &id, false)?;
    problem_json(engine, &row)
}

pub fn get_problem(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.problem.get", Some(PERM_PROBLEM_READ))?;
    let id_or_number = p_str(params, "id")
        .or_else(|_| p_str(params, "number"))?
        .to_string();
    let row = load_problem(
        &engine.conn,
        &id_or_number,
        p_bool(params, "includeDeleted", false),
    )?;
    problem_json(engine, &row)
}

pub fn list_problems(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.problem.list", Some(PERM_PROBLEM_READ))?;
    let mut sql = format!("SELECT {PROBLEM_COLS} FROM itsm_problems WHERE deleted_at IS NULL");
    let mut args: Vec<String> = Vec::new();
    if let Some(st) = p_opt_str(params, "lifecycleState") {
        if !PROBLEM_STATES.contains(&st) {
            return Err(ApiError::validation(format!(
                "Unknown lifecycleState: {st}"
            )));
        }
        sql.push_str(" AND lifecycle_state = ?");
        args.push(st.to_string());
    }
    if let Some(owner) = p_opt_str(params, "ownerId") {
        sql.push_str(" AND owner_id = ?");
        args.push(owner.to_string());
    }
    if let Some(ke) = params.get("knownError").and_then(|v| v.as_bool()) {
        sql.push_str(" AND known_error = ?");
        args.push(if ke { "1".to_string() } else { "0".to_string() });
    }
    sql.push_str(" ORDER BY created_at DESC LIMIT 200");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(args.iter()),
            ProblemRow::from_row,
        )
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let r = row.map_err(ApiError::from)?;
        out.push(problem_json(engine, &r)?);
    }
    Ok(Value::Array(out))
}

fn load_problem_for_write(
    engine: &Engine,
    params: &Value,
    method: &str,
) -> Result<(SessionCtx, ProblemRow), ApiError> {
    let ctx = engine.require_session(params, method, Some(PERM_PROBLEM_WRITE))?;
    let row = load_problem(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_owned(&row.ownership, &row.number, "Problem")?;
    Ok((ctx, row))
}

pub fn update_problem(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.update")?;
    check_version_generic(&engine.conn, "itsm_problems", &row.id, params, "Problem")?;
    let title = match p_opt_str(params, "title") {
        Some(t) => Some(valid_text(t, "title", 500)?),
        None => None,
    };
    let description = match p_opt_str(params, "description") {
        Some(d) => Some(valid_text(d, "description", 16_384)?),
        None => None,
    };
    let assignment_group = p_nullable_str(params, "assignmentGroup")?;
    let impact_assessment = p_nullable_str(params, "impactAssessment")?;
    let trend_notes = p_nullable_str(params, "trendNotes")?;
    let review_cadence_days = p_opt_i64(params, "reviewCadenceDays");
    if let Some(d) = review_cadence_days {
        if !(1..=365).contains(&d) {
            return Err(ApiError::validation("reviewCadenceDays must be 1-365"));
        }
    }
    let ci_ids = match params.get("configurationItemIds") {
        Some(_) => Some(parse_str_array(params, "configurationItemIds")?),
        None => None,
    };
    if let Some(cis) = &ci_ids {
        for ci in cis {
            if ci_exists_count(&engine.conn, ci)? == 0 {
                return Err(ApiError::validation(format!(
                    "Configuration item not found: {ci}"
                )));
            }
        }
    }
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        if let Some(t) = &title {
            conn.execute(
                "UPDATE itsm_problems SET title = ?1 WHERE id = ?2",
                params![t, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(d) = &description {
            conn.execute(
                "UPDATE itsm_problems SET description = ?1 WHERE id = ?2",
                params![d, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &assignment_group {
            conn.execute(
                "UPDATE itsm_problems SET assignment_group = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &impact_assessment {
            conn.execute(
                "UPDATE itsm_problems SET impact_assessment = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &trend_notes {
            conn.execute(
                "UPDATE itsm_problems SET trend_notes = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(d) = review_cadence_days {
            conn.execute(
                "UPDATE itsm_problems SET review_cadence_days = ?1 WHERE id = ?2",
                params![d, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(cis) = &ci_ids {
            conn.execute(
                "UPDATE itsm_problems SET ci_ids_json = ?1 WHERE id = ?2",
                params![to_json_array(cis), row_id],
            )
            .map_err(ApiError::from)?;
        }
        conn.execute(
            "UPDATE itsm_problems SET version = version + 1, updated_by = ?1, updated_at = ?2 WHERE id = ?3",
            params![ctx_username, now_str(), row_id],
        )
        .map_err(ApiError::from)?;
        add_problem_activity(conn, &row_id, "updated", &ctx_username, "Problem updated")?;
        enqueue(
            conn,
            "problem",
            PROBLEM_EVENT_UPDATED,
            &row_id,
            &ctx,
            params,
            json!({"number": row_number, "lifecycleState": row.lifecycle_state}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.update",
        &row.id,
        "success",
        "",
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

/// Legal next states for a problem (domain model §2.2).
fn problem_allowed_next(state: &str) -> &'static [&'static str] {
    match state {
        "new" => &["investigating", "cancelled"],
        "investigating" => &["root-cause-identified", "cancelled"],
        "root-cause-identified" => &["known-error", "fix-in-progress", "cancelled"],
        "known-error" => &["fix-in-progress", "resolved", "cancelled"],
        "fix-in-progress" => &["resolved", "cancelled"],
        "resolved" => &["closed", "investigating", "cancelled"],
        "closed" => &["investigating"],
        "cancelled" => &[],
        _ => &[],
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_problem_transition(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
    row: &ProblemRow,
    to: &str,
    reason: Option<String>,
    resolution_code: Option<String>,
    resolution_notes: Option<String>,
    verified_by: Option<String>,
) -> Result<Value, ApiError> {
    let from = row.lifecycle_state.clone();
    if !problem_allowed_next(&from).contains(&to) {
        return Err(ApiError::validation(format!(
            "Problem {} is '{}'; illegal transition to '{}' (legal next: {})",
            row.number,
            from,
            to,
            problem_allowed_next(&from).join(", ")
        )));
    }
    if (to == "cancelled" || to == "closed" || (from == "resolved" && to == "investigating"))
        && reason.as_deref().unwrap_or("").trim().is_empty()
    {
        return Err(ApiError::validation(format!(
            "Transition to '{to}' requires a reason"
        )));
    }
    if to == "investigating" && from == "new" {
        if row.owner_id.is_none() {
            return Err(ApiError::validation(
                "Starting an investigation requires an owner (assign the problem first)",
            ));
        }
        let linked = problem_linked_incidents(&engine.conn, &row.id)?;
        let proactive = p_bool(params, "proactiveTrigger", false);
        if linked.is_empty() && !proactive {
            return Err(ApiError::validation(
                "Starting an investigation requires at least one linked incident, or proactiveTrigger: true with a documented trigger"
            ));
        }
    }
    if to == "root-cause-identified" {
        if row.root_cause.as_deref().unwrap_or("").trim().is_empty() {
            return Err(ApiError::validation(
                "Identifying a root cause requires a root-cause statement (itsm.problem.recordRootCause first)"
            ));
        }
        if row.cause_category.is_none() {
            return Err(ApiError::validation(
                "Identifying a root cause requires a cause category",
            ));
        }
    }
    if to == "known-error" && row.workaround.as_deref().unwrap_or("").trim().is_empty() {
        return Err(ApiError::validation(
            "A known error must carry a workaround (itsm.problem.markKnownError first)",
        ));
    }
    if to == "fix-in-progress" && row.fix_change_id.is_none() {
        return Err(ApiError::validation(
            "The fix is a change: link a fix change first (itsm.problem.update fixChangeId via addLink, or create the change from the problem)"
        ));
    }
    if to == "resolved" {
        let code = resolution_code
            .clone()
            .ok_or_else(|| ApiError::validation("Resolving requires a resolutionCode"))?;
        if !PROBLEM_RESOLUTION_CODES.contains(&code.as_str()) {
            return Err(ApiError::validation(format!(
                "Unknown resolutionCode: {code}"
            )));
        }
        if resolution_notes.as_deref().unwrap_or("").trim().is_empty() {
            return Err(ApiError::validation("Resolving requires resolution notes"));
        }
        let verifier = verified_by.clone().ok_or_else(|| {
            ApiError::validation(
                "Resolving requires verifiedBy (verifier must differ from the resolver)",
            )
        })?;
        if verifier == ctx.username {
            return Err(ApiError::validation(
                "SoD: the verifier must differ from the resolver (verification is a separate state)",
            ));
        }
        if user_lookup(&engine.conn, &verifier)?.is_none() {
            return Err(ApiError::validation(format!(
                "Verifier not found: {verifier}"
            )));
        }
    }
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let is_reopen =
        from == "resolved" && to == "investigating" || from == "closed" && to == "investigating";
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let mut sql = "UPDATE itsm_problems SET lifecycle_state = ?1, version = version + 1, updated_by = ?2, updated_at = ?3".to_string();
        let mut args: Vec<String> = vec![to.to_string(), ctx_username.clone(), now_str()];
        if to == "resolved" {
            sql.push_str(", resolution_code = ?4, resolution_notes = ?5, resolved_at = ?6, verification_state = 'verified'");
            args.push(resolution_code.clone().unwrap_or_default());
            args.push(resolution_notes.clone().unwrap_or_default());
            args.push(now_str());
        }
        if to == "closed" {
            sql.push_str(", closed_at = ?4");
            args.push(now_str());
        }
        if to == "cancelled" {
            sql.push_str(", cancelled_reason = ?4");
            args.push(reason.clone().unwrap_or_default());
        }
        if is_reopen {
            sql.push_str(", reopen_count = reopen_count + 1");
        }
        sql.push_str(" WHERE id = ?");
        args.push(row_id.clone());
        conn.execute(&sql, rusqlite::params_from_iter(args.iter()))
            .map_err(ApiError::from)?;
        add_problem_activity(
            conn,
            &row_id,
            "transition",
            &ctx_username,
            &format!("{from} -> {to}"),
        )?;
        let event = match to {
            "resolved" => PROBLEM_EVENT_RESOLVED,
            "closed" => PROBLEM_EVENT_CLOSED,
            "cancelled" => PROBLEM_EVENT_CANCELLED,
            _ => PROBLEM_EVENT_UPDATED,
        };
        let mut payload = json!({"number": row_number, "fromState": from, "toState": to});
        if is_reopen {
            payload["reason"] = json!(reason);
        }
        enqueue(conn, "problem", event, &row_id, ctx, params, payload)?;
        if is_reopen {
            enqueue(
                conn,
                "problem",
                PROBLEM_EVENT_REOPENED,
                &row_id,
                ctx,
                params,
                json!({"number": row_number, "reason": reason}),
            )?;
        }
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        &format!("itsm.problem.transition.{to}"),
        &row.id,
        "success",
        &from,
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn transition_problem(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.transition")?;
    check_version_generic(&engine.conn, "itsm_problems", &row.id, params, "Problem")?;
    let to = p_str(params, "toState")?.to_string();
    if !PROBLEM_STATES.contains(&to.as_str()) {
        return Err(ApiError::validation(format!("Unknown toState: {to}")));
    }
    let reason = p_opt_str(params, "reason").map(|s| s.to_string());
    apply_problem_transition(engine, &ctx, params, &row, &to, reason, None, None, None)
}

pub fn resolve_problem(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.resolve")?;
    check_version_generic(&engine.conn, "itsm_problems", &row.id, params, "Problem")?;
    let code = p_str(params, "resolutionCode")?.to_string();
    let notes = p_str(params, "resolutionNotes")?.to_string();
    let verified_by = p_str(params, "verifiedBy")?.to_string();
    apply_problem_transition(
        engine,
        &ctx,
        params,
        &row,
        "resolved",
        None,
        Some(code),
        Some(notes),
        Some(verified_by),
    )
}

pub fn close_problem(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.close")?;
    check_version_generic(&engine.conn, "itsm_problems", &row.id, params, "Problem")?;
    let reason = p_str(params, "reason")?.to_string();
    apply_problem_transition(
        engine,
        &ctx,
        params,
        &row,
        "closed",
        Some(reason),
        None,
        None,
        None,
    )
}

pub fn reopen_problem(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.reopen")?;
    check_version_generic(&engine.conn, "itsm_problems", &row.id, params, "Problem")?;
    let reason = p_str(params, "reason")?.to_string();
    apply_problem_transition(
        engine,
        &ctx,
        params,
        &row,
        "investigating",
        Some(reason),
        None,
        None,
        None,
    )
}

pub fn cancel_problem(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.cancel")?;
    check_version_generic(&engine.conn, "itsm_problems", &row.id, params, "Problem")?;
    let reason = p_str(params, "reason")?.to_string();
    apply_problem_transition(
        engine,
        &ctx,
        params,
        &row,
        "cancelled",
        Some(reason),
        None,
        None,
        None,
    )
}

pub fn assign_problem(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.assign")?;
    check_version_generic(&engine.conn, "itsm_problems", &row.id, params, "Problem")?;
    let owner = p_str(params, "ownerId")?.to_string();
    validate_problem_owner(engine, &owner)?;
    let group = p_opt_str(params, "assignmentGroup").map(|s| s.to_string());
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_problems SET owner_id = ?1, assignment_group = ?2, version = version + 1, updated_by = ?3, updated_at = ?4 WHERE id = ?5",
                params![owner, group, ctx_username, now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        add_problem_activity(&engine.conn, &row_id, "assigned", &ctx_username, &owner)?;
        enqueue(
            &engine.conn,
            "problem",
            PROBLEM_EVENT_ASSIGNED,
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "assigneeId": owner}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.assign",
        &row.id,
        "success",
        &owner,
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn record_root_cause(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.recordRootCause")?;
    check_version_generic(&engine.conn, "itsm_problems", &row.id, params, "Problem")?;
    if row.lifecycle_state != "investigating" {
        return Err(ApiError::validation(format!(
            "Root cause can only be recorded while investigating; problem {} is '{}'",
            row.number, row.lifecycle_state
        )));
    }
    let root_cause = valid_text(p_str(params, "rootCause")?, "rootCause", 16_384)?;
    let category = p_str(params, "causeCategory")?.to_string();
    if !PROBLEM_CAUSE_CATEGORIES.contains(&category.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown causeCategory: {category}"
        )));
    }
    if category == "unknown"
        && p_opt_str(params, "unknownExplanation")
            .unwrap_or("")
            .trim()
            .is_empty()
    {
        return Err(ApiError::validation(
            "causeCategory 'unknown' requires an unknownExplanation — it is never a shrug",
        ));
    }
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_problems SET root_cause = ?1, cause_category = ?2, lifecycle_state = 'root-cause-identified', version = version + 1, updated_by = ?3, updated_at = ?4 WHERE id = ?5",
                params![root_cause, category, ctx_username, now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        add_problem_activity(
            &engine.conn,
            &row_id,
            "root-cause",
            &ctx_username,
            &category,
        )?;
        enqueue(
            &engine.conn,
            "problem",
            PROBLEM_EVENT_ROOT_CAUSE,
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "causeCategory": category}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.recordRootCause",
        &row.id,
        "success",
        &category,
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn mark_known_error(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.markKnownError")?;
    check_version_generic(&engine.conn, "itsm_problems", &row.id, params, "Problem")?;
    if row.lifecycle_state != "root-cause-identified" {
        return Err(ApiError::validation(format!(
            "A known error is declared from 'root-cause-identified'; problem {} is '{}'",
            row.number, row.lifecycle_state
        )));
    }
    let workaround = valid_text(p_str(params, "workaround")?, "workaround", 16_384)?;
    let fix_change_id = match p_opt_str(params, "fixChangeId") {
        Some(c) => {
            // fixChangeId names a CHANGE, not a problem: resolve it
            // against the change table.
            let ch = engine
                .conn
                .query_row(
                    "SELECT id FROM itsm_changes WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
                    params![c],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(ApiError::from)?
                .ok_or_else(|| ApiError::validation(format!("Fix change not found: {c}")))?;
            Some(ch)
        }
        None => None,
    };
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_problems SET workaround = ?1, known_error = 1, fix_change_id = ?2, lifecycle_state = 'known-error', version = version + 1, updated_by = ?3, updated_at = ?4 WHERE id = ?5",
                params![workaround, fix_change_id, ctx_username, now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        add_problem_activity(
            &engine.conn,
            &row_id,
            "known-error",
            &ctx_username,
            "Known error declared",
        )?;
        enqueue(
            &engine.conn,
            "problem",
            PROBLEM_EVENT_KNOWN_ERROR,
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "knownErrorId": row_id}),
        )?;
        enqueue(
            &engine.conn,
            "problem",
            PROBLEM_EVENT_WORKAROUND,
            &row_id,
            &ctx,
            params,
            json!({"number": row.number}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.markKnownError",
        &row.id,
        "success",
        "",
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn add_workaround(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.addWorkaround")?;
    check_version_generic(&engine.conn, "itsm_problems", &row.id, params, "Problem")?;
    let workaround = valid_text(p_str(params, "workaround")?, "workaround", 16_384)?;
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_problems SET workaround = ?1, version = version + 1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![workaround, ctx_username, now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        add_problem_activity(
            &engine.conn,
            &row_id,
            "workaround",
            &ctx_username,
            "Workaround updated",
        )?;
        enqueue(
            &engine.conn,
            "problem",
            PROBLEM_EVENT_WORKAROUND,
            &row_id,
            &ctx,
            params,
            json!({"number": row.number}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.addWorkaround",
        &row.id,
        "success",
        "",
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn link_problem_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.linkIncident")?;
    let incident_id = p_str(params, "incidentId")?.to_string();
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        link_incidents_to_problem(
            &engine.conn,
            &row_id,
            std::slice::from_ref(&incident_id),
            &ctx_username,
        )?;
        engine
            .conn
            .execute(
                "UPDATE itsm_problems SET version = version + 1, updated_by = ?1, updated_at = ?2 WHERE id = ?3",
                params![ctx_username, now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        add_problem_activity(
            &engine.conn,
            &row_id,
            "linked",
            &ctx_username,
            "Incident linked",
        )?;
        enqueue(
            &engine.conn,
            "problem",
            "itsm.problem.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "linkedIncidentId": incident_id, "changedFields": ["links"]}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.linkIncident",
        &row.id,
        "success",
        "",
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn unlink_problem_incident(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.unlinkIncident")?;
    let incident_id = p_str(params, "incidentId")?.to_string();
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let inc_uuid: Option<String> = engine
            .conn
            .query_row(
                "SELECT id FROM itsm_incidents WHERE id = ?1 OR number = ?1",
                params![incident_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        let Some(uuid) = inc_uuid else {
            return Err(ApiError::validation(format!(
                "Incident not found: {incident_id}"
            )));
        };
        engine
            .conn
            .execute(
                "DELETE FROM itsm_problem_incidents WHERE problem_id = ?1 AND incident_id = ?2",
                params![row_id, uuid],
            )
            .map_err(ApiError::from)?;
        // The incident keeps its own history; the denormalised link is
        // cleared only when it points at this problem.
        engine
            .conn
            .execute(
                "UPDATE itsm_incidents SET linked_problem_id = NULL WHERE id = ?1 AND linked_problem_id = ?2",
                params![uuid, row_id],
            )
            .map_err(ApiError::from)?;
        add_problem_activity(
            &engine.conn,
            &row_id,
            "unlinked",
            &ctx_username,
            "Incident unlinked",
        )?;
        enqueue(
            &engine.conn,
            "problem",
            "itsm.problem.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "linkedIncidentId": uuid, "changedFields": ["links"]}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.unlinkIncident",
        &row.id,
        "success",
        "",
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn problem_recurrence(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx =
        engine.require_session(params, "itsm.problem.recurrence", Some(PERM_PROBLEM_READ))?;
    let row = load_problem(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let incidents = problem_linked_incidents(&engine.conn, &row.id)?;
    Ok(json!({
        "problemId": row.id,
        "number": row.number,
        "incidentCount": incidents.len(),
        "incidents": incidents,
    }))
}

pub fn add_problem_action_item(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.addActionItem")?;
    let title = valid_text(p_str(params, "title")?, "title", 500)?;
    let owner_id = match p_opt_str(params, "ownerId") {
        Some(o) => {
            validate_problem_owner(engine, o)?;
            Some(o.to_string())
        }
        None => None,
    };
    let due_date = match p_opt_str(params, "dueDate") {
        Some(d) => {
            if !is_valid_date(d) {
                return Err(ApiError::validation("dueDate must be YYYY-MM-DD"));
            }
            Some(d.to_string())
        }
        None => None,
    };
    let id = crypto::new_uuid();
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO itsm_problem_action_items(id, problem_id, title, owner_id, state, due_date, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?6, ?7, ?7)",
                params![id, row_id, title, owner_id, due_date, ctx_username, now_str()],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "problem",
            "itsm.problem.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "actionItemId": id, "actionItemState": "pending", "changedFields": ["actionItems"]}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.addActionItem",
        &row.id,
        "success",
        &id,
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn update_problem_action_item(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.updateActionItem")?;
    let item_id = p_str(params, "actionItemId")?.to_string();
    let state = p_str(params, "state")?.to_string();
    if !["pending", "in-progress", "done", "blocked", "cancelled"].contains(&state.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown action-item state: {state}"
        )));
    }
    let evidence = p_opt_str(params, "evidence").map(|s| s.to_string());
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let changed = engine
            .conn
            .execute(
                "UPDATE itsm_problem_action_items SET state = ?1, evidence = COALESCE(?2, evidence), updated_at = ?3 WHERE id = ?4 AND problem_id = ?5",
                params![state, evidence, now_str(), item_id, row_id],
            )
            .map_err(ApiError::from)?;
        if changed == 0 {
            return Err(ApiError::validation(format!(
                "Action item not found on this problem: {item_id}"
            )));
        }
        let _ = ctx_username;
        enqueue(
            &engine.conn,
            "problem",
            "itsm.problem.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "actionItemId": item_id, "actionItemState": state}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.updateActionItem",
        &row.id,
        "success",
        &item_id,
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn add_problem_evidence(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.addEvidence")?;
    let kind = p_str(params, "kind")?.to_string();
    if !["log", "config", "ticket", "capture", "other"].contains(&kind.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown evidence kind: {kind}"
        )));
    }
    // References only: a pointer to where the evidence lives, never
    // file contents, never a secret.
    let reference = valid_text(p_str(params, "reference")?, "reference", 2000)?;
    let note =
        valid_text(p_opt_str(params, "note").unwrap_or(""), "note", 2000).unwrap_or_default();
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO itsm_problem_evidence(id, problem_id, kind, reference, note, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![crypto::new_uuid(), row_id, kind, reference, note, ctx_username, now_str()],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "problem",
            "itsm.problem.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "evidenceKind": kind, "evidenceRef": reference}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.addEvidence",
        &row.id,
        "success",
        &kind,
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn link_problem_change(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.linkChange")?;
    let change_ref = p_str(params, "changeId")?.to_string();
    let change_id: String = engine
        .conn
        .query_row(
            "SELECT id FROM itsm_changes WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
            params![change_ref],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Change not found: {change_ref}")))?;
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_problems SET fix_change_id = ?1, version = version + 1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![change_id, ctx_username, now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        add_problem_activity(
            &engine.conn,
            &row_id,
            "linked-change",
            &ctx_username,
            &change_id,
        )?;
        enqueue(
            &engine.conn,
            "problem",
            "itsm.problem.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "linkedChangeId": change_id}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.linkChange",
        &row.id,
        "success",
        &change_id,
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn add_problem_comment(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.addComment")?;
    let body = valid_text(p_str(params, "body")?, "body", 16_384)?;
    let visibility = p_opt_str(params, "visibility").unwrap_or("internal");
    if visibility != "internal" && visibility != "requester-visible" {
        return Err(ApiError::validation(
            "visibility must be 'internal' or 'requester-visible'",
        ));
    }
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    let comment_id = crypto::new_uuid();
    in_tx(engine, |engine| {
        engine.conn.execute(
            "INSERT INTO itsm_problem_activities(id, problem_id, kind, actor, body, visibility, created_at) VALUES (?1, ?2, 'comment', ?3, ?4, ?5, ?6)",
            params![comment_id, row_id, ctx_username, body, visibility, now_str()],
        )
        .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "problem",
            "itsm.problem.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "commentId": comment_id, "authorId": ctx_username, "visibility": visibility}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.addComment",
        &row.id,
        "success",
        "",
    );
    let row = load_problem(&engine.conn, &row.id, false)?;
    problem_json(engine, &row)
}

pub fn list_problem_activities(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "itsm.problem.listActivities",
        Some(PERM_PROBLEM_READ),
    )?;
    let row = load_problem(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    Ok(Value::Array(problem_activities(&engine.conn, &row.id)?))
}

pub fn delete_problem(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.problem.delete", Some(PERM_RECORD_DELETE))?;
    let row = load_problem(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_problems SET deleted_at = ?1, deleted_by = ?2 WHERE id = ?3",
                params![now_str(), ctx_username, row_id],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "problem",
            "itsm.problem.deleted",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "reason": reason}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.delete",
        &row.id,
        "success",
        &reason,
    );
    Ok(json!({"id": row.id, "number": row.number, "deleted": true}))
}

/// Create a knowledge-article draft from a problem (domain model §8
/// flow 4): pre-filled from the root cause + workaround; a human
/// reviews and publishes it — nothing auto-publishes. The link is
/// recorded on the article; the article itself is the knowledge
/// module's record.
pub fn create_knowledge_draft_from_problem(
    engine: &Engine,
    params: &Value,
) -> Result<Value, ApiError> {
    let (ctx, row) = load_problem_for_write(engine, params, "itsm.problem.createKnowledgeDraft")?;
    if !ctx.has(PERM_KNOWLEDGE_WRITE) {
        return Err(ApiError::denied(format!(
            "Missing permission: {PERM_KNOWLEDGE_WRITE}"
        )));
    }
    let title = format!("Known error: {}", row.title);
    let summary = row
        .root_cause
        .clone()
        .unwrap_or_else(|| "Root cause under investigation.".to_string());
    let body = format!(
        "## Root cause\n\n{}\n\n## Workaround\n\n{}\n",
        row.root_cause.clone().unwrap_or_default(),
        row.workaround
            .clone()
            .unwrap_or_else(|| "No workaround recorded yet.".to_string())
    );
    let kb_params = json!({
        "sessionId": params.get("sessionId"),
        "title": title,
        "summary": summary,
        "body": body,
        "category": "known-error",
        "tags": ["problem", row.number.clone()],
        "visibility": "internal",
        "sourceProblemId": row.id,
    });
    let article = create_knowledge(engine, &kb_params)?;
    // Link the article back to the problem (knowledge link).
    let article_id = article
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let version = article
        .get("currentVersion")
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT OR IGNORE INTO itsm_knowledge_links(id, article_id, article_version, target_type, target_id, created_by, created_at) VALUES (?1, ?2, ?3, 'problem', ?4, ?5, ?6)",
                params![crypto::new_uuid(), article_id, version, row.id, ctx.username, now_str()],
            )
            .map_err(ApiError::from)?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.problem.createKnowledgeDraft",
        &row.id,
        "success",
        &article_id,
    );
    Ok(article)
}

// ---------------------------------------------------------------------------
// Service requests (domain model §3) + service catalog (§4)
// ---------------------------------------------------------------------------

pub const REQUEST_STATES: &[&str] = &[
    "submitted",
    "triaged",
    "awaiting-approval",
    "approved",
    "in-fulfilment",
    "fulfilled",
    "closed",
    "rejected",
    "cancelled",
];

const REQUEST_COLS: &str = "id, number, version, title, description, catalog_item_id, catalog_item_version, request_type, requester_id, requested_for_id, assignee_id, assignment_group, lifecycle_state, approval_state, execution_state, verification_state, approval_instance_id, requested_fields_json, fulfilment_evidence, cost, cost_currency, due_date, response_due_at, fulfilment_due_at, response_breached, fulfilment_breached, sla_paused, total_paused_minutes, sla_policy_id, ci_ids_json, linked_change_id, linked_incident_id, cancelled_reason, rejected_reason, closed_reason, reopen_count, fulfilled_at, closed_at, source, external_id, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at, deleted_at, deleted_by";

#[derive(Debug, Clone)]
pub struct RequestRow {
    pub id: String,
    pub number: String,
    pub version: i64,
    pub title: String,
    pub description: String,
    pub catalog_item_id: Option<String>,
    pub catalog_item_version: Option<i64>,
    pub request_type: String,
    pub requester_id: String,
    pub requested_for_id: Option<String>,
    pub assignee_id: Option<String>,
    pub assignment_group: Option<String>,
    pub lifecycle_state: String,
    pub approval_state: String,
    pub execution_state: String,
    pub verification_state: String,
    pub approval_instance_id: Option<String>,
    pub requested_fields_json: String,
    pub fulfilment_evidence: Option<String>,
    pub cost: Option<f64>,
    pub cost_currency: Option<String>,
    pub due_date: Option<String>,
    pub response_due_at: Option<String>,
    pub fulfilment_due_at: Option<String>,
    pub response_breached: bool,
    pub fulfilment_breached: bool,
    pub sla_paused: bool,
    pub total_paused_minutes: i64,
    pub sla_policy_id: Option<String>,
    pub ci_ids_json: String,
    pub linked_change_id: Option<String>,
    pub linked_incident_id: Option<String>,
    pub cancelled_reason: Option<String>,
    pub rejected_reason: Option<String>,
    pub closed_reason: Option<String>,
    pub reopen_count: i64,
    pub fulfilled_at: Option<String>,
    pub closed_at: Option<String>,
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

impl RequestRow {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            number: r.get(1)?,
            version: r.get(2)?,
            title: r.get(3)?,
            description: r.get(4)?,
            catalog_item_id: r.get(5)?,
            catalog_item_version: r.get(6)?,
            request_type: r.get(7)?,
            requester_id: r.get(8)?,
            requested_for_id: r.get(9)?,
            assignee_id: r.get(10)?,
            assignment_group: r.get(11)?,
            lifecycle_state: r.get(12)?,
            approval_state: r.get(13)?,
            execution_state: r.get(14)?,
            verification_state: r.get(15)?,
            approval_instance_id: r.get(16)?,
            requested_fields_json: r.get(17)?,
            fulfilment_evidence: r.get(18)?,
            cost: r.get(19)?,
            cost_currency: r.get(20)?,
            due_date: r.get(21)?,
            response_due_at: r.get(22)?,
            fulfilment_due_at: r.get(23)?,
            response_breached: r.get::<_, i64>(24)? != 0,
            fulfilment_breached: r.get::<_, i64>(25)? != 0,
            sla_paused: r.get::<_, i64>(26)? != 0,
            total_paused_minutes: r.get(27)?,
            sla_policy_id: r.get(28)?,
            ci_ids_json: r.get(29)?,
            linked_change_id: r.get(30)?,
            linked_incident_id: r.get(31)?,
            cancelled_reason: r.get(32)?,
            rejected_reason: r.get(33)?,
            closed_reason: r.get(34)?,
            reopen_count: r.get(35)?,
            fulfilled_at: r.get(36)?,
            closed_at: r.get(37)?,
            source: r.get(38)?,
            external_id: r.get(39)?,
            origin_system: r.get(40)?,
            origin_instance: r.get(41)?,
            ownership: r.get(42)?,
            created_by: r.get(43)?,
            created_at: r.get(44)?,
            updated_by: r.get(45)?,
            updated_at: r.get(46)?,
            deleted_at: r.get(47)?,
            deleted_by: r.get(48)?,
        })
    }
}

pub(crate) fn load_request(
    conn: &Connection,
    id_or_number: &str,
    include_deleted: bool,
) -> Result<RequestRow, ApiError> {
    let sql = format!("SELECT {REQUEST_COLS} FROM itsm_requests WHERE id = ?1 OR number = ?1");
    let row = conn
        .query_row(&sql, params![id_or_number], RequestRow::from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Request not found: {id_or_number}")))?;
    if row.deleted_at.is_some() && !include_deleted {
        return Err(ApiError::validation(format!(
            "Request not found: {id_or_number}"
        )));
    }
    Ok(row)
}

fn request_tasks(conn: &Connection, request_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, position, title, owner_id, state, evidence, skipped_reason, depends_on_json, created_by, created_at, updated_at FROM itsm_request_tasks WHERE request_id = ?1 ORDER BY position ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![request_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, position, title, owner, state, evidence, skipped_reason, depends, by, at, updated) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "position": position, "title": title, "ownerId": owner,
            "state": state, "evidence": evidence, "skippedReason": skipped_reason,
            "dependsOn": parse_str_array_json_value(&depends),
            "createdBy": by, "createdAt": at, "updatedAt": updated,
        }));
    }
    Ok(out)
}

fn request_activities(conn: &Connection, request_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, kind, actor, body, visibility, created_at FROM itsm_request_activities WHERE request_id = ?1 ORDER BY created_at ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![request_id], |r| {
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
        let (id, kind, actor, body, visibility, at) = row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "kind": kind, "actor": actor, "body": body,
            "visibility": visibility, "createdAt": at,
        }));
    }
    Ok(out)
}

fn add_request_activity(
    conn: &Connection,
    request_id: &str,
    kind: &str,
    actor: &str,
    body: &str,
) -> Result<(), ApiError> {
    conn.execute(
        "INSERT INTO itsm_request_activities(id, request_id, kind, actor, body, visibility, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 'internal', ?6)",
        params![crypto::new_uuid(), request_id, kind, actor, body, now_str()],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

fn request_json(engine: &Engine, row: &RequestRow) -> Result<Value, ApiError> {
    let mut out = Map::new();
    let mut put = |k: &str, v: Value| {
        out.insert(k.to_string(), v);
    };
    put("id", json!(row.id));
    put("number", json!(row.number));
    put("version", json!(row.version));
    put("title", json!(row.title));
    put("description", json!(row.description));
    put("catalogItemId", json!(row.catalog_item_id));
    put("catalogItemVersion", json!(row.catalog_item_version));
    put("requestType", json!(row.request_type));
    put("requesterId", json!(row.requester_id));
    put("requestedForId", json!(row.requested_for_id));
    put("assigneeId", json!(row.assignee_id));
    put("assignmentGroup", json!(row.assignment_group));
    put("lifecycleState", json!(row.lifecycle_state));
    put("approvalState", json!(row.approval_state));
    put("executionState", json!(row.execution_state));
    put("verificationState", json!(row.verification_state));
    put("approvalInstanceId", json!(row.approval_instance_id));
    put(
        "requestedFields",
        serde_json::from_str(&row.requested_fields_json).unwrap_or(json!({})),
    );
    put("fulfilmentEvidence", json!(row.fulfilment_evidence));
    put("cost", json!(row.cost));
    put("costCurrency", json!(row.cost_currency));
    put("dueDate", json!(row.due_date));
    put("responseDueAt", json!(row.response_due_at));
    put("fulfilmentDueAt", json!(row.fulfilment_due_at));
    put("responseBreached", json!(row.response_breached));
    put("fulfilmentBreached", json!(row.fulfilment_breached));
    put("slaPaused", json!(row.sla_paused));
    put("totalPausedMinutes", json!(row.total_paused_minutes));
    put("slaPolicyId", json!(row.sla_policy_id));
    let (sla_status, sla_evaluated_at, sla_pause_started_at): (
        Option<String>,
        Option<String>,
        Option<String>,
    ) = engine
        .conn
        .query_row(
            "SELECT sla_status, sla_evaluated_at, sla_pause_started_at FROM itsm_requests WHERE id = ?1",
            params![row.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or((None, None, None));
    put("slaStatus", json!(sla_status));
    put("slaEvaluatedAt", json!(sla_evaluated_at));
    put("slaPauseStartedAt", json!(sla_pause_started_at));
    put(
        "configurationItemIds",
        json!(parse_str_array_json_value(&row.ci_ids_json)),
    );
    put("linkedChangeId", json!(row.linked_change_id));
    put("linkedIncidentId", json!(row.linked_incident_id));
    put("cancelledReason", json!(row.cancelled_reason));
    put("rejectedReason", json!(row.rejected_reason));
    put("closedReason", json!(row.closed_reason));
    put("reopenCount", json!(row.reopen_count));
    put("fulfilledAt", json!(row.fulfilled_at));
    put("closedAt", json!(row.closed_at));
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
    put(
        "fulfilmentTasks",
        json!(request_tasks(&engine.conn, &row.id)?),
    );
    put(
        "customFields",
        Value::Object(cf_values_of(&engine.conn, "request", &row.id)?),
    );
    Ok(Value::Object(out))
}

// --- Catalog items ---

#[derive(Debug, Clone)]
pub struct CatalogItem {
    pub id: String,
    pub version: i64,
    pub name: String,
    pub description: String,
    pub category: String,
    pub subcategory: Option<String>,
    pub active: bool,
    pub owner_group: Option<String>,
    pub support_group: Option<String>,
    pub form_fields_json: String,
    pub approval_required: bool,
    pub approval_policy_json: String,
    pub auto_approve_when_json: Option<String>,
    pub fulfilment_type: String,
    pub fulfilment_tasks_json: String,
    pub expected_duration_minutes: Option<i64>,
    pub fulfilment_group: Option<String>,
    pub cost: Option<f64>,
    pub cost_currency: Option<String>,
    pub sla_policy_id: Option<String>,
    pub visible_to_roles_json: String,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
    pub deactivated_at: Option<String>,
    pub deactivated_by: Option<String>,
}

const CATALOG_COLS: &str = "id, version, name, description, category, subcategory, active, owner_group, support_group, form_fields_json, approval_required, approval_policy_json, auto_approve_when_json, fulfilment_type, fulfilment_tasks_json, expected_duration_minutes, fulfilment_group, cost, cost_currency, sla_policy_id, visible_to_roles_json, created_by, created_at, updated_at, deactivated_at, deactivated_by";

impl CatalogItem {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            version: r.get(1)?,
            name: r.get(2)?,
            description: r.get(3)?,
            category: r.get(4)?,
            subcategory: r.get(5)?,
            active: r.get::<_, i64>(6)? != 0,
            owner_group: r.get(7)?,
            support_group: r.get(8)?,
            form_fields_json: r.get(9)?,
            approval_required: r.get::<_, i64>(10)? != 0,
            approval_policy_json: r.get(11)?,
            auto_approve_when_json: r.get(12)?,
            fulfilment_type: r.get(13)?,
            fulfilment_tasks_json: r.get(14)?,
            expected_duration_minutes: r.get(15)?,
            fulfilment_group: r.get(16)?,
            cost: r.get(17)?,
            cost_currency: r.get(18)?,
            sla_policy_id: r.get(19)?,
            visible_to_roles_json: r.get(20)?,
            created_by: r.get(21)?,
            created_at: r.get(22)?,
            updated_at: r.get(23)?,
            deactivated_at: r.get(24)?,
            deactivated_by: r.get(25)?,
        })
    }
}

fn catalog_json(item: &CatalogItem) -> Value {
    json!({
        "id": item.id, "version": item.version, "name": item.name,
        "description": item.description, "category": item.category,
        "subcategory": item.subcategory, "active": item.active,
        "ownerGroup": item.owner_group, "supportGroup": item.support_group,
        "formFields": serde_json::from_str::<Value>(&item.form_fields_json).unwrap_or(json!([])),
        "approvalRequired": item.approval_required,
        "approvalPolicy": serde_json::from_str::<Value>(&item.approval_policy_json).unwrap_or(json!({})),
        "autoApproveWhen": item.auto_approve_when_json.as_ref().and_then(|s| serde_json::from_str::<Value>(s).ok()),
        "fulfilmentType": item.fulfilment_type,
        "fulfilmentTasks": serde_json::from_str::<Value>(&item.fulfilment_tasks_json).unwrap_or(json!([])),
        "expectedDurationMinutes": item.expected_duration_minutes,
        "fulfilmentGroup": item.fulfilment_group,
        "cost": item.cost, "costCurrency": item.cost_currency,
        "slaPolicyId": item.sla_policy_id,
        "visibleToRoles": serde_json::from_str::<Vec<String>>(&item.visible_to_roles_json).unwrap_or_default(),
        "createdBy": item.created_by, "createdAt": item.created_at,
        "updatedAt": item.updated_at, "deactivatedAt": item.deactivated_at,
        "deactivatedBy": item.deactivated_by,
    })
}

pub(crate) fn load_catalog_item(
    conn: &Connection,
    id: &str,
    version: Option<i64>,
) -> Result<CatalogItem, ApiError> {
    let sql = match version {
        Some(_) => format!("SELECT {CATALOG_COLS} FROM itsm_catalog_items WHERE id = ?1 AND version = ?2"),
        None => format!("SELECT {CATALOG_COLS} FROM itsm_catalog_items WHERE id = ?1 ORDER BY version DESC LIMIT 1"),
    };
    let mut stmt = conn.prepare(&sql).map_err(ApiError::from)?;
    let row = match version {
        Some(v) => stmt
            .query_row(params![id, v], CatalogItem::from_row)
            .optional()
            .map_err(ApiError::from)?,
        None => stmt
            .query_row(params![id], CatalogItem::from_row)
            .optional()
            .map_err(ApiError::from)?,
    };
    row.ok_or_else(|| ApiError::validation(format!("Catalog item not found: {id}")))
}

/// A catalog item is visible to a caller when its visibleToRoles list
/// is empty (visible to all ITSM readers) or intersects the caller's
/// roles. Invisible items cannot be requested by guessing an id.
fn catalog_visible_to(item: &CatalogItem, roles: &[String]) -> bool {
    let visible: Vec<String> =
        serde_json::from_str(&item.visible_to_roles_json).unwrap_or_default();
    visible.is_empty() || visible.iter().any(|r| roles.iter().any(|ur| ur == r))
}

fn latest_catalog_items(engine: &Engine) -> Result<Vec<CatalogItem>, ApiError> {
    // Active/visibility/category are properties of the LATEST version.
    // Filtering rows before selecting the latest version would let an
    // old active version resurface after the latest is deactivated.
    let sql = format!(
        "SELECT {CATALOG_COLS} FROM itsm_catalog_items ORDER BY id ASC, version DESC"
    );
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], CatalogItem::from_row)
        .map_err(ApiError::from)?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let item = row.map_err(ApiError::from)?;
        if seen.insert(item.id.clone()) {
            out.push(item);
        }
    }
    Ok(out)
}

pub fn list_catalog(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.catalog.list", Some(PERM_CATALOG_READ))?;
    let category = p_opt_str(params, "category");
    let include_inactive = p_bool(params, "includeInactive", false);
    let mut items: Vec<CatalogItem> = latest_catalog_items(engine)?
        .into_iter()
        .filter(|item| category.is_none_or(|cat| item.category == cat))
        .filter(|item| include_inactive || item.active)
        .filter(|item| catalog_visible_to(item, &ctx.roles))
        .collect();
    items.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(Value::Array(items.iter().map(catalog_json).collect()))
}

pub fn get_catalog_item(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.catalog.get", Some(PERM_CATALOG_READ))?;
    // An explicitly supplied version is the pinned schema and is
    // returned exactly; absence means latest. Invalid/non-integer
    // versions must not silently become latest.
    let version = match params.get("version") {
        None => None,
        Some(v) => Some(v.as_i64().filter(|n| *n > 0).ok_or_else(|| {
            ApiError::validation("version must be a positive integer")
        })?),
    };
    let item = load_catalog_item(&engine.conn, p_str(params, "id")?, version)?;
    if !catalog_visible_to(&item, &ctx.roles) {
        return Err(ApiError::denied(
            "Catalog item is not visible to your roles",
        ));
    }
    Ok(catalog_json(&item))
}

pub fn list_catalog_categories(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.catalog.listCategories",
        Some(PERM_CATALOG_READ),
    )?;
    let mut counts: HashMap<String, i64> = HashMap::new();
    for item in latest_catalog_items(engine)? {
        if item.active && catalog_visible_to(&item, &ctx.roles) {
            *counts.entry(item.category).or_default() += 1;
        }
    }
    let mut categories: Vec<_> = counts.into_iter().collect();
    categories.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Value::Array(
        categories
            .into_iter()
            .map(|(category, count)| json!({"category": category, "itemCount": count}))
            .collect(),
    ))
}

pub fn create_catalog_item(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.catalog.create", Some(PERM_CATALOG_WRITE))?;
    let id = valid_id(p_str(params, "id")?)?;
    let name = valid_text(p_str(params, "name")?, "name", 200)?;
    let description = valid_text(
        p_opt_str(params, "description").unwrap_or(""),
        "description",
        16_384,
    )
    .unwrap_or_default();
    let category = valid_text(p_str(params, "category")?, "category", 100)?;
    let subcategory = p_opt_str(params, "subcategory").map(|s| s.to_string());
    let form_fields = validate_form_fields(params, "formFields")?;
    let approval_required = p_bool(params, "approvalRequired", false);
    let approval_policy = if approval_required {
        parse_approval_policy(params)?
    } else {
        json!({})
    };
    let fulfilment_type = p_opt_str(params, "fulfilmentType").unwrap_or("manual");
    if !["manual", "automated", "mixed"].contains(&fulfilment_type) {
        return Err(ApiError::validation(format!(
            "Unknown fulfilmentType: {fulfilment_type}"
        )));
    }
    let fulfilment_tasks = match params.get("fulfilmentTasks") {
        Some(v) => {
            let arr = v
                .as_array()
                .ok_or_else(|| ApiError::validation("fulfilmentTasks must be an array"))?;
            if arr.len() > 100 {
                return Err(ApiError::validation("fulfilmentTasks: at most 100 tasks"));
            }
            let mut tasks = Vec::new();
            for (i, t) in arr.iter().enumerate() {
                let obj = t.as_object().ok_or_else(|| {
                    ApiError::validation(format!("fulfilmentTasks[{i}] must be an object"))
                })?;
                let title = valid_text(
                    obj.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                    "fulfilment task title",
                    500,
                )?;
                tasks.push(json!({"title": title, "dependsOn": obj.get("dependsOn").cloned().unwrap_or(json!([]))}));
            }
            Value::Array(tasks)
        }
        None => json!([]),
    };
    let visible_to_roles = match params.get("visibleToRoles") {
        Some(v) => {
            let arr = v.as_array().ok_or_else(|| {
                ApiError::validation("visibleToRoles must be an array of role names")
            })?;
            let mut roles = Vec::new();
            for r in arr {
                roles.push(valid_text(
                    r.as_str()
                        .ok_or_else(|| ApiError::validation("visibleToRoles must be strings"))?,
                    "role",
                    100,
                )?);
            }
            roles
        }
        None => Vec::new(),
    };
    let sla_policy_id = match p_opt_str(params, "slaPolicyId") {
        Some(id) => {
            let n: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM itsm_sla_policies WHERE id = ?1 AND active = 1",
                    params![id],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            if n == 0 {
                return Err(ApiError::validation(format!("SLA policy not found: {id}")));
            }
            Some(id.to_string())
        }
        None => None,
    };
    let ctx_username = ctx.username.clone();
    let id2 = id.clone();
    in_tx(engine, |engine| {
        let exists: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_catalog_items WHERE id = ?1",
                params![id2],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if exists > 0 {
            return Err(ApiError::validation(format!(
                "Catalog item '{id2}' already exists (update it to create a new version)"
            )));
        }
        engine
            .conn
            .execute(
                "INSERT INTO itsm_catalog_items(id, version, name, description, category, subcategory, active, owner_group, support_group, form_fields_json, approval_required, approval_policy_json, fulfilment_type, fulfilment_tasks_json, expected_duration_minutes, fulfilment_group, cost, cost_currency, sla_policy_id, visible_to_roles_json, created_by, created_at, updated_at) VALUES (?1, 1, ?2, ?3, ?4, ?5, 1, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?20)",
                params![
                    id2,
                    name,
                    description,
                    category,
                    subcategory,
                    p_opt_str(params, "ownerGroup"),
                    p_opt_str(params, "supportGroup"),
                    serde_json::to_string(&form_fields).unwrap_or_else(|_| "[]".to_string()),
                    approval_required as i64,
                    approval_policy.to_string(),
                    fulfilment_type,
                    fulfilment_tasks.to_string(),
                    p_opt_i64(params, "expectedDurationMinutes"),
                    p_opt_str(params, "fulfilmentGroup"),
                    params.get("cost").and_then(|v| v.as_f64()),
                    p_opt_str(params, "costCurrency"),
                    sla_policy_id,
                    serde_json::to_string(&visible_to_roles).unwrap_or_else(|_| "[]".to_string()),
                    ctx_username,
                    now_str(),
                ],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "catalog",
            "itsm.catalog.created",
            &id2,
            &ctx,
            params,
            json!({"itemId": id2, "version": 1}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.catalog.create",
        &id,
        "success",
        "",
    );
    let item = load_catalog_item(&engine.conn, &id, Some(1))?;
    Ok(catalog_json(&item))
}

pub fn update_catalog_item(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.catalog.update", Some(PERM_CATALOG_WRITE))?;
    let current = load_catalog_item(&engine.conn, p_str(params, "id")?, None)?;
    // Optimistic concurrency is mandatory: an edit based on a stale
    // version must never silently become the next version.
    let expected_version = params
        .get("expectedVersion")
        .and_then(|v| v.as_i64())
        .filter(|n| *n > 0)
        .ok_or_else(|| ApiError::validation("expectedVersion must be a positive integer"))?;
    if expected_version != current.version {
        return Err(ApiError::conflict(format!(
            "Catalog item '{}' is at version {}, not expected version {} — reload before editing",
            current.id, current.version, expected_version
        )));
    }
    // Editing creates a new version; in-flight requests keep the
    // version they started with (domain model §4). Every field the
    // edit form sends applies to the new version: absent = preserve,
    // explicit null = clear (optional fields), value = replace.
    let new_version = current.version + 1;
    let name = match p_nullable_str(params, "name")? {
        Some(Some(n)) => valid_text(&n, "name", 200)?,
        Some(None) => return Err(ApiError::validation("name must not be null")),
        None => current.name.clone(),
    };
    let description = match p_nullable_str(params, "description")? {
        Some(Some(d)) => valid_text(&d, "description", 16_384)?,
        Some(None) => String::new(),
        None => current.description.clone(),
    };
    let category = match p_nullable_str(params, "category")? {
        Some(Some(c)) => valid_text(&c, "category", 100)?,
        Some(None) => return Err(ApiError::validation("category must not be null")),
        None => current.category.clone(),
    };
    let optional_text = |key: &str, current_value: &Option<String>| -> Result<Option<String>, ApiError> {
        match p_nullable_str(params, key)? {
            Some(Some(v)) if v.trim().is_empty() => Ok(None),
            Some(Some(v)) => Ok(Some(valid_text(&v, key, 100)?)),
            Some(None) => Ok(None),
            None => Ok(current_value.clone()),
        }
    };
    let subcategory = optional_text("subcategory", &current.subcategory)?;
    let owner_group = optional_text("ownerGroup", &current.owner_group)?;
    let support_group = optional_text("supportGroup", &current.support_group)?;
    let fulfilment_group = optional_text("fulfilmentGroup", &current.fulfilment_group)?;
    let cost_currency = optional_text("costCurrency", &current.cost_currency)?;
    if let Some(currency) = &cost_currency {
        if currency.len() != 3 || !currency.chars().all(|c| c.is_ascii_alphabetic()) {
            return Err(ApiError::validation(
                "costCurrency must be a three-letter currency code",
            ));
        }
    }
    let form_fields = match params.get("formFields") {
        Some(_) => validate_form_fields(params, "formFields")?,
        None => serde_json::from_str(&current.form_fields_json).unwrap_or_default(),
    };
    let approval_required = match params.get("approvalRequired") {
        Some(v) => v.as_bool().ok_or_else(|| {
            ApiError::validation("approvalRequired must be a boolean")
        })?,
        None => current.approval_required,
    };
    let current_policy: Value =
        serde_json::from_str(&current.approval_policy_json).unwrap_or(json!({}));
    let approval_policy = if !approval_required {
        json!({})
    } else if params.get("policy").is_some()
        || current_policy
            .get("steps")
            .and_then(|v| v.as_array())
            .is_none_or(|steps| steps.is_empty())
    {
        parse_approval_policy(params)?
    } else {
        current_policy
    };
    let auto_approve_when = match params.get("autoApproveWhen") {
        None => current.auto_approve_when_json.clone(),
        Some(Value::Null) => None,
        Some(v) if v.is_object() => Some(v.to_string()),
        Some(_) => {
            return Err(ApiError::validation(
                "autoApproveWhen must be an object or null",
            ))
        }
    };
    let fulfilment_type = match p_nullable_str(params, "fulfilmentType")? {
        Some(Some(t)) => {
            if !["manual", "automated", "mixed"].contains(&t.as_str()) {
                return Err(ApiError::validation(format!(
                    "Unknown fulfilmentType: {t}"
                )));
            }
            t
        }
        Some(None) => return Err(ApiError::validation("fulfilmentType must not be null")),
        None => current.fulfilment_type.clone(),
    };
    let fulfilment_tasks = match params.get("fulfilmentTasks") {
        Some(v) => {
            let arr = v
                .as_array()
                .ok_or_else(|| ApiError::validation("fulfilmentTasks must be an array"))?;
            if arr.len() > 100 {
                return Err(ApiError::validation("fulfilmentTasks: at most 100 tasks"));
            }
            let mut tasks = Vec::new();
            for (i, t) in arr.iter().enumerate() {
                let obj = t.as_object().ok_or_else(|| {
                    ApiError::validation(format!("fulfilmentTasks[{i}] must be an object"))
                })?;
                let title = valid_text(
                    obj.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                    "fulfilment task title",
                    500,
                )?;
                tasks.push(json!({"title": title, "dependsOn": obj.get("dependsOn").cloned().unwrap_or(json!([]))}));
            }
            Value::Array(tasks).to_string()
        }
        None => current.fulfilment_tasks_json.clone(),
    };
    let expected_duration_minutes = match params.get("expectedDurationMinutes") {
        None => current.expected_duration_minutes,
        Some(Value::Null) => None,
        Some(v) => {
            let n = v.as_i64().filter(|n| *n >= 0).ok_or_else(|| {
                ApiError::validation(
                    "expectedDurationMinutes must be a non-negative integer or null",
                )
            })?;
            Some(n)
        }
    };
    let cost = match params.get("cost") {
        None => current.cost,
        Some(Value::Null) => None,
        Some(v) => {
            let n = v
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or_else(|| {
                    ApiError::validation("cost must be a non-negative number or null")
                })?;
            Some(n)
        }
    };
    let sla_policy_id = match optional_text("slaPolicyId", &current.sla_policy_id)? {
        Some(id) => {
            let n: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM itsm_sla_policies WHERE id = ?1 AND active = 1",
                    params![id],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            if n == 0 {
                return Err(ApiError::validation(format!("SLA policy not found: {id}")));
            }
            Some(id)
        }
        None => None,
    };
    let visible_to_roles = match params.get("visibleToRoles") {
        Some(v) => {
            let arr = v.as_array().ok_or_else(|| {
                ApiError::validation("visibleToRoles must be an array of role names")
            })?;
            let mut roles = Vec::new();
            for r in arr {
                roles.push(valid_text(
                    r.as_str()
                        .ok_or_else(|| ApiError::validation("visibleToRoles must be strings"))?,
                    "role",
                    100,
                )?);
            }
            serde_json::to_string(&roles).unwrap_or_else(|_| "[]".to_string())
        }
        None => current.visible_to_roles_json.clone(),
    };
    let id = current.id.clone();
    // Preserve active/deactivated state exactly: editing an inactive
    // item creates an inactive new version, never reactivates it.
    let active = current.active;
    let deactivated_at = current.deactivated_at.clone();
    let deactivated_by = current.deactivated_by.clone();
    let created_by = current.created_by.clone();
    let created_at = current.created_at.clone();
    in_tx(engine, |engine| {
        // Re-check inside the transaction so a concurrent edit cannot
        // slip between the read above and this insert.
        let latest = load_catalog_item(&engine.conn, &id, None)?;
        if latest.version != expected_version {
            return Err(ApiError::conflict(format!(
                "Catalog item '{id}' is at version {}, not expected version {} — reload before editing",
                latest.version, expected_version
            )));
        }
        engine
            .conn
            .execute(
                "INSERT INTO itsm_catalog_items(id, version, name, description, category, subcategory, active, owner_group, support_group, form_fields_json, approval_required, approval_policy_json, auto_approve_when_json, fulfilment_type, fulfilment_tasks_json, expected_duration_minutes, fulfilment_group, cost, cost_currency, sla_policy_id, visible_to_roles_json, created_by, created_at, updated_at, deactivated_at, deactivated_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)",
                params![
                    id,
                    new_version,
                    name,
                    description,
                    category,
                    subcategory,
                    active as i64,
                    owner_group,
                    support_group,
                    serde_json::to_string(&form_fields).unwrap_or_else(|_| "[]".to_string()),
                    approval_required as i64,
                    approval_policy.to_string(),
                    auto_approve_when,
                    fulfilment_type,
                    fulfilment_tasks,
                    expected_duration_minutes,
                    fulfilment_group,
                    cost,
                    cost_currency,
                    sla_policy_id,
                    visible_to_roles,
                    created_by,
                    created_at,
                    now_str(),
                    deactivated_at,
                    deactivated_by,
                ],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "catalog",
            "itsm.catalog.updated",
            &id,
            &ctx,
            params,
            json!({"itemId": id, "version": new_version}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.catalog.update",
        &id,
        "success",
        &format!("v{new_version}"),
    );
    let item = load_catalog_item(&engine.conn, &id, Some(new_version))?;
    Ok(catalog_json(&item))
}

fn require_expected_catalog_version(
    params: &Value,
    item: &CatalogItem,
) -> Result<i64, ApiError> {
    let expected = params
        .get("expectedVersion")
        .and_then(|v| v.as_i64())
        .filter(|n| *n > 0)
        .ok_or_else(|| ApiError::validation("expectedVersion must be a positive integer"))?;
    if expected != item.version {
        return Err(ApiError::conflict(format!(
            "Catalog item '{}' is at version {}, not expected version {} — reload first",
            item.id, item.version, expected
        )));
    }
    Ok(expected)
}

pub fn deactivate_catalog_item(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "itsm.catalog.deactivate", Some(PERM_CATALOG_WRITE))?;
    let item = load_catalog_item(&engine.conn, p_str(params, "id")?, None)?;
    let version = require_expected_catalog_version(params, &item)?;
    let ctx_username = ctx.username.clone();
    let id = item.id.clone();
    in_tx(engine, |engine| {
        let latest = load_catalog_item(&engine.conn, &id, None)?;
        if latest.version != version {
            return Err(ApiError::conflict(
                "Catalog item changed since it was loaded — reload first",
            ));
        }
        engine
            .conn
            .execute(
                "UPDATE itsm_catalog_items SET active = 0, deactivated_at = ?1, deactivated_by = ?2, updated_at = ?1 WHERE id = ?3 AND version = ?4",
                params![now_str(), ctx_username, id, version],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "catalog",
            "itsm.catalog.updated",
            &id,
            &ctx,
            params,
            json!({"itemId": id, "fromStatus": "active", "toStatus": "inactive"}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.catalog.deactivate",
        &id,
        "success",
        "",
    );
    let item = load_catalog_item(&engine.conn, &id, Some(version))?;
    Ok(catalog_json(&item))
}

pub fn activate_catalog_item(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.catalog.activate", Some(PERM_CATALOG_WRITE))?;
    let item = load_catalog_item(&engine.conn, p_str(params, "id")?, None)?;
    let version = require_expected_catalog_version(params, &item)?;
    let ctx_username = ctx.username.clone();
    let id = item.id.clone();
    in_tx(engine, |engine| {
        let latest = load_catalog_item(&engine.conn, &id, None)?;
        if latest.version != version {
            return Err(ApiError::conflict(
                "Catalog item changed since it was loaded — reload first",
            ));
        }
        engine
            .conn
            .execute(
                "UPDATE itsm_catalog_items SET active = 1, deactivated_at = NULL, deactivated_by = NULL, updated_at = ?1 WHERE id = ?2 AND version = ?3",
                params![now_str(), id, version],
            )
            .map_err(ApiError::from)?;
        let _ = ctx_username;
        enqueue(
            &engine.conn,
            "catalog",
            "itsm.catalog.updated",
            &id,
            &ctx,
            params,
            json!({"itemId": id, "fromStatus": "inactive", "toStatus": "active"}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.catalog.activate",
        &id,
        "success",
        "",
    );
    let item = load_catalog_item(&engine.conn, &id, Some(version))?;
    Ok(catalog_json(&item))
}

/// Shared request-creation core (used by `itsm.request.create` and
/// `itsm.catalog.order`). Runs inside the caller's transaction.
#[allow(clippy::too_many_arguments)]
fn insert_request_row(
    engine: &Engine,
    ctx: &SessionCtx,
    title: &str,
    description: &str,
    catalog_item: Option<&CatalogItem>,
    request_type: &str,
    requester_id: &str,
    requested_for_id: Option<String>,
    requested_fields: Value,
    due_date: Option<String>,
    ci_ids: Vec<String>,
    linked_incident_id: Option<String>,
) -> Result<(String, String), ApiError> {
    let id = crypto::new_uuid();
    let number = next_number(&engine.conn, "itsm_seq_request", "REQ")?;
    let (catalog_id, catalog_version, sla_policy_id) = match catalog_item {
        Some(item) => (
            Some(item.id.clone()),
            Some(item.version),
            item.sla_policy_id.clone(),
        ),
        None => (None, None, None),
    };
    engine
        .conn
        .execute(
            "INSERT INTO itsm_requests(id, number, version, title, description, catalog_item_id, catalog_item_version, request_type, requester_id, requested_for_id, lifecycle_state, approval_state, execution_state, verification_state, requested_fields_json, due_date, sla_policy_id, ci_ids_json, linked_incident_id, source, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'submitted', 'not-required', 'not-executed', 'not-verified', ?10, ?11, ?12, ?13, ?14, 'api', 'molecule', '', 'molecule', ?15, ?16, ?15, ?16)",
            params![
                id,
                number,
                title,
                description,
                catalog_id,
                catalog_version,
                request_type,
                requester_id,
                requested_for_id,
                requested_fields.to_string(),
                due_date,
                sla_policy_id,
                to_json_array(&ci_ids),
                linked_incident_id,
                ctx.username,
                now_str(),
            ],
        )
        .map_err(ApiError::from)?;
    Ok((id, number))
}

pub fn create_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.request.create", Some(PERM_REQUEST_WRITE))?;
    for key in [
        "approvalState",
        "executionState",
        "verificationState",
        "id",
        "number",
    ] {
        if params.get(key).is_some() {
            return Err(ApiError::validation(format!(
                "{key} is engine-managed and cannot be supplied by a caller"
            )));
        }
    }
    let title = valid_text(p_str(params, "title")?, "title", 500)?;
    let description = valid_text(
        p_opt_str(params, "description").unwrap_or(""),
        "description",
        16_384,
    )
    .unwrap_or_default();
    let requester_id = match p_opt_str(params, "requesterId") {
        Some(r) => {
            if user_lookup(&engine.conn, r)?.is_none() {
                return Err(ApiError::validation(format!("Requester not found: {r}")));
            }
            r.to_string()
        }
        None => ctx.username.clone(),
    };
    let requested_for_id = match p_opt_str(params, "requestedForId") {
        Some(r) => {
            if user_lookup(&engine.conn, r)?.is_none() {
                return Err(ApiError::validation(format!(
                    "Requested-for user not found: {r}"
                )));
            }
            Some(r.to_string())
        }
        None => None,
    };
    let ci_ids = parse_str_array(params, "configurationItemIds")?;
    for ci in &ci_ids {
        if ci_exists_count(&engine.conn, ci)? == 0 {
            return Err(ApiError::validation(format!(
                "Configuration item not found: {ci}"
            )));
        }
    }
    let due_date = match p_opt_str(params, "dueDate") {
        Some(d) => {
            if !is_valid_date(d) {
                return Err(ApiError::validation("dueDate must be YYYY-MM-DD"));
            }
            Some(d.to_string())
        }
        None => None,
    };
    let linked_incident_id = match p_opt_str(params, "linkedIncidentId") {
        Some(i) => {
            let exists: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM itsm_incidents WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
                    params![i],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            if exists == 0 {
                return Err(ApiError::validation(format!(
                    "Linked incident not found: {i}"
                )));
            }
            Some(i.to_string())
        }
        None => None,
    };
    // Catalog-backed or uncatalogued.
    let catalog_item = match p_opt_str(params, "catalogItemId") {
        Some(item_id) => {
            // Ordering pins the schema the requester saw, but only
            // while it is still the latest active version. A stale
            // pinned version must not bypass a newer schema or a
            // deactivation of the latest version.
            let item = load_catalog_item(&engine.conn, item_id, None)?;
            if let Some(requested) = params.get("catalogItemVersion") {
                let requested = requested
                    .as_i64()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| {
                        ApiError::validation(
                            "catalogItemVersion must be a positive integer",
                        )
                    })?;
                if requested != item.version {
                    return Err(ApiError::conflict(format!(
                        "Catalog item '{item_id}' version {requested} has been superseded by version {} — reload the item before ordering",
                        item.version
                    )));
                }
            }
            if !item.active {
                return Err(ApiError::validation(format!(
                    "Catalog item '{item_id}' is inactive and cannot be requested"
                )));
            }
            if !catalog_visible_to(&item, &ctx.roles) {
                return Err(ApiError::denied(
                    "Catalog item is not visible to your roles",
                ));
            }
            Some(item)
        }
        None => None,
    };
    let request_type = match &catalog_item {
        Some(item) => item.id.clone(),
        None => "uncatalogued".to_string(),
    };
    let requested_fields = match &catalog_item {
        Some(item) => {
            let fields: Vec<Value> =
                serde_json::from_str(&item.form_fields_json).unwrap_or_default();
            let answers = params.get("requestedFields").cloned().unwrap_or(json!({}));
            validate_answers(&engine.conn, &fields, &answers, "requestedFields")?
        }
        None => json!({}),
    };
    let ctx_username = ctx.username.clone();
    let id = in_tx(engine, |engine| {
        let (id, number) = insert_request_row(
            engine,
            &ctx,
            &title,
            &description,
            catalog_item.as_ref(),
            &request_type,
            &requester_id,
            requested_for_id,
            requested_fields,
            due_date,
            ci_ids,
            linked_incident_id,
        )?;
        add_request_activity(&engine.conn, &id, "created", &ctx_username, &title)?;
        enqueue(
            &engine.conn,
            "request",
            "itsm.request.created",
            &id,
            &ctx,
            params,
            json!({"number": number, "catalogItemId": catalog_item.as_ref().map(|i| i.id.clone()), "requesterId": requester_id}),
        )?;
        Ok(id)
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.request.create",
        &id,
        "success",
        "",
    );
    let row = load_request(&engine.conn, &id, false)?;
    request_json(engine, &row)
}

pub fn order_catalog_item(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    // Ordering IS creating a request through the normal request path
    // (domain model §4): the catalog item is resolved first, then the
    // request is created with its form answers validated.
    let ctx = engine.require_session(params, "itsm.catalog.order", Some(PERM_REQUEST_WRITE))?;
    let item_id = p_str(params, "catalogItemId")?.to_string();
    let mut create_params = params.clone();
    let obj = create_params.as_object_mut().unwrap();
    obj.insert("catalogItemId".to_string(), json!(item_id));
    if obj.get("title").is_none() {
        let item = load_catalog_item(
            &engine.conn,
            &item_id,
            p_opt_i64(params, "catalogItemVersion"),
        )?;
        obj.insert("title".to_string(), json!(item.name));
    }
    let created = create_request(engine, &create_params)?;
    let _ = ctx;
    Ok(created)
}

pub fn get_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.request.get", Some(PERM_REQUEST_READ))?;
    let row = load_request(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        p_bool(params, "includeDeleted", false),
    )?;
    request_json(engine, &row)
}

pub fn list_requests(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.request.list", Some(PERM_REQUEST_READ))?;
    let mut sql = format!("SELECT {REQUEST_COLS} FROM itsm_requests WHERE deleted_at IS NULL");
    let mut args: Vec<String> = Vec::new();
    if let Some(st) = p_opt_str(params, "lifecycleState") {
        if !REQUEST_STATES.contains(&st) {
            return Err(ApiError::validation(format!(
                "Unknown lifecycleState: {st}"
            )));
        }
        sql.push_str(" AND lifecycle_state = ?");
        args.push(st.to_string());
    }
    if let Some(r) = p_opt_str(params, "requesterId") {
        sql.push_str(" AND requester_id = ?");
        args.push(r.to_string());
    }
    if let Some(c) = p_opt_str(params, "catalogItemId") {
        sql.push_str(" AND catalog_item_id = ?");
        args.push(c.to_string());
    }
    sql.push_str(" ORDER BY created_at DESC LIMIT 200");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(args.iter()),
            RequestRow::from_row,
        )
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let r = row.map_err(ApiError::from)?;
        out.push(request_json(engine, &r)?);
    }
    Ok(Value::Array(out))
}

fn load_request_for_write(
    engine: &Engine,
    params: &Value,
    method: &str,
) -> Result<(SessionCtx, RequestRow), ApiError> {
    let ctx = engine.require_session(params, method, Some(PERM_REQUEST_WRITE))?;
    let row = load_request(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_owned(&row.ownership, &row.number, "Request")?;
    Ok((ctx, row))
}

fn request_allowed_next(state: &str) -> &'static [&'static str] {
    match state {
        "submitted" => &["triaged", "cancelled"],
        "triaged" => &["awaiting-approval", "approved", "cancelled"],
        "awaiting-approval" => &["approved", "rejected", "cancelled"],
        "approved" => &["in-fulfilment", "cancelled"],
        "in-fulfilment" => &["fulfilled", "cancelled"],
        "fulfilled" => &["closed", "in-fulfilment"],
        "closed" => &["in-fulfilment"],
        "rejected" => &[],
        "cancelled" => &[],
        _ => &[],
    }
}

fn apply_request_transition(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
    row: &RequestRow,
    to: &str,
    reason: Option<String>,
) -> Result<Value, ApiError> {
    let from = row.lifecycle_state.clone();
    if !request_allowed_next(&from).contains(&to) {
        return Err(ApiError::validation(format!(
            "Request {} is '{}'; illegal transition to '{}' (legal next: {})",
            row.number,
            from,
            to,
            request_allowed_next(&from).join(", ")
        )));
    }
    if to == "triaged"
        && row.catalog_item_id.is_none()
        && p_opt_str(params, "uncatalogued")
            .map(|v| v.trim().is_empty())
            .unwrap_or(true)
    {
        // Uncatalogued requests are allowed, but the triage step must
        // say so explicitly — otherwise the catalog never grows from
        // demand and the request hides.
        return Err(ApiError::validation(
            "Triaging an uncatalogued request requires uncatalogued as a non-empty string description (the request has no catalog item)"
        ));
    }
    if to == "awaiting-approval" {
        if row.approval_instance_id.is_none() {
            return Err(ApiError::validation(
                "Request approval first (itsm.request.requestApproval creates the approval instance)"
            ));
        }
        if row.approval_state != "pending" {
            return Err(ApiError::validation(format!(
                "Approval instance is '{}', not pending",
                row.approval_state
            )));
        }
    }
    if to == "approved" && row.approval_state != "approved" {
        return Err(ApiError::validation(
            "A request reaches 'approved' only through an approval decision (itsm.request.decideApproval)"
        ));
    }
    if to == "in-fulfilment" && row.lifecycle_state == "fulfilled" {
        // Reopen from fulfilled: allowed with a reason.
        if reason.as_deref().unwrap_or("").trim().is_empty() {
            return Err(ApiError::validation(
                "Reopening a fulfilled request requires a reason",
            ));
        }
    }
    if to == "fulfilled" {
        let tasks = request_tasks(&engine.conn, &row.id)?;
        let blocked: Vec<&Value> = tasks
            .iter()
            .filter(|t| t.get("state").and_then(|v| v.as_str()) == Some("blocked"))
            .collect();
        if !blocked.is_empty() {
            return Err(ApiError::validation(format!(
                "Request cannot be fulfilled with {} blocked fulfilment task(s); resolve or skip them first",
                blocked.len()
            )));
        }
        let open: Vec<&Value> = tasks
            .iter()
            .filter(|t| {
                matches!(
                    t.get("state").and_then(|v| v.as_str()),
                    Some("pending") | Some("in-progress")
                )
            })
            .collect();
        if !open.is_empty() {
            return Err(ApiError::validation(format!(
                "Request cannot be fulfilled with {} unfinished fulfilment task(s)",
                open.len()
            )));
        }
        let evidence = p_opt_str(params, "fulfilmentEvidence")
            .unwrap_or("")
            .to_string();
        if evidence.trim().is_empty() {
            return Err(ApiError::validation(
                "Fulfilment requires fulfilmentEvidence (what was done, and verification where the catalog item requires it)"
            ));
        }
    }
    if (to == "cancelled" || to == "closed" || to == "rejected")
        && reason.as_deref().unwrap_or("").trim().is_empty()
    {
        return Err(ApiError::validation(format!(
            "Transition to '{to}' requires a reason"
        )));
    }
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let is_reopen = (from == "fulfilled" || from == "closed") && to == "in-fulfilment";
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        let mut sql = "UPDATE itsm_requests SET lifecycle_state = ?1, version = version + 1, updated_by = ?2, updated_at = ?3".to_string();
        let mut args: Vec<String> = vec![to.to_string(), ctx_username.clone(), now_str()];
        if to == "fulfilled" {
            sql.push_str(", fulfilment_evidence = ?4, fulfilled_at = ?5, execution_state = 'executed', verification_state = 'verified'");
            args.push(
                p_opt_str(params, "fulfilmentEvidence")
                    .unwrap_or("")
                    .to_string(),
            );
            args.push(now_str());
        }
        if to == "closed" {
            sql.push_str(", closed_at = ?4, closed_reason = ?5");
            args.push(now_str());
            args.push(reason.clone().unwrap_or_default());
        }
        if to == "cancelled" {
            sql.push_str(", cancelled_reason = ?4");
            args.push(reason.clone().unwrap_or_default());
        }
        if to == "rejected" {
            sql.push_str(", rejected_reason = ?4");
            args.push(reason.clone().unwrap_or_default());
        }
        if is_reopen {
            sql.push_str(", reopen_count = reopen_count + 1");
        }
        sql.push_str(" WHERE id = ?");
        args.push(row_id.clone());
        conn.execute(&sql, rusqlite::params_from_iter(args.iter()))
            .map_err(ApiError::from)?;
        add_request_activity(
            conn,
            &row_id,
            "transition",
            &ctx_username,
            &format!("{from} -> {to}"),
        )?;
        let event = match to {
            "fulfilled" => "itsm.request.fulfilled",
            "closed" => "itsm.request.closed",
            "cancelled" => "itsm.request.cancelled",
            _ => "itsm.request.updated",
        };
        enqueue(
            conn,
            "request",
            event,
            &row_id,
            ctx,
            params,
            json!({"number": row_number, "fromState": from, "toState": to}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        &format!("itsm.request.transition.{to}"),
        &row.id,
        "success",
        &from,
    );
    let row = load_request(&engine.conn, &row.id, false)?;
    request_json(engine, &row)
}

pub fn transition_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.transition")?;
    check_version_generic(&engine.conn, "itsm_requests", &row.id, params, "Request")?;
    let to = p_str(params, "toState")?.to_string();
    if !REQUEST_STATES.contains(&to.as_str()) {
        return Err(ApiError::validation(format!("Unknown toState: {to}")));
    }
    let reason = p_opt_str(params, "reason").map(|s| s.to_string());
    apply_request_transition(engine, &ctx, params, &row, &to, reason)
}

pub fn triage_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.triage")?;
    check_version_generic(&engine.conn, "itsm_requests", &row.id, params, "Request")?;
    let reason = p_opt_str(params, "reason").map(|s| s.to_string());
    apply_request_transition(engine, &ctx, params, &row, "triaged", reason)
}

pub fn request_approval(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.requestApproval")?;
    if row.lifecycle_state != "triaged" {
        return Err(ApiError::validation(format!(
            "Approval can only be requested from 'triaged'; request {} is '{}'",
            row.number, row.lifecycle_state
        )));
    }
    let policy = match &row.catalog_item_id {
        Some(item_id) => {
            let item = load_catalog_item(&engine.conn, item_id, row.catalog_item_version)?;
            if !item.approval_required {
                return Err(ApiError::validation(
                    "This catalog item requires no approval; the request goes straight to fulfilment (transition to 'approved' is not needed — use startFulfilment after triage via transition to 'approved' only when no approval is required)",
                ));
            }
            let mut p = params.clone();
            if p.get("policy").is_none() {
                let policy_json: Value =
                    serde_json::from_str(&item.approval_policy_json).unwrap_or(json!({}));
                if let Some(obj) = p.as_object_mut() {
                    obj.insert("policy".to_string(), policy_json);
                }
            }
            parse_approval_policy(&p)?
        }
        None => parse_approval_policy(params)?,
    };
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let approval_id = in_tx(engine, |engine| {
        let approval_id = create_approval_instance(
            &engine.conn,
            "request",
            &row_id,
            &row_number,
            &policy,
            &ctx_username,
        )?;
        engine
            .conn
            .execute(
                "UPDATE itsm_requests SET approval_state = 'pending', approval_instance_id = ?1, lifecycle_state = 'awaiting-approval', version = version + 1, updated_at = ?2 WHERE id = ?3",
                params![approval_id, now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        add_request_activity(
            &engine.conn,
            &row_id,
            "approval-requested",
            &ctx_username,
            "Approval requested",
        )?;
        enqueue(
            &engine.conn,
            "request",
            "itsm.request.approval_requested",
            &row_id,
            &ctx,
            params,
            json!({"number": row_number, "approvalId": approval_id}),
        )?;
        enqueue(
            &engine.conn,
            "approval",
            "itsm.approval.requested",
            &approval_id,
            &ctx,
            params,
            json!({"approvalId": approval_id, "recordType": "request", "recordId": row_id}),
        )?;
        Ok(approval_id)
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.request.requestApproval",
        &row.id,
        "success",
        &approval_id,
    );
    let row = load_request(&engine.conn, &row.id, false)?;
    request_json(engine, &row)
}

pub fn decide_request_approval(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.request.decideApproval", None)?;
    let approval = decide_approval_inner(engine, &ctx, params)?;
    // Mirror the outcome onto the request lifecycle when the approval
    // decided it (decide_approval_inner already moved the request to
    // approved/rejected; a rejection reason is recorded here).
    if let Some(state) = approval.get("state").and_then(|v| v.as_str()) {
        if state == "rejected" {
            let record_id = approval
                .get("recordId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !record_id.is_empty() {
                let reason = p_opt_str(params, "reason").unwrap_or("").to_string();
                let _ = engine.conn.execute(
                    "UPDATE itsm_requests SET rejected_reason = ?1 WHERE id = ?2",
                    params![reason, record_id],
                );
            }
        }
    }
    Ok(approval)
}

pub fn start_fulfilment(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.startFulfilment")?;
    check_version_generic(&engine.conn, "itsm_requests", &row.id, params, "Request")?;
    // No-approval items go triaged -> approved implicitly: the caller
    // must have triaged first; an item that requires no approval may
    // start fulfilment straight from triaged.
    let from = row.lifecycle_state.clone();
    if from != "approved" && from != "triaged" {
        return Err(ApiError::validation(format!(
            "Fulfilment can only start from 'approved' (or 'triaged' when no approval is required); request {} is '{}'",
            row.number, from
        )));
    }
    if from == "triaged" {
        if let Some(item_id) = &row.catalog_item_id {
            let item = load_catalog_item(&engine.conn, item_id, row.catalog_item_version)?;
            if item.approval_required {
                return Err(ApiError::validation(
                    "This catalog item requires approval; request approval first",
                ));
            }
        }
    }
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        // Seed fulfilment tasks from the catalog template when the
        // request has none yet.
        let existing: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_request_tasks WHERE request_id = ?1",
                params![row_id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if existing == 0 {
            if let Some(item_id) = &row.catalog_item_id {
                let item = load_catalog_item(&engine.conn, item_id, row.catalog_item_version)?;
                let tasks: Vec<Value> =
                    serde_json::from_str(&item.fulfilment_tasks_json).unwrap_or_default();
                for (i, t) in tasks.iter().enumerate() {
                    let title = t
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Fulfilment task");
                    engine
                        .conn
                        .execute(
                            "INSERT INTO itsm_request_tasks(id, request_id, position, title, owner_id, state, depends_on_json, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7, ?8, ?8)",
                            params![
                                crypto::new_uuid(),
                                row_id,
                                i as i64,
                                title,
                                item.fulfilment_group,
                                t.get("dependsOn").map(|v| v.to_string()).unwrap_or_else(|| "[]".to_string()),
                                ctx_username,
                                now_str(),
                            ],
                        )
                        .map_err(ApiError::from)?;
                }
            }
        }
        engine
            .conn
            .execute(
                "UPDATE itsm_requests SET lifecycle_state = 'in-fulfilment', execution_state = 'in-progress', version = version + 1, updated_by = ?1, updated_at = ?2 WHERE id = ?3",
                params![ctx_username, now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        add_request_activity(
            &engine.conn,
            &row_id,
            "fulfilment-started",
            &ctx_username,
            "Fulfilment started",
        )?;
        enqueue(
            &engine.conn,
            "request",
            "itsm.request.fulfilment_started",
            &row_id,
            &ctx,
            params,
            json!({"number": row_number}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.request.startFulfilment",
        &row.id,
        "success",
        "",
    );
    let row = load_request(&engine.conn, &row.id, false)?;
    request_json(engine, &row)
}

pub fn update_request_task(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.updateTask")?;
    let task_id = p_str(params, "taskId")?.to_string();
    let state = p_str(params, "state")?.to_string();
    if !["pending", "in-progress", "done", "blocked", "skipped"].contains(&state.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown fulfilment-task state: {state}"
        )));
    }
    let evidence = p_opt_str(params, "evidence").map(|s| s.to_string());
    let reason = p_opt_str(params, "reason").map(|s| s.to_string());
    if state == "skipped" && reason.as_deref().unwrap_or("").trim().is_empty() {
        return Err(ApiError::validation(
            "Skipping a fulfilment task requires a reason",
        ));
    }
    if state == "done" && evidence.as_deref().unwrap_or("").trim().is_empty() {
        return Err(ApiError::validation(
            "Completing a fulfilment task requires evidence (what was done)",
        ));
    }
    // Dependency order: a task whose dependencies are not done/blocked
    // -skipped cannot start.
    let row_id = row.id.clone();
    if state == "in-progress" || state == "done" {
        let depends: String = engine
            .conn
            .query_row(
                "SELECT depends_on_json FROM itsm_request_tasks WHERE id = ?1 AND request_id = ?2",
                params![task_id, row_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?
            .ok_or_else(|| ApiError::validation(format!("Fulfilment task not found: {task_id}")))?;
        let deps: Vec<String> = serde_json::from_str(&depends).unwrap_or_default();
        for dep in deps {
            let dep_state: Option<String> = engine
                .conn
                .query_row(
                    "SELECT state FROM itsm_request_tasks WHERE request_id = ?1 AND (id = ?2 OR title = ?2)",
                    params![row_id, dep],
                    |r| r.get(0),
                )
                .optional()
                .map_err(ApiError::from)?;
            match dep_state.as_deref() {
                Some("done") | Some("skipped") => {}
                _ => {
                    return Err(ApiError::validation(format!(
                        "Task '{task_id}' depends on '{dep}', which is not done yet"
                    )));
                }
            }
        }
    }
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let changed = engine
            .conn
            .execute(
                "UPDATE itsm_request_tasks SET state = ?1, evidence = COALESCE(?2, evidence), skipped_reason = CASE WHEN ?1 = 'skipped' THEN ?3 ELSE NULL END, updated_at = ?4 WHERE id = ?5 AND request_id = ?6",
                params![state, evidence, reason, now_str(), task_id, row_id],
            )
            .map_err(ApiError::from)?;
        if changed == 0 {
            return Err(ApiError::validation(format!(
                "Fulfilment task not found on this request: {task_id}"
            )));
        }
        let _ = ctx_username;
        enqueue(
            &engine.conn,
            "request",
            "itsm.request.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "taskId": task_id, "taskState": state}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.request.updateTask",
        &row.id,
        "success",
        &task_id,
    );
    let row = load_request(&engine.conn, &row.id, false)?;
    request_json(engine, &row)
}

pub fn fulfil_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.fulfil")?;
    check_version_generic(&engine.conn, "itsm_requests", &row.id, params, "Request")?;
    apply_request_transition(engine, &ctx, params, &row, "fulfilled", None)
}

pub fn close_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.close")?;
    check_version_generic(&engine.conn, "itsm_requests", &row.id, params, "Request")?;
    let reason = p_str(params, "reason")?.to_string();
    apply_request_transition(engine, &ctx, params, &row, "closed", Some(reason))
}

pub fn reopen_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.reopen")?;
    check_version_generic(&engine.conn, "itsm_requests", &row.id, params, "Request")?;
    let reason = p_str(params, "reason")?.to_string();
    apply_request_transition(engine, &ctx, params, &row, "in-fulfilment", Some(reason))
}

pub fn cancel_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.cancel")?;
    check_version_generic(&engine.conn, "itsm_requests", &row.id, params, "Request")?;
    let reason = p_str(params, "reason")?.to_string();
    apply_request_transition(engine, &ctx, params, &row, "cancelled", Some(reason))
}

pub fn add_request_comment(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.addComment")?;
    let body = valid_text(p_str(params, "body")?, "body", 16_384)?;
    let visibility = p_opt_str(params, "visibility").unwrap_or("internal");
    if visibility != "internal" && visibility != "requester-visible" {
        return Err(ApiError::validation(
            "visibility must be 'internal' or 'requester-visible'",
        ));
    }
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    let comment_id = crypto::new_uuid();
    in_tx(engine, |engine| {
        engine.conn.execute(
            "INSERT INTO itsm_request_activities(id, request_id, kind, actor, body, visibility, created_at) VALUES (?1, ?2, 'comment', ?3, ?4, ?5, ?6)",
            params![comment_id, row_id, ctx_username, body, visibility, now_str()],
        )
        .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "request",
            "itsm.request.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "commentId": comment_id, "authorId": ctx_username, "visibility": visibility}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.request.addComment",
        &row.id,
        "success",
        "",
    );
    let row = load_request(&engine.conn, &row.id, false)?;
    request_json(engine, &row)
}

pub fn add_request_attachment(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.addAttachment")?;
    let file_name = valid_text(p_str(params, "fileName")?, "fileName", 200)?;
    let size_bytes = p_opt_i64(params, "sizeBytes").unwrap_or(0);
    if !(0..=itsm::MAX_ATTACHMENT_BYTES).contains(&size_bytes) {
        return Err(ApiError::validation(format!(
            "sizeBytes must be 0-{}",
            itsm::MAX_ATTACHMENT_BYTES
        )));
    }
    let content_hash = p_str(params, "contentHash")?.to_string();
    if !itsm::is_sha256_hex(&content_hash) {
        return Err(ApiError::validation(
            "contentHash must be a SHA-256 hex string",
        ));
    }
    let external_ref = valid_text(p_str(params, "externalRef")?, "externalRef", 2000)?;
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    let attachment_id = crypto::new_uuid();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO itsm_request_attachments(id, request_id, file_name, size_bytes, content_hash, external_ref, uploaded_by, uploaded_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![attachment_id, row_id, file_name, size_bytes, content_hash, external_ref, ctx_username, now_str()],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "request",
            "itsm.request.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "attachmentId": attachment_id, "fileName": file_name, "sizeBytes": size_bytes, "contentHash": content_hash, "externalRef": external_ref}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.request.addAttachment",
        &row.id,
        "success",
        &file_name,
    );
    let row = load_request(&engine.conn, &row.id, false)?;
    request_json(engine, &row)
}

pub fn list_request_attachments(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "itsm.request.listAttachments",
        Some(PERM_REQUEST_READ),
    )?;
    let row = load_request(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT id, file_name, size_bytes, content_hash, external_ref, uploaded_by, uploaded_at FROM itsm_request_attachments WHERE request_id = ?1 ORDER BY uploaded_at ASC",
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
        let (id, name, size, hash, ext, by, at) = r.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "fileName": name, "sizeBytes": size, "contentHash": hash,
            "externalRef": ext, "uploadedBy": by, "uploadedAt": at,
        }));
    }
    Ok(Value::Array(out))
}

pub fn list_request_activities(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "itsm.request.listActivities",
        Some(PERM_REQUEST_READ),
    )?;
    let row = load_request(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    Ok(Value::Array(request_activities(&engine.conn, &row.id)?))
}

pub fn delete_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.request.delete", Some(PERM_RECORD_DELETE))?;
    let row = load_request(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_requests SET deleted_at = ?1, deleted_by = ?2 WHERE id = ?3",
                params![now_str(), ctx_username, row_id],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "request",
            "itsm.request.deleted",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "reason": reason}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.request.delete",
        &row.id,
        "success",
        &reason,
    );
    Ok(json!({"id": row.id, "number": row.number, "deleted": true}))
}

/// Create a controlled change from a request (or one of its
/// fulfilment tasks) through the NORMAL change-create path
/// (`itsm::create_change`) — the change goes through the normal
/// approval path and never bypasses it. Links request <-> change
/// both ways.
pub fn create_change_from_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_request_for_write(engine, params, "itsm.request.createChange")?;
    check_version_generic(&engine.conn, "itsm_requests", &row.id, params, "Request")?;
    if row.linked_change_id.is_some() {
        return Err(ApiError::conflict(format!(
            "Request {} already has a linked change; refusing to replace it",
            row.number
        )));
    }
    if row.lifecycle_state != "in-fulfilment" && row.lifecycle_state != "approved" {
        return Err(ApiError::validation(format!(
            "A change can only be spawned from a request in 'approved' or 'in-fulfilment'; request {} is '{}'",
            row.number, row.lifecycle_state
        )));
    }
    if let Some(task_id) = p_opt_str(params, "taskId") {
        let n: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_request_tasks WHERE id = ?1 AND request_id = ?2",
                params![task_id, row.id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if n == 0 {
            return Err(ApiError::validation(format!(
                "Fulfilment task not found on this request: {task_id}"
            )));
        }
    }
    let title = valid_text(
        p_opt_str(params, "title").unwrap_or(&format!("Change for {}", row.number)),
        "title",
        500,
    )?;
    let description = valid_text(
        p_opt_str(params, "description").unwrap_or(&row.description),
        "description",
        16_384,
    )
    .unwrap_or_default();
    let change_type = p_opt_str(params, "changeType").unwrap_or("normal");
    if !itsm::CHANGE_TYPES.contains(&change_type) {
        return Err(ApiError::validation(format!(
            "Unknown changeType: {change_type}"
        )));
    }
    let risk_level = p_opt_str(params, "riskLevel").unwrap_or("medium");
    // Build the change-create params on top of the caller's session.
    let mut change_params = json!({
        "sessionId": params.get("sessionId"),
        "title": title,
        "description": description,
        "changeType": change_type,
        "riskLevel": risk_level,
        "origin": "request",
        "linkedRequestIds": [row.id.clone()],
        "configurationItemIds": parse_str_array_json_value(&row.ci_ids_json),
    });
    if let Some(obj) = change_params.as_object_mut() {
        for key in [
            "scheduledStart",
            "scheduledEnd",
            "windowTimezone",
            "implementationPlan",
            "verificationPlan",
            "backoutPlan",
            "impactAssessment",
            "riskAssessment",
            "steps",
        ] {
            if let Some(v) = params.get(key) {
                obj.insert(key.to_string(), v.clone());
            }
        }
    }
    let change = itsm::create_change(engine, &change_params)?;
    let change_id = change
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let change_number = change
        .get("number")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_requests SET linked_change_id = ?1, version = version + 1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![change_id, ctx_username, now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        add_request_activity(
            &engine.conn,
            &row_id,
            "change-created",
            &ctx_username,
            &format!("Change {change_number} created from this request"),
        )?;
        enqueue(
            &engine.conn,
            "request",
            "itsm.request.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "linkedChangeId": change_id, "changedFields": ["linkedChange"]}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.request.createChange",
        &row.id,
        "success",
        &change_id,
    );
    Ok(change)
}

// ---------------------------------------------------------------------------
// CMDB (CMDB model; scope note Step 4 reconciliation)
// ---------------------------------------------------------------------------

pub const CMDB_REL_TYPES: &[&str] = &["depends-on", "hosted-on", "connected-to", "member-of"];
pub const CMDB_LIFECYCLE_STATES: &[&str] = &[
    "proposed",
    "active",
    "maintenance",
    "decommissioned",
    "superseded",
    "cancelled",
];
pub const CMDB_STATUSES: &[&str] = &[
    "operational",
    "degraded",
    "down",
    "maintenance",
    "decommissioned",
    "unknown",
];
pub const CMDB_CRITICALITIES: &[&str] = &["low", "medium", "high", "critical"];
pub const CMDB_CONFIDENCES: &[&str] = &["unverified", "single-source", "multi-source", "verified"];

const CMDB_CLASS_COLS: &str = "class_name, parent_class, display_name, description, attributes_json, allowed_relationships_json, lifecycle_states_json, abstract, active, version, created_by, created_at, updated_at";

#[derive(Debug, Clone)]
pub struct CmdbClass {
    pub class_name: String,
    pub parent_class: Option<String>,
    pub display_name: String,
    pub description: String,
    pub attributes_json: String,
    pub allowed_relationships_json: String,
    pub lifecycle_states_json: String,
    pub abstract_class: bool,
    pub active: bool,
    pub version: i64,
}

impl CmdbClass {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            class_name: r.get(0)?,
            parent_class: r.get(1)?,
            display_name: r.get(2)?,
            description: r.get(3)?,
            attributes_json: r.get(4)?,
            allowed_relationships_json: r.get(5)?,
            lifecycle_states_json: r.get(6)?,
            abstract_class: r.get::<_, i64>(7)? != 0,
            active: r.get::<_, i64>(8)? != 0,
            version: r.get(9)?,
        })
    }
}

fn cmdb_class_json(class: &CmdbClass) -> Value {
    json!({
        "className": class.class_name, "parentClass": class.parent_class,
        "displayName": class.display_name, "description": class.description,
        "attributes": serde_json::from_str::<Value>(&class.attributes_json).unwrap_or(json!([])),
        "allowedRelationships": serde_json::from_str::<Vec<String>>(&class.allowed_relationships_json).unwrap_or_default(),
        "lifecycleStates": serde_json::from_str::<Vec<String>>(&class.lifecycle_states_json).unwrap_or_default(),
        "abstract": class.abstract_class, "active": class.active,
        "version": class.version,
    })
}

fn load_cmdb_class(conn: &Connection, class_name: &str) -> Result<CmdbClass, ApiError> {
    let sql = format!("SELECT {CMDB_CLASS_COLS} FROM itsm_cmdb_classes WHERE class_name = ?1");
    conn.query_row(&sql, params![class_name], CmdbClass::from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("CI class not found: {class_name}")))
}

/// Inherited attribute schema for a class: the class's own attributes
/// plus every ancestor's, walking the parent chain (CMDB model §2.2).
fn class_attribute_schema(conn: &Connection, class_name: &str) -> Result<Vec<Value>, ApiError> {
    let mut out: Vec<Value> = Vec::new();
    let mut current = Some(class_name.to_string());
    let mut guard = 0;
    while let Some(name) = current {
        guard += 1;
        if guard > 32 {
            return Err(ApiError::validation(
                "CI class hierarchy is too deep (cycle?)",
            ));
        }
        let class = load_cmdb_class(conn, &name)?;
        let attrs: Vec<Value> = serde_json::from_str(&class.attributes_json).unwrap_or_default();
        for a in attrs {
            let key = a.get("key").and_then(|v| v.as_str()).unwrap_or("");
            if !out
                .iter()
                .any(|o: &Value| o.get("key").and_then(|v| v.as_str()) == Some(key))
            {
                out.push(a);
            }
        }
        current = class.parent_class;
    }
    Ok(out)
}

pub fn list_cmdb_classes(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.cmdb.listClasses", Some(PERM_CMDB_READ))?;
    let include_abstract = p_bool(params, "includeAbstract", true);
    let include_inactive = p_bool(params, "includeInactive", false);
    let mut sql = format!("SELECT {CMDB_CLASS_COLS} FROM itsm_cmdb_classes WHERE 1=1");
    if !include_abstract {
        sql.push_str(" AND abstract = 0");
    }
    if !include_inactive {
        sql.push_str(" AND active = 1");
    }
    sql.push_str(" ORDER BY class_name ASC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], CmdbClass::from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(cmdb_class_json(&row.map_err(ApiError::from)?));
    }
    Ok(Value::Array(out))
}

pub fn get_cmdb_class(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.cmdb.getClass", Some(PERM_CMDB_READ))?;
    let class = load_cmdb_class(&engine.conn, p_str(params, "className")?)?;
    Ok(cmdb_class_json(&class))
}

pub fn create_cmdb_class(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.cmdb.createClass", Some(PERM_CMDB_WRITE))?;
    let class_name = valid_id(p_str(params, "className")?)?;
    let parent_class = match p_opt_str(params, "parentClass") {
        Some(p) => {
            let parent = load_cmdb_class(&engine.conn, p)?;
            let _ = parent;
            Some(p.to_string())
        }
        None => None,
    };
    let display_name = valid_text(p_str(params, "displayName")?, "displayName", 200)?;
    let description = valid_text(
        p_opt_str(params, "description").unwrap_or(""),
        "description",
        16_384,
    )
    .unwrap_or_default();
    let attributes = validate_form_fields(params, "attributes")?;
    let allowed = match params.get("allowedRelationships") {
        Some(v) => {
            let arr = v
                .as_array()
                .ok_or_else(|| ApiError::validation("allowedRelationships must be an array"))?;
            let mut out = Vec::new();
            for r in arr {
                let t = r
                    .as_str()
                    .ok_or_else(|| ApiError::validation("allowedRelationships must be strings"))?;
                if !CMDB_REL_TYPES.contains(&t) {
                    return Err(ApiError::validation(format!(
                        "Unknown relationship type '{t}' (Step 4 stores only: {})",
                        CMDB_REL_TYPES.join(", ")
                    )));
                }
                out.push(t.to_string());
            }
            out
        }
        None => CMDB_REL_TYPES.iter().map(|s| s.to_string()).collect(),
    };
    let is_abstract = p_bool(params, "abstract", false);
    let ctx_username = ctx.username.clone();
    let name2 = class_name.clone();
    in_tx(engine, |engine| {
        let exists: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_cmdb_classes WHERE class_name = ?1",
                params![name2],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if exists > 0 {
            return Err(ApiError::validation(format!(
                "CI class '{name2}' already exists"
            )));
        }
        engine
            .conn
            .execute(
                "INSERT INTO itsm_cmdb_classes(class_name, parent_class, display_name, description, attributes_json, allowed_relationships_json, lifecycle_states_json, abstract, active, version, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, '[\"proposed\",\"active\",\"maintenance\",\"decommissioned\",\"superseded\",\"cancelled\"]', ?7, 1, 1, ?8, ?9, ?9)",
                params![
                    name2,
                    parent_class,
                    display_name,
                    description,
                    serde_json::to_string(&attributes).unwrap_or_else(|_| "[]".to_string()),
                    serde_json::to_string(&allowed).unwrap_or_else(|_| "[]".to_string()),
                    is_abstract as i64,
                    ctx_username,
                    now_str(),
                ],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "cmdb-class",
            "itsm.cmdb.class_created",
            &name2,
            &ctx,
            params,
            json!({"className": name2, "parentClass": parent_class}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.cmdb.createClass",
        &class_name,
        "success",
        "",
    );
    let class = load_cmdb_class(&engine.conn, &class_name)?;
    Ok(cmdb_class_json(&class))
}

// --- CIs ---

const CI_COLS: &str = "id, number, version, ci_class, ci_class_version, name, display_name, description, attributes_json, status, operational_state, criticality, owner_id, owner_group, site, serial_number, asset_tag, discovery_source, last_verified_at, confidence, lifecycle_state, superseded_by_id, source, external_id, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at, deleted_at, deleted_by";

#[derive(Debug, Clone)]
pub struct CiRow {
    pub id: String,
    pub number: String,
    pub version: i64,
    pub ci_class: String,
    pub ci_class_version: i64,
    pub name: String,
    pub display_name: Option<String>,
    pub description: String,
    pub attributes_json: String,
    pub status: String,
    pub operational_state: String,
    pub criticality: String,
    pub owner_id: Option<String>,
    pub owner_group: Option<String>,
    pub site: Option<String>,
    pub serial_number: Option<String>,
    pub asset_tag: Option<String>,
    pub discovery_source: Option<String>,
    pub last_verified_at: Option<String>,
    pub confidence: String,
    pub lifecycle_state: String,
    pub superseded_by_id: Option<String>,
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

impl CiRow {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            number: r.get(1)?,
            version: r.get(2)?,
            ci_class: r.get(3)?,
            ci_class_version: r.get(4)?,
            name: r.get(5)?,
            display_name: r.get(6)?,
            description: r.get(7)?,
            attributes_json: r.get(8)?,
            status: r.get(9)?,
            operational_state: r.get(10)?,
            criticality: r.get(11)?,
            owner_id: r.get(12)?,
            owner_group: r.get(13)?,
            site: r.get(14)?,
            serial_number: r.get(15)?,
            asset_tag: r.get(16)?,
            discovery_source: r.get(17)?,
            last_verified_at: r.get(18)?,
            confidence: r.get(19)?,
            lifecycle_state: r.get(20)?,
            superseded_by_id: r.get(21)?,
            source: r.get(22)?,
            external_id: r.get(23)?,
            origin_system: r.get(24)?,
            origin_instance: r.get(25)?,
            ownership: r.get(26)?,
            created_by: r.get(27)?,
            created_at: r.get(28)?,
            updated_by: r.get(29)?,
            updated_at: r.get(30)?,
            deleted_at: r.get(31)?,
            deleted_by: r.get(32)?,
        })
    }
}

pub(crate) fn load_ci(
    conn: &Connection,
    id_or_number: &str,
    include_deleted: bool,
) -> Result<CiRow, ApiError> {
    let sql = format!("SELECT {CI_COLS} FROM itsm_cmdb_cis WHERE id = ?1 OR number = ?1");
    let row = conn
        .query_row(&sql, params![id_or_number], CiRow::from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("CI not found: {id_or_number}")))?;
    if row.deleted_at.is_some() && !include_deleted {
        return Err(ApiError::validation(format!(
            "CI not found: {id_or_number}"
        )));
    }
    Ok(row)
}

fn ci_relationships(conn: &Connection, ci_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, rel_type, from_ci_id, to_ci_id, attributes_json, created_by, created_at FROM itsm_cmdb_rels WHERE from_ci_id = ?1 OR to_ci_id = ?1 ORDER BY created_at ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![ci_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, rel_type, from, to, attrs, by, at) = row.map_err(ApiError::from)?;
        // Direction is reported from this CI's point of view; for
        // symmetric types the stored direction is arbitrary.
        let (role, other) = if from == ci_id {
            ("from", to.clone())
        } else {
            ("to", from.clone())
        };
        out.push(json!({
            "id": id, "type": rel_type, "fromCiId": from, "toCiId": to,
            "role": role, "otherCiId": other,
            "attributes": serde_json::from_str::<Value>(&attrs).unwrap_or(json!({})),
            "createdBy": by, "createdAt": at,
        }));
    }
    Ok(out)
}

fn ci_linked_records(conn: &Connection, ci_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut out = Vec::new();
    let incs: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare("SELECT id, number FROM itsm_incidents WHERE configuration_item_id = ?1 AND deleted_at IS NULL")
            .map_err(ApiError::from)?;
        let rows = stmt
            .query_map(params![ci_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(ApiError::from)?;
        let mut v = Vec::new();
        for r in rows {
            v.push(r.map_err(ApiError::from)?);
        }
        v
    };
    for (id, number) in incs {
        out.push(json!({"recordType": "incident", "recordId": id, "number": number}));
    }
    let chgs: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare("SELECT id, number FROM itsm_changes WHERE configuration_item_ids_json LIKE ?1 AND deleted_at IS NULL")
            .map_err(ApiError::from)?;
        let pat = format!("%{ci_id}%");
        let rows = stmt
            .query_map(params![pat], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(ApiError::from)?;
        let mut v = Vec::new();
        for r in rows {
            v.push(r.map_err(ApiError::from)?);
        }
        v
    };
    for (id, number) in chgs {
        out.push(json!({"recordType": "change", "recordId": id, "number": number}));
    }
    Ok(out)
}

fn ci_json(engine: &Engine, row: &CiRow) -> Result<Value, ApiError> {
    let mut out = Map::new();
    let mut put = |k: &str, v: Value| {
        out.insert(k.to_string(), v);
    };
    put("id", json!(row.id));
    put("number", json!(row.number));
    put("version", json!(row.version));
    put("ciClass", json!(row.ci_class));
    put("ciClassVersion", json!(row.ci_class_version));
    put("name", json!(row.name));
    put("displayName", json!(row.display_name));
    put("description", json!(row.description));
    put(
        "attributes",
        serde_json::from_str(&row.attributes_json).unwrap_or(json!({})),
    );
    put("status", json!(row.status));
    put("operationalState", json!(row.operational_state));
    put("criticality", json!(row.criticality));
    put("ownerId", json!(row.owner_id));
    put("ownerGroup", json!(row.owner_group));
    put("site", json!(row.site));
    put("serialNumber", json!(row.serial_number));
    put("assetTag", json!(row.asset_tag));
    put("discoverySource", json!(row.discovery_source));
    put("lastVerifiedAt", json!(row.last_verified_at));
    put("confidence", json!(row.confidence));
    put("lifecycleState", json!(row.lifecycle_state));
    put("supersededById", json!(row.superseded_by_id));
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
    put(
        "relationships",
        json!(ci_relationships(&engine.conn, &row.id)?),
    );
    put(
        "linkedRecords",
        json!(ci_linked_records(&engine.conn, &row.id)?),
    );
    put(
        "customFields",
        Value::Object(cf_values_of(&engine.conn, "ci", &row.id)?),
    );
    Ok(Value::Object(out))
}

/// Hard-duplicate check (CMDB model §6.2): same serial + class, same
/// asset tag globally, same management IP + class. Returns the
/// conflicting CI's number when one exists.
fn hard_duplicate(
    conn: &Connection,
    ci_class: &str,
    serial: &Option<String>,
    asset_tag: &Option<String>,
    management_ip: &Option<String>,
    exclude_id: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let mut sql = "SELECT number FROM itsm_cmdb_cis WHERE deleted_at IS NULL".to_string();
    let mut clauses: Vec<String> = Vec::new();
    let mut args: Vec<String> = Vec::new();
    if let Some(s) = serial {
        clauses.push("(ci_class = ? AND serial_number = ?)".to_string());
        args.push(ci_class.to_string());
        args.push(s.clone());
    }
    if let Some(a) = asset_tag {
        clauses.push("(asset_tag = ?)".to_string());
        args.push(a.clone());
    }
    if let Some(ip) = management_ip {
        clauses.push(
            "(ci_class = ? AND json_extract(attributes_json, '$.managementIp') = ?)".to_string(),
        );
        args.push(ci_class.to_string());
        args.push(ip.clone());
    }
    if clauses.is_empty() {
        return Ok(None);
    }
    sql.push_str(&format!(" AND ({})", clauses.join(" OR ")));
    if let Some(ex) = exclude_id {
        sql.push_str(" AND id != ?");
        args.push(ex.to_string());
    }
    sql.push_str(" LIMIT 1");
    let found: Option<String> = conn
        .query_row(&sql, rusqlite::params_from_iter(args.iter()), |r| r.get(0))
        .optional()
        .map_err(ApiError::from)?;
    Ok(found)
}

pub fn create_ci(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.cmdb.createCi", Some(PERM_CMDB_WRITE))?;
    let ci_class = p_str(params, "ciClass")?.to_string();
    let class = load_cmdb_class(&engine.conn, &ci_class)?;
    if class.abstract_class {
        return Err(ApiError::validation(format!(
            "CI class '{ci_class}' is abstract and cannot be instantiated"
        )));
    }
    if !class.active {
        return Err(ApiError::validation(format!(
            "CI class '{ci_class}' is inactive"
        )));
    }
    let name = valid_text(p_str(params, "name")?, "name", 200)?;
    let display_name = p_opt_str(params, "displayName").map(|s| s.to_string());
    let description = valid_text(
        p_opt_str(params, "description").unwrap_or(""),
        "description",
        16_384,
    )
    .unwrap_or_default();
    let schema = class_attribute_schema(&engine.conn, &ci_class)?;
    let attributes = match params.get("attributes") {
        Some(v) => validate_answers(&engine.conn, &schema, v, "attributes")?,
        None => json!({}),
    };
    let status = p_opt_str(params, "status").unwrap_or("unknown");
    if !CMDB_STATUSES.contains(&status) {
        return Err(ApiError::validation(format!("Unknown status: {status}")));
    }
    if status == "operational" {
        return Err(ApiError::validation(
            "A CI whose state has never been confirmed is 'unknown', never 'operational' — operational requires a confirmation event"
        ));
    }
    let operational_state = p_opt_str(params, "operationalState").unwrap_or("in-service");
    if !["in-service", "out-of-service", "standby"].contains(&operational_state) {
        return Err(ApiError::validation(format!(
            "Unknown operationalState: {operational_state}"
        )));
    }
    let criticality = p_opt_str(params, "criticality").unwrap_or("medium");
    if !CMDB_CRITICALITIES.contains(&criticality) {
        return Err(ApiError::validation(format!(
            "Unknown criticality: {criticality}"
        )));
    }
    let owner_id = match p_opt_str(params, "ownerId") {
        Some(o) => {
            if user_lookup(&engine.conn, o)?.is_none() {
                return Err(ApiError::validation(format!("Owner not found: {o}")));
            }
            Some(o.to_string())
        }
        None => None,
    };
    let owner_group = p_opt_str(params, "ownerGroup").map(|s| s.to_string());
    let site = p_opt_str(params, "site").map(|s| s.to_string());
    let serial_number = p_opt_str(params, "serialNumber").map(|s| s.to_string());
    let asset_tag = p_opt_str(params, "assetTag").map(|s| s.to_string());
    let discovery_source = p_opt_str(params, "discoverySource").map(|s| s.to_string());
    let management_ip = attributes
        .get("managementIp")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    // Hard duplicates are refused at creation (CMDB model §6.2).
    if let Some(dup) = hard_duplicate(
        &engine.conn,
        &ci_class,
        &serial_number,
        &asset_tag,
        &management_ip,
        None,
    )? {
        return Err(ApiError::new(
            crate::error::ErrorCode::Conflict,
            format!("Duplicate CI: an existing CI ({dup}) already holds this serial number, asset tag, or management IP for this class"),
        ));
    }
    let ctx_username = ctx.username.clone();
    let class_version = class.version;
    let id = in_tx(engine, |engine| {
        let id = crypto::new_uuid();
        let number = next_number(&engine.conn, "itsm_seq_ci", "CI")?;
        engine
            .conn
            .execute(
                "INSERT INTO itsm_cmdb_cis(id, number, version, ci_class, ci_class_version, name, display_name, description, attributes_json, status, operational_state, criticality, owner_id, owner_group, site, serial_number, asset_tag, discovery_source, confidence, lifecycle_state, source, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, 'unverified', 'proposed', 'api', 'molecule', '', 'molecule', ?18, ?19, ?18, ?19)",
                params![
                    id,
                    number,
                    ci_class,
                    class_version,
                    name,
                    display_name,
                    description,
                    attributes.to_string(),
                    status,
                    operational_state,
                    criticality,
                    owner_id,
                    owner_group,
                    site,
                    serial_number,
                    asset_tag,
                    discovery_source,
                    ctx_username,
                    now_str(),
                ],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "cmdb-ci",
            "itsm.cmdb.ci.created",
            &id,
            &ctx,
            params,
            json!({"number": number, "ciClass": ci_class, "status": status}),
        )?;
        Ok(id)
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.cmdb.createCi",
        &id,
        "success",
        &ci_class,
    );
    let row = load_ci(&engine.conn, &id, false)?;
    ci_json(engine, &row)
}

pub fn get_ci(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.cmdb.getCi", Some(PERM_CMDB_READ))?;
    let row = load_ci(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        p_bool(params, "includeDeleted", false),
    )?;
    ci_json(engine, &row)
}

pub fn list_cis(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.cmdb.listCis", Some(PERM_CMDB_READ))?;
    let mut sql = format!("SELECT {CI_COLS} FROM itsm_cmdb_cis WHERE deleted_at IS NULL");
    let mut args: Vec<String> = Vec::new();
    if let Some(c) = p_opt_str(params, "ciClass") {
        sql.push_str(" AND ci_class = ?");
        args.push(c.to_string());
    }
    if let Some(s) = p_opt_str(params, "lifecycleState") {
        if !CMDB_LIFECYCLE_STATES.contains(&s) {
            return Err(ApiError::validation(format!("Unknown lifecycleState: {s}")));
        }
        sql.push_str(" AND lifecycle_state = ?");
        args.push(s.to_string());
    }
    if let Some(s) = p_opt_str(params, "status") {
        sql.push_str(" AND status = ?");
        args.push(s.to_string());
    }
    if let Some(s) = p_opt_str(params, "criticality") {
        sql.push_str(" AND criticality = ?");
        args.push(s.to_string());
    }
    if let Some(s) = p_opt_str(params, "site") {
        sql.push_str(" AND site = ?");
        args.push(s.to_string());
    }
    if let Some(o) = p_opt_str(params, "ownerId") {
        sql.push_str(" AND owner_id = ?");
        args.push(o.to_string());
    }
    if let Some(q) = p_opt_str(params, "query") {
        sql.push_str(" AND (name LIKE ? OR serial_number LIKE ? OR asset_tag LIKE ?)");
        let pat = format!("%{q}%");
        args.push(pat.clone());
        args.push(pat.clone());
        args.push(pat);
    }
    sql.push_str(" ORDER BY ci_class ASC, name ASC LIMIT 200");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), CiRow::from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let r = row.map_err(ApiError::from)?;
        out.push(ci_json(engine, &r)?);
    }
    Ok(Value::Array(out))
}

fn load_ci_for_write(
    engine: &Engine,
    params: &Value,
    method: &str,
) -> Result<(SessionCtx, CiRow), ApiError> {
    let ctx = engine.require_session(params, method, Some(PERM_CMDB_WRITE))?;
    let row = load_ci(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    check_owned(&row.ownership, &row.number, "CI")?;
    Ok((ctx, row))
}

pub fn update_ci(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_ci_for_write(engine, params, "itsm.cmdb.updateCi")?;
    check_version_generic(&engine.conn, "itsm_cmdb_cis", &row.id, params, "CI")?;
    if params.get("ciClass").is_some() {
        return Err(ApiError::validation(
            "ciClass is immutable after creation (reclassification is a new CI + a superseded link, not an in-place class change)"
        ));
    }
    let schema = class_attribute_schema(&engine.conn, &row.ci_class)?;
    let attributes = match params.get("attributes") {
        Some(v) => Some(validate_answers(&engine.conn, &schema, v, "attributes")?),
        None => None,
    };
    let name = match p_opt_str(params, "name") {
        Some(n) => Some(valid_text(n, "name", 200)?),
        None => None,
    };
    let status = match p_opt_str(params, "status") {
        Some(s) => {
            if !CMDB_STATUSES.contains(&s) {
                return Err(ApiError::validation(format!("Unknown status: {s}")));
            }
            Some(s.to_string())
        }
        None => None,
    };
    let criticality = match p_opt_str(params, "criticality") {
        Some(c) => {
            if !CMDB_CRITICALITIES.contains(&c) {
                return Err(ApiError::validation(format!("Unknown criticality: {c}")));
            }
            Some(c.to_string())
        }
        None => None,
    };
    let serial_number = p_nullable_str(params, "serialNumber")?;
    let asset_tag = p_nullable_str(params, "assetTag")?;
    let site = p_nullable_str(params, "site")?;
    let owner_id = match p_nullable_str(params, "ownerId")? {
        Some(Some(o)) => {
            if user_lookup(&engine.conn, &o)?.is_none() {
                return Err(ApiError::validation(format!("Owner not found: {o}")));
            }
            Some(Some(o))
        }
        other => other,
    };
    // Hard-duplicate re-check when identity fields change.
    let new_serial = serial_number
        .clone()
        .unwrap_or_else(|| row.serial_number.clone());
    let new_asset = asset_tag.clone().unwrap_or_else(|| row.asset_tag.clone());
    let new_ip = attributes
        .as_ref()
        .and_then(|a| a.get("managementIp"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            serde_json::from_str::<Value>(&row.attributes_json)
                .ok()
                .and_then(|v| {
                    v.get("managementIp")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string())
                })
        });
    if let Some(dup) = hard_duplicate(
        &engine.conn,
        &row.ci_class,
        &new_serial,
        &new_asset,
        &new_ip,
        Some(&row.id),
    )? {
        return Err(ApiError::new(
            crate::error::ErrorCode::Conflict,
            format!("Duplicate CI: an existing CI ({dup}) already holds this serial number, asset tag, or management IP for this class"),
        ));
    }
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        if let Some(n) = &name {
            conn.execute(
                "UPDATE itsm_cmdb_cis SET name = ?1 WHERE id = ?2",
                params![n, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(a) = &attributes {
            conn.execute(
                "UPDATE itsm_cmdb_cis SET attributes_json = ?1, last_verified_at = ?2 WHERE id = ?3",
                params![a.to_string(), now_str(), row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(s) = &status {
            conn.execute(
                "UPDATE itsm_cmdb_cis SET status = ?1 WHERE id = ?2",
                params![s, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(c) = &criticality {
            conn.execute(
                "UPDATE itsm_cmdb_cis SET criticality = ?1 WHERE id = ?2",
                params![c, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &serial_number {
            conn.execute(
                "UPDATE itsm_cmdb_cis SET serial_number = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &asset_tag {
            conn.execute(
                "UPDATE itsm_cmdb_cis SET asset_tag = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &site {
            conn.execute(
                "UPDATE itsm_cmdb_cis SET site = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(v) = &owner_id {
            conn.execute(
                "UPDATE itsm_cmdb_cis SET owner_id = ?1 WHERE id = ?2",
                params![v, row_id],
            )
            .map_err(ApiError::from)?;
        }
        conn.execute(
            "UPDATE itsm_cmdb_cis SET version = version + 1, updated_by = ?1, updated_at = ?2 WHERE id = ?3",
            params![ctx_username, now_str(), row_id],
        )
        .map_err(ApiError::from)?;
        enqueue(
            conn,
            "cmdb-ci",
            "itsm.cmdb.ci.updated",
            &row_id,
            &ctx,
            params,
            json!({"number": row_number}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.cmdb.updateCi",
        &row.id,
        "success",
        "",
    );
    let row = load_ci(&engine.conn, &row.id, false)?;
    ci_json(engine, &row)
}

fn ci_open_references(conn: &Connection, ci_id: &str) -> Result<Vec<String>, ApiError> {
    let mut refs = Vec::new();
    let incs: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT number FROM itsm_incidents WHERE configuration_item_id = ?1 AND deleted_at IS NULL AND lifecycle_state NOT IN ('closed', 'cancelled')")
            .map_err(ApiError::from)?;
        let rows = stmt
            .query_map(params![ci_id], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        let mut v = Vec::new();
        for r in rows {
            v.push(r.map_err(ApiError::from)?);
        }
        v
    };
    for n in incs {
        refs.push(format!("incident {n}"));
    }
    let probs: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT number FROM itsm_problems WHERE ci_ids_json LIKE ?1 AND deleted_at IS NULL AND lifecycle_state NOT IN ('closed', 'cancelled')")
            .map_err(ApiError::from)?;
        let pat = format!("%{ci_id}%");
        let rows = stmt
            .query_map(params![pat], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        let mut v = Vec::new();
        for r in rows {
            v.push(r.map_err(ApiError::from)?);
        }
        v
    };
    for n in probs {
        refs.push(format!("problem {n}"));
    }
    let chgs: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT number FROM itsm_changes WHERE configuration_item_ids_json LIKE ?1 AND deleted_at IS NULL AND lifecycle_state NOT IN ('closed', 'cancelled', 'rejected')")
            .map_err(ApiError::from)?;
        let pat = format!("%{ci_id}%");
        let rows = stmt
            .query_map(params![pat], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        let mut v = Vec::new();
        for r in rows {
            v.push(r.map_err(ApiError::from)?);
        }
        v
    };
    for n in chgs {
        refs.push(format!("change {n}"));
    }
    Ok(refs)
}

pub fn transition_ci(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (ctx, row) = load_ci_for_write(engine, params, "itsm.cmdb.transitionCi")?;
    check_version_generic(&engine.conn, "itsm_cmdb_cis", &row.id, params, "CI")?;
    let to = p_str(params, "toState")?.to_string();
    if !CMDB_LIFECYCLE_STATES.contains(&to.as_str()) {
        return Err(ApiError::validation(format!("Unknown toState: {to}")));
    }
    let from = row.lifecycle_state.clone();
    let legal: &[&str] = match from.as_str() {
        "proposed" => &["active", "cancelled"],
        "active" => &["maintenance", "decommissioned", "superseded"],
        "maintenance" => &["active", "decommissioned"],
        "decommissioned" => &[],
        "superseded" => &[],
        "cancelled" => &[],
        _ => &[],
    };
    if !legal.contains(&to.as_str()) {
        return Err(ApiError::validation(format!(
            "CI {} is '{}'; illegal transition to '{}' (legal next: {})",
            row.number,
            from,
            to,
            legal.join(", ")
        )));
    }
    let reason = p_opt_str(params, "reason").map(|s| s.to_string());
    if (to == "maintenance" || to == "decommissioned" || to == "cancelled")
        && reason.as_deref().unwrap_or("").trim().is_empty()
    {
        return Err(ApiError::validation(format!(
            "Transition to '{to}' requires a reason"
        )));
    }
    if to == "active" && from == "proposed" {
        if row.owner_id.is_none() && row.owner_group.is_none() {
            return Err(ApiError::validation(
                "Activating a CI requires an owner (ownerId or ownerGroup)",
            ));
        }
        let schema = class_attribute_schema(&engine.conn, &row.ci_class)?;
        let attrs: Value = serde_json::from_str(&row.attributes_json).unwrap_or(json!({}));
        for field in &schema {
            let required = field
                .get("required")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let key = field.get("key").and_then(|v| v.as_str()).unwrap_or("");
            if required && attrs.get(key).is_none() {
                return Err(ApiError::validation(format!(
                    "Activating a CI requires the class-required attribute '{key}'"
                )));
            }
        }
    }
    if to == "active" && from == "maintenance" {
        let status = p_opt_str(params, "status").unwrap_or("");
        if status.is_empty() {
            return Err(ApiError::validation(
                "Returning a CI from maintenance requires a re-confirmed status (pass status: operational/degraded/down)"
            ));
        }
        if !CMDB_STATUSES.contains(&status) {
            return Err(ApiError::validation(format!("Unknown status: {status}")));
        }
    }
    if to == "decommissioned" {
        let refs = ci_open_references(&engine.conn, &row.id)?;
        if !refs.is_empty() && !p_bool(params, "confirmImpact", false) {
            return Err(ApiError::validation(format!(
                "CI {} is still referenced by open records ({}); pass confirmImpact: true to decommission anyway",
                row.number,
                refs.join(", ")
            )));
        }
    }
    let superseded_by = if to == "superseded" {
        let target = p_str(params, "supersededById")?.to_string();
        let target_row = load_ci(&engine.conn, &target, false)?;
        if !["active", "proposed"].contains(&target_row.lifecycle_state.as_str()) {
            return Err(ApiError::validation(format!(
                "The superseding CI must itself be active or proposed; {} is '{}'",
                target_row.number, target_row.lifecycle_state
            )));
        }
        Some(target_row.id)
    } else {
        None
    };
    let row_id = row.id.clone();
    let row_number = row.number.clone();
    let ctx_username = ctx.username.clone();
    let new_status = match to.as_str() {
        "decommissioned" => Some("decommissioned".to_string()),
        "maintenance" => Some("maintenance".to_string()),
        "active" if from == "maintenance" => {
            Some(p_opt_str(params, "status").unwrap_or("unknown").to_string())
        }
        _ => None,
    };
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        conn.execute(
            "UPDATE itsm_cmdb_cis SET lifecycle_state = ?1, superseded_by_id = COALESCE(?2, superseded_by_id), status = COALESCE(?3, status), version = version + 1, updated_by = ?4, updated_at = ?5 WHERE id = ?6",
            params![to, superseded_by, new_status, ctx_username, now_str(), row_id],
        )
        .map_err(ApiError::from)?;
        let event = if to == "decommissioned" {
            "itsm.cmdb.ci.retired"
        } else {
            "itsm.cmdb.ci.updated"
        };
        enqueue(
            conn,
            "cmdb-ci",
            event,
            &row_id,
            &ctx,
            params,
            json!({"number": row_number, "fromState": from, "toState": to}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        &format!("itsm.cmdb.transitionCi.{to}"),
        &row.id,
        "success",
        &from,
    );
    let row = load_ci(&engine.conn, &row.id, false)?;
    ci_json(engine, &row)
}

pub fn delete_ci(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.cmdb.deleteCi", Some(PERM_RECORD_DELETE))?;
    let row = load_ci(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    // Deletion is refused while a depends-on relationship with
    // dependents exists, unless the operator confirms the impact
    // (CMDB model §4.2) — the dependents are named in the refusal.
    let dependents: Vec<String> = {
        let mut stmt = engine
            .conn
            .prepare("SELECT from_ci_id FROM itsm_cmdb_rels WHERE to_ci_id = ?1 AND rel_type = 'depends-on'")
            .map_err(ApiError::from)?;
        let rows = stmt
            .query_map(params![row.id], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        let mut v = Vec::new();
        for r in rows {
            v.push(r.map_err(ApiError::from)?);
        }
        v
    };
    if !dependents.is_empty() && !p_bool(params, "confirmImpact", false) {
        let names: Vec<String> = dependents
            .iter()
            .filter_map(|id| load_ci(&engine.conn, id, false).ok().map(|c| c.number))
            .collect();
        return Err(ApiError::validation(format!(
            "CI {} has dependents via depends-on ({}); pass confirmImpact: true to delete anyway",
            row.number,
            names.join(", ")
        )));
    }
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let row_id = row.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_cmdb_cis SET deleted_at = ?1, deleted_by = ?2 WHERE id = ?3",
                params![now_str(), ctx_username, row_id],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "cmdb-ci",
            "itsm.cmdb.ci_deleted",
            &row_id,
            &ctx,
            params,
            json!({"number": row.number, "reason": reason}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.cmdb.deleteCi",
        &row.id,
        "success",
        &reason,
    );
    Ok(json!({"id": row.id, "number": row.number, "deleted": true}))
}

// --- Relationships ---

fn canonical_rel_ends(rel_type: &str, from: &str, to: &str) -> (String, String) {
    // Symmetric types are stored once, in canonical (sorted) order.
    if rel_type == "connected-to" && from > to {
        (to.to_string(), from.to_string())
    } else {
        (from.to_string(), to.to_string())
    }
}

fn would_create_cycle(
    conn: &Connection,
    rel_type: &str,
    from: &str,
    to: &str,
) -> Result<bool, ApiError> {
    // Acyclic types: depends-on, hosted-on (located-in is deferred).
    // A cycle exists when `to` can already reach `from`.
    if rel_type != "depends-on" && rel_type != "hosted-on" {
        return Ok(false);
    }
    let closure = ci_dependency_closure(conn, &[to.to_string()], 10)?;
    Ok(closure.contains(from))
}

pub fn add_relationship(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.cmdb.addRelationship", Some(PERM_CMDB_WRITE))?;
    let rel_type = p_str(params, "type")?.to_string();
    if !CMDB_REL_TYPES.contains(&rel_type.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown relationship type '{rel_type}' (Step 4 stores only: {}; runs is an inverse view, located-in/managed-by/provides/uses/redundant-with are deferred)",
            CMDB_REL_TYPES.join(", ")
        )));
    }
    let from_id = p_str(params, "fromCiId")?.to_string();
    let to_id = p_str(params, "toCiId")?.to_string();
    if from_id == to_id {
        return Err(ApiError::validation("A CI cannot relate to itself"));
    }
    let from = load_ci(&engine.conn, &from_id, false)?;
    let to = load_ci(&engine.conn, &to_id, false)?;
    // Typed endpoints: both classes must allow this relationship type.
    for (label, class_name) in [("from", &from.ci_class), ("to", &to.ci_class)] {
        let class = load_cmdb_class(&engine.conn, class_name)?;
        let allowed: Vec<String> =
            serde_json::from_str(&class.allowed_relationships_json).unwrap_or_default();
        if !allowed.iter().any(|t| t == &rel_type) {
            return Err(ApiError::validation(format!(
                "CI class '{class_name}' ({label} end) does not allow '{rel_type}' relationships"
            )));
        }
    }
    // hosted-on is many-to-one: a guest has exactly one host.
    if rel_type == "hosted-on" {
        let existing: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_cmdb_rels WHERE from_ci_id = ?1 AND rel_type = 'hosted-on'",
                params![from.id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if existing > 0 {
            return Err(ApiError::validation(format!(
                "CI {} already has a host (hosted-on is many-to-one); remove the existing host relationship first",
                from.number
            )));
        }
    }
    if would_create_cycle(&engine.conn, &rel_type, &from.id, &to.id)? {
        return Err(ApiError::validation(format!(
            "Relationship '{rel_type}' from {} to {} would create a cycle and is refused",
            from.number, to.number
        )));
    }
    let (store_from, store_to) = canonical_rel_ends(&rel_type, &from.id, &to.id);
    let attributes = match params.get("attributes") {
        Some(v) => {
            let obj = v
                .as_object()
                .ok_or_else(|| ApiError::validation("attributes must be an object"))?;
            let mut out = Map::new();
            for (k, val) in obj {
                out.insert(k.clone(), val.clone());
            }
            Value::Object(out)
        }
        None => json!({}),
    };
    let id = crypto::new_uuid();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO itsm_cmdb_rels(id, rel_type, from_ci_id, to_ci_id, attributes_json, version, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?7, ?6, ?7)",
                params![id, rel_type, store_from, store_to, attributes.to_string(), ctx_username, now_str()],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "cmdb-relationship",
            "itsm.cmdb.relationship.created",
            &id,
            &ctx,
            params,
            json!({"fromCiId": store_from, "toCiId": store_to, "type": rel_type}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.cmdb.addRelationship",
        &id,
        "success",
        &rel_type,
    );
    Ok(json!({
        "id": id, "type": rel_type, "fromCiId": store_from, "toCiId": store_to,
        "attributes": attributes, "createdBy": ctx_username,
    }))
}

pub fn remove_relationship(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.cmdb.removeRelationship",
        Some(PERM_CMDB_WRITE),
    )?;
    let rel_id = p_str(params, "id")?.to_string();
    let (rel_type, from, to): (String, String, String) = engine
        .conn
        .query_row(
            "SELECT rel_type, from_ci_id, to_ci_id FROM itsm_cmdb_rels WHERE id = ?1",
            params![rel_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Relationship not found: {rel_id}")))?;
    in_tx(engine, |engine| {
        engine
            .conn
            .execute("DELETE FROM itsm_cmdb_rels WHERE id = ?1", params![rel_id])
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "cmdb-relationship",
            "itsm.cmdb.relationship.deleted",
            &rel_id,
            &ctx,
            params,
            json!({"fromCiId": from, "toCiId": to, "type": rel_type}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.cmdb.removeRelationship",
        &rel_id,
        "success",
        &rel_type,
    );
    Ok(json!({"id": rel_id, "deleted": true}))
}

pub fn list_relationships(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx =
        engine.require_session(params, "itsm.cmdb.listRelationships", Some(PERM_CMDB_READ))?;
    let ci_id = p_opt_str(params, "ciId");
    let rel_type = p_opt_str(params, "type");
    let mut sql = "SELECT id, rel_type, from_ci_id, to_ci_id, attributes_json, created_by, created_at FROM itsm_cmdb_rels WHERE 1=1".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(ci) = ci_id {
        let row = load_ci(&engine.conn, ci, false)?;
        sql.push_str(" AND (from_ci_id = ? OR to_ci_id = ?)");
        args.push(row.id.clone());
        args.push(row.id);
    }
    if let Some(t) = rel_type {
        sql.push_str(" AND rel_type = ?");
        args.push(t.to_string());
    }
    sql.push_str(" ORDER BY created_at ASC LIMIT 500");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, t, from, to, attrs, by, at) = row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "type": t, "fromCiId": from, "toCiId": to,
            "attributes": serde_json::from_str::<Value>(&attrs).unwrap_or(json!({})),
            "createdBy": by, "createdAt": at,
        }));
    }
    Ok(Value::Array(out))
}

/// Bounded BFS topology: returns the subgraph reachable from a CI.
/// `direction`: upstream (what this CI depends on), downstream (what
/// depends on this CI), both. `runs` edges are the derived inverse
/// view of `hosted-on`. A traversal that hits the depth cap is
/// labelled partial, never silently truncated.
pub fn cmdb_topology(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.cmdb.topology", Some(PERM_CMDB_READ))?;
    let start = load_ci(&engine.conn, p_str(params, "ciId")?, false)?;
    let direction = p_opt_str(params, "direction").unwrap_or("both");
    if !["upstream", "downstream", "both"].contains(&direction) {
        return Err(ApiError::validation(format!(
            "Unknown direction: {direction}"
        )));
    }
    let depth = p_opt_i64(params, "depth").unwrap_or(3);
    if !(1..=10).contains(&depth) {
        return Err(ApiError::validation("depth must be 1-10 (default 3)"));
    }
    let rel_types: HashSet<String> = match params.get("types") {
        Some(v) => {
            let arr = v
                .as_array()
                .ok_or_else(|| ApiError::validation("types must be an array"))?;
            let mut set = HashSet::new();
            for t in arr {
                let s = t
                    .as_str()
                    .ok_or_else(|| ApiError::validation("types must be strings"))?;
                if !CMDB_REL_TYPES.contains(&s) && s != "runs" {
                    return Err(ApiError::validation(format!(
                        "Unknown relationship type: {s}"
                    )));
                }
                set.insert(s.to_string());
            }
            set
        }
        None => CMDB_REL_TYPES.iter().map(|s| s.to_string()).collect(),
    };
    let mut nodes: HashMap<String, Value> = HashMap::new();
    let mut edges: Vec<Value> = Vec::new();
    let mut seen_edges: HashSet<String> = HashSet::new();
    let mut partial = false;
    nodes.insert(
        start.id.clone(),
        json!({"id": start.id, "number": start.number, "ciClass": start.ci_class, "name": start.name, "status": start.status, "criticality": start.criticality, "lifecycleState": start.lifecycle_state}),
    );
    let mut frontier = vec![start.id.clone()];
    for _ in 0..depth {
        if frontier.is_empty() {
            break;
        }
        let mut next: Vec<String> = Vec::new();
        for ci in &frontier {
            let rels = ci_relationships(&engine.conn, ci)?;
            for rel in rels {
                let t = rel.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let from = rel.get("fromCiId").and_then(|v| v.as_str()).unwrap_or("");
                let to = rel.get("toCiId").and_then(|v| v.as_str()).unwrap_or("");
                // Direction filter, from this node's point of view.
                let is_outgoing = from == ci;
                let follows = match (t, direction) {
                    ("depends-on", "upstream") => is_outgoing,
                    ("depends-on", "downstream") => !is_outgoing,
                    ("depends-on", "both") => true,
                    ("hosted-on", "upstream") => is_outgoing,
                    ("hosted-on", "downstream") => !is_outgoing,
                    ("hosted-on", "both") => true,
                    ("connected-to", _) => true,
                    ("member-of", "upstream") => is_outgoing,
                    ("member-of", "downstream") => !is_outgoing,
                    ("member-of", "both") => true,
                    _ => false,
                };
                if !follows {
                    continue;
                }
                let edge_key = format!("{t}:{from}:{to}");
                if seen_edges.insert(edge_key) {
                    // `runs` is the inverse view of hosted-on: when
                    // traversing hosted-on backwards (host -> guest),
                    // report the edge as runs as well.
                    let mut edge_types = vec![t.to_string()];
                    if t == "hosted-on" && !is_outgoing && rel_types.contains("runs") {
                        edge_types.push("runs".to_string());
                    }
                    for et in edge_types {
                        if !rel_types.contains(&et) {
                            continue;
                        }
                        edges.push(json!({"fromCiId": from, "toCiId": to, "type": et}));
                    }
                }
                let other = if is_outgoing { to } else { from };
                if !nodes.contains_key(other) {
                    let other_row = load_ci(&engine.conn, other, false)?;
                    nodes.insert(
                        other.to_string(),
                        json!({"id": other_row.id, "number": other_row.number, "ciClass": other_row.ci_class, "name": other_row.name, "status": other_row.status, "criticality": other_row.criticality, "lifecycleState": other_row.lifecycle_state}),
                    );
                    next.push(other.to_string());
                }
            }
        }
        frontier = next;
    }
    // The cap stopped us with nodes still to expand: the result is
    // partial only when some frontier node actually has a followable
    // relationship to a node we have NOT included (a frontier of
    // leaf nodes is complete, not partial).
    for ci in &frontier {
        let rels = ci_relationships(&engine.conn, ci)?;
        for rel in rels {
            let t = rel.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let from = rel.get("fromCiId").and_then(|v| v.as_str()).unwrap_or("");
            let to = rel.get("toCiId").and_then(|v| v.as_str()).unwrap_or("");
            let is_outgoing = from == ci;
            let follows = match (t, direction) {
                ("depends-on", "upstream") => is_outgoing,
                ("depends-on", "downstream") => !is_outgoing,
                ("depends-on", "both") => true,
                ("hosted-on", "upstream") => is_outgoing,
                ("hosted-on", "downstream") => !is_outgoing,
                ("hosted-on", "both") => true,
                ("connected-to", _) => true,
                ("member-of", "upstream") => is_outgoing,
                ("member-of", "downstream") => !is_outgoing,
                ("member-of", "both") => true,
                _ => false,
            };
            if !follows {
                continue;
            }
            let other = if is_outgoing { to } else { from };
            if !nodes.contains_key(other) {
                partial = true;
                break;
            }
        }
        if partial {
            break;
        }
    }
    let mut node_list: Vec<Value> = nodes.into_values().collect();
    node_list.sort_by(|a, b| {
        a.get("number")
            .and_then(|v| v.as_str())
            .cmp(&b.get("number").and_then(|v| v.as_str()))
    });
    Ok(json!({
        "ciId": start.id, "number": start.number, "direction": direction,
        "depth": depth, "partial": partial,
        "traversedTypes": rel_types.into_iter().collect::<Vec<_>>(),
        "nodes": node_list, "edges": edges,
    }))
}

/// Blast radius: the transitive downstream dependents of a CI
/// (depends-on / hosted-on only), with a stated depth and rule.
pub fn cmdb_blast_radius(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.cmdb.blastRadius", Some(PERM_CMDB_READ))?;
    let start = load_ci(&engine.conn, p_str(params, "ciId")?, false)?;
    let depth = p_opt_i64(params, "depth").unwrap_or(10);
    if !(1..=10).contains(&depth) {
        return Err(ApiError::validation("depth must be 1-10 (default 10)"));
    }
    // Downstream = inverse direction: walk depends-on/hosted-on edges
    // backwards from the start CI.
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(start.id.clone());
    let mut frontier = vec![start.id.clone()];
    let mut partial = false;
    for _ in 0..depth {
        if frontier.is_empty() {
            break;
        }
        let mut next: Vec<String> = Vec::new();
        for ci in &frontier {
            let mut stmt = engine
                .conn
                .prepare("SELECT from_ci_id FROM itsm_cmdb_rels WHERE to_ci_id = ?1 AND rel_type IN ('depends-on', 'hosted-on')")
                .map_err(ApiError::from)?;
            let rows = stmt
                .query_map(params![ci], |r| r.get::<_, String>(0))
                .map_err(ApiError::from)?;
            for row in rows {
                let other = row.map_err(ApiError::from)?;
                if seen.insert(other.clone()) {
                    next.push(other);
                }
            }
        }
        frontier = next;
    }
    // Partial only when a frontier node actually has a further
    // downstream dependent we have NOT included (a frontier of
    // leaf nodes is complete, not partial).
    for ci in &frontier {
        let mut stmt = engine
            .conn
            .prepare("SELECT from_ci_id FROM itsm_cmdb_rels WHERE to_ci_id = ?1 AND rel_type IN ('depends-on', 'hosted-on')")
            .map_err(ApiError::from)?;
        let rows = stmt
            .query_map(params![ci], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        for row in rows {
            let other = row.map_err(ApiError::from)?;
            if !seen.contains(&other) {
                partial = true;
                break;
            }
        }
        if partial {
            break;
        }
    }
    seen.remove(&start.id);
    let mut affected: Vec<Value> = Vec::new();
    for id in &seen {
        let row = load_ci(&engine.conn, id, false)?;
        affected.push(json!({"id": row.id, "number": row.number, "ciClass": row.ci_class, "name": row.name, "status": row.status, "criticality": row.criticality}));
    }
    affected.sort_by(|a, b| {
        a.get("number")
            .and_then(|v| v.as_str())
            .cmp(&b.get("number").and_then(|v| v.as_str()))
    });
    Ok(json!({
        "ciId": start.id, "number": start.number,
        "rule": "transitive depends-on/hosted-on downstream only",
        "depth": depth, "partial": partial,
        "affectedCount": affected.len(), "affected": affected,
    }))
}

/// Soft-duplicate candidates for review (CMDB model §6.2): exact
/// identity rules only — no fuzzy matching in Step 4.
pub fn find_cmdb_duplicates(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.cmdb.findDuplicates", Some(PERM_CMDB_READ))?;
    let row = load_ci(&engine.conn, p_str(params, "ciId")?, false)?;
    let attrs: Value = serde_json::from_str(&row.attributes_json).unwrap_or(json!({}));
    let mgmt_ip = attrs
        .get("managementIp")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let mut candidates: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut check =
        |conn: &Connection, rule: &str, sql: &str, args: Vec<String>| -> Result<(), ApiError> {
            let mut stmt = conn.prepare(sql).map_err(ApiError::from)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(args.iter()), |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(ApiError::from)?;
            for r in rows {
                let (id, number) = r.map_err(ApiError::from)?;
                if id == row.id || !seen.insert(id.clone()) {
                    continue;
                }
                candidates.push(json!({"ciId": id, "number": number, "matchRule": rule}));
            }
            Ok(())
        };
    if let Some(serial) = &row.serial_number {
        check(
            &engine.conn,
            "serial+class",
            "SELECT id, number FROM itsm_cmdb_cis WHERE ci_class = ?1 AND serial_number = ?2 AND deleted_at IS NULL",
            vec![row.ci_class.clone(), serial.clone()],
        )?;
    }
    if let Some(tag) = &row.asset_tag {
        check(
            &engine.conn,
            "asset-tag",
            "SELECT id, number FROM itsm_cmdb_cis WHERE asset_tag = ?1 AND deleted_at IS NULL",
            vec![tag.clone()],
        )?;
    }
    if let Some(ip) = &mgmt_ip {
        check(
            &engine.conn,
            "management-ip+class",
            "SELECT id, number FROM itsm_cmdb_cis WHERE ci_class = ?1 AND json_extract(attributes_json, '$.managementIp') = ?2 AND deleted_at IS NULL",
            vec![row.ci_class.clone(), ip.clone()],
        )?;
    }
    if let Some(site) = &row.site {
        check(
            &engine.conn,
            "name+site+class",
            "SELECT id, number FROM itsm_cmdb_cis WHERE ci_class = ?1 AND name = ?2 AND site = ?3 AND deleted_at IS NULL",
            vec![row.ci_class.clone(), row.name.clone(), site.clone()],
        )?;
    }
    Ok(json!({"ciId": row.id, "number": row.number, "candidates": candidates}))
}

/// Merge two CIs: the loser is superseded by the winner; the loser's
/// relationships and ITSM links move to the winner; the loser's
/// history is preserved via the supersession link, never destroyed.
pub fn merge_cis(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.cmdb.mergeCis", Some(PERM_CMDB_WRITE))?;
    let winner = load_ci(&engine.conn, p_str(params, "winnerCiId")?, false)?;
    let loser = load_ci(&engine.conn, p_str(params, "loserCiId")?, false)?;
    if winner.id == loser.id {
        return Err(ApiError::validation(
            "Winner and loser must be different CIs",
        ));
    }
    if winner.ci_class != loser.ci_class {
        return Err(ApiError::validation(format!(
            "Merging requires the same class (winner is '{}', loser is '{}')",
            winner.ci_class, loser.ci_class
        )));
    }
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let winner_id = winner.id.clone();
    let loser_id = loser.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        // Move relationships (skip ones that would duplicate the
        // winner's existing relationships).
        let rels: Vec<(String, String, String, String)> = {
            let mut stmt = conn
                .prepare("SELECT id, rel_type, from_ci_id, to_ci_id FROM itsm_cmdb_rels WHERE from_ci_id = ?1 OR to_ci_id = ?1")
                .map_err(ApiError::from)?;
            let rows = stmt
                .query_map(params![loser_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })
                .map_err(ApiError::from)?;
            let mut v = Vec::new();
            for r in rows {
                v.push(r.map_err(ApiError::from)?);
            }
            v
        };
        for (rel_id, rel_type, from, to) in rels {
            let new_from = if from == loser_id {
                winner_id.clone()
            } else {
                from
            };
            let new_to = if to == loser_id {
                winner_id.clone()
            } else {
                to
            };
            if new_from == new_to {
                conn.execute("DELETE FROM itsm_cmdb_rels WHERE id = ?1", params![rel_id])
                    .map_err(ApiError::from)?;
                continue;
            }
            let clash: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM itsm_cmdb_rels WHERE rel_type = ?1 AND ((from_ci_id = ?2 AND to_ci_id = ?3) OR (from_ci_id = ?3 AND to_ci_id = ?2))",
                    params![rel_type, new_from, new_to],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            if clash > 0 {
                conn.execute("DELETE FROM itsm_cmdb_rels WHERE id = ?1", params![rel_id])
                    .map_err(ApiError::from)?;
            } else {
                conn.execute(
                    "UPDATE itsm_cmdb_rels SET from_ci_id = ?1, to_ci_id = ?2, updated_by = ?3, updated_at = ?4 WHERE id = ?5",
                    params![new_from, new_to, ctx_username, now_str(), rel_id],
                )
                .map_err(ApiError::from)?;
            }
        }
        // Move ITSM links: incidents carry a single CI column;
        // problems/requests keep CI ids in ci_ids_json; changes keep
        // them in configuration_item_ids_json.
        conn.execute(
            "UPDATE itsm_incidents SET configuration_item_id = ?1 WHERE configuration_item_id = ?2",
            params![winner_id, loser_id],
        )
        .map_err(ApiError::from)?;
        for (table, col) in [
            ("itsm_problems", "ci_ids_json"),
            ("itsm_requests", "ci_ids_json"),
            ("itsm_changes", "configuration_item_ids_json"),
        ] {
            let rows: Vec<(String, String)> = {
                let mut stmt = conn
                    .prepare(&format!(
                        "SELECT id, {col} FROM {table} WHERE {col} LIKE ?1"
                    ))
                    .map_err(ApiError::from)?;
                let pat = format!("%{loser_id}%");
                let q = stmt
                    .query_map(params![pat], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(ApiError::from)?;
                let mut v = Vec::new();
                for r in q {
                    v.push(r.map_err(ApiError::from)?);
                }
                v
            };
            for (id, list_json) in rows {
                let mut ids: Vec<String> = serde_json::from_str(&list_json).unwrap_or_default();
                ids.retain(|x| x != &loser_id);
                if !ids.contains(&winner_id) {
                    ids.push(winner_id.clone());
                }
                conn.execute(
                    &format!("UPDATE {table} SET {col} = ?1 WHERE id = ?2"),
                    params![to_json_array(&ids), id],
                )
                .map_err(ApiError::from)?;
            }
        }
        conn.execute(
            "UPDATE itsm_cmdb_cis SET lifecycle_state = 'superseded', superseded_by_id = ?1, version = version + 1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
            params![winner_id, ctx_username, now_str(), loser_id],
        )
        .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "cmdb-ci",
            "itsm.cmdb.ci.updated",
            &winner_id,
            &ctx,
            params,
            json!({"number": winner.number, "ciId": winner_id, "changedFields": ["mergedFrom"], "fromCiId": loser_id}),
        )?;
        enqueue(
            &engine.conn,
            "cmdb-ci",
            "itsm.cmdb.ci.updated",
            &loser_id,
            &ctx,
            params,
            json!({"number": loser.number, "ciId": loser_id, "toStatus": "superseded", "supersededBy": winner_id}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.cmdb.mergeCis",
        &loser.id,
        "success",
        &format!("merged into {} ({reason})", winner.number),
    );
    let row = load_ci(&engine.conn, &winner.id, false)?;
    ci_json(engine, &row)
}

/// Reconciliation candidate (CMDB model §6.1): match by identity
/// rules in order (externalId, serial+class, asset tag,
/// management IP+class, name+site+class). A match compares
/// attributes: agreements raise confidence; disagreements become
/// open conflict rows. NOTHING is silently overwritten.
pub fn reconcile_ci_candidate(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.cmdb.reconcileCandidate",
        Some(PERM_CMDB_WRITE),
    )?;
    let ci_class = p_str(params, "ciClass")?.to_string();
    let class = load_cmdb_class(&engine.conn, &ci_class)?;
    if class.abstract_class || !class.active {
        return Err(ApiError::validation(format!(
            "CI class '{ci_class}' cannot take reconciled CIs"
        )));
    }
    let name = valid_text(p_str(params, "name")?, "name", 200)?;
    let source = valid_text(p_str(params, "source")?, "source", 200)?;
    let external_id = p_opt_str(params, "externalId").map(|s| s.to_string());
    let serial_number = p_opt_str(params, "serialNumber").map(|s| s.to_string());
    let asset_tag = p_opt_str(params, "assetTag").map(|s| s.to_string());
    let site = p_opt_str(params, "site").map(|s| s.to_string());
    let schema = class_attribute_schema(&engine.conn, &ci_class)?;
    let attributes = match params.get("attributes") {
        Some(v) => validate_answers(&engine.conn, &schema, v, "attributes")?,
        None => json!({}),
    };
    let mgmt_ip = attributes
        .get("managementIp")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    // Match in identity-rule order.
    let mut matched: Option<CiRow> = None;
    let mut match_rule = "";
    if matched.is_none() {
        if let Some(ext) = &external_id {
            let row: Option<CiRow> = engine
                .conn
                .query_row(
                    &format!("SELECT {CI_COLS} FROM itsm_cmdb_cis WHERE external_id = ?1 AND deleted_at IS NULL"),
                    params![ext],
                    CiRow::from_row,
                )
                .optional()
                .map_err(ApiError::from)?;
            if row.is_some() {
                match_rule = "externalId";
                matched = row;
            }
        }
    }
    if matched.is_none() {
        if let Some(s) = &serial_number {
            let row: Option<CiRow> = engine
                .conn
                .query_row(
                    &format!("SELECT {CI_COLS} FROM itsm_cmdb_cis WHERE ci_class = ?1 AND serial_number = ?2 AND deleted_at IS NULL"),
                    params![ci_class, s],
                    CiRow::from_row,
                )
                .optional()
                .map_err(ApiError::from)?;
            if row.is_some() {
                match_rule = "serial+class";
                matched = row;
            }
        }
    }
    if matched.is_none() {
        if let Some(a) = &asset_tag {
            let row: Option<CiRow> = engine
                .conn
                .query_row(
                    &format!("SELECT {CI_COLS} FROM itsm_cmdb_cis WHERE asset_tag = ?1 AND deleted_at IS NULL"),
                    params![a],
                    CiRow::from_row,
                )
                .optional()
                .map_err(ApiError::from)?;
            if row.is_some() {
                match_rule = "asset-tag";
                matched = row;
            }
        }
    }
    if matched.is_none() {
        if let Some(ip) = &mgmt_ip {
            let row: Option<CiRow> = engine
                .conn
                .query_row(
                    &format!("SELECT {CI_COLS} FROM itsm_cmdb_cis WHERE ci_class = ?1 AND json_extract(attributes_json, '$.managementIp') = ?2 AND deleted_at IS NULL"),
                    params![ci_class, ip],
                    CiRow::from_row,
                )
                .optional()
                .map_err(ApiError::from)?;
            if row.is_some() {
                match_rule = "management-ip+class";
                matched = row;
            }
        }
    }
    if matched.is_none() {
        if let Some(s) = &site {
            let row: Option<CiRow> = engine
                .conn
                .query_row(
                    &format!("SELECT {CI_COLS} FROM itsm_cmdb_cis WHERE ci_class = ?1 AND name = ?2 AND site = ?3 AND deleted_at IS NULL"),
                    params![ci_class, name, s],
                    CiRow::from_row,
                )
                .optional()
                .map_err(ApiError::from)?;
            if row.is_some() {
                match_rule = "name+site+class";
                matched = row;
            }
        }
    }
    let ctx_username = ctx.username.clone();
    match matched {
        None => {
            // No match: create the CI as a single-source record.
            let create_params = json!({
                "sessionId": params.get("sessionId"),
                "ciClass": ci_class, "name": name, "site": site,
                "serialNumber": serial_number, "assetTag": asset_tag,
                "discoverySource": source, "attributes": attributes,
            });
            let created = create_ci(engine, &create_params)?;
            Ok(json!({
                "outcome": "created", "matchRule": Value::Null,
                "ci": created, "conflictsCreated": 0,
            }))
        }
        Some(existing) => {
            let existing_attrs: Value =
                serde_json::from_str(&existing.attributes_json).unwrap_or(json!({}));
            let new_attrs = attributes.as_object().cloned().unwrap_or_default();
            let mut conflicts = 0;
            let mut agreements = 0;
            let existing_id = existing.id.clone();
            let existing_number = existing.number.clone();
            in_tx(engine, |engine| {
                let conn = &engine.conn;
                for (key, new_val) in &new_attrs {
                    let old_val = existing_attrs.get(key);
                    match old_val {
                        Some(old) if old == new_val => {
                            agreements += 1;
                        }
                        Some(old) => {
                            // Disagreement: a conflict row, never an
                            // overwrite.
                            let open: i64 = conn
                                .query_row(
                                    "SELECT COUNT(*) FROM itsm_cmdb_recon_conflicts WHERE ci_id = ?1 AND attribute = ?2 AND state = 'open'",
                                    params![existing_id, key],
                                    |r| r.get(0),
                                )
                                .map_err(ApiError::from)?;
                            if open == 0 {
                                conn.execute(
                                    "INSERT INTO itsm_cmdb_recon_conflicts(id, ci_id, attribute, values_json, state, source, created_by, created_at) VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?7)",
                                    params![
                                        crypto::new_uuid(),
                                        existing_id,
                                        key,
                                        json!({"local": old, "incoming": new_val, "incomingSource": source}).to_string(),
                                        source,
                                        ctx_username,
                                        now_str(),
                                    ],
                                )
                                .map_err(ApiError::from)?;
                                conflicts += 1;
                            }
                        }
                        None => {
                            // The incoming source reports an attribute
                            // the local record lacks: a conflict row
                            // too (a missing value is not agreement).
                            let open: i64 = conn
                                .query_row(
                                    "SELECT COUNT(*) FROM itsm_cmdb_recon_conflicts WHERE ci_id = ?1 AND attribute = ?2 AND state = 'open'",
                                    params![existing_id, key],
                                    |r| r.get(0),
                                )
                                .map_err(ApiError::from)?;
                            if open == 0 {
                                conn.execute(
                                    "INSERT INTO itsm_cmdb_recon_conflicts(id, ci_id, attribute, values_json, state, source, created_by, created_at) VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?7)",
                                    params![
                                        crypto::new_uuid(),
                                        existing_id,
                                        key,
                                        json!({"local": Value::Null, "incoming": new_val, "incomingSource": source}).to_string(),
                                        source,
                                        ctx_username,
                                        now_str(),
                                    ],
                                )
                                .map_err(ApiError::from)?;
                                conflicts += 1;
                            }
                        }
                    }
                }
                // Confidence climbs one step per agreeing source along
                // CMDB_CONFIDENCES, and stops at multi-source:
                // 'verified' needs a human/operator confirmation on
                // top of agreement — reconciliation alone never
                // grants it (CMDB model §6.1 recommendation).
                if agreements > 0 {
                    let current = CMDB_CONFIDENCES
                        .iter()
                        .position(|c| *c == existing.confidence)
                        .unwrap_or(0);
                    let next = CMDB_CONFIDENCES
                        .get((current + 1).min(2))
                        .copied()
                        .unwrap_or("multi-source");
                    if next != existing.confidence {
                        conn.execute(
                            "UPDATE itsm_cmdb_cis SET confidence = ?1, last_verified_at = ?2 WHERE id = ?3",
                            params![next, now_str(), existing_id],
                        )
                        .map_err(ApiError::from)?;
                    }
                }
                enqueue(
                    conn,
                    "cmdb-ci",
                    "itsm.cmdb.reconciliation_completed",
                    &existing_id,
                    &ctx,
                    params,
                    json!({"number": existing_number, "matchRule": match_rule, "agreements": agreements, "conflicts": conflicts}),
                )?;
                Ok(())
            })?;
            audit(
                engine,
                &ctx.username,
                "itsm.cmdb.reconcileCandidate",
                &existing.id,
                "success",
                match_rule,
            );
            let row = load_ci(&engine.conn, &existing.id, false)?;
            let ci = ci_json(engine, &row)?;
            Ok(json!({
                "outcome": "matched", "matchRule": match_rule,
                "ci": ci, "agreements": agreements, "conflictsCreated": conflicts,
            }))
        }
    }
}

pub fn list_recon_conflicts(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx =
        engine.require_session(params, "itsm.cmdb.listReconConflicts", Some(PERM_CMDB_READ))?;
    let mut sql = "SELECT id, ci_id, attribute, values_json, state, resolution_json, source, created_by, created_at, resolved_by, resolved_at FROM itsm_cmdb_recon_conflicts WHERE 1=1".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(ci) = p_opt_str(params, "ciId") {
        sql.push_str(" AND ci_id = ?");
        args.push(ci.to_string());
    }
    if let Some(st) = p_opt_str(params, "state") {
        sql.push_str(" AND state = ?");
        args.push(st.to_string());
    }
    sql.push_str(" ORDER BY created_at DESC LIMIT 200");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, Option<String>>(9)?,
                r.get::<_, Option<String>>(10)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, ci_id, attr, values, state, resolution, source, by, at, rby, rat) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "ciId": ci_id, "attribute": attr,
            "values": serde_json::from_str::<Value>(&values).unwrap_or(json!({})),
            "state": state,
            "resolution": resolution.as_ref().and_then(|s| serde_json::from_str::<Value>(s).ok()),
            "source": source, "createdBy": by, "createdAt": at,
            "resolvedBy": rby, "resolvedAt": rat,
        }));
    }
    Ok(Value::Array(out))
}

pub fn resolve_recon_conflict(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.cmdb.resolveReconConflict",
        Some(PERM_CMDB_WRITE),
    )?;
    let conflict_id = p_str(params, "conflictId")?.to_string();
    let chosen_source = p_str(params, "chosenSource")?.to_string();
    if chosen_source != "local" && chosen_source != "incoming" {
        return Err(ApiError::validation(
            "chosenSource must be 'local' or 'incoming'",
        ));
    }
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let (ci_id, attribute, values_json): (String, String, String) = engine
        .conn
        .query_row(
            "SELECT ci_id, attribute, values_json FROM itsm_cmdb_recon_conflicts WHERE id = ?1 AND state = 'open'",
            params![conflict_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Open conflict not found: {conflict_id}")))?;
    let values: Value = serde_json::from_str(&values_json).unwrap_or(json!({}));
    let chosen_value = values.get(&chosen_source).cloned().unwrap_or(Value::Null);
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        if chosen_source == "incoming" && !chosen_value.is_null() {
            // Human decision: apply the incoming value to the CI.
            let row = load_ci(conn, &ci_id, false)?;
            let mut attrs: Map<String, Value> =
                serde_json::from_str(&row.attributes_json).unwrap_or_default();
            attrs.insert(attribute.clone(), chosen_value.clone());
            conn.execute(
                "UPDATE itsm_cmdb_cis SET attributes_json = ?1, last_verified_at = ?2, version = version + 1 WHERE id = ?3",
                params![Value::Object(attrs).to_string(), now_str(), ci_id],
            )
            .map_err(ApiError::from)?;
        }
        conn.execute(
            "UPDATE itsm_cmdb_recon_conflicts SET state = 'resolved', resolution_json = ?1, resolved_by = ?2, resolved_at = ?3 WHERE id = ?4",
            params![
                json!({"chosenSource": chosen_source, "chosenValue": chosen_value, "reason": reason}).to_string(),
                ctx_username,
                now_str(),
                conflict_id,
            ],
        )
        .map_err(ApiError::from)?;
        enqueue(
            conn,
            "cmdb-ci",
            "itsm.cmdb.ci_conflict_detected",
            &ci_id,
            &ctx,
            params,
            json!({"conflictId": conflict_id, "attribute": attribute, "resolution": chosen_source}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.cmdb.resolveReconConflict",
        &conflict_id,
        "success",
        &chosen_source,
    );
    Ok(json!({"id": conflict_id, "state": "resolved", "chosenSource": chosen_source}))
}

/// Generic custom-field value setter for Step 4 record types
/// (problem, request, ci, catalog, knowledge). The record's own
/// :write permission gates the write; definitions are the shared
/// managed ones (`itsm.customField.*`).
pub fn set_custom_field_value(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.customField.setValue", None)?;
    let record_type = p_str(params, "recordType")?.to_string();
    let record_id = p_str(params, "recordId")?.to_string();
    let key = p_str(params, "key")?.to_string();
    let value = params
        .get("value")
        .cloned()
        .ok_or_else(|| ApiError::validation("Missing parameter: value"))?;
    let (table, write_perm, label, event_type): (&str, &str, &str, &str) = match record_type
        .as_str()
    {
        "problem" => (
            "itsm_problems",
            PERM_PROBLEM_WRITE,
            "Problem",
            "itsm.problem.updated",
        ),
        "request" => (
            "itsm_requests",
            PERM_REQUEST_WRITE,
            "Request",
            "itsm.request.updated",
        ),
        "ci" => (
            "itsm_cmdb_cis",
            PERM_CMDB_WRITE,
            "CI",
            "itsm.cmdb.ci.updated",
        ),
        "catalog" => (
            "itsm_catalog_items",
            PERM_CATALOG_WRITE,
            "Catalog item",
            "itsm.catalog.updated",
        ),
        "knowledge" => (
            "itsm_knowledge_articles",
            PERM_KNOWLEDGE_WRITE,
            "Knowledge article",
            "itsm.knowledge.updated",
        ),
        _ => {
            return Err(ApiError::validation(
                "recordType must be problem, request, ci, catalog, or knowledge (incident/change keep their own setCustomFieldValue methods)",
            ));
        }
    };
    if !ctx.has(write_perm) {
        return Err(ApiError::denied(format!(
            "Missing permission: {write_perm}"
        )));
    }
    let def = load_custom_field_def_by_key(&engine.conn, &record_type, &key)?
        .ok_or_else(|| ApiError::validation(format!("Unknown custom field: {key}")))?;
    if def.status != "active" {
        return Err(ApiError::validation(format!(
            "Custom field {key} is deprecated and accepts no new values"
        )));
    }
    let normalized = validate_custom_value(&engine.conn, &def, &value)?;
    let version = if record_type == "catalog" {
        // Catalog items are versioned by (id, version); the caller
        // addresses the latest version unless version is given.
        let item = load_catalog_item(&engine.conn, &record_id, p_opt_i64(params, "version"))?;
        item.version
    } else {
        check_version_generic(&engine.conn, table, &record_id, params, label)?
    };
    let record_id2 = record_id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        store_custom_field_value(
            &engine.conn,
            &record_type,
            &record_id2,
            &def,
            &normalized,
            &ctx_username,
        )?;
        if record_type != "catalog" {
            engine
                .conn
                .execute(
                    &format!(
                        "UPDATE {table} SET version = version + 1, updated_at = ?1 WHERE id = ?2"
                    ),
                    params![now_str(), record_id2],
                )
                .map_err(ApiError::from)?;
        }
        // The value itself is never emitted: custom-field values are
        // arbitrary user data (they may hold secrets or free text).
        // Consumers learn the field changed and its definition
        // version; the value stays in the record.
        enqueue(
            &engine.conn,
            &record_type,
            event_type,
            &record_id2,
            &ctx,
            params,
            json!({"recordId": record_id2, "recordType": record_type, "fieldKey": key, "definitionId": def.id, "definitionVersion": def.version, "changedFields": ["customFields"]}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.customField.setValue",
        &record_id,
        "success",
        &format!("{record_type}.{key}"),
    );
    let _ = version;
    Ok(json!({"recordType": record_type, "recordId": record_id, "key": key, "value": normalized}))
}

// ---------------------------------------------------------------------------
// SLA (domain model §5) — evaluation, calendars, DST
// ---------------------------------------------------------------------------
//
// DST honesty note (contract + README): there is no chrono-tz in the
// approved crate set and no new crate may be added silently. A
// calendar therefore carries a fixed UTC offset plus an explicit,
// admin-supplied list of DST transition instants. When transitions
// are supplied, business-hours arithmetic converts through them
// correctly (proven by the DST-boundary test with real 2026 US
// transition instants). When none are supplied the calendar is
// fixed-offset and reports `dst: "fixed-offset"` so no caller can
// mistake it for a tz-database calendar. Working hours are assumed
// to sit outside the 00:00–04:00 local window where spring-forward
// gaps and fall-back repeats live; a transition inside working
// hours is handled by wall-minute counting (the repeated hour
// counts twice, the skipped hour never occurs) and documented here.

#[derive(Debug, Clone)]
pub struct SlaCalendar {
    pub id: String,
    pub name: String,
    pub timezone: String,
    pub offset_minutes: i64,
    pub dst_transitions_json: String,
    pub working_hours_json: String,
    pub holidays_json: String,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone)]
pub struct SlaPolicy {
    pub id: String,
    pub name: String,
    pub record_type: String,
    pub scope_json: String,
    pub response_minutes_json: String,
    pub resolution_minutes_json: String,
    pub fulfilment_minutes_json: String,
    pub calendar_id: String,
    pub warning_percent: i64,
    pub pause_on_pending_requester: bool,
    pub escalation_json: String,
    pub active: bool,
    pub version: i64,
}

fn load_calendar(conn: &Connection, id: &str) -> Result<SlaCalendar, ApiError> {
    conn.query_row(
        "SELECT id, name, timezone, offset_minutes, dst_transitions_json, working_hours_json, holidays_json, active, version FROM itsm_sla_calendars WHERE id = ?1",
        params![id],
        |r| {
            Ok(SlaCalendar {
                id: r.get(0)?,
                name: r.get(1)?,
                timezone: r.get(2)?,
                offset_minutes: r.get(3)?,
                dst_transitions_json: r.get(4)?,
                working_hours_json: r.get(5)?,
                holidays_json: r.get(6)?,
                active: r.get::<_, i64>(7)? != 0,
                version: r.get(8)?,
            })
        },
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("SLA calendar not found: {id}")))
}

fn load_policy(conn: &Connection, id: &str) -> Result<SlaPolicy, ApiError> {
    conn.query_row(
        "SELECT id, name, record_type, scope_json, response_minutes_json, resolution_minutes_json, fulfilment_minutes_json, calendar_id, warning_percent, pause_on_pending_requester, escalation_json, active, version FROM itsm_sla_policies WHERE id = ?1",
        params![id],
        |r| {
            Ok(SlaPolicy {
                id: r.get(0)?,
                name: r.get(1)?,
                record_type: r.get(2)?,
                scope_json: r.get(3)?,
                response_minutes_json: r.get(4)?,
                resolution_minutes_json: r.get(5)?,
                fulfilment_minutes_json: r.get(6)?,
                calendar_id: r.get(7)?,
                warning_percent: r.get(8)?,
                pause_on_pending_requester: r.get::<_, i64>(9)? != 0,
                escalation_json: r.get(10)?,
                active: r.get::<_, i64>(11)? != 0,
                version: r.get(12)?,
            })
        },
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("SLA policy not found: {id}")))
}

fn calendar_json(cal: &SlaCalendar) -> Value {
    let transitions: Vec<Value> =
        serde_json::from_str(&cal.dst_transitions_json).unwrap_or_default();
    json!({
        "id": cal.id, "name": cal.name, "timezone": cal.timezone,
        "offsetMinutes": cal.offset_minutes,
        "dst": if transitions.is_empty() { "fixed-offset" } else { "explicit-transitions" },
        "dstTransitions": transitions,
        "workingHours": serde_json::from_str::<Value>(&cal.working_hours_json).unwrap_or(json!({})),
        "holidays": serde_json::from_str::<Value>(&cal.holidays_json).unwrap_or(json!([])),
        "active": cal.active, "version": cal.version,
    })
}

fn policy_json(pol: &SlaPolicy) -> Value {
    json!({
        "id": pol.id, "name": pol.name, "recordType": pol.record_type,
        "scope": serde_json::from_str::<Value>(&pol.scope_json).unwrap_or(json!({})),
        "responseMinutes": serde_json::from_str::<Value>(&pol.response_minutes_json).unwrap_or(json!({})),
        "resolutionMinutes": serde_json::from_str::<Value>(&pol.resolution_minutes_json).unwrap_or(json!({})),
        "fulfilmentMinutes": serde_json::from_str::<Value>(&pol.fulfilment_minutes_json).unwrap_or(json!({})),
        "calendarId": pol.calendar_id, "warningPercent": pol.warning_percent,
        "pauseOnPendingRequester": pol.pause_on_pending_requester,
        "escalation": serde_json::from_str::<Value>(&pol.escalation_json).unwrap_or(json!({})),
        "active": pol.active, "version": pol.version,
    })
}

/// Snapshot of everything calendar arithmetic reads, pinned on an
/// evaluation at baseline time so a later calendar edit cannot
/// silently move a live record's deadline or elapsed time.
fn calendar_snapshot_json(cal: &SlaCalendar) -> String {
    json!({
        "id": cal.id, "name": cal.name, "timezone": cal.timezone,
        "offsetMinutes": cal.offset_minutes,
        "dstTransitions": serde_json::from_str::<Value>(&cal.dst_transitions_json).unwrap_or(json!([])),
        "workingHours": serde_json::from_str::<Value>(&cal.working_hours_json).unwrap_or(json!({})),
        "holidays": serde_json::from_str::<Value>(&cal.holidays_json).unwrap_or(json!([])),
        "active": cal.active, "version": cal.version,
    })
    .to_string()
}

fn calendar_from_snapshot(snapshot: &str) -> Option<SlaCalendar> {
    let v: Value = serde_json::from_str(snapshot).ok()?;
    Some(SlaCalendar {
        id: v.get("id")?.as_str()?.to_string(),
        name: v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        timezone: v.get("timezone").and_then(|x| x.as_str()).unwrap_or("UTC").to_string(),
        offset_minutes: v.get("offsetMinutes").and_then(|x| x.as_i64()).unwrap_or(0),
        dst_transitions_json: v.get("dstTransitions").map(|x| x.to_string()).unwrap_or_else(|| "[]".into()),
        working_hours_json: v.get("workingHours").map(|x| x.to_string()).unwrap_or_else(|| "{}".into()),
        holidays_json: v.get("holidays").map(|x| x.to_string()).unwrap_or_else(|| "[]".into()),
        active: v.get("active").and_then(|x| x.as_bool()).unwrap_or(true),
        version: v.get("version").and_then(|x| x.as_i64()).unwrap_or(0),
    })
}

/// Policy scope is exactly {categories?: string[], catalogItemIds?:
/// string[]}. Anything else is refused at creation and never
/// matches at evaluation — an unknown/malformed scope must not
/// silently widen to "matches everything".
fn validate_sla_scope(params: &Value) -> Result<Value, ApiError> {
    let Some(scope) = params.get("scope") else {
        return Ok(json!({}));
    };
    let obj = scope
        .as_object()
        .ok_or_else(|| ApiError::validation("scope must be an object"))?;
    for (key, value) in obj {
        if key != "categories" && key != "catalogItemIds" {
            return Err(ApiError::validation(format!(
                "scope has unknown key '{key}' (supported: categories, catalogItemIds)"
            )));
        }
        let arr = value.as_array().ok_or_else(|| {
            ApiError::validation(format!("scope.{key} must be an array of strings"))
        })?;
        for item in arr {
            if item.as_str().map(|t| t.trim().is_empty()).unwrap_or(true) {
                return Err(ApiError::validation(format!(
                    "scope.{key} must contain non-empty strings only"
                )));
            }
        }
    }
    Ok(scope.clone())
}

/// Scope match specificity: None = does not match (including a
/// malformed stored scope, fail-closed); Some(0) = unscoped
/// catch-all; +1 per constrained dimension that matches. A scoped
/// policy therefore always beats the catch-all, whatever its name.
fn sla_scope_specificity(
    scope_json: &str,
    category: Option<&str>,
    catalog_item_id: Option<&str>,
) -> Option<i64> {
    let scope: Value = serde_json::from_str(scope_json).ok()?;
    let obj = scope.as_object()?;
    let mut specificity = 0i64;
    for (key, value) in obj {
        let wanted: Vec<&str> = match value.as_array() {
            Some(arr) => {
                let mut out = Vec::new();
                for item in arr {
                    out.push(item.as_str()?);
                }
                out
            }
            None => return None,
        };
        if wanted.is_empty() {
            continue;
        }
        let actual = match key.as_str() {
            "categories" => category,
            "catalogItemIds" => catalog_item_id,
            _ => return None,
        };
        match actual {
            Some(a) if wanted.contains(&a) => specificity += 1,
            _ => return None,
        }
    }
    Some(specificity)
}

/// UTC offset (minutes) in effect at a UTC instant: the base offset,
/// overridden by the latest DST transition at or before the instant.
fn offset_at(cal: &SlaCalendar, utc: chrono::DateTime<chrono::Utc>) -> i64 {
    let transitions: Vec<Value> =
        serde_json::from_str(&cal.dst_transitions_json).unwrap_or_default();
    let mut offset = cal.offset_minutes;
    let mut best: Option<chrono::DateTime<chrono::Utc>> = None;
    for t in transitions {
        let at = t.get("at").and_then(|v| v.as_str()).unwrap_or("");
        let after = t.get("offsetMinutesAfter").and_then(|v| v.as_i64());
        if let (Ok(at_dt), Some(off)) = (parse_instant(at), after) {
            if at_dt <= utc && best.map(|b| at_dt > b).unwrap_or(true) {
                best = Some(at_dt);
                offset = off;
            }
        }
    }
    offset
}

/// Working minutes of a local weekday (0=Sunday..6=Saturday) as
/// (start, end) minute-of-day pairs. Empty working-hours means 24x7.
fn working_minutes_for(hours: &Value, weekday: u32) -> Vec<(i64, i64)> {
    if hours.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        return vec![(0, 1440)];
    }
    let key = weekday.to_string();
    hours
        .get(&key)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.chunks(2)
                .filter_map(|c| {
                    if c.len() == 2 {
                        Some((c[0].as_i64().unwrap_or(0), c[1].as_i64().unwrap_or(0)))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parse the calendar's working-hours and holiday lists once (the
/// minute-walk below would otherwise re-parse them every minute).
struct CalendarView {
    hours: Value,
    holidays: Vec<Value>,
}

impl CalendarView {
    fn of(cal: &SlaCalendar) -> Self {
        Self {
            hours: serde_json::from_str(&cal.working_hours_json).unwrap_or(json!({})),
            holidays: serde_json::from_str(&cal.holidays_json).unwrap_or_default(),
        }
    }

    fn is_working_minute(&self, local: chrono::DateTime<chrono::Utc>) -> bool {
        let weekday = local.weekday().num_days_from_sunday();
        let minute_of_day = local.time().hour() as i64 * 60 + local.time().minute() as i64;
        let working = working_minutes_for(&self.hours, weekday)
            .iter()
            .any(|(s, e)| minute_of_day >= *s && minute_of_day < *e);
        working && !self.is_holiday(local.date_naive())
    }

    fn is_holiday(&self, local_date: chrono::NaiveDate) -> bool {
        self.holidays.iter().any(|h| {
            h.get("date")
                .and_then(|v| v.as_str())
                .map(|d| d == local_date.format("%Y-%m-%d").to_string())
                .unwrap_or(false)
        })
    }
}

/// Add `minutes` of *working* time to `start`, honouring the
/// calendar's working hours, holidays, and DST transitions. A 24x7
/// calendar (empty working hours) is plain UTC addition — DST still
/// cannot change a duration, only its wall-clock display.
fn add_working_minutes(
    cal: &SlaCalendar,
    start: chrono::DateTime<chrono::Utc>,
    minutes: i64,
) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    if minutes < 0 {
        return Err(ApiError::validation("SLA target minutes must be >= 0"));
    }
    if minutes > 2_000_000 {
        return Err(ApiError::validation(
            "SLA target is unreasonably large (>2,000,000 minutes)",
        ));
    }
    let mut current = start;
    let mut remaining = minutes;
    let view = CalendarView::of(cal);
    // Step in UTC minutes; count a minute only when its local wall
    // time falls inside working hours on a non-holiday. DST gaps
    // never occur as wall minutes (we step in UTC); a repeated
    // fall-back hour counts twice, which is correct: two real minutes.
    while remaining > 0 {
        let offset = offset_at(cal, current);
        let local = current + chrono::Duration::minutes(offset);
        if view.is_working_minute(local) {
            remaining -= 1;
        }
        current += chrono::Duration::minutes(1);
    }
    Ok(current)
}

/// Minutes of working time elapsed between two instants (for breach
/// accounting). Same wall-minute counting as `add_working_minutes`.
fn working_minutes_between(
    cal: &SlaCalendar,
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
) -> i64 {
    if to <= from {
        return 0;
    }
    let mut current = from;
    let mut count = 0i64;
    let mut guard = 0i64;
    let view = CalendarView::of(cal);
    while current < to && guard < 2_000_000 {
        let offset = offset_at(cal, current);
        let local = current + chrono::Duration::minutes(offset);
        if view.is_working_minute(local) {
            count += 1;
        }
        current += chrono::Duration::minutes(1);
        guard += 1;
    }
    count
}

use chrono::Datelike as _;
use chrono::Timelike as _;

/// A target value from a per-priority map (or a plain number): the
/// priority key wins; a plain number applies to every priority.
/// Requests carry no priority field, so they evaluate at P3 unless
/// the policy gives a plain number.
fn target_minutes(map_json: &str, priority: &str) -> Option<i64> {
    let v: Value = serde_json::from_str(map_json).unwrap_or(json!({}));
    if let Some(n) = v.as_i64() {
        return Some(n);
    }
    v.get(priority)
        .and_then(|x| x.as_i64())
        .or_else(|| v.get("default").and_then(|x| x.as_i64()))
}

pub fn list_sla_policies(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.sla.listPolicies", Some(PERM_SLA_READ))?;
    let record_type = p_opt_str(params, "recordType");
    let mut sql = "SELECT id, name, record_type, scope_json, response_minutes_json, resolution_minutes_json, fulfilment_minutes_json, calendar_id, warning_percent, pause_on_pending_requester, escalation_json, active, version FROM itsm_sla_policies WHERE 1=1".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(rt) = record_type {
        sql.push_str(" AND record_type = ?");
        args.push(rt.to_string());
    }
    if !p_bool(params, "includeInactive", false) {
        sql.push_str(" AND active = 1");
    }
    sql.push_str(" ORDER BY name ASC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok(SlaPolicy {
                id: r.get(0)?,
                name: r.get(1)?,
                record_type: r.get(2)?,
                scope_json: r.get(3)?,
                response_minutes_json: r.get(4)?,
                resolution_minutes_json: r.get(5)?,
                fulfilment_minutes_json: r.get(6)?,
                calendar_id: r.get(7)?,
                warning_percent: r.get(8)?,
                pause_on_pending_requester: r.get::<_, i64>(9)? != 0,
                escalation_json: r.get(10)?,
                active: r.get::<_, i64>(11)? != 0,
                version: r.get(12)?,
            })
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(policy_json(&row.map_err(ApiError::from)?));
    }
    Ok(Value::Array(out))
}

pub fn get_sla_policy(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.sla.getPolicy", Some(PERM_SLA_READ))?;
    let pol = load_policy(&engine.conn, p_str(params, "id")?)?;
    Ok(policy_json(&pol))
}

fn validate_minutes_map(params: &Value, key: &str) -> Result<Value, ApiError> {
    match params.get(key) {
        Some(v) => {
            if let Some(n) = v.as_i64() {
                if n < 0 {
                    return Err(ApiError::validation(format!("{key} must be >= 0")));
                }
                return Ok(json!(n));
            }
            let obj = v.as_object().ok_or_else(|| {
                ApiError::validation(format!("{key} must be a number or a per-priority object"))
            })?;
            for (k, val) in obj {
                if !["P1", "P2", "P3", "P4", "P5", "default"].contains(&k.as_str()) {
                    return Err(ApiError::validation(format!(
                        "{key} has unknown priority key '{k}'"
                    )));
                }
                let n = val.as_i64().ok_or_else(|| {
                    ApiError::validation(format!("{key}.{k} must be an integer (minutes)"))
                })?;
                if n < 0 {
                    return Err(ApiError::validation(format!("{key}.{k} must be >= 0")));
                }
            }
            Ok(v.clone())
        }
        None => Ok(json!({})),
    }
}

pub fn create_sla_policy(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.sla.createPolicy", Some(PERM_SLA_MANAGE))?;
    let id = valid_id(p_str(params, "id")?)?;
    let name = valid_text(p_str(params, "name")?, "name", 200)?;
    let record_type = p_str(params, "recordType")?.to_string();
    if record_type != "incident" && record_type != "request" {
        return Err(ApiError::validation(
            "recordType must be 'incident' or 'request'",
        ));
    }
    let calendar_id = p_str(params, "calendarId")?.to_string();
    let cal = load_calendar(&engine.conn, &calendar_id)?;
    if !cal.active {
        return Err(ApiError::validation(format!(
            "SLA calendar '{calendar_id}' is inactive"
        )));
    }
    let response = validate_minutes_map(params, "responseMinutes")?;
    let resolution = validate_minutes_map(params, "resolutionMinutes")?;
    let fulfilment = validate_minutes_map(params, "fulfilmentMinutes")?;
    let scope = validate_sla_scope(params)?;
    // pauseOnPendingRequester is an incident pending-state behaviour;
    // requests have no pending-requester state, so claiming the
    // clock pauses for them would be a lie. Refuse it loudly.
    let pause_on_pending = match params.get("pauseOnPendingRequester") {
        Some(v) => v.as_bool().ok_or_else(|| {
            ApiError::validation("pauseOnPendingRequester must be a boolean")
        })?,
        None => record_type == "incident",
    };
    if pause_on_pending && record_type != "incident" {
        return Err(ApiError::validation(
            "pauseOnPendingRequester applies to incidents only: requests have no pending-requester state and their SLA clock does not pause for pending",
        ));
    }
    let warning_percent = p_opt_i64(params, "warningPercent").unwrap_or(75);
    if !(1..=99).contains(&warning_percent) {
        return Err(ApiError::validation("warningPercent must be 1-99"));
    }
    let ctx_username = ctx.username.clone();
    let id2 = id.clone();
    in_tx(engine, |engine| {
        let exists: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_sla_policies WHERE id = ?1",
                params![id2],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if exists > 0 {
            return Err(ApiError::validation(format!(
                "SLA policy '{id2}' already exists"
            )));
        }
        engine
            .conn
            .execute(
                "INSERT INTO itsm_sla_policies(id, name, record_type, scope_json, response_minutes_json, resolution_minutes_json, fulfilment_minutes_json, calendar_id, warning_percent, pause_on_pending_requester, escalation_json, active, version, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1, 1, ?12, ?13, ?13)",
                params![
                    id2,
                    name,
                    record_type,
                    scope.to_string(),
                    response.to_string(),
                    resolution.to_string(),
                    fulfilment.to_string(),
                    calendar_id,
                    warning_percent,
                    pause_on_pending as i64,
                    params.get("escalation").map(|v| v.to_string()).unwrap_or_else(|| "{}".to_string()),
                    ctx_username,
                    now_str(),
                ],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "sla",
            "itsm.sla.defined",
            &id2,
            &ctx,
            params,
            json!({"policyId": id2, "recordType": record_type}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.sla.createPolicy",
        &id,
        "success",
        "",
    );
    let pol = load_policy(&engine.conn, &id)?;
    Ok(policy_json(&pol))
}

pub fn update_sla_policy(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.sla.updatePolicy", Some(PERM_SLA_MANAGE))?;
    let pol = load_policy(&engine.conn, p_str(params, "id")?)?;
    // Verification fix (Step 4): these fields are set at creation and
    // are NOT written by this update. Silently accepting and dropping
    // them returned ok while losing the caller's data (found by the
    // Track B probe: a calendar name update "succeeded" and reverted).
    // Refuse loudly instead; whether they should become editable is
    // an open item (Step 4 contract), not a silent default.
    for key in [
        "calendarId",
        "pauseOnPendingRequester",
        "recordType",
        "scope",
    ] {
        if params.get(key).is_some() {
            return Err(ApiError::validation(format!(
                "{key} is set at creation and cannot be changed by updatePolicy"
            )));
        }
    }
    check_version_generic(
        &engine.conn,
        "itsm_sla_policies",
        &pol.id,
        params,
        "SLA policy",
    )?;
    let name = match p_opt_str(params, "name") {
        Some(n) => valid_text(n, "name", 200)?,
        None => pol.name.clone(),
    };
    let response = match params.get("responseMinutes") {
        Some(_) => validate_minutes_map(params, "responseMinutes")?,
        None => serde_json::from_str(&pol.response_minutes_json).unwrap_or(json!({})),
    };
    let resolution = match params.get("resolutionMinutes") {
        Some(_) => validate_minutes_map(params, "resolutionMinutes")?,
        None => serde_json::from_str(&pol.resolution_minutes_json).unwrap_or(json!({})),
    };
    let fulfilment = match params.get("fulfilmentMinutes") {
        Some(_) => validate_minutes_map(params, "fulfilmentMinutes")?,
        None => serde_json::from_str(&pol.fulfilment_minutes_json).unwrap_or(json!({})),
    };
    let warning_percent = p_opt_i64(params, "warningPercent").unwrap_or(pol.warning_percent);
    if !(1..=99).contains(&warning_percent) {
        return Err(ApiError::validation("warningPercent must be 1-99"));
    }
    let ctx_username = ctx.username.clone();
    let id = pol.id.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_sla_policies SET name = ?1, response_minutes_json = ?2, resolution_minutes_json = ?3, fulfilment_minutes_json = ?4, warning_percent = ?5, version = version + 1, updated_by = ?6, updated_at = ?7 WHERE id = ?8",
                params![name, response.to_string(), resolution.to_string(), fulfilment.to_string(), warning_percent, ctx_username, now_str(), id],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "sla",
            "itsm.sla.updated",
            &id,
            &ctx,
            params,
            json!({"policyId": id, "recordType": pol.record_type, "warningPercent": warning_percent}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.sla.updatePolicy",
        &id,
        "success",
        "",
    );
    let pol = load_policy(&engine.conn, &id)?;
    Ok(policy_json(&pol))
}

pub fn deactivate_sla_policy(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.sla.deactivatePolicy", Some(PERM_SLA_MANAGE))?;
    let pol = load_policy(&engine.conn, p_str(params, "id")?)?;
    let ctx_username = ctx.username.clone();
    let id = pol.id.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_sla_policies SET active = 0, version = version + 1, updated_at = ?1 WHERE id = ?2",
                params![now_str(), id],
            )
            .map_err(ApiError::from)?;
        let _ = ctx_username;
        enqueue(
            &engine.conn,
            "sla",
            "itsm.sla.updated",
            &id,
            &ctx,
            params,
            json!({"policyId": id, "recordType": pol.record_type, "status": "inactive"}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.sla.deactivatePolicy",
        &id,
        "success",
        "",
    );
    let pol = load_policy(&engine.conn, &id)?;
    Ok(policy_json(&pol))
}

pub fn list_sla_calendars(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.sla.listCalendars", Some(PERM_SLA_READ))?;
    let mut stmt = engine
        .conn
        .prepare("SELECT id, name, timezone, offset_minutes, dst_transitions_json, working_hours_json, holidays_json, active, version FROM itsm_sla_calendars ORDER BY name ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(SlaCalendar {
                id: r.get(0)?,
                name: r.get(1)?,
                timezone: r.get(2)?,
                offset_minutes: r.get(3)?,
                dst_transitions_json: r.get(4)?,
                working_hours_json: r.get(5)?,
                holidays_json: r.get(6)?,
                active: r.get::<_, i64>(7)? != 0,
                version: r.get(8)?,
            })
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(calendar_json(&row.map_err(ApiError::from)?));
    }
    Ok(Value::Array(out))
}

pub fn get_sla_calendar(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.sla.getCalendar", Some(PERM_SLA_READ))?;
    let cal = load_calendar(&engine.conn, p_str(params, "id")?)?;
    Ok(calendar_json(&cal))
}

fn validate_dst_transitions(params: &Value) -> Result<Vec<Value>, ApiError> {
    let Some(v) = params.get("dstTransitions") else {
        return Ok(Vec::new());
    };
    let arr = v.as_array().ok_or_else(|| {
        ApiError::validation("dstTransitions must be an array of {at, offsetMinutesAfter}")
    })?;
    if arr.len() > 200 {
        return Err(ApiError::validation("dstTransitions: at most 200 entries"));
    }
    let mut out = Vec::new();
    for (i, t) in arr.iter().enumerate() {
        let at = t
            .get("at")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::validation(format!("dstTransitions[{i}].at is required")))?;
        parse_instant(at)?;
        let off = t
            .get("offsetMinutesAfter")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| {
                ApiError::validation(format!(
                    "dstTransitions[{i}].offsetMinutesAfter is required"
                ))
            })?;
        if !(-720..=840).contains(&off) {
            return Err(ApiError::validation(format!(
                "dstTransitions[{i}].offsetMinutesAfter must be -720..840"
            )));
        }
        out.push(json!({"at": at, "offsetMinutesAfter": off}));
    }
    out.sort_by(|a, b| {
        a.get("at")
            .and_then(|v| v.as_str())
            .cmp(&b.get("at").and_then(|v| v.as_str()))
    });
    Ok(out)
}

fn validate_working_hours(params: &Value) -> Result<Value, ApiError> {
    match params.get("workingHours") {
        Some(v) => {
            let obj = v.as_object().ok_or_else(|| {
                ApiError::validation("workingHours must be an object keyed by weekday 0-6")
            })?;
            for (k, val) in obj {
                let wd: u32 = k.parse().map_err(|_| {
                    ApiError::validation(format!("workingHours key '{k}' must be a weekday 0-6"))
                })?;
                if wd > 6 {
                    return Err(ApiError::validation(format!(
                        "workingHours key '{k}' must be a weekday 0-6"
                    )));
                }
                let arr = val.as_array().ok_or_else(|| {
                    ApiError::validation(format!("workingHours[{k}] must be [startMin, endMin]"))
                })?;
                if arr.len() != 2 {
                    return Err(ApiError::validation(format!(
                        "workingHours[{k}] must be exactly [startMin, endMin]"
                    )));
                }
                let (s, e) = (
                    arr[0].as_i64().ok_or_else(|| {
                        ApiError::validation("workingHours minutes must be integers")
                    })?,
                    arr[1].as_i64().ok_or_else(|| {
                        ApiError::validation("workingHours minutes must be integers")
                    })?,
                );
                if !(0..=1440).contains(&s) || !(0..=1440).contains(&e) || e <= s {
                    return Err(ApiError::validation(format!(
                        "workingHours[{k}] must satisfy 0 <= start < end <= 1440"
                    )));
                }
            }
            Ok(v.clone())
        }
        None => Ok(json!({})),
    }
}

fn validate_holidays(params: &Value) -> Result<Vec<Value>, ApiError> {
    let Some(v) = params.get("holidays") else {
        return Ok(Vec::new());
    };
    let arr = v
        .as_array()
        .ok_or_else(|| ApiError::validation("holidays must be an array of {date, name}"))?;
    if arr.len() > 366 {
        return Err(ApiError::validation("holidays: at most 366 entries"));
    }
    let mut out = Vec::new();
    for (i, h) in arr.iter().enumerate() {
        let date = h
            .get("date")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::validation(format!("holidays[{i}].date is required")))?;
        if !is_valid_date(date) {
            return Err(ApiError::validation(format!(
                "holidays[{i}].date '{date}' is not YYYY-MM-DD"
            )));
        }
        let name = h.get("name").and_then(|v| v.as_str()).unwrap_or("");
        out.push(json!({"date": date, "name": name}));
    }
    Ok(out)
}

pub fn create_sla_calendar(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.sla.createCalendar", Some(PERM_SLA_MANAGE))?;
    let id = valid_id(p_str(params, "id")?)?;
    let name = valid_text(p_str(params, "name")?, "name", 200)?;
    let timezone = itsm::valid_timezone(p_str(params, "timezone")?)?;
    let offset_minutes = p_opt_i64(params, "offsetMinutes")
        .ok_or_else(|| ApiError::validation("offsetMinutes is required (minutes east of UTC, e.g. 330 for Asia/Kolkata, -300 for US Eastern standard time)"))?;
    if !(-720..=840).contains(&offset_minutes) {
        return Err(ApiError::validation("offsetMinutes must be -720..840"));
    }
    let dst = validate_dst_transitions(params)?;
    let working_hours = validate_working_hours(params)?;
    let holidays = validate_holidays(params)?;
    let ctx_username = ctx.username.clone();
    let id2 = id.clone();
    in_tx(engine, |engine| {
        let exists: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_sla_calendars WHERE id = ?1",
                params![id2],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if exists > 0 {
            return Err(ApiError::validation(format!(
                "SLA calendar '{id2}' already exists"
            )));
        }
        engine
            .conn
            .execute(
                "INSERT INTO itsm_sla_calendars(id, name, timezone, offset_minutes, dst_transitions_json, working_hours_json, holidays_json, active, version, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, 1, ?8, ?9, ?9)",
                params![
                    id2,
                    name,
                    timezone,
                    offset_minutes,
                    serde_json::to_string(&dst).unwrap_or_else(|_| "[]".to_string()),
                    working_hours.to_string(),
                    serde_json::to_string(&holidays).unwrap_or_else(|_| "[]".to_string()),
                    ctx_username,
                    now_str(),
                ],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "sla",
            "itsm.sla.defined",
            &id2,
            &ctx,
            params,
            json!({"calendarId": id2, "calendarTimezone": timezone}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.sla.createCalendar",
        &id,
        "success",
        "",
    );
    let cal = load_calendar(&engine.conn, &id)?;
    Ok(calendar_json(&cal))
}

pub fn update_sla_calendar(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.sla.updateCalendar", Some(PERM_SLA_MANAGE))?;
    let cal = load_calendar(&engine.conn, p_str(params, "id")?)?;
    // Verification fix (Step 4): same silent-drop hazard as
    // updatePolicy — name/timezone/offsetMinutes are set at creation
    // and are NOT written by this update. Refuse loudly instead of
    // returning ok and reverting (found by the Track B probe).
    for key in ["name", "timezone", "offsetMinutes"] {
        if params.get(key).is_some() {
            return Err(ApiError::validation(format!(
                "{key} is set at creation and cannot be changed by updateCalendar"
            )));
        }
    }
    check_version_generic(
        &engine.conn,
        "itsm_sla_calendars",
        &cal.id,
        params,
        "SLA calendar",
    )?;
    // A calendar change never silently rewrites existing deadlines:
    // open evaluations keep the due dates they were computed with
    // (domain model §5.2 recommendation). Only future evaluations
    // use the new calendar.
    let dst = match params.get("dstTransitions") {
        Some(_) => Some(validate_dst_transitions(params)?),
        None => None,
    };
    let working_hours = match params.get("workingHours") {
        Some(_) => Some(validate_working_hours(params)?),
        None => None,
    };
    let holidays = match params.get("holidays") {
        Some(_) => Some(validate_holidays(params)?),
        None => None,
    };
    let ctx_username = ctx.username.clone();
    let id = cal.id.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        if let Some(d) = &dst {
            conn.execute(
                "UPDATE itsm_sla_calendars SET dst_transitions_json = ?1 WHERE id = ?2",
                params![
                    serde_json::to_string(d).unwrap_or_else(|_| "[]".to_string()),
                    id
                ],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(w) = &working_hours {
            conn.execute(
                "UPDATE itsm_sla_calendars SET working_hours_json = ?1 WHERE id = ?2",
                params![w.to_string(), id],
            )
            .map_err(ApiError::from)?;
        }
        if let Some(h) = &holidays {
            conn.execute(
                "UPDATE itsm_sla_calendars SET holidays_json = ?1 WHERE id = ?2",
                params![
                    serde_json::to_string(h).unwrap_or_else(|_| "[]".to_string()),
                    id
                ],
            )
            .map_err(ApiError::from)?;
        }
        conn.execute(
            "UPDATE itsm_sla_calendars SET version = version + 1, updated_by = ?1, updated_at = ?2 WHERE id = ?3",
            params![ctx_username, now_str(), id],
        )
        .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "sla",
            "itsm.sla.updated",
            &id,
            &ctx,
            params,
            json!({"calendarId": id, "calendarTimezone": cal.timezone}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.sla.updateCalendar",
        &id,
        "success",
        "",
    );
    let cal = load_calendar(&engine.conn, &id)?;
    Ok(calendar_json(&cal))
}

/// Find the active policy that applies to a record. Returns the
/// policy plus, when none applies, the honest reason. Rules:
/// * an explicitly assigned policy is authoritative: if it is
///   inactive or for the other record type, NO policy applies —
///   evaluation never silently falls through to a different policy;
/// * otherwise the most specific scope match wins (scoped beats
///   the unscoped catch-all); ties break deterministically by
///   name then id;
/// * a malformed/unknown stored scope never matches.
pub(crate) fn applicable_policy(
    conn: &Connection,
    record_type: &str,
    sla_policy_id: Option<&str>,
    category: Option<&str>,
    catalog_item_id: Option<&str>,
) -> Result<(Option<SlaPolicy>, Option<String>), ApiError> {
    if let Some(pid) = sla_policy_id.filter(|id| !id.is_empty()) {
        let pol = load_policy(conn, pid)?;
        if pol.record_type != record_type {
            return Ok((
                None,
                Some(format!(
                    "assigned SLA policy '{pid}' is a '{}' policy, not a '{record_type}' policy",
                    pol.record_type
                )),
            ));
        }
        if !pol.active {
            return Ok((
                None,
                Some(format!("assigned SLA policy '{pid}' is inactive")),
            ));
        }
        return Ok((Some(pol), None));
    }
    let mut stmt = conn
        .prepare("SELECT id, name, record_type, scope_json, response_minutes_json, resolution_minutes_json, fulfilment_minutes_json, calendar_id, warning_percent, pause_on_pending_requester, escalation_json, active, version FROM itsm_sla_policies WHERE record_type = ?1 AND active = 1 ORDER BY name ASC, id ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![record_type], |r| {
            Ok(SlaPolicy {
                id: r.get(0)?,
                name: r.get(1)?,
                record_type: r.get(2)?,
                scope_json: r.get(3)?,
                response_minutes_json: r.get(4)?,
                resolution_minutes_json: r.get(5)?,
                fulfilment_minutes_json: r.get(6)?,
                calendar_id: r.get(7)?,
                warning_percent: r.get(8)?,
                pause_on_pending_requester: r.get::<_, i64>(9)? != 0,
                escalation_json: r.get(10)?,
                active: r.get::<_, i64>(11)? != 0,
                version: r.get(12)?,
            })
        })
        .map_err(ApiError::from)?;
    let mut best: Option<(i64, SlaPolicy)> = None;
    for row in rows {
        let pol = row.map_err(ApiError::from)?;
        let Some(specificity) =
            sla_scope_specificity(&pol.scope_json, category, catalog_item_id)
        else {
            continue;
        };
        // Rows arrive name/id ordered; a strictly more specific
        // scope replaces the incumbent, equal specificity keeps
        // the deterministic first.
        if best.as_ref().map(|(b, _)| specificity > *b).unwrap_or(true) {
            best = Some((specificity, pol));
        }
    }
    match best {
        Some((_, pol)) => Ok((Some(pol), None)),
        None => Ok((
            None,
            Some(format!(
                "no active {record_type} SLA policy scope matches this record"
            )),
        )),
    }
}

/// One stored evaluation row, including its pinned baseline.
struct StoredEvaluation {
    policy_id: String,
    state: String,
    warned_at: Option<String>,
    breached_at: Option<String>,
    pause_started_at: Option<String>,
    policy_version: Option<i64>,
    calendar_version: Option<i64>,
    target_minutes: Option<i64>,
    warning_percent: Option<i64>,
    pause_on_pending_requester: Option<bool>,
    calendar_snapshot_json: Option<String>,
}

fn stored_evaluation(
    conn: &Connection,
    entity_type: &str,
    entity_id: &str,
    target: &str,
) -> Result<Option<StoredEvaluation>, ApiError> {
    conn.query_row(
        "SELECT policy_id, state, warned_at, breached_at, pause_started_at, policy_version, calendar_version, target_minutes, warning_percent, pause_on_pending_requester, calendar_snapshot_json FROM itsm_sla_evaluations WHERE entity_type = ?1 AND entity_id = ?2 AND target = ?3",
        params![entity_type, entity_id, target],
        |r| {
            Ok(StoredEvaluation {
                policy_id: r.get(0)?,
                state: r.get(1)?,
                warned_at: r.get(2)?,
                breached_at: r.get(3)?,
                pause_started_at: r.get(4)?,
                policy_version: r.get(5)?,
                calendar_version: r.get(6)?,
                target_minutes: r.get(7)?,
                warning_percent: r.get(8)?,
                pause_on_pending_requester: r
                    .get::<_, Option<i64>>(9)?
                    .map(|v| v != 0),
                calendar_snapshot_json: r.get(10)?,
            })
        },
    )
    .optional()
    .map_err(ApiError::from)
}

#[allow(clippy::too_many_arguments)]
fn upsert_evaluation(
    conn: &Connection,
    entity_type: &str,
    entity_id: &str,
    policy_id: &str,
    target: &str,
    due_at: Option<String>,
    state: &str,
    warned_at: Option<String>,
    breached_at: Option<String>,
    paused_total: i64,
    pause_started_at: Option<String>,
    policy_version: i64,
    calendar: &SlaCalendar,
    target_minutes: i64,
    warning_percent: i64,
    pause_on_pending_requester: bool,
    reset_history: bool,
) -> Result<(), ApiError> {
    // warned/breached history is preserved across ordinary
    // re-evaluations; only an explicit rebaseline (or a policy
    // switch, which is a rebaseline) resets it.
    let history = if reset_history {
        "warned_at = excluded.warned_at, breached_at = excluded.breached_at"
    } else {
        "warned_at = COALESCE(itsm_sla_evaluations.warned_at, excluded.warned_at), breached_at = COALESCE(itsm_sla_evaluations.breached_at, excluded.breached_at)"
    };
    conn.execute(
        &format!(
            "INSERT INTO itsm_sla_evaluations(id, entity_type, entity_id, policy_id, target, due_at, state, warned_at, breached_at, paused_total_minutes, pause_started_at, evaluated_at, created_at, updated_at, policy_version, calendar_id, calendar_version, target_minutes, warning_percent, pause_on_pending_requester, calendar_snapshot_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19) ON CONFLICT(entity_type, entity_id, target) DO UPDATE SET policy_id = excluded.policy_id, due_at = excluded.due_at, state = excluded.state, {history}, paused_total_minutes = excluded.paused_total_minutes, pause_started_at = excluded.pause_started_at, evaluated_at = excluded.evaluated_at, updated_at = excluded.updated_at, policy_version = excluded.policy_version, calendar_id = excluded.calendar_id, calendar_version = excluded.calendar_version, target_minutes = excluded.target_minutes, warning_percent = excluded.warning_percent, pause_on_pending_requester = excluded.pause_on_pending_requester, calendar_snapshot_json = excluded.calendar_snapshot_json"
        ),
        params![
            crypto::new_uuid(),
            entity_type,
            entity_id,
            policy_id,
            target,
            due_at,
            state,
            warned_at,
            breached_at,
            paused_total,
            pause_started_at,
            now_str(),
            policy_version,
            calendar.id,
            calendar.version,
            target_minutes,
            warning_percent,
            pause_on_pending_requester as i64,
            calendar_snapshot_json(calendar),
        ],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// Persisted pause state of a record (v32 columns).
pub(crate) struct SlaPauseState {
    pub paused: bool,
    pub pause_started_at: Option<String>,
    pub pause_source: Option<String>,
    pub total_paused_minutes: i64,
}

pub(crate) fn parse_instant_pub(
    s: &str,
) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    parse_instant(s)
}

pub(crate) fn sla_table(entity_type: &str) -> Result<&'static str, ApiError> {
    match entity_type {
        "incident" => Ok("itsm_incidents"),
        "request" => Ok("itsm_requests"),
        _ => Err(ApiError::validation(
            "entityType must be 'incident' or 'request'",
        )),
    }
}

pub(crate) fn sla_pause_state(
    conn: &Connection,
    entity_type: &str,
    entity_id: &str,
) -> Result<Option<SlaPauseState>, ApiError> {
    let table = sla_table(entity_type)?;
    conn.query_row(
        &format!(
            "SELECT sla_paused, sla_pause_started_at, sla_pause_source, total_paused_minutes FROM {table} WHERE id = ?1 AND deleted_at IS NULL"
        ),
        params![entity_id],
        |r| {
            Ok(SlaPauseState {
                paused: r.get::<_, i64>(0)? != 0,
                pause_started_at: r.get(1)?,
                pause_source: r.get(2)?,
                total_paused_minutes: r.get(3)?,
            })
        },
    )
    .optional()
    .map_err(ApiError::from)
}

/// Calendar arithmetic for a record's pause: the pinned snapshot
/// when an evaluation exists, else the applicable policy's
/// calendar, else 24x7. Never the renderer's clock/calendar.
fn pause_calendar(
    conn: &Connection,
    entity_type: &str,
    entity_id: &str,
) -> Result<SlaCalendar, ApiError> {
    let snapshot: Option<String> = conn
        .query_row(
            "SELECT calendar_snapshot_json FROM itsm_sla_evaluations WHERE entity_type = ?1 AND entity_id = ?2 AND calendar_snapshot_json IS NOT NULL LIMIT 1",
            params![entity_type, entity_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .flatten();
    if let Some(cal) = snapshot.as_deref().and_then(calendar_from_snapshot) {
        return Ok(cal);
    }
    let table = sla_table(entity_type)?;
    let policy_id: Option<String> = conn
        .query_row(
            &format!("SELECT sla_policy_id FROM {table} WHERE id = ?1"),
            params![entity_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .flatten();
    if let Some(pid) = policy_id {
        if let Ok(pol) = load_policy(conn, &pid) {
            if let Ok(cal) = load_calendar(conn, &pol.calendar_id) {
                return Ok(cal);
            }
        }
    }
    Ok(SlaCalendar {
        id: "cal-24x7".into(),
        name: "24x7".into(),
        timezone: "UTC".into(),
        offset_minutes: 0,
        dst_transitions_json: "[]".into(),
        working_hours_json: "{}".into(),
        holidays_json: "[]".into(),
        active: true,
        version: 0,
    })
}

/// Start the pause clock (idempotent: an already-paused record
/// keeps its original start; the first source wins).
pub(crate) fn start_sla_pause(
    conn: &Connection,
    entity_type: &str,
    entity_id: &str,
    source: &str,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<bool, ApiError> {
    let table = sla_table(entity_type)?;
    let Some(state) = sla_pause_state(conn, entity_type, entity_id)? else {
        return Err(ApiError::validation(format!(
            "{entity_type} not found: {entity_id}"
        )));
    };
    if state.paused && state.pause_started_at.is_some() {
        return Ok(false);
    }
    conn.execute(
        &format!(
            "UPDATE {table} SET sla_paused = 1, sla_pause_started_at = COALESCE(sla_pause_started_at, ?1), sla_pause_source = COALESCE(sla_pause_source, ?2) WHERE id = ?3"
        ),
        params![at.to_rfc3339(), source, entity_id],
    )
    .map_err(ApiError::from)?;
    conn.execute(
        "UPDATE itsm_sla_evaluations SET pause_started_at = COALESCE(pause_started_at, ?1) WHERE entity_type = ?2 AND entity_id = ?3",
        params![at.to_rfc3339(), entity_type, entity_id],
    )
    .map_err(ApiError::from)?;
    Ok(true)
}

/// Stop the pause clock: the paused interval is converted to
/// *working* minutes on the pinned calendar (a weekend pause on a
/// business calendar adds nothing), added ONCE to the record total
/// (not once per target), and every stored due date shifts forward
/// by that many working minutes. Returns the working minutes
/// paused, or None when the clock was not paused (or, with
/// `only_source`, was paused for a different reason — leaving
/// pending must not cancel a manual pause).
pub(crate) fn stop_sla_pause(
    conn: &Connection,
    entity_type: &str,
    entity_id: &str,
    at: chrono::DateTime<chrono::Utc>,
    only_source: Option<&str>,
) -> Result<Option<i64>, ApiError> {
    let table = sla_table(entity_type)?;
    let Some(state) = sla_pause_state(conn, entity_type, entity_id)? else {
        return Err(ApiError::validation(format!(
            "{entity_type} not found: {entity_id}"
        )));
    };
    if !state.paused {
        return Ok(None);
    }
    if let Some(source) = only_source {
        if state.pause_source.as_deref() != Some(source) {
            return Ok(None);
        }
    }
    let cal = pause_calendar(conn, entity_type, entity_id)?;
    let started = match &state.pause_started_at {
        Some(s) => parse_instant(s)?,
        // Legacy paused flag with no recorded start: the interval
        // is unknowable, so it contributes zero rather than an
        // invented duration.
        None => at,
    };
    let paused_working = working_minutes_between(&cal, started, at);
    let new_total = state.total_paused_minutes + paused_working;
    conn.execute(
        &format!(
            "UPDATE {table} SET sla_paused = 0, sla_pause_started_at = NULL, sla_pause_source = NULL, total_paused_minutes = ?1 WHERE id = ?2"
        ),
        params![new_total, entity_id],
    )
    .map_err(ApiError::from)?;
    // Shift each evaluation due date and sync its paused total.
    let evals: Vec<(String, String, Option<String>)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, target, due_at FROM itsm_sla_evaluations WHERE entity_type = ?1 AND entity_id = ?2",
            )
            .map_err(ApiError::from)?;
        let q = stmt
            .query_map(params![entity_type, entity_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(ApiError::from)?;
        let mut v = Vec::new();
        for r in q {
            v.push(r.map_err(ApiError::from)?);
        }
        v
    };
    for (eval_id, target, due_at) in &evals {
        let new_due = match due_at {
            Some(d) => Some(
                add_working_minutes(&cal, parse_instant(d)?, paused_working)?.to_rfc3339(),
            ),
            None => None,
        };
        conn.execute(
            "UPDATE itsm_sla_evaluations SET paused_total_minutes = ?1, pause_started_at = NULL, due_at = ?2, updated_at = ?3 WHERE id = ?4",
            params![new_total, new_due, now_str(), eval_id],
        )
        .map_err(ApiError::from)?;
        if let Some(d) = &new_due {
            let col = match (entity_type, target.as_str()) {
                ("incident", "response") | ("request", "response") => "response_due_at",
                ("incident", _) => "resolution_due_at",
                _ => "fulfilment_due_at",
            };
            conn.execute(
                &format!("UPDATE {table} SET {col} = ?1 WHERE id = ?2"),
                params![d, entity_id],
            )
            .map_err(ApiError::from)?;
        }
    }
    Ok(Some(paused_working))
}

/// Evaluate SLA for one record: compute due dates from the applicable
/// policy + calendar, store them on the record and in evaluations,
/// and emit `itsm.sla.warning` / `itsm.sla.breached` / `itsm.sla.met`
/// events when the (explicit or current) evaluation time crosses a
/// threshold. `asOf` (RFC 3339) lets tests evaluate at a fixed time;
/// it defaults to now. The engine clock is the only clock.
pub fn evaluate_sla(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    // Evaluating writes deadlines/evaluations and may emit warning/
    // breach/met events (and accepts an explicit asOf), so a human
    // caller needs manage — read alone must not mutate SLA state.
    // ECA/workflow internal evaluation uses evaluate_sla_internal
    // under its service identity, unaffected by this gate.
    let ctx = engine.require_session(params, "itsm.sla.evaluate", Some(PERM_SLA_MANAGE))?;
    let entity_type = p_str(params, "entityType")?.to_string();
    if entity_type != "incident" && entity_type != "request" {
        return Err(ApiError::validation(
            "entityType must be 'incident' or 'request'",
        ));
    }
    let entity_id = p_str(params, "entityId")?.to_string();
    let as_of = match p_opt_str(params, "asOf") {
        Some(s) => parse_instant(s)?,
        None => chrono::Utc::now(),
    };
    // Rebaseline is explicit and human-only: it re-pins the record
    // to the policy/calendar versions current at this evaluation
    // and resets warned/breached history. Ordinary evaluation
    // keeps the pinned baseline.
    let rebaseline = p_bool(params, "rebaseline", false);
    evaluate_sla_internal(
        engine,
        &entity_type,
        &entity_id,
        as_of,
        &ctx,
        correlation_from(params).as_deref(),
        None,
        rebaseline,
    )
}

/// SLA evaluation callable without a session, for the ECA rules
/// engine (`system:eca`): the public `evaluate_sla` wrapper above
/// does the permission check for human callers; a rule action runs
/// with the service identity instead. `correlation` is carried onto
/// any warning/breach/met event the evaluation emits, and `causation`
/// (the triggering event id when run as an ECA action) becomes the
/// emitted event's causation_id, per the Step 5 rule that each action
/// emits its own event with causation_id = triggering event.
/// Internal callers never rebaseline.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_sla_internal(
    engine: &Engine,
    entity_type: &str,
    entity_id: &str,
    as_of: chrono::DateTime<chrono::Utc>,
    ctx: &SessionCtx,
    correlation: Option<&str>,
    causation: Option<&str>,
    rebaseline: bool,
) -> Result<Value, ApiError> {
    // Load the record: priority, created time, lifecycle, SLA fields.
    let (
        priority,
        created_at,
        lifecycle_state,
        sla_policy_id,
        category,
        catalog_item_id,
        is_terminal_success,
        record_assignment_group,
        record_manager_id,
        pending_reason,
    ) = if entity_type == "incident" {
        let row = itsm::load_incident(&engine.conn, entity_id, false)?;
        let terminal_success = matches!(row.lifecycle_state.as_str(), "resolved" | "closed");
        (
            row.priority.clone(),
            row.created_at.clone(),
            row.lifecycle_state.clone(),
            row.sla_policy_id.clone(),
            Some(row.category.clone()),
            None,
            terminal_success,
            row.assignment_group.clone(),
            row.major_incident_manager_id.clone(),
            row.pending_reason.clone(),
        )
    } else {
        let row = load_request(&engine.conn, entity_id, false)?;
        let terminal_success = matches!(row.lifecycle_state.as_str(), "fulfilled" | "closed");
        (
            "P3".to_string(),
            row.created_at.clone(),
            row.lifecycle_state.clone(),
            row.sla_policy_id.clone(),
            None,
            row.catalog_item_id.clone(),
            terminal_success,
            row.assignment_group.clone(),
            None,
            None,
        )
    };
    let table = sla_table(entity_type)?;
    let (policy, no_policy_reason) = applicable_policy(
        &engine.conn,
        entity_type,
        sla_policy_id.as_deref(),
        category.as_deref(),
        catalog_item_id.as_deref(),
    )?;
    let Some(pol) = policy else {
        // Honest no-SLA, persisted: the record's stored deadlines
        // and breach flags are cleared (they belong to a policy
        // that no longer applies) and sla_status records the
        // engine verdict, so the UI never has to guess "no policy"
        // from a null policy id. Evaluation history rows remain.
        let reason = no_policy_reason
            .unwrap_or_else(|| "no SLA applies to this record".to_string());
        in_tx(engine, |engine| {
            let clear = if entity_type == "incident" {
                "UPDATE itsm_incidents SET response_due_at = NULL, resolution_due_at = NULL, response_breached = 0, resolution_breached = 0, sla_status = 'no-policy', sla_evaluated_at = ?1 WHERE id = ?2"
            } else {
                "UPDATE itsm_requests SET response_due_at = NULL, fulfilment_due_at = NULL, response_breached = 0, fulfilment_breached = 0, sla_status = 'no-policy', sla_evaluated_at = ?1 WHERE id = ?2"
            };
            engine
                .conn
                .execute(clear, params![as_of.to_rfc3339(), entity_id])
                .map_err(ApiError::from)?;
            Ok(())
        })?;
        audit(
            engine,
            &ctx.username,
            "itsm.sla.evaluate",
            entity_id,
            "success",
            "no-policy",
        );
        return Ok(json!({
            "entityType": entity_type, "entityId": entity_id,
            "status": "no-policy",
            "slaPolicyId": Value::Null, "evaluatedAt": as_of.to_rfc3339(),
            "targets": [], "note": format!("no SLA applies to this record: {reason}"),
        }));
    };
    let current_cal = load_calendar(&engine.conn, &pol.calendar_id)?;
    let created_dt = parse_instant(&created_at)?;
    // pauseOnPendingRequester is incident-only (requests have no
    // pending-requester state); the effective value is what the
    // evaluation reports and pins.
    let pending_requester = entity_type == "incident"
        && lifecycle_state == "pending"
        && pending_reason.as_deref() == Some("awaiting-requester");
    let target_defs: Vec<(&str, Option<i64>)> = if entity_type == "incident" {
        vec![
            ("response", target_minutes(&pol.response_minutes_json, &priority)),
            (
                "resolution",
                target_minutes(&pol.resolution_minutes_json, &priority),
            ),
        ]
    } else {
        vec![
            ("response", target_minutes(&pol.response_minutes_json, &priority)),
            (
                "fulfilment",
                target_minutes(&pol.fulfilment_minutes_json, &priority),
            ),
        ]
    };
    let mut out_targets: Vec<Value> = Vec::new();
    let mut pinned_any = false;
    let mut effective_pause_on_pending = pol.pause_on_pending_requester && entity_type == "incident";
    let mut sla_paused_now = false;
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        let conn = &engine.conn;
        // --- pause clock reconciliation -------------------------
        // The pinned pause behaviour (when a baseline exists and
        // this is not a rebaseline) governs, not today's policy.
        let first_stored = stored_evaluation(conn, entity_type, entity_id, target_defs[0].0)?;
        if !rebaseline {
            if let Some(stored) = &first_stored {
                if stored.policy_id == pol.id {
                    if let Some(pinned_pause) = stored.pause_on_pending_requester {
                        effective_pause_on_pending = pinned_pause && entity_type == "incident";
                    }
                }
            }
        }
        let mut pause = sla_pause_state(conn, entity_type, entity_id)?.ok_or_else(|| {
            ApiError::validation(format!("{entity_type} not found: {entity_id}"))
        })?;
        if pending_requester && effective_pause_on_pending && !pause.paused {
            start_sla_pause(conn, entity_type, entity_id, "pending-requester", as_of)?;
            pause = sla_pause_state(conn, entity_type, entity_id)?.unwrap();
        } else if pending_requester
            && !effective_pause_on_pending
            && pause.paused
            && pause.pause_source.as_deref() == Some("pending-requester")
        {
            // Policy says the clock runs while pending: a pause
            // that exists only because of pending ends now. A
            // manual pause is untouched.
            stop_sla_pause(conn, entity_type, entity_id, as_of, Some("pending-requester"))?;
            pause = sla_pause_state(conn, entity_type, entity_id)?.unwrap();
        } else if pause.paused && pause.pause_started_at.is_none() {
            // Legacy paused flag, no start recorded: pin the start
            // at this evaluation rather than inventing an earlier
            // one; elapsed before now still counts.
            start_sla_pause(
                conn,
                entity_type,
                entity_id,
                pause.pause_source.as_deref().unwrap_or("manual"),
                as_of,
            )?;
            pause = sla_pause_state(conn, entity_type, entity_id)?.unwrap();
        }
        sla_paused_now = pause.paused;
        let paused_total = pause.total_paused_minutes;
        // Elapsed working time freezes at the pause start while
        // paused; completed paused working minutes never count.
        let clock_end = if pause.paused {
            match &pause.pause_started_at {
                Some(s) => parse_instant(s)?.min(as_of),
                None => as_of,
            }
        } else {
            as_of
        };
        for (target, current_minutes) in &target_defs {
            let stored = stored_evaluation(conn, entity_type, entity_id, target)?;
            // Pinned baseline: same policy, already pinned, no
            // explicit rebaseline -> target/warning/calendar come
            // from the pin, so policy/calendar edits do not move
            // this record. A policy switch rebaselines implicitly.
            let pinned = !rebaseline
                && stored
                    .as_ref()
                    .map(|st| {
                        st.policy_id == pol.id
                            && st.target_minutes.is_some()
                            && st.policy_version.is_some()
                    })
                    .unwrap_or(false);
            let (mins, warning_percent, cal, policy_version) = if pinned {
                let st = stored.as_ref().unwrap();
                pinned_any = true;
                (
                    st.target_minutes.unwrap(),
                    st.warning_percent.unwrap_or(pol.warning_percent),
                    st.calendar_snapshot_json
                        .as_deref()
                        .and_then(calendar_from_snapshot)
                        .unwrap_or_else(|| current_cal.clone()),
                    st.policy_version.unwrap(),
                )
            } else {
                let Some(mins) = current_minutes else {
                    continue;
                };
                (*mins, pol.warning_percent, current_cal.clone(), pol.version)
            };
            let reset_history = rebaseline
                || stored
                    .as_ref()
                    .map(|st| st.policy_id != pol.id)
                    .unwrap_or(false);
            // Due = created + target + completed paused working
            // minutes, on the (pinned) calendar. While paused the
            // stored due does not move; resume shifts it by the
            // paused working interval, and re-evaluation then
            // recomputes the same instant — never double-counted.
            let due = add_working_minutes(&cal, created_dt, mins + paused_total)?;
            let elapsed = working_minutes_between(&cal, created_dt, clock_end)
                .saturating_sub(paused_total);
            let prev_warned = if reset_history {
                None
            } else {
                stored.as_ref().and_then(|st| st.warned_at.clone())
            };
            let prev_breached = if reset_history {
                None
            } else {
                stored.as_ref().and_then(|st| st.breached_at.clone())
            };
            let (state, warned_at, breached_at) = if is_terminal_success {
                ("met", prev_warned.clone(), prev_breached.clone())
            } else if elapsed >= mins {
                (
                    "breached",
                    prev_warned.clone(),
                    Some(prev_breached.clone().unwrap_or_else(|| as_of.to_rfc3339())),
                )
            } else if elapsed * 100 >= mins * warning_percent {
                (
                    "warning",
                    Some(prev_warned.clone().unwrap_or_else(|| as_of.to_rfc3339())),
                    prev_breached.clone(),
                )
            } else {
                ("active", prev_warned.clone(), prev_breached.clone())
            };
            let prev_state = stored.as_ref().map(|st| st.state.clone());
            let pause_started = if pause.paused {
                pause.pause_started_at.clone()
            } else {
                None
            };
            upsert_evaluation(
                conn,
                entity_type,
                entity_id,
                &pol.id,
                target,
                Some(due.to_rfc3339()),
                state,
                warned_at.clone(),
                breached_at.clone(),
                paused_total,
                pause_started,
                policy_version,
                &cal,
                mins,
                warning_percent,
                effective_pause_on_pending,
                reset_history,
            )?;
            // Events fire once per transition into warning/breach/met.
            let event = match (state, prev_state.as_deref()) {
                ("breached", Some("breached"))
                | ("warning", Some("warning"))
                | ("met", Some("met")) => None,
                ("breached", _) => Some("itsm.sla.breached"),
                ("warning", _) => Some("itsm.sla.warning"),
                ("met", _) => Some("itsm.sla.met"),
                _ => None,
            };
            if let Some(ev) = event {
                let mut payload = json!({"policyId": pol.id, "target": target, "dueAt": due.to_rfc3339(), "elapsedMinutes": elapsed, "targetMinutes": mins});
                if let Some(grp) = &record_assignment_group {
                    payload["assignmentGroup"] = json!(grp);
                }
                if let Some(mgr) = &record_manager_id {
                    payload["managerId"] = json!(mgr);
                }
                enqueue_caused(
                    conn,
                    entity_type,
                    ev,
                    entity_id,
                    ctx,
                    correlation,
                    causation,
                    payload,
                )?;
            }
            // Store due dates on the record itself.
            let (col, breached_col) = match (entity_type, *target) {
                ("incident", "response") => ("response_due_at", "response_breached"),
                ("incident", _) => ("resolution_due_at", "resolution_breached"),
                ("request", "response") => ("response_due_at", "response_breached"),
                _ => ("fulfilment_due_at", "fulfilment_breached"),
            };
            conn.execute(
                &format!("UPDATE {table} SET {col} = ?1, {breached_col} = ?2 WHERE id = ?3"),
                params![
                    due.to_rfc3339(),
                    if state == "breached" { 1 } else { 0 },
                    entity_id
                ],
            )
            .map_err(ApiError::from)?;
            out_targets.push(json!({
                "target": target, "targetMinutes": mins,
                "dueAt": due.to_rfc3339(), "state": state,
                "elapsedMinutes": elapsed, "warnedAt": warned_at, "breachedAt": breached_at,
                "policyVersion": policy_version, "calendarVersion": cal.version,
                "pinned": pinned,
            }));
        }
        // Record the matched policy (scope matches included) and
        // the engine verdict, so status displays are engine data.
        conn.execute(
            &format!(
                "UPDATE {table} SET sla_policy_id = ?1, sla_status = 'evaluated', sla_evaluated_at = ?2 WHERE id = ?3"
            ),
            params![pol.id, as_of.to_rfc3339(), entity_id],
        )
        .map_err(ApiError::from)?;
        let _ = ctx_username;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.sla.evaluate",
        entity_id,
        "success",
        &pol.id,
    );
    Ok(json!({
        "entityType": entity_type, "entityId": entity_id,
        "status": "evaluated",
        "slaPolicyId": pol.id, "policyName": pol.name,
        "policyVersion": out_targets.first().and_then(|t| t.get("policyVersion")).cloned().unwrap_or(json!(pol.version)),
        "currentPolicyVersion": pol.version,
        "pinned": pinned_any, "rebaselined": rebaseline,
        "calendarId": pol.calendar_id, "calendarTimezone": current_cal.timezone,
        "pauseOnPendingRequester": effective_pause_on_pending,
        "slaPaused": sla_paused_now,
        "evaluatedAt": as_of.to_rfc3339(),
        "targets": out_targets,
    }))
}

pub fn list_sla_evaluations(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.sla.listEvaluations", Some(PERM_SLA_READ))?;
    let mut sql = "SELECT id, entity_type, entity_id, policy_id, target, due_at, state, warned_at, breached_at, paused_total_minutes, pause_started_at, evaluated_at, policy_version, calendar_id, calendar_version, target_minutes, warning_percent, pause_on_pending_requester FROM itsm_sla_evaluations WHERE 1=1".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(e) = p_opt_str(params, "entityType") {
        sql.push_str(" AND entity_type = ?");
        args.push(e.to_string());
    }
    if let Some(e) = p_opt_str(params, "entityId") {
        sql.push_str(" AND entity_id = ?");
        args.push(e.to_string());
    }
    if let Some(s) = p_opt_str(params, "state") {
        sql.push_str(" AND state = ?");
        args.push(s.to_string());
    }
    sql.push_str(" ORDER BY evaluated_at DESC LIMIT 200");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, Option<String>>(10)?,
                r.get::<_, String>(11)?,
                r.get::<_, Option<i64>>(12)?,
                r.get::<_, Option<String>>(13)?,
                r.get::<_, Option<i64>>(14)?,
                r.get::<_, Option<i64>>(15)?,
                r.get::<_, Option<i64>>(16)?,
                r.get::<_, Option<i64>>(17)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, et, eid, pid, target, due, state, warned, breached, paused, pstarted, eval, policy_version, calendar_id, calendar_version, target_minutes, warning_percent, pause_on_pending) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "entityType": et, "entityId": eid, "policyId": pid,
            "target": target, "dueAt": due, "state": state,
            "warnedAt": warned, "breachedAt": breached,
            "pausedTotalMinutes": paused, "pauseStartedAt": pstarted,
            "evaluatedAt": eval,
            "policyVersion": policy_version, "calendarId": calendar_id,
            "calendarVersion": calendar_version, "targetMinutes": target_minutes,
            "warningPercent": warning_percent,
            "pauseOnPendingRequester": pause_on_pending.map(|v| v != 0),
        }));
    }
    Ok(Value::Array(out))
}

/// Pause the SLA clock for a record. The pause start/source are
/// persisted on the record (so pausing before the first evaluation
/// still stops the clock) and mirrored onto evaluations. Pausing
/// an already-paused record is idempotent and keeps the original
/// start. The record must exist.
pub fn pause_sla(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.sla.pause", Some(PERM_SLA_MANAGE))?;
    let entity_type = p_str(params, "entityType")?.to_string();
    let entity_id = p_str(params, "entityId")?.to_string();
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    sla_table(&entity_type)?;
    let mut already_paused = false;
    in_tx(engine, |engine| {
        let started = start_sla_pause(
            &engine.conn,
            &entity_type,
            &entity_id,
            "manual",
            chrono::Utc::now(),
        )?;
        already_paused = !started;
        if started {
            enqueue(
                &engine.conn,
                &entity_type,
                "itsm.sla.paused",
                &entity_id,
                &ctx,
                params,
                json!({"entityType": entity_type, "entityId": entity_id, "slaPaused": true, "reason": reason}),
            )?;
        }
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.sla.pause",
        &entity_id,
        "success",
        &reason,
    );
    Ok(json!({"entityType": entity_type, "entityId": entity_id, "slaPaused": true, "alreadyPaused": already_paused}))
}

/// Resume the SLA clock: the paused interval counts in *working*
/// minutes on the pinned calendar, is added once to the record
/// total, and due dates shift forward by that many working
/// minutes (never backdated away, never double-counted on the
/// next evaluation).
pub fn resume_sla(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.sla.resume", Some(PERM_SLA_MANAGE))?;
    let entity_type = p_str(params, "entityType")?.to_string();
    let entity_id = p_str(params, "entityId")?.to_string();
    sla_table(&entity_type)?;
    let mut paused_minutes = 0i64;
    in_tx(engine, |engine| {
        match stop_sla_pause(
            &engine.conn,
            &entity_type,
            &entity_id,
            chrono::Utc::now(),
            None,
        )? {
            Some(minutes) => paused_minutes = minutes,
            None => {
                return Err(ApiError::validation(
                    "SLA is not paused for this record",
                ))
            }
        }
        enqueue(
            &engine.conn,
            &entity_type,
            "itsm.sla.resumed",
            &entity_id,
            &ctx,
            params,
            json!({"entityType": entity_type, "entityId": entity_id, "slaPaused": false, "pausedMinutes": paused_minutes}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.sla.resume",
        &entity_id,
        "success",
        &format!("paused {paused_minutes} working minutes"),
    );
    Ok(
        json!({"entityType": entity_type, "entityId": entity_id, "slaPaused": false, "pausedMinutes": paused_minutes}),
    )
}

// ---------------------------------------------------------------------------
// Knowledge (domain model §6)
// ---------------------------------------------------------------------------

pub const KB_STATES: &[&str] = &["draft", "review", "published", "expired", "archived"];

const KB_ARTICLE_COLS: &str = "id, number, current_version, state, visibility, created_by, created_at, updated_by, updated_at, deleted_at, deleted_by";

#[derive(Debug, Clone)]
pub struct KbArticle {
    pub id: String,
    pub number: String,
    pub current_version: i64,
    pub state: String,
    pub visibility: String,
    pub created_by: String,
    pub created_at: String,
    pub updated_by: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
    pub deleted_by: Option<String>,
}

impl KbArticle {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            number: r.get(1)?,
            current_version: r.get(2)?,
            state: r.get(3)?,
            visibility: r.get(4)?,
            created_by: r.get(5)?,
            created_at: r.get(6)?,
            updated_by: r.get(7)?,
            updated_at: r.get(8)?,
            deleted_at: r.get(9)?,
            deleted_by: r.get(10)?,
        })
    }
}

#[derive(Debug, Clone)]
pub struct KbRevision {
    pub id: String,
    pub article_id: String,
    pub version: i64,
    pub title: String,
    pub summary: String,
    pub body: String,
    pub category: String,
    pub tags_json: String,
    pub visibility: String,
    pub state: String,
    pub author_id: String,
    pub reviewer_id: Option<String>,
    pub review_due_at: Option<String>,
    pub published_at: Option<String>,
    pub created_at: String,
}

impl KbRevision {
    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            article_id: r.get(1)?,
            version: r.get(2)?,
            title: r.get(3)?,
            summary: r.get(4)?,
            body: r.get(5)?,
            category: r.get(6)?,
            tags_json: r.get(7)?,
            visibility: r.get(8)?,
            state: r.get(9)?,
            author_id: r.get(10)?,
            reviewer_id: r.get(11)?,
            review_due_at: r.get(12)?,
            published_at: r.get(13)?,
            created_at: r.get(14)?,
        })
    }
}

const KB_REVISION_COLS: &str = "id, article_id, version, title, summary, body, category, tags_json, visibility, state, author_id, reviewer_id, review_due_at, published_at, created_at";

fn load_kb_article(
    conn: &Connection,
    id_or_number: &str,
    include_deleted: bool,
) -> Result<KbArticle, ApiError> {
    let sql = format!(
        "SELECT {KB_ARTICLE_COLS} FROM itsm_knowledge_articles WHERE id = ?1 OR number = ?1"
    );
    let row = conn
        .query_row(&sql, params![id_or_number], KbArticle::from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::validation(format!("Knowledge article not found: {id_or_number}"))
        })?;
    if row.deleted_at.is_some() && !include_deleted {
        return Err(ApiError::validation(format!(
            "Knowledge article not found: {id_or_number}"
        )));
    }
    Ok(row)
}

fn load_kb_revision(
    conn: &Connection,
    article_id: &str,
    version: Option<i64>,
) -> Result<KbRevision, ApiError> {
    let sql = match version {
        Some(_) => format!("SELECT {KB_REVISION_COLS} FROM itsm_knowledge_revisions WHERE article_id = ?1 AND version = ?2"),
        None => format!("SELECT {KB_REVISION_COLS} FROM itsm_knowledge_revisions WHERE article_id = ?1 ORDER BY version DESC LIMIT 1"),
    };
    let mut stmt = conn.prepare(&sql).map_err(ApiError::from)?;
    let row = match version {
        Some(v) => stmt
            .query_row(params![article_id, v], KbRevision::from_row)
            .optional()
            .map_err(ApiError::from)?,
        None => stmt
            .query_row(params![article_id], KbRevision::from_row)
            .optional()
            .map_err(ApiError::from)?,
    };
    row.ok_or_else(|| {
        ApiError::validation(format!(
            "Knowledge revision not found for article {article_id}"
        ))
    })
}

fn kb_revision_json(rev: &KbRevision) -> Value {
    json!({
        "id": rev.id, "articleId": rev.article_id, "version": rev.version,
        "title": rev.title, "summary": rev.summary, "body": rev.body,
        "category": rev.category,
        "tags": serde_json::from_str::<Vec<String>>(&rev.tags_json).unwrap_or_default(),
        "visibility": rev.visibility, "state": rev.state,
        "authorId": rev.author_id, "reviewerId": rev.reviewer_id,
        "reviewDueAt": rev.review_due_at, "publishedAt": rev.published_at,
        "createdAt": rev.created_at,
    })
}

fn kb_feedback_counts(
    conn: &Connection,
    article_id: &str,
    version: i64,
) -> Result<(i64, i64), ApiError> {
    let (helpful, not_helpful): (i64, i64) = conn
        .query_row(
            "SELECT COALESCE(SUM(CASE WHEN helpful = 1 THEN 1 ELSE 0 END), 0), COALESCE(SUM(CASE WHEN helpful = 0 THEN 1 ELSE 0 END), 0) FROM itsm_knowledge_feedback WHERE article_id = ?1 AND article_version = ?2",
            params![article_id, version],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(ApiError::from)?;
    Ok((helpful, not_helpful))
}

fn kb_links(conn: &Connection, article_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut stmt = conn
        .prepare("SELECT id, article_version, target_type, target_id, created_by, created_at FROM itsm_knowledge_links WHERE article_id = ?1 ORDER BY created_at ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![article_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, version, target_type, target_id, by, at) = row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "articleVersion": version, "targetType": target_type,
            "targetId": target_id, "createdBy": by, "createdAt": at,
        }));
    }
    Ok(out)
}

fn kb_json(engine: &Engine, article: &KbArticle, revision: &KbRevision) -> Result<Value, ApiError> {
    let (helpful, not_helpful) = kb_feedback_counts(&engine.conn, &article.id, revision.version)?;
    // Stale-article review: past the review date the article is
    // flagged review-overdue, never silently unpublished.
    let review_overdue = match &revision.review_due_at {
        Some(due) => parse_instant(due)
            .map(|dt| chrono::Utc::now() > dt && revision.state == "published")
            .unwrap_or(false),
        None => false,
    };
    Ok(json!({
        "id": article.id, "number": article.number,
        "currentVersion": article.current_version, "state": article.state,
        "visibility": article.visibility,
        "createdBy": article.created_by, "createdAt": article.created_at,
        "updatedBy": article.updated_by, "updatedAt": article.updated_at,
        "deletedAt": article.deleted_at, "deletedBy": article.deleted_by,
        "revision": kb_revision_json(revision),
        "helpfulVotes": helpful, "notHelpfulVotes": not_helpful,
        "reviewOverdue": review_overdue,
        "links": kb_links(&engine.conn, &article.id)?,
        "customFields": Value::Object(cf_values_of(&engine.conn, "knowledge", &article.id)?),
    }))
}

fn parse_kb_tags(params: &Value) -> Result<Vec<String>, ApiError> {
    let Some(v) = params.get("tags") else {
        return Ok(Vec::new());
    };
    let arr = v
        .as_array()
        .ok_or_else(|| ApiError::validation("tags must be an array of strings"))?;
    if arr.len() > 20 {
        return Err(ApiError::validation("tags: at most 20 tags"));
    }
    let mut out = Vec::new();
    for t in arr {
        let s = valid_text(
            t.as_str()
                .ok_or_else(|| ApiError::validation("tags must be strings"))?,
            "tag",
            50,
        )?;
        if !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

pub fn create_knowledge(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "itsm.knowledge.create", Some(PERM_KNOWLEDGE_WRITE))?;
    let title = valid_text(p_str(params, "title")?, "title", 500)?;
    let summary =
        valid_text(p_opt_str(params, "summary").unwrap_or(""), "summary", 2000).unwrap_or_default();
    let body = valid_text(p_str(params, "body")?, "body", 262_144)?;
    let category = valid_text(
        p_opt_str(params, "category").unwrap_or("general"),
        "category",
        100,
    )?;
    let tags = parse_kb_tags(params)?;
    let visibility = p_opt_str(params, "visibility").unwrap_or("internal");
    if visibility != "internal" && visibility != "requester-visible" {
        return Err(ApiError::validation(
            "visibility must be 'internal' or 'requester-visible'",
        ));
    }
    let review_due_at = match p_opt_str(params, "reviewDueAt") {
        Some(d) => {
            parse_instant(d)?;
            Some(d.to_string())
        }
        None => None,
    };
    let ctx_username = ctx.username.clone();
    let id = in_tx(engine, |engine| {
        let id = crypto::new_uuid();
        let number = next_number(&engine.conn, "itsm_seq_kb", "KB")?;
        engine
            .conn
            .execute(
                "INSERT INTO itsm_knowledge_articles(id, number, current_version, state, visibility, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, 1, 'draft', ?3, ?4, ?5, ?4, ?5)",
                params![id, number, visibility, ctx_username, now_str()],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "INSERT INTO itsm_knowledge_revisions(id, article_id, version, title, summary, body, category, tags_json, visibility, state, author_id, review_due_at, created_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, 'draft', ?9, ?10, ?11)",
                params![
                    crypto::new_uuid(),
                    id,
                    title,
                    summary,
                    body,
                    category,
                    serde_json::to_string(&tags).unwrap_or_else(|_| "[]".to_string()),
                    visibility,
                    ctx_username,
                    review_due_at,
                    now_str(),
                ],
            )
            .map_err(ApiError::from)?;
        if let Some(problem_id) = p_opt_str(params, "sourceProblemId") {
            engine
                .conn
                .execute(
                    "INSERT OR IGNORE INTO itsm_knowledge_links(id, article_id, article_version, target_type, target_id, created_by, created_at) VALUES (?1, ?2, 1, 'problem', ?3, ?4, ?5)",
                    params![crypto::new_uuid(), id, problem_id, ctx_username, now_str()],
                )
                .map_err(ApiError::from)?;
        }
        enqueue(
            &engine.conn,
            "knowledge",
            "itsm.knowledge.created",
            &id,
            &ctx,
            params,
            json!({"number": number, "category": category}),
        )?;
        Ok(id)
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.knowledge.create",
        &id,
        "success",
        "",
    );
    let article = load_kb_article(&engine.conn, &id, false)?;
    let revision = load_kb_revision(&engine.conn, &id, Some(1))?;
    kb_json(engine, &article, &revision)
}

pub fn get_knowledge(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.knowledge.get", Some(PERM_KNOWLEDGE_READ))?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        p_bool(params, "includeDeleted", false),
    )?;
    let revision = load_kb_revision(&engine.conn, &article.id, p_opt_i64(params, "version"))?;
    kb_json(engine, &article, &revision)
}

pub fn list_knowledge(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "itsm.knowledge.list", Some(PERM_KNOWLEDGE_READ))?;
    let mut sql =
        format!("SELECT {KB_ARTICLE_COLS} FROM itsm_knowledge_articles WHERE deleted_at IS NULL");
    let mut args: Vec<String> = Vec::new();
    if let Some(s) = p_opt_str(params, "state") {
        if !KB_STATES.contains(&s) {
            return Err(ApiError::validation(format!("Unknown state: {s}")));
        }
        sql.push_str(" AND state = ?");
        args.push(s.to_string());
    }
    if let Some(c) = p_opt_str(params, "category") {
        sql.push_str(" AND id IN (SELECT article_id FROM itsm_knowledge_revisions WHERE category = ? AND version = itsm_knowledge_articles.current_version)");
        args.push(c.to_string());
    }
    if let Some(v) = p_opt_str(params, "visibility") {
        sql.push_str(" AND visibility = ?");
        args.push(v.to_string());
    }
    sql.push_str(" ORDER BY updated_at DESC LIMIT 200");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), KbArticle::from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let article = row.map_err(ApiError::from)?;
        let revision = load_kb_revision(&engine.conn, &article.id, None)?;
        out.push(kb_json(engine, &article, &revision)?);
    }
    Ok(Value::Array(out))
}

/// Editing a published article creates a NEW revision (draft); old
/// revisions are retained and links pin the version they used.
pub fn update_knowledge(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "itsm.knowledge.update", Some(PERM_KNOWLEDGE_WRITE))?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    if article.state == "archived" {
        return Err(ApiError::validation(
            "An archived article cannot be edited (archived is terminal for that version); create a new article instead",
        ));
    }
    let current = load_kb_revision(&engine.conn, &article.id, None)?;
    let title = match p_opt_str(params, "title") {
        Some(t) => valid_text(t, "title", 500)?,
        None => current.title.clone(),
    };
    let summary = match p_opt_str(params, "summary") {
        Some(s) => valid_text(s, "summary", 2000)?,
        None => current.summary.clone(),
    };
    let body = match p_opt_str(params, "body") {
        Some(b) => valid_text(b, "body", 262_144)?,
        None => current.body.clone(),
    };
    let category = match p_opt_str(params, "category") {
        Some(c) => valid_text(c, "category", 100)?,
        None => current.category.clone(),
    };
    let tags = match params.get("tags") {
        Some(_) => parse_kb_tags(params)?,
        None => serde_json::from_str(&current.tags_json).unwrap_or_default(),
    };
    let visibility = match p_opt_str(params, "visibility") {
        Some(v) => {
            if v != "internal" && v != "requester-visible" {
                return Err(ApiError::validation(
                    "visibility must be 'internal' or 'requester-visible'",
                ));
            }
            v.to_string()
        }
        None => current.visibility.clone(),
    };
    let new_version = article.current_version + 1;
    let ctx_username = ctx.username.clone();
    let article_id = article.id.clone();
    let article_number = article.number.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO itsm_knowledge_revisions(id, article_id, version, title, summary, body, category, tags_json, visibility, state, author_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'draft', ?10, ?11)",
                params![
                    crypto::new_uuid(),
                    article_id,
                    new_version,
                    title,
                    summary,
                    body,
                    category,
                    serde_json::to_string(&tags).unwrap_or_else(|_| "[]".to_string()),
                    visibility,
                    ctx_username,
                    now_str(),
                ],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE itsm_knowledge_articles SET current_version = ?1, state = 'draft', visibility = ?2, updated_by = ?3, updated_at = ?4 WHERE id = ?5",
                params![new_version, visibility, ctx_username, now_str(), article_id],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "knowledge",
            "itsm.knowledge.updated",
            &article_id,
            &ctx,
            params,
            json!({"number": article_number, "version": new_version}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.knowledge.update",
        &article.id,
        "success",
        &format!("v{new_version}"),
    );
    let article = load_kb_article(&engine.conn, &article.id, false)?;
    let revision = load_kb_revision(&engine.conn, &article.id, Some(new_version))?;
    kb_json(engine, &article, &revision)
}

fn set_kb_revision_state(
    engine: &Engine,
    ctx: &SessionCtx,
    params: &Value,
    article: &KbArticle,
    version: i64,
    to: &str,
) -> Result<Value, ApiError> {
    let ctx_username = ctx.username.clone();
    let article_id = article.id.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_knowledge_revisions SET state = ?1 WHERE article_id = ?2 AND version = ?3",
                params![to, article_id, version],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE itsm_knowledge_articles SET state = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4 AND current_version = ?5",
                params![to, ctx_username, now_str(), article_id, version],
            )
            .map_err(ApiError::from)?;
        // Kafka expansion (2026-12-02): the revision-state transition
        // emits its own specific event, not the broad .updated — the
        // transition is the fact (submit for review / archive /
        // expire), and .updated is not also emitted for the same call
        // (no double-emission). Any future state falls back to
        // .updated so a new state can never silently emit nothing.
        let event_type = match to {
            "review" => "itsm.knowledge.submitted_for_review",
            "archived" => "itsm.knowledge.archived",
            "expired" => "itsm.knowledge.expired",
            _ => "itsm.knowledge.updated",
        };
        enqueue(
            &engine.conn,
            "knowledge",
            event_type,
            &article_id,
            ctx,
            params,
            json!({"number": article.number, "version": version, "fromState": article.state, "toState": to}),
        )?;
        Ok(())
    })?;
    let _ = params;
    let article = load_kb_article(&engine.conn, &article.id, false)?;
    let revision = load_kb_revision(&engine.conn, &article.id, Some(version))?;
    kb_json(engine, &article, &revision)
}

pub fn submit_knowledge_for_review(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.knowledge.submitForReview",
        Some(PERM_KNOWLEDGE_WRITE),
    )?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let revision = load_kb_revision(&engine.conn, &article.id, p_opt_i64(params, "version"))?;
    if revision.state != "draft" {
        return Err(ApiError::validation(format!(
            "Only a draft can be submitted for review; this revision is '{}'",
            revision.state
        )));
    }
    set_kb_revision_state(engine, &ctx, params, &article, revision.version, "review")
}

/// Publish a reviewed article. The reviewer must differ from the
/// author (separation of duties, engine-enforced). When an approval
/// instance exists for the article it must be approved; nothing
/// auto-publishes.
pub fn publish_knowledge(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "itsm.knowledge.publish", Some(PERM_KNOWLEDGE_WRITE))?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let revision = load_kb_revision(&engine.conn, &article.id, p_opt_i64(params, "version"))?;
    if revision.state != "review" {
        return Err(ApiError::validation(format!(
            "Only a revision in 'review' can be published; this revision is '{}' (submit it for review first)",
            revision.state
        )));
    }
    let reviewer = p_str(params, "reviewerId")?.to_string();
    if reviewer == revision.author_id {
        return Err(ApiError::denied(
            "SoD: the reviewer must differ from the author (publication requires a distinct reviewer)",
        ));
    }
    if user_lookup(&engine.conn, &reviewer)?.is_none() {
        return Err(ApiError::validation(format!(
            "Reviewer not found: {reviewer}"
        )));
    }
    // When an approval instance was requested for this article, it
    // must be approved — unknown/missing approval is never approval.
    if let Some(approval_id) = p_opt_str(params, "approvalId") {
        let ap = load_approval(&engine.conn, approval_id)?;
        if ap.record_type != "knowledge" || ap.record_id != article.id {
            return Err(ApiError::validation(
                "approvalId does not belong to this article",
            ));
        }
        if ap.state != "approved" {
            return Err(ApiError::validation(format!(
                "Approval instance is '{}', not approved; publishing is refused",
                ap.state
            )));
        }
    }
    let ctx_username = ctx.username.clone();
    let article_id = article.id.clone();
    let article_number = article.number.clone();
    let version = revision.version;
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_knowledge_revisions SET state = 'published', reviewer_id = ?1, published_at = ?2 WHERE article_id = ?3 AND version = ?4",
                params![reviewer, now_str(), article_id, version],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE itsm_knowledge_articles SET state = 'published', updated_by = ?1, updated_at = ?2 WHERE id = ?3",
                params![ctx_username, now_str(), article_id],
            )
            .map_err(ApiError::from)?;
        let linked_record_ids: Vec<String> = {
            let mut stmt = engine.conn.prepare(
                "SELECT target_id FROM itsm_knowledge_links WHERE article_id = ?1 AND article_version = ?2 ORDER BY created_at ASC",
            )
            .map_err(ApiError::from)?;
            let rows = stmt
                .query_map(params![article_id, version], |r| r.get::<_, String>(0))
                .map_err(ApiError::from)?;
            let mut v = Vec::new();
            for r in rows {
                v.push(r.map_err(ApiError::from)?);
            }
            v
        };
        enqueue(
            &engine.conn,
            "knowledge",
            "itsm.knowledge.published",
            &article_id,
            &ctx,
            params,
            json!({"number": article_number, "version": version, "publishedBy": reviewer, "authorId": revision.author_id, "linkedRecordIds": linked_record_ids}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.knowledge.publish",
        &article.id,
        "success",
        &format!("v{version}"),
    );
    let article = load_kb_article(&engine.conn, &article.id, false)?;
    let revision = load_kb_revision(&engine.conn, &article.id, Some(version))?;
    kb_json(engine, &article, &revision)
}

/// Request an approval instance for a knowledge article (shared
/// approval service). Publishing then requires the instance to be
/// approved (pass approvalId to publish).
pub fn request_knowledge_approval(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.knowledge.requestApproval",
        Some(PERM_KNOWLEDGE_WRITE),
    )?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let policy = parse_approval_policy(params)?;
    let article_id = article.id.clone();
    let article_number = article.number.clone();
    let ctx_username = ctx.username.clone();
    let approval_id = in_tx(engine, |engine| {
        let approval_id = create_approval_instance(
            &engine.conn,
            "knowledge",
            &article_id,
            &article_number,
            &policy,
            &ctx_username,
        )?;
        enqueue(
            &engine.conn,
            "approval",
            "itsm.approval.requested",
            &approval_id,
            &ctx,
            params,
            json!({"approvalId": approval_id, "recordType": "knowledge", "recordId": article_id}),
        )?;
        Ok(approval_id)
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.knowledge.requestApproval",
        &article.id,
        "success",
        &approval_id,
    );
    let row = load_approval(&engine.conn, &approval_id)?;
    approval_json(&row, &engine.conn)
}

pub fn archive_knowledge(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "itsm.knowledge.archive", Some(PERM_KNOWLEDGE_WRITE))?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let revision = load_kb_revision(&engine.conn, &article.id, p_opt_i64(params, "version"))?;
    if revision.state == "archived" {
        return Err(ApiError::validation("This revision is already archived"));
    }
    set_kb_revision_state(engine, &ctx, params, &article, revision.version, "archived")
}

pub fn expire_knowledge(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "itsm.knowledge.expire", Some(PERM_KNOWLEDGE_WRITE))?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let revision = load_kb_revision(&engine.conn, &article.id, p_opt_i64(params, "version"))?;
    if revision.state != "published" {
        return Err(ApiError::validation(format!(
            "Only a published revision can expire; this revision is '{}'",
            revision.state
        )));
    }
    set_kb_revision_state(engine, &ctx, params, &article, revision.version, "expired")
}

pub fn add_knowledge_feedback(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.knowledge.addFeedback",
        Some(PERM_KNOWLEDGE_READ),
    )?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let revision = load_kb_revision(&engine.conn, &article.id, p_opt_i64(params, "version"))?;
    if revision.state != "published" {
        return Err(ApiError::validation(
            "Feedback is only accepted on published articles",
        ));
    }
    let helpful = params
        .get("helpful")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| ApiError::validation("helpful (true/false) is required"))?;
    let note =
        valid_text(p_opt_str(params, "note").unwrap_or(""), "note", 2000).unwrap_or_default();
    let ctx_username = ctx.username.clone();
    let article_id = article.id.clone();
    let version = revision.version;
    let feedback_id = crypto::new_uuid();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO itsm_knowledge_feedback(id, article_id, article_version, helpful, note, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![feedback_id, article_id, version, helpful as i64, note, ctx_username, now_str()],
            )
            .map_err(ApiError::from)?;
        // Kafka expansion (2026-12-02): feedback is its own event,
        // not a broad .updated — the article itself did not change.
        enqueue(
            &engine.conn,
            "knowledge",
            "itsm.knowledge.feedback_recorded",
            &article_id,
            &ctx,
            params,
            json!({"number": article.number, "version": version, "feedbackId": feedback_id, "helpful": helpful}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.knowledge.addFeedback",
        &article.id,
        "success",
        "",
    );
    let article = load_kb_article(&engine.conn, &article.id, false)?;
    let revision = load_kb_revision(&engine.conn, &article.id, Some(version))?;
    kb_json(engine, &article, &revision)
}

pub fn link_knowledge_record(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "itsm.knowledge.linkRecord",
        Some(PERM_KNOWLEDGE_WRITE),
    )?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let target_type = p_str(params, "targetType")?.to_string();
    if !["incident", "problem", "request", "change", "ci"].contains(&target_type.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown targetType: {target_type}"
        )));
    }
    let target_id = p_str(params, "targetId")?.to_string();
    if !record_reference_exists(&engine.conn, &target_type, &target_id)? {
        return Err(ApiError::validation(format!(
            "Target {target_type} record not found: {target_id}"
        )));
    }
    let ctx_username = ctx.username.clone();
    let article_id = article.id.clone();
    let version = article.current_version;
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT OR IGNORE INTO itsm_knowledge_links(id, article_id, article_version, target_type, target_id, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![crypto::new_uuid(), article_id, version, target_type, target_id, ctx_username, now_str()],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "knowledge",
            "itsm.knowledge.updated",
            &article_id,
            &ctx,
            params,
            json!({"number": article.number, "version": version, "linkedRecordIds": [target_id], "targetType": target_type}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.knowledge.linkRecord",
        &article.id,
        "success",
        &target_type,
    );
    let article = load_kb_article(&engine.conn, &article.id, false)?;
    let revision = load_kb_revision(&engine.conn, &article.id, None)?;
    kb_json(engine, &article, &revision)
}

pub fn list_knowledge_revisions(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "itsm.knowledge.listRevisions",
        Some(PERM_KNOWLEDGE_READ),
    )?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let mut stmt = engine
        .conn
        .prepare(&format!("SELECT {KB_REVISION_COLS} FROM itsm_knowledge_revisions WHERE article_id = ?1 ORDER BY version DESC"))
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![article.id], KbRevision::from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(kb_revision_json(&row.map_err(ApiError::from)?));
    }
    Ok(Value::Array(out))
}

pub fn delete_knowledge(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "itsm.knowledge.delete", Some(PERM_RECORD_DELETE))?;
    let article = load_kb_article(
        &engine.conn,
        p_str(params, "id").or_else(|_| p_str(params, "number"))?,
        false,
    )?;
    let reason = valid_text(p_str(params, "reason")?, "reason", 2000)?;
    let article_id = article.id.clone();
    let ctx_username = ctx.username.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE itsm_knowledge_articles SET deleted_at = ?1, deleted_by = ?2 WHERE id = ?3",
                params![now_str(), ctx_username, article_id],
            )
            .map_err(ApiError::from)?;
        enqueue(
            &engine.conn,
            "knowledge",
            "itsm.knowledge.deleted",
            &article_id,
            &ctx,
            params,
            json!({"number": article.number, "reason": reason}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &ctx.username,
        "itsm.knowledge.delete",
        &article.id,
        "success",
        &reason,
    );
    Ok(json!({"id": article.id, "number": article.number, "deleted": true}))
}

#[cfg(test)]
mod sla_tests {
    use super::*;

    fn us_eastern_calendar() -> SlaCalendar {
        // US Eastern, Mon-Fri 09:00-17:00 local, with the real 2026
        // DST transitions. No chrono-tz: transitions are explicit.
        SlaCalendar {
            id: "cal-us-eastern".to_string(),
            name: "US Eastern business hours".to_string(),
            timezone: "America/New_York".to_string(),
            offset_minutes: -300,
            dst_transitions_json: serde_json::to_string(&[
                json!({"at": "2026-03-08T07:00:00Z", "offsetMinutesAfter": -240}),
                json!({"at": "2026-11-01T06:00:00Z", "offsetMinutesAfter": -300}),
            ])
            .unwrap(),
            working_hours_json: serde_json::to_string(&json!({
                "1": [540, 1020], "2": [540, 1020], "3": [540, 1020],
                "4": [540, 1020], "5": [540, 1020],
            }))
            .unwrap(),
            holidays_json: "[]".to_string(),
            active: true,
            version: 1,
        }
    }

    #[test]
    fn dst_spring_forward_due_date() {
        let cal = us_eastern_calendar();
        // Friday 2026-03-06 11:00 EST (16:00Z). 480 working minutes:
        // Fri 11:00-17:00 EST = 360 min, then Mon 09:00-11:00 EDT =
        // 120 min -> Mon 2026-03-09 11:00 EDT = 15:00Z. A fixed-offset
        // calculation would wrongly give 16:00Z.
        let start = parse_instant("2026-03-06T16:00:00Z").unwrap();
        let due = add_working_minutes(&cal, start, 480).unwrap();
        assert_eq!(due.to_rfc3339(), "2026-03-09T15:00:00+00:00");
    }

    #[test]
    fn dst_fall_back_due_date() {
        let cal = us_eastern_calendar();
        // Friday 2026-10-30 11:00 EDT (15:00Z). 480 working minutes:
        // Fri 11:00-17:00 EDT = 360 min, then Mon 09:00-11:00 EST =
        // 120 min -> Mon 2026-11-02 11:00 EST = 16:00Z. A fixed-offset
        // calculation would wrongly give 15:00Z.
        let start = parse_instant("2026-10-30T15:00:00Z").unwrap();
        let due = add_working_minutes(&cal, start, 480).unwrap();
        assert_eq!(due.to_rfc3339(), "2026-11-02T16:00:00+00:00");
    }

    #[test]
    fn dst_offset_lookup_follows_transitions() {
        let cal = us_eastern_calendar();
        assert_eq!(
            offset_at(&cal, parse_instant("2026-03-08T06:59:00Z").unwrap()),
            -300
        );
        assert_eq!(
            offset_at(&cal, parse_instant("2026-03-08T07:00:00Z").unwrap()),
            -240
        );
        assert_eq!(
            offset_at(&cal, parse_instant("2026-11-01T05:59:00Z").unwrap()),
            -240
        );
        assert_eq!(
            offset_at(&cal, parse_instant("2026-11-01T06:00:00Z").unwrap()),
            -300
        );
    }

    #[test]
    fn twenty_four_seven_calendar_is_plain_duration() {
        let cal = SlaCalendar {
            id: "cal-24x7".to_string(),
            name: "24x7".to_string(),
            timezone: "UTC".to_string(),
            offset_minutes: 0,
            dst_transitions_json: "[]".to_string(),
            working_hours_json: "{}".to_string(),
            holidays_json: "[]".to_string(),
            active: true,
            version: 1,
        };
        let start = parse_instant("2026-03-06T16:00:00Z").unwrap();
        let due = add_working_minutes(&cal, start, 60).unwrap();
        assert_eq!(due.to_rfc3339(), "2026-03-06T17:00:00+00:00");
        assert_eq!(working_minutes_between(&cal, start, due), 60);
    }

    #[test]
    fn holiday_moves_due_date_to_next_working_day() {
        let mut cal = us_eastern_calendar();
        cal.holidays_json =
            serde_json::to_string(&[json!({"date": "2026-03-09", "name": "Company day"})]).unwrap();
        // Friday 2026-03-06 16:00 EST (21:00Z). 60 working minutes:
        // Fri has 60 min left (16:00-17:00 EST) -> due Fri 17:00 EST.
        let start = parse_instant("2026-03-06T21:00:00Z").unwrap();
        let due = add_working_minutes(&cal, start, 60).unwrap();
        assert_eq!(due.to_rfc3339(), "2026-03-06T22:00:00+00:00");
        // 120 working minutes: Fri 60 min, Mon is a holiday, so the
        // remaining 60 land Tue 09:00-10:00 EDT = 13:00-14:00Z.
        let due = add_working_minutes(&cal, start, 120).unwrap();
        assert_eq!(due.to_rfc3339(), "2026-03-10T14:00:00+00:00");
    }
}
