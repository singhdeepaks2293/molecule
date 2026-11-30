//! Versioned, forward-only SQLite schema migrations.
//!
//! The engine owns a single SQLite file (`molecule.db`). Its schema evolves
//! only through migrations listed in [`MIGRATIONS`], applied in order at
//! engine startup by [`run_migrations`], before the engine answers any
//! request. Rules:
//!
//! * Forward-only: there is no downgrade path. A migration that must be
//!   undone is undone by a new, later migration.
//! * One transaction per migration: if a migration's SQL fails, its
//!   transaction rolls back, nothing is recorded for that version, and
//!   startup aborts with a clear error instead of a half-migrated DB.
//!   Re-running after fixing the cause resumes from the failed version.
//! * Idempotent re-runs: a version already recorded with a matching
//!   checksum is skipped. A recorded version whose checksum no longer
//!   matches the code is a startup error — applied migrations are never
//!   silently edited; write a new migration instead.
//! * `schema_migrations` is owned by the runner, not by any migration:
//!   `version INTEGER PRIMARY KEY, description, checksum (SHA-256 of the
//!   migration SQL), applied_at (RFC 3339 UTC)`.
//!
//! ## v1 baseline rule
//!
//! Phase C created the schema with plain `CREATE TABLE IF NOT EXISTS`
//! and no version table. Migration v1 is that exact Phase C DDL, moved
//! verbatim into [`MIGRATION_V1_SQL`]. When the runner opens a database
//! that has no `schema_migrations` rows but already has the Phase C
//! `users` table, it records v1 as applied **without re-running its
//! SQL**, so pre-existing databases migrate forward with zero data loss.
//! A fresh database runs v1 normally.

use rusqlite::{params, Connection, OptionalExtension};

use crate::{crypto, engine::now_str, error::EngineError};

/// One schema version: a number, a human-readable description, and the
/// SQL to apply. Versions must be strictly increasing in [`MIGRATIONS`].
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    pub version: u32,
    pub description: &'static str,
    pub sql: &'static str,
}

/// Migration v1: the Phase C AAA schema, byte-for-byte the DDL the Phase C
/// engine created with `CREATE TABLE IF NOT EXISTS`. Never edit this
/// string: its SHA-256 is recorded in `schema_migrations`, and a mismatch
/// aborts startup.
pub const MIGRATION_V1_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    username TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    mfa_secret_enc TEXT,
    mfa_enabled INTEGER NOT NULL DEFAULT 0,
    recovery_codes_json TEXT NOT NULL DEFAULT '[]',
    status TEXT NOT NULL DEFAULT 'active',
    roles_json TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL,
    last_login_at TEXT,
    failed_attempts INTEGER NOT NULL DEFAULT 0,
    locked_until TEXT
);
CREATE TABLE IF NOT EXISTS roles (
    name TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    builtin INTEGER NOT NULL DEFAULT 0,
    description TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS role_permissions (
    role TEXT NOT NULL,
    permission TEXT NOT NULL,
    PRIMARY KEY (role, permission)
);
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    token_hash TEXT NOT NULL,
    username TEXT NOT NULL,
    created_at TEXT NOT NULL,
    last_activity_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    auth_method TEXT NOT NULL DEFAULT 'password',
    mfa_verified INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'active',
    pending INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_sessions_token ON sessions(token_hash);
CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(username);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS audit (
    id TEXT PRIMARY KEY,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    resource TEXT NOT NULL DEFAULT '',
    timestamp TEXT NOT NULL,
    result TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    prev_hash TEXT NOT NULL,
    hash TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS secrets (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL DEFAULT 'generic',
    reference TEXT NOT NULL DEFAULT '',
    value_enc TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS approvals (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    requested_by TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    reason TEXT NOT NULL DEFAULT '',
    decided_by TEXT,
    created_at TEXT NOT NULL,
    decided_at TEXT
);
CREATE TABLE IF NOT EXISTS aaa_policies (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    description TEXT NOT NULL DEFAULT '',
    rules_json TEXT NOT NULL DEFAULT '{}',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS service_config (
    service TEXT PRIMARY KEY,
    config_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS clients (
    id TEXT PRIMARY KEY,
    service TEXT NOT NULL,
    name TEXT NOT NULL,
    address TEXT NOT NULL,
    secret_enc TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS server_groups (
    id TEXT PRIMARY KEY,
    service TEXT NOT NULL,
    name TEXT NOT NULL,
    members_json TEXT NOT NULL DEFAULT '[]',
    description TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS accounting (
    id TEXT PRIMARY KEY,
    service TEXT NOT NULL,
    username TEXT NOT NULL DEFAULT '',
    client TEXT NOT NULL DEFAULT '',
    action TEXT NOT NULL,
    started_at TEXT NOT NULL,
    stopped_at TEXT,
    result TEXT NOT NULL DEFAULT '',
    details_json TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS security_events (
    id TEXT PRIMARY KEY,
    event_type TEXT NOT NULL,
    severity TEXT NOT NULL DEFAULT 'info',
    actor TEXT NOT NULL DEFAULT '',
    detail TEXT NOT NULL DEFAULT '',
    timestamp TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS access_decisions (
    id TEXT PRIMARY KEY,
    actor TEXT NOT NULL,
    resource TEXT NOT NULL,
    decision TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    timestamp TEXT NOT NULL
);
"#;

/// Migration v2: ITSM Step 2 — native incident management (Track C).
///
/// New tables only; no Phase C table is altered. Every ITSM record
/// carries provenance columns from the start (`source`, `external_id`,
/// `origin_system`, `origin_instance`, `ownership` per S-01) so Step 7
/// needs no migration for ownership. Attachments are metadata only
/// (S-05: remote reference, never file contents). The outbox table
/// holds the versioned event envelope per the event architecture doc.
/// Never edit this string: its SHA-256 is recorded in
/// `schema_migrations`, and a mismatch aborts startup.
pub const MIGRATION_V2_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS itsm_incidents (
    id TEXT PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    version INTEGER NOT NULL DEFAULT 1,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL,
    subcategory TEXT,
    service TEXT,
    configuration_item_id TEXT,
    impact INTEGER NOT NULL,
    urgency INTEGER NOT NULL,
    priority TEXT NOT NULL,
    priority_override TEXT,
    priority_override_by TEXT,
    priority_override_reason TEXT,
    reporter_id TEXT NOT NULL,
    reported_for_id TEXT,
    assignee_id TEXT,
    assignment_group TEXT,
    lifecycle_state TEXT NOT NULL DEFAULT 'new',
    approval_state TEXT NOT NULL DEFAULT 'not-required',
    execution_state TEXT NOT NULL DEFAULT 'not-applicable',
    verification_state TEXT NOT NULL DEFAULT 'not-applicable',
    sync_state_json TEXT NOT NULL DEFAULT '{}',
    resolution_code TEXT,
    resolution_notes TEXT,
    duplicate_of_id TEXT REFERENCES itsm_incidents(id),
    work_started_at TEXT,
    first_response_at TEXT,
    resolved_at TEXT,
    closed_at TEXT,
    cancelled_reason TEXT,
    reopen_count INTEGER NOT NULL DEFAULT 0,
    major_incident INTEGER NOT NULL DEFAULT 0,
    major_incident_manager_id TEXT,
    parent_incident_id TEXT REFERENCES itsm_incidents(id),
    linked_problem_id TEXT,
    sla_policy_id TEXT,
    response_due_at TEXT,
    resolution_due_at TEXT,
    response_breached INTEGER NOT NULL DEFAULT 0,
    resolution_breached INTEGER NOT NULL DEFAULT 0,
    sla_paused INTEGER NOT NULL DEFAULT 0,
    total_paused_minutes INTEGER NOT NULL DEFAULT 0,
    pending_reason TEXT,
    tags_json TEXT NOT NULL DEFAULT '[]',
    source TEXT NOT NULL DEFAULT 'api',
    external_id TEXT,
    origin_system TEXT NOT NULL DEFAULT 'molecule',
    origin_instance TEXT NOT NULL DEFAULT '',
    ownership TEXT NOT NULL DEFAULT 'molecule',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    deleted_by TEXT
);
CREATE INDEX IF NOT EXISTS idx_itsm_incidents_state ON itsm_incidents(lifecycle_state);
CREATE INDEX IF NOT EXISTS idx_itsm_incidents_priority ON itsm_incidents(priority);
CREATE INDEX IF NOT EXISTS idx_itsm_incidents_assignee ON itsm_incidents(assignee_id);
CREATE INDEX IF NOT EXISTS idx_itsm_incidents_category ON itsm_incidents(category);
CREATE INDEX IF NOT EXISTS idx_itsm_incidents_created ON itsm_incidents(created_at);
CREATE TABLE IF NOT EXISTS itsm_incident_activities (
    id TEXT PRIMARY KEY,
    incident_id TEXT NOT NULL REFERENCES itsm_incidents(id),
    kind TEXT NOT NULL,
    actor TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    visibility TEXT NOT NULL DEFAULT 'internal',
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_activities_incident ON itsm_incident_activities(incident_id, created_at);
CREATE TABLE IF NOT EXISTS itsm_incident_watchers (
    incident_id TEXT NOT NULL REFERENCES itsm_incidents(id),
    user_id TEXT NOT NULL,
    added_by TEXT NOT NULL,
    added_at TEXT NOT NULL,
    PRIMARY KEY (incident_id, user_id)
);
CREATE TABLE IF NOT EXISTS itsm_incident_links (
    id TEXT PRIMARY KEY,
    from_incident_id TEXT NOT NULL REFERENCES itsm_incidents(id),
    to_incident_id TEXT NOT NULL REFERENCES itsm_incidents(id),
    link_type TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (from_incident_id, to_incident_id, link_type)
);
CREATE INDEX IF NOT EXISTS idx_itsm_links_from ON itsm_incident_links(from_incident_id);
CREATE INDEX IF NOT EXISTS idx_itsm_links_to ON itsm_incident_links(to_incident_id);
CREATE TABLE IF NOT EXISTS itsm_incident_attachments (
    id TEXT PRIMARY KEY,
    incident_id TEXT NOT NULL REFERENCES itsm_incidents(id),
    file_name TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    content_hash TEXT NOT NULL DEFAULT '',
    external_ref TEXT NOT NULL,
    uploaded_by TEXT NOT NULL,
    uploaded_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_attachments_incident ON itsm_incident_attachments(incident_id);
CREATE TABLE IF NOT EXISTS itsm_custom_field_defs (
    id TEXT PRIMARY KEY,
    record_type TEXT NOT NULL,
    key TEXT NOT NULL,
    label TEXT NOT NULL,
    field_type TEXT NOT NULL,
    required INTEGER NOT NULL DEFAULT 0,
    options_json TEXT NOT NULL DEFAULT '[]',
    min_value TEXT,
    max_value TEXT,
    max_length INTEGER,
    status TEXT NOT NULL DEFAULT 'active',
    version INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (record_type, key)
);
CREATE TABLE IF NOT EXISTS itsm_custom_field_values (
    id TEXT PRIMARY KEY,
    record_type TEXT NOT NULL,
    record_id TEXT NOT NULL,
    definition_id TEXT NOT NULL REFERENCES itsm_custom_field_defs(id),
    definition_version INTEGER NOT NULL,
    value_json TEXT NOT NULL,
    created_by TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (record_type, record_id, definition_id)
);
CREATE INDEX IF NOT EXISTS idx_itsm_cf_values_record ON itsm_custom_field_values(record_type, record_id);
CREATE TABLE IF NOT EXISTS itsm_outbox (
    event_id TEXT PRIMARY KEY,
    event_type TEXT NOT NULL,
    event_version INTEGER NOT NULL DEFAULT 1,
    occurred_at TEXT NOT NULL,
    producer TEXT NOT NULL DEFAULT 'molecule-engine',
    entity_type TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    aggregate_id TEXT NOT NULL,
    actor_json TEXT NOT NULL DEFAULT '{}',
    correlation_id TEXT,
    causation_id TEXT,
    aggregate_sequence INTEGER NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    created_at TEXT NOT NULL,
    dispatched_at TEXT,
    last_error TEXT
);
CREATE INDEX IF NOT EXISTS idx_itsm_outbox_status ON itsm_outbox(status, created_at);
CREATE INDEX IF NOT EXISTS idx_itsm_outbox_entity ON itsm_outbox(entity_id, aggregate_sequence);
"#;

/// Migration v3: ITSM Step 3 — change management (Track A).
///
/// New tables only; no Phase C / Step 2 table is altered, so a v2
/// database migrates forward with all incident data intact. Change
/// records carry the same provenance columns as incidents (S-01).
/// CI references are stored as opaque strings: there is no CMDB until
/// Step 4, so the engine cannot resolve them to real CIs — that is a
/// Step 4 dependency, recorded honestly, never faked (see
/// docs/phase-c-contract.md Step 3 section). Approval policies are
/// stored inline per change / per approval instance (JSON): there is
/// no managed policy CRUD in Step 3. Never edit this string: its
/// SHA-256 is recorded in `schema_migrations`, and a mismatch aborts
/// startup.
pub const MIGRATION_V3_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS itsm_changes (
    id TEXT PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    version INTEGER NOT NULL DEFAULT 1,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    change_type TEXT NOT NULL,
    origin TEXT NOT NULL,
    template_id TEXT,
    template_version INTEGER,
    requester_id TEXT NOT NULL,
    lifecycle_state TEXT NOT NULL DEFAULT 'draft',
    approval_state TEXT NOT NULL DEFAULT 'not-required',
    execution_state TEXT NOT NULL DEFAULT 'not-executed',
    verification_state TEXT NOT NULL DEFAULT 'not-verified',
    rollback_state TEXT NOT NULL DEFAULT 'not-required',
    risk_level TEXT,
    risk_assessment TEXT,
    impact_assessment TEXT,
    implementation_plan TEXT,
    verification_plan TEXT,
    backout_plan TEXT,
    backout_not_applicable INTEGER NOT NULL DEFAULT 0,
    backout_not_applicable_reason TEXT,
    configuration_item_ids_json TEXT NOT NULL DEFAULT '[]',
    no_ci INTEGER NOT NULL DEFAULT 0,
    no_ci_reason TEXT,
    scheduled_start TEXT,
    scheduled_end TEXT,
    window_timezone TEXT,
    unscheduled INTEGER NOT NULL DEFAULT 0,
    executed_at TEXT,
    executed_by TEXT,
    verified_at TEXT,
    verified_by TEXT,
    approval_policy_json TEXT NOT NULL DEFAULT '{}',
    approval_instance_id TEXT,
    conflict_checked_at TEXT,
    dry_run_result_json TEXT,
    backup_ref TEXT,
    policy_violation_json TEXT,
    cancelled_reason TEXT,
    closed_reason TEXT,
    closure_notes TEXT,
    failure_kind TEXT,
    failure_note TEXT,
    linked_incident_ids_json TEXT NOT NULL DEFAULT '[]',
    linked_problem_ids_json TEXT NOT NULL DEFAULT '[]',
    linked_request_ids_json TEXT NOT NULL DEFAULT '[]',
    deviation_from_template TEXT,
    source TEXT NOT NULL DEFAULT 'api',
    external_id TEXT,
    origin_system TEXT NOT NULL DEFAULT 'molecule',
    origin_instance TEXT NOT NULL DEFAULT '',
    ownership TEXT NOT NULL DEFAULT 'molecule',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    deleted_by TEXT
);
CREATE INDEX IF NOT EXISTS idx_itsm_changes_state ON itsm_changes(lifecycle_state);
CREATE INDEX IF NOT EXISTS idx_itsm_changes_type ON itsm_changes(change_type);
CREATE INDEX IF NOT EXISTS idx_itsm_changes_risk ON itsm_changes(risk_level);
CREATE INDEX IF NOT EXISTS idx_itsm_changes_created ON itsm_changes(created_at);
CREATE INDEX IF NOT EXISTS idx_itsm_changes_window ON itsm_changes(scheduled_start, scheduled_end);
CREATE TABLE IF NOT EXISTS itsm_change_steps (
    id TEXT PRIMARY KEY,
    change_id TEXT NOT NULL REFERENCES itsm_changes(id),
    position INTEGER NOT NULL,
    title TEXT NOT NULL,
    ci_id TEXT,
    action TEXT NOT NULL DEFAULT '',
    expected_outcome TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL DEFAULT 'pending',
    dry_run_supported INTEGER NOT NULL DEFAULT 1,
    backup_supported INTEGER NOT NULL DEFAULT 1,
    lockout_risk INTEGER NOT NULL DEFAULT 0,
    detail TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (change_id, position)
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_steps_change ON itsm_change_steps(change_id, position);
CREATE TABLE IF NOT EXISTS itsm_change_checks (
    id TEXT PRIMARY KEY,
    change_id TEXT NOT NULL REFERENCES itsm_changes(id),
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    required INTEGER NOT NULL DEFAULT 1,
    result TEXT NOT NULL DEFAULT 'pending',
    evidence TEXT,
    checked_by TEXT,
    checked_at TEXT,
    UNIQUE (change_id, kind, name)
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_checks_change ON itsm_change_checks(change_id, kind);
CREATE TABLE IF NOT EXISTS itsm_change_approvals (
    id TEXT PRIMARY KEY,
    change_id TEXT NOT NULL REFERENCES itsm_changes(id),
    policy_type TEXT NOT NULL,
    policy_json TEXT NOT NULL DEFAULT '{}',
    state TEXT NOT NULL DEFAULT 'pending',
    current_step INTEGER NOT NULL DEFAULT 0,
    deciders_json TEXT NOT NULL DEFAULT '[]',
    delegations_json TEXT NOT NULL DEFAULT '[]',
    expires_at TEXT,
    requested_by TEXT NOT NULL,
    requested_at TEXT NOT NULL,
    decided_at TEXT,
    decided_by TEXT,
    revoked_by TEXT,
    revoked_reason TEXT,
    pre_approved_template INTEGER NOT NULL DEFAULT 0,
    template_id TEXT,
    template_version INTEGER,
    revalidation_reason TEXT
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_approvals_change ON itsm_change_approvals(change_id, requested_at);
CREATE TABLE IF NOT EXISTS itsm_change_approval_decisions (
    id TEXT PRIMARY KEY,
    approval_id TEXT NOT NULL REFERENCES itsm_change_approvals(id),
    step_index INTEGER NOT NULL DEFAULT 0,
    decider TEXT NOT NULL,
    decision TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    delegated_from TEXT,
    decided_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_decisions_approval ON itsm_change_approval_decisions(approval_id, decided_at);
CREATE TABLE IF NOT EXISTS itsm_change_templates (
    id TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    steps_json TEXT NOT NULL DEFAULT '[]',
    verification_plan TEXT NOT NULL DEFAULT '',
    backout_plan TEXT NOT NULL DEFAULT '',
    risk_level TEXT NOT NULL DEFAULT 'medium',
    allowed_ci_scope_json TEXT NOT NULL DEFAULT '[]',
    allowed_windows_json TEXT NOT NULL DEFAULT '[]',
    approval_policy_id TEXT,
    active INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    deactivated_at TEXT,
    deactivated_by TEXT,
    PRIMARY KEY (id, version)
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_templates_name ON itsm_change_templates(name, version);
CREATE TABLE IF NOT EXISTS itsm_change_execution_log (
    id TEXT PRIMARY KEY,
    change_id TEXT NOT NULL REFERENCES itsm_changes(id),
    step_position INTEGER,
    step_title TEXT,
    started_at TEXT,
    finished_at TEXT,
    outcome TEXT NOT NULL,
    failure_kind TEXT,
    detail TEXT NOT NULL DEFAULT '',
    actor TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_exec_log ON itsm_change_execution_log(change_id, created_at);
CREATE TABLE IF NOT EXISTS itsm_change_links (
    id TEXT PRIMARY KEY,
    change_id TEXT NOT NULL REFERENCES itsm_changes(id),
    target_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    link_type TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (change_id, target_type, target_id, link_type)
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_links_change ON itsm_change_links(change_id);
CREATE INDEX IF NOT EXISTS idx_itsm_change_links_target ON itsm_change_links(target_type, target_id);
CREATE TABLE IF NOT EXISTS itsm_change_calendar (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    ci_scope_json TEXT NOT NULL DEFAULT '[]',
    start_at TEXT NOT NULL,
    end_at TEXT NOT NULL,
    timezone TEXT NOT NULL DEFAULT 'UTC',
    owner TEXT NOT NULL DEFAULT '',
    reason TEXT NOT NULL DEFAULT '',
    active INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_calendar_window ON itsm_change_calendar(start_at, end_at);
CREATE TABLE IF NOT EXISTS itsm_change_conflicts (
    id TEXT PRIMARY KEY,
    change_id TEXT NOT NULL REFERENCES itsm_changes(id),
    other_type TEXT NOT NULL,
    other_id TEXT NOT NULL,
    other_number TEXT,
    shared_ci_json TEXT NOT NULL DEFAULT '[]',
    overlap_start TEXT NOT NULL,
    overlap_end TEXT NOT NULL,
    conflict_kind TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'open',
    resolver TEXT,
    reason TEXT,
    created_at TEXT NOT NULL,
    resolved_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_conflicts_change ON itsm_change_conflicts(change_id, state);
CREATE TABLE IF NOT EXISTS itsm_change_activities (
    id TEXT PRIMARY KEY,
    change_id TEXT NOT NULL REFERENCES itsm_changes(id),
    kind TEXT NOT NULL,
    actor TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    visibility TEXT NOT NULL DEFAULT 'internal',
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_activities_change ON itsm_change_activities(change_id, created_at);
CREATE TABLE IF NOT EXISTS itsm_change_attachments (
    id TEXT PRIMARY KEY,
    change_id TEXT NOT NULL REFERENCES itsm_changes(id),
    file_name TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    content_hash TEXT NOT NULL DEFAULT '',
    external_ref TEXT NOT NULL,
    uploaded_by TEXT NOT NULL,
    uploaded_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_change_attachments_change ON itsm_change_attachments(change_id);
"#;

/// All migrations, in application order. Append new versions here; never
/// reorder, renumber, or edit an applied entry.
pub static MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        description: "Phase C AAA schema (users, roles, sessions, audit, secrets, approvals, policies, services, accounting)",
        sql: MIGRATION_V1_SQL,
    },
    Migration {
        version: 2,
        description: "ITSM Step 2: native incident management (incidents, activities, watchers, links, attachments, custom fields, outbox)",
        sql: MIGRATION_V2_SQL,
    },
    Migration {
        version: 3,
        description: "ITSM Step 3: change management (changes, steps, checks, approvals, templates, execution log, links, calendar, conflicts, activities, attachments)",
        sql: MIGRATION_V3_SQL,
    },
];

/// Highest version in [`MIGRATIONS`]; 0 when the list is empty.
pub fn latest_version() -> u32 {
    MIGRATIONS.iter().map(|m| m.version).max().unwrap_or(0)
}

/// SHA-256 checksum of a migration's SQL, as recorded in `schema_migrations`.
pub fn checksum(m: &Migration) -> String {
    crypto::sha256_hex(m.sql)
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, EngineError> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![name],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

fn record_applied(conn: &Connection, m: &Migration) -> Result<(), EngineError> {
    conn.execute(
        "INSERT INTO schema_migrations(version, description, checksum, applied_at) VALUES (?1, ?2, ?3, ?4)",
        params![m.version, m.description, checksum(m), now_str()],
    )?;
    Ok(())
}

/// Versions already applied, in ascending order.
pub fn applied_versions(conn: &Connection) -> Result<Vec<u32>, EngineError> {
    let mut stmt = conn.prepare("SELECT version FROM schema_migrations ORDER BY version ASC")?;
    let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row? as u32);
    }
    Ok(out)
}

/// Apply [`MIGRATIONS`] to `conn`. Returns the versions newly applied by
/// this run (empty when the database was already up to date). Any failure
/// aborts with an error and leaves the database un-changed for the failed
/// version, so the caller (engine startup) must refuse to start.
pub fn run_migrations(conn: &mut Connection) -> Result<Vec<u32>, EngineError> {
    run_migrations_with(conn, MIGRATIONS)
}

/// Same as [`run_migrations`] but over an explicit list, so tests can
/// exercise failure and checksum paths without touching [`MIGRATIONS`].
pub fn run_migrations_with(
    conn: &mut Connection,
    migrations: &[Migration],
) -> Result<Vec<u32>, EngineError> {
    // Versions must be strictly increasing; a programming error here is a
    // startup failure, not something to paper over at runtime.
    for w in migrations.windows(2) {
        if w[0].version >= w[1].version {
            return Err(EngineError::Migration(format!(
                "migrations out of order: version {} is not before version {}",
                w[0].version, w[1].version
            )));
        }
    }

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            description TEXT NOT NULL,
            checksum TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )?;

    let mut newly_applied: Vec<u32> = Vec::new();

    // v1 baseline rule (see module docs): a database with Phase C tables
    // but no migration history adopts v1 without re-running its SQL, so
    // existing data survives the upgrade untouched.
    let has_history = !applied_versions(conn)?.is_empty();
    if !has_history && table_exists(conn, "users")? {
        if let Some(v1) = migrations.iter().find(|m| m.version == 1) {
            let tx = conn.transaction()?;
            record_applied(&tx, v1)?;
            tx.commit()?;
            newly_applied.push(1);
        }
    }

    for m in migrations {
        let recorded: Option<String> = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = ?1",
                params![m.version],
                |r| r.get(0),
            )
            .optional()?;
        match recorded {
            Some(old) if old == checksum(m) => continue, // already applied
            Some(old) => {
                return Err(EngineError::Migration(format!(
                    "migration v{} checksum mismatch (recorded {old}, code has {}): \
                     an applied migration was edited; write a new migration instead",
                    m.version,
                    checksum(m),
                )));
            }
            None => {
                let tx = conn.transaction().map_err(|e| {
                    EngineError::Migration(format!(
                        "migration v{} ({}): could not start transaction: {e}",
                        m.version, m.description
                    ))
                })?;
                if let Err(e) = tx.execute_batch(m.sql) {
                    // Dropping `tx` rolls back: no partial schema, no record.
                    return Err(EngineError::Migration(format!(
                        "migration v{} ({}): failed, rolled back, startup aborted: {e}",
                        m.version, m.description
                    )));
                }
                if let Err(e) = record_applied(&tx, m) {
                    return Err(EngineError::Migration(format!(
                        "migration v{} ({}): failed to record, rolled back, startup aborted: {e}",
                        m.version, m.description
                    )));
                }
                tx.commit().map_err(|e| {
                    EngineError::Migration(format!(
                        "migration v{} ({}): failed to commit, startup aborted: {e}",
                        m.version, m.description
                    ))
                })?;
                newly_applied.push(m.version);
            }
        }
    }

    Ok(newly_applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_db_path(tag: &str) -> std::path::PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!(
            "molecule-migration-test-{}-{}-{tag}",
            std::process::id(),
            n
        ))
    }

    #[test]
    fn fresh_db_migrates_to_latest() {
        let mut conn = Connection::open_in_memory().unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(applied, vec![1, 2, 3]);
        assert_eq!(applied_versions(&conn).unwrap(), vec![1, 2, 3]);
        assert_eq!(latest_version(), 3);
        for t in [
            "users",
            "roles",
            "role_permissions",
            "sessions",
            "settings",
            "audit",
            "secrets",
            "approvals",
            "aaa_policies",
            "service_config",
            "clients",
            "server_groups",
            "accounting",
            "security_events",
            "access_decisions",
            "schema_migrations",
            "itsm_incidents",
            "itsm_incident_activities",
            "itsm_incident_watchers",
            "itsm_incident_links",
            "itsm_incident_attachments",
            "itsm_custom_field_defs",
            "itsm_custom_field_values",
            "itsm_outbox",
            "itsm_changes",
            "itsm_change_steps",
            "itsm_change_checks",
            "itsm_change_approvals",
            "itsm_change_approval_decisions",
            "itsm_change_templates",
            "itsm_change_execution_log",
            "itsm_change_links",
            "itsm_change_calendar",
            "itsm_change_conflicts",
            "itsm_change_activities",
            "itsm_change_attachments",
        ] {
            assert!(table_exists(&conn, t).unwrap(), "missing table {t}");
        }
        // Recorded checksum matches the code's checksum for v1.
        let recorded: String = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recorded, checksum(&MIGRATIONS[0]));
        // And for v2.
        let recorded_v2: String = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = 2",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recorded_v2, checksum(&MIGRATIONS[1]));
        // And for v3.
        let recorded_v3: String = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = 3",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recorded_v3, checksum(&MIGRATIONS[2]));
    }

    #[test]
    fn legacy_phase_c_db_adopts_v1_without_data_loss() {
        // Simulate the old Phase C engine: plain CREATE TABLE IF NOT
        // EXISTS, no schema_migrations table, then real user data.
        let path = temp_db_path("legacy");
        let _ = std::fs::remove_file(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATION_V1_SQL).unwrap();
            conn.execute(
                "INSERT INTO users(username, display_name, password_hash, created_at) VALUES ('alice', 'Alice', 'argon2-hash', '2026-12-01T00:00:00Z')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO settings(key, value) VALUES ('instance_id', 'legacy-instance')",
                [],
            )
            .unwrap();
            assert!(!table_exists(&conn, "schema_migrations").unwrap());
        }
        // Reopen through the migration runner, as the new engine does.
        let mut conn = Connection::open(&path).unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![1, 2, 3],
            "v1 should be recorded as baseline-adopted and v2/v3 applied on top"
        );
        // Data intact.
        let user: String = conn
            .query_row(
                "SELECT display_name FROM users WHERE username = 'alice'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(user, "Alice");
        let instance: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'instance_id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(instance, "legacy-instance");
        // v2 tables exist on the legacy database too.
        assert!(table_exists(&conn, "itsm_incidents").unwrap());
        assert!(table_exists(&conn, "itsm_outbox").unwrap());
        // v1 recorded with the right checksum even though its SQL never ran.
        let recorded: String = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recorded, checksum(&MIGRATIONS[0]));
        // And a second run is a no-op (covered again below, but the legacy
        // path must also settle).
        assert!(run_migrations(&mut conn).unwrap().is_empty());
        drop(conn);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn v2_db_upgrades_to_v3_with_incident_data_intact() {
        // Simulate a Step 2 database: v1 + v2 applied, with a real
        // incident row, then run the real migration list: only v3 is
        // newly applied and the incident survives untouched.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations_with(&mut conn, &[MIGRATIONS[0], MIGRATIONS[1]]).unwrap();
        conn.execute(
            "INSERT INTO itsm_incidents(id, number, title, description, category, impact, urgency, priority, reporter_id, created_by, created_at, updated_by, updated_at) VALUES ('inc-1', 'INC-000001', 'Core link down', '', 'network.link-down', 2, 2, 'P2', 'admin', 'admin', '2026-12-01T00:00:00Z', 'admin', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(applied, vec![3]);
        assert_eq!(applied_versions(&conn).unwrap(), vec![1, 2, 3]);
        let title: String = conn
            .query_row(
                "SELECT title FROM itsm_incidents WHERE number = 'INC-000001'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "Core link down");
        assert!(table_exists(&conn, "itsm_changes").unwrap());
        assert!(table_exists(&conn, "itsm_change_approvals").unwrap());
        assert!(table_exists(&conn, "itsm_change_templates").unwrap());
    }

    #[test]
    fn rerun_is_noop_and_preserves_applied_at() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn).unwrap();
        let first_applied_at: String = conn
            .query_row(
                "SELECT applied_at FROM schema_migrations WHERE version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let second = run_migrations(&mut conn).unwrap();
        assert!(second.is_empty(), "second run must apply nothing");
        let still_applied_at: String = conn
            .query_row(
                "SELECT applied_at FROM schema_migrations WHERE version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(first_applied_at, still_applied_at);
        assert_eq!(applied_versions(&conn).unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn failing_migration_aborts_cleanly_and_is_recoverable() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn).unwrap();
        let bad = Migration {
            version: 4,
            description: "broken test migration",
            sql: "CREATE TABLE broken ( ;",
        };
        let list = [MIGRATIONS[0], MIGRATIONS[1], MIGRATIONS[2], bad];
        let err = run_migrations_with(&mut conn, &list).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("migration v4") && msg.contains("rolled back"),
            "unexpected error: {msg}"
        );
        // Clean abort: no record for v4, no partial objects, v1/v2/v3 untouched.
        assert_eq!(applied_versions(&conn).unwrap(), vec![1, 2, 3]);
        assert!(!table_exists(&conn, "broken").unwrap());
        assert!(table_exists(&conn, "users").unwrap());
        // Fix the migration and re-run: it resumes from the failed version.
        let good = Migration {
            version: 4,
            description: "fixed test migration",
            sql: "CREATE TABLE t2 (id INTEGER PRIMARY KEY);",
        };
        let applied = run_migrations_with(
            &mut conn,
            &[MIGRATIONS[0], MIGRATIONS[1], MIGRATIONS[2], good],
        )
        .unwrap();
        assert_eq!(applied, vec![4]);
        assert!(table_exists(&conn, "t2").unwrap());
        assert_eq!(applied_versions(&conn).unwrap(), vec![1, 2, 3, 4]);
    }

    #[test]
    fn checksum_mismatch_aborts_startup() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn).unwrap();
        // Same version number, edited SQL: must refuse, not re-apply.
        let edited = Migration {
            version: 1,
            description: "Phase C AAA schema (edited)",
            sql: "CREATE TABLE users (username TEXT PRIMARY KEY);",
        };
        let err = run_migrations_with(&mut conn, &[edited]).unwrap_err();
        assert!(
            err.to_string().contains("checksum mismatch"),
            "unexpected error: {err}"
        );
        assert_eq!(applied_versions(&conn).unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn out_of_order_migrations_rejected() {
        let mut conn = Connection::open_in_memory().unwrap();
        let v2 = Migration {
            version: 2,
            description: "v2",
            sql: "CREATE TABLE t2 (id INTEGER PRIMARY KEY);",
        };
        let err = run_migrations_with(&mut conn, &[v2, MIGRATIONS[0]]).unwrap_err();
        assert!(
            err.to_string().contains("out of order"),
            "unexpected error: {err}"
        );
        assert!(!table_exists(&conn, "schema_migrations").unwrap());
    }
}
