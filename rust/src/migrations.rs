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
//! * Crash atomicity (NB-4): each migration is all-or-nothing.
//!   The migration SQL and its `schema_migrations` record are applied
//!   in a single transaction: `execute_batch(sql)`, then
//!   `record_applied`, then `commit`, all inside one `tx`
//!   (`run_migrations_with`). If any step fails — the SQL, the
//!   record, or the commit — the transaction is dropped / rolled
//!   back, so a failed migration leaves no partial schema, no
//!   partial data, and no version record. A process killed
//!   mid-migration is equivalent: SQLite WAL/journal recovery
//!   discards the uncommitted transaction on next open. The
//!   version record therefore exists if and only if the whole
//!   migration committed; it is written in the same transaction,
//!   never before or after it. A later run resumes from the
//!   failed version (earlier versions are skipped by checksum
//!   match) and applies it cleanly once the cause is fixed.
//!   Scope: this guarantees atomicity (no half-migrated state),
//!   not power-loss durability of the latest commit — the engine
//!   sets `journal_mode=WAL` and leaves `synchronous` at its
//!   SQLite default.
//! * Migration SQL must stay transactional: only `CREATE TABLE /
//!   INDEX`, `CREATE VIRTUAL TABLE`, `ALTER TABLE ADD COLUMN`,
//!   `INSERT`, `UPDATE` (the kinds used by v1–v24). Never use
//!   `VACUUM`, `PRAGMA` writes, `ATTACH`/`DETACH`, or explicit
//!   `BEGIN`/`COMMIT`/`SAVEPOINT` inside a migration — `VACUUM`
//!   cannot run inside a transaction, and explicit transaction
//!   control would break the runner's single-transaction
//!   guarantee. `schema_migrations` itself is created once, in
//!   autocommit before any migration runs, and is idempotent
//!   (`CREATE TABLE IF NOT EXISTS`); a crash there leaves at
//!   most an empty version table, which re-run handles.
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

/// Migration v4: ITSM Step 4 — problems, service requests, CMDB,
/// service catalog, SLA evaluation, knowledge (Track A).
///
/// New tables only; no Step 2/3 table is altered, so a v3 database
/// migrates forward with all incident/change data intact. Seeds:
/// CMDB class definitions (D-04 bounded set + children), the 10
/// network catalog items (domain model §3.3), two SLA calendars and
/// two SLA policies. Never edit this string: its SHA-256 is recorded
/// in `schema_migrations`, and a mismatch aborts startup.
pub const MIGRATION_V4_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS itsm_problems (
    id TEXT PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    version INTEGER NOT NULL DEFAULT 1,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    lifecycle_state TEXT NOT NULL DEFAULT 'new',
    approval_state TEXT NOT NULL DEFAULT 'not-required',
    execution_state TEXT NOT NULL DEFAULT 'not-applicable',
    verification_state TEXT NOT NULL DEFAULT 'not-verified',
    owner_id TEXT,
    assignment_group TEXT,
    investigation_team_json TEXT NOT NULL DEFAULT '[]',
    cause_category TEXT,
    root_cause TEXT,
    workaround TEXT,
    known_error INTEGER NOT NULL DEFAULT 0,
    impact_assessment TEXT,
    trend_notes TEXT,
    fix_change_id TEXT,
    resolution_code TEXT,
    resolution_notes TEXT,
    resolved_at TEXT,
    closed_at TEXT,
    cancelled_reason TEXT,
    reopen_count INTEGER NOT NULL DEFAULT 0,
    review_cadence_days INTEGER NOT NULL DEFAULT 30,
    next_review_at TEXT,
    ci_ids_json TEXT NOT NULL DEFAULT '[]',
    affected_services_json TEXT NOT NULL DEFAULT '[]',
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
CREATE INDEX IF NOT EXISTS idx_itsm_problems_state ON itsm_problems(lifecycle_state);
CREATE INDEX IF NOT EXISTS idx_itsm_problems_owner ON itsm_problems(owner_id);
CREATE TABLE IF NOT EXISTS itsm_problem_incidents (
    id TEXT PRIMARY KEY,
    problem_id TEXT NOT NULL REFERENCES itsm_problems(id),
    incident_id TEXT NOT NULL REFERENCES itsm_incidents(id),
    linked_by TEXT NOT NULL,
    linked_at TEXT NOT NULL,
    UNIQUE (problem_id, incident_id)
);
CREATE INDEX IF NOT EXISTS idx_itsm_problem_incidents_problem ON itsm_problem_incidents(problem_id);
CREATE INDEX IF NOT EXISTS idx_itsm_problem_incidents_incident ON itsm_problem_incidents(incident_id);
CREATE TABLE IF NOT EXISTS itsm_problem_action_items (
    id TEXT PRIMARY KEY,
    problem_id TEXT NOT NULL REFERENCES itsm_problems(id),
    title TEXT NOT NULL,
    owner_id TEXT,
    state TEXT NOT NULL DEFAULT 'pending',
    due_date TEXT,
    evidence TEXT,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_problem_actions_problem ON itsm_problem_action_items(problem_id);
CREATE TABLE IF NOT EXISTS itsm_problem_evidence (
    id TEXT PRIMARY KEY,
    problem_id TEXT NOT NULL REFERENCES itsm_problems(id),
    kind TEXT NOT NULL,
    reference TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_problem_evidence_problem ON itsm_problem_evidence(problem_id);
CREATE TABLE IF NOT EXISTS itsm_problem_activities (
    id TEXT PRIMARY KEY,
    problem_id TEXT NOT NULL REFERENCES itsm_problems(id),
    kind TEXT NOT NULL,
    actor TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    visibility TEXT NOT NULL DEFAULT 'internal',
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_problem_activities_problem ON itsm_problem_activities(problem_id, created_at);
CREATE TABLE IF NOT EXISTS itsm_problem_attachments (
    id TEXT PRIMARY KEY,
    problem_id TEXT NOT NULL REFERENCES itsm_problems(id),
    file_name TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    content_hash TEXT NOT NULL DEFAULT '',
    external_ref TEXT NOT NULL,
    uploaded_by TEXT NOT NULL,
    uploaded_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS itsm_requests (
    id TEXT PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    version INTEGER NOT NULL DEFAULT 1,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    catalog_item_id TEXT,
    catalog_item_version INTEGER,
    request_type TEXT NOT NULL DEFAULT 'uncatalogued',
    requester_id TEXT NOT NULL,
    requested_for_id TEXT,
    assignee_id TEXT,
    assignment_group TEXT,
    lifecycle_state TEXT NOT NULL DEFAULT 'submitted',
    approval_state TEXT NOT NULL DEFAULT 'not-required',
    execution_state TEXT NOT NULL DEFAULT 'not-executed',
    verification_state TEXT NOT NULL DEFAULT 'not-verified',
    approval_instance_id TEXT,
    requested_fields_json TEXT NOT NULL DEFAULT '{}',
    fulfilment_evidence TEXT,
    cost REAL,
    cost_currency TEXT,
    due_date TEXT,
    response_due_at TEXT,
    fulfilment_due_at TEXT,
    response_breached INTEGER NOT NULL DEFAULT 0,
    fulfilment_breached INTEGER NOT NULL DEFAULT 0,
    sla_paused INTEGER NOT NULL DEFAULT 0,
    total_paused_minutes INTEGER NOT NULL DEFAULT 0,
    sla_policy_id TEXT,
    ci_ids_json TEXT NOT NULL DEFAULT '[]',
    linked_change_id TEXT,
    linked_incident_id TEXT,
    cancelled_reason TEXT,
    rejected_reason TEXT,
    closed_reason TEXT,
    reopen_count INTEGER NOT NULL DEFAULT 0,
    fulfilled_at TEXT,
    closed_at TEXT,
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
CREATE INDEX IF NOT EXISTS idx_itsm_requests_state ON itsm_requests(lifecycle_state);
CREATE INDEX IF NOT EXISTS idx_itsm_requests_requester ON itsm_requests(requester_id);
CREATE INDEX IF NOT EXISTS idx_itsm_requests_catalog ON itsm_requests(catalog_item_id);
CREATE TABLE IF NOT EXISTS itsm_request_tasks (
    id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL REFERENCES itsm_requests(id),
    position INTEGER NOT NULL,
    title TEXT NOT NULL,
    owner_id TEXT,
    state TEXT NOT NULL DEFAULT 'pending',
    evidence TEXT,
    depends_on_json TEXT NOT NULL DEFAULT '[]',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (request_id, position)
);
CREATE INDEX IF NOT EXISTS idx_itsm_request_tasks_request ON itsm_request_tasks(request_id, position);
CREATE TABLE IF NOT EXISTS itsm_request_activities (
    id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL REFERENCES itsm_requests(id),
    kind TEXT NOT NULL,
    actor TEXT NOT NULL,
    body TEXT NOT NULL DEFAULT '',
    visibility TEXT NOT NULL DEFAULT 'internal',
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_request_activities_request ON itsm_request_activities(request_id, created_at);
CREATE TABLE IF NOT EXISTS itsm_request_attachments (
    id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL REFERENCES itsm_requests(id),
    file_name TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    content_hash TEXT NOT NULL DEFAULT '',
    external_ref TEXT NOT NULL,
    uploaded_by TEXT NOT NULL,
    uploaded_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS itsm_approvals (
    id TEXT PRIMARY KEY,
    record_type TEXT NOT NULL,
    record_id TEXT NOT NULL,
    record_number TEXT,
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
    revoked_reason TEXT
);
CREATE INDEX IF NOT EXISTS idx_itsm_approvals_record ON itsm_approvals(record_type, record_id, requested_at);
CREATE TABLE IF NOT EXISTS itsm_approval_decisions (
    id TEXT PRIMARY KEY,
    approval_id TEXT NOT NULL REFERENCES itsm_approvals(id),
    step_index INTEGER NOT NULL DEFAULT 0,
    decider TEXT NOT NULL,
    decision TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    delegated_from TEXT,
    decided_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_approval_decisions_approval ON itsm_approval_decisions(approval_id, decided_at);
CREATE TABLE IF NOT EXISTS itsm_cmdb_classes (
    class_name TEXT PRIMARY KEY,
    parent_class TEXT,
    display_name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    attributes_json TEXT NOT NULL DEFAULT '[]',
    allowed_relationships_json TEXT NOT NULL DEFAULT '[]',
    lifecycle_states_json TEXT NOT NULL DEFAULT '["proposed","active","maintenance","decommissioned","superseded","cancelled"]',
    abstract INTEGER NOT NULL DEFAULT 0,
    active INTEGER NOT NULL DEFAULT 1,
    version INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL DEFAULT 'system',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS itsm_cmdb_cis (
    id TEXT PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    version INTEGER NOT NULL DEFAULT 1,
    ci_class TEXT NOT NULL,
    ci_class_version INTEGER NOT NULL DEFAULT 1,
    name TEXT NOT NULL,
    display_name TEXT,
    description TEXT NOT NULL DEFAULT '',
    attributes_json TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL DEFAULT 'unknown',
    operational_state TEXT NOT NULL DEFAULT 'in-service',
    criticality TEXT NOT NULL DEFAULT 'medium',
    owner_id TEXT,
    owner_group TEXT,
    site TEXT,
    serial_number TEXT,
    asset_tag TEXT,
    discovery_source TEXT,
    last_verified_at TEXT,
    confidence TEXT NOT NULL DEFAULT 'unverified',
    lifecycle_state TEXT NOT NULL DEFAULT 'proposed',
    superseded_by_id TEXT,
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
CREATE INDEX IF NOT EXISTS idx_itsm_cmdb_cis_class ON itsm_cmdb_cis(ci_class, name);
CREATE INDEX IF NOT EXISTS idx_itsm_cmdb_cis_serial ON itsm_cmdb_cis(ci_class, serial_number);
CREATE INDEX IF NOT EXISTS idx_itsm_cmdb_cis_asset ON itsm_cmdb_cis(asset_tag);
CREATE INDEX IF NOT EXISTS idx_itsm_cmdb_cis_state ON itsm_cmdb_cis(lifecycle_state, status);
CREATE TABLE IF NOT EXISTS itsm_cmdb_rels (
    id TEXT PRIMARY KEY,
    rel_type TEXT NOT NULL,
    from_ci_id TEXT NOT NULL REFERENCES itsm_cmdb_cis(id),
    to_ci_id TEXT NOT NULL REFERENCES itsm_cmdb_cis(id),
    attributes_json TEXT NOT NULL DEFAULT '{}',
    version INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (rel_type, from_ci_id, to_ci_id)
);
CREATE INDEX IF NOT EXISTS idx_itsm_cmdb_rels_from ON itsm_cmdb_rels(from_ci_id, rel_type);
CREATE INDEX IF NOT EXISTS idx_itsm_cmdb_rels_to ON itsm_cmdb_rels(to_ci_id, rel_type);
CREATE TABLE IF NOT EXISTS itsm_cmdb_recon_conflicts (
    id TEXT PRIMARY KEY,
    ci_id TEXT NOT NULL REFERENCES itsm_cmdb_cis(id),
    attribute TEXT NOT NULL,
    values_json TEXT NOT NULL DEFAULT '{}',
    state TEXT NOT NULL DEFAULT 'open',
    resolution_json TEXT,
    source TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    resolved_by TEXT,
    resolved_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_itsm_cmdb_recon_ci ON itsm_cmdb_recon_conflicts(ci_id, state);
CREATE TABLE IF NOT EXISTS itsm_catalog_items (
    id TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL,
    subcategory TEXT,
    active INTEGER NOT NULL DEFAULT 1,
    owner_group TEXT,
    support_group TEXT,
    form_fields_json TEXT NOT NULL DEFAULT '[]',
    approval_required INTEGER NOT NULL DEFAULT 0,
    approval_policy_json TEXT NOT NULL DEFAULT '{}',
    auto_approve_when_json TEXT,
    fulfilment_type TEXT NOT NULL DEFAULT 'manual',
    fulfilment_tasks_json TEXT NOT NULL DEFAULT '[]',
    expected_duration_minutes INTEGER,
    fulfilment_group TEXT,
    cost REAL,
    cost_currency TEXT,
    sla_policy_id TEXT,
    visible_to_roles_json TEXT NOT NULL DEFAULT '[]',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deactivated_at TEXT,
    deactivated_by TEXT,
    PRIMARY KEY (id, version)
);
CREATE INDEX IF NOT EXISTS idx_itsm_catalog_category ON itsm_catalog_items(category, active);
CREATE TABLE IF NOT EXISTS itsm_sla_calendars (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    timezone TEXT NOT NULL DEFAULT 'UTC',
    offset_minutes INTEGER NOT NULL DEFAULT 0,
    dst_transitions_json TEXT NOT NULL DEFAULT '[]',
    working_hours_json TEXT NOT NULL DEFAULT '{}',
    holidays_json TEXT NOT NULL DEFAULT '[]',
    active INTEGER NOT NULL DEFAULT 1,
    version INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS itsm_sla_policies (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    record_type TEXT NOT NULL,
    scope_json TEXT NOT NULL DEFAULT '{}',
    response_minutes_json TEXT NOT NULL DEFAULT '{}',
    resolution_minutes_json TEXT NOT NULL DEFAULT '{}',
    fulfilment_minutes_json TEXT NOT NULL DEFAULT '{}',
    calendar_id TEXT NOT NULL,
    warning_percent INTEGER NOT NULL DEFAULT 75,
    pause_on_pending_requester INTEGER NOT NULL DEFAULT 1,
    escalation_json TEXT NOT NULL DEFAULT '{}',
    active INTEGER NOT NULL DEFAULT 1,
    version INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS itsm_sla_evaluations (
    id TEXT PRIMARY KEY,
    entity_type TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    policy_id TEXT NOT NULL,
    target TEXT NOT NULL,
    due_at TEXT,
    state TEXT NOT NULL DEFAULT 'active',
    warned_at TEXT,
    breached_at TEXT,
    paused_total_minutes INTEGER NOT NULL DEFAULT 0,
    pause_started_at TEXT,
    evaluated_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (entity_type, entity_id, target)
);
CREATE INDEX IF NOT EXISTS idx_itsm_sla_eval_entity ON itsm_sla_evaluations(entity_type, entity_id);
CREATE TABLE IF NOT EXISTS itsm_knowledge_articles (
    id TEXT PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    current_version INTEGER NOT NULL DEFAULT 1,
    state TEXT NOT NULL DEFAULT 'draft',
    visibility TEXT NOT NULL DEFAULT 'internal',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    deleted_by TEXT
);
CREATE TABLE IF NOT EXISTS itsm_knowledge_revisions (
    id TEXT PRIMARY KEY,
    article_id TEXT NOT NULL REFERENCES itsm_knowledge_articles(id),
    version INTEGER NOT NULL,
    title TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    body TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT 'general',
    tags_json TEXT NOT NULL DEFAULT '[]',
    visibility TEXT NOT NULL DEFAULT 'internal',
    state TEXT NOT NULL DEFAULT 'draft',
    author_id TEXT NOT NULL,
    reviewer_id TEXT,
    review_due_at TEXT,
    published_at TEXT,
    created_at TEXT NOT NULL,
    UNIQUE (article_id, version)
);
CREATE INDEX IF NOT EXISTS idx_itsm_kb_revisions_article ON itsm_knowledge_revisions(article_id, version);
CREATE TABLE IF NOT EXISTS itsm_knowledge_links (
    id TEXT PRIMARY KEY,
    article_id TEXT NOT NULL REFERENCES itsm_knowledge_articles(id),
    article_version INTEGER NOT NULL,
    target_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (article_id, target_type, target_id)
);
CREATE TABLE IF NOT EXISTS itsm_knowledge_feedback (
    id TEXT PRIMARY KEY,
    article_id TEXT NOT NULL REFERENCES itsm_knowledge_articles(id),
    article_version INTEGER NOT NULL,
    helpful INTEGER NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_itsm_kb_feedback_article ON itsm_knowledge_feedback(article_id, article_version);
INSERT OR IGNORE INTO itsm_cmdb_classes(class_name, parent_class, display_name, description, attributes_json, allowed_relationships_json, lifecycle_states_json, abstract, active, version, created_by, created_at, updated_at) VALUES
('configuration-item', NULL, 'Configuration Item', 'Abstract root of all CI classes.', '[]', '[]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 1, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('hardware', 'configuration-item', 'Hardware', 'Abstract hardware parent.', '[]', '[]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 1, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('network-device', 'hardware', 'Network Device', 'Abstract network-device parent.', '[{"key":"managementIp","label":"Management IP","type":"ip-address","required":false},{"key":"model","label":"Model","type":"text","required":false},{"key":"osVersion","label":"OS version","type":"text","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 1, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('device', 'network-device', 'Device', 'D-04 class: a physical or logical network device.', '[]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('switch', 'device', 'Switch', 'Network switch.', '[{"key":"portCount","label":"Port count","type":"integer","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('router', 'device', 'Router', 'Network router.', '[]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('firewall', 'device', 'Firewall', 'Network firewall.', '[{"key":"policyVersion","label":"Policy version","type":"text","required":false},{"key":"haPeerId","label":"HA peer CI","type":"ci-reference","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('wireless-controller', 'device', 'Wireless Controller', 'Wireless LAN controller.', '[]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('access-point', 'device', 'Access Point', 'Wireless access point.', '[]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('server', 'hardware', 'Server', 'D-04 class: a physical or virtual compute host.', '[{"key":"managementIp","label":"Management IP","type":"ip-address","required":false},{"key":"osVersion","label":"OS version","type":"text","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('physical-server', 'server', 'Physical Server', 'Physical compute host.', '[]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('virtual-machine', 'server', 'Virtual Machine', 'Virtual compute host.', '[{"key":"hostId","label":"Host CI","type":"ci-reference","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('logical', 'configuration-item', 'Logical', 'Abstract logical parent.', '[]', '[]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 1, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('service', 'logical', 'Service', 'D-04 class: a logical business or IT service.', '[]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('network-service', 'service', 'Network Service', 'A technical service running on infrastructure (DNS, VPN, AAA).', '[]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('service-offering', 'service', 'Service Offering', 'A catalog-backed service offering.', '[]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('network', 'configuration-item', 'Network', 'Abstract network-construct parent.', '[]', '[]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 1, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('link', 'network', 'Link', 'A circuit / interconnect.', '[{"key":"circuitId","label":"Circuit ID","type":"text","required":false},{"key":"bandwidthMbps","label":"Bandwidth (Mbps)","type":"integer","required":false},{"key":"carrier","label":"Carrier","type":"text","required":false},{"key":"endpointAId","label":"Endpoint A CI","type":"ci-reference","required":false},{"key":"endpointBId","label":"Endpoint B CI","type":"ci-reference","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('vlan', 'network', 'VLAN', 'A VLAN id at a site.', '[{"key":"vlanId","label":"VLAN ID","type":"integer","required":true,"minValue":1,"maxValue":4094},{"key":"siteId","label":"Site CI","type":"ci-reference","required":false},{"key":"subnetIds","label":"Subnet CIs","type":"text","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('subnet', 'network', 'Subnet', 'An IP subnet.', '[{"key":"cidr","label":"CIDR","type":"subnet","required":true},{"key":"gateway","label":"Gateway","type":"ip-address","required":false},{"key":"dhcpScope","label":"DHCP scope","type":"boolean","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('ip-address', 'network', 'IP Address', 'An allocated IP address.', '[{"key":"address","label":"Address","type":"ip-address","required":true},{"key":"expiry","label":"Expiry","type":"date","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('vpn-tunnel', 'network', 'VPN Tunnel', 'A VPN tunnel.', '[{"key":"peerAddress","label":"Peer address","type":"ip-address","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('application', 'logical', 'Application', 'D-04 class: a software application.', '[{"key":"version","label":"Version","type":"text","required":false}]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('business-application', 'application', 'Business Application', 'A business-facing application.', '[]', '["depends-on","hosted-on","connected-to","member-of"]', '["proposed","active","maintenance","decommissioned","superseded","cancelled"]', 0, 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO itsm_sla_calendars(id, name, timezone, offset_minutes, dst_transitions_json, working_hours_json, holidays_json, active, version, created_by, created_at, updated_at) VALUES
('cal-24x7', '24x7', 'UTC', 0, '[]', '{}', '[]', 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('cal-business', 'Business hours (Asia/Kolkata)', 'Asia/Kolkata', 330, '[]', '{"1":[540,1020],"2":[540,1020],"3":[540,1020],"4":[540,1020],"5":[540,1020]}', '[]', 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO itsm_sla_policies(id, name, record_type, scope_json, response_minutes_json, resolution_minutes_json, fulfilment_minutes_json, calendar_id, warning_percent, pause_on_pending_requester, escalation_json, active, version, created_by, created_at, updated_at) VALUES
('sla-incident-default', 'Default incident SLA', 'incident', '{}', '{"P1":15,"P2":30,"P3":60,"P4":240,"P5":480}', '{"P1":240,"P2":480,"P3":1440,"P4":4320,"P5":10080}', '{}', 'cal-24x7', 75, 1, '{"warningNotify":["assignment-group"],"breachNotify":["assignment-group","manager"]}', 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('sla-request-standard', 'Standard request SLA', 'request', '{}', '{"P1":60,"P2":120,"P3":240,"P4":480,"P5":1440}', '{}', '{"P1":240,"P2":480,"P3":1440,"P4":4320,"P5":10080}', 'cal-business', 75, 1, '{"warningNotify":["assignment-group"],"breachNotify":["assignment-group","manager"]}', 1, 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO itsm_catalog_items(id, version, name, description, category, subcategory, active, owner_group, support_group, form_fields_json, approval_required, approval_policy_json, auto_approve_when_json, fulfilment_type, fulfilment_tasks_json, expected_duration_minutes, fulfilment_group, cost, cost_currency, sla_policy_id, visible_to_roles_json, created_by, created_at, updated_at, deactivated_at, deactivated_by) VALUES
('cat-vlan', 1, 'VLAN creation', 'Provision a VLAN id at a site, on the named switches.', 'network', 'vlan', 1, 'network-operations', 'network-operations', '[{"key":"vlan_id","label":"VLAN ID","type":"integer","required":true,"minValue":1,"maxValue":4094},{"key":"vlan_name","label":"VLAN name","type":"text","required":true},{"key":"sites","label":"Sites / switches","type":"text","required":true},{"key":"svi","label":"Create SVI","type":"boolean","required":false}]', 0, '{}', NULL, 'manual', '[{"title":"Verify no VLAN id collision in CMDB for the site"},{"title":"Create the VLAN on the named switches"},{"title":"Verify the VLAN is present on the named devices"}]', 120, 'network-operations', NULL, NULL, 'sla-request-standard', '["Admin","Network Engineer-Operator","Read-Only","Approver"]', 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL, NULL),
('cat-firewall-rule', 1, 'Firewall rule', 'Add a firewall rule (source / destination / service / action). Temporary rules carry a real expiry date.', 'network', 'firewall', 1, 'network-operations', 'network-operations', '[{"key":"source","label":"Source","type":"text","required":true},{"key":"destination","label":"Destination","type":"text","required":true},{"key":"service","label":"Service / port","type":"text","required":true},{"key":"action","label":"Action","type":"enum","required":true,"options":["allow","deny"]},{"key":"expiry_date","label":"Expiry date (temporary rules)","type":"date","required":false},{"key":"justification","label":"Business justification","type":"text","required":true}]', 1, '{"type":"single","steps":[{"deciders":{"roles":["Approver"]}}],"expiryMinutes":4320}', NULL, 'manual', '[{"title":"Review business justification"},{"title":"Add the rule to the firewall policy"},{"title":"Verify the rule is present and note the hit-count baseline"},{"title":"Schedule expiry review when an expiry date is set"}]', 240, 'network-operations', NULL, NULL, 'sla-request-standard', '["Admin","Network Engineer-Operator","Read-Only","Approver"]', 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL, NULL),
('cat-vpn-access', 1, 'VPN access', 'Grant VPN access to a user/device. MFA status is inherited from the auth policy.', 'network', 'vpn', 1, 'network-operations', 'network-operations', '[{"key":"user_id","label":"User","type":"user-reference","required":true},{"key":"device","label":"Device","type":"text","required":true},{"key":"expiry_date","label":"Expiry date","type":"date","required":false}]', 0, '{}', NULL, 'manual', '[{"title":"Confirm MFA status for the user"},{"title":"Add the user to the VPN group"},{"title":"Verify group membership"}]', 60, 'network-operations', NULL, NULL, 'sla-request-standard', '["Admin","Network Engineer-Operator","Read-Only","Approver"]', 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL, NULL),
('cat-dns-dhcp', 1, 'DNS / DHCP change', 'Change a DNS record or DHCP scope value. Production-scope changes route via change management.', 'network', 'dns-dhcp', 1, 'network-operations', 'network-operations', '[{"key":"record","label":"Record or scope","type":"text","required":true},{"key":"old_value","label":"Old value","type":"text","required":true},{"key":"new_value","label":"New value","type":"text","required":true}]', 1, '{"type":"single","steps":[{"deciders":{"roles":["Approver"]}}],"expiryMinutes":4320}', NULL, 'manual', '[{"title":"Validate old and new values"},{"title":"Apply the DNS/DHCP change"},{"title":"Verify by forward/reverse lookup or observed lease"}]', 120, 'network-operations', NULL, NULL, 'sla-request-standard', '["Admin","Network Engineer-Operator","Read-Only","Approver"]', 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL, NULL),
('cat-port-activation', 1, 'Port activation', 'Activate a switch port on a VLAN with 802.1X posture.', 'network', 'port', 1, 'network-operations', 'network-operations', '[{"key":"switch_ci_id","label":"Switch CI","type":"ci-reference","required":true},{"key":"port","label":"Port","type":"text","required":true},{"key":"vlan_id","label":"VLAN ID","type":"integer","required":true,"minValue":1,"maxValue":4094},{"key":"speed","label":"Speed / duplex","type":"enum","required":false,"options":["auto","10M","100M","1G","10G"]},{"key":"dot1x","label":"802.1X enabled","type":"boolean","required":false}]', 0, '{}', NULL, 'manual', '[{"title":"Verify the port and target VLAN"},{"title":"Configure the port"},{"title":"Verify the port is up, on the correct VLAN, with the expected auth state"}]', 60, 'network-operations', NULL, NULL, 'sla-request-standard', '["Admin","Network Engineer-Operator","Read-Only","Approver"]', 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL, NULL),
('cat-ip-allocation', 1, 'IP allocation', 'Allocate an IP address from a subnet. Overlap with an existing allocation is a hard refusal.', 'network', 'ipam', 1, 'network-operations', 'network-operations', '[{"key":"subnet","label":"Subnet","type":"subnet","required":true},{"key":"address","label":"Requested address","type":"ip-address","required":true},{"key":"purpose","label":"Purpose","type":"text","required":true},{"key":"expiry_date","label":"Expiry date","type":"date","required":false}]', 0, '{}', NULL, 'manual', '[{"title":"Check for overlap with existing allocations in CMDB"},{"title":"Create the IpAddress CI for the allocation"},{"title":"Record the allocation against the subnet"}]', 60, 'network-operations', NULL, NULL, 'sla-request-standard', '["Admin","Network Engineer-Operator","Read-Only","Approver"]', 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL, NULL),
('cat-wireless-access', 1, 'Wireless access', 'Grant wireless access (SSID, user/device, location, expiry).', 'network', 'wireless', 1, 'network-operations', 'network-operations', '[{"key":"ssid","label":"SSID","type":"text","required":true},{"key":"user_id","label":"User","type":"user-reference","required":true},{"key":"location","label":"Location","type":"text","required":true},{"key":"expiry_date","label":"Expiry date","type":"date","required":false}]', 0, '{}', NULL, 'manual', '[{"title":"Confirm the user and SSID"},{"title":"Add the user/device to the wireless access list"},{"title":"Verify association or controller record"}]', 60, 'network-operations', NULL, NULL, 'sla-request-standard', '["Admin","Network Engineer-Operator","Read-Only","Approver"]', 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL, NULL),
('cat-circuit', 1, 'Circuit provisioning', 'Provision or change a carrier circuit (long-lead item).', 'network', 'circuit', 1, 'network-operations', 'network-operations', '[{"key":"carrier","label":"Carrier","type":"text","required":true},{"key":"circuit_id","label":"Circuit ID","type":"text","required":true},{"key":"bandwidth_mbps","label":"Bandwidth (Mbps)","type":"integer","required":true,"minValue":1},{"key":"endpoints","label":"Endpoints","type":"text","required":true},{"key":"required_date","label":"Required date","type":"date","required":false}]', 1, '{"type":"single","steps":[{"deciders":{"roles":["Approver"]}}],"expiryMinutes":10080}', NULL, 'manual', '[{"title":"Place the carrier order"},{"title":"Record the carrier order reference"},{"title":"Verify link state when the circuit is delivered"}]', 10080, 'network-operations', NULL, NULL, 'sla-request-standard', '["Admin","Network Engineer-Operator","Read-Only","Approver"]', 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL, NULL),
('cat-device-onboarding', 1, 'Device onboarding', 'Onboard a device: inventory it in the CMDB and take a backup. Credentials are secret references only, never plaintext.', 'network', 'onboarding', 1, 'network-operations', 'network-operations', '[{"key":"device_type","label":"Device type","type":"enum","required":true,"options":["switch","router","firewall","wireless-controller","access-point","server"]},{"key":"serial","label":"Serial number","type":"text","required":true},{"key":"site","label":"Site","type":"text","required":true},{"key":"management_ip","label":"Management IP","type":"ip-address","required":true}]', 0, '{}', NULL, 'manual', '[{"title":"Verify the device is reachable"},{"title":"Create the CI in the CMDB"},{"title":"Take a backup of the device"}]', 240, 'network-operations', NULL, NULL, 'sla-request-standard', '["Admin","Network Engineer-Operator","Read-Only","Approver"]', 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL, NULL),
('cat-network-maintenance', 1, 'Network maintenance', 'Request network maintenance in a window (routes to a controlled change).', 'network', 'maintenance', 1, 'network-operations', 'network-operations', '[{"key":"window","label":"Maintenance window","type":"text","required":true},{"key":"affected_cis","label":"Affected CIs","type":"text","required":true},{"key":"work_description","label":"Work description","type":"text","required":true}]', 1, '{"type":"single","steps":[{"deciders":{"roles":["Approver"]}}],"expiryMinutes":4320}', NULL, 'manual', '[{"title":"Create a controlled change for the maintenance"},{"title":"Notify affected users"},{"title":"Verify services after the window"}]', 480, 'network-operations', NULL, NULL, 'sla-request-standard', '["Admin","Network Engineer-Operator","Read-Only","Approver"]', 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', NULL, NULL);
"#;

/// ITSM Step 4 fix (2026-12-01, found by Track B's live probe against
/// the real binary): the v4 SLA tables were created WITHOUT an
/// `updated_by` column, but `itsm.sla.updatePolicy` and
/// `itsm.sla.updateCalendar` write it, so both methods failed with
/// UNKNOWN "no such column: updated_by" on every call. The column is
/// added here so the SLA records match every other Step 4 table
/// (which all track `updated_by`); existing rows get ''.
pub const MIGRATION_V5_SQL: &str = r#"
ALTER TABLE itsm_sla_policies ADD COLUMN updated_by TEXT NOT NULL DEFAULT '';
ALTER TABLE itsm_sla_calendars ADD COLUMN updated_by TEXT NOT NULL DEFAULT '';
"#;

/// ITSM Step 4 fix (2026-12-01, found while reconciling the renderer
/// types against the engine serializers): `itsm.request.updateTask`
/// REQUIRED a reason when skipping a fulfilment task, then discarded
/// it — the reason was validated and never stored, so no caller could
/// ever see why a task was skipped. The column is added here and the
/// UPDATE + serializer now carry it (`skippedReason`).
pub const MIGRATION_V6_SQL: &str = r#"
ALTER TABLE itsm_request_tasks ADD COLUMN skipped_reason TEXT;
"#;

/// ITSM Step 5 — universal event envelope + schema registry, dispatcher
/// / DLQ, ECA rules, Kafka config (Track A).
///
/// Forward-only. Extends `itsm_outbox` with `source` / `workspace` /
/// `schema_id` (existing rows are backfilled in place: source
/// 'molecule', workspace 'default', schema_id
/// `<event_type>/v<event_version>` — event_id, aggregate_sequence and
/// all existing events are preserved). New tables: `event_schemas`
/// (the registry; an event type/version not in it is refused at
/// emission, never silently accepted), `event_deliveries` (per-consumer
/// delivery tracking), `eca_rules` / `eca_rule_versions` /
/// `eca_rule_runs`, `kafka_config` (broker + TLS/SASL shape; the
/// password is a SECRET REFERENCE only — no password value is ever
/// stored here). Seeds the registry with every catalogue §15 event
/// plus the Step 5 additions, and exactly the four Step 5 seed ECA
/// rules (enabled by default). Never edit this string: its SHA-256 is
/// recorded in `schema_migrations`, and a mismatch aborts startup.
pub const MIGRATION_V7_SQL: &str = r#"
ALTER TABLE itsm_outbox ADD COLUMN source TEXT NOT NULL DEFAULT 'molecule';
ALTER TABLE itsm_outbox ADD COLUMN workspace TEXT NOT NULL DEFAULT 'default';
ALTER TABLE itsm_outbox ADD COLUMN schema_id TEXT NOT NULL DEFAULT '';
UPDATE itsm_outbox SET schema_id = event_type || '/v' || event_version WHERE schema_id = '';
CREATE INDEX IF NOT EXISTS idx_itsm_outbox_type ON itsm_outbox(event_type, created_at);
CREATE TABLE IF NOT EXISTS event_schemas (
    event_type TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    schema_id TEXT NOT NULL UNIQUE,
    compatibility TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    superseded_by TEXT,
    PRIMARY KEY (event_type, version)
);
CREATE TABLE IF NOT EXISTS event_deliveries (
    event_id TEXT NOT NULL,
    consumer TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    last_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (event_id, consumer)
);
CREATE INDEX IF NOT EXISTS idx_event_deliveries_status ON event_deliveries(status, next_attempt_at);
CREATE TABLE IF NOT EXISTS eca_rules (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    trigger_event_type TEXT NOT NULL,
    condition_json TEXT NOT NULL DEFAULT '{}',
    actions_json TEXT NOT NULL DEFAULT '[]',
    enabled INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS eca_rule_versions (
    id TEXT PRIMARY KEY,
    rule_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    condition_json TEXT NOT NULL DEFAULT '{}',
    actions_json TEXT NOT NULL DEFAULT '[]',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_eca_rule_versions_rule ON eca_rule_versions(rule_id, version);
CREATE TABLE IF NOT EXISTS eca_rule_runs (
    id TEXT PRIMARY KEY,
    rule_id TEXT NOT NULL,
    rule_version INTEGER NOT NULL,
    triggering_event_id TEXT NOT NULL,
    correlation_id TEXT,
    condition_result INTEGER NOT NULL DEFAULT 0,
    actions_json TEXT NOT NULL DEFAULT '[]',
    duration_ms INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_eca_rule_runs_rule ON eca_rule_runs(rule_id, created_at);
CREATE INDEX IF NOT EXISTS idx_eca_rule_runs_event ON eca_rule_runs(triggering_event_id);
CREATE TABLE IF NOT EXISTS kafka_config (
    id TEXT PRIMARY KEY,
    broker TEXT NOT NULL,
    tls INTEGER NOT NULL DEFAULT 0,
    sasl_mechanism TEXT NOT NULL DEFAULT 'none',
    sasl_username TEXT NOT NULL DEFAULT '',
    password_secret_ref TEXT,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.created', 1, 'itsm.incident.created/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.updated', 1, 'itsm.incident.updated/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.assigned', 1, 'itsm.incident.assigned/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.priority_changed', 1, 'itsm.incident.priority_changed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.escalated', 1, 'itsm.incident.escalated/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.major_declared', 1, 'itsm.incident.major_declared/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.major_cleared', 1, 'itsm.incident.major_cleared/v1', 'Step 2 addition: every mutation has an event', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.resolved', 1, 'itsm.incident.resolved/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.closed', 1, 'itsm.incident.closed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.reopened', 1, 'itsm.incident.reopened/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.cancelled', 1, 'itsm.incident.cancelled/v1', 'Step 2 addition', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.comment_added', 1, 'itsm.incident.comment_added/v1', 'catalogue §3', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.worklog_added', 1, 'itsm.incident.worklog_added/v1', 'catalogue §3 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.linked', 1, 'itsm.incident.linked/v1', 'Step 2 addition', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.deleted', 1, 'itsm.incident.deleted/v1', 'Step 2 addition', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.status_changed', 1, 'itsm.incident.status_changed/v1', 'catalogue §3 (lifecycle axis)', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.sla_breached', 1, 'itsm.incident.sla_breached/v1', 'catalogue §3 (SLA evaluator)', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.sla_at_risk', 1, 'itsm.incident.sla_at_risk/v1', 'catalogue §3 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.created', 1, 'itsm.change.created/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.imported', 1, 'itsm.change.imported/v1', 'catalogue §15 (adapter only; not emitted in Step 5)', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.updated', 1, 'itsm.change.updated/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.submitted', 1, 'itsm.change.submitted/v1', 'catalogue §4 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.assessment_completed', 1, 'itsm.change.assessment_completed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.approval_requested', 1, 'itsm.change.approval_requested/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.approved', 1, 'itsm.change.approved/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.rejected', 1, 'itsm.change.rejected/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.approval_revoked', 1, 'itsm.change.approval_revoked/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.approval_expired', 1, 'itsm.change.approval_expired/v1', 'catalogue §4 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.scheduled', 1, 'itsm.change.scheduled/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.precheck_started', 1, 'itsm.change.precheck_started/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.precheck_completed', 1, 'itsm.change.precheck_completed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.execution_started', 1, 'itsm.change.execution_started/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.execution_completed', 1, 'itsm.change.execution_completed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.execution_failed', 1, 'itsm.change.execution_failed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.rollback_started', 1, 'itsm.change.rollback_started/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.rollback_completed', 1, 'itsm.change.rollback_completed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.verification_passed', 1, 'itsm.change.verification_passed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.verification_failed', 1, 'itsm.change.verification_failed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.closed', 1, 'itsm.change.closed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.cancelled', 1, 'itsm.change.cancelled/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.deleted', 1, 'itsm.change.deleted/v1', 'Step 3 addition', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.template_created', 1, 'itsm.change.template_created/v1', 'Step 5: change-template creation had no event', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.template_deactivated', 1, 'itsm.change.template_deactivated/v1', 'Step 5: template deactivation had no event', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.calendar_entry_created', 1, 'itsm.change.calendar_entry_created/v1', 'Step 5: calendar-entry creation had no event', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.customfield.created', 1, 'itsm.customfield.created/v1', 'Step 5: custom-field definition creation had no event', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.customfield.updated', 1, 'itsm.customfield.updated/v1', 'Step 5: custom-field definition update had no event', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.customfield.deprecated', 1, 'itsm.customfield.deprecated/v1', 'Step 5: custom-field definition deprecation had no event', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.created', 1, 'itsm.problem.created/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.updated', 1, 'itsm.problem.updated/v1', 'catalogue §5', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.assigned', 1, 'itsm.problem.assigned/v1', 'catalogue §5', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.root_cause_identified', 1, 'itsm.problem.root_cause_identified/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.known_error_created', 1, 'itsm.problem.known_error_created/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.workaround_added', 1, 'itsm.problem.workaround_added/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.resolved', 1, 'itsm.problem.resolved/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.closed', 1, 'itsm.problem.closed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.reopened', 1, 'itsm.problem.reopened/v1', 'catalogue §5 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.deleted', 1, 'itsm.problem.deleted/v1', 'Step 4 addition', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.created', 1, 'itsm.request.created/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.updated', 1, 'itsm.request.updated/v1', 'catalogue §6', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.approval_requested', 1, 'itsm.request.approval_requested/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.approved', 1, 'itsm.request.approved/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.rejected', 1, 'itsm.request.rejected/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.fulfilment_started', 1, 'itsm.request.fulfilment_started/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.fulfilled', 1, 'itsm.request.fulfilled/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.fulfilment_failed', 1, 'itsm.request.fulfilment_failed/v1', 'catalogue §6 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.closed', 1, 'itsm.request.closed/v1', 'catalogue §6', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.cancelled', 1, 'itsm.request.cancelled/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.deleted', 1, 'itsm.request.deleted/v1', 'Step 4 addition', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.task.created', 1, 'itsm.task.created/v1', 'catalogue §6 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.task.completed', 1, 'itsm.task.completed/v1', 'catalogue §6 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.created', 1, 'itsm.cmdb.ci.created/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.updated', 1, 'itsm.cmdb.ci.updated/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.retired', 1, 'itsm.cmdb.ci.retired/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci_deleted', 1, 'itsm.cmdb.ci_deleted/v1', 'catalogue §7 tombstone', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci_status_changed', 1, 'itsm.cmdb.ci_status_changed/v1', 'catalogue §7', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.relationship.created', 1, 'itsm.cmdb.relationship.created/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.relationship.updated', 1, 'itsm.cmdb.relationship.updated/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.relationship.deleted', 1, 'itsm.cmdb.relationship.deleted/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci_discovered', 1, 'itsm.cmdb.ci_discovered/v1', 'catalogue §7 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.reconciliation_completed', 1, 'itsm.cmdb.reconciliation_completed/v1', 'catalogue §7 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci_conflict_detected', 1, 'itsm.cmdb.ci_conflict_detected/v1', 'catalogue §7', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.class_created', 1, 'itsm.cmdb.class_created/v1', 'Step 5: CMDB class creation had no event', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.catalog.created', 1, 'itsm.catalog.created/v1', 'Step 4: catalog item creation', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.catalog.updated', 1, 'itsm.catalog.updated/v1', 'Step 4: catalog item update/deactivate/activate', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.defined', 1, 'itsm.sla.defined/v1', 'catalogue §8 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.warning', 1, 'itsm.sla.warning/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.breached', 1, 'itsm.sla.breached/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.met', 1, 'itsm.sla.met/v1', 'catalogue §8 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.at_risk', 1, 'itsm.sla.at_risk/v1', 'catalogue §8 alias of warning', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.updated', 1, 'itsm.sla.updated/v1', 'Step 5: SLA policy/calendar/pause changes had no event', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.requested', 1, 'itsm.approval.requested/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.approved', 1, 'itsm.approval.approved/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.rejected', 1, 'itsm.approval.rejected/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.expired', 1, 'itsm.approval.expired/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.revoked', 1, 'itsm.approval.revoked/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.knowledge.created', 1, 'itsm.knowledge.created/v1', 'catalogue §8 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.knowledge.updated', 1, 'itsm.knowledge.updated/v1', 'catalogue §8 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.knowledge.published', 1, 'itsm.knowledge.published/v1', 'catalogue §8 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.knowledge.deleted', 1, 'itsm.knowledge.deleted/v1', 'Step 4 addition', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.notification.sent', 1, 'itsm.notification.sent/v1', 'Step 5: ECA notification.send action; payload carries recipient type/id + subject reference, never secrets', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.connected', 1, 'itsm.integration.connected/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.disconnected', 1, 'itsm.integration.disconnected/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.capabilities_discovered', 1, 'itsm.integration.capabilities_discovered/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.capability_changed', 1, 'itsm.integration.capability_changed/v1', 'catalogue §9 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.health_changed', 1, 'itsm.integration.health_changed/v1', 'catalogue §9', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.import_started', 1, 'itsm.integration.import_started/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.import_completed', 1, 'itsm.integration.import_completed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.import_failed', 1, 'itsm.integration.import_failed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.sync_started', 1, 'itsm.integration.sync_started/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.sync_completed', 1, 'itsm.integration.sync_completed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.sync_failed', 1, 'itsm.integration.sync_failed/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.sync_conflict', 1, 'itsm.integration.sync_conflict/v1', 'catalogue §15', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.record_synchronized', 1, 'itsm.sync.record_synchronized/v1', 'catalogue §9', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.record_created', 1, 'itsm.sync.record_created/v1', 'catalogue §9 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.conflict_resolved', 1, 'itsm.sync.conflict_resolved/v1', 'catalogue §9', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.quarantined', 1, 'itsm.sync.quarantined/v1', 'catalogue §9 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.webhook.received', 1, 'itsm.webhook.received/v1', 'catalogue §9 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.webhook.rejected', 1, 'itsm.webhook.rejected/v1', 'catalogue §9 proposed', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.login_succeeded', 1, 'molecule.security.login_succeeded/v1', 'catalogue §10', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.login_failed', 1, 'molecule.security.login_failed/v1', 'catalogue §10', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.account_locked', 1, 'molecule.security.account_locked/v1', 'catalogue §10', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.session_revoked', 1, 'molecule.security.session_revoked/v1', 'catalogue §10', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.approval_requested', 1, 'molecule.security.approval_requested/v1', 'catalogue §10', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.approval_approved', 1, 'molecule.security.approval_approved/v1', 'catalogue §10', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.approval_rejected', 1, 'molecule.security.approval_rejected/v1', 'catalogue §10', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.policy_changed', 1, 'molecule.security.policy_changed/v1', 'catalogue §10', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.secret_rotated', 1, 'molecule.security.secret_rotated/v1', 'catalogue §10 (metadata only)', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.secret_created', 1, 'molecule.security.secret_created/v1', 'Step 5: secret creation had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.secret_deleted', 1, 'molecule.security.secret_deleted/v1', 'Step 5: secret deletion had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.user_created', 1, 'molecule.security.user_created/v1', 'Step 5: user creation had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.user_updated', 1, 'molecule.security.user_updated/v1', 'Step 5: user update/status/role change had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.role_created', 1, 'molecule.security.role_created/v1', 'Step 5: role creation had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.role_updated', 1, 'molecule.security.role_updated/v1', 'Step 5: role update had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.role_deleted', 1, 'molecule.security.role_deleted/v1', 'Step 5: role deletion had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.password_changed', 1, 'molecule.security.password_changed/v1', 'Step 5: password change had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.mfa_changed', 1, 'molecule.security.mfa_changed/v1', 'Step 5: MFA setup/verify had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.recovery_codes_regenerated', 1, 'molecule.security.recovery_codes_regenerated/v1', 'Step 5: recovery-code regeneration had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.settings_changed', 1, 'molecule.security.settings_changed/v1', 'Step 5: settings.set had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_client_changed', 1, 'molecule.network.aaa_client_changed/v1', 'catalogue §10', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_config_changed', 1, 'molecule.network.aaa_config_changed/v1', 'Step 5: TACACS+/RADIUS config change had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.server_group_changed', 1, 'molecule.network.server_group_changed/v1', 'Step 5: server-group change had no §10 name', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO eca_rules(id, name, version, trigger_event_type, condition_json, actions_json, enabled, created_by, created_at, updated_at) VALUES
('itsm.sla.evaluate-on-incident-created', 'itsm.sla.evaluate-on-incident-created', 1, 'itsm.incident.created', '{"all":[]}', '[{"type":"sla.evaluate"}]', 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('itsm.sla.breach-notify', 'itsm.sla.breach-notify', 1, 'itsm.sla.breached', '{"all":[]}', '[{"type":"notification.send","to":["payload.assignmentGroup","payload.managerId"],"subjectRef":"sla-breach"}]', 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('itsm.change.approved-reminder', 'itsm.change.approved-reminder', 1, 'itsm.change.approved', '{"field":"payload.scheduledStart","op":"exists","value":false}', '[{"type":"notification.send","to":["payload.requesterId"],"subjectRef":"change-approved-no-window"}]', 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('itsm.knowledge.published-notify', 'itsm.knowledge.published-notify', 1, 'itsm.knowledge.published', '{"all":[]}', '[{"type":"notification.send","to":["payload.authorId","payload.linkedRecordIds"],"subjectRef":"knowledge-published"}]', 1, 'system', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
"#;

/// ITSM Step 6 — global search (SQLite FTS5 provider).
///
/// Forward-only. New tables: `search_documents` (companion table —
/// one row per indexed document, the source of truth for "what is
/// indexed, at which version"), `search_documents_fts` (standalone
/// FTS5 table, Design B of the FTS5 spec: the indexing worker writes
/// both tables in one transaction; NO triggers anywhere),
/// `search_mappings` (versioned per-record-type allow-list field
/// mappings, seeded at v1), `search_schema_versions` (provider schema
/// versions), `search_index_state` (indexer progress: last indexed
/// event, last audit row, backfill state, last reconcile result).
/// Also marks `itsm.incident.sla_breached` SUPERSEDED in the registry
/// (`superseded_by='itsm.sla.breached'`): Step 5 recorded it as a
/// registered-but-never-emitted alias of `itsm.sla.breached`; this
/// closes that follow-up. Never edit this string: its SHA-256 is
/// recorded in `schema_migrations`, and a mismatch aborts startup.
pub const MIGRATION_V8_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS search_documents (
    id INTEGER PRIMARY KEY,
    molecule_id TEXT NOT NULL UNIQUE,
    source_id TEXT NOT NULL,
    record_type TEXT NOT NULL,
    record_version INTEGER,
    number TEXT,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    status TEXT,
    assignee TEXT,
    owner TEXT,
    category TEXT,
    filters_json TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    indexed_at TEXT NOT NULL,
    schema_version INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_search_documents_type ON search_documents(record_type);
CREATE INDEX IF NOT EXISTS idx_search_documents_source ON search_documents(record_type, source_id);
CREATE VIRTUAL TABLE IF NOT EXISTS search_documents_fts USING fts5(
    title,
    body,
    record_type UNINDEXED,
    status UNINDEXED,
    assignee UNINDEXED,
    owner UNINDEXED,
    category UNINDEXED,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3 4'
);
CREATE TABLE IF NOT EXISTS search_mappings (
    record_type TEXT PRIMARY KEY,
    mapping_version INTEGER NOT NULL DEFAULT 1,
    text_fields_json TEXT NOT NULL,
    filter_fields_json TEXT NOT NULL,
    never_indexed_json TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    updated_by TEXT NOT NULL DEFAULT 'system'
);
CREATE TABLE IF NOT EXISTS search_schema_versions (
    provider TEXT PRIMARY KEY,
    schema_version INTEGER NOT NULL,
    tokenizer TEXT NOT NULL,
    prefix TEXT NOT NULL,
    bm25_title_weight REAL NOT NULL,
    bm25_body_weight REAL NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS search_index_state (
    id TEXT PRIMARY KEY,
    last_indexed_event_id TEXT,
    last_audit_rowid INTEGER NOT NULL DEFAULT 0,
    backfill_done INTEGER NOT NULL DEFAULT 0,
    backfill_total INTEGER NOT NULL DEFAULT 0,
    backfill_indexed INTEGER NOT NULL DEFAULT 0,
    reindex_state_json TEXT NOT NULL DEFAULT '{}',
    last_reconcile_json TEXT,
    updated_at TEXT NOT NULL
);
INSERT OR IGNORE INTO search_schema_versions(provider, schema_version, tokenizer, prefix, bm25_title_weight, bm25_body_weight, updated_at) VALUES ('fts5', 1, 'unicode61 remove_diacritics 2', '2 3 4', 10.0, 1.0, '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO search_index_state(id, last_indexed_event_id, last_audit_rowid, backfill_done, backfill_total, backfill_indexed, reindex_state_json, last_reconcile_json, updated_at) VALUES ('search-indexer', NULL, 0, 0, 0, 0, '{}', NULL, '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('incident', 1, '["title", "description"]', '["status", "priority", "category", "service", "assignee", "created_at"]', '["resolution_notes", "tags_json"]', '2026-12-01T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('change', 1, '["title", "description"]', '["type", "risk", "status", "configuration_item_ids"]', '["implementation_plan", "verification_plan", "backout_plan", "risk_assessment", "impact_assessment"]', '2026-12-01T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('problem', 1, '["title", "description", "known_error"]', '["status", "category", "owner", "created_at"]', '["root_cause", "workaround", "resolution_notes", "trend_notes"]', '2026-12-01T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('request', 1, '["title", "description", "catalog_item"]', '["status", "type", "assignee", "created_at"]', '["requested_fields_json", "fulfilment_evidence"]', '2026-12-01T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('cmdb', 1, '["name", "type", "attributes", "relationship_names"]', '["status", "type", "owner", "site", "criticality"]', '["attributes_json.*secret*", "attributes_json.*password*", "attributes_json.*token*", "attributes_json.*credential*", "attributes_json.*community*"]', '2026-12-01T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('knowledge', 1, '["title", "body", "tags"]', '["status", "category", "visibility", "created_at"]', '["author_id", "reviewer_id"]', '2026-12-01T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('audit', 1, '["action", "actor", "record_reference"]', '["action", "actor", "created_at"]', '["reason", "prev_hash", "hash"]', '2026-12-01T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('user', 1, '["display_name", "username"]', '["status", "created_at"]', '["password_hash", "mfa_secret_enc", "recovery_codes_json", "roles_json", "last_login_at"]', '2026-12-01T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('device', 1, '["hostname", "address", "client_name"]', '["status", "service", "created_at"]', '["secret_enc"]', '2026-12-01T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('secret', 1, '["name", "description", "references"]', '["kind", "created_at"]', '["value_enc"]', '2026-12-01T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('role', 1, '["name", "description"]', '["created_at"]', '["permissions"]', '2026-12-01T00:00:00Z', 'system');
UPDATE event_schemas SET superseded_by = 'itsm.sla.breached' WHERE event_type = 'itsm.incident.sla_breached' AND version = 1;
"#;

pub const MIGRATION_V9_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS integration_adapters (
    adapter_key TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    platform TEXT NOT NULL,
    adapter_version TEXT NOT NULL,
    api_versions_json TEXT NOT NULL DEFAULT '[]',
    min_api_version TEXT NOT NULL DEFAULT '',
    capabilities_json TEXT NOT NULL DEFAULT '[]',
    event_types_json TEXT NOT NULL DEFAULT '[]',
    implementation TEXT NOT NULL DEFAULT 'not-implemented',
    notes TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS integration_instances (
    id TEXT PRIMARY KEY,
    adapter_key TEXT NOT NULL,
    display_name TEXT NOT NULL,
    base_url TEXT NOT NULL,
    api_version TEXT NOT NULL,
    deployment TEXT NOT NULL DEFAULT 'cloud',
    auth_method TEXT NOT NULL DEFAULT 'api-key',
    auth_secret_id TEXT,
    enabled INTEGER NOT NULL DEFAULT 1,
    allow_plaintext_loopback INTEGER NOT NULL DEFAULT 0,
    trusted_auto_import INTEGER NOT NULL DEFAULT 0,
    direction_defaults_json TEXT NOT NULL DEFAULT '{}',
    ownership_json TEXT NOT NULL DEFAULT '{}',
    health_state TEXT NOT NULL DEFAULT 'unknown',
    last_tested_at TEXT,
    last_test_result_json TEXT,
    rate_limit_until TEXT,
    consecutive_429 INTEGER NOT NULL DEFAULT 0,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    deleted_by TEXT
);
CREATE TABLE IF NOT EXISTS integration_connection_tests (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    tested_at TEXT NOT NULL,
    tested_by TEXT NOT NULL,
    outcome TEXT NOT NULL,
    checks_json TEXT NOT NULL DEFAULT '{}',
    error_code TEXT,
    error_message TEXT,
    latency_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_integration_tests_instance ON integration_connection_tests(instance_id, tested_at);
CREATE TABLE IF NOT EXISTS integration_capabilities (
    instance_id TEXT NOT NULL,
    capability TEXT NOT NULL,
    state TEXT NOT NULL,
    limits_json TEXT NOT NULL DEFAULT '[]',
    verified_at TEXT,
    basis TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    PRIMARY KEY (instance_id, capability)
);
CREATE TABLE IF NOT EXISTS integration_mappings (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    aggregate TEXT NOT NULL,
    version INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft',
    definition_json TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    approved_by TEXT,
    approved_at TEXT,
    superseded_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_integration_mappings_instance ON integration_mappings(instance_id, aggregate, version);
CREATE TABLE IF NOT EXISTS integration_correlations (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    record_type TEXT NOT NULL,
    molecule_id TEXT NOT NULL,
    external_id TEXT NOT NULL,
    external_url TEXT,
    direction TEXT NOT NULL DEFAULT 'inbound',
    field_direction_json TEXT NOT NULL DEFAULT '{}',
    ownership_json TEXT NOT NULL DEFAULT '{}',
    sync_state TEXT NOT NULL DEFAULT 'in_sync',
    last_sync_at TEXT,
    last_external_version TEXT,
    last_synced_json TEXT NOT NULL DEFAULT '{}',
    loop_count INTEGER NOT NULL DEFAULT 0,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    disabled_reason TEXT,
    UNIQUE(instance_id, record_type, external_id),
    UNIQUE(instance_id, record_type, molecule_id)
);
CREATE INDEX IF NOT EXISTS idx_integration_corr_molecule ON integration_correlations(record_type, molecule_id);
CREATE TABLE IF NOT EXISTS integration_snapshots (
    id TEXT PRIMARY KEY,
    correlation_id TEXT,
    instance_id TEXT NOT NULL,
    external_id TEXT NOT NULL,
    record_type TEXT NOT NULL,
    fetched_at TEXT NOT NULL,
    fetch_method TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    payload_bytes INTEGER NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_integration_snapshots_instance ON integration_snapshots(instance_id, external_id, fetched_at);
CREATE TABLE IF NOT EXISTS integration_sync_runs (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'poll',
    direction TEXT NOT NULL DEFAULT 'inbound',
    status TEXT NOT NULL,
    mapping_version INTEGER,
    definition_version INTEGER,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    counts_json TEXT NOT NULL DEFAULT '{}',
    error_code TEXT,
    error_message TEXT,
    duration_ms INTEGER,
    started_by TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_integration_runs_instance ON integration_sync_runs(instance_id, started_at);
CREATE TABLE IF NOT EXISTS integration_review_queue (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    record_type TEXT NOT NULL,
    molecule_id TEXT,
    external_id TEXT,
    kind TEXT NOT NULL,
    field_name TEXT,
    old_value_json TEXT,
    incoming_value_json TEXT,
    current_value_json TEXT,
    ownership TEXT,
    proposed_resolution TEXT,
    reason TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    sync_run_id TEXT,
    snapshot_id TEXT,
    created_at TEXT NOT NULL,
    resolved_by TEXT,
    resolved_at TEXT,
    resolution TEXT,
    resolution_note TEXT
);
CREATE INDEX IF NOT EXISTS idx_integration_review_instance ON integration_review_queue(instance_id, status, created_at);
CREATE TABLE IF NOT EXISTS integration_quarantine (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    external_id TEXT NOT NULL,
    record_type TEXT NOT NULL,
    field_name TEXT NOT NULL,
    field_value_json TEXT,
    reason TEXT NOT NULL,
    sync_run_id TEXT,
    status TEXT NOT NULL DEFAULT 'open',
    created_at TEXT NOT NULL,
    resolved_by TEXT,
    resolved_at TEXT,
    resolution TEXT
);
CREATE INDEX IF NOT EXISTS idx_integration_quarantine_instance ON integration_quarantine(instance_id, status, created_at);
CREATE TABLE IF NOT EXISTS integration_generic_definitions (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft',
    openapi_hash TEXT NOT NULL,
    openapi_version TEXT NOT NULL,
    document_json TEXT NOT NULL,
    selected_endpoints_json TEXT NOT NULL DEFAULT '[]',
    allowlist_json TEXT NOT NULL DEFAULT '[]',
    allow_write INTEGER NOT NULL DEFAULT 0,
    allow_delete INTEGER NOT NULL DEFAULT 0,
    pagination_json TEXT NOT NULL DEFAULT '{}',
    rate_limit_json TEXT NOT NULL DEFAULT '{}',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    tested_at TEXT,
    tested_by TEXT,
    superseded_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_integration_generic_instance ON integration_generic_definitions(instance_id, version);
INSERT OR IGNORE INTO integration_adapters(adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at) VALUES ('servicenow', 'ServiceNow', 'servicenow', '0.0.0', '["v2"]', 'v2', '["incidents.read","incidents.write","changes.read","changes.write","problems.read","problems.write","requests.read","requests.write","cmdb.read","cmdb.write","comments","worklogs","attachments","webhooks","incremental_poll","bulk_import","bulk_export","sla.read","approvals.read","approvals.write","knowledge.read","users.read","groups.read"]', '["itsm.integration.connected","itsm.integration.sync_started","itsm.integration.sync_completed"]', 'not-implemented', 'Step 8 adapter (D-12 order #1). Registered only; no code in Step 7.', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO integration_adapters(adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at) VALUES ('helix', 'BMC Helix ITSM', 'helix', '0.0.0', '["26.2"]', '26.2', '["incidents.read","incidents.write","changes.read","changes.write","problems.read","problems.write","requests.read","requests.write","cmdb.read","comments","worklogs","attachments","incremental_poll"]', '["itsm.integration.connected","itsm.integration.sync_started","itsm.integration.sync_completed"]', 'not-implemented', 'Step 8 adapter (D-12 order #2). First profile: Helix ITSM SaaS 26.2 (S-06). Registered only; no code in Step 7.', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO integration_adapters(adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at) VALUES ('jira', 'Jira Service Management', 'jira', '0.0.0', '["v3"]', 'v3', '["incidents.read","incidents.write","changes.read","changes.write","problems.read","problems.write","requests.read","requests.write","comments","worklogs","attachments","incremental_poll"]', '["itsm.integration.connected","itsm.integration.sync_started","itsm.integration.sync_completed"]', 'not-implemented', 'Step 8 adapter (D-12 order #3). Jira Cloud only in v1 (S-07). Registered only; no code in Step 7.', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO integration_adapters(adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at) VALUES ('manageengine', 'ManageEngine ServiceDesk Plus', 'manageengine', '0.0.0', '["v3"]', 'v3', '["incidents.read","incidents.write","changes.read","changes.write","problems.read","problems.write","requests.read","requests.write","cmdb.read","comments","attachments","incremental_poll"]', '["itsm.integration.connected","itsm.integration.sync_started","itsm.integration.sync_completed"]', 'not-implemented', 'Step 8 adapter (D-12 order #4). Registered only; no code in Step 7.', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO integration_adapters(adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at) VALUES ('ivanti', 'Ivanti Neurons for ITSM', 'ivanti', '0.0.0', '["odatav2","v2"]', 'odatav2', '["incidents.read","incidents.write","changes.read","changes.write","problems.read","problems.write","requests.read","requests.write","comments","attachments","incremental_poll"]', '["itsm.integration.connected","itsm.integration.sync_started","itsm.integration.sync_completed"]', 'not-implemented', 'Step 8 adapter (D-12 order #5). Registered only; no code in Step 7.', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO integration_adapters(adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at) VALUES ('freshservice', 'Freshservice', 'freshservice', '0.0.0', '["v2"]', 'v2', '["incidents.read","incidents.write","changes.read","changes.write","problems.read","problems.write","requests.read","requests.write","comments","attachments","incremental_poll"]', '["itsm.integration.connected","itsm.integration.sync_started","itsm.integration.sync_completed"]', 'not-implemented', 'Step 8 adapter (D-12 order #6). Registered only; no code in Step 7.', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO integration_adapters(adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at) VALUES ('smax', 'OpenText SMAX', 'smax', '0.0.0', '[]', '', '["incidents.read","incidents.write","changes.read","changes.write","problems.read","problems.write","requests.read","requests.write","comments","attachments"]', '["itsm.integration.connected","itsm.integration.sync_started","itsm.integration.sync_completed"]', 'not-implemented', 'Step 8 adapter (D-12 order #7). NO version floor can be stated (S-08): SMAX is gated until a version is pinned from verified docs. Registered only; no code in Step 7.', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO integration_adapters(adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at) VALUES ('solarwinds', 'SolarWinds Service Desk', 'solarwinds', '0.0.0', '["v2.1"]', 'v2.1', '["incidents.read","incidents.write","changes.read","changes.write","problems.read","problems.write","requests.read","requests.write","cmdb.read","comments","attachments","incremental_poll"]', '["itsm.integration.connected","itsm.integration.sync_started","itsm.integration.sync_completed"]', 'not-implemented', 'Step 8 adapter (D-12 order #8). Registered only; no code in Step 7.', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO integration_adapters(adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at) VALUES ('generic-rest', 'Generic REST / OpenAPI', 'generic-rest', '1.0.0', '["3.x"]', '3.x', '["incidents.read","incidents.write","changes.read","changes.write","problems.read","problems.write","requests.read","requests.write","comments","attachments","incremental_poll"]', '["itsm.integration.connected","itsm.integration.sync_started","itsm.integration.sync_completed"]', 'implemented', 'Step 7: the S-09 escape hatch. Driven by a versioned OpenAPI connector definition + mapping; loopback-only HTTP in this build (no TLS client crate yet — OPEN-7-1).', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO integration_adapters(adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at) VALUES ('custom-sdk', 'Custom SDK (future)', 'custom-sdk', '0.0.0', '[]', '', '[]', '[]', 'not-implemented', 'Post-v1 only (S-09). No custom third-party adapters in v1; the SDK surface is designed so first-party adapters never depend on internals a custom adapter could not use.', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.connection_tested', 1, 'itsm.integration.connection_tested/v1', 'Step 7 addition: connection test outcome (ids/states/codes only)', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.mapping_changed', 1, 'itsm.integration.mapping_changed/v1', 'Step 7 addition: mapping version activated/superseded', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.review_required', 1, 'itsm.integration.review_required/v1', 'Step 7 addition: a record entered the manual-review queue', '2026-12-01T00:00:00Z', NULL);
"#;

/// Step 8 (migration v10): flip the 7 implemented platform adapters
/// in the registry. UPDATEs only — the v9 seed rows must already
/// exist (fresh DBs get them from v9 first); no tables are added and
/// no instance, mapping, correlation, or sync-run data is touched.
/// SMAX stays `not-implemented`: its note records the S-08 gate.
pub const MIGRATION_V10_SQL: &str = r#"
UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #1), v1.0.0. Table API v2 pinned; Basic + OAuth Bearer auth; incidents poll via sys_updated_on watermark; no numeric quota coded (per-instance rate-limit rules; 429 + Retry-After honoured). Dossier basis: Table/Attachment APIs verified in official docs 2026-12-01; Change/Catalog/CMDB paths corroborated only — capabilities recorded supported_untested until probed on the tenant. No live tenant test.' WHERE adapter_key = 'servicenow';
UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #2), v1.0.0. First profile: Helix ITSM SaaS 26.2 platform REST API + CMDB 23.3 read (S-06 RESOLVED-CONDITIONAL: if the estate is not SaaS 26.2, this profile switches and 26.2 findings become supported_untested). AR-JWT auth — token stored as an engine secret; in-engine login/refresh not built in v1 (OPEN-8-1). Simplified REST v2 not implemented in v1.' WHERE adapter_key = 'helix';
UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #3), v1.0.0. Jira Cloud only in v1 (S-07 RESOLVED-CONDITIONAL; Data Center gated). Platform v3 + JSM Cloud REST; Basic (email + API token) + OAuth 3LO Bearer. Polling default (D-13); Jira verified dynamic-webhook API noted but no listener ships.' WHERE adapter_key = 'jira';
UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #4), v1.0.0. API v3; on-prem API-key auth via authtoken header (verified) + Cloud Zoho OAuth Bearer; whether Cloud accepts authtoken is unverified/contradictory — tenant test decides. Endpoint paths corroborated only (lowest-confidence dossier); 429 backoff default 300 s per dossier guidance; no numeric quota coded.' WHERE adapter_key = 'manageengine';
UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #5), v1.0.0. OData v2 + REST V2; rest_api_key auth (Authorization: rest_api_key=<ref>). OData $top/$skip pagination. Documented 100,000 calls/24 h limit recorded, not enforced as a quota. Webhooks inbound-only on the platform (unsupported outbound).' WHERE adapter_key = 'ivanti';
UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #6), v1.0.0. API v2; Basic auth with API key as username (secret form apikey:X). page/per_page pagination; updated_since incremental poll. Plan-based rate limits recorded, not coded; 429 + Retry-After honoured.' WHERE adapter_key = 'freshservice';
UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #8), v1.0.0. API v2.1 via Accept header (application/vnd.samanage.v2.1+json); X-Samanage-Authorization Bearer token; 406 = unsupported version. Pagination params unverified in official docs (secondary only). Plan rate limits (Advanced 1,000/min; Premier 1,500/min) recorded, not coded.' WHERE adapter_key = 'solarwinds';
UPDATE integration_adapters SET notes = 'Step 8 adapter (D-12 order #7). GATED (S-08): no version floor can be pinned from verified docs — the EMS REST API is versioned by product release (2022.11, 2023.05, 24.x, 25.x, 26.x), not by a URI version, and no version endpoint exists to refuse below at connect time. Web re-check 2026-12-01 confirmed EMS docs across releases with no pinnable API version. Adapter stays not-implemented until a version is pinned from verified docs + tenant test.' WHERE adapter_key = 'smax';
"#;

/// Migration v11: ITSM Step 9 — intelligence foundation (decision
/// intelligence contracts, feature extraction, evaluation harness +
/// model governance, feedback loop, provider interface).
///
/// Tables:
/// * `intel_providers` — provider registry. `rules` is implemented
///   (in-process deterministic rules, v1.0.0); `laya-onnx` and
///   `onnx-local` are seeded `not-configured` stubs — the Laya
///   Option A runtime is Step 10's concern and needs the `ort` /
///   `laya-onnx` crate approval plus the second production approval
///   (standing gate 2026-12-01). No cloud provider exists; the
///   cloud allow-list starts empty (D-08).
/// * `intel_use_cases` — versioned use-case registry with routing.
///   `incident.duplicate_detection` and `incident.classification`
///   route to `rules` (active). `change.risk` is `gated` with no
///   provider: S-14 / architecture §7.4 — it ships only with
///   sufficient historical data, a held-out evaluation meeting
///   pre-agreed thresholds, and demonstrated calibration/abstention.
///   Step 9 produces no risk score, ever.
/// * `intel_models` — model registry / model cards (governance doc
///   §3). Two seeded rule-pack cards (slim cards, governance §3.6)
///   for the rules provider, `active`, owned by `system`.
/// * `intel_decisions` — decision/prediction records with full
///   provenance (contracts §5.2): provider/model/schema/feature
///   versions, source record type/id/version, result, evidence,
///   validation status, human decision (filled by feedback only —
///   the original recommendation is never edited).
/// * `intel_feedback` — append-only human feedback, one record per
///   decision (accepted / edited / rejected + coded reason).
///   Feedback never auto-applies: no code path exists from a
///   decision to a record mutation.
/// * `intel_datasets` / `intel_dataset_rows` — versioned datasets
///   per use case, split train / calibration / held-out. Disjointness
///   is enforced in code (a record id lives in at most one split per
///   use case) and by UNIQUE(dataset_id, record_id). A secret found
///   in a dataset row is a data incident (S-20): the row is refused,
///   the dataset is quarantined, and the event is audited.
/// * `intel_evaluations` — evaluation-harness runs: thresholds fixed
///   before the run, metrics (per-class precision/recall/F1,
///   confusion matrix, abstention / false-positive rates, latency),
///   baseline comparison, pass/fail. The Step 9 baseline is the rules
///   provider itself (no ML model exists to beat it); the margin is
///   recorded as 0 with that note, never invented.
pub const MIGRATION_V11_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS intel_providers (
    provider_id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    version TEXT NOT NULL,
    adapter_version TEXT NOT NULL,
    capabilities_json TEXT NOT NULL DEFAULT '[]',
    use_cases_json TEXT NOT NULL DEFAULT '[]',
    enabled INTEGER NOT NULL DEFAULT 1,
    health TEXT NOT NULL DEFAULT 'unknown',
    health_reason TEXT NOT NULL DEFAULT '',
    health_checked_at TEXT,
    notes TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS intel_use_cases (
    use_case TEXT PRIMARY KEY,
    decision_type TEXT NOT NULL,
    provider_id TEXT,
    status TEXT NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1,
    context_schema_json TEXT NOT NULL DEFAULT '{}',
    option_set_json TEXT,
    thresholds_json TEXT NOT NULL DEFAULT '{}',
    min_data INTEGER,
    gate_reason TEXT NOT NULL DEFAULT '',
    notes TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS intel_models (
    id TEXT PRIMARY KEY,
    model_id TEXT NOT NULL,
    version TEXT NOT NULL,
    use_case TEXT NOT NULL,
    kind TEXT NOT NULL,
    runtime TEXT NOT NULL,
    status TEXT NOT NULL,
    owner TEXT NOT NULL,
    input_schema_version INTEGER NOT NULL DEFAULT 1,
    output_schema_version INTEGER NOT NULL DEFAULT 1,
    feature_extractor_version INTEGER NOT NULL DEFAULT 1,
    licence TEXT NOT NULL DEFAULT '',
    training_provenance_json TEXT NOT NULL DEFAULT '{}',
    evaluation_summary_json TEXT NOT NULL DEFAULT '{}',
    min_records INTEGER,
    calibration_status TEXT NOT NULL DEFAULT 'not-applicable',
    integrity_sha256 TEXT,
    registered_by TEXT NOT NULL,
    approved_by TEXT,
    approved_at TEXT,
    approval_conditions TEXT NOT NULL DEFAULT '',
    evaluation_id TEXT,
    activated_at TEXT,
    review_due_at TEXT,
    limitations TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (model_id, version)
);
CREATE TABLE IF NOT EXISTS intel_decisions (
    id TEXT PRIMARY KEY,
    use_case TEXT NOT NULL,
    decision_type TEXT NOT NULL,
    state TEXT NOT NULL,
    kind TEXT,
    provider_id TEXT,
    provider_version TEXT,
    model_id TEXT,
    model_version TEXT,
    input_schema_version INTEGER NOT NULL DEFAULT 1,
    feature_extractor_version INTEGER NOT NULL DEFAULT 1,
    source_record_type TEXT NOT NULL,
    source_record_id TEXT NOT NULL,
    source_record_version INTEGER NOT NULL,
    request_json TEXT NOT NULL DEFAULT '{}',
    result_json TEXT NOT NULL DEFAULT '{}',
    evidence_json TEXT NOT NULL DEFAULT '{}',
    confidence REAL,
    validation_status TEXT NOT NULL DEFAULT 'validated',
    validation_reason TEXT NOT NULL DEFAULT '',
    duration_ms INTEGER NOT NULL DEFAULT 0,
    requested_by TEXT NOT NULL,
    requested_at TEXT NOT NULL,
    trigger_event_id TEXT,
    expires_at TEXT,
    human_decision TEXT,
    human_decision_by TEXT,
    human_decision_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_intel_decisions_use_case_state ON intel_decisions(use_case, state);
CREATE INDEX IF NOT EXISTS idx_intel_decisions_source ON intel_decisions(source_record_type, source_record_id);
CREATE INDEX IF NOT EXISTS idx_intel_decisions_trigger ON intel_decisions(trigger_event_id);
CREATE TABLE IF NOT EXISTS intel_feedback (
    id TEXT PRIMARY KEY,
    decision_id TEXT NOT NULL REFERENCES intel_decisions(id),
    original_recommendation_json TEXT NOT NULL,
    final_decision TEXT NOT NULL,
    final_values_json TEXT,
    correction_reason TEXT NOT NULL DEFAULT '',
    note TEXT NOT NULL DEFAULT '',
    reviewer TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (decision_id)
);
CREATE TABLE IF NOT EXISTS intel_datasets (
    id TEXT PRIMARY KEY,
    dataset_id TEXT NOT NULL UNIQUE,
    use_case TEXT NOT NULL,
    split TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    status TEXT NOT NULL DEFAULT 'active',
    provenance_json TEXT NOT NULL DEFAULT '{}',
    row_count INTEGER NOT NULL DEFAULT 0,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    quarantined_at TEXT,
    quarantine_reason TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS intel_dataset_rows (
    id TEXT PRIMARY KEY,
    dataset_id TEXT NOT NULL REFERENCES intel_datasets(id),
    record_id TEXT NOT NULL,
    record_type TEXT NOT NULL,
    record_version INTEGER NOT NULL,
    label_json TEXT NOT NULL,
    features_json TEXT NOT NULL DEFAULT '{}',
    source TEXT NOT NULL DEFAULT 'manual',
    added_by TEXT NOT NULL,
    added_at TEXT NOT NULL,
    UNIQUE (dataset_id, record_id)
);
CREATE INDEX IF NOT EXISTS idx_intel_dataset_rows_record ON intel_dataset_rows(record_id);
CREATE TABLE IF NOT EXISTS intel_evaluations (
    id TEXT PRIMARY KEY,
    evaluation_id TEXT NOT NULL UNIQUE,
    use_case TEXT NOT NULL,
    model_id TEXT NOT NULL,
    model_version TEXT NOT NULL,
    dataset_id TEXT NOT NULL,
    dataset_version INTEGER NOT NULL,
    harness_version TEXT NOT NULL,
    thresholds_json TEXT NOT NULL DEFAULT '{}',
    metrics_json TEXT NOT NULL DEFAULT '{}',
    baseline_metrics_json TEXT NOT NULL DEFAULT '{}',
    baseline_margin REAL,
    calibration_status TEXT NOT NULL DEFAULT 'not-applicable',
    passed INTEGER NOT NULL DEFAULT 0,
    rows_evaluated INTEGER NOT NULL DEFAULT 0,
    rows_skipped INTEGER NOT NULL DEFAULT 0,
    evaluated_by TEXT NOT NULL,
    evaluated_at TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT ''
);
INSERT OR IGNORE INTO intel_providers(provider_id, display_name, kind, status, version, adapter_version, capabilities_json, use_cases_json, enabled, health, health_reason, notes, created_at, updated_at) VALUES
('rules', 'Rules provider (deterministic, in-process)', 'rule_based', 'implemented', '1.0.0', '1.0.0', '["choice","abstention"]', '["incident.duplicate_detection","incident.classification"]', 1, 'available', 'In-process deterministic rules; no model, no network.', 'Step 9 rules provider. Ships first for every use case (contracts §10): deterministic token-overlap similarity for duplicate detection and keyword rules for classification. Kind rule_based: no confidence field, evidence is rule ID + matched facts.', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('laya-onnx', 'Laya adapter (ONNX, classic checkpoints)', 'ml', 'not-configured', '0.0.0', '0.0.0', '[]', '["incident.duplicate_detection"]', 0, 'unavailable', 'Not configured: no Laya runtime is wired in Step 9 (Step 10 prototype concern; needs ort/laya-onnx crate approval + the second production approval).', 'Step 9 stub (S-13 Option A). The provider interface exists; the runtime does not. Requests route to abstention (provider_unavailable), never to a faked suggestion.', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('onnx-local', 'Local ONNX provider', 'ml', 'not-configured', '0.0.0', '0.0.0', '[]', '[]', 0, 'unavailable', 'Not configured: no ONNX Runtime is bundled in Step 9 (no ort crate; see OPEN-9-1).', 'Step 9 stub. Reserved for a future local ONNX model behind the same provider interface; no model is registered.', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO intel_use_cases(use_case, decision_type, provider_id, status, schema_version, context_schema_json, option_set_json, thresholds_json, min_data, gate_reason, notes, created_at, updated_at) VALUES
('incident.duplicate_detection', 'choice', 'rules', 'active', 1, '{"fields":["title","description","category","service","lifecycleState"],"textFields":["title","description"],"recordTypes":["incident"]}', '{"kind":"candidate-pool","description":"Open incidents excluding the source record; ranked by similarity, top 5."}', '{"minSimilarity":0.35,"maxCandidates":5}', NULL, '', 'First use case (S-14): similar-incident / duplicate-and-related suggestions. Read-only recommendations with shared evidence, never auto-merge.', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('incident.classification', 'choice', 'rules', 'active', 1, '{"fields":["title","description"],"textFields":["title","description"],"recordTypes":["incident"]}', '{"id":"incident-category-v1","options":["network.device-down","network.link-down","network.latency-loss","network.vpn","network.wireless","network.dns-dhcp","network.aaa-auth","network.firewall","network.routing-switching","network.capacity","service.application","service.security-event","other"]}', '{"minKeywordHits":1}', NULL, '', 'Second use case (S-14): triage classification from title/description via keyword rules over the real incident category taxonomy. Abstains (insufficient_data) when no rule matches.', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('change.risk', 'score', NULL, 'gated', 1, '{"fields":["title","description","changeType","riskLevel"],"textFields":["title","description"],"recordTypes":["change"]}', NULL, '{"minHistoryPerClass":null}', NULL, 'S-14 / architecture §7.4: change risk ships only with sufficient historical data, a held-out evaluation meeting pre-agreed thresholds, and demonstrated calibration/abstention. No risk score is produced in Step 9.', 'Last use case (S-14), gated. Requests return an abstention (insufficient_data) with this gate reason; change risk is never wired into any decision path in Step 9.', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
INSERT OR IGNORE INTO intel_models(id, model_id, version, use_case, kind, runtime, status, owner, input_schema_version, output_schema_version, feature_extractor_version, licence, training_provenance_json, evaluation_summary_json, calibration_status, integrity_sha256, registered_by, approved_by, approved_at, approval_conditions, activated_at, review_due_at, limitations, created_at, updated_at) VALUES
('model_rules_duplicate_v1', 'rules-duplicate-detection', '1.0.0', 'incident.duplicate_detection', 'rule_based', 'rules', 'active', 'system', 1, 1, 1, 'Molecule built-in (no external artifact)', '{"source":"in-tree deterministic rules; no training data"}', '{}', 'not-applicable', NULL, 'system', 'system', '2026-12-01T00:00:00Z', 'Seeded rule-pack card (governance §3.6 slim card) by migration v11. Deterministic rules only; no ML model, no training, no confidence.', '2026-12-01T00:00:00Z', '2027-03-01T00:00:00Z', 'Token-overlap similarity only (Jaccard on redacted title/description tokens, +0.2 same category, +0.1 same service); threshold 0.35; top 5. No semantic understanding.', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
('model_rules_classification_v1', 'rules-classification', '1.0.0', 'incident.classification', 'rule_based', 'rules', 'active', 'system', 1, 1, 1, 'Molecule built-in (no external artifact)', '{"source":"in-tree deterministic rules; no training data"}', '{}', 'not-applicable', NULL, 'system', 'system', '2026-12-01T00:00:00Z', 'Seeded rule-pack card (governance §3.6 slim card) by migration v11. Deterministic rules only; no ML model, no training, no confidence.', '2026-12-01T00:00:00Z', '2027-03-01T00:00:00Z', 'Keyword rules over title/description tokens only; abstains when no keyword matches; ties resolve to the first category in taxonomy order.', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
"#;

/// Migration v12: ITSM Step 10 — Laya prototype (evaluation-only).
///
/// Tables:
/// * `intel_prototype_checkpoints` — registered checkpoint identities
///   for the prototype harness (S-13 Option A: classic encoder
///   checkpoints only, one resident at a time, local-only D-08).
///   Identity only: checkpoint id, repo revision, licence, pinned
///   opset (18, S-16), source URL, artifact SHA-256 (NULL until a
///   real artifact is hash-verified — a NULL sha256 means
///   "not verified", never "verified"), export provenance, status
///   (`proposed` on registration; no checkpoint is approved for
///   production by this step). No checkpoint artifact is bundled or
///   downloaded by the migration, and no checkpoint file is loaded
///   by the engine: live inference needs the `ort` / `laya-onnx`
///   crate approval (OPEN-9-1) plus the second production approval
///   (standing gate 2026-12-01). Registration is an admin-only,
///   audited action (`intel.prototype.checkpoint.register`).
/// * `intel_prototype_runs` — prototype harness runs over held-out
///   datasets: the evaluated provider, the checkpoint identity (when
///   one is named), thresholds fixed before the run, metrics,
///   calibration analysis, abstention analysis, the Step 9 rules
///   baseline for the same use case + dataset, and the margin
///   against it. A run against a not-configured provider
///   (`laya-onnx`, `onnx-local`) is recorded with status `blocked`
///   and the blocked reason — metrics stay NULL, never invented.
///   `passed` is NULL for blocked runs. Change-risk is not a
///   prototype use case (S-14 gated); a run for it is refused.
pub const MIGRATION_V12_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS intel_prototype_checkpoints (
    id TEXT PRIMARY KEY,
    checkpoint_id TEXT NOT NULL,
    revision TEXT,
    licence TEXT NOT NULL,
    opset INTEGER NOT NULL,
    source_url TEXT NOT NULL,
    sha256 TEXT,
    artifact_size_bytes INTEGER,
    export_provenance_json TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL DEFAULT 'proposed',
    registered_by TEXT NOT NULL,
    registered_at TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(checkpoint_id, revision)
);
CREATE TABLE IF NOT EXISTS intel_prototype_runs (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL UNIQUE,
    use_case TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    checkpoint_id TEXT,
    dataset_id TEXT NOT NULL,
    dataset_version INTEGER NOT NULL,
    harness_version TEXT NOT NULL,
    status TEXT NOT NULL,
    blocked_reason TEXT,
    metrics_json TEXT,
    calibration_json TEXT,
    abstention_json TEXT,
    baseline_metrics_json TEXT,
    baseline_margin REAL,
    thresholds_json TEXT NOT NULL,
    passed INTEGER,
    rows_evaluated INTEGER NOT NULL DEFAULT 0,
    rows_skipped INTEGER NOT NULL DEFAULT 0,
    evaluated_by TEXT NOT NULL,
    evaluated_at TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_prototype_runs_use_case ON intel_prototype_runs(use_case);
CREATE INDEX IF NOT EXISTS idx_prototype_runs_dataset ON intel_prototype_runs(dataset_id);
CREATE INDEX IF NOT EXISTS idx_prototype_checkpoints_status ON intel_prototype_checkpoints(status);
"#;

/// Migration v13: ITSM Step 11 — Elasticsearch provider (Model B
/// first, Model A supported).
///
/// Tables:
/// * `search_elasticsearch_config` — one row (id = 1): whether the
///   ES provider is enabled, deployment model (`a` = operator-managed
///   external, `b` = one-command local Docker), base URL, the API-key
///   credential as a SECRET REFERENCE (`api_key_secret_id` — the value
///   lives in the engine secret store, AES-256-GCM, never here), and
///   the versioned index name (`molecule_itsm_v1`). Disabled by
///   default; enabling is explicit, audited, `search:admin`-gated.
///   No credential value is ever stored in this table.
/// * `search_elasticsearch_state` — one row (id = 1): the last-known
///   ES state (`not-configured` | `available` | `degraded` |
///   `unavailable`), last probe time/error, consecutive failures,
///   the last event id whose effect reached ES, and cached per-type
///   document counts (from the last live `_count` — never invented).
///   `search.status` reads this cached state (fast, no network); a
///   live probe is an explicit `search.elasticsearch.probe` call.
/// * `search_es_pending` — the ES dual-write queue: documents whose
///   ES write failed (cluster down, timeout) wait here with a
///   retry/backoff schedule instead of failing the FTS5 write or
///   poisoning the Step 5 `search-indexer` delivery queue. Drained
///   (bounded) by `search.query`'s catch-up; visible in
///   `search.status` as `pendingDocuments`. Rows are never silently
///   dropped: after 10 attempts they stay pending with the last
///   error, for reconcile/rebuild to repair.
/// * `search_es_doc_versions` — per-document ES mirror state
///   (molecule id, record version last applied to ES, deleted flag):
///   the version guard that makes ES application idempotent and
///   makes deletes win over earlier upserts even when outbox
///   delivery is at-least-once and out of order.
/// * `search_schema_versions` gains the `elasticsearch` provider
///   row (schema version 1: index `molecule_itsm_v1`, mapping
///   `dynamic: strict`, the Step 6 v1 allow-list field mappings
///   extended to ES — see
///   docs/itsm/MOLECULE_ITSM_SEARCH_MAPPINGS_V1.md §7).
pub const MIGRATION_V13_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS search_elasticsearch_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    enabled INTEGER NOT NULL DEFAULT 0,
    model TEXT NOT NULL DEFAULT 'b',
    base_url TEXT NOT NULL DEFAULT '',
    api_key_secret_id TEXT,
    index_name TEXT NOT NULL DEFAULT 'molecule_itsm_v1',
    created_by TEXT NOT NULL DEFAULT 'system',
    updated_by TEXT NOT NULL DEFAULT 'system',
    updated_at TEXT NOT NULL
);
INSERT OR IGNORE INTO search_elasticsearch_config(id, enabled, model, base_url, api_key_secret_id, index_name, created_by, updated_by, updated_at) VALUES (1, 0, 'b', '', NULL, 'molecule_itsm_v1', 'system', 'system', '2026-12-01T00:00:00Z');
CREATE TABLE IF NOT EXISTS search_elasticsearch_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL DEFAULT 'not-configured',
    last_probe_at TEXT,
    last_error TEXT,
    last_indexed_event_id TEXT,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    counts_json TEXT,
    updated_at TEXT NOT NULL
);
INSERT OR IGNORE INTO search_elasticsearch_state(id, state, last_probe_at, last_error, last_indexed_event_id, consecutive_failures, counts_json, updated_at) VALUES (1, 'not-configured', NULL, NULL, NULL, 0, NULL, '2026-12-01T00:00:00Z');
CREATE TABLE IF NOT EXISTS search_es_pending (
    molecule_id TEXT NOT NULL,
    record_type TEXT NOT NULL,
    op TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    next_retry_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (molecule_id, record_type)
);
CREATE INDEX IF NOT EXISTS idx_search_es_pending_retry ON search_es_pending(next_retry_at);
CREATE TABLE IF NOT EXISTS search_es_doc_versions (
    molecule_id TEXT PRIMARY KEY,
    record_type TEXT NOT NULL,
    record_version INTEGER,
    deleted INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);
INSERT OR IGNORE INTO search_schema_versions(provider, schema_version, tokenizer, prefix, bm25_title_weight, bm25_body_weight, updated_at) VALUES ('elasticsearch', 1, 'standard', '', 10.0, 1.0, '2026-12-01T00:00:00Z');
"#;

/// Migration v14: ITSM Step 12 — advanced intelligence.
///
/// Tables:
/// * `intel_comparisons` — model-comparison runs: one row per run
///   over a held-out dataset, comparing the rules baseline against
///   every configured provider for the use case. A not-configured
///   provider (`laya-onnx`, `onnx-local`) is recorded in
///   `results_json` as `blocked` with its reason — metrics stay
///   NULL, never invented — and its margin is NULL. The rules
///   baseline margin is 0 by construction (Step 9). Pass/fail is
///   per provider against the use case's thresholds (the stored
///   per-use-case thresholds from Step 12, not invented
///   per-run numbers).
/// * `intel_calibrations` — calibration fits: one row per fit over a
///   calibration-split dataset (S-20: fit on calibration, evaluate
///   on held-out — never the reverse). Method
///   `temperature-scaling-grid-v1` for duplicate detection
///   (temperature grid-search minimising the ECE of Step 10's
///   `calibration_bins`); classification is recorded
///   `not-applicable` (the rules provider carries no confidence, so
///   there is nothing to calibrate); a not-configured provider is
///   recorded `blocked` (OPEN-9-1); fewer than 5 scored rows is
///   recorded `insufficient_data`. A fitted calibration is a
///   recorded analysis artifact only — it is NOT applied to live
///   decisions by Step 12 (no code path changes a decision score
///   from a calibration row).
/// * `intel_gate_verdicts` — change-risk gate verdicts (S-14 /
///   architecture section 7.4): the three gate conditions (sufficient
///   historical data, a passed held-out evaluation, demonstrated
///   calibration/abstention) evaluated against real data and
///   recorded with their evidence. A verdict of `refused` is the
///   honest outcome until all three are met; Step 12 records the
///   verdict, it does not ship change-risk scoring and does not
///   un-gate the use case.
///
/// Data: `change.risk` gains its Step 12 gate defaults —
/// `minHistoryPerClass` 30 closed changes (Step 12 default;
/// user confirmation welcome, OPEN-12-2) and the Step 9
/// evaluation-threshold defaults — plus `min_data` 30. These are
/// defaults for the gate evaluation, not tuned values.
pub const MIGRATION_V14_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS intel_comparisons (
    id TEXT PRIMARY KEY,
    comparison_id TEXT NOT NULL UNIQUE,
    use_case TEXT NOT NULL,
    dataset_id TEXT NOT NULL,
    dataset_version INTEGER NOT NULL,
    harness_version TEXT NOT NULL,
    thresholds_json TEXT NOT NULL DEFAULT '{}',
    results_json TEXT NOT NULL DEFAULT '{}',
    baseline_provider TEXT NOT NULL DEFAULT 'rules',
    evaluated_by TEXT NOT NULL,
    evaluated_at TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_intel_comparisons_use_case ON intel_comparisons(use_case);
CREATE INDEX IF NOT EXISTS idx_intel_comparisons_dataset ON intel_comparisons(dataset_id);
CREATE TABLE IF NOT EXISTS intel_calibrations (
    id TEXT PRIMARY KEY,
    calibration_id TEXT NOT NULL UNIQUE,
    use_case TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    dataset_id TEXT NOT NULL,
    dataset_version INTEGER NOT NULL,
    method TEXT NOT NULL,
    status TEXT NOT NULL,
    temperature REAL,
    ece_before REAL,
    ece_after REAL,
    bins_json TEXT,
    blocked_reason TEXT,
    rows_evaluated INTEGER NOT NULL DEFAULT 0,
    rows_skipped INTEGER NOT NULL DEFAULT 0,
    fitted_by TEXT NOT NULL,
    fitted_at TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_intel_calibrations_use_case ON intel_calibrations(use_case);
CREATE TABLE IF NOT EXISTS intel_gate_verdicts (
    id TEXT PRIMARY KEY,
    verdict_id TEXT NOT NULL UNIQUE,
    use_case TEXT NOT NULL,
    verdict TEXT NOT NULL,
    conditions_json TEXT NOT NULL DEFAULT '[]',
    evidence_json TEXT NOT NULL DEFAULT '{}',
    evaluated_by TEXT NOT NULL,
    evaluated_at TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_intel_gate_verdicts_use_case ON intel_gate_verdicts(use_case);
UPDATE intel_use_cases SET thresholds_json = '{"minHistoryPerClass":30,"minPrecision":0.70,"minRecall":0.60,"minF1":0.65,"maxFalsePositiveRate":0.25,"maxAbstentionRate":0.50}', min_data = 30, updated_at = '2026-12-01T00:00:00Z' WHERE use_case = 'change.risk';
"#;

/// ITSM Step 13 — hardening: identity/account lifecycle columns and
/// the event-registry rows for the new Step 13 security events.
///
/// * `users.must_change_password` — set by `users.create`
///   (`mustChangePassword`, default false) and by
///   `auth.adminResetPassword` (default true). While set, `auth.login`
///   returns a pending session with `passwordChangeRequired: true`
///   instead of a full session; the password is changed via the
///   pending-session path of `auth.changePassword`, which consumes the
///   pending token. This closes the Phase D open item
///   "password-change-required state" (no engine path returned it).
///   There is deliberately no self-service email/SMS recovery flow:
///   Molecule is local-first with no mail channel, so recovery is the
///   admin-assisted reset above — audited, session-revoking, and
///   forcing a change on next login. That is the secure recovery flow
///   for this deployment model, recorded as a design decision in the
///   Step 13 hardening doc, not a missing endpoint.
/// * `security_events.acknowledged_by` / `acknowledged_at` — backing
///   for `aaa.securityEvents.acknowledge` (Phase D open item).
/// * New `event_schemas` rows (fail-closed registry, Step 5): the
///   Step 13 security events must be registered before they can be
///   emitted — `molecule.security.user_deleted` (`users.delete`),
///   `molecule.security.password_reset` (admin password reset),
///   `molecule.security.mfa_reset` (admin MFA reset),
///   `molecule.security.security_event_acknowledged`.
///   Payloads use only fields already allowed for the
///   `molecule.security.*` family (`username`, `action`, `deleted`,
///   `deletedBy`, `recordId`) — no new allow-list entries.
///   Never edit this string: its SHA-256 is recorded in
///   `schema_migrations`, and a mismatch aborts startup.
pub const MIGRATION_V15_SQL: &str = r#"
ALTER TABLE users ADD COLUMN must_change_password INTEGER NOT NULL DEFAULT 0;
ALTER TABLE security_events ADD COLUMN acknowledged_by TEXT;
ALTER TABLE security_events ADD COLUMN acknowledged_at TEXT;
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.user_deleted', 1, 'molecule.security.user_deleted/v1', 'Step 13: users.delete had no event', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.password_reset', 1, 'molecule.security.password_reset/v1', 'Step 13: admin password reset', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.mfa_reset', 1, 'molecule.security.mfa_reset/v1', 'Step 13: admin MFA reset', '2026-12-01T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.security_event_acknowledged', 1, 'molecule.security.security_event_acknowledged/v1', 'Step 13: security-event acknowledge', '2026-12-01T00:00:00Z', NULL);
"#;

/// Step 14 — Workflow foundation (migration v16).
///
/// Tables: `workflow_definitions` (versioned, PK (id, version)),
/// `workflow_instances` (one row per run; UNIQUE (definition_id,
/// trigger_event_id) is the idempotency key — a redelivered trigger
/// can never create a second instance), `workflow_steps` (one row
/// per step execution; `idempotency_key` UNIQUE per attempt),
/// `workflow_timers` (owned timers), `workflow_signals` (delivered
/// signals, consumed flag). Event registry: the 20
/// `molecule.workflow.*` types at v1 (see the Step 14 doc §6).
/// Permission grants: `workflow:read` (Admin/Operator/Read-Only),
/// `workflow:manage` (Admin), `workflow:signal` (Admin/Operator) —
/// the same grants the engine seeds from BUILTIN_ROLES on every
/// startup; these rows cover databases whose role rows already
/// exist. Seed definitions: the 9 versioned workflows from the
/// Step 14 plan §4.8, enabled, created by `migration-v16`. Seeds
/// reference only action types that exist; steps that need
/// not-yet-built capabilities (automation.render, relay execution,
/// discovery, human.task) are present and refuse honestly at run
/// time with UNSUPPORTED_CAPABILITY / RELAY_NOT_IMPLEMENTED — never
/// silently skipped.
///
/// Never edit this string: its SHA-256 is recorded in
/// `schema_migrations`, and a mismatch aborts startup.
pub const MIGRATION_V16_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS workflow_definitions (
    id TEXT NOT NULL,
    version INTEGER NOT NULL,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    trigger_json TEXT NOT NULL DEFAULT '{}',
    steps_json TEXT NOT NULL DEFAULT '{"steps":[]}',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (id, version)
);
CREATE TABLE IF NOT EXISTS workflow_instances (
    id TEXT PRIMARY KEY,
    definition_id TEXT NOT NULL,
    definition_version INTEGER NOT NULL,
    status TEXT NOT NULL,
    trigger_event_id TEXT NOT NULL,
    correlation_id TEXT,
    aggregate_type TEXT,
    aggregate_id TEXT,
    state_json TEXT NOT NULL DEFAULT '{}',
    current_step TEXT,
    started_by TEXT NOT NULL,
    authorized_by TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    completed_at TEXT,
    UNIQUE (definition_id, trigger_event_id)
);
CREATE INDEX IF NOT EXISTS idx_workflow_instances_status ON workflow_instances(status, updated_at);
CREATE TABLE IF NOT EXISTS workflow_steps (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    step_key TEXT NOT NULL,
    status TEXT NOT NULL,
    attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    next_attempt_at TEXT,
    idempotency_key TEXT UNIQUE,
    locked_by TEXT,
    lease_expires_at TEXT,
    input_ref TEXT,
    output_ref TEXT,
    error_code TEXT
);
CREATE INDEX IF NOT EXISTS idx_workflow_steps_instance ON workflow_steps(instance_id, step_key);
CREATE TABLE IF NOT EXISTS workflow_timers (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    fire_at TEXT NOT NULL,
    purpose TEXT NOT NULL,
    fired INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_workflow_timers_due ON workflow_timers(fired, fire_at);
CREATE TABLE IF NOT EXISTS workflow_signals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    instance_id TEXT NOT NULL,
    name TEXT NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}',
    consumed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_workflow_signals_instance ON workflow_signals(instance_id, consumed);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.definition_created', 1, 'molecule.workflow.definition_created/v1', 'Step 14: workflow definition created', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.definition_updated', 1, 'molecule.workflow.definition_updated/v1', 'Step 14: workflow definition updated (new version)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.enabled', 1, 'molecule.workflow.enabled/v1', 'Step 14: workflow definition enabled', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.disabled', 1, 'molecule.workflow.disabled/v1', 'Step 14: workflow definition disabled', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.trigger_matched', 1, 'molecule.workflow.trigger_matched/v1', 'Step 14: trigger matched a definition', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.trigger_skipped_duplicate', 1, 'molecule.workflow.trigger_skipped_duplicate/v1', 'Step 14: redelivered trigger, instance already exists', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.started', 1, 'molecule.workflow.started/v1', 'Step 14: workflow instance started', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.step_started', 1, 'molecule.workflow.step_started/v1', 'Step 14: workflow step started', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.step_completed', 1, 'molecule.workflow.step_completed/v1', 'Step 14: workflow step completed', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.step_failed', 1, 'molecule.workflow.step_failed/v1', 'Step 14: workflow step failed', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.step_retried', 1, 'molecule.workflow.step_retried/v1', 'Step 14: workflow step retried', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.waiting', 1, 'molecule.workflow.waiting/v1', 'Step 14: workflow instance waiting (signal/timer/window)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.signal_received', 1, 'molecule.workflow.signal_received/v1', 'Step 14: workflow signal received', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.timer_fired', 1, 'molecule.workflow.timer_fired/v1', 'Step 14: workflow timer fired', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.compensation_started', 1, 'molecule.workflow.compensation_started/v1', 'Step 14: workflow compensation started', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.compensation_completed', 1, 'molecule.workflow.compensation_completed/v1', 'Step 14: workflow compensation completed', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.completed', 1, 'molecule.workflow.completed/v1', 'Step 14: workflow instance completed', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.failed', 1, 'molecule.workflow.failed/v1', 'Step 14: workflow instance failed', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.cancelled', 1, 'molecule.workflow.cancelled/v1', 'Step 14: workflow instance cancelled', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.resumed_after_restart', 1, 'molecule.workflow.resumed_after_restart/v1', 'Step 14: non-terminal instance resumed after engine restart', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'workflow:read');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'workflow:manage');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'workflow:signal');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Network Engineer-Operator', 'workflow:read');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Network Engineer-Operator', 'workflow:signal');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Read-Only', 'workflow:read');
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-standard-change-execution', 1, 'Standard change execution', 1, '{"eventType":"itsm.change.approved","condition":null}', '{"steps":[{"key":"check-conflicts","type":"itsm.change.checkConflicts","params":{},"maxAttempts":3},{"key":"start-precheck","type":"itsm.change.startPrecheck","params":{"checks":[{"name":"reachability","required":true},{"name":"backup-present","required":true}]},"maxAttempts":3},{"key":"complete-precheck","type":"itsm.change.completePrecheck","params":{"resultsFrom":"input.precheckResults"},"maxAttempts":3},{"key":"submit-relay-job","type":"relay.job.submit","params":{},"maxAttempts":1}],"compensation":[]}', 'migration-v16', '2026-12-02T00:00:00Z');
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-emergency-change', 1, 'Emergency change', 1, '{"eventType":"itsm.change.created","condition":{"field":"payload.changeType","op":"==","value":"emergency"}}', '{"steps":[{"key":"notify-requester","type":"notification.send","params":{"to":["payload.requesterId"]},"maxAttempts":3},{"key":"request-approval","type":"itsm.change.requestApproval","params":{"policyFrom":"input.approvalPolicy"},"maxAttempts":1},{"key":"wait-ecab","type":"wait.signal","params":{"signalName":"ecab-decision"},"maxAttempts":1},{"key":"submit-relay-job","type":"relay.job.submit","params":{},"maxAttempts":1}],"compensation":[]}', 'migration-v16', '2026-12-02T00:00:00Z');
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-approval-escalation', 1, 'Approval escalation', 1, '{"eventType":"itsm.change.approval_requested","condition":null}', '{"steps":[{"key":"wait-one-hour","type":"wait.timer","params":{"durationSeconds":3600},"maxAttempts":1},{"key":"notify-approvers","type":"notification.send","params":{"to":["payload.approvers"]},"maxAttempts":3}],"compensation":[]}', 'migration-v16', '2026-12-02T00:00:00Z');
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-scheduled-config-backup', 1, 'Scheduled config backup', 1, '{"eventType":"itsm.change.scheduled","condition":null}', '{"steps":[{"key":"notify-owner","type":"notification.send","params":{"to":["payload.requesterId"]},"maxAttempts":3}],"compensation":[]}', 'migration-v16', '2026-12-02T00:00:00Z');
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-discovery-run-per-relay-group', 1, 'Discovery run per Relay Group', 1, '{"eventType":"itsm.cmdb.reconciliation_completed","condition":null}', '{"steps":[{"key":"render-scan","type":"automation.render","params":{"templateRef":"discovery/scan"},"maxAttempts":1},{"key":"notify-complete","type":"notification.send","params":{"to":["payload.discoverySource"]},"maxAttempts":3}],"compensation":[]}', 'migration-v16', '2026-12-02T00:00:00Z');
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-relay-enrollment-approval', 1, 'Relay enrollment approval', 1, '{"eventType":"molecule.network.server_group_changed","condition":null}', '{"steps":[{"key":"notify-members","type":"notification.send","params":{"to":["payload.members"]},"maxAttempts":3},{"key":"wait-enrollment-decision","type":"wait.signal","params":{"signalName":"enrollment-approved"},"maxAttempts":1}],"compensation":[]}', 'migration-v16', '2026-12-02T00:00:00Z');
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-failed-verification-recovery', 1, 'Failed-verification recovery', 1, '{"eventType":"itsm.change.verification_failed","condition":null}', '{"steps":[{"key":"notify-executor","type":"notification.send","params":{"to":["payload.executedBy"]},"maxAttempts":3}],"compensation":[{"key":"notify-oncall","type":"notification.send","params":{"to":["payload.executedBy"]},"maxAttempts":3},{"key":"human-decision","type":"human.task","params":{"title":"Decide rollback or re-plan for the failed verification"},"maxAttempts":1}]}', 'migration-v16', '2026-12-02T00:00:00Z');
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-sla-breach-followup', 1, 'SLA breach follow-up', 1, '{"eventType":"itsm.sla.breached","condition":null}', '{"steps":[{"key":"evaluate-sla","type":"sla.evaluate","params":{},"maxAttempts":3},{"key":"notify-group","type":"notification.send","params":{"to":["payload.assignmentGroup","payload.managerId"]},"maxAttempts":3}],"compensation":[]}', 'migration-v16', '2026-12-02T00:00:00Z');
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at) VALUES ('wf-drift-remediation-proposal', 1, 'Drift remediation proposal', 1, '{"eventType":"itsm.cmdb.ci_conflict_detected","condition":null}', '{"steps":[{"key":"notify-owner","type":"notification.send","params":{"to":["payload.ownerId"]},"maxAttempts":3}],"compensation":[]}', 'migration-v16', '2026-12-02T00:00:00Z');
"#;

pub const MIGRATION_V17_SQL: &str = r#"
ALTER TABLE itsm_outbox ADD COLUMN trace_id TEXT;
ALTER TABLE itsm_outbox ADD COLUMN idempotency_key TEXT;
ALTER TABLE itsm_outbox ADD COLUMN data_classification TEXT;
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.login_challenge_started', 1, 'molecule.security.login_challenge_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.mfa_challenge_succeeded', 1, 'molecule.security.mfa_challenge_succeeded/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.mfa_challenge_failed', 1, 'molecule.security.mfa_challenge_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.session_created', 1, 'molecule.security.session_created/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.session_expired', 1, 'molecule.security.session_expired/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.session_reauthenticated', 1, 'molecule.security.session_reauthenticated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.session_suspicious_activity_detected', 1, 'molecule.security.session_suspicious_activity_detected/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.permission_granted', 1, 'molecule.security.permission_granted/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.permission_revoked', 1, 'molecule.security.permission_revoked/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.role_membership_changed', 1, 'molecule.security.role_membership_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.api_credential_created', 1, 'molecule.security.api_credential_created/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.api_credential_rotated', 1, 'molecule.security.api_credential_rotated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.api_credential_revoked', 1, 'molecule.security.api_credential_revoked/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.secret_access_denied', 1, 'molecule.security.secret_access_denied/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.policy_evaluation_denied', 1, 'molecule.security.policy_evaluation_denied/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.user_disabled', 1, 'molecule.security.user_disabled/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.user_enabled', 1, 'molecule.security.user_enabled/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 2', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_intent_created', 1, 'molecule.network.aaa_intent_created/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 3', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_intent_validated', 1, 'molecule.network.aaa_intent_validated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 3', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_intent_rejected', 1, 'molecule.network.aaa_intent_rejected/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 3', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_config_rendered', 1, 'molecule.network.aaa_config_rendered/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 3', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_config_approved', 1, 'molecule.network.aaa_config_approved/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 3', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_config_apply_started', 1, 'molecule.network.aaa_config_apply_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 3', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_config_apply_succeeded', 1, 'molecule.network.aaa_config_apply_succeeded/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 3', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_config_apply_failed', 1, 'molecule.network.aaa_config_apply_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 3', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_config_verified', 1, 'molecule.network.aaa_config_verified/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 3', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.network.aaa_config_drift_detected', 1, 'molecule.network.aaa_config_drift_detected/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 3', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.impact_assessed', 1, 'itsm.incident.impact_assessed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.urgency_changed', 1, 'itsm.incident.urgency_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.category_changed', 1, 'itsm.incident.category_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.assignment_group_changed', 1, 'itsm.incident.assignment_group_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.owner_changed', 1, 'itsm.incident.owner_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.investigation_started', 1, 'itsm.incident.investigation_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.diagnosis_recorded', 1, 'itsm.incident.diagnosis_recorded/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.workaround_applied', 1, 'itsm.incident.workaround_applied/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.customer_impact_started', 1, 'itsm.incident.customer_impact_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.customer_impact_ended', 1, 'itsm.incident.customer_impact_ended/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.communication_issued', 1, 'itsm.incident.communication_issued/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.pending_started', 1, 'itsm.incident.pending_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.pending_ended', 1, 'itsm.incident.pending_ended/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.resolution_verified', 1, 'itsm.incident.resolution_verified/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.postmortem_requested', 1, 'itsm.incident.postmortem_requested/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.incident.postmortem_completed', 1, 'itsm.incident.postmortem_completed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 4', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.type_changed', 1, 'itsm.change.type_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.risk_assessed', 1, 'itsm.change.risk_assessed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.impact_assessed', 1, 'itsm.change.impact_assessed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.conflict_detected', 1, 'itsm.change.conflict_detected/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.window_reserved', 1, 'itsm.change.window_reserved/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.window_changed', 1, 'itsm.change.window_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.window_released', 1, 'itsm.change.window_released/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.freeze_override_requested', 1, 'itsm.change.freeze_override_requested/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.freeze_override_approved', 1, 'itsm.change.freeze_override_approved/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.freeze_override_denied', 1, 'itsm.change.freeze_override_denied/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.execution_step_started', 1, 'itsm.change.execution_step_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.execution_step_completed', 1, 'itsm.change.execution_step_completed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.execution_step_failed', 1, 'itsm.change.execution_step_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.execution_paused', 1, 'itsm.change.execution_paused/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.execution_resumed', 1, 'itsm.change.execution_resumed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.evidence_attached', 1, 'itsm.change.evidence_attached/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.rollback_required', 1, 'itsm.change.rollback_required/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.rollback_not_supported', 1, 'itsm.change.rollback_not_supported/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.rollback_failed', 1, 'itsm.change.rollback_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.revalidation_required', 1, 'itsm.change.revalidation_required/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.revalidated', 1, 'itsm.change.revalidated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.outcome_recorded', 1, 'itsm.change.outcome_recorded/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.change.review_completed', 1, 'itsm.change.review_completed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 5', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.investigation_started', 1, 'itsm.problem.investigation_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 6', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.incident_linked', 1, 'itsm.problem.incident_linked/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 6', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.incident_unlinked', 1, 'itsm.problem.incident_unlinked/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 6', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.root_cause_revised', 1, 'itsm.problem.root_cause_revised/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 6', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.permanent_fix_proposed', 1, 'itsm.problem.permanent_fix_proposed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 6', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.permanent_fix_approved', 1, 'itsm.problem.permanent_fix_approved/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 6', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.permanent_fix_applied', 1, 'itsm.problem.permanent_fix_applied/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 6', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.known_error_updated', 1, 'itsm.problem.known_error_updated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 6', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.problem.review_completed', 1, 'itsm.problem.review_completed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 6', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.submitted', 1, 'itsm.request.submitted/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.returned_for_information', 1, 'itsm.request.returned_for_information/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.withdrawn', 1, 'itsm.request.withdrawn/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.priority_changed', 1, 'itsm.request.priority_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.assignment_changed', 1, 'itsm.request.assignment_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.fulfilment_paused', 1, 'itsm.request.fulfilment_paused/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.fulfilment_resumed', 1, 'itsm.request.fulfilment_resumed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.request.fulfilment_cancelled', 1, 'itsm.request.fulfilment_cancelled/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.task.assigned', 1, 'itsm.task.assigned/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.task.started', 1, 'itsm.task.started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.task.blocked', 1, 'itsm.task.blocked/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.task.unblocked', 1, 'itsm.task.unblocked/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.task.failed', 1, 'itsm.task.failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.task.cancelled', 1, 'itsm.task.cancelled/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.task.reassigned', 1, 'itsm.task.reassigned/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 7', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.identification_started', 1, 'itsm.cmdb.ci.identification_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.identified', 1, 'itsm.cmdb.ci.identified/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.reconciliation_started', 1, 'itsm.cmdb.ci.reconciliation_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.reconciliation_resolved', 1, 'itsm.cmdb.ci.reconciliation_resolved/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.source_added', 1, 'itsm.cmdb.ci.source_added/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.source_removed', 1, 'itsm.cmdb.ci.source_removed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.owner_changed', 1, 'itsm.cmdb.ci.owner_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.location_changed', 1, 'itsm.cmdb.ci.location_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.relationship_discovered', 1, 'itsm.cmdb.ci.relationship_discovered/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.relationship_verified', 1, 'itsm.cmdb.ci.relationship_verified/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.ci.relationship_rejected', 1, 'itsm.cmdb.ci.relationship_rejected/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.class_updated', 1, 'itsm.cmdb.class_updated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.class_deprecated', 1, 'itsm.cmdb.class_deprecated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.catalog.item.published', 1, 'itsm.catalog.item.published/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.catalog.item.retired', 1, 'itsm.catalog.item.retired/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.catalog.item.versioned', 1, 'itsm.catalog.item.versioned/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 8', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.started', 1, 'itsm.sla.started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 9', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.paused', 1, 'itsm.sla.paused/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 9', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.resumed', 1, 'itsm.sla.resumed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 9', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.target_recalculated', 1, 'itsm.sla.target_recalculated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 9', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.exemption_applied', 1, 'itsm.sla.exemption_applied/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 9', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.exemption_revoked', 1, 'itsm.sla.exemption_revoked/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 9', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.calendar_changed', 1, 'itsm.sla.calendar_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 9', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sla.policy_version_activated', 1, 'itsm.sla.policy_version_activated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 9', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.assigned', 1, 'itsm.approval.assigned/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 10', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.delegated', 1, 'itsm.approval.delegated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 10', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.reassigned', 1, 'itsm.approval.reassigned/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 10', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.vote_recorded', 1, 'itsm.approval.vote_recorded/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 10', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.quorum_reached', 1, 'itsm.approval.quorum_reached/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 10', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.quorum_failed', 1, 'itsm.approval.quorum_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 10', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.expiry_warning', 1, 'itsm.approval.expiry_warning/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 10', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.revalidation_required', 1, 'itsm.approval.revalidation_required/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 10', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.revalidated', 1, 'itsm.approval.revalidated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 10', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.approval.sod_violation_blocked', 1, 'itsm.approval.sod_violation_blocked/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 10', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.instance_created', 1, 'itsm.integration.instance_created/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.instance_updated', 1, 'itsm.integration.instance_updated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.instance_disabled', 1, 'itsm.integration.instance_disabled/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.instance_deleted', 1, 'itsm.integration.instance_deleted/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.authentication_succeeded', 1, 'itsm.integration.authentication_succeeded/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.authentication_failed', 1, 'itsm.integration.authentication_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.rate_limited', 1, 'itsm.integration.rate_limited/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.circuit_opened', 1, 'itsm.integration.circuit_opened/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.circuit_closed', 1, 'itsm.integration.circuit_closed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.webhook_subscription_created', 1, 'itsm.integration.webhook_subscription_created/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.integration.webhook_subscription_failed', 1, 'itsm.integration.webhook_subscription_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.batch_started', 1, 'itsm.sync.batch_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.batch_completed', 1, 'itsm.sync.batch_completed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.batch_failed', 1, 'itsm.sync.batch_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.record_skipped', 1, 'itsm.sync.record_skipped/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.record_rejected', 1, 'itsm.sync.record_rejected/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.field_conflict_detected', 1, 'itsm.sync.field_conflict_detected/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.field_conflict_resolved', 1, 'itsm.sync.field_conflict_resolved/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.retry_scheduled', 1, 'itsm.sync.retry_scheduled/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.retry_exhausted', 1, 'itsm.sync.retry_exhausted/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.sync.checkpoint_saved', 1, 'itsm.sync.checkpoint_saved/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 11', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.definition_published', 1, 'molecule.workflow.definition_published/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.definition_archived', 1, 'molecule.workflow.definition_archived/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.definition_validation_failed', 1, 'molecule.workflow.definition_validation_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.version_activated', 1, 'molecule.workflow.version_activated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.instance_paused', 1, 'molecule.workflow.instance_paused/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.instance_resumed', 1, 'molecule.workflow.instance_resumed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.instance_timed_out', 1, 'molecule.workflow.instance_timed_out/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.step_timed_out', 1, 'molecule.workflow.step_timed_out/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.step_skipped', 1, 'molecule.workflow.step_skipped/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.step_compensated', 1, 'molecule.workflow.step_compensated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.manual_intervention_required', 1, 'molecule.workflow.manual_intervention_required/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.manual_intervention_completed', 1, 'molecule.workflow.manual_intervention_completed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.concurrency_limit_reached', 1, 'molecule.workflow.concurrency_limit_reached/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.dead_lettered', 1, 'molecule.workflow.dead_lettered/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 12', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.knowledge.submitted_for_review', 1, 'itsm.knowledge.submitted_for_review/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.knowledge.review_approved', 1, 'itsm.knowledge.review_approved/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.knowledge.review_rejected', 1, 'itsm.knowledge.review_rejected/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.knowledge.expired', 1, 'itsm.knowledge.expired/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.knowledge.archived', 1, 'itsm.knowledge.archived/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.knowledge.feedback_recorded', 1, 'itsm.knowledge.feedback_recorded/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.customfield.definition_published', 1, 'itsm.customfield.definition_published/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.customfield.validation_changed', 1, 'itsm.customfield.validation_changed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.notification.requested', 1, 'itsm.notification.requested/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.notification.delivery.started', 1, 'itsm.notification.delivery.started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.notification.delivery.completed', 1, 'itsm.notification.delivery.completed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.notification.delivery.failed', 1, 'itsm.notification.delivery.failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.notification.delivery.retry_scheduled', 1, 'itsm.notification.delivery.retry_scheduled/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.notification.delivery.cancelled', 1, 'itsm.notification.delivery.cancelled/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.webhook.validated', 1, 'itsm.webhook.validated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.webhook.deduplicated', 1, 'itsm.webhook.deduplicated/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.webhook.processing_started', 1, 'itsm.webhook.processing_started/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.webhook.processing_completed', 1, 'itsm.webhook.processing_completed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.webhook.processing_failed', 1, 'itsm.webhook.processing_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.webhook.delivery_attempted', 1, 'itsm.webhook.delivery_attempted/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.webhook.delivery_succeeded', 1, 'itsm.webhook.delivery_succeeded/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.webhook.delivery_failed', 1, 'itsm.webhook.delivery_failed/v1', 'Kafka expansion 2026-12-02: proposal §4 Table 13', '2026-12-02T00:00:00Z', NULL);
"#;

/// Step 16 — Local Relay (LAB-ONLY). Tables per the Device Model doc §9
/// (migration v18 — v17 was taken by the Kafka catalogue expansion, so
/// this content renumbered from the doc's original v17; see the doc §9)
/// and the Evidence Design doc §3 (`device_evidence`). NO
/// `render_templates` / `rendered_plans` (Step 17) and NO new columns
/// on `itsm_cmdb_cis` (Device Model §9). `relay_groups` carries
/// `rollout_stage` (canary/site/region, A-8 data model) and `lab_only`
/// (Step 16 scope: a job's target CI must belong to a group with
/// `lab_only = 1`; production devices are out of scope, never a target).
/// Job events flow through the existing outbox — there is no separate
/// `relay_job_events` table (Device Model §9).
///
/// Permission grants mirror the Step 14 workflow seeding in v16:
/// `relay:read` Admin / Network Engineer-Operator / Read-Only;
/// `relay:manage`, `relay:submit`, `relay:hostkey_trust`,
/// `relay:evidence_read` Admin only; Approver none. (`relay:evidence_read`
/// is Admin-only even though Evidence Design §7 says evidence reads
/// inherit the record's permission — the Relay-page read path additionally
/// requires it; see `relay.rs`.)
///
/// `device_platform_capabilities` seeds IOS-XE ONLY, with a vendor-doc
/// source and `verified_at` NULL until verified against a lab device —
/// never seed an unverified capability as fact. Other platforms get a
/// row ONLY when verified from vendor docs; no row means not-supported.
/// IOS-XE values (declared from vendor documentation, unverified):
/// NETCONF is supported (Cisco IOS XE Programmability Configuration
/// Guide — NETCONF/YANG, port 830); the candidate datastore exists only
/// when the `netconf-yang feature candidate-datastore` feature is enabled
/// (off by default), so `candidate_config` is `not-supported` and
/// `commit_confirm` (confirmed-commit) is `supported` only via that
/// feature; `config_replace` is `supported` (`configure replace` —
/// Cisco IOS Configuration Replace and Configuration Rollback); rollback
/// is `via-backup-only` (no native rollback without archive configured);
/// there is no native CLI dry-run, so `dry_run` is `not-supported`.
/// Never edit this string: its SHA-256 is recorded in
/// `schema_migrations`, and a mismatch aborts startup.
pub const MIGRATION_V18_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS device_endpoints (
    id TEXT PRIMARY KEY,
    ci_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    address TEXT NOT NULL,
    port INTEGER NOT NULL,
    transport TEXT NOT NULL,
    is_primary INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'active',
    last_reachable_at TEXT,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_device_endpoints_ci ON device_endpoints(ci_id, kind);
CREATE TABLE IF NOT EXISTS device_platform_facts (
    ci_id TEXT PRIMARY KEY,
    platform TEXT NOT NULL DEFAULT 'unknown',
    platform_version TEXT,
    model TEXT,
    serial_from_device TEXT,
    source TEXT NOT NULL DEFAULT 'manual',
    collected_at TEXT,
    confidence TEXT NOT NULL DEFAULT 'unverified',
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS device_credentials (
    id TEXT PRIMARY KEY,
    ci_id TEXT NOT NULL,
    endpoint_id TEXT,
    secret_ref TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'password',
    privilege TEXT NOT NULL DEFAULT 'read-only',
    username TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL DEFAULT 'active',
    expires_at TEXT,
    last_used_at TEXT,
    auth_failures INTEGER NOT NULL DEFAULT 0,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_device_credentials_ci ON device_credentials(ci_id, state);
CREATE TABLE IF NOT EXISTS device_platform_capabilities (
    platform TEXT PRIMARY KEY,
    dry_run TEXT NOT NULL DEFAULT 'not-supported',
    commit_confirm TEXT NOT NULL DEFAULT 'not-supported',
    config_replace TEXT NOT NULL DEFAULT 'not-supported',
    rollback TEXT NOT NULL DEFAULT 'via-backup-only',
    candidate_config TEXT NOT NULL DEFAULT 'not-supported',
    netconf TEXT NOT NULL DEFAULT 'not-supported',
    notes TEXT NOT NULL DEFAULT '',
    source TEXT NOT NULL DEFAULT '',
    verified_at TEXT,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS relay_groups (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    site TEXT,
    description TEXT NOT NULL DEFAULT '',
    rollout_stage TEXT NOT NULL DEFAULT 'canary',
    lab_only INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'active',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS relay_group_members (
    group_id TEXT NOT NULL,
    ci_id TEXT NOT NULL,
    assigned_by TEXT NOT NULL,
    assigned_at TEXT NOT NULL,
    PRIMARY KEY (group_id, ci_id),
    UNIQUE (ci_id)
);
CREATE INDEX IF NOT EXISTS idx_relay_group_members_ci ON relay_group_members(ci_id);
CREATE TABLE IF NOT EXISTS relays (
    id TEXT PRIMARY KEY,
    group_id TEXT NOT NULL,
    display_name TEXT NOT NULL,
    identity_ref TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL DEFAULT 'enrolled',
    last_heartbeat_at TEXT,
    version TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_relays_group ON relays(group_id, state);
CREATE TABLE IF NOT EXISTS relay_jobs (
    id TEXT PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    capability TEXT NOT NULL,
    ci_id TEXT NOT NULL,
    target_ci_ids_json TEXT NOT NULL DEFAULT '[]',
    group_id TEXT NOT NULL,
    relay_id TEXT,
    change_id TEXT,
    workflow_instance_id TEXT,
    step_ref TEXT,
    status TEXT NOT NULL DEFAULT 'created',
    phase TEXT,
    nonce TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    failure_kind TEXT,
    failure_code TEXT,
    result_json TEXT NOT NULL DEFAULT '{}',
    evidence_ids_json TEXT NOT NULL DEFAULT '[]',
    authorized_by TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_relay_jobs_group_status ON relay_jobs(group_id, status);
CREATE INDEX IF NOT EXISTS idx_relay_jobs_ci ON relay_jobs(ci_id, created_at);
CREATE TABLE IF NOT EXISTS relay_host_keys (
    id TEXT PRIMARY KEY,
    endpoint_id TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    algorithm TEXT NOT NULL DEFAULT 'ssh-ed25519',
    state TEXT NOT NULL DEFAULT 'trusted',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    revoked_at TEXT,
    revoked_by TEXT
);
CREATE INDEX IF NOT EXISTS idx_relay_host_keys_endpoint ON relay_host_keys(endpoint_id, state);
CREATE TABLE IF NOT EXISTS device_evidence (
    id TEXT PRIMARY KEY,
    sha256 TEXT NOT NULL,
    kind TEXT NOT NULL,
    record_type TEXT NOT NULL,
    record_id TEXT NOT NULL,
    job_id TEXT,
    storage_ref TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    retention_class TEXT NOT NULL DEFAULT 'standard',
    sensitivity TEXT NOT NULL DEFAULT 'internal',
    redacted INTEGER NOT NULL DEFAULT 0,
    redaction_log TEXT NOT NULL DEFAULT '[]',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    deleted_at TEXT,
    deleted_by TEXT,
    UNIQUE (sha256, kind, record_id)
);
CREATE INDEX IF NOT EXISTS idx_device_evidence_record ON device_evidence(record_type, record_id);
CREATE INDEX IF NOT EXISTS idx_device_evidence_hash ON device_evidence(sha256);
CREATE INDEX IF NOT EXISTS idx_device_evidence_job ON device_evidence(job_id);
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'relay:read');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'relay:manage');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'relay:submit');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'relay:hostkey_trust');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'relay:evidence_read');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Network Engineer-Operator', 'relay:read');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Read-Only', 'relay:read');
INSERT OR IGNORE INTO device_platform_capabilities(platform, dry_run, commit_confirm, config_replace, rollback, candidate_config, netconf, notes, source, verified_at, updated_by, updated_at) VALUES ('ios-xe', 'not-supported', 'supported', 'supported', 'via-backup-only', 'not-supported', 'supported', 'dry_run: no native CLI dry-run on IOS-XE (show archive config differences is a diff, not a dry-run). commit_confirm: NETCONF confirmed-commit, only when the candidate-datastore feature is enabled (netconf-yang feature candidate-datastore). config_replace: configure replace (Configuration Replace and Configuration Rollback). rollback: via-backup-only — no native rollback without archive configured; Step 16 rollback is restoring the stored backup. candidate_config: not-supported by default — IOS-XE has no candidate datastore unless the candidate-datastore feature is enabled. netconf: supported (port 830). Row declared from vendor documentation; verified_at is NULL until verified against a lab device.', 'Cisco IOS XE Programmability Configuration Guide - NETCONF/YANG (candidate-datastore feature); Cisco IOS Configuration Fundamentals - Configuration Replace and Configuration Rollback', NULL, 'migration-v18', '2026-12-02T00:00:00Z');
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.created', 1, 'molecule.relay.job.created/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.validated', 1, 'molecule.relay.job.validated/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.dispatched', 1, 'molecule.relay.job.dispatched/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.acknowledged', 1, 'molecule.relay.job.acknowledged/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.rejected', 1, 'molecule.relay.job.rejected/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.started', 1, 'molecule.relay.job.started/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.completed', 1, 'molecule.relay.job.completed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.failed', 1, 'molecule.relay.job.failed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.expired', 1, 'molecule.relay.job.expired/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.timed_out', 1, 'molecule.relay.job.timed_out/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.cancelled', 1, 'molecule.relay.job.cancelled/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.cancel_requested', 1, 'molecule.relay.job.cancel_requested/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.approved', 1, 'molecule.relay.job.approved/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.evaluated', 1, 'molecule.relay.job.evaluated/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.closed', 1, 'molecule.relay.job.closed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.offline_buffered', 1, 'molecule.relay.job.offline_buffered/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.reconciled', 1, 'molecule.relay.job.reconciled/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.credential_lease_issued', 1, 'molecule.relay.job.credential_lease_issued/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.job.credential_lease_revoked', 1, 'molecule.relay.job.credential_lease_revoked/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.evidence_stored', 1, 'molecule.relay.evidence_stored/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.enrollment_requested', 1, 'molecule.relay.node.enrollment_requested/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.enrolled', 1, 'molecule.relay.node.enrolled/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.enrollment_rejected', 1, 'molecule.relay.node.enrollment_rejected/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.identity_rotated', 1, 'molecule.relay.node.identity_rotated/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.revoked', 1, 'molecule.relay.node.revoked/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.connected', 1, 'molecule.relay.node.connected/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.disconnected', 1, 'molecule.relay.node.disconnected/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.heartbeat_missed', 1, 'molecule.relay.node.heartbeat_missed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.health_changed', 1, 'molecule.relay.node.health_changed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.version_changed', 1, 'molecule.relay.node.version_changed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.capabilities_reported', 1, 'molecule.relay.node.capabilities_reported/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.node.capability_changed', 1, 'molecule.relay.node.capability_changed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.group_created', 1, 'molecule.relay.group_created/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.group_updated', 1, 'molecule.relay.group_updated/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.group_member_added', 1, 'molecule.relay.group_member_added/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.group_member_removed', 1, 'molecule.relay.group_member_removed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.worker_started', 1, 'molecule.relay.worker_started/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.worker_stopped', 1, 'molecule.relay.worker_stopped/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.worker_crashed', 1, 'molecule.relay.worker_crashed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.worker_restarted', 1, 'molecule.relay.worker_restarted/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.worker_unresponsive', 1, 'molecule.relay.worker_unresponsive/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.runtime_unavailable', 1, 'molecule.relay.runtime_unavailable/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.runtime_recovered', 1, 'molecule.relay.runtime_recovered/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.capability_changed', 1, 'molecule.relay.capability_changed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.suspended', 1, 'molecule.relay.suspended/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.resumed', 1, 'molecule.relay.resumed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.endpoint_changed', 1, 'molecule.relay.endpoint_changed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.credential_ref_changed', 1, 'molecule.relay.credential_ref_changed/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.host_key_trusted', 1, 'molecule.relay.host_key_trusted/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.host_key_rotated', 1, 'molecule.relay.host_key_rotated/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.host_key_mismatch', 1, 'molecule.relay.host_key_mismatch/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.endpoint_created', 1, 'itsm.cmdb.endpoint_created/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.endpoint_updated', 1, 'itsm.cmdb.endpoint_updated/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.endpoint_retired', 1, 'itsm.cmdb.endpoint_retired/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.device_platform_facts_updated', 1, 'itsm.cmdb.device_platform_facts_updated/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.device_credential_created', 1, 'itsm.cmdb.device_credential_created/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.device_credential_revoked', 1, 'itsm.cmdb.device_credential_revoked/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('itsm.cmdb.device_credential_suspended', 1, 'itsm.cmdb.device_credential_suspended/v1', 'Step 16: Relay (local/lab-only)', '2026-12-02T00:00:00Z', NULL);
"#;

pub const MIGRATION_V19_SQL: &str = r#"
-- ITSM Step 17: pre/post checks + TextFSM templates (Checks Design §11).
-- 7 tables from §11 plus check_command_allowlist (§7.9: the allow-list
-- is data maintained in the engine; a template for a command not on
-- the list is refused at publish). check_snapshots.raw_text is NULL
-- for sensitive commands (§7.4); check_results.status is limited to
-- the four statuses; one winner per (platform, command, scope,
-- scope_id) among published template versions is enforced by the
-- partial unique index below (the identity lives denormalised on the
-- version rows so the index can enforce it); one winner per
-- (pack, version) is UNIQUE(pack_id, version).
CREATE TABLE IF NOT EXISTS check_packs (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    change_type TEXT NOT NULL,
    platform TEXT NOT NULL,
    current_version INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (name, platform)
);
CREATE TABLE IF NOT EXISTS check_pack_versions (
    id TEXT PRIMARY KEY,
    pack_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    parameters_json TEXT NOT NULL DEFAULT '[]',
    pre_json TEXT NOT NULL DEFAULT '[]',
    post_json TEXT NOT NULL DEFAULT '[]',
    source_yaml TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft',
    UNIQUE (pack_id, version)
);
CREATE TABLE IF NOT EXISTS check_runs (
    id TEXT PRIMARY KEY,
    change_id TEXT,
    pack_id TEXT NOT NULL,
    pack_version INTEGER NOT NULL,
    phase TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'running',
    verdict TEXT,
    started_at TEXT NOT NULL,
    finished_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_check_runs_change ON check_runs(change_id, started_at);
CREATE INDEX IF NOT EXISTS idx_check_runs_pack ON check_runs(pack_id, pack_version, started_at);
CREATE TABLE IF NOT EXISTS check_results (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    check_name TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pass', 'fail', 'skip', 'unevaluated')),
    reason TEXT,
    expected_json TEXT NOT NULL DEFAULT 'null',
    observed_json TEXT NOT NULL DEFAULT 'null',
    evidence_ids_json TEXT NOT NULL DEFAULT '[]',
    duration_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_check_results_run ON check_results(run_id, check_name);
CREATE TABLE IF NOT EXISTS check_snapshots (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    device TEXT NOT NULL,
    command TEXT NOT NULL,
    template_id TEXT,
    template_version INTEGER,
    template_sha256 TEXT,
    raw_sha256 TEXT NOT NULL,
    raw_text TEXT,
    rows_json TEXT NOT NULL DEFAULT '[]',
    captured_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_check_snapshots_run ON check_snapshots(run_id, command);
CREATE TABLE IF NOT EXISTS textfsm_templates (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    platform TEXT NOT NULL,
    command TEXT NOT NULL,
    scope TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    current_version INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (platform, name, scope, scope_id)
);
CREATE TABLE IF NOT EXISTS textfsm_template_versions (
    id TEXT PRIMARY KEY,
    template_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    platform TEXT NOT NULL,
    command TEXT NOT NULL,
    scope TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    body TEXT NOT NULL,
    body_sha256 TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT '',
    base_builtin_version INTEGER,
    stale_flag INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'draft',
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (template_id, version)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_textfsm_one_published_winner ON textfsm_template_versions(platform, command, scope, scope_id) WHERE status = 'published';
CREATE INDEX IF NOT EXISTS idx_textfsm_templates_platform_command ON textfsm_templates(platform, command, scope);
CREATE TABLE IF NOT EXISTS check_command_allowlist (
    platform TEXT NOT NULL,
    command TEXT NOT NULL,
    PRIMARY KEY (platform, command)
);
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('ios-xe', 'show version');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('ios-xe', 'show inventory');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('ios-xe', 'show ip interface brief');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('ios-xe', 'show running-config');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('ios-xe', 'show startup-config');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('eos', 'show version');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('eos', 'show inventory');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('eos', 'show ip interface brief');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('eos', 'show running-config');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('eos', 'show startup-config');
-- Change-gate linkage (§2.2, §4): a change pins its pack id +
-- version, the parameter values, the baseline snapshot id, and the
-- latest pre-check verdict + run id the approver sees.
ALTER TABLE itsm_changes ADD COLUMN check_pack_id TEXT;
ALTER TABLE itsm_changes ADD COLUMN check_pack_version INTEGER;
ALTER TABLE itsm_changes ADD COLUMN check_parameters_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE itsm_changes ADD COLUMN check_baseline_snapshot_id TEXT;
ALTER TABLE itsm_changes ADD COLUMN check_pre_verdict TEXT;
ALTER TABLE itsm_changes ADD COLUMN check_pre_run_id TEXT;
-- Permissions (§10): Admin all three; Operator read+manage;
-- Read-Only read; Approver none. OPEN-C-4 is open: the table above
-- assumes the Operator grant; if it goes Admin-only, checks:manage
-- becomes Admin-only.
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'checks:read');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'checks:manage');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'checks:publish');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Network Engineer-Operator', 'checks:read');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Network Engineer-Operator', 'checks:manage');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Read-Only', 'checks:read');
-- EOS capability row (Step 17 §6): values grounded in Arista EOS
-- documentation (see source); verified_at NULL until lab-verified,
-- same pattern as the IOS-XE row. Commands: show version /
-- show inventory / show running-config / show startup-config /
-- show ip interface brief.
INSERT OR IGNORE INTO device_platform_capabilities(platform, dry_run, commit_confirm, config_replace, rollback, candidate_config, netconf, notes, source, verified_at, updated_by, updated_at) VALUES ('eos', 'not-supported', 'supported', 'supported', 'supported', 'supported', 'supported', 'dry_run: no native CLI dry-run on EOS (show session-config diffs is a diff, not a dry-run). commit_confirm: supported via configure-session commit timer (commit timer hh:mm:ss auto-rolls-back unconfirmed session changes). config_replace: configure replace (flash: file or checkpoint:). rollback: supported via native checkpoints (copy running-config checkpoint:X; configure replace checkpoint:X); Step 16 rollback is restoring the stored backup. candidate_config: supported - configure session is the candidate model (commit/abort). netconf: supported (OpenConfig NETCONF server, management api netconf transport ssh; configuration-model subset only). Row declared from vendor documentation; verified_at is NULL until verified against a lab device.', 'Arista EOS 4.37.0F Session Management Commands (commit timer, configure session, configure replace); Arista EOS Configuration Sessions Overview; Arista EOS OpenConfig (NETCONF transport, management api netconf); Arista Security Advisory 0168', NULL, 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.checks.pack_created', 1, 'molecule.checks.pack_created/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.checks.pack_published', 1, 'molecule.checks.pack_published/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.checks.pack_retired', 1, 'molecule.checks.pack_retired/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.checks.run_started', 1, 'molecule.checks.run_started/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.checks.run_completed', 1, 'molecule.checks.run_completed/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.checks.run_blocked', 1, 'molecule.checks.run_blocked/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.checks.verification_failed', 1, 'molecule.checks.verification_failed/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.checks.check_unevaluated', 1, 'molecule.checks.check_unevaluated/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.checks.rollback_offered', 1, 'molecule.checks.rollback_offered/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.checks.rollback_executed', 1, 'molecule.checks.rollback_executed/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.textfsm.template_created', 1, 'molecule.textfsm.template_created/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.textfsm.template_published', 1, 'molecule.textfsm.template_published/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.textfsm.template_overridden', 1, 'molecule.textfsm.template_overridden/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.textfsm.template_stale_flagged', 1, 'molecule.textfsm.template_stale_flagged/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.textfsm.parse_failed', 1, 'molecule.textfsm.parse_failed/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.textfsm.hash_mismatch', 1, 'molecule.textfsm.hash_mismatch/v1', 'Step 17: Checks (pre/post) + TextFSM', '2026-12-03T00:00:00Z', NULL);
-- Search allow-list (§11): check packs (name/description only),
-- check runs (check name, verdict, record reference only),
-- template names — never check payloads, never parsed
-- secret-adjacent rows, never template bodies.
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('check_pack', 1, '["name", "description"]', '["platform", "status", "created_at"]', '["parameters_json", "pre_json", "post_json", "source_yaml"]', '2026-12-03T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('check_run', 1, '["check_name", "verdict"]', '["verdict", "phase", "created_at"]', '["expected_json", "observed_json", "evidence_ids_json"]', '2026-12-03T00:00:00Z', 'system');
INSERT OR IGNORE INTO search_mappings(record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json, updated_at, updated_by) VALUES ('textfsm_template', 1, '["name"]', '["platform", "command", "scope", "created_at"]', '["body"]', '2026-12-03T00:00:00Z', 'system');
-- Built-in TextFSM template seeds (curated ntc-templates 9.4.1
-- subset + the Molecule-written passwords template) and the
-- Appendix A password-encryption pack, version 1, published.
-- The pack's no-weak check bans type 5 as the design doc writes it;
-- OPEN-C-7 (type 5 banned or allowed) is undecided, so the ban is
-- provisional pending OPEN-C-7.
-- Step 17 implementation amendment (2026-12-03): the pack's
-- BLOCK/HALT line matchers over show running-config are seeded as
-- row assertions over the passwords template instead (§3.1/§7.4
-- tension — the worker never sends that command's raw text, so a
-- line matcher over it can never be judged); the warn
-- encryption-service-on line matcher stays as written and comes
-- back unevaluated (no_raw_text) by design. The passwords template
-- also captures bare `password <type> <value>` lines indented
-- under `line vty` sections (USERNAME empty on those rows).
INSERT OR IGNORE INTO textfsm_templates(id, name, platform, command, scope, scope_id, current_version, created_by, created_at) VALUES ('tmpl_builtin_ios-xe_show_version', 'show_version', 'ios-xe', 'show version', 'builtin', 'builtin', 1, 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES ('tmpl_builtin_ios-xe_show_version_v1', 'tmpl_builtin_ios-xe_show_version', 1, 'ios-xe', 'show version', 'builtin', 'builtin', 'Value SOFTWARE_IMAGE (\S+)
Value VERSION (.+?)
Value RELEASE (\S+)
Value ROMMON (\S+)
Value HOSTNAME (\S+)
Value UPTIME (.+)
Value UPTIME_YEARS (\d+)
Value UPTIME_WEEKS (\d+)
Value UPTIME_DAYS (\d+)
Value UPTIME_HOURS (\d+)
Value UPTIME_MINUTES (\d+)
Value RELOAD_REASON (.+?)
Value RUNNING_IMAGE (\S+)
Value List HARDWARE (\S+|\S+\d\S+)
Value List SERIAL (\w+)
Value CONFIG_REGISTER (\S+)
Value List MAC_ADDRESS ([0-9a-fA-F]{2}(:[0-9a-fA-F]{2}){5})
Value RESTARTED (.+)

Start
  ^.*Software,*\s+\(${SOFTWARE_IMAGE}\),\sVersion\s${VERSION},*\s+RELEASE.*\(${RELEASE}\)
  # CUST-SPECIAL:
  ^.*Software,*\s+\(${SOFTWARE_IMAGE}\),\sVersion\s${VERSION},*\s+\S+.*:${RELEASE}
  ^.*Software,*\s+\(${SOFTWARE_IMAGE}\),\sVersion\s${VERSION},
  ^ROM:\s+${ROMMON}
  ^\s*${HOSTNAME}\s+uptime\s+is\s+${UPTIME} -> Continue
  ^.*\s+uptime\s+is.*\s+${UPTIME_YEARS}\syear -> Continue
  ^.*\s+uptime\s+is.*\s+${UPTIME_WEEKS}\sweek -> Continue
  ^.*\s+uptime\s+is.*\s+${UPTIME_DAYS}\sday -> Continue
  ^.*\s+uptime\s+is.*\s+${UPTIME_HOURS}\shour -> Continue
  ^.*\s+uptime\s+is.*\s+${UPTIME_MINUTES}\sminute
  ^[sS]ystem\s+image\s+file\s+is\s+"(.*?):${RUNNING_IMAGE}"
  ^(?:[lL]ast\s+reload\s+reason:|System\s+returned\s+to\s+ROM\s+by)\s+${RELOAD_REASON}\s*$$
  ^[Pp]rocessor\s+board\s+ID\s+${SERIAL}
  ^[Cc]isco\s+${HARDWARE}\s+\(.+\).+
  ^[Cc]onfiguration\s+register\s+is\s+${CONFIG_REGISTER}
  ^Base\s+[Ee]thernet\s+MAC\s+[Aa]ddress\s+:\s+${MAC_ADDRESS}
  ^System\s+restarted\s+at\s+${RESTARTED}$$
  ^Switch\s+Port -> Stack
  # Capture time-stamp if vty line has command time-stamping turned on
  ^Switch\s\d+ -> Stack
  ^Load\s+for\s+
  ^Time\s+source\s+is


Stack
  ^[Ss]ystem\s+[Ss]erial\s+[Nn]umber\s+:\s+${SERIAL}
  ^[Mm]odel\s+[Nn]umber\s+:\s+${HARDWARE}\s*
  ^[Cc]onfiguration\s+register\s+is\s+${CONFIG_REGISTER}
  ^Base [Ee]thernet MAC [Aa]ddress\s+:\s+${MAC_ADDRESS}
', '00ec4a1fabf7f83781c85c205ae8656b5fbee4abff5a30c1d19783d7e218303e', 'ntc-templates 9.4.1 cisco_ios template, used for ios-xe per design §7.3 fallback (no cisco_xe templates ship in 9.4.1), Apache-2.0', NULL, 0, 'published', 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_templates(id, name, platform, command, scope, scope_id, current_version, created_by, created_at) VALUES ('tmpl_builtin_ios-xe_show_inventory', 'show_inventory', 'ios-xe', 'show inventory', 'builtin', 'builtin', 1, 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES ('tmpl_builtin_ios-xe_show_inventory_v1', 'tmpl_builtin_ios-xe_show_inventory', 1, 'ios-xe', 'show inventory', 'builtin', 'builtin', 'Value NAME (.*)
Value DESCR (.*)
Value PID ((?:[^,]*[^,\s])?)
Value VID (\S*)
Value SN (\S+)

Start
  ^NAME:\s+"${NAME}",\s+DESCR:\s+"${DESCR}"
  ^PID:\s+${PID}.*,.*VID:\s+${VID}\s*,.*SN:\s+${SN} -> Record
  ^PID:\s+,.*VID:\s+${VID}\s*,.*SN: -> Record
  ^PID:\s+${PID}.*,.*VID:\s+${VID}\s*,.*SN: -> Record
  ^PID:\s+,.*VID:\s+${VID}\s*,.*SN:\s+${SN} -> Record
  ^PID:\s+${PID}.*,.*VID:\s+${VID}.*
  ^PID:\s+,.*VID:\s+${VID}.*
  ^.*SN:\s+${SN} -> Record
  ^.*SN: -> Record
  # Capture time-stamp if vty line has command time-stamping turned on
  ^Load\s+for\s+
  ^Time\s+source\s+is
  ^. -> Error
', 'd70fbf328a9e4746018c0837989f2a27a525c00a7e28c52d8f3f8f3149c1e5b8', 'ntc-templates 9.4.1 cisco_ios template, used for ios-xe per design §7.3 fallback (no cisco_xe templates ship in 9.4.1), Apache-2.0', NULL, 0, 'published', 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_templates(id, name, platform, command, scope, scope_id, current_version, created_by, created_at) VALUES ('tmpl_builtin_ios-xe_show_ip_interface_brief', 'show_ip_interface_brief', 'ios-xe', 'show ip interface brief', 'builtin', 'builtin', 1, 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES ('tmpl_builtin_ios-xe_show_ip_interface_brief_v1', 'tmpl_builtin_ios-xe_show_ip_interface_brief', 1, 'ios-xe', 'show ip interface brief', 'builtin', 'builtin', 'Value INTERFACE (\S+)
Value IP_ADDRESS (\S+)
Value STATUS (up|down|administratively down|deleted)
Value PROTO (up|down)

Start
  ^${INTERFACE}\s+${IP_ADDRESS}\s+\w+\s+\w+\s+${STATUS}\s+${PROTO} -> Record
  # Capture time-stamp if vty line has command time-stamping turned on
  ^Load\s+for\s+
  ^Time\s+source\s+is
', '3b3d244b3cecfb9a7e8679bb83245abfbf805a2c690ddd13dfe8675da74573a7', 'ntc-templates 9.4.1 cisco_ios template, used for ios-xe per design §7.3 fallback (no cisco_xe templates ship in 9.4.1), Apache-2.0', NULL, 0, 'published', 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_templates(id, name, platform, command, scope, scope_id, current_version, created_by, created_at) VALUES ('tmpl_builtin_eos_show_version', 'show_version', 'eos', 'show version', 'builtin', 'builtin', 1, 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES ('tmpl_builtin_eos_show_version_v1', 'tmpl_builtin_eos_show_version', 1, 'eos', 'show version', 'builtin', 'builtin', 'Value MODEL (\S+)
Value HW_VERSION (\S+)
Value SERIAL_NUMBER (\S+)
Value SYS_MAC (\S+)
Value IMAGE (\S+)
Value TOTAL_MEMORY (\d+)
Value FREE_MEMORY (\d+)
Value UPTIME (.+)

Start
  ^Arista\s+${MODEL}
  ^Hardware\s+version:(\s+${HW_VERSION})?
  ^Hardware\s+MAC\s+address:\s+\S+
  ^Serial\s+number:(\s+${SERIAL_NUMBER})?
  ^System\s+MAC\s+address:\s+${SYS_MAC}
  ^Software\s+image\s+version:\s+${IMAGE}
  ^Architecture:\s+\S+
  ^Internal\s+build\s+(version|ID):\s+\S+
  ^Image\s+(format\s+version|optimization):\s+\S+
  ^Kernel\s+version:\s+\S+
  ^Uptime:\s+${UPTIME}
  ^Total\s+memory:\s+${TOTAL_MEMORY}
  ^Free\s+memory:\s+${FREE_MEMORY} -> Record
  ^cEOS\s+tools\s+version:
  ^Kernel\s+version:
  ^. -> Error
', 'aad80957daf1290d3cd83b3d19d9dd1d2d671687c5e21a5ceaedc475c7d7e73d', 'ntc-templates 9.4.1 arista_eos template, Apache-2.0', NULL, 0, 'published', 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_templates(id, name, platform, command, scope, scope_id, current_version, created_by, created_at) VALUES ('tmpl_builtin_eos_show_inventory', 'show_inventory', 'eos', 'show inventory', 'builtin', 'builtin', 1, 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES ('tmpl_builtin_eos_show_inventory_v1', 'tmpl_builtin_eos_show_inventory', 1, 'eos', 'show inventory', 'builtin', 'builtin', 'Value PORT ([0-9\/]+)
Value PID (\S+)
Value SN (\S+)
Value DESCR (\S.*\S)
Value VID (\S+)

Start
  ^\s*System\s+\S+?$$ -> Chassis
  ^. -> Error

Chassis
  ^\s+Model\s*$$ -> ChassisSplit
  ^\s+---+
  ^\s+HW
  ^\s+${VID}\s+${SN}\s+\d+-\d+-\d+ -> Record
  ^\s+${PID}?\s+${DESCR}\s*$$
  ^Subcomponent serial numbers\s*$$ -> Subcomponent
  ^\s*System has \d+ card slot -> Modules
  ^\s*System.+(power supply|power-supply) -> Power_Supply
  ^. -> Error

ChassisSplit
  ^\s+---+
  ^\s+Description\s*$$
  ^\s+HW -> Chassis
  ^\s+${PID}\s*$$
  ^\s+${DESCR}$$
  ^. -> Error

Subcomponent
  ^\s+Component\s+Serial
  ^\s+---+
  ^\s+\S+\s+\S+\s*$$
  ^\s*System.+(power supply|power-supply) -> Power_Supply
  ^. -> Error

Modules
  ^\s+Module\s+Model\s+HW
  ^\s+---+
  ^\s+${DESCR}\s+${PID}\s+${VID}\s+${SN}\s+\d+-\d+-\d+ -> Record
  ^\s*System.+(power supply|power-supply) -> Power_Supply
  ^. -> Error

Power_Supply
  ^\s+Slot
  ^\s+---+
  ^\s+${PORT}\s+${PID}\s+${SN} -> Record
  ^\s*System.+(fan) -> Fan
  ^. -> Error

Fan
  ^\s+Module
  ^\s+---+
  ^\s+${PORT}?\s+\d+?\s+${PID}?\s+${SN} -> Record
  ^\s*System.+ports -> Ports
  ^. -> Error

Ports
  ^\s+${DESCR}\s+${PORT} -> Record
  ^\s*System.+transceiver -> Transceiver
  ^\s+Type\s+Count$$
  ^\s+---+
  ^. -> Error

Transceiver
  ^\s+${PORT}\s+${DESCR}\s+${PID}\s+${SN}\s+${VID} -> Record
  ^\s+\d[\d\/]*\s+Not Present\s*$$
  ^\s+${PORT}\s+Arista Networks\s+\S+\s*$$
  ^\s+${PORT}\s+${DESCR}\s+${PID}\s+${SN}\s*$$ -> Record
  ^\s+Port\s+Manufacturer\s+Model\s+Serial\s+Number\s+Rev\s*$$
  ^\s+---+
  ^\s*System has \d+ \S+ transceiver slots\s*$$
  ^\s*System.+storage -> Storage
  ^. -> Error

Storage
  ^Supervisor \d+:\s*$$
  ^\s+Mount\s+Type\s+Model\s+Serial
  ^\s+Size\s+\(GB\)
  ^\s+---+
  ^\s+/\S+
  ^\s+\d+\s*$$
  ^\s*System has precision clock\s*$$
  ^. -> Error
', 'b9da4da6ebb3bf42c4838fe8907ec71fdcbd10d8f3c9e5fb332e223ea7a9a6fc', 'ntc-templates 9.4.1 arista_eos template, Apache-2.0', NULL, 0, 'published', 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_templates(id, name, platform, command, scope, scope_id, current_version, created_by, created_at) VALUES ('tmpl_builtin_eos_show_ip_interface_brief', 'show_ip_interface_brief', 'eos', 'show ip interface brief', 'builtin', 'builtin', 1, 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES ('tmpl_builtin_eos_show_ip_interface_brief_v1', 'tmpl_builtin_eos_show_ip_interface_brief', 1, 'eos', 'show ip interface brief', 'builtin', 'builtin', 'Value INTERFACE (\S+)
Value IP_ADDRESS (\S+)
Value STATUS (\S+)
Value PROTOCOL (\S+)
Value MTU (\d+)

Start
  ^${INTERFACE}\s+${IP_ADDRESS}\s+${STATUS}\s+${PROTOCOL}\s+${MTU} -> Record
', '03d47590c83595632479c7303341fcad61286684b849a625310f4ef88411247f', 'ntc-templates 9.4.1 arista_eos template, Apache-2.0', NULL, 0, 'published', 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_templates(id, name, platform, command, scope, scope_id, current_version, created_by, created_at) VALUES ('tmpl_builtin_ios-xe_passwords', 'passwords', 'ios-xe', 'show running-config', 'builtin', 'builtin', 1, 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES ('tmpl_builtin_ios-xe_passwords_v1', 'tmpl_builtin_ios-xe_passwords', 1, 'ios-xe', 'show running-config', 'builtin', 'builtin', 'Value USERNAME (\S+)
Value TYPE ([0-9])

Start
  ^username ${USERNAME} (privilege \d+ )?(secret|password) ${TYPE} \S+ -> Record
  ^enable secret ${TYPE} \S+ -> Record
  ^\s+password ${TYPE} \S+ -> Record
', 'e13cdd34956b2ec894aaca44ae964f53d8d7ed4764addd95b132775a04efdc77', 'Molecule-written (Checks Design Appendix A), Apache-2.0', NULL, 0, 'published', 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO check_packs(id, name, change_type, platform, current_version, created_by, created_at) VALUES ('pack_password-encryption', 'password-encryption', 'password-change', 'ios-xe', 1, 'migration-v19', '2026-12-03T00:00:00Z');
INSERT OR IGNORE INTO check_pack_versions(id, pack_id, version, parameters_json, pre_json, post_json, source_yaml, created_by, created_at, status) VALUES ('packver_password-encryption_v1', 'pack_password-encryption', 1, '[{"name": "username", "type": "string", "required": false}]', '[{"name": "no-plaintext-passwords", "collect": "config.running", "parse": "passwords", "assert": "no record.type in [0]", "on_fail": "block"}, {"name": "no-weak-type7", "collect": "config.running", "parse": "passwords", "assert": "no record.type in [7]", "on_fail": "block"}, {"name": "all-secrets-type-6-or-9", "collect": "config.running", "parse": "passwords", "assert": "every record.type in [6, 9]", "on_fail": "block"}, {"name": "encryption-service-on", "collect": "config.running", "assert": "line \"service password-encryption\" present", "on_fail": "warn"}]', '[{"name": "changed-password-is-type-9", "collect": "config.running", "parse": "passwords", "assert": "record[username == \"{{ username }}\"].type == 9", "on_fail": "halt"}, {"name": "still-no-plaintext", "collect": "config.running", "parse": "passwords", "assert": "no record.type in [0]", "on_fail": "halt"}, {"name": "login-still-works", "collect": "reachability", "assert": "auth == true", "on_fail": "halt"}]', 'id: password-encryption
name: Password encryption — type 6 or 9 only
platform: ios-xe
version: 1

parameters:
  - name: username
    type: string
    required: false

pre:
  - name: no-plaintext-passwords
    collect: config.running
    parse: passwords
    assert: no record.type in [0]
    on_fail: block

  - name: no-weak-type7
    collect: config.running
    parse: passwords
    assert: no record.type in [7]
    on_fail: block

  - name: all-secrets-type-6-or-9
    collect: config.running
    parse: passwords
    assert: every record.type in [6, 9]
    on_fail: block

  - name: encryption-service-on
    collect: config.running
    assert: line "service password-encryption" present
    on_fail: warn

post:
  - name: changed-password-is-type-9
    collect: config.running
    parse: passwords
    assert: record[username == "{{ username }}"].type == 9
    on_fail: halt

  - name: still-no-plaintext
    collect: config.running
    parse: passwords
    assert: no record.type in [0]
    on_fail: halt

  - name: login-still-works
    collect: reachability
    assert: auth == true
    on_fail: halt
', 'migration-v19', '2026-12-03T00:00:00Z', 'published');
"#;

/// Migration v20: Step 17 release — explicit credential rotation
/// (Critical fix, user decision 2026-12-03 17:51 IST).
/// `relay.device.setCredential` INSERTed a new 'active' row while
/// job resolution picked the OLDEST active credential, so rotating
/// a password silently did not take effect. This migration:
/// * registers `molecule.relay.credential_rotated` v1;
/// * records the rotation lineage on device_credentials
///   (`superseded_by`, `superseded_at`, `revoked_at` — the v18
///   table had no revoked_at column, so `revokeCredential`
///   could never return a real `revokedAt`);
/// * pins the resolved credential on relay_jobs (`credential_id`,
///   nullable, no backfill — a job keeps the credential it was
///   submitted with even if a rotation happens later).
///
/// Resolution itself becomes newest-active-wins in relay.rs
/// (ORDER BY created_at DESC, rowid DESC — rowid, not id, breaks
/// same-second `created_at` ties, because ids are random UUIDs);
/// no data migration is needed for that — the ordering is
/// query-time.
pub const MIGRATION_V20_SQL: &str = r#"
-- Step 17 release: explicit credential rotation (v20).
ALTER TABLE device_credentials ADD COLUMN superseded_by TEXT;
ALTER TABLE device_credentials ADD COLUMN revoked_at TEXT;
ALTER TABLE device_credentials ADD COLUMN superseded_at TEXT;
ALTER TABLE relay_jobs ADD COLUMN credential_id TEXT;
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.relay.credential_rotated', 1, 'molecule.relay.credential_rotated/v1', 'Step 17 release: explicit credential rotation', '2026-12-03T00:00:00Z', NULL);
"#;

/// Migration v21: issue #17 — FortiOS as a Relay platform (v0,
/// EXPERIMENTAL, Drones emulator only). Pure seeds + one additive
/// column; no stored-facts migration; no new event types (registry
/// stays 424). Seeds: 2 builtin FortiOS TextFSM templates + versions
/// (7.4.x only, as rendered by Drones DRN-FGT), the minimal
/// fortios-device-health pack v1 (published), 3 allowlist rows, the
/// fortios device_platform_capabilities row (verified_at NULL,
/// netconf supported — FortiOS 6.2+ `set netconf enable`, port 830;
/// the row records device capability only), and the nullable
/// relays.capabilities_json column for worker capability
/// advertisement (plan §5.2). The template bodies are the worker
/// constants in relay/molecule_relay/textfsm_parse.py; the hashes
/// were computed over the exact seeded bodies by
/// ~/workspace/mol-f17/gen-v21-sql.py.
pub const MIGRATION_V21_SQL: &str = r#"-- ITSM Step 17 / issue #17: FortiOS as a Relay platform (v0, EXPERIMENTAL).
-- Pure seeds + one small additive column; no stored-facts migration.
-- 2 builtin TextFSM templates + versions (FortiOS 7.4.x only, as rendered
-- by Drones DRN-FGT v7.4.1,build2463; bodies are the worker constants in
-- relay/molecule_relay/textfsm_parse.py, hashes computed over the exact
-- seeded bodies), the minimal fortios-device-health pack v1 (published,
-- inventory + reachability collects only), 3 allowlist rows, the fortios
-- device_platform_capabilities row (verified_at NULL), and the nullable
-- relays.capabilities_json column for worker capability advertisement
-- (plan §5.2; the local worker's advertisement is surfaced via
-- relay.health — it has no relays row, so nothing writes this column
-- in v0; enrolled remote nodes will report it from Step 19).
ALTER TABLE relays ADD COLUMN capabilities_json TEXT;
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('fortios', 'get system status');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('fortios', 'get system interface');
INSERT OR IGNORE INTO check_command_allowlist(platform, command) VALUES ('fortios', 'show full-configuration');
INSERT OR IGNORE INTO device_platform_capabilities(platform, dry_run, commit_confirm, config_replace, rollback, candidate_config, netconf, notes, source, verified_at, updated_by, updated_at) VALUES ('fortios', 'not-supported', 'not-supported', 'not-supported', 'not-supported', 'not-supported', 'supported', 'EXPERIMENTAL — Drones emulator only (DRN-FGT v7.4.1,build2463); NOT verified against a physical FortiGate; production support requires real-device verification (issue #17, plan §13). dry_run: no native on-device dry-run/preview on FortiOS (applies on end). commit_confirm: no commit-confirm timer on FortiOS; end commits immediately. config_replace: device-native execute restore config needs a file-transfer path (TFTP/FTP/USB); no CLI-text replace path exists; Drones target does not implement restore (Phase 1). rollback: on-device config revisions exist on real FortiOS but no Relay-exercised restore path exists; Drones target does not implement revision restore. candidate_config: no candidate/commit model on the FortiOS device CLI. netconf: supported (FortiOS 6.2+ exposes a NETCONF server — config system global / set netconf enable, SSH port 830, limited YANG; the row records device capability only — Relay v0 has no NETCONF client). Row declared from vendor documentation + Drones lab target; verified_at is NULL until verified against a lab device.', 'FortiOS 7.4 CLI Reference (config system global / set netconf enable; get system status / get system interface; execute backup config flash); Drones DRN-FGT lab target v7.4.1,build2463', NULL, 'migration-v21', '2026-12-04T00:00:00Z');
INSERT OR IGNORE INTO textfsm_templates(id, name, platform, command, scope, scope_id, current_version, created_by, created_at) VALUES ('tmpl_builtin_fortios_get_system_status', 'get_system_status', 'fortios', 'get system status', 'builtin', 'builtin', 1, 'migration-v21', '2026-12-04T00:00:00Z');
INSERT OR IGNORE INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES ('tmpl_builtin_fortios_get_system_status_v1', 'tmpl_builtin_fortios_get_system_status', 1, 'fortios', 'get system status', 'builtin', 'builtin', 'Value MODEL (\S+)
Value VERSION (.+)
Value SERIAL (\S+)
Value HOSTNAME (\S+)
Value OPERATION_MODE (\S+)
Value VIRTUAL_DOMAIN (\S+)
Value HA_MODE ([a-z-]+)
Value HA_ROLE (\w+)
Value RELEASE_VERSION (\S+)
Value BIOS_VERSION (\S+)
Value FIPS_CC_MODE (\S+)

Start
  ^Version:\s+${MODEL}\s+${VERSION} -> Continue
  ^Serial-Number:\s+${SERIAL} -> Continue
  ^BIOS version:\s+${BIOS_VERSION} -> Continue
  ^Hostname:\s+${HOSTNAME} -> Continue
  ^Operation Mode:\s+${OPERATION_MODE} -> Continue
  ^Current virtual domain:\s+${VIRTUAL_DOMAIN} -> Continue
  ^Current HA mode:\s+${HA_MODE},\s+${HA_ROLE} -> Continue
  ^Current HA mode:\s+${HA_MODE} -> Continue
  ^Release Version Information:\s+${RELEASE_VERSION} -> Continue
  ^FIPS-CC mode:\s+${FIPS_CC_MODE} -> Continue
', '7f95f2fe17202489884c73859beda95b3b835dd3394d523290aadd71e1faee35', 'Molecule-written for FortiOS 7.4 output, verified against Drones DRN-FGT v7.4.1,build2463 (emulator only); not ntc-templates', NULL, 0, 'published', 'migration-v21', '2026-12-04T00:00:00Z');
INSERT OR IGNORE INTO textfsm_templates(id, name, platform, command, scope, scope_id, current_version, created_by, created_at) VALUES ('tmpl_builtin_fortios_get_system_interface', 'get_system_interface', 'fortios', 'get system interface', 'builtin', 'builtin', 1, 'migration-v21', '2026-12-04T00:00:00Z');
INSERT OR IGNORE INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES ('tmpl_builtin_fortios_get_system_interface_v1', 'tmpl_builtin_fortios_get_system_interface', 1, 'fortios', 'get system interface', 'builtin', 'builtin', 'Value NAME (\S+)
Value MODE (\S+)
Value IP_ADDRESS (\S+)
Value NETMASK (\S+)
Value STATUS (\S+)
Value TYPE (\S+)
Value MTU (\d+)
Value SPEED (\S+)
Value ALLOWACCESS (.+?)
Value ROLE (\S+)

Start
  ^name:\s+${NAME}\s+mode:\s+${MODE}\s+ip:\s+${IP_ADDRESS}\s+${NETMASK}\s+status:\s+${STATUS}\s+type:\s+${TYPE}\s+mtu:\s+${MTU}(?:\s+speed:\s+${SPEED})? -> Continue
  ^name:.*allowaccess:\s+${ALLOWACCESS}\s+role:\s+${ROLE} -> Record
  ^name:.*role:\s+${ROLE} -> Record
  ^name: -> Record
', 'c653a6f131446d7336f6e77311041118087b2242bff8bb458f940f8e261e32b2', 'Molecule-written for FortiOS 7.4 output, verified against Drones DRN-FGT v7.4.1,build2463 (emulator only); not ntc-templates', NULL, 0, 'published', 'migration-v21', '2026-12-04T00:00:00Z');
INSERT OR IGNORE INTO check_packs(id, name, change_type, platform, current_version, created_by, created_at) VALUES ('pack_fortios-device-health', 'fortios-device-health', 'device-health', 'fortios', 1, 'migration-v21', '2026-12-04T00:00:00Z');
INSERT OR IGNORE INTO check_pack_versions(id, pack_id, version, parameters_json, pre_json, post_json, source_yaml, created_by, created_at, status) VALUES ('packver_fortios-device-health_v1', 'pack_fortios-device-health', 1, '[]', '[{"name":"login-works","collect":"reachability","assert":"auth == true","on_fail":"block"},{"name":"identity-present","collect":"inventory","parse":"get_system_status","assert":{"test":"all_rows","expect":{"field":"serial","op":"exists","value":true}},"on_fail":"block"},{"name":"operation-mode-known","collect":"inventory","parse":"get_system_status","assert":"every record.operation_mode in [\"NAT\", \"Transparent\"]","on_fail":"block"},{"name":"ha-mode-known","collect":"inventory","parse":"get_system_status","assert":"every record.ha_mode in [\"standalone\", \"a-p\", \"a-a\"]","on_fail":"block"},{"name":"interfaces-up","collect":"inventory","parse":"get_system_interface","assert":{"test":"count","where":{"status":"^up$"},"op":"gte","value":1},"on_fail":"block"}]', '[{"name":"login-still-works","collect":"reachability","assert":"auth == true","on_fail":"halt"},{"name":"identity-still-present","collect":"inventory","parse":"get_system_status","assert":{"test":"all_rows","expect":{"field":"serial","op":"exists","value":true}},"on_fail":"halt"}]', 'id: fortios-device-health
name: FortiOS device health — identity, HA/operation state, interfaces up
platform: fortios
version: 1

parameters: []

pre:
  - name: login-works
    collect: reachability
    assert: auth == true
    on_fail: block

  - name: identity-present
    collect: inventory
    parse: get_system_status
    assert:
      test: all_rows
      expect:
        field: serial
        op: exists
        value: true
    on_fail: block

  - name: operation-mode-known
    collect: inventory
    parse: get_system_status
    assert: every record.operation_mode in ["NAT", "Transparent"]
    on_fail: block

  - name: ha-mode-known
    collect: inventory
    parse: get_system_status
    assert: every record.ha_mode in ["standalone", "a-p", "a-a"]
    on_fail: block

  - name: interfaces-up
    collect: inventory
    parse: get_system_interface
    assert:
      test: count
      where:
        status: ^up$
      op: gte
      value: 1
    on_fail: block

post:
  - name: login-still-works
    collect: reachability
    assert: auth == true
    on_fail: halt

  - name: identity-still-present
    collect: inventory
    parse: get_system_status
    assert:
      test: all_rows
      expect:
        field: serial
        op: exists
        value: true
    on_fail: halt
', 'migration-v21', '2026-12-04T00:00:00Z', 'published');
"#;

/// Migration v22: issue #15 — seeded relay steps missing capability.
///
/// The two Step 14 seed workflows that end in `relay.job.submit`
/// (`wf-standard-change-execution`, `wf-emergency-change`) were
/// seeded with `"params": {}` for that step, but
/// `relay::submit_for_workflow` requires a non-empty `capability`
/// in the step params, so neither seed could ever succeed — the
/// step fails `VALIDATION_FAILED` at dispatch. (The Step 14 doc
/// presented the relay step as refusing `RELAY_NOT_IMPLEMENTED`
/// because no Relay existed then; the Relay exists now, so the
/// seeds become real steps.)
///
/// Fix: mint version-2 rows for both seeds (workflow definitions
/// are append-only — an update ALWAYS mints a new version and
/// existing version rows are never mutated, so instances pin the
/// version they started with; the v1 rows are kept as history).
/// The relay step in each v2 row carries
/// `"capability": "config.backup"`: the read-only capability that
/// fits change execution — the workflow's own precheck demands a
/// backup be present, and the execution step records a fresh
/// backup of the affected device config as part of executing the
/// change (backup-before-apply discipline). `inventory.collect`
/// would only observe post-change state (nothing has been applied
/// yet at this point in the flow) and `config.fetch` reads without
/// producing the evidence artifact the precheck refers to.
/// Targets still come from the change's steps at dispatch
/// (`submit_for_workflow` derives them when the step names none),
/// so the seeds name no `ciId`/`targetCiIds`.
///
/// The INSERTs are guarded: a v2 row is minted only where the v1
/// row still exists, and `INSERT OR IGNORE` leaves a user-minted
/// v2 (e.g. an admin who already fixed the seed via
/// `workflow.definition.update`) untouched.
///
/// Numbering: issue #9 was slated to take v22 if it lands a
/// migration; #15 takes v22, so #9 moves to v23.
///
/// No new tables, no new event types, no new permission.
pub const MIGRATION_V22_SQL: &str = r#"-- Issue #15: seeded relay steps missing capability (v22).
-- Mint version-2 rows for the two Step 14 seeds whose relay.job.submit
-- step shipped with params {} (submit_for_workflow requires a capability).
-- v1 rows are kept: workflow definitions are append-only.
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at)
SELECT 'wf-standard-change-execution', 2, 'Standard change execution', 1, '{"eventType":"itsm.change.approved","condition":null}', '{"steps":[{"key":"check-conflicts","type":"itsm.change.checkConflicts","params":{},"maxAttempts":3},{"key":"start-precheck","type":"itsm.change.startPrecheck","params":{"checks":[{"name":"reachability","required":true},{"name":"backup-present","required":true}]},"maxAttempts":3},{"key":"complete-precheck","type":"itsm.change.completePrecheck","params":{"resultsFrom":"input.precheckResults"},"maxAttempts":3},{"key":"submit-relay-job","type":"relay.job.submit","params":{"capability":"config.backup"},"maxAttempts":1}],"compensation":[]}', 'migration-v22', '2026-12-04T00:00:00Z'
WHERE EXISTS (SELECT 1 FROM workflow_definitions WHERE id = 'wf-standard-change-execution' AND version = 1);
INSERT OR IGNORE INTO workflow_definitions(id, version, name, enabled, trigger_json, steps_json, created_by, created_at)
SELECT 'wf-emergency-change', 2, 'Emergency change', 1, '{"eventType":"itsm.change.created","condition":{"field":"payload.changeType","op":"==","value":"emergency"}}', '{"steps":[{"key":"notify-requester","type":"notification.send","params":{"to":["payload.requesterId"]},"maxAttempts":3},{"key":"request-approval","type":"itsm.change.requestApproval","params":{"policyFrom":"input.approvalPolicy"},"maxAttempts":1},{"key":"wait-ecab","type":"wait.signal","params":{"signalName":"ecab-decision"},"maxAttempts":1},{"key":"submit-relay-job","type":"relay.job.submit","params":{"capability":"config.backup"},"maxAttempts":1}],"compensation":[]}', 'migration-v22', '2026-12-04T00:00:00Z'
WHERE EXISTS (SELECT 1 FROM workflow_definitions WHERE id = 'wf-emergency-change' AND version = 1);
"#;

/// Automation Studio Phase 1 (issue #26): Rust-owned workflow
/// catalogue + definition schema version.
///
/// - `workflow_definitions` gains a `schema_version` INTEGER column
///   (0 = legacy old-shape rows, 1 = canonical `molecule-flow/1`
///   definitions). NOT NULL DEFAULT 0: every historical row keeps
///   its data, nothing is rewritten, no backfill.
/// - `workflow_catalogue` (version INTEGER PRIMARY KEY,
///   catalogue_json TEXT NOT NULL, created_at TEXT NOT NULL) holds
///   the versioned action catalogue; v1 is seeded deterministically
///   (created_at fixed, no clock reads) and served by
///   `workflow.catalog.get`. The renderer consumes it and must
///   never duplicate these lists.
/// - Numbering: v23 stays reserved for issue #9; Phase 1 takes v24.
/// - No new event types, no new permissions, no other tables.
///   Forward-only, one transaction.
pub const MIGRATION_V24_SQL: &str = r#"-- Automation Studio Phase 1 (issue #26): catalogue + schema version (v24).
ALTER TABLE workflow_definitions ADD COLUMN schema_version INTEGER NOT NULL DEFAULT 0;
CREATE TABLE workflow_catalogue (
    version INTEGER PRIMARY KEY,
    catalogue_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
INSERT INTO workflow_catalogue(version, catalogue_json, created_at) VALUES (1, '{
  "actions": [
    {
      "category": "sla",
      "description": "Evaluate SLA targets for an entity. Params: entityType and entityId (default to the workflow aggregate). Requires itsm.sla:read.",
      "displayName": "Evaluate SLA",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "entityId": {
            "description": "Entity id; defaults to the workflow aggregate id",
            "type": "string"
          },
          "entityType": {
            "description": "Entity type, e.g. incident",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.sla:read"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "sla.evaluate",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "notification",
      "description": "Send notification events to recipients resolved from the triggering event payload. Params: to (recipient references), subjectRef (optional).",
      "displayName": "Send notification",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "subjectRef": {
            "description": "Subject reference; defaults to the trigger event id",
            "type": "string"
          },
          "to": {
            "description": "Recipient references resolved from payload paths",
            "items": {
              "type": "string"
            },
            "type": "array"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "notification.send",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Request approval for a change. Params: changeId (or the workflow change), policyFrom (optional). Requires itsm.change:write.",
      "displayName": "Request change approval",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          },
          "policyFrom": {
            "description": "Approval policy source path",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.change:write"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.requestApproval",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Schedule a change. Params: changeId (or the workflow change), plus the schedule fields the change API accepts. Requires itsm.change:write.",
      "displayName": "Schedule change",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.change:write"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.schedule",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Check a change for scheduling conflicts. Params: changeId (or the workflow change). Requires itsm.change:read.",
      "displayName": "Check change conflicts",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.change:read"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.checkConflicts",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Start prechecks for a change under a human delegation. Params: changeId, checks (array of name and required). Requires a live delegation.",
      "displayName": "Start change precheck",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          },
          "checks": {
            "description": "Checks to run",
            "items": {
              "properties": {
                "name": {
                  "type": "string"
                },
                "required": {
                  "type": "boolean"
                }
              },
              "type": "object"
            },
            "type": "array"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": true,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.startPrecheck",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Complete prechecks for a change under a human delegation. Params: changeId, resultsFrom (optional). Requires a live delegation.",
      "displayName": "Complete change precheck",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          },
          "resultsFrom": {
            "description": "Path to the precheck results",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": true,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.completePrecheck",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "automation",
      "description": "Render an automation template. UNSUPPORTED: no template renderer exists; steps using it fail with UNSUPPORTED_CAPABILITY.",
      "displayName": "Render automation",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {},
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": "Not supported \u2014 no template renderer exists. The step refuses with UNSUPPORTED_CAPABILITY rather than rendering nothing.",
      "supported": false,
      "type": "automation.render",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "relay",
      "description": "Submit a real Relay job for a change under a human delegation. Params: capability (required, one of inventory.collect, config.fetch, config.backup, precheck.run), changeId (or the workflow change). Targets come from the change steps at dispatch.",
      "displayName": "Submit relay job",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "capability": {
            "description": "Read-only Relay capability (required)",
            "enum": [
              "inventory.collect",
              "config.fetch",
              "config.backup",
              "precheck.run"
            ],
            "type": "string"
          },
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          }
        },
        "required": [
          "capability"
        ],
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": true,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "relay.job.submit",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Pause the instance until a named signal is delivered. Params: signalName (required).",
      "displayName": "Wait for signal",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "signalName": {
            "description": "Signal name to wait for (required)",
            "type": "string"
          }
        },
        "required": [
          "signalName"
        ],
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "wait.signal",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Pause the instance on an owned timer until workflow.processTimers fires it. Params: none.",
      "displayName": "Wait for timer",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {},
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "wait.timer",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Pause until inside a time window. Params: timezone, notBefore, notAfter (RFC 3339). A missed window fails closed and never executes late.",
      "displayName": "Wait for window",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "notAfter": {
            "description": "Window closes at (RFC 3339)",
            "type": "string"
          },
          "notBefore": {
            "description": "Window opens at (RFC 3339)",
            "type": "string"
          },
          "timezone": {
            "description": "IANA timezone, e.g. UTC",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "wait.window",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Hand a task to a human. UNSUPPORTED: no human-task queue exists yet (thin wrapper arrives in Phase 3); steps using it fail with UNSUPPORTED_CAPABILITY.",
      "displayName": "Human task",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {},
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": "Deferred \u2014 no human-task queue exists yet. The step refuses with UNSUPPORTED_CAPABILITY instead of pretending a human was tasked.",
      "supported": false,
      "type": "human.task",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    }
  ],
  "catalogueVersion": 1,
  "controlSteps": [
    {
      "description": "Pause the instance until a named signal is delivered (workflow.signal).",
      "displayName": "Wait for signal",
      "type": "wait.signal"
    },
    {
      "description": "Pause the instance on an owned timer (workflow.processTimers).",
      "displayName": "Wait for timer",
      "type": "wait.timer"
    },
    {
      "description": "Pause until inside a time window; a missed window fails closed and never executes late.",
      "displayName": "Wait for window",
      "type": "wait.window"
    }
  ],
  "expressionOperators": [
    {
      "description": "JSON equality of the field value and the given value.",
      "name": "equals",
      "symbol": "=="
    },
    {
      "description": "JSON inequality of the field value and the given value.",
      "name": "not_equals",
      "symbol": "!="
    },
    {
      "description": "The field value (string or array) contains the given value.",
      "name": "contains",
      "symbol": "contains"
    },
    {
      "description": "The field value is a member of the given array.",
      "name": "in",
      "symbol": "in"
    },
    {
      "description": "The field is present (and not null).",
      "name": "exists",
      "symbol": "exists"
    },
    {
      "description": "Numeric comparison: field value is greater than the given value.",
      "name": "greater_than",
      "symbol": ">"
    },
    {
      "description": "Numeric comparison: field value is greater than or equal to the given value.",
      "name": "greater_or_equal",
      "symbol": ">="
    },
    {
      "description": "Numeric comparison: field value is less than the given value.",
      "name": "less_than",
      "symbol": "<"
    },
    {
      "description": "Numeric comparison: field value is less than or equal to the given value.",
      "name": "less_or_equal",
      "symbol": "<="
    }
  ],
  "format": "molecule-catalogue/1",
  "neverList": [
    {
      "reason": "A workflow must never approve a change; approvals are human decisions.",
      "type": "itsm.change.approve"
    },
    {
      "reason": "A workflow must never decide a change approval; approvals are human decisions.",
      "type": "itsm.change.decideApproval"
    },
    {
      "reason": "A workflow must never decide an approval; approvals are human decisions.",
      "type": "itsm.approval.decide"
    },
    {
      "reason": "A workflow must never verify its own execution.",
      "type": "itsm.change.verify"
    },
    {
      "reason": "A workflow must never record execution of a change.",
      "type": "itsm.change.recordExecution"
    },
    {
      "reason": "A workflow must never execute a change; execution runs under a human delegation.",
      "type": "itsm.change.execute"
    },
    {
      "reason": "A workflow must never read secrets.",
      "type": "aaa.secrets.read"
    },
    {
      "reason": "A workflow must never rotate secrets.",
      "type": "aaa.secrets.rotate"
    },
    {
      "reason": "A workflow must never read secret material.",
      "type": "secret.read"
    },
    {
      "reason": "A workflow must never read secret references as an action.",
      "type": "secret:reference:read"
    },
    {
      "reason": "A workflow must never manage secret references as an action.",
      "type": "secret:reference:manage"
    },
    {
      "reason": "A workflow must never apply AAA changes.",
      "type": "aaa.apply:request"
    },
    {
      "reason": "A workflow must never write AAA intents.",
      "type": "aaa.intent:write"
    }
  ],
  "notes": [
    "Phase 1 (Automation Studio, issue 26): the catalogue is Rust-owned data seeded in SQLite and served by workflow.catalog.get. The renderer must consume it, never duplicate it.",
    "Step outputs are not persisted as structured data in v1; outputSchema documents the completion detail text only.",
    "automation.render and human.task are listed with supported false; they fail with UNSUPPORTED_CAPABILITY at dispatch.",
    "No action simulates in v1; simulation arrives in Phase 4."
  ],
  "relayCapabilities": [
    "inventory.collect",
    "config.fetch",
    "config.backup",
    "precheck.run"
  ],
  "triggerTypes": [
    {
      "description": "A registered Molecule event matching the definition trigger.",
      "supported": true,
      "type": "event"
    },
    {
      "description": "Explicit workflow.start RPC call.",
      "supported": true,
      "type": "manual"
    },
    {
      "note": "Interval schedules arrive in Phase 6; no cron in v1.",
      "supported": false,
      "type": "schedule"
    },
    {
      "note": "Webhooks are deferred from v1 (approved decision record).",
      "supported": false,
      "type": "webhook"
    }
  ]
}', '2026-12-04T00:00:00Z');
"#;

pub const MIGRATION_V25_SQL: &str = r#"-- Automation Studio Phase 2 W1 (issue #26): migration v25 (D-1–D-15 agreed, D-14 amended nullable).
-- 7 new tables; relay_jobs + workflow_instances additions; catalogue v2 seed;
-- workflow:recover Admin-only grant; 5 new event types (424 -> 429).
-- workflow_steps untouched (history only); no backfill; new tables start empty.
-- Additive only; legacy definitions remain readable; old rows never silently rewritten.

-- 1. workflow_exec_nodes (new — the authoritative execution record; doc B §3.2 + Gate 2 §6.1).
-- D-1: the separate workflow_reconciliation_verdicts table is the verdict history;
-- the node keeps only the latest verdict (reconciliation_verdict) + next_reconcile_at.
-- No verdict_history column. D-5: logical_operation_id nullable + partial UNIQUE index
-- (a pending node exists before its lock mints the id). D-9: doc B normalized
-- container columns, no container_state_json. D-10: doc B names + step_key.
-- Status CHECK: the doc B 8 values + Gate 2 'uncertain'.
CREATE TABLE IF NOT EXISTS workflow_exec_nodes (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    node_path TEXT NOT NULL,
    parent_path TEXT,
    kind TEXT NOT NULL,
    action_type TEXT,
    step_key TEXT,
    status TEXT NOT NULL CHECK (status IN ('pending','running','waiting','completed','failed','skipped','state-check','cancelled','uncertain')),
    attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    next_attempt_at TEXT,
    idempotency_key TEXT UNIQUE,
    logical_operation_id TEXT,
    locked_by TEXT,
    fence_generation INTEGER NOT NULL DEFAULT 0,
    lease_expires_at TEXT,
    input_ref TEXT,
    output_ref TEXT,
    error_code TEXT,
    next_child_index INTEGER,
    iteration_index INTEGER,
    completed_iterations INTEGER,
    current_item_key TEXT,
    item_count INTEGER,
    empty_input INTEGER NOT NULL DEFAULT 0,
    selected_branch TEXT,
    decision_id TEXT,
    waiting_child_path TEXT,
    reconciliation_verdict TEXT,
    next_reconcile_at TEXT,
    state_version INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (instance_id, node_path)
);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_instance ON workflow_exec_nodes(instance_id, node_path);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_status ON workflow_exec_nodes(instance_id, status);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_lease ON workflow_exec_nodes(status, lease_expires_at);
CREATE INDEX IF NOT EXISTS idx_exec_nodes_parent ON workflow_exec_nodes(instance_id, parent_path);
CREATE UNIQUE INDEX IF NOT EXISTS idx_exec_nodes_logical_op ON workflow_exec_nodes(logical_operation_id) WHERE logical_operation_id IS NOT NULL;

-- 2. workflow_branch_decisions (new; doc B §3.3).
CREATE TABLE IF NOT EXISTS workflow_branch_decisions (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    node_path TEXT NOT NULL,
    condition_json TEXT NOT NULL,
    selected_branch TEXT NOT NULL,
    referenced_paths_json TEXT NOT NULL DEFAULT '[]',
    input_hash TEXT NOT NULL,
    evaluated_at TEXT NOT NULL,
    UNIQUE (instance_id, node_path)
);
CREATE INDEX IF NOT EXISTS idx_branch_decisions_instance ON workflow_branch_decisions(instance_id);

-- 3. workflow_loop_items (new; doc B §3.4).
CREATE TABLE IF NOT EXISTS workflow_loop_items (
    id TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL,
    loop_path TEXT NOT NULL,
    iteration_index INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    status TEXT NOT NULL,
    UNIQUE (instance_id, loop_path, iteration_index)
);
CREATE INDEX IF NOT EXISTS idx_loop_items_loop ON workflow_loop_items(instance_id, loop_path, iteration_index);

-- 4. workflow_instance_inputs (new — immutable, one row per instance; doc B §3.5).
-- D-14 (AMENDED, agreed): trigger_event_id is TEXT NULL, not NOT NULL.
-- Event-triggered starts supply a valid trigger event id; manual starts store NULL.
-- No synthetic trigger event ids are invented. (The existing
-- workflow_instances.trigger_event_id column, TEXT NOT NULL from v16, is NOT altered.)
CREATE TABLE IF NOT EXISTS workflow_instance_inputs (
    instance_id TEXT PRIMARY KEY,
    input_json TEXT NOT NULL,
    trigger_event_id TEXT,
    trigger_envelope_json TEXT,
    trigger_envelope_hash TEXT NOT NULL,
    trigger_envelope_ref TEXT,
    definition_id TEXT NOT NULL,
    definition_version INTEGER NOT NULL,
    catalogue_version INTEGER NOT NULL,
    started_by TEXT NOT NULL,
    authorized_by TEXT,
    delegation_json TEXT,
    chain_depth INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);

-- 5. workflow_trigger_archive (new — content-addressed archive for oversized trigger envelopes; doc B §3.5, R2).
CREATE TABLE IF NOT EXISTS workflow_trigger_archive (
    envelope_hash TEXT PRIMARY KEY,
    envelope_json TEXT NOT NULL,
    first_seen_at TEXT NOT NULL
);

-- 6. workflow_variables (new — versioned bindings; doc B §3.6).
-- D-15: "versioned" = checkpoint_seq on the binding row + the variables_version
-- counter on workflow_instances (see §9 below); NOT a history table.
-- PK (instance_id, name) keeps one row per live binding.
CREATE TABLE IF NOT EXISTS workflow_variables (
    instance_id TEXT NOT NULL,
    name TEXT NOT NULL,
    value_json TEXT NOT NULL,
    value_hash TEXT NOT NULL,
    set_by_node_path TEXT NOT NULL,
    checkpoint_seq INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (instance_id, name)
);
CREATE INDEX IF NOT EXISTS idx_workflow_variables_instance ON workflow_variables(instance_id);

-- 7. workflow_reconciliation_verdicts (new — append-only verdict history; Phase 2 §9 + Gate 2 §3.4).
-- D-1: this table IS the history (a JSON array cannot be appended to without
-- rewriting the row); the node row keeps only the latest verdict + next_reconcile_at.
-- D-6: source AND evidence_source are TWO fields (source = recording operation;
-- evidence_source = adapter | operator, NB-2). A verdict is never deleted or
-- rewritten; a wrong verdict is corrected by a new verdict.
CREATE TABLE IF NOT EXISTS workflow_reconciliation_verdicts (
    id TEXT PRIMARY KEY,
    node_id TEXT NOT NULL,
    instance_id TEXT NOT NULL,
    verdict TEXT NOT NULL CHECK (verdict IN ('external_succeeded','external_failed','external_in_progress','operator_completed','operator_failed','operator_retry')),
    source TEXT NOT NULL,
    evidence_source TEXT NOT NULL CHECK (evidence_source IN ('adapter','operator')),
    decided_by TEXT NOT NULL,
    evidence_ref TEXT,
    note TEXT,
    decided_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_reconciliation_verdicts_node ON workflow_reconciliation_verdicts(node_id, decided_at);
CREATE INDEX IF NOT EXISTS idx_reconciliation_verdicts_instance ON workflow_reconciliation_verdicts(instance_id);

-- 8. relay_jobs additions (Gate 2 §6.2; D-7, D-8).
-- D-8: reconciliation_status='uncertain'; relay_jobs.status values are unchanged
-- (no new 'uncertain' status value — avoids changing concurrency-slot accounting).
ALTER TABLE relay_jobs ADD COLUMN logical_operation_id TEXT;
ALTER TABLE relay_jobs ADD COLUMN reconciliation_status TEXT NOT NULL DEFAULT 'none' CHECK (reconciliation_status IN ('none','uncertain','reconciled_succeeded','reconciled_failed'));
CREATE INDEX IF NOT EXISTS idx_relay_jobs_logical_op ON relay_jobs(logical_operation_id);

-- 9. workflow_instances additions (doc B §3.1; 11 columns).
-- compensation_phase CHECK: the 8 doc B values (not_started is the initial phase).
ALTER TABLE workflow_instances ADD COLUMN exec_state_version INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workflow_instances ADD COLUMN interpreter_version TEXT;
ALTER TABLE workflow_instances ADD COLUMN engine_build TEXT;
ALTER TABLE workflow_instances ADD COLUMN snapshot_hash TEXT;
ALTER TABLE workflow_instances ADD COLUMN owner_generation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workflow_instances ADD COLUMN variables_version INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workflow_instances ADD COLUMN owner_token TEXT;
ALTER TABLE workflow_instances ADD COLUMN instance_lease_expires_at TEXT;
ALTER TABLE workflow_instances ADD COLUMN executed_steps INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workflow_instances ADD COLUMN compensation_phase TEXT NOT NULL DEFAULT 'not_started' CHECK (compensation_phase IN ('not_started','pending','running','completed','partial','failed','needs_intervention','abandoned'));
ALTER TABLE workflow_instances ADD COLUMN compensation_position INTEGER NOT NULL DEFAULT 0;

-- 10. Catalogue v2 seed (Gate 2 §6.3; NB-1 Option B; D-12).
-- Relay relay.job.submit declares idempotencySupport/reconciliationSupport
-- "none"/"none"; the other 12 actions carry neither field (absent = "none").
-- matches/changed operators seeded supported:false; the 9 existing
-- operator entries are byte-identical. v1 row retained (definitions pin
-- their catalogue version; upgrades are explicit and validated).
INSERT INTO workflow_catalogue(version, catalogue_json, created_at) VALUES (2, '{
  "actions": [
    {
      "category": "sla",
      "description": "Evaluate SLA targets for an entity. Params: entityType and entityId (default to the workflow aggregate). Requires itsm.sla:read.",
      "displayName": "Evaluate SLA",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "entityId": {
            "description": "Entity id; defaults to the workflow aggregate id",
            "type": "string"
          },
          "entityType": {
            "description": "Entity type, e.g. incident",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.sla:read"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "sla.evaluate",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "notification",
      "description": "Send notification events to recipients resolved from the triggering event payload. Params: to (recipient references), subjectRef (optional).",
      "displayName": "Send notification",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "subjectRef": {
            "description": "Subject reference; defaults to the trigger event id",
            "type": "string"
          },
          "to": {
            "description": "Recipient references resolved from payload paths",
            "items": {
              "type": "string"
            },
            "type": "array"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "notification.send",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Request approval for a change. Params: changeId (or the workflow change), policyFrom (optional). Requires itsm.change:write.",
      "displayName": "Request change approval",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          },
          "policyFrom": {
            "description": "Approval policy source path",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.change:write"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.requestApproval",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Schedule a change. Params: changeId (or the workflow change), plus the schedule fields the change API accepts. Requires itsm.change:write.",
      "displayName": "Schedule change",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.change:write"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.schedule",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Check a change for scheduling conflicts. Params: changeId (or the workflow change). Requires itsm.change:read.",
      "displayName": "Check change conflicts",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.change:read"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.checkConflicts",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Start prechecks for a change under a human delegation. Params: changeId, checks (array of name and required). Requires a live delegation.",
      "displayName": "Start change precheck",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          },
          "checks": {
            "description": "Checks to run",
            "items": {
              "properties": {
                "name": {
                  "type": "string"
                },
                "required": {
                  "type": "boolean"
                }
              },
              "type": "object"
            },
            "type": "array"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": true,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.startPrecheck",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Complete prechecks for a change under a human delegation. Params: changeId, resultsFrom (optional). Requires a live delegation.",
      "displayName": "Complete change precheck",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          },
          "resultsFrom": {
            "description": "Path to the precheck results",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": true,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.completePrecheck",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "automation",
      "description": "Render an automation template. UNSUPPORTED: no template renderer exists; steps using it fail with UNSUPPORTED_CAPABILITY.",
      "displayName": "Render automation",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {},
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": "Not supported \u2014 no template renderer exists. The step refuses with UNSUPPORTED_CAPABILITY rather than rendering nothing.",
      "supported": false,
      "type": "automation.render",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "relay",
      "description": "Submit a real Relay job for a change under a human delegation. Params: capability (required, one of inventory.collect, config.fetch, config.backup, precheck.run), changeId (or the workflow change). Targets come from the change steps at dispatch.",
      "displayName": "Submit relay job",
      "idempotencySupport": "none",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "capability": {
            "description": "Read-only Relay capability (required)",
            "enum": [
              "inventory.collect",
              "config.fetch",
              "config.backup",
              "precheck.run"
            ],
            "type": "string"
          },
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          }
        },
        "required": [
          "capability"
        ],
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "reconciliationSupport": "none",
      "requiredPermissions": [],
      "requiresDelegation": true,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "relay.job.submit",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Pause the instance until a named signal is delivered. Params: signalName (required).",
      "displayName": "Wait for signal",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "signalName": {
            "description": "Signal name to wait for (required)",
            "type": "string"
          }
        },
        "required": [
          "signalName"
        ],
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "wait.signal",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Pause the instance on an owned timer until workflow.processTimers fires it. Params: none.",
      "displayName": "Wait for timer",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {},
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "wait.timer",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Pause until inside a time window. Params: timezone, notBefore, notAfter (RFC 3339). A missed window fails closed and never executes late.",
      "displayName": "Wait for window",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "notAfter": {
            "description": "Window closes at (RFC 3339)",
            "type": "string"
          },
          "notBefore": {
            "description": "Window opens at (RFC 3339)",
            "type": "string"
          },
          "timezone": {
            "description": "IANA timezone, e.g. UTC",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "wait.window",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Hand a task to a human. UNSUPPORTED: no human-task queue exists yet (thin wrapper arrives in Phase 3); steps using it fail with UNSUPPORTED_CAPABILITY.",
      "displayName": "Human task",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {},
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": "Deferred \u2014 no human-task queue exists yet. The step refuses with UNSUPPORTED_CAPABILITY instead of pretending a human was tasked.",
      "supported": false,
      "type": "human.task",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    }
  ],
  "catalogueVersion": 2,
  "controlSteps": [
    {
      "description": "Pause the instance until a named signal is delivered (workflow.signal).",
      "displayName": "Wait for signal",
      "type": "wait.signal"
    },
    {
      "description": "Pause the instance on an owned timer (workflow.processTimers).",
      "displayName": "Wait for timer",
      "type": "wait.timer"
    },
    {
      "description": "Pause until inside a time window; a missed window fails closed and never executes late.",
      "displayName": "Wait for window",
      "type": "wait.window"
    }
  ],
  "expressionOperators": [
    {
      "description": "JSON equality of the field value and the given value.",
      "name": "equals",
      "symbol": "=="
    },
    {
      "description": "JSON inequality of the field value and the given value.",
      "name": "not_equals",
      "symbol": "!="
    },
    {
      "description": "The field value (string or array) contains the given value.",
      "name": "contains",
      "symbol": "contains"
    },
    {
      "description": "The field value is a member of the given array.",
      "name": "in",
      "symbol": "in"
    },
    {
      "description": "The field is present (and not null).",
      "name": "exists",
      "symbol": "exists"
    },
    {
      "description": "Numeric comparison: field value is greater than the given value.",
      "name": "greater_than",
      "symbol": ">"
    },
    {
      "description": "Numeric comparison: field value is greater than or equal to the given value.",
      "name": "greater_or_equal",
      "symbol": ">="
    },
    {
      "description": "Numeric comparison: field value is less than the given value.",
      "name": "less_than",
      "symbol": "<"
    },
    {
      "description": "Numeric comparison: field value is less than or equal to the given value.",
      "name": "less_or_equal",
      "symbol": "<="
    },
    {
      "description": "Regex, capped at 500 characters, no backtracking exploits",
      "name": "matches",
      "supported": false,
      "symbol": "matches"
    },
    {
      "description": "Compares current value to a stored previous value",
      "name": "changed",
      "supported": false,
      "symbol": "changed"
    }
  ],
  "format": "molecule-catalogue/2",
  "neverList": [
    {
      "reason": "A workflow must never approve a change; approvals are human decisions.",
      "type": "itsm.change.approve"
    },
    {
      "reason": "A workflow must never decide a change approval; approvals are human decisions.",
      "type": "itsm.change.decideApproval"
    },
    {
      "reason": "A workflow must never decide an approval; approvals are human decisions.",
      "type": "itsm.approval.decide"
    },
    {
      "reason": "A workflow must never verify its own execution.",
      "type": "itsm.change.verify"
    },
    {
      "reason": "A workflow must never record execution of a change.",
      "type": "itsm.change.recordExecution"
    },
    {
      "reason": "A workflow must never execute a change; execution runs under a human delegation.",
      "type": "itsm.change.execute"
    },
    {
      "reason": "A workflow must never read secrets.",
      "type": "aaa.secrets.read"
    },
    {
      "reason": "A workflow must never rotate secrets.",
      "type": "aaa.secrets.rotate"
    },
    {
      "reason": "A workflow must never read secret material.",
      "type": "secret.read"
    },
    {
      "reason": "A workflow must never read secret references as an action.",
      "type": "secret:reference:read"
    },
    {
      "reason": "A workflow must never manage secret references as an action.",
      "type": "secret:reference:manage"
    },
    {
      "reason": "A workflow must never apply AAA changes.",
      "type": "aaa.apply:request"
    },
    {
      "reason": "A workflow must never write AAA intents.",
      "type": "aaa.intent:write"
    }
  ],
  "notes": [
    "Phase 1 (Automation Studio, issue 26): the catalogue is Rust-owned data seeded in SQLite and served by workflow.catalog.get. The renderer must consume it, never duplicate it.",
    "Step outputs are not persisted as structured data in v1; outputSchema documents the completion detail text only.",
    "automation.render and human.task are listed with supported false; they fail with UNSUPPORTED_CAPABILITY at dispatch.",
    "No action simulates in v1; simulation arrives in Phase 4.",
    "Phase 2 (Automation Studio, issue 26): per-action idempotencySupport/reconciliationSupport (Gate 2); relay.job.submit declares \"none\"/\"none\" (NB-1 Option B); other actions omit both fields (absent = \"none\"). matches and changed operators are listed with supported false; they are refused at validation until v1.1 (G4-OD-1/G4-OD-3)."
  ],
  "relayCapabilities": [
    "inventory.collect",
    "config.fetch",
    "config.backup",
    "precheck.run"
  ],
  "triggerTypes": [
    {
      "description": "A registered Molecule event matching the definition trigger.",
      "supported": true,
      "type": "event"
    },
    {
      "description": "Explicit workflow.start RPC call.",
      "supported": true,
      "type": "manual"
    },
    {
      "note": "Interval schedules arrive in Phase 6; no cron in v1.",
      "supported": false,
      "type": "schedule"
    },
    {
      "note": "Webhooks are deferred from v1 (approved decision record).",
      "supported": false,
      "type": "webhook"
    }
  ]
}', '2026-12-05T00:00:00Z');

-- 11. workflow:recover permission (Admin role only; Phase 2 §12, OD-17).
-- D-11: seeded in v25 as inert seed data (no RPC enforces it until W2).
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'workflow:recover');

-- 12. New event types (Phase 2 §10; 5 rows — event_schemas 424 -> 429).
-- molecule.workflow.step_compensated already exists (Kafka expansion, v17),
-- so it is NOT re-seeded here. Emission is fail-closed on event_schemas.
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.node.uncertain', 1, 'molecule.workflow.node.uncertain/v1', 'Automation Studio Phase 2 (issue #26): node classified uncertain (Gate 2 §3.2)', '2026-12-05T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.node.reconciled', 1, 'molecule.workflow.node.reconciled/v1', 'Automation Studio Phase 2 (issue #26): reconciliation verdict applied to an uncertain node (Gate 2 §4)', '2026-12-05T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.compensation.started', 1, 'molecule.workflow.compensation.started/v1', 'Automation Studio Phase 2 (issue #26): post-terminal compensation started (Gate 1 doc B §6); distinct from molecule.workflow.compensation_started (v16, underscore)', '2026-12-05T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.compensation.completed', 1, 'molecule.workflow.compensation.completed/v1', 'Automation Studio Phase 2 (issue #26): post-terminal compensation completed (Gate 1 doc B §6); distinct from molecule.workflow.compensation_completed (v16, underscore)', '2026-12-05T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.recovered', 1, 'molecule.workflow.recovered/v1', 'Automation Studio Phase 2 (issue #26): recovery pass completed, carrying recovery_run_id (Gate 1 doc D §7)', '2026-12-05T00:00:00Z', NULL);
"#;

/// Automation Studio Phase 2 W8 (issue #26): migration v26 — one
/// event registration only (the W7 deviation: the B5 contract names
/// `molecule.workflow.compensation.unblocked` on the unblock
/// transition, but the type had no v1 row in `event_schemas` and
/// emission is fail-closed, so W7 recorded audit only). Registers
/// the type; W8 wires the emission in `maybe_unblock_compensation`
/// (same tx as the phase move + audit, OD-19). No table, no column,
/// no permission, no seed change. v23 stays reserved for issue #9.
pub const MIGRATION_V26_SQL: &str = r#"-- Automation Studio Phase 2 W8 (issue #26): migration v26 (compensation.unblocked registration — the W7 deviation).

-- 1. Register the B5 unblock event (contract matrix §6 steps 4–5):
-- a `failed` instance whose phase is `needs_intervention` (or
-- `running` with an uncertain compensation node) moves to `pending`
-- once no unresolved node remains. Emission is fail-closed on
-- event_schemas, so the type must exist before W8 can emit it.
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.workflow.compensation.unblocked', 1, 'molecule.workflow.compensation.unblocked/v1', 'Automation Studio Phase 2 (issue #26): compensation unblocked — last unresolved node resolved, phase needs_intervention/running -> pending (contract matrix §6 steps 4–5; W7 deviation, registered in W8)', '2026-12-06T00:00:00Z', NULL);
"#;

/// Self-update (issue #35): migration v27 — the durable update
/// operation record. One new table (`update_operations`) plus the
/// `update:admin` Admin-only grant. No event-type registration
/// (the update operation is audited through the audit hash chain
/// and the durable row, not the event stream — the update is a
/// control-plane operation, not a workflow event). No seed change.
/// v23 stays reserved for issue #9.
pub const MIGRATION_V27_SQL: &str = r#"-- Self-update (issue #35): migration v27 (durable update operation record).

-- 1. The update operation: one row per staged self-update
-- attempt, durable and recoverable across process crashes (Q7).
-- `state` is the lifecycle stage (requested / fetching /
-- verifying / building / preflight / maintenance / migrating /
-- validating / promoted / rolling_back / rolled_back / recovery /
-- failed / cancelled); the `*_result` columns are JSON result
-- records (or NULL while that stage has not run); `manifest_json`
-- is the release manifest (Q5) once classified. A backup is NOT
-- a general rollback mechanism (Q3) — `failure_reason` records
-- why an update stopped, and the rollback decision is recorded
-- in `activation_result`, never implied by the row's existence.
CREATE TABLE IF NOT EXISTS update_operations (
    operation_id TEXT PRIMARY KEY,
    state TEXT NOT NULL,
    requested_by TEXT NOT NULL,
    requested_at TEXT NOT NULL,
    remote_url TEXT NOT NULL,
    branch TEXT NOT NULL,
    previous_commit TEXT,
    candidate_commit TEXT,
    tag TEXT,
    verification_result TEXT,
    build_result TEXT,
    preflight_result TEXT,
    migration_result TEXT,
    handover_result TEXT,
    health_result TEXT,
    activation_result TEXT,
    failure_reason TEXT,
    manifest_json TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- 2. update:admin permission (Admin role only; issue #35, Q7).
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'update:admin');
"#;

/// Automation Studio Phase 2 W9 (issue #26, Gate 4): migration v28
/// — catalogue v3 seed (the 7 new v1 expression operators: not_in,
/// missing, is_empty, is_true, is_false, starts_with, ends_with;
/// matches and changed stay listed supported:false, deferred to
/// v1.1, G4-OD-1/G4-OD-3). Catalogue v2 rows are kept (the
/// catalogue is append-only by version). No table, no column, no
/// event-type registration, no permission, no seed change beyond the
/// catalogue. v23 stays reserved for issue #9.
pub const MIGRATION_V28_SQL: &str = r#"-- Automation Studio Phase 2 W9 (issue #26): migration v28 (catalogue v3 seed).

INSERT INTO workflow_catalogue(version, catalogue_json, created_at) VALUES (3, '{
  "actions": [
    {
      "category": "sla",
      "description": "Evaluate SLA targets for an entity. Params: entityType and entityId (default to the workflow aggregate). Requires itsm.sla:read.",
      "displayName": "Evaluate SLA",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "entityId": {
            "description": "Entity id; defaults to the workflow aggregate id",
            "type": "string"
          },
          "entityType": {
            "description": "Entity type, e.g. incident",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.sla:read"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "sla.evaluate",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "notification",
      "description": "Send notification events to recipients resolved from the triggering event payload. Params: to (recipient references), subjectRef (optional).",
      "displayName": "Send notification",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "subjectRef": {
            "description": "Subject reference; defaults to the trigger event id",
            "type": "string"
          },
          "to": {
            "description": "Recipient references resolved from payload paths",
            "items": {
              "type": "string"
            },
            "type": "array"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "notification.send",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Request approval for a change. Params: changeId (or the workflow change), policyFrom (optional). Requires itsm.change:write.",
      "displayName": "Request change approval",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          },
          "policyFrom": {
            "description": "Approval policy source path",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.change:write"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.requestApproval",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Schedule a change. Params: changeId (or the workflow change), plus the schedule fields the change API accepts. Requires itsm.change:write.",
      "displayName": "Schedule change",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.change:write"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.schedule",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Check a change for scheduling conflicts. Params: changeId (or the workflow change). Requires itsm.change:read.",
      "displayName": "Check change conflicts",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [
        "itsm.change:read"
      ],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.checkConflicts",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Start prechecks for a change under a human delegation. Params: changeId, checks (array of name and required). Requires a live delegation.",
      "displayName": "Start change precheck",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          },
          "checks": {
            "description": "Checks to run",
            "items": {
              "properties": {
                "name": {
                  "type": "string"
                },
                "required": {
                  "type": "boolean"
                }
              },
              "type": "object"
            },
            "type": "array"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": true,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.startPrecheck",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "change",
      "description": "Complete prechecks for a change under a human delegation. Params: changeId, resultsFrom (optional). Requires a live delegation.",
      "displayName": "Complete change precheck",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          },
          "resultsFrom": {
            "description": "Path to the precheck results",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": true,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "itsm.change.completePrecheck",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "automation",
      "description": "Render an automation template. UNSUPPORTED: no template renderer exists; steps using it fail with UNSUPPORTED_CAPABILITY.",
      "displayName": "Render automation",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {},
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": "Not supported \u2014 no template renderer exists. The step refuses with UNSUPPORTED_CAPABILITY rather than rendering nothing.",
      "supported": false,
      "type": "automation.render",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "relay",
      "description": "Submit a real Relay job for a change under a human delegation. Params: capability (required, one of inventory.collect, config.fetch, config.backup, precheck.run), changeId (or the workflow change). Targets come from the change steps at dispatch.",
      "displayName": "Submit relay job",
      "idempotencySupport": "none",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "capability": {
            "description": "Read-only Relay capability (required)",
            "enum": [
              "inventory.collect",
              "config.fetch",
              "config.backup",
              "precheck.run"
            ],
            "type": "string"
          },
          "changeId": {
            "description": "Change id; defaults to the workflow change",
            "type": "string"
          }
        },
        "required": [
          "capability"
        ],
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "reconciliationSupport": "none",
      "requiredPermissions": [],
      "requiresDelegation": true,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "relay.job.submit",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Pause the instance until a named signal is delivered. Params: signalName (required).",
      "displayName": "Wait for signal",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "signalName": {
            "description": "Signal name to wait for (required)",
            "type": "string"
          }
        },
        "required": [
          "signalName"
        ],
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "wait.signal",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Pause the instance on an owned timer until workflow.processTimers fires it. Params: none.",
      "displayName": "Wait for timer",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {},
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "wait.timer",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Pause until inside a time window. Params: timezone, notBefore, notAfter (RFC 3339). A missed window fails closed and never executes late.",
      "displayName": "Wait for window",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {
          "notAfter": {
            "description": "Window closes at (RFC 3339)",
            "type": "string"
          },
          "notBefore": {
            "description": "Window opens at (RFC 3339)",
            "type": "string"
          },
          "timezone": {
            "description": "IANA timezone, e.g. UTC",
            "type": "string"
          }
        },
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": null,
      "supported": true,
      "type": "wait.window",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    },
    {
      "category": "control",
      "description": "Hand a task to a human. UNSUPPORTED: no human-task queue exists yet (thin wrapper arrives in Phase 3); steps using it fail with UNSUPPORTED_CAPABILITY.",
      "displayName": "Human task",
      "inputSchema": {
        "additionalProperties": true,
        "properties": {},
        "type": "object"
      },
      "outputSchema": {
        "additionalProperties": true,
        "properties": {
          "detail": {
            "description": "Human-readable completion detail",
            "type": "string"
          }
        },
        "type": "object"
      },
      "requiredPermissions": [],
      "requiresDelegation": false,
      "simulation": {
        "note": "Simulation arrives in Phase 4; no action simulates in v1.",
        "supported": false
      },
      "supportNote": "Deferred \u2014 no human-task queue exists yet. The step refuses with UNSUPPORTED_CAPABILITY instead of pretending a human was tasked.",
      "supported": false,
      "type": "human.task",
      "version": "1.0.0",
      "versions": [
        "1.0.0"
      ]
    }
  ],
  "catalogueVersion": 3,
  "controlSteps": [
    {
      "description": "Pause the instance until a named signal is delivered (workflow.signal).",
      "displayName": "Wait for signal",
      "type": "wait.signal"
    },
    {
      "description": "Pause the instance on an owned timer (workflow.processTimers).",
      "displayName": "Wait for timer",
      "type": "wait.timer"
    },
    {
      "description": "Pause until inside a time window; a missed window fails closed and never executes late.",
      "displayName": "Wait for window",
      "type": "wait.window"
    }
  ],
  "expressionOperators": [
    {
      "description": "JSON equality of the field value and the given value.",
      "name": "equals",
      "symbol": "=="
    },
    {
      "description": "JSON inequality of the field value and the given value.",
      "name": "not_equals",
      "symbol": "!="
    },
    {
      "description": "The field value (string or array) contains the given value.",
      "name": "contains",
      "symbol": "contains"
    },
    {
      "description": "The field value is a member of the given array.",
      "name": "in",
      "symbol": "in"
    },
    {
      "description": "The field is present (and not null).",
      "name": "exists",
      "symbol": "exists"
    },
    {
      "description": "Numeric comparison: field value is greater than the given value.",
      "name": "greater_than",
      "symbol": ">"
    },
    {
      "description": "Numeric comparison: field value is greater than or equal to the given value.",
      "name": "greater_or_equal",
      "symbol": ">="
    },
    {
      "description": "Numeric comparison: field value is less than the given value.",
      "name": "less_than",
      "symbol": "<"
    },
    {
      "description": "Numeric comparison: field value is less than or equal to the given value.",
      "name": "less_or_equal",
      "symbol": "<="
    },
    {
      "description": "The field value is not a member of the given array.",
      "name": "not_in",
      "symbol": "not_in"
    },
    {
      "description": "The field path resolves to Null or does not exist.",
      "name": "missing",
      "symbol": "missing"
    },
    {
      "description": "The field value is an empty string or an empty array.",
      "name": "is_empty",
      "symbol": "is_empty"
    },
    {
      "description": "The field value is strictly boolean true.",
      "name": "is_true",
      "symbol": "is_true"
    },
    {
      "description": "The field value is strictly boolean false.",
      "name": "is_false",
      "symbol": "is_false"
    },
    {
      "description": "The field value (string) starts with the given prefix.",
      "name": "starts_with",
      "symbol": "starts_with"
    },
    {
      "description": "The field value (string) ends with the given suffix.",
      "name": "ends_with",
      "symbol": "ends_with"
    },
    {
      "description": "Regex, capped at 500 characters, no backtracking exploits",
      "name": "matches",
      "supported": false,
      "symbol": "matches"
    },
    {
      "description": "Compares current value to a stored previous value",
      "name": "changed",
      "supported": false,
      "symbol": "changed"
    }
  ],
  "format": "molecule-catalogue/3",
  "neverList": [
    {
      "reason": "A workflow must never approve a change; approvals are human decisions.",
      "type": "itsm.change.approve"
    },
    {
      "reason": "A workflow must never decide a change approval; approvals are human decisions.",
      "type": "itsm.change.decideApproval"
    },
    {
      "reason": "A workflow must never decide an approval; approvals are human decisions.",
      "type": "itsm.approval.decide"
    },
    {
      "reason": "A workflow must never verify its own execution.",
      "type": "itsm.change.verify"
    },
    {
      "reason": "A workflow must never record execution of a change.",
      "type": "itsm.change.recordExecution"
    },
    {
      "reason": "A workflow must never execute a change; execution runs under a human delegation.",
      "type": "itsm.change.execute"
    },
    {
      "reason": "A workflow must never read secrets.",
      "type": "aaa.secrets.read"
    },
    {
      "reason": "A workflow must never rotate secrets.",
      "type": "aaa.secrets.rotate"
    },
    {
      "reason": "A workflow must never read secret material.",
      "type": "secret.read"
    },
    {
      "reason": "A workflow must never read secret references as an action.",
      "type": "secret:reference:read"
    },
    {
      "reason": "A workflow must never manage secret references as an action.",
      "type": "secret:reference:manage"
    },
    {
      "reason": "A workflow must never apply AAA changes.",
      "type": "aaa.apply:request"
    },
    {
      "reason": "A workflow must never write AAA intents.",
      "type": "aaa.intent:write"
    }
  ],
  "notes": [
    "Phase 1 (Automation Studio, issue 26): the catalogue is Rust-owned data seeded in SQLite and served by workflow.catalog.get. The renderer must consume it, never duplicate it.",
    "Step outputs are not persisted as structured data in v1; outputSchema documents the completion detail text only.",
    "automation.render and human.task are listed with supported false; they fail with UNSUPPORTED_CAPABILITY at dispatch.",
    "No action simulates in v1; simulation arrives in Phase 4.",
    "Phase 2 (Automation Studio, issue 26): per-action idempotencySupport/reconciliationSupport (Gate 2); relay.job.submit declares \"none\"/\"none\" (NB-1 Option B); other actions omit both fields (absent = \"none\"). matches and changed operators are listed with supported false; they are refused at validation until v1.1 (G4-OD-1/G4-OD-3).",
    "Phase 2 W9 (Automation Studio, issue 26): seven new v1 expression operators (not_in, missing, is_empty, is_true, is_false, starts_with, ends_with, Gate 4 section 2.2); matches and changed stay listed supported:false, deferred to v1.1 (G4-OD-1/G4-OD-3)."
  ],
  "relayCapabilities": [
    "inventory.collect",
    "config.fetch",
    "config.backup",
    "precheck.run"
  ],
  "triggerTypes": [
    {
      "description": "A registered Molecule event matching the definition trigger.",
      "supported": true,
      "type": "event"
    },
    {
      "description": "Explicit workflow.start RPC call.",
      "supported": true,
      "type": "manual"
    },
    {
      "note": "Interval schedules arrive in Phase 6; no cron in v1.",
      "supported": false,
      "type": "schedule"
    },
    {
      "note": "Webhooks are deferred from v1 (approved decision record).",
      "supported": false,
      "type": "webhook"
    }
  ]
}', '2026-12-06T00:00:00Z');
"#;

/// Vault Phase 1 (issue #36, plan v0.22): migration v29 — envelope
/// encryption schema. `secrets` becomes the logical record (the old
/// single-DEK ciphertext is preserved in `legacy_value_enc` until
/// the engine, after key load, re-wraps it into a version-1
/// envelope row in one transaction and clears the legacy column);
/// new tables for versions, bindings, KEK registry/rotations,
/// creation-seq counter, audit attempts/pending outcomes/state/
/// aggregates/aggregate events/failure replay, key imports, leases,
/// binding-migration progress, checkpoints and vault config.
/// Permissions vault:admin / vault:use (Admin only). Event registry
/// 430 -> 436. v23 stays reserved for issue #9.
pub const MIGRATION_V29_SQL: &str = r#"-- Vault Phase 1 (issue #36): migration v29.

-- 1. secrets becomes the logical record. legacy_value_enc holds
-- the pre-vault single-DEK ciphertext until the startup envelope
-- conversion re-wraps it (engine-side, needs key material); it is
-- cleared in the same transaction that creates version 1.
CREATE TABLE secrets_v29 (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL DEFAULT 'generic',
    reference TEXT NOT NULL DEFAULT '',
    legacy_value_enc TEXT,
    current_version_id TEXT,
    status TEXT NOT NULL DEFAULT 'active',
    revocation_generation INTEGER NOT NULL DEFAULT 0,
    expires_at TEXT,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
INSERT INTO secrets_v29(id, name, kind, reference, legacy_value_enc, created_by, created_at, updated_at)
    SELECT id, name, kind, reference, value_enc, created_by, created_at, updated_at FROM secrets;
DROP TABLE secrets;
ALTER TABLE secrets_v29 RENAME TO secrets;

-- 2. Per-version envelope records (plan §3.1/§3.6). Material
-- nullability CHECK expresses the permitted stable combinations.
CREATE TABLE secret_versions (
    secret_version_id TEXT PRIMARY KEY,
    secret_id TEXT NOT NULL REFERENCES secrets(id),
    version_no INTEGER NOT NULL,
    secret_dek_id TEXT NOT NULL,
    wrapped_dek TEXT,
    kek_version INTEGER NOT NULL,
    cipher_suite_version INTEGER NOT NULL DEFAULT 1,
    value_enc TEXT,
    status TEXT NOT NULL DEFAULT 'active',
    created_at TEXT NOT NULL,
    expires_at TEXT,
    grace_until TEXT,
    destroyed_at TEXT,
    destruction_event_id TEXT,
    destruction_initiated_at TEXT,
    destruction_reason TEXT,
    destruction_actor TEXT,
    creation_seq INTEGER NOT NULL,
    created_during_rotation_generation INTEGER,
    UNIQUE(secret_id, version_no),
    CHECK (
        (status IN ('active','superseded','revoked','expired')
            AND wrapped_dek IS NOT NULL AND value_enc IS NOT NULL AND destroyed_at IS NULL)
        OR (status = 'destroying' AND destroyed_at IS NULL)
        OR (status = 'destroyed'
            AND wrapped_dek IS NULL AND value_enc IS NULL AND destroyed_at IS NOT NULL)
    )
);
CREATE INDEX idx_secret_versions_secret ON secret_versions(secret_id, version_no);
CREATE INDEX idx_secret_versions_kek ON secret_versions(kek_version) WHERE wrapped_dek IS NOT NULL;

-- 3. Consumer bindings (plan §3.3).
CREATE TABLE secret_bindings (
    id TEXT PRIMARY KEY,
    secret_id TEXT NOT NULL REFERENCES secrets(id),
    consumer_type TEXT NOT NULL,
    consumer_id TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    migration_run_id TEXT,
    UNIQUE(secret_id, consumer_type, consumer_id)
);
CREATE TABLE vault_binding_migration (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    run_id TEXT,
    state TEXT NOT NULL DEFAULT 'not_started',
    enforcement INTEGER NOT NULL DEFAULT 0,
    report TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT ''
);
INSERT INTO vault_binding_migration(id, state) VALUES (1, 'not_started');
CREATE TABLE vault_binding_migration_progress (
    consumer_type TEXT NOT NULL,
    consumer_id TEXT NOT NULL,
    secret_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    migrated_at TEXT NOT NULL,
    PRIMARY KEY (consumer_type, consumer_id)
);

-- 4. KEK registry + rotations (plan §3.2).
CREATE TABLE kek_versions (
    kek_version INTEGER PRIMARY KEY,
    created_at TEXT NOT NULL,
    state TEXT NOT NULL,
    storage TEXT NOT NULL
);
CREATE TABLE kek_rotations (
    rotation_id TEXT PRIMARY KEY,
    rotation_generation INTEGER NOT NULL UNIQUE,
    old_kek_version INTEGER NOT NULL,
    new_kek_version INTEGER NOT NULL,
    phase TEXT NOT NULL,
    active_switch_at TEXT,
    watermark INTEGER,
    retirement_state TEXT NOT NULL DEFAULT 'not_started',
    retirement_started_at TEXT,
    retirement_verified_at TEXT,
    gate_stall_count INTEGER NOT NULL DEFAULT 0,
    created_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    closed_at TEXT
);

-- 5. Creation-sequence counter (plan §3.2).
CREATE TABLE vault_counters (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    secret_version_seq INTEGER NOT NULL DEFAULT 0
);
INSERT INTO vault_counters(id, secret_version_seq) VALUES (1, 0);

-- 6. Audit: individual attempts/outcomes, pending outcomes, state,
-- aggregates + aggregate events, failure replay (plan §3.4).
CREATE TABLE vault_audit_attempts (
    attempt_id TEXT PRIMARY KEY,
    principal TEXT NOT NULL,
    secret_id TEXT,
    secret_version_id TEXT,
    consumer_type TEXT NOT NULL,
    consumer_id TEXT NOT NULL,
    binding_outcome TEXT NOT NULL,
    authorization_result TEXT NOT NULL,
    attempted_at TEXT NOT NULL,
    outcome TEXT,
    outcome_at TEXT,
    outcome_note TEXT NOT NULL DEFAULT ''
);
CREATE TABLE vault_pending_outcomes (
    attempt_id TEXT PRIMARY KEY,
    secret_id TEXT,
    secret_version_id TEXT,
    consumer_type TEXT NOT NULL,
    consumer_id TEXT NOT NULL,
    release_confirmed INTEGER NOT NULL DEFAULT 1,
    failure_count INTEGER NOT NULL DEFAULT 0,
    first_failure_at TEXT NOT NULL,
    last_failure_at TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending'
);
CREATE TABLE vault_audit_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    mode TEXT NOT NULL DEFAULT 'normal',
    entered_at TEXT,
    reason TEXT,
    consecutive_outcome_failures INTEGER NOT NULL DEFAULT 0,
    consecutive_audit_write_failures INTEGER NOT NULL DEFAULT 0,
    pending_backlog_count INTEGER NOT NULL DEFAULT 0,
    last_probe_at TEXT,
    last_probe_ok INTEGER,
    audit_state_seq INTEGER NOT NULL DEFAULT 0
);
INSERT INTO vault_audit_state(id) VALUES (1);
CREATE TABLE vault_audit_aggregate_events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    principal TEXT NOT NULL,
    consumer_scope TEXT NOT NULL,
    failure_category TEXT NOT NULL,
    window_start TEXT NOT NULL,
    window_end TEXT NOT NULL,
    attempt_id TEXT NOT NULL,
    attempted_at TEXT NOT NULL,
    stage INTEGER NOT NULL,
    secret_id TEXT,
    secret_version_id TEXT,
    consumer TEXT,
    binding_outcome TEXT,
    authorization_result TEXT,
    outcome_class TEXT,
    prev_hash TEXT NOT NULL,
    hash TEXT NOT NULL,
    auth_tag TEXT NOT NULL,
    tag_kek_version INTEGER NOT NULL
);
CREATE INDEX idx_vault_agg_attempt ON vault_audit_aggregate_events(attempt_id);
CREATE INDEX idx_vault_agg_window ON vault_audit_aggregate_events(principal, consumer_scope, failure_category, window_start);
CREATE TABLE vault_audit_aggregates (
    principal TEXT NOT NULL,
    consumer_scope TEXT NOT NULL,
    failure_category TEXT NOT NULL,
    window_start TEXT NOT NULL,
    window_end TEXT NOT NULL,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    first_at TEXT,
    last_at TEXT,
    lockout_triggered INTEGER NOT NULL DEFAULT 0,
    finalized INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (principal, consumer_scope, failure_category, window_start)
);
CREATE TABLE vault_audit_failure_replay (
    entry_id TEXT PRIMARY KEY,
    failed_at TEXT NOT NULL,
    replayed_at TEXT NOT NULL,
    global_seq INTEGER,
    disposition TEXT NOT NULL
);
CREATE TABLE vault_chain_checkpoints (
    checkpoint_id INTEGER NOT NULL,
    chain TEXT NOT NULL,
    head_hash TEXT NOT NULL,
    event_count INTEGER NOT NULL,
    window_start TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    prev_checkpoint_hash TEXT NOT NULL,
    hash TEXT NOT NULL,
    PRIMARY KEY (chain, checkpoint_id)
);

-- 7. Key imports (plan §3.7), leases (plan §3.10), config.
CREATE TABLE vault_key_imports (
    import_id TEXT PRIMARY KEY,
    format_version INTEGER NOT NULL,
    kek_version_ids TEXT NOT NULL,
    state TEXT NOT NULL,
    progress_json TEXT NOT NULL DEFAULT '{}',
    started_at TEXT NOT NULL,
    completed_at TEXT
);
CREATE TABLE vault_leases (
    lease_id TEXT PRIMARY KEY,
    secret_id TEXT NOT NULL,
    secret_version_id TEXT NOT NULL,
    revocation_generation INTEGER NOT NULL,
    consumer_type TEXT NOT NULL,
    consumer_id TEXT NOT NULL,
    job_id TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL DEFAULT 'active',
    issued_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    terminal_at TEXT
);
CREATE TABLE vault_config (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- 7b. Workflow NEVER-list: every authoritative copy gains the
-- vault entries (plan D5). The catalogue row is updated in place
-- as a security correction; catalogue version stays v3.
UPDATE workflow_catalogue SET catalogue_json = json_insert(
  json_insert(
    json_insert(
      json_insert(
        json_insert(
          json_insert(catalogue_json, '$.neverList[#]', json('{"type":"vault:admin","reason":"A workflow must never hold vault:admin; secret resolution is the narrow Rust-owned dispatch path only."}')),
          '$.neverList[#]', json('{"type":"vault:use","reason":"A workflow must never hold vault:use; secret resolution is the narrow Rust-owned dispatch path only."}')),
        '$.neverList[#]', json('{"type":"vault.secrets.create","reason":"A workflow must never create secrets."}')),
      '$.neverList[#]', json('{"type":"vault.secrets.rotate","reason":"A workflow must never rotate secrets."}')),
    '$.neverList[#]', json('{"type":"vault.secrets.delete","reason":"A workflow must never delete secrets."}')),
  '$.neverList[#]', json('{"type":"vault.testSecret","reason":"A workflow must never test secrets."}'))
WHERE version = (SELECT MAX(version) FROM workflow_catalogue);

-- 8. Permissions: vault:admin + vault:use, Admin only (plan §3.3).
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'vault:admin');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'vault:use');

-- 9. Event registry: vault/security additions (metadata only).
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.secret_used', 1, 'molecule.security.secret_used/v1', 'vault plan §3.4', '2026-12-07T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.secret_bind', 1, 'molecule.security.secret_bind/v1', 'vault plan §3.4', '2026-12-07T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.secret_unbind', 1, 'molecule.security.secret_unbind/v1', 'vault plan §3.4', '2026-12-07T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.secret_revoked', 1, 'molecule.security.secret_revoked/v1', 'vault plan §3.6', '2026-12-07T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.vault_kek_rotated', 1, 'molecule.security.vault_kek_rotated/v1', 'vault plan §3.4', '2026-12-07T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.security.vault_degraded', 1, 'molecule.security.vault_degraded/v1', 'vault plan §3.4', '2026-12-07T00:00:00Z', NULL);
"#;

/// Verification loop (#1 Step 18 verify.run + #22 attachment index,
/// plan §4 V1, D-V11..D-V14): migration v30. Post/final verdict
/// linkage + structured failure reason + rollback lifecycle on the
/// change; parent/mode/dimension/auth-context/template-pin columns
/// on check_runs; per-check soak scheduling on check_results; the
/// bounded (24 h) durable authorization-context table; the rollback
/// record table (monolithic, per-device outcomes); and the
/// workflow_check_attachments index (the workflow definition
/// version stays authoritative for execution — D-07). No new event
/// types (verification_failed / rollback_offered /
/// rollback_executed were registered in v19) and no new permission.
pub const MIGRATION_V30_SQL: &str = r#"-- Verification loop (#1/#22): migration v30.
ALTER TABLE itsm_changes ADD COLUMN check_post_verdict TEXT;
ALTER TABLE itsm_changes ADD COLUMN check_post_run_id TEXT;
ALTER TABLE itsm_changes ADD COLUMN check_final_verdict TEXT;
ALTER TABLE itsm_changes ADD COLUMN check_final_run_id TEXT;
ALTER TABLE itsm_changes ADD COLUMN verification_failure_reason TEXT;
ALTER TABLE itsm_changes ADD COLUMN rollback_lifecycle_state TEXT;
ALTER TABLE itsm_changes ADD COLUMN rollback_offered_at TEXT;
ALTER TABLE itsm_changes ADD COLUMN rollback_authorized_by TEXT;
ALTER TABLE itsm_changes ADD COLUMN rollback_authorized_at TEXT;
ALTER TABLE itsm_changes ADD COLUMN rollback_delegation_id TEXT;
ALTER TABLE itsm_changes ADD COLUMN rollback_executed_at TEXT;
ALTER TABLE itsm_changes ADD COLUMN rollback_verified_at TEXT;
ALTER TABLE itsm_changes ADD COLUMN rollback_outcome TEXT;
ALTER TABLE itsm_changes ADD COLUMN rollback_targets_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE itsm_changes ADD COLUMN rollback_per_device_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE itsm_changes ADD COLUMN rollback_verification_run_id TEXT;
ALTER TABLE check_runs ADD COLUMN parent_run_id TEXT;
ALTER TABLE check_runs ADD COLUMN template_versions_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE check_runs ADD COLUMN mode TEXT;
ALTER TABLE check_runs ADD COLUMN config_dimension_state TEXT;
ALTER TABLE check_runs ADD COLUMN operational_dimension_state TEXT;
ALTER TABLE check_runs ADD COLUMN auth_context_id TEXT;
ALTER TABLE check_runs ADD COLUMN pre_run_id TEXT;
ALTER TABLE check_runs ADD COLUMN target_ci_ids_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE check_runs ADD COLUMN parameters_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE check_runs ADD COLUMN verification_failure_reason TEXT;
ALTER TABLE check_results ADD COLUMN soak_due_at TEXT;
ALTER TABLE check_results ADD COLUMN soak_run_id TEXT;
ALTER TABLE check_results ADD COLUMN dimension TEXT;
ALTER TABLE check_results ADD COLUMN soak_state TEXT;
ALTER TABLE check_results ADD COLUMN soak_lease_owner TEXT;
ALTER TABLE check_results ADD COLUMN soak_lease_expires_at TEXT;
ALTER TABLE check_results ADD COLUMN soak_attempts INTEGER NOT NULL DEFAULT 0;
CREATE INDEX idx_check_results_soak_due ON check_results(soak_state, soak_due_at);
CREATE INDEX idx_check_runs_parent ON check_runs(parent_run_id, phase);
CREATE TABLE check_auth_contexts (
    id TEXT PRIMARY KEY,
    run_id TEXT,
    change_id TEXT,
    pack_id TEXT NOT NULL,
    pack_version INTEGER NOT NULL,
    operation TEXT NOT NULL,
    delegation_id TEXT,
    authorizing_identity TEXT NOT NULL,
    target_ci_ids_json TEXT NOT NULL DEFAULT '[]',
    scope_json TEXT NOT NULL DEFAULT '{}',
    state TEXT NOT NULL DEFAULT 'active',
    issued_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    revoked_at TEXT,
    revoked_reason TEXT
);
CREATE INDEX idx_check_auth_contexts_change ON check_auth_contexts(change_id, state);
CREATE TABLE check_rollbacks (
    id TEXT PRIMARY KEY,
    change_id TEXT NOT NULL,
    state TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT 'Restore pre-change configuration',
    targets_json TEXT NOT NULL DEFAULT '[]',
    per_device_json TEXT NOT NULL DEFAULT '[]',
    backup_ref TEXT,
    delegation_id TEXT,
    authorized_by TEXT,
    authorized_at TEXT,
    offered_at TEXT,
    executed_at TEXT,
    verified_at TEXT,
    verification_run_id TEXT,
    outcome TEXT,
    failure_reason TEXT,
    auto INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX idx_check_rollbacks_change ON check_rollbacks(change_id, created_at);
CREATE TABLE workflow_check_attachments (
    id TEXT PRIMARY KEY,
    workflow_definition_id TEXT NOT NULL,
    workflow_definition_version INTEGER NOT NULL,
    pack_id TEXT NOT NULL,
    pack_version INTEGER NOT NULL,
    phase TEXT NOT NULL CHECK (phase IN ('pre', 'post')),
    step_key TEXT NOT NULL,
    attached_by TEXT NOT NULL,
    attached_at TEXT NOT NULL,
    UNIQUE (workflow_definition_id, workflow_definition_version, phase, step_key)
);
CREATE INDEX idx_workflow_check_attachments_def ON workflow_check_attachments(workflow_definition_id, workflow_definition_version);
CREATE INDEX idx_workflow_check_attachments_pack ON workflow_check_attachments(pack_id, pack_version);

-- Catalogue v4 (verify loop #22/#1, D-V3): derived from the current
-- catalogue row (v3, incl. the v29 vault NEVER-list correction) so
-- historical rows stay byte-identical (append-only by version).
-- Adds the two checks step actions (13 -> 15), verify.run to
-- relayCapabilities and to the relay.job.submit capability enum
-- (actions[8] in the v3 seed order), and bumps format/version.
INSERT INTO workflow_catalogue(version, catalogue_json, created_at)
SELECT 4,
  json_set(
    json_insert(catalogue_json,
      '$.actions[#]', json('{"category":"checks","description":"Dispatch a check pack pre phase and gate on the verdict recorded by the checks engine (request-and-observe only, D-V3: the workflow never writes verification state). Params: packId, packVersion, targetCiIds, changeId (or the workflow change), parameters. Runs as the delegated executor; requires checks:manage.","displayName":"Run pre-check pack","idempotencySupport":"none","inputSchema":{"additionalProperties":true,"properties":{"changeId":{"description":"Change id; defaults to the workflow change","type":"string"},"packId":{"description":"Check pack id (pinned with packVersion; never silently switched)","type":"string"},"packVersion":{"description":"Pinned published pack version","type":"integer"},"parameters":{"description":"Pack parameter values","type":"object"},"pollIntervalSeconds":{"description":"Poll interval while waiting for the final verdict (5-3600)","type":"integer"},"targetCiId":{"description":"Single target CI id","type":"string"},"targetCiIds":{"description":"Target CI ids (1-20)","items":{"type":"string"},"type":"array"}},"required":["packId"],"type":"object"},"outputSchema":{"additionalProperties":true,"properties":{"detail":{"description":"Human-readable completion detail","type":"string"},"finalVerdict":{"description":"Authoritative final verdict recorded by the checks engine (pass, fail, unevaluated); null while a required soak is pending","type":["string","null"]},"runId":{"description":"Check run id recorded by the checks engine","type":"string"}},"type":"object"},"reconciliationSupport":"none","requiredPermissions":["checks:manage"],"requiresDelegation":true,"simulation":{"note":"Simulation arrives in Phase 4; no action simulates in v1.","supported":false},"supportNote":null,"supported":true,"type":"checks.precheck.run","version":"1.0.0","versions":["1.0.0"]}'),
      '$.actions[#]', json('{"category":"checks","description":"Dispatch a check pack post phase (verify.run) and gate on the authoritative final verdict recorded by the checks engine, waiting for required soaks (request-and-observe only, D-V3: the workflow never writes verification state and never calls itsm.change.verify). Params: packId, packVersion, targetCiIds, mode (change-linked with changeId, or device-health without a change), parameters. Change-linked runs as the delegated executor (checks:read plus change execution authorization); device-health dispatches as system:workflow with checks:read.","displayName":"Verify with check pack","idempotencySupport":"none","inputSchema":{"additionalProperties":true,"properties":{"changeId":{"description":"Change id; defaults to the workflow change","type":"string"},"mode":{"description":"change-linked (requires a change) or device-health (must not name a change)","enum":["change-linked","device-health"],"type":"string"},"packId":{"description":"Check pack id (pinned with packVersion; never silently switched)","type":"string"},"packVersion":{"description":"Pinned published pack version","type":"integer"},"parameters":{"description":"Pack parameter values","type":"object"},"pollIntervalSeconds":{"description":"Poll interval while waiting for the final verdict (5-3600)","type":"integer"},"targetCiId":{"description":"Single target CI id","type":"string"},"targetCiIds":{"description":"Target CI ids (1-20)","items":{"type":"string"},"type":"array"}},"required":["packId"],"type":"object"},"outputSchema":{"additionalProperties":true,"properties":{"detail":{"description":"Human-readable completion detail","type":"string"},"finalVerdict":{"description":"Authoritative final verdict recorded by the checks engine (pass, fail, unevaluated); null while a required soak is pending","type":["string","null"]},"runId":{"description":"Check run id recorded by the checks engine","type":"string"}},"type":"object"},"reconciliationSupport":"none","requiredPermissions":["checks:read"],"requiresDelegation":true,"simulation":{"note":"Simulation arrives in Phase 4; no action simulates in v1.","supported":false},"supportNote":null,"supported":true,"type":"checks.verify.run","version":"1.0.0","versions":["1.0.0"]}'),
      '$.relayCapabilities[#]', 'verify.run',
      '$.actions[8].inputSchema.properties.capability.enum[#]', 'verify.run',
      '$.notes[#]', 'Verify loop (issues 22 and 1, D-V3): checks.precheck.run and checks.verify.run steps dispatch a check-pack run and gate on the final verdict recorded by the checks engine (request-and-observe only; itsm.change.verify stays on the NEVER list). verify.run joins relayCapabilities.'),
    '$.catalogueVersion', 4,
    '$.format', 'molecule-catalogue/4',
    '$.actions[8].description', 'Submit a real Relay job for a change under a human delegation. Params: capability (required, one of inventory.collect, config.fetch, config.backup, precheck.run, verify.run), changeId (or the workflow change). Targets come from the change steps at dispatch.'),
  '2026-12-07T00:00:00Z'
FROM workflow_catalogue
WHERE version = (SELECT MAX(version) FROM workflow_catalogue);
"#;

/// All migrations, in application order. Append new versions here; never
/// reorder, renumber, or edit an applied entry.
pub const MIGRATION_V31_SQL: &str = r#"-- Inventory minimal (#30): additive only.
CREATE TABLE inventory_items(id TEXT PRIMARY KEY,kind TEXT NOT NULL,name TEXT NOT NULL,site TEXT,declared_json TEXT NOT NULL DEFAULT '{}',observed_json TEXT NOT NULL DEFAULT '{}',created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX idx_inventory_kind ON inventory_items(kind);
CREATE TABLE inventory_external_mappings(id TEXT PRIMARY KEY,item_id TEXT NOT NULL REFERENCES inventory_items(id) ON DELETE CASCADE,system TEXT NOT NULL,external_id TEXT NOT NULL,created_at TEXT NOT NULL,UNIQUE(system,external_id));
CREATE TABLE inventory_projection_targets(id TEXT PRIMARY KEY,item_id TEXT NOT NULL REFERENCES inventory_items(id) ON DELETE CASCADE,system TEXT NOT NULL,target_ref TEXT NOT NULL,status TEXT NOT NULL DEFAULT 'pending',created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
INSERT INTO workflow_catalogue(version, catalogue_json, created_at) SELECT 5, json_set(json_insert(catalogue_json,
      '$.actions[#]', json('{"category":"inventory","description":"Typed step-I/O (#30): get one inventory item by id.","displayName":"Get inventory device","idempotencySupport":"none","inputSchema":{"type":"object","required":["id"],"additionalProperties":false,"properties":{"id":{"type":"string","format":"uuid"}}},"outputSchema":{"type":"object","required":["id","kind","name"],"additionalProperties":true,"properties":{"id":{"type":"string","format":"uuid"},"kind":{"type":"string"},"name":{"type":"string"}}},"reconciliationSupport":"none","requiredPermissions":["itsm.cmdb:read"],"requiresDelegation":false,"simulation":{"note":"Simulation does not execute inventory actions.","supported":false},"supportNote":null,"supported":true,"type":"inventory.device.get","version":"1.0.0","versions":["1.0.0"]}'),
      '$.actions[#]', json('{"category":"inventory","description":"Typed step-I/O (#30): cursor list, engine max 200.","displayName":"List inventory devices","idempotencySupport":"none","inputSchema":{"type":"object","additionalProperties":false,"properties":{"limit":{"type":"integer"},"cursor":{"type":"string"}}},"outputSchema":{"type":"object","required":["items"],"additionalProperties":true,"properties":{"items":{"type":"array","items":{"type":"object","required":["id","kind","name"],"additionalProperties":true,"properties":{"id":{"type":"string","format":"uuid"},"kind":{"type":"string"},"name":{"type":"string"}}}}}},"reconciliationSupport":"none","requiredPermissions":["itsm.cmdb:read"],"requiresDelegation":false,"simulation":{"note":"Simulation does not execute inventory actions.","supported":false},"supportNote":null,"supported":true,"type":"inventory.device.list","version":"1.0.0","versions":["1.0.0"]}'),
      '$.actions[#]', json('{"category":"inventory","description":"Typed step-I/O (#30): only write action; sets observed state.","displayName":"Observe inventory device","idempotencySupport":"none","inputSchema":{"type":"object","required":["id","observed"],"additionalProperties":false,"properties":{"id":{"type":"string","format":"uuid"},"observed":{"type":"object"}}},"outputSchema":{"type":"object","required":["id","kind","name"],"additionalProperties":true,"properties":{"id":{"type":"string","format":"uuid"},"kind":{"type":"string"},"name":{"type":"string"}}},"reconciliationSupport":"none","requiredPermissions":["itsm.cmdb:write"],"requiresDelegation":false,"simulation":{"note":"Simulation does not execute inventory actions.","supported":false},"supportNote":null,"supported":true,"type":"inventory.device.observe","version":"1.0.0","versions":["1.0.0"]}'),
      '$.notes[#]', 'Inventory (#30): inventory.device.get/list/observe with typed step-I/O enforced at dispatch (OUTPUT_SCHEMA_VIOLATION).'),
    '$.catalogueVersion', 5,
    '$.format', 'molecule-catalogue/5'),
  '2026-12-08T00:00:00Z'
FROM workflow_catalogue WHERE version = (SELECT MAX(version) FROM workflow_catalogue);
"#;
/// SLA P0 (#58): pin the policy/calendar baseline an evaluation was
/// created under (policy + calendar version, target, warning, pause
/// behaviour, calendar snapshot) so later policy/calendar edits do
/// not silently rebaseline live records — rebaseline is explicit.
/// Records gain the persisted pause start/source and the last SLA
/// evaluation status, so "no policy applies" is an engine verdict,
/// not a renderer guess from a null policy id.
pub const MIGRATION_V32_SQL: &str = r#"
ALTER TABLE itsm_sla_evaluations ADD COLUMN policy_version INTEGER;
ALTER TABLE itsm_sla_evaluations ADD COLUMN calendar_id TEXT;
ALTER TABLE itsm_sla_evaluations ADD COLUMN calendar_version INTEGER;
ALTER TABLE itsm_sla_evaluations ADD COLUMN target_minutes INTEGER;
ALTER TABLE itsm_sla_evaluations ADD COLUMN warning_percent INTEGER;
ALTER TABLE itsm_sla_evaluations ADD COLUMN pause_on_pending_requester INTEGER;
ALTER TABLE itsm_sla_evaluations ADD COLUMN calendar_snapshot_json TEXT;
ALTER TABLE itsm_incidents ADD COLUMN sla_pause_started_at TEXT;
ALTER TABLE itsm_incidents ADD COLUMN sla_pause_source TEXT;
ALTER TABLE itsm_incidents ADD COLUMN sla_status TEXT;
ALTER TABLE itsm_incidents ADD COLUMN sla_evaluated_at TEXT;
ALTER TABLE itsm_requests ADD COLUMN sla_pause_started_at TEXT;
ALTER TABLE itsm_requests ADD COLUMN sla_pause_source TEXT;
ALTER TABLE itsm_requests ADD COLUMN sla_status TEXT;
ALTER TABLE itsm_requests ADD COLUMN sla_evaluated_at TEXT;
"#;
pub const MIGRATION_V33_SQL: &str = r#"
ALTER TABLE itsm_approvals ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE itsm_change_approvals ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
"#;

/// Qapp v1 (#31): versioned pure-Python analysis definitions,
/// immutable published versions, run records with input/snapshot
/// hashes, qapp permissions, qapp events, catalogue v6 adding the
/// propose-only `qapp.run` workflow action (simulation never
/// executes Python) and NEVER entries for definition mutation /
/// apply (a workflow can never author, publish, or apply a Qapp).
pub const MIGRATION_V34_SQL: &str = r#"
CREATE TABLE qapp_definitions(id TEXT PRIMARY KEY,slug TEXT NOT NULL UNIQUE,name TEXT NOT NULL,description TEXT NOT NULL DEFAULT '',owner TEXT NOT NULL,lifecycle TEXT NOT NULL DEFAULT 'draft' CHECK(lifecycle IN ('draft','published','deprecated')),current_version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE qapp_definition_versions(definition_id TEXT NOT NULL REFERENCES qapp_definitions(id),version INTEGER NOT NULL,source_text TEXT NOT NULL,source_sha256 TEXT NOT NULL,input_schema_json TEXT NOT NULL,output_schema_json TEXT NOT NULL,inventory_reads_json TEXT NOT NULL DEFAULT '[]',output_kind TEXT NOT NULL DEFAULT 'analysis' CHECK(output_kind IN ('analysis','proposedChangeSet')),timeout_seconds INTEGER NOT NULL DEFAULT 30,author TEXT NOT NULL,published_at TEXT,change_note TEXT NOT NULL DEFAULT '',created_at TEXT NOT NULL,PRIMARY KEY(definition_id,version));
CREATE TABLE qapp_runs(id TEXT PRIMARY KEY,definition_id TEXT NOT NULL REFERENCES qapp_definitions(id),version INTEGER NOT NULL,source_sha256 TEXT NOT NULL,input_sha256 TEXT NOT NULL,inventory_snapshot_sha256 TEXT,output_json TEXT,status TEXT NOT NULL CHECK(status IN ('completed','failed')),error_code TEXT,error_message TEXT,actor TEXT NOT NULL,origin TEXT NOT NULL,workflow_instance_id TEXT,workflow_step_key TEXT,started_at TEXT NOT NULL,finished_at TEXT NOT NULL,duration_ms INTEGER NOT NULL DEFAULT 0);
CREATE INDEX idx_qapp_runs_definition ON qapp_runs(definition_id,started_at);
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'qapp:read');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'qapp:author');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'qapp:run');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Admin', 'qapp:admin');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Network Engineer-Operator', 'qapp:read');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Network Engineer-Operator', 'qapp:run');
INSERT OR IGNORE INTO role_permissions(role, permission) VALUES ('Read-Only', 'qapp:read');
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.qapp.definition_published', 1, 'molecule.qapp.definition_published/v1', 'qapp #31', '2026-12-09T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.qapp.run_completed', 1, 'molecule.qapp.run_completed/v1', 'qapp #31', '2026-12-09T00:00:00Z', NULL);
INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, compatibility, created_at, superseded_by) VALUES ('molecule.qapp.run_failed', 1, 'molecule.qapp.run_failed/v1', 'qapp #31', '2026-12-09T00:00:00Z', NULL);
INSERT INTO workflow_catalogue(version, catalogue_json, created_at) SELECT 6, json_set(json_insert(catalogue_json,
      '$.actions[#]', json('{"category":"qapp","description":"Run a pinned published Qapp version (#31): pure Python analysis in a Linux namespace sandbox over frozen input plus an engine-built deny-by-default inventory projection. Propose-only output, validated in Rust; $secretRef refused; never writes, never applies.","displayName":"Run Qapp","idempotencySupport":"none","inputSchema":{"type":"object","required":["qappId","version"],"additionalProperties":false,"properties":{"qappId":{"type":"string"},"version":{"type":"integer"},"input":{"type":"object"}}},"outputSchema":{"type":"object","additionalProperties":true,"properties":{}},"reconciliationSupport":"none","requiredPermissions":["qapp:run"],"requiresDelegation":false,"simulation":{"note":"Simulation never executes Python; qapp.run is not simulated.","supported":false},"supportNote":null,"supported":true,"type":"qapp.run","version":"1.0.0","versions":["1.0.0"]}'),
      '$.neverList[#]', json('{"type":"qapp.definition.create","reason":"A workflow must never author Qapp definitions."}'),
      '$.neverList[#]', json('{"type":"qapp.definition.update","reason":"A workflow must never edit Qapp definitions."}'),
      '$.neverList[#]', json('{"type":"qapp.definition.publish","reason":"A workflow must never publish Qapp versions."}'),
      '$.neverList[#]', json('{"type":"qapp.definition.deprecate","reason":"A workflow must never deprecate Qapp definitions."}'),
      '$.neverList[#]', json('{"type":"qapp.apply","reason":"Qapp output is propose-only data; there is no apply path."}'),
      '$.notes[#]', 'Qapp (#31): qapp.run pins a published version, sandboxed propose-only analysis; simulation never executes Python.'),
    '$.catalogueVersion', 6,
    '$.format', 'molecule-catalogue/6'),
  '2026-12-09T00:00:00Z'
FROM workflow_catalogue WHERE version = (SELECT MAX(version) FROM workflow_catalogue);
"#;

/// #82 T2/T3 assurance: intent check definitions/versions/runs/
/// schedules, assurance permissions/events, catalogue v7 check.run.
pub const MIGRATION_V35_SQL: &str = r#"
CREATE TABLE assurance_definitions(id TEXT PRIMARY KEY,slug TEXT NOT NULL UNIQUE,name TEXT NOT NULL,intent TEXT NOT NULL DEFAULT '',owner TEXT NOT NULL,lifecycle TEXT NOT NULL DEFAULT 'draft' CHECK(lifecycle IN ('draft','published','deprecated')),current_version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE assurance_versions(definition_id TEXT NOT NULL REFERENCES assurance_definitions(id),version INTEGER NOT NULL,spec_json TEXT NOT NULL,author TEXT NOT NULL,published_at TEXT,created_at TEXT NOT NULL,PRIMARY KEY(definition_id,version));
CREATE TABLE assurance_runs(id TEXT PRIMARY KEY,definition_id TEXT NOT NULL REFERENCES assurance_definitions(id),version INTEGER NOT NULL,verdict TEXT NOT NULL CHECK(verdict IN ('pass','fail','unknown')),origin TEXT NOT NULL,actor TEXT NOT NULL,results_json TEXT NOT NULL,dependencies_json TEXT NOT NULL DEFAULT '[]',started_at TEXT NOT NULL,finished_at TEXT NOT NULL,alert INTEGER NOT NULL DEFAULT 0);
CREATE INDEX idx_assurance_runs_definition ON assurance_runs(definition_id,started_at);
CREATE TABLE assurance_schedules(id TEXT PRIMARY KEY,definition_id TEXT NOT NULL REFERENCES assurance_definitions(id),version INTEGER NOT NULL,interval_seconds INTEGER NOT NULL,next_due_at TEXT NOT NULL,enabled INTEGER NOT NULL DEFAULT 1,maintenance_until TEXT,alert_on_fail INTEGER NOT NULL DEFAULT 1,last_run_id TEXT,created_by TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX idx_assurance_schedules_due ON assurance_schedules(enabled,next_due_at);
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','assurance:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','assurance:author');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','assurance:run');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','assurance:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','assurance:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','assurance:author');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','assurance:run');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','assurance:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('molecule.assurance.run_completed',1,'molecule.assurance.run_completed/v1','assurance #82','2026-12-10T00:00:00Z',NULL);
INSERT INTO workflow_catalogue(version,catalogue_json,created_at) SELECT 7, json_set(json_insert(catalogue_json,
  '$.actions[#]', json('{"category":"assurance","description":"Run pinned published intent check as pre/post gate (#82). Verdict pass completes; fail/unknown fails step, unknown never passes.","displayName":"Run Intent Check","idempotencySupport":"none","inputSchema":{"type":"object","required":["checkId","version"],"additionalProperties":false,"properties":{"checkId":{"type":"string"},"version":{"type":"integer"},"target":{"type":"object"},"baseline":{},"phase":{"type":"string"}}},"outputSchema":{"type":"object","additionalProperties":true,"properties":{}},"reconciliationSupport":"none","requiredPermissions":["assurance:run"],"requiresDelegation":false,"simulation":{"note":"Simulation does not observe devices; check.run not simulated.","supported":false},"supportNote":null,"supported":true,"type":"check.run","version":"1.0.0","versions":["1.0.0"]}'),
  '$.neverList[#]', json('{"type":"assurance.definition.create","reason":"Workflow must never author check definitions."}'),
  '$.neverList[#]', json('{"type":"assurance.definition.publish","reason":"Workflow must never publish check definitions."}'),
  '$.notes[#]', 'Assurance (#82): check.run intent gate, unknown blocks.'),
  '$.catalogueVersion',7,'$.format','molecule-catalogue/7'),'2026-12-10T00:00:00Z'
FROM workflow_catalogue WHERE version=(SELECT MAX(version) FROM workflow_catalogue);
"#;

/// #78 S1 git module core (transport OFF): repos/refs-cache/push
/// operations+ref updates/protection/quota reservations/consumer
/// pins/backup journal, git permissions (Admin all, Operator
/// read+write, Read-Only read, Approver none), git events,
/// search-names-only mapping, catalogue v8 git.read (pinned).
pub const MIGRATION_V36_SQL: &str = r#"
CREATE TABLE git_repos(id TEXT PRIMARY KEY,slug TEXT UNIQUE NOT NULL,display_name TEXT NOT NULL,description TEXT,default_branch TEXT NOT NULL DEFAULT 'main',state TEXT NOT NULL CHECK(state IN ('active','archived','quarantined')),owner_kind TEXT NOT NULL CHECK(owner_kind IN ('user','system')),owner_ref TEXT,size_bytes INTEGER,created_by TEXT,created_at TEXT,updated_at TEXT,archived_at TEXT,quarantined_at TEXT);
CREATE TABLE git_refs_cache(repo_id TEXT NOT NULL,ref_name TEXT NOT NULL,sha TEXT NOT NULL,updated_at TEXT,PRIMARY KEY(repo_id,ref_name));
CREATE TABLE git_push_operations(id TEXT PRIMARY KEY,repo_id TEXT NOT NULL,actor TEXT NOT NULL,transport TEXT NOT NULL CHECK(transport IN ('http','rpc','consumer')),state TEXT NOT NULL CHECK(state IN ('received','quarantined','validated','refs_moved','audited','completed','rejected','ambiguous','reconciled')),reserved_bytes INTEGER,pack_bytes INTEGER,result TEXT,reason TEXT,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,deadline_at TEXT);
CREATE INDEX idx_git_push_ops_repo ON git_push_operations(repo_id,created_at);
CREATE INDEX idx_git_push_ops_state ON git_push_operations(state);
CREATE TABLE git_push_ref_updates(operation_id TEXT NOT NULL,ref_name TEXT NOT NULL,old_sha TEXT,new_sha TEXT,forced INTEGER NOT NULL DEFAULT 0,applied INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(operation_id,ref_name));
CREATE TABLE git_protected_branches(repo_id TEXT NOT NULL,pattern TEXT NOT NULL,allow_direct_push TEXT NOT NULL DEFAULT 'admin' CHECK(allow_direct_push IN ('admin','none')),allow_force INTEGER NOT NULL DEFAULT 0,allow_delete INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(repo_id,pattern));
CREATE TABLE git_quota_reservations(operation_id TEXT PRIMARY KEY,repo_id TEXT NOT NULL,bytes INTEGER NOT NULL,expires_at TEXT NOT NULL);
CREATE TABLE git_consumer_pins(consumer_kind TEXT NOT NULL,consumer_id TEXT NOT NULL,repo_id TEXT NOT NULL,pinned_commit TEXT NOT NULL,source_version TEXT,state TEXT NOT NULL CHECK(state IN ('mirrored','diverged','degraded')),updated_at TEXT,PRIMARY KEY(consumer_kind,consumer_id));
CREATE TABLE git_backup_journal(id TEXT PRIMARY KEY,kind TEXT NOT NULL CHECK(kind IN ('backup','restore')),state TEXT NOT NULL CHECK(state IN ('started','bundled','manifest_written','verified','completed','failed','ambiguous')),manifest_path TEXT,manifest_sha256 TEXT,detail TEXT,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','git:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','git:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','git:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','git:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','git:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','git:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.repo.created',1,'git.repo.created/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.repo.archived',1,'git.repo.archived/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.repo.unarchived',1,'git.repo.unarchived/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.repo.deleted',1,'git.repo.deleted/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.push.completed',1,'git.push.completed/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.push.rejected',1,'git.push.rejected/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.push.ambiguous',1,'git.push.ambiguous/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.consumer.mirrored',1,'git.consumer.mirrored/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.consumer.diverged',1,'git.consumer.diverged/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.consumer.degraded',1,'git.consumer.degraded/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.protection.changed',1,'git.protection.changed/v1','git #78','2026-12-10T00:00:00Z',NULL);
INSERT OR IGNORE INTO search_mappings(record_type,mapping_version,text_fields_json,filter_fields_json,never_indexed_json,updated_at,updated_by) VALUES ('git_repo',1,'["slug","display_name","description","ref_names"]','["state","created_at"]','["file_contents","commit_messages","diffs"]','2026-12-10T00:00:00Z','system');
INSERT INTO workflow_catalogue(version,catalogue_json,created_at) SELECT 8, json_set(json_insert(catalogue_json,
  '$.actions[#]', json('{"category":"git","description":"Read a file from a Molecule git repository at a pinned full commit sha (#78). Read-only; binary refused; 1 MiB cap; floating branch reads are refused in published runs.","displayName":"Read Git File (pinned)","idempotencySupport":"none","inputSchema":{"type":"object","required":["repo","commit","path"],"additionalProperties":false,"properties":{"repo":{"type":"string"},"commit":{"type":"string"},"path":{"type":"string"}}},"outputSchema":{"type":"object","additionalProperties":true,"properties":{}},"reconciliationSupport":"none","requiredPermissions":["git:read"],"requiresDelegation":false,"simulation":{"note":"Simulation never reads git; git.read is not simulated.","supported":false},"supportNote":null,"supported":true,"type":"git.read","version":"1.0.0","versions":["1.0.0"]}'),
  '$.neverList[#]', json('{"type":"git.write","reason":"A workflow must never write to a git repository; consumer commits are system/Admin flows, not workflow steps."}'),
  '$.neverList[#]', json('{"type":"git.repo.create","reason":"A workflow must never create git repositories."}'),
  '$.neverList[#]', json('{"type":"git.repo.delete","reason":"A workflow must never delete git repositories."}'),
  '$.notes[#]', 'Git (#78 S1): git.read pinned full sha only, transport OFF, search names only.'),
  '$.catalogueVersion',8,'$.format','molecule-catalogue/8'),'2026-12-10T00:00:00Z'
FROM workflow_catalogue WHERE version=(SELECT MAX(version) FROM workflow_catalogue);
"#;

/// API tokens #34 T1 (plan v2 §6.6): migration v37 — additive
/// tables only. `api_tokens` (hashed secret + salt, prefix clear),
/// `api_token_policy` singleton, `api_posture` per-surface
/// enable/plaintext-ack records seeded disabled. `api:admin`
/// Admin-only (permissions 68 -> 69). No transport enabled.
/// Rollback below v37: tables absent, all tokens stop
/// authenticating; re-upgrade from a pre-v37 backup starts with
/// zero tokens (no resurrection).
pub const MIGRATION_V37_SQL: &str = r#"
CREATE TABLE api_tokens(id TEXT PRIMARY KEY,prefix TEXT UNIQUE NOT NULL,secret_hash TEXT,salt TEXT,owner_username TEXT NOT NULL,name TEXT NOT NULL,scopes_json TEXT NOT NULL,repo_allowlist_json TEXT NOT NULL DEFAULT '[]',status TEXT NOT NULL CHECK(status IN ('active','revoked','quarantined')),created_by TEXT NOT NULL,created_at TEXT NOT NULL,expires_at TEXT NOT NULL,last_used_at TEXT,revoked_at TEXT,revoked_by TEXT,instance_id TEXT);
CREATE INDEX idx_api_tokens_owner ON api_tokens(owner_username,status);
CREATE TABLE api_token_policy(id INTEGER PRIMARY KEY CHECK(id=1),max_expiry_days INTEGER NOT NULL DEFAULT 365,max_tokens_per_user INTEGER NOT NULL DEFAULT 20,rate_read_per_min INTEGER NOT NULL DEFAULT 600,rate_run_per_min INTEGER NOT NULL DEFAULT 120,rate_git_per_min INTEGER NOT NULL DEFAULT 60,updated_by TEXT,updated_at TEXT);
INSERT OR IGNORE INTO api_token_policy(id) VALUES (1);
CREATE TABLE api_posture(surface TEXT PRIMARY KEY CHECK(surface IN ('api','git')),enabled INTEGER NOT NULL DEFAULT 0,bind_address TEXT,ack_expires_at TEXT,ack_by TEXT,updated_by TEXT,updated_at TEXT);
INSERT OR IGNORE INTO api_posture(surface,enabled) VALUES ('api',0);
INSERT OR IGNORE INTO api_posture(surface,enabled) VALUES ('git',0);
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','api:admin');
"#;

/// Git smart HTTP T2 (#34 plan v2 §5.3): plaintext-ack source
/// CIDR scope on the posture record. Additive; rollback below v38
/// drops nothing (column ignored), posture rows keep enabled/ack
/// expiry but lose CIDR scoping — operators re-ack after rollback.
pub const MIGRATION_V38_SQL: &str = r#"
ALTER TABLE api_posture ADD COLUMN ack_cidr TEXT;
"#;

/// Durable auth-failure lockout (#34 T2 enable gate): token verify
/// failures counted per (source, prefix) in SQLite so a restart
/// does not reset the lockout. Prefix is the clear lookup part
/// only (or 'malformed'); no secret/hash is ever stored here.
/// Additive; rollback below v39 loses lockout state only.
pub const MIGRATION_V39_SQL: &str = r#"
CREATE TABLE api_auth_failures(source TEXT NOT NULL,prefix TEXT NOT NULL,fail_count INTEGER NOT NULL DEFAULT 0,window_start_at TEXT NOT NULL,locked_until_at TEXT,last_failure_at TEXT NOT NULL,PRIMARY KEY(source,prefix));
CREATE INDEX idx_api_auth_failures_locked ON api_auth_failures(locked_until_at);
"#;

pub const MIGRATION_V40_SQL: &str = r#"
CREATE TABLE api_idempotency(token_id TEXT NOT NULL,idempotency_key TEXT NOT NULL,request_hash TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('in_flight','completed')),response_status INTEGER,response_body TEXT,created_at TEXT NOT NULL,expires_at TEXT NOT NULL,PRIMARY KEY(token_id,idempotency_key));
CREATE INDEX idx_api_idempotency_expires ON api_idempotency(expires_at);
"#;

/// Git S4 hardening (#78): consumer-pin diverged-event dedup marker
/// (head sha last notified; NULL = not diverged / re-armed) plus
/// backup-restore / gc / quarantine-purge event schemas. Additive;
/// rollback below v41 loses dedup state only (a diverged pin may
/// re-emit once after re-upgrade).
pub const MIGRATION_V41_SQL: &str = r#"
ALTER TABLE git_consumer_pins ADD COLUMN diverged_notified_head TEXT;
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.backup.restored',1,'git.backup.restored/v1','git #78 S4','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('git.quarantine.purged',1,'git.quarantine.purged/v1','git #78 S4','2026-12-11T00:00:00Z',NULL);
"#;

/// #83 T1 canonical lightweight SoT core: sites/devices/interfaces/
/// prefixes/IPs/VLANs/VRFs (desired state), tags+links, typed custom
/// fields (#32) + values, field provenance/authority, observed/
/// external values (never overwrite desired), immutable snapshots.
/// sot:read/write/admin (Admin all, Operator read+write, Read-Only
/// read, Approver read; permissions 69 -> 72), sot.* events, search
/// names-only mappings. Additive only; rollback below v42 drops
/// nothing (tables ignored), SoT data survives for re-upgrade.
pub const MIGRATION_V42_SQL: &str = r#"
CREATE TABLE sot_sites(id TEXT PRIMARY KEY,slug TEXT NOT NULL UNIQUE,name TEXT NOT NULL,region TEXT,country TEXT,status TEXT NOT NULL DEFAULT 'active',description TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL);
CREATE TABLE sot_vrfs(id TEXT PRIMARY KEY,name TEXT NOT NULL UNIQUE,rd TEXT,status TEXT NOT NULL DEFAULT 'active',description TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL);
CREATE TABLE sot_devices(id TEXT PRIMARY KEY,site_id TEXT NOT NULL REFERENCES sot_sites(id),name TEXT NOT NULL,role TEXT,vendor TEXT,model TEXT,serial TEXT UNIQUE,management_ip TEXT,status TEXT NOT NULL DEFAULT 'active',description TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL,UNIQUE(site_id,name));
CREATE INDEX idx_sot_devices_site ON sot_devices(site_id);
CREATE TABLE sot_vlans(id TEXT PRIMARY KEY,site_id TEXT NOT NULL REFERENCES sot_sites(id),vid INTEGER NOT NULL CHECK(vid BETWEEN 1 AND 4094),name TEXT NOT NULL,status TEXT NOT NULL DEFAULT 'active',description TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL,UNIQUE(site_id,vid));
CREATE INDEX idx_sot_vlans_site ON sot_vlans(site_id);
CREATE TABLE sot_interfaces(id TEXT PRIMARY KEY,device_id TEXT NOT NULL REFERENCES sot_devices(id),name TEXT NOT NULL,interface_type TEXT,enabled INTEGER NOT NULL DEFAULT 1,mtu INTEGER,mac TEXT,vlan_id TEXT REFERENCES sot_vlans(id),status TEXT NOT NULL DEFAULT 'active',description TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL,UNIQUE(device_id,name));
CREATE INDEX idx_sot_interfaces_device ON sot_interfaces(device_id);
CREATE TABLE sot_prefixes(id TEXT PRIMARY KEY,cidr TEXT NOT NULL,vrf_id TEXT REFERENCES sot_vrfs(id),site_id TEXT REFERENCES sot_sites(id),vlan_id TEXT REFERENCES sot_vlans(id),role TEXT,status TEXT NOT NULL DEFAULT 'active',description TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL);
CREATE UNIQUE INDEX idx_sot_prefixes_cidr_vrf ON sot_prefixes(cidr,COALESCE(vrf_id,''));
CREATE TABLE sot_ip_addresses(id TEXT PRIMARY KEY,address TEXT NOT NULL,prefix_id TEXT REFERENCES sot_prefixes(id),vrf_id TEXT REFERENCES sot_vrfs(id),interface_id TEXT REFERENCES sot_interfaces(id),device_id TEXT REFERENCES sot_devices(id),dns_name TEXT,status TEXT NOT NULL DEFAULT 'active',description TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL);
CREATE UNIQUE INDEX idx_sot_ips_addr_vrf ON sot_ip_addresses(address,COALESCE(vrf_id,''));
CREATE INDEX idx_sot_ips_prefix ON sot_ip_addresses(prefix_id);
CREATE INDEX idx_sot_ips_device ON sot_ip_addresses(device_id);
CREATE TABLE sot_tags(id TEXT PRIMARY KEY,slug TEXT NOT NULL UNIQUE,name TEXT NOT NULL,color TEXT,description TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL);
CREATE TABLE sot_tag_links(tag_id TEXT NOT NULL REFERENCES sot_tags(id),entity_type TEXT NOT NULL CHECK(entity_type IN ('site','device','interface','prefix','ip','vlan','vrf')),entity_id TEXT NOT NULL,created_at TEXT NOT NULL,created_by TEXT NOT NULL,PRIMARY KEY(tag_id,entity_type,entity_id));
CREATE INDEX idx_sot_tag_links_entity ON sot_tag_links(entity_type,entity_id);
CREATE TABLE sot_custom_field_defs(id TEXT PRIMARY KEY,key TEXT NOT NULL,label TEXT NOT NULL,field_type TEXT NOT NULL CHECK(field_type IN ('text','number','boolean','select','date','ip')),applies_to TEXT NOT NULL CHECK(applies_to IN ('site','device','interface','prefix','ip','vlan','vrf')),required INTEGER NOT NULL DEFAULT 0,choices_json TEXT NOT NULL DEFAULT '[]',validation_json TEXT NOT NULL DEFAULT '{}',default_json TEXT,description TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL,UNIQUE(applies_to,key));
CREATE TABLE sot_custom_values(definition_id TEXT NOT NULL REFERENCES sot_custom_field_defs(id),entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,value_json TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL,PRIMARY KEY(definition_id,entity_type,entity_id));
CREATE INDEX idx_sot_custom_values_entity ON sot_custom_values(entity_type,entity_id);
CREATE TABLE sot_field_provenance(id TEXT PRIMARY KEY,entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,field TEXT NOT NULL,source TEXT NOT NULL CHECK(source IN ('desired','observed','external')),source_system TEXT NOT NULL DEFAULT 'molecule',external_id TEXT,authority TEXT NOT NULL DEFAULT 'desired' CHECK(authority IN ('desired','observed','external')),last_seen_hash TEXT,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL,UNIQUE(entity_type,entity_id,field,source,source_system));
CREATE INDEX idx_sot_provenance_entity ON sot_field_provenance(entity_type,entity_id);
CREATE TABLE sot_observed_values(id TEXT PRIMARY KEY,entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,field TEXT NOT NULL,value_json TEXT NOT NULL,source TEXT NOT NULL CHECK(source IN ('observed','external')),source_system TEXT NOT NULL DEFAULT 'discovery',external_id TEXT,seen_at TEXT NOT NULL,recorded_by TEXT NOT NULL,hash TEXT NOT NULL);
CREATE INDEX idx_sot_observed_entity ON sot_observed_values(entity_type,entity_id,field);
CREATE TABLE sot_snapshots(id TEXT PRIMARY KEY,name TEXT NOT NULL,export_json TEXT NOT NULL,hash TEXT NOT NULL,created_by TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE INDEX idx_sot_snapshots_created ON sot_snapshots(created_at);
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','sot:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','sot:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','sot:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','sot:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','sot:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','sot:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','sot:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('sot.entity.created',1,'sot.entity.created/v1','sot #83 T1','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('sot.entity.updated',1,'sot.entity.updated/v1','sot #83 T1','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('sot.entity.deleted',1,'sot.entity.deleted/v1','sot #83 T1','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('sot.custom_field.defined',1,'sot.custom_field.defined/v1','sot #83 T1','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('sot.custom_value.set',1,'sot.custom_value.set/v1','sot #83 T1','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('sot.tag.assigned',1,'sot.tag.assigned/v1','sot #83 T1','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('sot.tag.unassigned',1,'sot.tag.unassigned/v1','sot #83 T1','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('sot.observed.recorded',1,'sot.observed.recorded/v1','sot #83 T1','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('sot.provenance.changed',1,'sot.provenance.changed/v1','sot #83 T1','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('sot.snapshot.created',1,'sot.snapshot.created/v1','sot #83 T1','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO search_mappings(record_type,mapping_version,text_fields_json,filter_fields_json,never_indexed_json,updated_at,updated_by) VALUES ('sot_site',1,'["name","slug","region","country","tags"]','["status","created_at"]','["description","custom_values","observed_values"]','2026-12-11T00:00:00Z','system');
INSERT OR IGNORE INTO search_mappings(record_type,mapping_version,text_fields_json,filter_fields_json,never_indexed_json,updated_at,updated_by) VALUES ('sot_device',1,'["name","role","vendor","model","tags"]','["status","created_at"]','["description","serial","custom_values","observed_values"]','2026-12-11T00:00:00Z','system');
INSERT OR IGNORE INTO search_mappings(record_type,mapping_version,text_fields_json,filter_fields_json,never_indexed_json,updated_at,updated_by) VALUES ('sot_interface',1,'["name","interface_type","tags"]','["status","created_at"]','["description","mac","custom_values","observed_values"]','2026-12-11T00:00:00Z','system');
INSERT OR IGNORE INTO search_mappings(record_type,mapping_version,text_fields_json,filter_fields_json,never_indexed_json,updated_at,updated_by) VALUES ('sot_prefix',1,'["cidr","role","tags"]','["status","created_at"]','["description","custom_values","observed_values"]','2026-12-11T00:00:00Z','system');
INSERT OR IGNORE INTO search_mappings(record_type,mapping_version,text_fields_json,filter_fields_json,never_indexed_json,updated_at,updated_by) VALUES ('sot_ip',1,'["address","dns_name","tags"]','["status","created_at"]','["description","custom_values","observed_values"]','2026-12-11T00:00:00Z','system');
INSERT OR IGNORE INTO search_mappings(record_type,mapping_version,text_fields_json,filter_fields_json,never_indexed_json,updated_at,updated_by) VALUES ('sot_vlan',1,'["name","tags"]','["status","created_at"]','["description","custom_values","observed_values"]','2026-12-11T00:00:00Z','system');
INSERT OR IGNORE INTO search_mappings(record_type,mapping_version,text_fields_json,filter_fields_json,never_indexed_json,updated_at,updated_by) VALUES ('sot_vrf',1,'["name","rd","tags"]','["status","created_at"]','["description","custom_values","observed_values"]','2026-12-11T00:00:00Z','system');
-- Migration from existing inventory (#83 T1), gated: inventory rows
-- are COPIED (source untouched), land as status='draft' under one
-- 'migrated-inventory' site for operator review, duplicate names
-- get an id suffix and duplicate serials are nulled so a dirty
-- inventory can never fail the migration; deterministic ids make
-- it idempotent. Provenance marks source=external/inventory.
INSERT OR IGNORE INTO sot_sites(id,slug,name,region,country,status,description,version,created_at,created_by,updated_at,updated_by) SELECT 'sot-migrated-inventory','migrated-inventory','Migrated inventory',NULL,NULL,'draft','Devices migrated from inventory_items by schema v42 (#83 T1); review and move to real sites.',1,'2026-12-11T00:00:00Z','migration-v42','2026-12-11T00:00:00Z','migration-v42' WHERE EXISTS (SELECT 1 FROM inventory_items);
INSERT OR IGNORE INTO sot_devices(id,site_id,name,role,vendor,model,serial,management_ip,status,description,version,created_at,created_by,updated_at,updated_by) SELECT 'inv-'||i.id,'sot-migrated-inventory',CASE WHEN (SELECT COUNT(*) FROM inventory_items i2 WHERE i2.name=i.name AND i2.id<i.id)>0 THEN i.name||' ('||substr(i.id,1,8)||')' ELSE i.name END,i.kind,json_extract(i.declared_json,'$.vendor'),json_extract(i.declared_json,'$.model'),CASE WHEN json_extract(i.declared_json,'$.serial') IS NOT NULL AND (SELECT COUNT(*) FROM inventory_items i3 WHERE json_extract(i3.declared_json,'$.serial')=json_extract(i.declared_json,'$.serial'))=1 THEN json_extract(i.declared_json,'$.serial') ELSE NULL END,COALESCE(json_extract(i.declared_json,'$.managementIp'),json_extract(i.observed_json,'$.managementIp')),'draft','Migrated from inventory_items (#83 T1); review before activating.',1,i.created_at,'migration-v42',i.updated_at,'migration-v42' FROM inventory_items i;
INSERT OR IGNORE INTO sot_field_provenance(id,entity_type,entity_id,field,source,source_system,external_id,authority,last_seen_hash,updated_at,updated_by) SELECT 'inv-prov-'||i.id,'device','inv-'||i.id,'name','external','inventory',i.id,'desired',NULL,i.updated_at,'migration-v42' FROM inventory_items i WHERE EXISTS (SELECT 1 FROM sot_devices d WHERE d.id='inv-'||i.id);
"#;


/// #83 T2 changeset spine: changesets/targets/runs/run-targets,
/// per-device leases + monotonic fencing, hash-chained write-ahead
/// journal, idempotency. spine:read/write/approve/admin (72 -> 76
/// permissions; approve/admin never token-grantable), spine events.
/// Additive only; rollback below v43 ignores tables, data survives.
pub const MIGRATION_V43_SQL: &str = r#"
CREATE TABLE spine_changesets(id TEXT PRIMARY KEY,title TEXT NOT NULL,description TEXT,driver TEXT NOT NULL DEFAULT 'noop',status TEXT NOT NULL DEFAULT 'draft' CHECK(status IN ('draft','planned','pending_approval','approved','rejected','running','completed','partial','failed','unknown','stale','cancelled')),manifest_json TEXT,manifest_hash TEXT,snapshot_id TEXT,snapshot_hash TEXT,baseline_hash TEXT,vars_json TEXT NOT NULL DEFAULT '{}',vars_hash TEXT,template_ref TEXT,secret_refs_json TEXT NOT NULL DEFAULT '[]',max_fail_percent INTEGER NOT NULL DEFAULT 0 CHECK(max_fail_percent BETWEEN 0 AND 100),created_by TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,approved_by TEXT,approved_at TEXT,approval_manifest_hash TEXT,rejected_reason TEXT,version INTEGER NOT NULL DEFAULT 1);
CREATE INDEX idx_spine_changesets_status ON spine_changesets(status,created_at);
CREATE TABLE spine_targets(id TEXT PRIMARY KEY,changeset_id TEXT NOT NULL REFERENCES spine_changesets(id),device_id TEXT NOT NULL,device_name TEXT NOT NULL,wave INTEGER NOT NULL DEFAULT 1,seq INTEGER NOT NULL DEFAULT 0,status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','running','succeeded','failed','unknown','skipped')),baseline_hash TEXT,payload_json TEXT NOT NULL DEFAULT '{}',payload_hash TEXT NOT NULL,UNIQUE(changeset_id,device_id));
CREATE INDEX idx_spine_targets_cs ON spine_targets(changeset_id,wave,seq);
CREATE TABLE spine_runs(id TEXT PRIMARY KEY,changeset_id TEXT NOT NULL REFERENCES spine_changesets(id),status TEXT NOT NULL DEFAULT 'running' CHECK(status IN ('running','completed','partial','failed','unknown')),manifest_hash TEXT NOT NULL,idempotency_key TEXT,started_by TEXT NOT NULL,started_at TEXT NOT NULL,finished_at TEXT,summary_json TEXT,version INTEGER NOT NULL DEFAULT 1);
CREATE UNIQUE INDEX idx_spine_runs_idem ON spine_runs(changeset_id,idempotency_key) WHERE idempotency_key IS NOT NULL;
CREATE TABLE spine_run_targets(id TEXT PRIMARY KEY,run_id TEXT NOT NULL REFERENCES spine_runs(id),target_id TEXT NOT NULL REFERENCES spine_targets(id),device_id TEXT NOT NULL,wave INTEGER NOT NULL,status TEXT NOT NULL CHECK(status IN ('running','succeeded','failed','unknown','skipped')),fencing_token INTEGER,error_code TEXT,message TEXT,evidence_json TEXT,started_at TEXT,finished_at TEXT,UNIQUE(run_id,target_id));
CREATE INDEX idx_spine_run_targets_run ON spine_run_targets(run_id,wave);
CREATE TABLE spine_leases(device_id TEXT PRIMARY KEY,run_id TEXT NOT NULL,run_target_id TEXT NOT NULL,holder TEXT NOT NULL,fencing_token INTEGER NOT NULL,acquired_at TEXT NOT NULL,heartbeat_at TEXT NOT NULL,expires_at TEXT NOT NULL);
CREATE TABLE spine_fencing(id INTEGER PRIMARY KEY CHECK(id=1),next_token INTEGER NOT NULL DEFAULT 0);
INSERT OR IGNORE INTO spine_fencing(id,next_token) VALUES (1,0);
CREATE TABLE spine_journal(id TEXT PRIMARY KEY,changeset_id TEXT NOT NULL,run_id TEXT,target_id TEXT,phase TEXT NOT NULL,state TEXT NOT NULL,payload_json TEXT NOT NULL DEFAULT '{}',prev_hash TEXT NOT NULL,hash TEXT NOT NULL,actor TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE INDEX idx_spine_journal_cs ON spine_journal(changeset_id);
CREATE TABLE spine_idempotency(actor TEXT NOT NULL,idempotency_key TEXT NOT NULL,request_hash TEXT NOT NULL,resource_type TEXT NOT NULL,resource_id TEXT NOT NULL,created_at TEXT NOT NULL,PRIMARY KEY(actor,idempotency_key));
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','spine:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','spine:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','spine:approve');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','spine:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','spine:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','spine:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','spine:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','spine:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','spine:approve');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.changeset.created',1,'spine.changeset.created/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.changeset.planned',1,'spine.changeset.planned/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.changeset.submitted',1,'spine.changeset.submitted/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.changeset.approved',1,'spine.changeset.approved/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.changeset.rejected',1,'spine.changeset.rejected/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.changeset.cancelled',1,'spine.changeset.cancelled/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.changeset.stale',1,'spine.changeset.stale/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.run.started',1,'spine.run.started/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.run.finished',1,'spine.run.finished/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.run.reconciled',1,'spine.run.reconciled/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('spine.run.unknown',1,'spine.run.unknown/v1','spine #83 T2','2026-12-11T00:00:00Z',NULL);
"#;

/// #83 T3 adapters: typed connections, bindings, sync runs,
/// conflicts. adapter:read/write/admin (76 -> 79 permissions;
/// write/admin never token-grantable), adapter events. Additive.
pub const MIGRATION_V44_SQL: &str = r#"
CREATE TABLE adapters(id TEXT PRIMARY KEY,slug TEXT NOT NULL UNIQUE,name TEXT NOT NULL,type TEXT NOT NULL CHECK(type IN ('netbox','nautobot','github','gitlab','jira','servicenow','awx','custom')),capability TEXT NOT NULL,base_url TEXT NOT NULL,vault_ref TEXT,auth_scheme TEXT NOT NULL DEFAULT 'none',health_path TEXT,allow_private INTEGER NOT NULL DEFAULT 0,allow_insecure INTEGER NOT NULL DEFAULT 0,enabled INTEGER NOT NULL DEFAULT 1,health_status TEXT NOT NULL DEFAULT 'unknown' CHECK(health_status IN ('unknown','healthy','unhealthy')),health_checked_at TEXT,health_message TEXT,last_sync_at TEXT,last_sync_status TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL);
CREATE INDEX idx_adapters_type ON adapters(type,slug);
CREATE TABLE adapter_bindings(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters(id),entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,external_type TEXT NOT NULL,external_id TEXT NOT NULL,external_hash TEXT,state TEXT NOT NULL DEFAULT 'active' CHECK(state IN ('active','missing')),last_seen_at TEXT,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(adapter_id,external_type,external_id),UNIQUE(adapter_id,entity_type,entity_id));
CREATE INDEX idx_adapter_bindings_adapter ON adapter_bindings(adapter_id,state);
CREATE TABLE adapter_sync_runs(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters(id),status TEXT NOT NULL CHECK(status IN ('running','completed','failed')),counts_json TEXT NOT NULL DEFAULT '{}',error TEXT,started_by TEXT NOT NULL,started_at TEXT NOT NULL,finished_at TEXT);
CREATE INDEX idx_adapter_sync_runs_adapter ON adapter_sync_runs(adapter_id,started_at);
CREATE TABLE adapter_conflicts(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters(id),entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,field TEXT NOT NULL,desired_json TEXT NOT NULL,external_json TEXT NOT NULL,status TEXT NOT NULL DEFAULT 'open' CHECK(status IN ('open','resolved')),resolution TEXT,resolved_by TEXT,resolved_at TEXT,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE UNIQUE INDEX idx_adapter_conflicts_open ON adapter_conflicts(adapter_id,entity_type,entity_id,field) WHERE status='open';
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','adapter:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','adapter:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','adapter:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','adapter:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','adapter:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','adapter:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','adapter:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.created',1,'adapter.created/v1','adapters #83 T3','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.updated',1,'adapter.updated/v1','adapters #83 T3','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.deleted',1,'adapter.deleted/v1','adapters #83 T3','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.health.checked',1,'adapter.health.checked/v1','adapters #83 T3','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.sync.completed',1,'adapter.sync.completed/v1','adapters #83 T3','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.sync.failed',1,'adapter.sync.failed/v1','adapters #83 T3','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.conflict.resolved',1,'adapter.conflict.resolved/v1','adapters #83 T3','2026-12-11T00:00:00Z',NULL);
"#;

/// #83 T4 config: var sets (protected precedence), frozen
/// renders + artifacts, drift reports. config:read/write/admin
/// (79 -> 82 permissions; write/admin never token-grantable),
/// config events. Additive.
pub const MIGRATION_V45_SQL: &str = r#"
CREATE TABLE config_var_sets(id TEXT PRIMARY KEY,name TEXT NOT NULL,scope_type TEXT NOT NULL CHECK(scope_type IN ('global','country','site','role','device')),scope_key TEXT NOT NULL DEFAULT '',vars_json TEXT NOT NULL DEFAULT '{}',protected_json TEXT NOT NULL DEFAULT '[]',version INTEGER NOT NULL DEFAULT 1,created_by TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(scope_type,scope_key));
CREATE TABLE config_renders(id TEXT PRIMARY KEY,name TEXT NOT NULL,repo TEXT NOT NULL,commit_sha TEXT NOT NULL,path TEXT NOT NULL,template_hash TEXT NOT NULL,selector_json TEXT NOT NULL,frozen_ids_json TEXT NOT NULL,snapshot_hash TEXT NOT NULL,var_sets_hash TEXT NOT NULL,status TEXT NOT NULL DEFAULT 'rendered',created_by TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE TABLE config_artifacts(id TEXT PRIMARY KEY,render_id TEXT NOT NULL REFERENCES config_renders(id),device_id TEXT NOT NULL,device_name TEXT NOT NULL,vars_json TEXT NOT NULL,vars_hash TEXT NOT NULL,provenance_json TEXT NOT NULL,content TEXT NOT NULL,artifact_hash TEXT NOT NULL,UNIQUE(render_id,device_id));
CREATE INDEX idx_config_artifacts_render ON config_artifacts(render_id);
CREATE TABLE config_drift_reports(id TEXT PRIMARY KEY,render_id TEXT NOT NULL REFERENCES config_renders(id),status TEXT NOT NULL CHECK(status IN ('clean','drifted','unknown')),changeset_id TEXT,created_by TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE TABLE config_drift_items(id TEXT PRIMARY KEY,report_id TEXT NOT NULL REFERENCES config_drift_reports(id),device_id TEXT NOT NULL,device_name TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('clean','drifted','unknown')),artifact_hash TEXT NOT NULL,observed_hash TEXT,diff TEXT NOT NULL DEFAULT '');
CREATE INDEX idx_config_drift_items_report ON config_drift_items(report_id);
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','config:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','config:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','config:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','config:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','config:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','config:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','config:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('config.varset.created',1,'config.varset.created/v1','config #83 T4','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('config.varset.updated',1,'config.varset.updated/v1','config #83 T4','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('config.varset.deleted',1,'config.varset.deleted/v1','config #83 T4','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('config.render.created',1,'config.render.created/v1','config #83 T4','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('config.drift.checked',1,'config.drift.checked/v1','config #83 T4','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('config.proposed',1,'config.proposed/v1','config #83 T4','2026-12-11T00:00:00Z',NULL);
"#;

/// #83 T5 config-push: kill switch singleton, lab-simulated
/// devices (honest simulated transport; Relay config.apply does
/// not exist), push attempt records (hashes only, never raw
/// running config). push:read/write/admin (82 -> 85 permissions;
/// write/admin never token-grantable), push events. Additive.
pub const MIGRATION_V46_SQL: &str = r#"
CREATE TABLE push_settings(id INTEGER PRIMARY KEY CHECK(id=1),kill_switch INTEGER NOT NULL DEFAULT 0,reason TEXT,updated_by TEXT,updated_at TEXT);
INSERT OR IGNORE INTO push_settings(id,kill_switch) VALUES(1,0);
CREATE TABLE push_lab_devices(device_id TEXT PRIMARY KEY REFERENCES sot_devices(id),platform TEXT NOT NULL CHECK(platform IN ('eos','ios','fortios')),running_config TEXT NOT NULL DEFAULT '',version INTEGER NOT NULL DEFAULT 1,created_by TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE push_records(id TEXT PRIMARY KEY,changeset_id TEXT NOT NULL,run_id TEXT NOT NULL,target_id TEXT NOT NULL,device_id TEXT NOT NULL,platform TEXT NOT NULL,transport TEXT NOT NULL,mode TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('succeeded','failed','unknown')),error_code TEXT,envelope_hash TEXT NOT NULL,artifact_hash TEXT NOT NULL,backup_hash TEXT,diff_hash TEXT,postcheck TEXT NOT NULL,degraded INTEGER NOT NULL DEFAULT 0,message TEXT NOT NULL,created_by TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE INDEX idx_push_records_changeset ON push_records(changeset_id);
CREATE INDEX idx_push_records_device ON push_records(device_id);
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','push:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','push:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','push:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','push:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','push:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','push:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','push:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('push.killswitch.changed',1,'push.killswitch.changed/v1','config-push #83 T5','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('push.labdevice.upserted',1,'push.labdevice.upserted/v1','config-push #83 T5','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('push.attempt.recorded',1,'push.attempt.recorded/v1','config-push #83 T5','2026-12-11T00:00:00Z',NULL);
"#;

/// #83 T6 automation: immutable read-only plans (git-pinned
/// scanned playbook, frozen inventory, typed vars, EE digest)
/// + attempt records (redacted artifacts). automation:read/
/// write/admin (85 -> 88 permissions; write/admin never
/// token-grantable), automation events. Additive.
pub const MIGRATION_V47_SQL: &str = r#"
CREATE TABLE automation_plans(id TEXT PRIMARY KEY,name TEXT NOT NULL,driver TEXT NOT NULL CHECK(driver IN ('ansible-local','awx-remote')),repo TEXT NOT NULL,commit_sha TEXT NOT NULL,path TEXT NOT NULL,playbook_hash TEXT NOT NULL,modules_json TEXT NOT NULL,ee_image TEXT,ee_digest TEXT NOT NULL,vars_schema_json TEXT NOT NULL DEFAULT '{}',vars_json TEXT NOT NULL DEFAULT '{}',vars_hash TEXT NOT NULL,inventory_json TEXT NOT NULL,inventory_hash TEXT NOT NULL,adapter_id TEXT,job_template_id INTEGER,poll_attempts INTEGER NOT NULL DEFAULT 30,poll_interval_ms INTEGER NOT NULL DEFAULT 2000,plan_hash TEXT NOT NULL,created_by TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE TABLE automation_records(id TEXT PRIMARY KEY,plan_id TEXT NOT NULL,changeset_id TEXT NOT NULL,run_id TEXT NOT NULL,target_id TEXT NOT NULL,device_id TEXT NOT NULL,driver TEXT NOT NULL,transport TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('succeeded','failed','unknown')),error_code TEXT,plan_hash TEXT NOT NULL,inventory_hash TEXT,ee_digest TEXT,awx_job_id INTEGER,artifact_redacted TEXT NOT NULL DEFAULT '',artifact_hash TEXT,changed INTEGER NOT NULL DEFAULT 0,message TEXT NOT NULL,created_by TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE INDEX idx_automation_records_changeset ON automation_records(changeset_id);
CREATE INDEX idx_automation_records_plan ON automation_records(plan_id);
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','automation:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','automation:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','automation:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','automation:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','automation:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','automation:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','automation:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('automation.plan.created',1,'automation.plan.created/v1','automation #83 T6','2026-12-11T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('automation.attempt.recorded',1,'automation.attempt.recorded/v1','automation #83 T6','2026-12-11T00:00:00Z',NULL);
"#;

pub const MIGRATION_V48_SQL: &str = r#"
CREATE TABLE writeback_fields(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL,object_type TEXT NOT NULL,field_name TEXT NOT NULL,value_type TEXT NOT NULL CHECK(value_type IN ('string','integer','boolean','number')),authority TEXT NOT NULL DEFAULT 'molecule' CHECK(authority='molecule'),enabled INTEGER NOT NULL DEFAULT 1,registered_by TEXT NOT NULL,registered_at TEXT NOT NULL,UNIQUE(adapter_id,object_type,field_name));
CREATE TABLE writeback_bindings(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL,entity_type TEXT NOT NULL DEFAULT 'device',entity_id TEXT NOT NULL,external_type TEXT NOT NULL,external_pk INTEGER NOT NULL,state TEXT NOT NULL DEFAULT 'active' CHECK(state IN ('active','revoked')),confirmed_by TEXT NOT NULL,confirmed_at TEXT NOT NULL,UNIQUE(adapter_id,entity_type,entity_id),UNIQUE(adapter_id,external_type,external_pk));
CREATE TABLE writeback_lab_objects(adapter_id TEXT NOT NULL,external_type TEXT NOT NULL,external_pk INTEGER NOT NULL,fields_json TEXT NOT NULL DEFAULT '{}',etag_counter INTEGER NOT NULL DEFAULT 1,updated_by TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(adapter_id,external_type,external_pk));
CREATE TABLE writeback_proposals(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL,binding_id TEXT NOT NULL,device_id TEXT NOT NULL,external_type TEXT NOT NULL,external_pk INTEGER NOT NULL,changes_json TEXT NOT NULL,manifest_json TEXT NOT NULL,manifest_hash TEXT NOT NULL,dry_run_json TEXT NOT NULL,etag TEXT,etag_state TEXT NOT NULL CHECK(etag_state IN ('proven','unavailable')),transport TEXT NOT NULL,status TEXT NOT NULL,changeset_id TEXT,compensation_of TEXT,expires_at TEXT NOT NULL,created_by TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE INDEX idx_writeback_proposals_status ON writeback_proposals(status);
CREATE TABLE writeback_outbox(id TEXT PRIMARY KEY,proposal_id TEXT NOT NULL,changeset_id TEXT NOT NULL,run_id TEXT NOT NULL,target_id TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('pending','sending','sent','readback_ok','conflict','unknown','failed')),attempts INTEGER NOT NULL DEFAULT 0,etag_before TEXT,etag_after TEXT,http_status INTEGER,message TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX idx_writeback_outbox_proposal ON writeback_outbox(proposal_id);
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','writeback:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','writeback:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','writeback:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','writeback:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','writeback:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','writeback:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','writeback:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('writeback.field.registered',1,'writeback.field.registered/v1','writeback #83 T7','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('writeback.binding.confirmed',1,'writeback.binding.confirmed/v1','writeback #83 T7','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('writeback.binding.revoked',1,'writeback.binding.revoked/v1','writeback #83 T7','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('writeback.proposal.created',1,'writeback.proposal.created/v1','writeback #83 T7','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('writeback.attempt.sending',1,'writeback.attempt.sending/v1','writeback #83 T7','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('writeback.attempt.applied',1,'writeback.attempt.applied/v1','writeback #83 T7','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('writeback.attempt.conflict',1,'writeback.attempt.conflict/v1','writeback #83 T7','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('writeback.attempt.unknown',1,'writeback.attempt.unknown/v1','writeback #83 T7','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('writeback.reconciled',1,'writeback.reconciled/v1','writeback #83 T7','2026-12-13T00:00:00Z',NULL);
"#;

pub const MIGRATION_V49_SQL: &str = r#"
CREATE TABLE discovery_scopes(id TEXT PRIMARY KEY,name TEXT NOT NULL,site_id TEXT NOT NULL,targets_json TEXT NOT NULL,addresses_json TEXT NOT NULL,collectors_json TEXT NOT NULL,credential_refs_json TEXT NOT NULL,scope_json TEXT NOT NULL,scope_hash TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('draft','signed')),signed_by TEXT,signed_at TEXT,signature TEXT,created_by TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE TABLE discovery_lab_targets(address TEXT PRIMARY KEY,facts_json TEXT NOT NULL DEFAULT '{}',fault TEXT,updated_by TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE discovery_runs(id TEXT PRIMARY KEY,scope_id TEXT NOT NULL,scope_hash TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('running','completed','partial')),total INTEGER NOT NULL DEFAULT 0,discovered INTEGER NOT NULL DEFAULT 0,unknown INTEGER NOT NULL DEFAULT 0,failed INTEGER NOT NULL DEFAULT 0,breaker_open INTEGER NOT NULL DEFAULT 0,simulated INTEGER NOT NULL DEFAULT 0,created_by TEXT NOT NULL,created_at TEXT NOT NULL,finished_at TEXT);
CREATE INDEX idx_discovery_runs_scope ON discovery_runs(scope_id);
CREATE TABLE discovery_run_targets(run_id TEXT NOT NULL,address TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN ('discovered','unknown','failed')),collector TEXT NOT NULL,transport TEXT NOT NULL,simulated INTEGER NOT NULL DEFAULT 0,auth_attempts INTEGER NOT NULL DEFAULT 0,message TEXT NOT NULL,draft_id TEXT,PRIMARY KEY(run_id,address));
CREATE TABLE discovery_drafts(id TEXT PRIMARY KEY,run_id TEXT NOT NULL,scope_id TEXT NOT NULL,site_id TEXT NOT NULL,address TEXT NOT NULL,collector TEXT NOT NULL,facts_json TEXT NOT NULL,facts_hash TEXT NOT NULL,simulated INTEGER NOT NULL DEFAULT 0,status TEXT NOT NULL CHECK(status IN ('draft','promoted','rejected','expired')),expires_at TEXT NOT NULL,promoted_device_id TEXT,promoted_by TEXT,promoted_at TEXT,created_by TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE INDEX idx_discovery_drafts_status ON discovery_drafts(status);
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','discovery:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','discovery:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','discovery:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','discovery:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','discovery:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','discovery:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','discovery:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('discovery.scope.created',1,'discovery.scope.created/v1','discovery #83 T8','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('discovery.scope.signed',1,'discovery.scope.signed/v1','discovery #83 T8','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('discovery.run.started',1,'discovery.run.started/v1','discovery #83 T8','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('discovery.run.finished',1,'discovery.run.finished/v1','discovery #83 T8','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('discovery.draft.created',1,'discovery.draft.created/v1','discovery #83 T8','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('discovery.draft.promoted',1,'discovery.draft.promoted/v1','discovery #83 T8','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('discovery.draft.rejected',1,'discovery.draft.rejected/v1','discovery #83 T8','2026-12-13T00:00:00Z',NULL);
"#;

pub const MIGRATION_V50_SQL: &str = r#"
CREATE TABLE queen_settings(id INTEGER PRIMARY KEY CHECK(id=1),kill_switch INTEGER NOT NULL DEFAULT 0,reason TEXT NOT NULL DEFAULT '',updated_by TEXT NOT NULL DEFAULT 'migration-v50',updated_at TEXT NOT NULL DEFAULT '2026-12-13T00:00:00Z');
INSERT OR IGNORE INTO queen_settings(id,kill_switch) VALUES(1,0);
CREATE TABLE queen_subscriptions(id TEXT PRIMARY KEY,name TEXT NOT NULL UNIQUE,event_types_json TEXT NOT NULL,max_attempts INTEGER NOT NULL DEFAULT 3 CHECK(max_attempts BETWEEN 1 AND 5),enabled INTEGER NOT NULL DEFAULT 1,created_by TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE TABLE queen_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT NOT NULL UNIQUE,event_type TEXT NOT NULL,entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,dedupe_key TEXT NOT NULL UNIQUE,payload_json TEXT NOT NULL,payload_hash TEXT NOT NULL,producer TEXT NOT NULL,occurred_at TEXT NOT NULL,expires_at TEXT NOT NULL);
CREATE INDEX idx_queen_events_type_seq ON queen_events(event_type,seq);
CREATE TABLE queen_deliveries(id TEXT PRIMARY KEY,subscription_id TEXT NOT NULL,event_id TEXT NOT NULL,seq INTEGER NOT NULL,state TEXT NOT NULL CHECK(state IN ('pending','claimed','acked','dead')),attempts INTEGER NOT NULL DEFAULT 0,generation INTEGER NOT NULL DEFAULT 0,lease_owner TEXT,lease_expires_at TEXT,fencing_token INTEGER NOT NULL DEFAULT 0,last_error TEXT,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,acked_at TEXT,UNIQUE(subscription_id,event_id));
CREATE INDEX idx_queen_deliveries_claim ON queen_deliveries(subscription_id,state,seq);
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','queen:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','queen:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','queen:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','queen:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','queen:write');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','queen:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','queen:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('queen.subscription.created',1,'queen.subscription.created/v1','queen #83 T9','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('queen.subscription.enabled_changed',1,'queen.subscription.enabled_changed/v1','queen #83 T9','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('queen.event.published',1,'queen.event.published/v1','queen #83 T9','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('queen.delivery.dead',1,'queen.delivery.dead/v1','queen #83 T9','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('queen.delivery.requeued',1,'queen.delivery.requeued/v1','queen #83 T9','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('queen.replay.requested',1,'queen.replay.requested/v1','queen #83 T9','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('queen.killswitch.changed',1,'queen.killswitch.changed/v1','queen #83 T9','2026-12-13T00:00:00Z',NULL);
"#;

pub const MIGRATION_V51_SQL: &str = r#"
CREATE TABLE transport_settings(id INTEGER PRIMARY KEY CHECK(id=1),default_mode TEXT NOT NULL DEFAULT 'simulated' CHECK(default_mode IN ('simulated','shadow','real')),kill_switch INTEGER NOT NULL DEFAULT 0,ssh_discovery INTEGER NOT NULL DEFAULT 0,snmpv3_discovery INTEGER NOT NULL DEFAULT 0,relay_config_apply INTEGER NOT NULL DEFAULT 0,netbox_writeback INTEGER NOT NULL DEFAULT 0,updated_by TEXT NOT NULL DEFAULT 'migration-v51',updated_at TEXT NOT NULL DEFAULT '2026-12-13T00:00:00Z');
INSERT OR IGNORE INTO transport_settings(id) VALUES(1);
CREATE TABLE transport_setting_changes(id TEXT PRIMARY KEY,before_json TEXT NOT NULL,after_json TEXT NOT NULL,reason TEXT NOT NULL DEFAULT '',changed_by TEXT NOT NULL,changed_at TEXT NOT NULL);
ALTER TABLE discovery_runs ADD COLUMN transport_mode TEXT NOT NULL DEFAULT 'simulated';
ALTER TABLE discovery_drafts ADD COLUMN transport_mode TEXT NOT NULL DEFAULT 'simulated';
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','transport:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Admin','transport:admin');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Network Engineer-Operator','transport:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Read-Only','transport:read');
INSERT OR IGNORE INTO role_permissions(role,permission) VALUES ('Approver','transport:read');
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('transport.settings.changed',1,'transport.settings.changed/v1','transports #86 phase1','2026-12-13T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('transport.killswitch.changed',1,'transport.killswitch.changed/v1','transports #86 phase1','2026-12-13T00:00:00Z',NULL);
"#;

pub const MIGRATION_V52_SQL: &str = r#"
-- E2E: seed EOS device-health check pack (only ios-xe/fortios packs
-- existed, so EOS checks/verify had no pack to select). Reachability
-- + interfaces-up only: Drones EOS show-version output does not parse
-- with the ntc template, so no show_version row assert is seeded.
INSERT OR IGNORE INTO check_packs(id, name, change_type, platform, current_version, created_by, created_at) VALUES ('pack_eos-device-health', 'eos-device-health', 'device-health', 'eos', 1, 'migration-v52', '2026-12-14T00:00:00Z');
INSERT OR IGNORE INTO check_pack_versions(id, pack_id, version, parameters_json, pre_json, post_json, source_yaml, created_by, created_at, status) VALUES ('packver_eos-device-health_v1', 'pack_eos-device-health', 1, '[]', '[{"name": "login-works", "collect": "reachability", "assert": "auth == true", "on_fail": "block"}, {"name": "interfaces-up", "collect": "inventory", "parse": "show_ip_interface_brief", "assert": {"test": "count", "where": {"status": "^up$"}, "op": "gte", "value": 1}, "on_fail": "block"}]', '[{"name": "login-still-works", "collect": "reachability", "assert": "auth == true", "on_fail": "halt"}, {"name": "interfaces-still-up", "collect": "inventory", "parse": "show_ip_interface_brief", "assert": {"test": "count", "where": {"status": "^up$"}, "op": "gte", "value": 1}, "on_fail": "halt"}]', 'id: eos-device-health
name: EOS device health - login, interfaces up
platform: eos
version: 1
parameters: []
pre:
  - name: login-works
    collect: reachability
    assert: auth == true
    on_fail: block
  - name: interfaces-up
    collect: inventory
    parse: show_ip_interface_brief
    assert: {test: count, where: {status: ^up$}, op: gte, value: 1}
    on_fail: block
post:
  - name: login-still-works
    collect: reachability
    assert: auth == true
    on_fail: halt
  - name: interfaces-still-up
    collect: inventory
    parse: show_ip_interface_brief
    assert: {test: count, where: {status: ^up$}, op: gte, value: 1}
    on_fail: halt
', 'migration-v52', '2026-12-14T00:00:00Z', 'published');
"#;

pub const MIGRATION_V53_SQL: &str = r#"
-- #86 eAPI: endpoint TLS verification flag (default ON; false is
-- an explicit lab opt-out recorded on the endpoint, eapi only).
ALTER TABLE device_endpoints ADD COLUMN tls_verify INTEGER NOT NULL DEFAULT 1;
"#;

/// #82 GitOps local E2E: pipelines pinning a built-in Git repo +
/// path + ref to a spine changeset + local ITSM change. Reuses
/// spine:* permissions (no new permission); gitops events are
/// registered so Queen can carry them as notifications only.
pub const MIGRATION_V54_SQL: &str = r#"
CREATE TABLE gitops_pipelines(id TEXT PRIMARY KEY,name TEXT NOT NULL UNIQUE,repo_id TEXT NOT NULL,repo_slug TEXT NOT NULL,path TEXT NOT NULL,ref_name TEXT NOT NULL DEFAULT 'main',commit_sha TEXT,intent_hash TEXT,changeset_id TEXT,itsm_change_id TEXT,run_id TEXT,assurance_slug TEXT,status TEXT NOT NULL DEFAULT 'idle' CHECK(status IN ('idle','awaiting_approval','approved','executing','completed','partial','failed','recovery_required','error')),verification_json TEXT,last_error TEXT,created_by TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,last_reconciled_at TEXT,version INTEGER NOT NULL DEFAULT 1);
CREATE INDEX idx_gitops_pipelines_status ON gitops_pipelines(status,created_at);
CREATE TABLE gitops_events(id TEXT PRIMARY KEY,pipeline_id TEXT NOT NULL REFERENCES gitops_pipelines(id),event TEXT NOT NULL,state TEXT NOT NULL,payload_json TEXT NOT NULL DEFAULT '{}',actor TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE INDEX idx_gitops_events_pipeline ON gitops_events(pipeline_id,created_at);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('gitops.pipeline.created',1,'gitops.pipeline.created/v1','gitops #82 local','2026-12-15T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('gitops.reconciled',1,'gitops.reconciled/v1','gitops #82 local','2026-12-15T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('gitops.awaiting_approval',1,'gitops.awaiting_approval/v1','gitops #82 local','2026-12-15T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('gitops.executed',1,'gitops.executed/v1','gitops #82 local','2026-12-15T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('gitops.verified',1,'gitops.verified/v1','gitops #82 local','2026-12-15T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('gitops.recovery_required',1,'gitops.recovery_required/v1','gitops #82 local','2026-12-15T00:00:00Z',NULL);
"#;

/// #82 device running-config-in-Git: pipeline carries the intent
/// `runningConfig` config + last pre/post snapshot result
/// (path/commit/state per phase) as JSON. Snapshot commits go to
/// the same built-in Git repo via the system consumer commit
/// (secret-scan + protection still apply, no exemption).
pub const MIGRATION_V55_SQL: &str = r#"
ALTER TABLE gitops_pipelines ADD COLUMN running_config_json TEXT;
"#;

/// #82 Part 3 user-VLAN scenario (local inbuilt): pipeline carries
/// scenario_json (allocation/reservation/PR/schedule state); PR-lite
/// records + comments over the built-in Git repo. SoT VLAN/prefix
/// rows (sot_vlans/sot_prefixes, status draft=reserved-inactive ->
/// active) and local ITSM lifecycle are reused, not duplicated.
///
/// The status CHECK gains 'precheck_failed'/'rolled_back', which
/// SQLite cannot alter in place, so `gitops_pipelines` is rebuilt.
/// The rebuild must ALSO rebuild its only FK child,
/// `gitops_events` (pipeline_id REFERENCES gitops_pipelines(id)):
/// the engine runs with `PRAGMA foreign_keys=ON` (engine startup),
/// and `DROP TABLE gitops_pipelines` then performs an implicit
/// DELETE that violates the FK for every existing event row.
/// That is exactly how the first v56 failed live on 2026-12-15
/// (candidate rolled back cleanly to schema v55; fresh-DB tests
/// passed because they had no event rows and FK enforcement off).
/// `PRAGMA foreign_keys=OFF`/`defer_foreign_keys` cannot be used
/// here: PRAGMA writes are outside the migration
/// allowed-operations set, and `foreign_keys` is a no-op inside a
/// transaction anyway. Instead the child is copied to
/// `gitops_events_new` referencing `gitops_pipelines_new`,
/// dropped before the parent, and both renames retarget the FK
/// reference to the rebuilt `gitops_pipelines` (modern SQLite
/// rename semantics with FK enforcement on). Rows, indexes and
/// FK integrity are preserved; see the populated-v55 regression
/// test `v56_rebuild_preserves_populated_gitops_events_with_fk_on`.
///
/// Editing this SQL after the failed live deploy is safe for the
/// live DB: v56 never applied there (rolled back, schema stayed
/// 55, no `schema_migrations` record), so no checksum mismatch
/// arises. A DB that somehow applied the original v56 (only
/// possible with zero event rows or FK enforcement off) has the
/// identical resulting schema; the runner accepts that one
/// superseded checksum for v56 only
/// ([`MIGRATION_V56_SUPERSEDED_CHECKSUM`]) instead of aborting.
/// A v57 alone could not fix the live DB: the runner applies
/// v56 first and would fail before ever reaching v57.
pub const MIGRATION_V56_SQL: &str = r#"
ALTER TABLE gitops_pipelines ADD COLUMN scenario_json TEXT;
CREATE TABLE gitops_pipelines_new(id TEXT PRIMARY KEY,name TEXT NOT NULL UNIQUE,repo_id TEXT NOT NULL,repo_slug TEXT NOT NULL,path TEXT NOT NULL,ref_name TEXT NOT NULL DEFAULT 'main',commit_sha TEXT,intent_hash TEXT,changeset_id TEXT,itsm_change_id TEXT,run_id TEXT,assurance_slug TEXT,status TEXT NOT NULL DEFAULT 'idle' CHECK(status IN ('idle','awaiting_approval','approved','executing','completed','partial','failed','recovery_required','error','precheck_failed','rolled_back')),verification_json TEXT,last_error TEXT,created_by TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,last_reconciled_at TEXT,version INTEGER NOT NULL DEFAULT 1,running_config_json TEXT,scenario_json TEXT);
INSERT INTO gitops_pipelines_new SELECT id,name,repo_id,repo_slug,path,ref_name,commit_sha,intent_hash,changeset_id,itsm_change_id,run_id,assurance_slug,status,verification_json,last_error,created_by,created_at,updated_at,last_reconciled_at,version,running_config_json,scenario_json FROM gitops_pipelines;
CREATE TABLE gitops_events_new(id TEXT PRIMARY KEY,pipeline_id TEXT NOT NULL REFERENCES gitops_pipelines_new(id),event TEXT NOT NULL,state TEXT NOT NULL,payload_json TEXT NOT NULL DEFAULT '{}',actor TEXT NOT NULL,created_at TEXT NOT NULL);
INSERT INTO gitops_events_new SELECT id,pipeline_id,event,state,payload_json,actor,created_at FROM gitops_events;
DROP TABLE gitops_events;
DROP TABLE gitops_pipelines;
ALTER TABLE gitops_pipelines_new RENAME TO gitops_pipelines;
ALTER TABLE gitops_events_new RENAME TO gitops_events;
CREATE INDEX idx_gitops_pipelines_status ON gitops_pipelines(status,created_at);
CREATE INDEX idx_gitops_events_pipeline ON gitops_events(pipeline_id,created_at);
CREATE TABLE gitops_prs(id TEXT PRIMARY KEY,number INTEGER NOT NULL UNIQUE,pipeline_id TEXT NOT NULL REFERENCES gitops_pipelines(id),repo_slug TEXT NOT NULL,source_branch TEXT NOT NULL,target_branch TEXT NOT NULL DEFAULT 'main',title TEXT NOT NULL,state TEXT NOT NULL DEFAULT 'open' CHECK(state IN ('open','closed','merged')),head_commit TEXT,merge_commit TEXT,created_by TEXT NOT NULL,created_at TEXT NOT NULL,closed_at TEXT);
CREATE INDEX idx_gitops_prs_pipeline ON gitops_prs(pipeline_id,created_at);
CREATE TABLE gitops_pr_comments(id TEXT PRIMARY KEY,pr_id TEXT NOT NULL REFERENCES gitops_prs(id),author TEXT NOT NULL,body TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE INDEX idx_gitops_pr_comments_pr ON gitops_pr_comments(pr_id,created_at);
"#;

/// SHA-256 of the original v56 SQL (parent-only rebuild), which
/// failed live on populated `gitops_events` and was replaced by
/// the child-aware rebuild above before ever applying on the
/// live DB. Accepted by the runner for v56 only, so a DB that
/// applied the original (empty events / FK off, identical
/// resulting schema) is not bricked by the checksum rule. Every
/// other version keeps the strict mismatch-aborts rule.
pub const MIGRATION_V56_SUPERSEDED_CHECKSUM: &str =
    "8760bb3357c7be7f1f39295824558c82fa8023223a4f3e5fb88854c30ec6cfec";


/// #99 netsot adapter type: rebuild adapters (type CHECK gains
/// 'netsot') child-aware like v56 (bindings/sync_runs/conflicts
/// FK adapters; FK ON during migrations).
pub const MIGRATION_V57_SQL: &str = r#"
CREATE TABLE adapters_new(id TEXT PRIMARY KEY,slug TEXT NOT NULL UNIQUE,name TEXT NOT NULL,type TEXT NOT NULL CHECK(type IN ('netbox','nautobot','netsot','github','gitlab','jira','servicenow','awx','custom')),capability TEXT NOT NULL,base_url TEXT NOT NULL,vault_ref TEXT,auth_scheme TEXT NOT NULL DEFAULT 'none',health_path TEXT,allow_private INTEGER NOT NULL DEFAULT 0,allow_insecure INTEGER NOT NULL DEFAULT 0,enabled INTEGER NOT NULL DEFAULT 1,health_status TEXT NOT NULL DEFAULT 'unknown' CHECK(health_status IN ('unknown','healthy','unhealthy')),health_checked_at TEXT,health_message TEXT,last_sync_at TEXT,last_sync_status TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL);
INSERT INTO adapters_new SELECT * FROM adapters;
CREATE TABLE adapter_bindings_new(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters_new(id),entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,external_type TEXT NOT NULL,external_id TEXT NOT NULL,external_hash TEXT,state TEXT NOT NULL DEFAULT 'active' CHECK(state IN ('active','missing')),last_seen_at TEXT,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(adapter_id,external_type,external_id),UNIQUE(adapter_id,entity_type,entity_id));
INSERT INTO adapter_bindings_new SELECT * FROM adapter_bindings;
CREATE TABLE adapter_sync_runs_new(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters_new(id),status TEXT NOT NULL CHECK(status IN ('running','completed','failed')),counts_json TEXT NOT NULL DEFAULT '{}',error TEXT,started_by TEXT NOT NULL,started_at TEXT NOT NULL,finished_at TEXT);
INSERT INTO adapter_sync_runs_new SELECT * FROM adapter_sync_runs;
CREATE TABLE adapter_conflicts_new(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters_new(id),entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,field TEXT NOT NULL,desired_json TEXT NOT NULL,external_json TEXT NOT NULL,status TEXT NOT NULL DEFAULT 'open' CHECK(status IN ('open','resolved')),resolution TEXT,resolved_by TEXT,resolved_at TEXT,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
INSERT INTO adapter_conflicts_new SELECT * FROM adapter_conflicts;
DROP TABLE adapter_conflicts;
DROP TABLE adapter_sync_runs;
DROP TABLE adapter_bindings;
DROP TABLE adapters;
ALTER TABLE adapters_new RENAME TO adapters;
ALTER TABLE adapter_bindings_new RENAME TO adapter_bindings;
ALTER TABLE adapter_sync_runs_new RENAME TO adapter_sync_runs;
ALTER TABLE adapter_conflicts_new RENAME TO adapter_conflicts;
CREATE INDEX idx_adapters_type ON adapters(type,slug);
CREATE INDEX idx_adapter_bindings_adapter ON adapter_bindings(adapter_id,state);
CREATE INDEX idx_adapter_sync_runs_adapter ON adapter_sync_runs(adapter_id,started_at);
CREATE UNIQUE INDEX idx_adapter_conflicts_open ON adapter_conflicts(adapter_id,entity_type,entity_id,field) WHERE status='open';
"#;

/// #99 Relay-mediated netsot: adapters.transport direct|relay
/// (default direct = existing lab transport; relay = typed
/// sot.fetch op, fail-closed, no direct fallback).
pub const MIGRATION_V58_SQL: &str = r#"
ALTER TABLE adapters ADD COLUMN transport TEXT NOT NULL DEFAULT 'direct' CHECK(transport IN ('direct','relay'));
"#;

/// #100 itsm-bridge adapter type: rebuild adapters (type CHECK
/// gains 'itsm', instance_id for the bridge instance in the API
/// path) child-aware like v57, plus external ITSM ticket mirror,
/// staged local approvals (SoD), and activity/writeback log.
/// External tickets are a mirror: Molecule native ITSM records
/// are never silently created or overwritten by sync.
pub const MIGRATION_V59_SQL: &str = r#"
CREATE TABLE adapters_new(id TEXT PRIMARY KEY,slug TEXT NOT NULL UNIQUE,name TEXT NOT NULL,type TEXT NOT NULL CHECK(type IN ('netbox','nautobot','netsot','itsm','github','gitlab','jira','servicenow','awx','custom')),capability TEXT NOT NULL,base_url TEXT NOT NULL,vault_ref TEXT,auth_scheme TEXT NOT NULL DEFAULT 'none',health_path TEXT,allow_private INTEGER NOT NULL DEFAULT 0,allow_insecure INTEGER NOT NULL DEFAULT 0,enabled INTEGER NOT NULL DEFAULT 1,health_status TEXT NOT NULL DEFAULT 'unknown' CHECK(health_status IN ('unknown','healthy','unhealthy')),health_checked_at TEXT,health_message TEXT,last_sync_at TEXT,last_sync_status TEXT,version INTEGER NOT NULL DEFAULT 1,created_at TEXT NOT NULL,created_by TEXT NOT NULL,updated_at TEXT NOT NULL,updated_by TEXT NOT NULL,transport TEXT NOT NULL DEFAULT 'direct' CHECK(transport IN ('direct','relay')),instance_id TEXT);
INSERT INTO adapters_new SELECT *,NULL FROM adapters;
CREATE TABLE adapter_bindings_new(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters_new(id),entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,external_type TEXT NOT NULL,external_id TEXT NOT NULL,external_hash TEXT,state TEXT NOT NULL DEFAULT 'active' CHECK(state IN ('active','missing')),last_seen_at TEXT,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(adapter_id,external_type,external_id),UNIQUE(adapter_id,entity_type,entity_id));
INSERT INTO adapter_bindings_new SELECT * FROM adapter_bindings;
CREATE TABLE adapter_sync_runs_new(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters_new(id),status TEXT NOT NULL CHECK(status IN ('running','completed','failed')),counts_json TEXT NOT NULL DEFAULT '{}',error TEXT,started_by TEXT NOT NULL,started_at TEXT NOT NULL,finished_at TEXT);
INSERT INTO adapter_sync_runs_new SELECT * FROM adapter_sync_runs;
CREATE TABLE adapter_conflicts_new(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters_new(id),entity_type TEXT NOT NULL,entity_id TEXT NOT NULL,field TEXT NOT NULL,desired_json TEXT NOT NULL,external_json TEXT NOT NULL,status TEXT NOT NULL DEFAULT 'open' CHECK(status IN ('open','resolved')),resolution TEXT,resolved_by TEXT,resolved_at TEXT,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
INSERT INTO adapter_conflicts_new SELECT * FROM adapter_conflicts;
DROP TABLE adapter_conflicts;
DROP TABLE adapter_sync_runs;
DROP TABLE adapter_bindings;
DROP TABLE adapters;
ALTER TABLE adapters_new RENAME TO adapters;
ALTER TABLE adapter_bindings_new RENAME TO adapter_bindings;
ALTER TABLE adapter_sync_runs_new RENAME TO adapter_sync_runs;
ALTER TABLE adapter_conflicts_new RENAME TO adapter_conflicts;
CREATE INDEX idx_adapters_type ON adapters(type,slug);
CREATE INDEX idx_adapter_bindings_adapter ON adapter_bindings(adapter_id,state);
CREATE INDEX idx_adapter_sync_runs_adapter ON adapter_sync_runs(adapter_id,started_at);
CREATE UNIQUE INDEX idx_adapter_conflicts_open ON adapter_conflicts(adapter_id,entity_type,entity_id,field) WHERE status='open';
CREATE TABLE adapter_itsm_tickets(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters(id),entity_type TEXT NOT NULL CHECK(entity_type IN ('incident','change','approval')),external_id TEXT NOT NULL,number TEXT,title TEXT,description TEXT,status TEXT,vendor_status TEXT,priority INTEGER,impact INTEGER,urgency INTEGER,category TEXT,requester TEXT,assignee TEXT,assignment_group TEXT,approval_state TEXT,stage TEXT,subject_external_id TEXT,subject_entity TEXT,planned_start TEXT,planned_end TEXT,risk TEXT,change_type TEXT,custom_fields_json TEXT NOT NULL DEFAULT '{}',canonical_json TEXT NOT NULL DEFAULT '{}',external_hash TEXT,state TEXT NOT NULL DEFAULT 'active' CHECK(state IN ('active','missing')),version INTEGER NOT NULL DEFAULT 1,first_seen_at TEXT NOT NULL,last_seen_at TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(adapter_id,entity_type,external_id));
CREATE INDEX idx_adapter_itsm_tickets_adapter ON adapter_itsm_tickets(adapter_id,entity_type,state);
CREATE TABLE adapter_itsm_approvals(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters(id),ticket_id TEXT NOT NULL REFERENCES adapter_itsm_tickets(id),stage TEXT NOT NULL,state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','approved','rejected')),requested_by TEXT NOT NULL,requested_at TEXT NOT NULL,reason TEXT NOT NULL DEFAULT '',decided_by TEXT,decided_at TEXT,decision_reason TEXT NOT NULL DEFAULT '',writeback_state TEXT NOT NULL DEFAULT 'local-only' CHECK(writeback_state IN ('local-only','sent','failed','unknown','dry-run')),writeback_detail TEXT NOT NULL DEFAULT '',created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX idx_adapter_itsm_approvals_ticket ON adapter_itsm_approvals(ticket_id,state);
CREATE TABLE adapter_itsm_activities(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters(id),ticket_id TEXT NOT NULL REFERENCES adapter_itsm_tickets(id),kind TEXT NOT NULL,actor TEXT NOT NULL,body TEXT NOT NULL DEFAULT '',visibility TEXT NOT NULL DEFAULT 'internal',writeback_state TEXT NOT NULL DEFAULT 'local-only' CHECK(writeback_state IN ('local-only','sent','failed','unknown','dry-run')),writeback_detail TEXT NOT NULL DEFAULT '',created_at TEXT NOT NULL);
CREATE INDEX idx_adapter_itsm_activities_ticket ON adapter_itsm_activities(ticket_id,created_at);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.itsm.stage.requested',1,'adapter.itsm.stage.requested/v1','itsm-bridge #100','2026-12-16T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.itsm.stage.decided',1,'adapter.itsm.stage.decided/v1','itsm-bridge #100','2026-12-16T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.itsm.writeback',1,'adapter.itsm.writeback/v1','itsm-bridge #100','2026-12-16T00:00:00Z',NULL);
"#;

/// #101 ITSM auto-trigger: wirings (adapter + optional ticket +
/// workflow definition, close-loop/comment-writeback default OFF)
/// and triggers (one idempotent row per wiring:ticket:window,
/// pending-approval -> approved/rejected -> running/completed/
/// failed; decider SoD vs wiring creator). Event registry rows
/// for the new adapter.itsm.wiring/trigger events.
pub const MIGRATION_V60_SQL: &str = r#"
CREATE TABLE adapter_itsm_wirings(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters(id),ticket_id TEXT REFERENCES adapter_itsm_tickets(id),entity_type TEXT NOT NULL DEFAULT 'change' CHECK(entity_type IN ('incident','change','approval')),workflow_definition_id TEXT NOT NULL,script_name TEXT,input_json TEXT NOT NULL DEFAULT '{}',enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),close_loop INTEGER NOT NULL DEFAULT 0 CHECK(close_loop IN (0,1)),comment_writeback INTEGER NOT NULL DEFAULT 0 CHECK(comment_writeback IN (0,1)),created_by TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX idx_adapter_itsm_wirings_adapter ON adapter_itsm_wirings(adapter_id,enabled);
CREATE TABLE adapter_itsm_triggers(id TEXT PRIMARY KEY,wiring_id TEXT NOT NULL REFERENCES adapter_itsm_wirings(id),ticket_id TEXT NOT NULL REFERENCES adapter_itsm_tickets(id),adapter_id TEXT NOT NULL REFERENCES adapters(id),idempotency_key TEXT NOT NULL UNIQUE,state TEXT NOT NULL DEFAULT 'pending-approval' CHECK(state IN ('pending-approval','approved','rejected','running','completed','failed')),workflow_instance_id TEXT,decided_by TEXT,decided_at TEXT,detail TEXT NOT NULL DEFAULT '',created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX idx_adapter_itsm_triggers_adapter ON adapter_itsm_triggers(adapter_id,state);
CREATE INDEX idx_adapter_itsm_triggers_wiring ON adapter_itsm_triggers(wiring_id,state);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.itsm.wiring.created',1,'adapter.itsm.wiring.created/v1','itsm auto-trigger #101','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.itsm.wiring.deleted',1,'adapter.itsm.wiring.deleted/v1','itsm auto-trigger #101','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.itsm.trigger.created',1,'adapter.itsm.trigger.created/v1','itsm auto-trigger #101','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.itsm.trigger.decided',1,'adapter.itsm.trigger.decided/v1','itsm auto-trigger #101','2026-12-17T00:00:00Z',NULL);
"#;

/// #102 adapter sync cron tasks: user-scheduled adapter sync
/// (separate Cron Tasks GUI tab; Sync now stays manual). One row
/// per task: 5-field cron expression (UTC), enabled flag, claim
/// lease (claim_expires_at) so a due task runs once and never
/// overlaps itself, last/next run + status/error. Event registry
/// rows for adapter.cron.*.
pub const MIGRATION_V61_SQL: &str = r#"
CREATE TABLE adapter_sync_crons(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters(id),name TEXT NOT NULL,cron_expr TEXT NOT NULL,enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),last_run_at TEXT,last_status TEXT NOT NULL DEFAULT 'never' CHECK(last_status IN ('never','running','completed','failed')),last_error TEXT,next_run_at TEXT,claim_expires_at TEXT,created_by TEXT NOT NULL,created_at TEXT NOT NULL,updated_by TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX idx_adapter_sync_crons_due ON adapter_sync_crons(enabled,next_run_at);
CREATE INDEX idx_adapter_sync_crons_adapter ON adapter_sync_crons(adapter_id,enabled);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.cron.created',1,'adapter.cron.created/v1','adapter sync cron #102','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.cron.updated',1,'adapter.cron.updated/v1','adapter sync cron #102','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.cron.deleted',1,'adapter.cron.deleted/v1','adapter sync cron #102','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.cron.run',1,'adapter.cron.run/v1','adapter sync cron #102','2026-12-17T00:00:00Z',NULL);
"#;


/// #103 adapter webhook pull: per-adapter inbound webhook
/// (HMAC-signed; secret in vault, only vault_ref here), pending
/// debounce state + claim lease, last received/sync status, and
/// a replay-dedupe table (hashed event ids / signatures only,
/// pruned after the replay window). A valid webhook queues the
/// same adapter.sync cron/manual run; cron stays the fallback.
/// Event registry rows for adapter.webhook.*.
pub const MIGRATION_V62_SQL: &str = r#"
CREATE TABLE adapter_webhooks(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL UNIQUE REFERENCES adapters(id),enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),vault_ref TEXT NOT NULL,pending INTEGER NOT NULL DEFAULT 0 CHECK(pending IN (0,1)),pending_due_at TEXT,claim_expires_at TEXT,last_received_at TEXT,last_event_type TEXT,last_status TEXT NOT NULL DEFAULT 'never' CHECK(last_status IN ('never','queued','duplicate','running','completed','failed','disabled')),last_error TEXT,last_sync_at TEXT,received_count INTEGER NOT NULL DEFAULT 0,sync_count INTEGER NOT NULL DEFAULT 0,created_by TEXT NOT NULL,created_at TEXT NOT NULL,updated_by TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX idx_adapter_webhooks_due ON adapter_webhooks(enabled,pending,pending_due_at);
CREATE TABLE adapter_webhook_events(id TEXT PRIMARY KEY,adapter_id TEXT NOT NULL REFERENCES adapters(id),dedupe_key TEXT NOT NULL,received_at TEXT NOT NULL,UNIQUE(adapter_id,dedupe_key));
CREATE INDEX idx_adapter_webhook_events_received ON adapter_webhook_events(received_at);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.webhook.created',1,'adapter.webhook.created/v1','adapter webhook pull #103','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.webhook.rotated',1,'adapter.webhook.rotated/v1','adapter webhook pull #103','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.webhook.disabled',1,'adapter.webhook.disabled/v1','adapter webhook pull #103','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.webhook.received',1,'adapter.webhook.received/v1','adapter webhook pull #103','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('adapter.webhook.sync',1,'adapter.webhook.sync/v1','adapter webhook pull #103','2026-12-17T00:00:00Z',NULL);
"#;

pub const MIGRATION_V63_SQL: &str = r#"
CREATE TABLE discovery_subnet_runs(id TEXT PRIMARY KEY,cidrs_json TEXT NOT NULL,ports_json TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('running','completed','failed')),total INTEGER NOT NULL,scanned INTEGER NOT NULL DEFAULT 0,found INTEGER NOT NULL DEFAULT 0,created_by TEXT NOT NULL,created_at TEXT NOT NULL,finished_at TEXT);
CREATE TABLE discovery_subnet_results(id TEXT PRIMARY KEY,run_id TEXT NOT NULL REFERENCES discovery_subnet_runs(id),ip TEXT NOT NULL,hostname TEXT NOT NULL DEFAULT '',open_ports_json TEXT NOT NULL DEFAULT '[]',guess TEXT NOT NULL DEFAULT '',created_at TEXT NOT NULL,UNIQUE(run_id,ip));
CREATE INDEX idx_discovery_subnet_results_ip ON discovery_subnet_results(ip);
ALTER TABLE adapters ADD COLUMN auto_create_endpoints INTEGER NOT NULL DEFAULT 0 CHECK(auto_create_endpoints IN (0,1));
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('discovery.subnet.scanned',1,'discovery.subnet.scanned/v1','subnet bulk discovery #105','2026-12-17T00:00:00Z',NULL);
INSERT OR IGNORE INTO event_schemas(event_type,version,schema_id,compatibility,created_at,superseded_by) VALUES ('discovery.subnet.imported',1,'discovery.subnet.imported/v1','subnet bulk discovery #105','2026-12-17T00:00:00Z',NULL);
"#;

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
    Migration {
        version: 4,
        description: "ITSM Step 4: problems, service requests, CMDB, service catalog, SLA evaluation, knowledge (problems, requests, generic approvals, CMDB classes/CIs/relationships/reconciliation, catalog items, SLA policies/calendars/evaluations, knowledge articles/revisions)",
        sql: MIGRATION_V4_SQL,
    },
    Migration {
        version: 5,
        description: "ITSM Step 4 fix: add updated_by to itsm_sla_policies and itsm_sla_calendars (v4 created the tables without it, but updatePolicy/updateCalendar write it — both methods failed with UNKNOWN until this migration)",
        sql: MIGRATION_V5_SQL,
    },
    Migration {
        version: 6,
        description: "ITSM Step 4 fix: add skipped_reason to itsm_request_tasks (updateTask required a reason when skipping, then discarded it — the reason was validated and never stored)",
        sql: MIGRATION_V6_SQL,
    },
    Migration {
        version: 7,
        description: "ITSM Step 5: universal event envelope + schema registry (141 event types at v1), per-consumer deliveries, ECA rules (4 seeded), Kafka config; outbox gains source/workspace/schema_id with in-place backfill",
        sql: MIGRATION_V7_SQL,
    },
    Migration {
        version: 8,
        description: "ITSM Step 6: global search (SQLite FTS5) — search_documents + standalone FTS5 table (no triggers), versioned search_mappings (v1 seeds), search_schema_versions, search_index_state; itsm.incident.sla_breached marked superseded by itsm.sla.breached",
        sql: MIGRATION_V8_SQL,
    },
    Migration {
        version: 9,
        description: "ITSM Step 7: adapter framework — versioned adapter registry (10 platforms seeded; generic-rest implemented, 8 platform adapters registered as not-implemented for Step 8, custom SDK post-v1), instances + connection tests + capabilities (spec §6.2 seven states), versioned mappings, 1:1 correlations, Layer-3 snapshots, sync runs, manual-review queue, unknown-field quarantine, generic OpenAPI connector definitions; 3 new event types (connection_tested, mapping_changed, review_required)",
        sql: MIGRATION_V9_SQL,
    },
    Migration {
        version: 10,
        description: "ITSM Step 8: external platform adapters (D-12 order) — 7 adapters flip to implemented v1.0.0 (ServiceNow Table API v2, Helix SaaS 26.2, Jira Cloud v3, ManageEngine v3, Ivanti OData v2, Freshservice v2, SolarWinds v2.1); SMAX stays not-implemented, gated (S-08: no version floor pinnable from verified docs). Registry rows only; no tables added, no instance/mapping/correlation data touched.",
        sql: MIGRATION_V10_SQL,
    },
    Migration {
        version: 11,
        description: "ITSM Step 9: intelligence foundation — provider registry (rules implemented; laya-onnx + onnx-local not-configured stubs), versioned use-case registry (duplicate detection + classification active on rules; change.risk gated), model registry / model cards (2 seeded rule-pack cards, active), decision records with provenance, append-only feedback, versioned datasets (train/calibration/held-out), evaluation runs.",
        sql: MIGRATION_V11_SQL,
    },
    Migration {
        version: 12,
        description: "ITSM Step 10: Laya prototype (evaluation-only) — prototype checkpoint identity registry (classic checkpoints only, opset 18, no artifact bundled) and prototype harness runs (rules-baseline metrics + calibration/abstention analysis vs the Step 9 baseline; runs against a not-configured provider recorded as blocked with the reason, never faked).",
        sql: MIGRATION_V12_SQL,
    },
    Migration {
        version: 13,
        description: "ITSM Step 11: Elasticsearch provider — search_elasticsearch_config (disabled by default; API key by secret reference only, never a value), search_elasticsearch_state (cached last-known state + last indexed event id + counts), search_es_pending (dual-write retry queue, never silently dropped), search_es_doc_versions (idempotent version guard; deletes win over earlier upserts), search_schema_versions gains the elasticsearch provider row (v1, index molecule_itsm_v1).",
        sql: MIGRATION_V13_SQL,
    },
    Migration {
        version: 14,
        description: "ITSM Step 12: advanced intelligence — intel_comparisons (rules-baseline vs configured providers on held-out data; not-configured providers recorded blocked, never faked), intel_calibrations (temperature-scaling fits on calibration-split data; classification not-applicable, blocked/insufficient-data recorded honestly; fitted values are analysis artifacts, never applied to live decisions), intel_gate_verdicts (S-14 change-risk gate verdicts with per-condition evidence), change.risk gains Step 12 gate defaults (minHistoryPerClass 30, evaluation thresholds, min_data 30).",
        sql: MIGRATION_V14_SQL,
    },
    Migration {
        version: 15,
        description: "ITSM Step 13: hardening — users.must_change_password (password-change-required flow), security_events.acknowledged_by/acknowledged_at (security-event acknowledge), event_schemas rows for molecule.security.user_deleted / password_reset / mfa_reset / security_event_acknowledged.",
        sql: MIGRATION_V15_SQL,
    },
    Migration {
        version: 16,
        description: "ITSM Step 14: workflow foundation — workflow_definitions (versioned) / workflow_instances (idempotent start) / workflow_steps / workflow_timers / workflow_signals, 20 molecule.workflow.* event_schemas rows, workflow:* permission grants, 9 seeded workflow definitions.",
        sql: MIGRATION_V16_SQL,
    },
    Migration {
        version: 17,
        description: "Kafka event catalogue expansion (proposal §4): 181 new event_schemas rows (185 proposed minus 4 audit drops — ci.discovered, ci.reconciliation_conflict, record_quarantined, definition_deprecated), 3 nullable outbox envelope columns (trace_id, idempotency_key, data_classification); Relay Step 16's migration becomes v18",
        sql: MIGRATION_V17_SQL,
    },
    Migration {
        version: 18,
        description: "ITSM Step 16: Local Relay (lab-only) — device_endpoints / device_platform_facts / device_credentials / device_platform_capabilities (IOS-XE seed only, verified_at NULL) / relay_groups (+ rollout_stage, lab_only) / relay_group_members / relays / relay_jobs / relay_host_keys / device_evidence, 58 molecule.relay.* + itsm.cmdb.* event_schemas rows, relay:* permission grants.",
        sql: MIGRATION_V18_SQL,
    },
    Migration {
        version: 19,
        description: "ITSM Step 17: pre/post checks + TextFSM templates — check_packs / check_pack_versions / check_runs / check_results / check_snapshots / textfsm_templates / textfsm_template_versions / check_command_allowlist, 16 molecule.checks.* + molecule.textfsm.* event_schemas rows, checks:* permission grants, EOS capability row (verified_at NULL), built-in template seeds (ntc-templates 9.4.1 subset + Molecule passwords template) + Appendix A password-encryption pack v1, itsm_changes check-gate columns, search mappings for check_pack/check_run/textfsm_template.",
        sql: MIGRATION_V19_SQL,
    },
    Migration {
        version: 20,
        description: "Step 17 release: explicit credential rotation — device_credentials gains superseded_by / revoked_at / superseded_at, relay_jobs gains credential_id (nullable, no backfill), molecule.relay.credential_rotated v1 registered. No new permission (relay:manage covers relay.device.rotateCredential).",
        sql: MIGRATION_V20_SQL,
    },
    Migration {
        version: 21,
        description: "Issue #17: FortiOS as a Relay platform (v0, EXPERIMENTAL — Drones emulator only) — 2 builtin FortiOS TextFSM templates + versions (7.4.x, Drones DRN-FGT), fortios-device-health pack v1 (published), 3 allowlist rows, fortios device_platform_capabilities row (verified_at NULL), relays.capabilities_json TEXT (nullable) for worker capability advertisement. No new event types.",
        sql: MIGRATION_V21_SQL,
    },
    Migration {
        version: 22,
        description: "Issue #15: seeded relay steps missing capability — workflow_definitions gains version-2 rows for wf-standard-change-execution and wf-emergency-change (their relay.job.submit step now carries capability config.backup); v1 rows are kept (definitions are append-only). No new tables, no new event types, no new permission. (Issue #9 was slated to take v22; it moves to v23.)",
        sql: MIGRATION_V22_SQL,
    },
    Migration {
        version: 24,
        description: "Automation Studio Phase 1 (issue #26): workflow_definitions gains schema_version INTEGER NOT NULL DEFAULT 0 (0 = legacy, 1 = molecule-flow/1); new workflow_catalogue table (version PK, catalogue_json, created_at) seeded deterministically with catalogue v1 (13 actions, 13 NEVER entries, control steps, trigger types, 9 expression operators, 4 Relay capabilities). v23 stays reserved for issue #9. No new event types, no new permissions.",
        sql: MIGRATION_V24_SQL,
    },
    Migration {
        version: 25,
        description: "Automation Studio Phase 2 W1 (issue #26, D-1 to D-15 agreed with D-14 amended nullable): migration v25 - 7 new tables (workflow_exec_nodes, workflow_branch_decisions, workflow_loop_items, workflow_instance_inputs, workflow_trigger_archive, workflow_variables, workflow_reconciliation_verdicts); relay_jobs.logical_operation_id + reconciliation_status; 11 workflow_instances additions; catalogue v2 seed (Relay relay.job.submit idempotencySupport/reconciliationSupport none/none; matches/changed operators supported:false); workflow:recover Admin-only grant; 5 new event types (424 -> 429). workflow_steps untouched; no backfill; new tables start empty.",
        sql: MIGRATION_V25_SQL,
    },
    Migration {
        version: 26,
        description: "Automation Studio Phase 2 W8 (issue #26): migration v26 - one event registration only (the W7 deviation): molecule.workflow.compensation.unblocked v1 (B5 contract matrix §6 steps 4–5; emission wired in W8, same tx as the phase move + audit). No table, no column, no permission, no seed change. Event registry 429 -> 430. v23 stays reserved for issue #9.",
        sql: MIGRATION_V26_SQL,
    },
    Migration {
        version: 27,
        description: "Self-update (issue #35): migration v27 - one new table (update_operations, the durable staged-update operation record: state + per-stage result JSON + release manifest + failure reason); update:admin Admin-only grant. No event-type registration (audit chain + durable row carry the audit). No seed change. v23 stays reserved for issue #9.",
        sql: MIGRATION_V27_SQL,
    },
    Migration {
        version: 28,
        description: "Automation Studio Phase 2 W9 (issue #26, Gate 4): migration v28 - catalogue v3 seed (7 new v1 expression operators: not_in, missing, is_empty, is_true, is_false, starts_with, ends_with; matches/changed stay supported:false, deferred to v1.1, G4-OD-1/G4-OD-3). Catalogue v2 rows kept (append-only by version). No table, no column, no event type, no permission. v23 stays reserved for issue #9.",
        sql: MIGRATION_V28_SQL,
    },
    Migration {
        version: 29,
        description: "Vault Phase 1 (issue #36, plan v0.22): migration v29 - envelope encryption schema (secrets becomes the logical record with legacy_value_enc staged for the startup re-wrap; secret_versions with material-nullability CHECK, secret_bindings + binding-migration progress/state, kek_versions/kek_rotations, vault_counters, vault audit tables (attempts, pending outcomes, state with consecutive_audit_write_failures + audit_state_seq, aggregates, aggregate events, failure replay, chain checkpoints), vault_key_imports, vault_leases, vault_config); vault:admin + vault:use Admin-only; 6 new event types (430 -> 436). v23 stays reserved for issue #9.",
        sql: MIGRATION_V29_SQL,
    },
    Migration {
        version: 30,
        description: "Verification loop (#1 Step 18 verify.run, plan §4 V1/D-V11-D-V14): migration v30 - itsm_changes check_post/check_final verdict+run linkage, structured verification_failure_reason and rollback lifecycle fields; check_runs parent_run_id, template_versions_json pin record, mode, configuration/operational dimension states, auth-context/pre-run/targets/parameters; check_results per-check soak_due_at/soak_run_id/dimension/soak lease state; check_auth_contexts (bounded 24 h durable authorization), check_rollbacks (monolithic restore record, per-device outcomes), workflow_check_attachments index (#22, definition version authoritative); catalogue v4 seed (15 actions incl. checks.precheck.run/checks.verify.run, relayCapabilities incl. verify.run; v1-v3 rows kept). No new event types, no new permission. v23 stays reserved for issue #9.",
        sql: MIGRATION_V30_SQL,
    },
    Migration {
        version: 31,
        description: "Inventory minimal (#30): inventory_items declared/observed, external mapping + projection target tables (shape only), catalogue v5 inventory.device.get/list/observe typed step-I/O. Reuse itsm.cmdb perms. No events.",
        sql: MIGRATION_V31_SQL,
    },
    Migration {
        version: 32,
        description: "SLA P0 (#58): pinned policy/calendar baseline on evaluations (versions, target, warning, pause behaviour, calendar snapshot); persisted pause start/source + last SLA status on incidents/requests",
        sql: MIGRATION_V32_SQL,
    },
    Migration {
        version: 33,
        description: "Pending Approvals P0 (#60): CAS version on generic + change approval instances",
        sql: MIGRATION_V33_SQL,
    },
    Migration {
        version: 34,
        description: "Qapp v1 (#31): versioned definitions, immutable published versions, run records, qapp permissions/events, catalogue v6 qapp.run (propose-only, simulation never executes)",
        sql: MIGRATION_V34_SQL,
    },
    Migration {
        version: 35,
        description: "Assurance #82: intent check definitions/versions/runs/schedules, assurance permissions/events, catalogue v7 check.run gate",
        sql: MIGRATION_V35_SQL,
    },
    Migration {
        version: 36,
        description: "Git module S1 core (#78, transport OFF): git repos/refs-cache/push-operations/protection/quota/consumer-pins/backup-journal, git permissions (Approver none), git events, search names-only mapping, catalogue v8 git.read pinned",
        sql: MIGRATION_V36_SQL,
    },
    Migration {
        version: 37,
        description: "API tokens T1 (#34, no transport): api_tokens (prefix clear, salted SHA-256 secret, mandatory expiry, quarantine), api_token_policy singleton, api_posture surfaces seeded disabled, api:admin Admin-only (68 -> 69 permissions)",
        sql: MIGRATION_V37_SQL,
    },
    Migration {
        version: 38,
        description: "Git smart HTTP T2 (#34/#78): api_posture gains ack_cidr (plaintext-ack source CIDR scope, plan v2 5.3). Additive column only; posture still seeded disabled, transport default off.",
        sql: MIGRATION_V38_SQL,
    },
    Migration {
        version: 39,
        description: "Durable auth-failure lockout (#34 T2 enable gate): api_auth_failures per (source,prefix) so token verify lockout survives restart. Additive table only; no secret material.",
        sql: MIGRATION_V39_SQL,
    },
    Migration {
        version: 40,
        description: "Public API substrate T3 (#34): api_idempotency dedicated retained-result replay table (24h), keyed (token_id,idempotency_key). Additive only; api posture still seeded disabled.",
        sql: MIGRATION_V40_SQL,
    },
    Migration {
        version: 41,
        description: "Git S4 hardening (#78): git_consumer_pins.diverged_notified_head dedup marker for git.consumer.diverged transitions, git.backup.restored + git.quarantine.purged event schemas. Additive only.",
        sql: MIGRATION_V41_SQL,
    },
    Migration {
        version: 42,
        description: "Canonical lightweight SoT core T1 (#83): sites/devices/interfaces/prefixes/IPs/VLANs/VRFs desired state, tags, typed custom fields (#32), field provenance/authority, observed/external values, immutable snapshots; sot:read/write/admin (69 -> 72 permissions), sot events, search names-only",
        sql: MIGRATION_V42_SQL,
    },
    Migration {
        version: 43,
        description: "Changeset spine T2 (#83): changesets/targets/runs, leases+fencing, write-ahead journal, idempotency; spine:read/write/approve/admin (72 -> 76 permissions), spine events, noop driver only",
        sql: MIGRATION_V43_SQL,
    },
    Migration {
        version: 44,
        description: "Adapters T3 (#83): typed adapter connections (NetBox/Nautobot/GitHub/GitLab/Jira/ServiceNow/AWX/Custom), vault-ref credentials, bindings, sync runs, drift conflicts; adapter:read/write/admin (76 -> 79 permissions), adapter events, NetBox read sync",
        sql: MIGRATION_V44_SQL,
    },
    Migration {
        version: 45,
        description: "Config T4 (#83): Jinja var sets with protected precedence, frozen git-pinned renders + artifacts, drift reports; config:read/write/admin (79 -> 82 permissions), config events, strict sandboxed minijinja render, no device push",
        sql: MIGRATION_V45_SQL,
    },
    Migration {
        version: 46,
        description: "Config-push T5 (#83): native config-push driver envelope/kill-switch/lab-simulated transport (EOS full, IOS degraded, FortiOS refused; Relay config.apply does not exist), push records hashes-only; push:read/write/admin (82 -> 85 permissions), push events",
        sql: MIGRATION_V46_SQL,
    },
    Migration {
        version: 47,
        description: "Automation T6 (#83): lightweight AWX read-only ansible-local (lab-simulated runner, EE sandbox plan) + awx-remote launch/poll; git-pinned scanned playbooks, frozen inventory, typed vars, EE digest required, redacted artifacts; automation:read/write/admin (85 -> 88 permissions), automation events",
        sql: MIGRATION_V47_SQL,
    },
    Migration {
        version: 48,
        description: "Writeback T7 (#83): governed NetBox update-only single-object molecule_* custom fields; field registry, human-confirmed PK bindings, immutable manifest/dry-run proposals, durable outbox, lab-simulated objects; writeback:read/write/admin (88 -> 91 permissions), writeback events",
        sql: MIGRATION_V48_SQL,
    },
    Migration {
        version: 49,
        description: "Discovery T8 (#83): signed frozen scope <=256 literal RFC1918/ULA, SSH22 hostkey pin + SNMPv3 authPriv typed collectors, vault refs <=2 auth, facts-only drafts 7d SoD promotion to SoT draft, breaker/unknown, lab-simulated targets; discovery:read/write/admin (91 -> 94 permissions), discovery events",
        sql: MIGRATION_V49_SQL,
    },
    Migration {
        version: 50,
        description: "Queen T9 (#83): in-process notification-only typed event distribution; durable outbox with dedupe, subscriptions, claim leases + fencing, bounded attempts to DLQ, 7d bounded replay, kill switch; queen:read/write/admin (94 -> 97 permissions), queen events",
        sql: MIGRATION_V50_SQL,
    },
    Migration {
        version: 51,
        description: "Transports #86 phase 1: simulated/shadow/real mode frozen into signed discovery scope+run+draft, per-transport enable flags default off (ssh/snmpv3/relay/netbox), kill switch, settings change ledger; real SSH discovery client (pinned host key, fixed commands), SNMPv3/Relay/NetBox unavailable honest; transport:read/admin (97 -> 99 permissions), transport events",
        sql: MIGRATION_V51_SQL,
    },
    Migration {
        version: 52,
        description: "E2E seed: eos-device-health check pack v1 published (reachability + interfaces-up; no show_version parse assert)",
        sql: MIGRATION_V52_SQL,
    },
    Migration {
        version: 53,
        description: "#86 eAPI endpoint tls_verify column (default 1; false = explicit lab opt-out, eapi transport only)",
        sql: MIGRATION_V53_SQL,
    },
    Migration {
        version: 54,
        description: "GitOps #82 local E2E: gitops_pipelines (built-in Git repo/path/ref pinned to spine changeset + local ITSM change) + gitops_events journal; reuses spine:* permissions, gitops events for Queen notification only; external AWX/ServiceNow/NetBox/Gitea remain optional adapters",
        sql: MIGRATION_V54_SQL,
    },
    Migration {
        version: 55,
        description: "GitOps #82 running-config-in-Git: gitops_pipelines.running_config_json (intent runningConfig config + pre/post snapshot commit/state); real-device driver relay-apply via Relay config.apply typed ops, snapshot via config.fetch evidence committed to built-in Git repo",
        sql: MIGRATION_V55_SQL,
    },
    Migration {
        version: 56,
        description: "GitOps #82 Part 3 user-VLAN scenario (local inbuilt): gitops_pipelines.scenario_json + gitops_prs/gitops_pr_comments PR-lite over built-in Git; SoT draft->active VLAN/prefix reservation and local ITSM scheduled->implement->closed lifecycle reused",
        sql: MIGRATION_V56_SQL,
    },
    Migration {
        version: 57,
        description: "#99 netsot adapter type (any-vendor SoT canonical API sync into local SoT GUI; draft import/conflicts/provenance/partial abort)",
        sql: MIGRATION_V57_SQL,
    },
    Migration {
        version: 58,
        description: "#99 Relay-mediated netsot transport (adapters.transport direct|relay; relay = typed sot.fetch, fail-closed)",
        sql: MIGRATION_V58_SQL,
    },
    Migration {
        version: 59,
        description: "#100 itsm-bridge adapter type (any-vendor ITSM canonical API; incident/change/approval mirror into tickets GUI, staged approvals SoD, gated comment/transition/approval writeback; approval-decide not live-verified)",
        sql: MIGRATION_V59_SQL,
    },
    Migration {
        version: 60,
        description: "#101 ITSM auto-trigger (wirings + idempotent triggers on implement window, approval SoD, workflow start, close-loop/comment-writeback default off) + sync pagination/batch",
        sql: MIGRATION_V60_SQL,
    },
    Migration {
        version: 61,
        description: "#102 adapter sync cron tasks (adapter_sync_crons: 5-field UTC cron, enabled, claim lease, last/next/status; scheduler tick runs adapter.sync; Cron Tasks GUI tab)",
        sql: MIGRATION_V61_SQL,
    },
    Migration {
        version: 62,
        description: "#103 adapter webhook pull (adapter_webhooks + replay dedupe: HMAC-signed inbound webhook per adapter, secret in vault shown once, 10s debounce coalesce, scheduler tick runs adapter.sync; cron stays fallback)",
        sql: MIGRATION_V62_SQL,
    },
    Migration {
        version: 63,
        description: "#105 subnet bulk discovery (discovery_subnet_runs/results, /22 cap, bulk CI+Relay endpoint+shared credential profile import, CSV import) + adapters.auto_create_endpoints (NetBox/netsot sync auto-create endpoints option)",
        sql: MIGRATION_V63_SQL,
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

// ---------------------------------------------------------------------------
// Docker adapter #35 (D9 item 6): migration allowed-operations
// invariant. The runner validates each migration BEFORE its
// transaction begins against an explicit allowed set; anything
// unrecognised or non-transactional is rejected by default.
// Validation parses statements (comments and string/quoted
// literals are stripped safely, so formatting cannot smuggle a
// construct past it), never substrings.
//
// Allowed kinds — exactly the kinds v1–v28 actually use, verified
// by inspection of every migration's statements:
//   CREATE TABLE / CREATE INDEX / CREATE UNIQUE INDEX /
//   CREATE VIRTUAL TABLE, ALTER TABLE .. ADD [COLUMN],
//   INSERT [OR conflict-clause] INTO, UPDATE [OR conflict-clause].
// Explicit additions beyond the plan's named set: CREATE UNIQUE
// INDEX (used by v17/v19 partial-unique indexes; same transactional
// kind as CREATE INDEX) and the OR conflict clauses on
// INSERT/UPDATE (INSERT OR IGNORE is the seed idiom throughout).
// Explicit additions at integration with vault v29 (#36): DROP
// TABLE and ALTER TABLE .. RENAME TO, used only as the SQLite
// table-rebuild idiom (CREATE new / INSERT..SELECT / DROP old /
// RENAME) — transactional, and the verified pre-migration backup
// precedes any gated migration run. DROP INDEX/VIEW/TRIGGER and
// ALTER .. DROP COLUMN stay rejected.
// Deliberately NOT allowed: DELETE, REPLACE (deletes on
// conflict), CREATE TRIGGER/VIEW, PRAGMA, VACUUM, ATTACH/DETACH,
// explicit transaction control, WITH/CTE-prefixed writes, SELECT.
// A future kind joins only by explicit addition here with
// reviewer-visible justification.
// ---------------------------------------------------------------------------

/// Split migration SQL into statements, stripping `--`/`/* */`
/// comments and replacing string/quoted-identifier literals with
/// placeholders so their contents can neither hide a statement
/// boundary nor fake a keyword.
fn split_statements(sql: &str) -> Result<Vec<String>, String> {
    let bytes = sql.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        match (b, next) {
            (b'-', Some(b'-')) => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                current.push(' ');
            }
            (b'/', Some(b'*')) => {
                i += 2;
                let mut closed = false;
                while i + 1 < bytes.len() {
                    if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        i += 2;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return Err("unterminated block comment in migration SQL".to_string());
                }
                current.push(' ');
            }
            (b'\'', _) => {
                // String literal; '' is an escaped quote.
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\'' {
                        if bytes.get(i + 1) == Some(&b'\'') {
                            i += 2;
                        } else {
                            i += 1;
                            closed = true;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                if !closed {
                    return Err("unterminated string literal in migration SQL".to_string());
                }
                current.push_str("''");
            }
            (b'"', _) | (b'`', _) => {
                let quote = b;
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == quote {
                        if bytes.get(i + 1) == Some(&quote) {
                            i += 2;
                        } else {
                            i += 1;
                            closed = true;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                if !closed {
                    return Err("unterminated quoted identifier in migration SQL".to_string());
                }
                current.push_str("\"ident\"");
            }
            (b'[', _) => {
                while i < bytes.len() && bytes[i] != b']' {
                    i += 1;
                }
                if i >= bytes.len() {
                    return Err("unterminated [identifier] in migration SQL".to_string());
                }
                i += 1;
                current.push_str("\"ident\"");
            }
            (b';', _) => {
                out.push(std::mem::take(&mut current));
                i += 1;
            }
            _ => {
                // Copy one UTF-8 scalar.
                let rest = &sql[i..];
                let c = rest.chars().next().unwrap_or(' ');
                current.push(c);
                i += c.len_utf8();
            }
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    Ok(out)
}

fn statement_words(stmt: &str) -> Vec<String> {
    stmt.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_uppercase())
        .collect()
}

/// Validate one migration's SQL against the allowed-operations
/// set. Kind-level validation only: syntax errors inside an
/// allowed kind still fail (and roll back) in the transaction.
pub fn validate_migration_sql(sql: &str) -> Result<(), String> {
    for stmt in split_statements(sql)? {
        let words = statement_words(&stmt);
        if words.is_empty() {
            continue;
        }
        let w = |i: usize| words.get(i).map(|s| s.as_str()).unwrap_or("");
        let allowed = match w(0) {
            "CREATE" => match w(1) {
                "TABLE" | "INDEX" | "VIRTUAL" => w(1) != "VIRTUAL" || w(2) == "TABLE",
                // Explicit addition: CREATE UNIQUE INDEX (v17/v19).
                "UNIQUE" => w(2) == "INDEX",
                _ => false,
            },
            "ALTER" => {
                // ALTER TABLE <name> ADD [COLUMN] ... | RENAME TO <name>
                w(1) == "TABLE" && (w(3) == "ADD" || (w(3) == "RENAME" && w(4) == "TO"))
            }
            // Table-rebuild idiom only (vault v29); see header note.
            "DROP" => w(1) == "TABLE",
            "INSERT" => {
                w(1) == "INTO"
                    || (w(1) == "OR"
                        && matches!(w(2), "IGNORE" | "ABORT" | "FAIL" | "ROLLBACK")
                        && w(3) == "INTO")
            }
            "UPDATE" => {
                // UPDATE [OR conflict] <table> SET ...
                let set_at = if w(1) == "OR" { 4 } else { 2 };
                words.get(set_at).map(|s| s.as_str()) == Some("SET")
                    && (w(1) != "OR" || matches!(w(2), "IGNORE" | "ABORT" | "FAIL" | "ROLLBACK"))
            }
            _ => false,
        };
        if !allowed {
            return Err(format!(
                "statement kind '{} {}' is not in the migration allowed-operations set",
                w(0),
                w(1)
            ));
        }
    }
    Ok(())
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
            // v56 only: the original parent-only rebuild failed
            // live on populated gitops_events and was replaced
            // before applying there; a DB that did apply it has
            // the identical schema (see MIGRATION_V56_SQL docs).
            Some(old)
                if m.version == 56 && old == MIGRATION_V56_SUPERSEDED_CHECKSUM =>
            {
                continue
            }
            Some(old) => {
                return Err(EngineError::Migration(format!(
                    "migration v{} checksum mismatch (recorded {old}, code has {}): \
                     an applied migration was edited; write a new migration instead",
                    m.version,
                    checksum(m),
                )));
            }
            None => {
                // D9 item 6: reject disallowed operations before
                // this migration's transaction begins.
                validate_migration_sql(m.sql).map_err(|e| {
                    EngineError::Migration(format!(
                        "migration v{} ({}): rejected before applying: {e}",
                        m.version, m.description
                    ))
                })?;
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
    fn v15_adds_step13_columns_and_event_registry() {
        // Fresh DB: the Step 13 columns exist and the four new
        // security event types are registered (fail-closed emission
        // needs the registry row).
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn).unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('users') WHERE name = 'must_change_password'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "missing users.must_change_password");
        for col in ["acknowledged_by", "acknowledged_at"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('security_events') WHERE name = ?1",
                    params![col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing security_events.{col}");
        }
        for event_type in [
            "molecule.security.user_deleted",
            "molecule.security.password_reset",
            "molecule.security.mfa_reset",
            "molecule.security.security_event_acknowledged",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM event_schemas WHERE event_type = ?1 AND version = 1",
                    params![event_type],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing event_schemas row for {event_type}");
        }
    }

    #[test]
    fn v17_adds_kafka_expansion_registry_and_envelope_columns() {
        // Fresh DB: v28 is now the latest migration, so this test
        // asserts the v17 effects against the full run — the 181 §4
        // event types are registered (185 proposed minus the 4 audit
        // drops), the 4 dropped names are absent, and the outbox gains
        // the 3 nullable envelope columns (no backfill, no NOT NULL).
        let mut conn = Connection::open_in_memory().unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(applied.last(), Some(&63));
        assert_eq!(latest_version(), 63);
        let registry: i64 = conn
            .query_row("SELECT COUNT(*) FROM event_schemas", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            registry, 541,
            "481 through v44 + 6 config v45 + 3 push v46 + 2 automation v47 + 9 writeback v48 + 7 discovery v49 + 7 queen v50 + 2 transport v51 + 6 gitops v54 + 3 itsm-bridge v59 + 4 itsm auto-trigger v60 + 4 adapter cron v61 + 5 adapter webhook v62"
        );
        for col in ["trace_id", "idempotency_key", "data_classification"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('itsm_outbox') WHERE name = ?1",
                    params![col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing itsm_outbox.{col}");
            let notnull: i64 = conn
                .query_row(
                    "SELECT \"notnull\" FROM pragma_table_info('itsm_outbox') WHERE name = ?1",
                    params![col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(notnull, 0, "itsm_outbox.{col} must be nullable");
        }
        for event_type in [
            "itsm.sla.paused",
            "itsm.sla.resumed",
            "itsm.knowledge.submitted_for_review",
            "itsm.knowledge.archived",
            "itsm.knowledge.expired",
            "itsm.knowledge.feedback_recorded",
            "molecule.security.session_created",
            "itsm.approval.delegated",
            "itsm.integration.instance_updated",
            "molecule.workflow.step_skipped",
            "itsm.notification.delivery.cancelled",
            "molecule.network.aaa_config_verified",
            "itsm.sync.batch_started",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM event_schemas WHERE event_type = ?1 AND version = 1",
                    params![event_type],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing event_schemas row for {event_type}");
        }
        // The 4 audit drops are in neither the registry nor v17.
        for dropped in [
            "itsm.cmdb.ci.discovered",
            "itsm.cmdb.ci.reconciliation_conflict",
            "itsm.sync.record_quarantined",
            "itsm.customfield.definition_deprecated",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM event_schemas WHERE event_type = ?1",
                    params![dropped],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 0, "dropped event {dropped} must not be registered");
        }
        // §5 proposed names are catalogue-only: not registered.
        // (molecule.relay.job.created was §5 proposed at v17 time
        // but is registered by v18 now, so it is not listed here.)
        for proposed in [
            "molecule.relay.job.progressed",
            "molecule.discovery.run.started",
            "molecule.monitoring.alert.created",
            "itsm.asset.created",
            "molecule.securityops.finding.created",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM event_schemas WHERE event_type = ?1",
                    params![proposed],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 0, "proposed §5 event {proposed} must not be registered");
        }
    }

    #[test]
    fn v20_adds_credential_rotation_columns_and_event() {
        // Fresh DB: v28 is now the latest migration, so this test
        // asserts the v20 effects against the full run. The three
        // device_credentials lineage columns and relay_jobs.
        // credential_id are all nullable with no backfill, and
        // molecule.relay.credential_rotated is registered at v1.
        let mut conn = Connection::open_in_memory().unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(applied.last(), Some(&63));
        assert_eq!(latest_version(), 63);
        for (table, col) in [
            ("device_credentials", "superseded_by"),
            ("device_credentials", "revoked_at"),
            ("device_credentials", "superseded_at"),
            ("relay_jobs", "credential_id"),
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
                    params![table, col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing {table}.{col}");
            let notnull: i64 = conn
                .query_row(
                    "SELECT \"notnull\" FROM pragma_table_info(?1) WHERE name = ?2",
                    params![table, col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(notnull, 0, "{table}.{col} must be nullable");
        }
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM event_schemas WHERE event_type = 'molecule.relay.credential_rotated' AND version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            n, 1,
            "missing event_schemas row for molecule.relay.credential_rotated"
        );
    }

    #[test]
    fn v16_adds_workflow_tables_events_grants_and_seeds() {
        // Fresh DB: the five workflow tables exist, all 20
        // molecule.workflow.* event types are registered (fail-closed
        // emission needs the registry row), the workflow permission
        // grants are seeded, and the 9 seed definitions exist,
        // enabled, at version 1.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn).unwrap();
        for t in [
            "workflow_definitions",
            "workflow_instances",
            "workflow_steps",
            "workflow_timers",
            "workflow_signals",
            "device_endpoints",
            "device_platform_facts",
            "device_credentials",
            "device_platform_capabilities",
            "relay_groups",
            "relay_group_members",
            "relays",
            "relay_jobs",
            "relay_host_keys",
            "device_evidence",
        ] {
            assert!(table_exists(&conn, t).unwrap(), "missing table {t}");
        }
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM event_schemas WHERE event_type LIKE 'molecule.workflow.%' AND version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        // v16 seeded 20 workflow types; v17 (Kafka expansion) adds 14
        // more (step_skipped, step_timed_out, instance_paused/resumed,
        // definition_archived/published, version_activated, and others);
        // v25 (Phase 2) adds 5 more (node.uncertain, node.reconciled,
        // compensation.started/.completed, recovered); v26 (Phase 2
        // W8) adds 1 more (compensation.unblocked — the W7 deviation).
        assert_eq!(
            n, 40,
            "expected 40 molecule.workflow.* event types, got {n}"
        );
        for (role, perm) in [
            ("Admin", "workflow:read"),
            ("Admin", "workflow:manage"),
            ("Admin", "workflow:signal"),
            ("Network Engineer-Operator", "workflow:read"),
            ("Network Engineer-Operator", "workflow:signal"),
            ("Read-Only", "workflow:read"),
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM role_permissions WHERE role = ?1 AND permission = ?2",
                    params![role, perm],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing grant {role} / {perm}");
        }
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_definitions WHERE version = 1 AND enabled = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 9, "expected 9 seeded workflow definitions, got {n}");
        // Every seed trigger event type is registered, and every seed
        // step type is a Step 14 action type (no dangling references).
        let mut stmt = conn
            .prepare("SELECT id, trigger_json, steps_json FROM workflow_definitions")
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .unwrap();
        for row in rows {
            let (id, trigger_json, steps_json) = row.unwrap();
            let trigger: serde_json::Value = serde_json::from_str(&trigger_json).unwrap();
            let event_type = trigger["eventType"].as_str().unwrap().to_string();
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM event_schemas WHERE event_type = ?1 AND version = 1",
                    params![event_type],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(
                n, 1,
                "seed {id} triggers on unregistered event '{event_type}'"
            );
            let steps: serde_json::Value = serde_json::from_str(&steps_json).unwrap();
            let mut all: Vec<serde_json::Value> =
                steps["steps"].as_array().cloned().unwrap_or_default();
            all.extend(
                steps["compensation"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            );
            for step in all {
                let t = step["type"].as_str().unwrap_or("?");
                assert!(
                    crate::workflow::is_supported_action_type(t)
                        || crate::workflow::is_never_action_type(t),
                    "seed {id} step '{}' has unknown action type '{t}'",
                    step["key"].as_str().unwrap_or("?")
                );
            }
        }
    }

    #[test]
    fn v15_db_upgrades_to_latest_with_user_data_intact() {
        // Simulate a Step 13 database: v1–v15 applied, with a real
        // user row; only v16, v17 and v18 are newly applied and the row survives.
        let mut conn = Connection::open_in_memory().unwrap();
        let upto15: Vec<Migration> = MIGRATIONS[..15].to_vec();
        run_migrations_with(&mut conn, &upto15).unwrap();
        conn.execute(
            "INSERT INTO users(username, display_name, password_hash, mfa_secret_enc, mfa_enabled, recovery_codes_json, status, roles_json, created_at, last_login_at, failed_attempts, locked_until) VALUES ('op1', 'Operator One', 'phc', NULL, 0, '[]', 'active', '[\"Operator\"]', '2026-12-01T00:00:00Z', NULL, 0, NULL)",
            [],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37,
                38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        let status: String = conn
            .query_row("SELECT status FROM users WHERE username = 'op1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(status, "active");
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
    }

    #[test]
    fn v14_db_upgrades_to_latest_with_user_data_intact() {
        // Simulate a Step 12 database: v1–v14 applied, with a real
        // user row and a security event; only v15, v16, v17 and v18 are
        // newly applied and both rows survive, with the new columns
        // defaulted (must_change_password 0, acknowledgement NULL).
        let mut conn = Connection::open_in_memory().unwrap();
        let upto14: Vec<Migration> = MIGRATIONS[..14].to_vec();
        run_migrations_with(&mut conn, &upto14).unwrap();
        conn.execute(
            "INSERT INTO users(username, display_name, password_hash, mfa_secret_enc, mfa_enabled, recovery_codes_json, status, roles_json, created_at, last_login_at, failed_attempts, locked_until) VALUES ('op1', 'Operator One', 'phc', NULL, 0, '[]', 'active', '[\"Operator\"]', '2026-12-01T00:00:00Z', NULL, 0, NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO security_events(id, event_type, severity, actor, detail, timestamp) VALUES ('ev-1', 'account-locked', 'warning', 'op1', 'locked', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36,
                37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        let (flag, status): (i64, String) = conn
            .query_row(
                "SELECT must_change_password, status FROM users WHERE username = 'op1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(flag, 0);
        assert_eq!(status, "active");
        let (by, at): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT acknowledged_by, acknowledged_at FROM security_events WHERE id = 'ev-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(by, None);
        assert_eq!(at, None);
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
    }


    #[test]
    fn v42_migrates_inventory_to_draft_sot_devices() {
        // #83 T1 migration gate: pre-v42 inventory (incl. duplicate
        // names + duplicate serials) copies into SoT as draft,
        // never failing the migration, source rows untouched.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations_with(&mut conn, &MIGRATIONS[..MIGRATIONS.len() - 22]).unwrap(); // pre-v42 fixture
        for (id, name, serial) in [
            ("11111111-aaaa", "core-sw", "SN1"),
            ("22222222-bbbb", "core-sw", "SN1"),
            ("33333333-cccc", "edge-rtr", "SN2"),
        ] {
            conn.execute(
                "INSERT INTO inventory_items(id,kind,name,site,declared_json,observed_json,created_at,updated_at) VALUES(?1,'switch',?2,'pune',?3,'{}','2026-12-01T00:00:00Z','2026-12-01T00:00:00Z')",
                params![id, name, format!(r#"{{"vendor":"Cisco","serial":"{serial}","managementIp":"10.0.0.1"}}"#)],
            ).unwrap();
        }
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(applied, vec![42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63]);
        let rows: Vec<(String, String, Option<String>)> = {
            let mut st = conn.prepare(
                "SELECT name,status,serial FROM sot_devices ORDER BY id").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap().collect::<Result<_, _>>().unwrap()
        };
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(rows.iter().all(|r| r.1 == "draft"));
        assert_eq!(rows[0].0, "core-sw");
        assert!(rows[1].0.starts_with("core-sw ("), "dup name suffixed: {rows:?}");
        assert_eq!(rows[0].2, None, "duplicate serial nulled");
        assert_eq!(rows[1].2, None);
        assert_eq!(rows[2].2.as_deref(), Some("SN2"));
        let prov: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sot_field_provenance WHERE source='external' AND source_system='inventory'",
            [], |r| r.get(0)).unwrap();
        assert_eq!(prov, 3);
        let inv: i64 = conn.query_row("SELECT COUNT(*) FROM inventory_items", [], |r| r.get(0)).unwrap();
        assert_eq!(inv, 3, "inventory source untouched");
        // Idempotent: re-running applies nothing, duplicates nothing.
        assert!(run_migrations(&mut conn).unwrap().is_empty());
    }

    #[test]
    fn fresh_db_migrates_to_latest() {
        let mut conn = Connection::open_in_memory().unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(latest_version(), 63);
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
            "itsm_problems",
            "itsm_problem_incidents",
            "itsm_problem_action_items",
            "itsm_problem_evidence",
            "itsm_problem_activities",
            "itsm_problem_attachments",
            "itsm_requests",
            "itsm_request_tasks",
            "itsm_request_activities",
            "itsm_request_attachments",
            "itsm_approvals",
            "itsm_approval_decisions",
            "itsm_cmdb_classes",
            "itsm_cmdb_cis",
            "itsm_cmdb_rels",
            "itsm_cmdb_recon_conflicts",
            "itsm_catalog_items",
            "itsm_sla_calendars",
            "itsm_sla_policies",
            "itsm_sla_evaluations",
            "itsm_knowledge_articles",
            "itsm_knowledge_revisions",
            "itsm_knowledge_links",
            "itsm_knowledge_feedback",
            "search_elasticsearch_config",
            "search_elasticsearch_state",
            "search_es_pending",
            "search_es_doc_versions",
            "workflow_definitions",
            "workflow_instances",
            "workflow_steps",
            "workflow_timers",
            "workflow_signals",
            "device_endpoints",
            "device_platform_facts",
            "device_credentials",
            "device_platform_capabilities",
            "relay_groups",
            "relay_group_members",
            "relays",
            "relay_jobs",
            "relay_host_keys",
            "device_evidence",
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
        // And for v4.
        let recorded_v4: String = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = 4",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recorded_v4, checksum(&MIGRATIONS[3]));
        // And for v5.
        let recorded_v5: String = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = 5",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recorded_v5, checksum(&MIGRATIONS[4]));
        // And for v6.
        let recorded_v6: String = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = 6",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recorded_v6, checksum(&MIGRATIONS[5]));
        // v4 seeds: CMDB classes, 10 catalog items, 2 calendars, 2 policies.
        let class_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM itsm_cmdb_classes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(class_count, 24);
        let cat_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM itsm_catalog_items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cat_count, 10);
        let cal_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM itsm_sla_calendars", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cal_count, 2);
        let pol_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM itsm_sla_policies", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pol_count, 2);
    }

    #[test]
    fn v27_adds_update_operations_and_grant() {
        // Self-update (issue #35): the durable update operation
        // record exists with all its columns, starts empty, and
        // the Admin role holds `update:admin` (and no other
        // built-in role does).
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn).unwrap();
        assert!(table_exists(&conn, "update_operations").unwrap());
        for col in [
            "operation_id",
            "state",
            "requested_by",
            "requested_at",
            "remote_url",
            "branch",
            "previous_commit",
            "candidate_commit",
            "tag",
            "verification_result",
            "build_result",
            "preflight_result",
            "migration_result",
            "handover_result",
            "health_result",
            "activation_result",
            "failure_reason",
            "manifest_json",
            "created_at",
            "updated_at",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('update_operations') WHERE name = ?1",
                    params![col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing update_operations.{col}");
        }
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM update_operations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "update_operations must start empty");
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM role_permissions WHERE role = 'Admin' AND permission = 'update:admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "Admin must hold update:admin");
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM role_permissions WHERE role != 'Admin' AND permission = 'update:admin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0, "only Admin holds update:admin");
    }

    #[test]
    fn v28_seeds_catalogue_v3_with_v1_operators() {
        // Phase 2 W9 (issue #26, Gate 4 §2.2): catalogue v3 is seeded
        // with the seven new v1 expression operators (not_in, missing,
        // is_empty, is_true, is_false, starts_with, ends_with) while
        // matches and changed stay listed supported:false (deferred to
        // v1.1, G4-OD-1/G4-OD-3). Catalogue v1/v2 rows are kept
        // (append-only by version).
        let mut conn = Connection::open_in_memory().unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(applied.last(), Some(&63));
        assert_eq!(latest_version(), 63);
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM workflow_catalogue", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            n, 8,
            "catalogue v1-v8 seeded (v8 by migration v36, git #78)"
        );
        let (version, raw, created_at): (i64, String, String) = conn
            .query_row(
                "SELECT version, catalogue_json, created_at FROM workflow_catalogue WHERE version = 3",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(version, 3);
        assert_eq!(created_at, "2026-12-06T00:00:00Z");
        let cat: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(cat["format"], serde_json::json!("molecule-catalogue/3"));
        assert_eq!(cat["catalogueVersion"], serde_json::json!(3));
        assert_eq!(cat["actions"].as_array().unwrap().len(), 13);
        assert_eq!(cat["neverList"].as_array().unwrap().len(), 19);
        let ops = cat["expressionOperators"].as_array().unwrap();
        assert_eq!(ops.len(), 18);
        for sym in [
            "not_in",
            "missing",
            "is_empty",
            "is_true",
            "is_false",
            "starts_with",
            "ends_with",
        ] {
            let entry = ops
                .iter()
                .find(|o| o["symbol"].as_str() == Some(sym))
                .unwrap_or_else(|| panic!("v3 catalogue is missing new operator {sym}"));
            assert!(
                entry.get("supported").is_none(),
                "new operator {sym} must be listed supported (no supported:false)"
            );
        }
        for sym in ["matches", "changed"] {
            let entry = ops
                .iter()
                .find(|o| o["symbol"].as_str() == Some(sym))
                .unwrap();
            assert_eq!(
                entry["supported"],
                serde_json::json!(false),
                "{sym} stays deferred to v1.1"
            );
        }
        // v2 row untouched (still 11 operators).
        let raw2: String = conn
            .query_row(
                "SELECT catalogue_json FROM workflow_catalogue WHERE version = 2",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let cat2: serde_json::Value = serde_json::from_str(&raw2).unwrap();
        assert_eq!(cat2["expressionOperators"].as_array().unwrap().len(), 11);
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
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63],
            "v1 should be recorded as baseline-adopted and v2/v3/v4/v5/v6/v7/v8/v9/v10/v11/v12 applied on top"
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
        assert_eq!(
            applied,
            vec![
                3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25,
                26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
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
    fn v3_db_upgrades_to_v4_with_change_data_intact() {
        // Simulate a Step 3 database: v1-v3 applied, with a real change
        // row, then run the real migration list: only v4 is newly
        // applied and the change survives untouched.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations_with(&mut conn, &[MIGRATIONS[0], MIGRATIONS[1], MIGRATIONS[2]]).unwrap();
        conn.execute(
            "INSERT INTO itsm_changes(id, number, title, description, change_type, origin, requester_id, created_by, created_at, updated_by, updated_at) VALUES ('chg-1', 'CHG-000001', 'Core upgrade', '', 'normal', 'standalone', 'admin', 'admin', '2026-12-01T00:00:00Z', 'admin', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26,
                27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        let title: String = conn
            .query_row(
                "SELECT title FROM itsm_changes WHERE number = 'CHG-000001'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "Core upgrade");
        assert!(table_exists(&conn, "itsm_problems").unwrap());
        assert!(table_exists(&conn, "itsm_cmdb_cis").unwrap());
        assert!(table_exists(&conn, "itsm_catalog_items").unwrap());
        assert!(table_exists(&conn, "itsm_sla_evaluations").unwrap());
        assert!(table_exists(&conn, "itsm_knowledge_articles").unwrap());
        // Seeds present on the upgraded database too.
        let cats: i64 = conn
            .query_row("SELECT COUNT(*) FROM itsm_catalog_items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cats, 10);
    }

    #[test]
    fn v4_db_upgrades_to_v5_with_sla_data_intact() {
        // Simulate a Step 4 database at v4 (before the updated_by fix):
        // v1-v4 applied, with a real policy + calendar, then run the
        // real migration list: v5 and v6 are newly applied, the SLA rows
        // survive, and both tables gain the updated_by column that
        // updatePolicy/updateCalendar write.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations_with(
            &mut conn,
            &[MIGRATIONS[0], MIGRATIONS[1], MIGRATIONS[2], MIGRATIONS[3]],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27,
                28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        for table in ["itsm_sla_policies", "itsm_sla_calendars"] {
            let cols: Vec<String> = conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap()
                .query_map([], |r| r.get::<_, String>(1))
                .unwrap()
                .map(|c| c.unwrap())
                .collect();
            assert!(
                cols.contains(&"updated_by".to_string()),
                "{table} is missing updated_by after v5: {cols:?}"
            );
        }
        // Seeded v4 rows are intact.
        let pols: i64 = conn
            .query_row("SELECT COUNT(*) FROM itsm_sla_policies", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pols, 2);
    }

    #[test]
    fn v5_db_upgrades_to_v6_with_task_data_intact() {
        // Simulate a Step 4 database at v5: v1-v5 applied, with a real
        // fulfilment task, then run the real migration list: only v6 is
        // newly applied, the task survives, and it gains the
        // skipped_reason column.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations_with(
            &mut conn,
            &[
                MIGRATIONS[0],
                MIGRATIONS[1],
                MIGRATIONS[2],
                MIGRATIONS[3],
                MIGRATIONS[4],
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO itsm_requests(id, number, title, requester_id, created_by, created_at, updated_by, updated_at) VALUES ('req-1', 'REQ-000001', 't', 'admin', 'admin', '2026-12-01T00:00:00Z', 'admin', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO itsm_request_tasks(id, request_id, position, title, state, created_by, created_at, updated_at) VALUES ('task-1', 'req-1', 0, 'Check VLAN', 'pending', 'admin', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27, 28,
                29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        let title: String = conn
            .query_row(
                "SELECT title FROM itsm_request_tasks WHERE id = 'task-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "Check VLAN");
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(itsm_request_tasks)")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(|c| c.unwrap())
            .collect();
        assert!(cols.contains(&"skipped_reason".to_string()), "{cols:?}");
    }

    #[test]
    fn v6_db_upgrades_to_v7_with_outbox_intact() {
        // A Step 4 (v6) database: one incident + one pre-v7 outbox
        // row (no source/workspace/schema_id columns yet). After the
        // v7 run the event must survive with its id, sequence and
        // payload intact and the envelope fields backfilled.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations_with(
            &mut conn,
            &[
                MIGRATIONS[0],
                MIGRATIONS[1],
                MIGRATIONS[2],
                MIGRATIONS[3],
                MIGRATIONS[4],
                MIGRATIONS[5],
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO itsm_incidents(id, number, version, title, description, category, impact, urgency, priority, reporter_id, lifecycle_state, approval_state, execution_state, verification_state, sync_state_json, reopen_count, major_incident, tags_json, source, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES ('inc-1', 'INC-000001', 1, 'Old incident', '', 'other', 1, 1, 'P3', 'admin', 'new', 'not-required', 'not-applicable', 'not-applicable', '{}', 0, 0, '[]', 'api', 'molecule', '', 'molecule', 'admin', '2026-12-01T00:00:00Z', 'admin', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO itsm_outbox(event_id, event_type, event_version, occurred_at, producer, entity_type, entity_id, aggregate_id, actor_json, aggregate_sequence, payload_json, status, attempts, created_at) VALUES ('evt-old-1', 'itsm.incident.created', 1, '2026-12-01T00:00:00Z', 'molecule-engine', 'incident', 'inc-1', 'inc-1', '{}', 1, '{\"number\":\"INC-000001\"}', 'pending', 0, '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27, 28,
                29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        let (schema_id, source, workspace, seq, payload): (
            String,
            String,
            String,
            i64,
            String,
        ) = conn
            .query_row(
                "SELECT schema_id, source, workspace, aggregate_sequence, payload_json FROM itsm_outbox WHERE event_id = 'evt-old-1'",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(schema_id, "itsm.incident.created/v1");
        assert_eq!(source, "molecule");
        assert_eq!(workspace, "default");
        assert_eq!(seq, 1);
        assert_eq!(payload, "{\"number\":\"INC-000001\"}");
        let registry: i64 = conn
            .query_row("SELECT COUNT(*) FROM event_schemas", [], |r| r.get(0))
            .unwrap();
        // 141 Step 5 types + 3 Step 7 additions (connection_tested,
        // mapping_changed, review_required) + 4 Step 13 additions
        // (user_deleted, password_reset, mfa_reset,
        // security_event_acknowledged) + 20 Step 14 additions
        // (molecule.workflow.*) + 181 Kafka-expansion additions in v17
        // + 58 Relay additions in v18 + 16 Checks additions in v19
        // + 1 rotation addition in v20 + 5 Phase 2 additions in v25
        // + 1 unblock registration in v26.
        assert_eq!(registry, 541); // +2 subnet discovery v63 // +5 adapter webhook v62, +4 adapter cron v61, +4 itsm auto-trigger v60, +3 itsm-bridge v59 // +11 spine v43, +7 adapter v44, +6 config v45, +3 push v46, +2 automation v47, +9 writeback v48, +7 discovery v49, +7 queen v50, +2 transport v51, +6 gitops v54
        let rules: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM eca_rules WHERE enabled = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rules, 4);
        let incident: String = conn
            .query_row(
                "SELECT title FROM itsm_incidents WHERE id = 'inc-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(incident, "Old incident");
    }

    #[test]
    fn v7_db_upgrades_to_v8_with_search_tables_and_superseded_alias() {
        // Simulate a Step 5 (v7) database: one incident + one outbox
        // row. After the v8 run the incident/outbox rows survive, the
        // search tables exist with v1 mapping seeds, the FTS5 schema
        // version is recorded, and `itsm.incident.sla_breached` is
        // marked superseded by `itsm.sla.breached` (Step 5 follow-up).
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations_with(
            &mut conn,
            &[
                MIGRATIONS[0],
                MIGRATIONS[1],
                MIGRATIONS[2],
                MIGRATIONS[3],
                MIGRATIONS[4],
                MIGRATIONS[5],
                MIGRATIONS[6],
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO itsm_incidents(id, number, version, title, description, category, impact, urgency, priority, reporter_id, lifecycle_state, approval_state, execution_state, verification_state, sync_state_json, reopen_count, major_incident, tags_json, source, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES ('inc-1', 'INC-000001', 1, 'Old incident', '', 'other', 1, 1, 'P3', 'admin', 'new', 'not-required', 'not-applicable', 'not-applicable', '{}', 0, 0, '[]', 'api', 'molecule', '', 'molecule', 'admin', '2026-12-01T00:00:00Z', 'admin', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27, 28, 29,
                30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        for t in [
            "search_documents",
            "search_mappings",
            "search_schema_versions",
            "search_index_state",
        ] {
            assert!(table_exists(&conn, t).unwrap(), "missing {t}");
        }
        // FTS5 is a virtual table; sqlite_master still lists it.
        let fts: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'search_documents_fts'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts, 1);
        let mappings: i64 = conn
            .query_row("SELECT COUNT(*) FROM search_mappings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mappings, 22); // +git_repo v36, +7 sot_* names-only in v42
        let versions: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM search_mappings WHERE mapping_version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(versions, 22);
        let schema_version: i64 = conn
            .query_row(
                "SELECT schema_version FROM search_schema_versions WHERE provider = 'fts5'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(schema_version, 1);
        let superseded: Option<String> = conn
            .query_row(
                "SELECT superseded_by FROM event_schemas WHERE event_type = 'itsm.incident.sla_breached' AND version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(superseded.as_deref(), Some("itsm.sla.breached"));
        let incident: String = conn
            .query_row(
                "SELECT title FROM itsm_incidents WHERE id = 'inc-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(incident, "Old incident");
        // FTS5 smoke check (FTS5 spec §2 assumption, verified here):
        // bundled SQLite has FTS5 with the unicode61 tokenizer.
        let sqlite_version: String = conn
            .query_row("SELECT sqlite_version()", [], |r| r.get(0))
            .unwrap();
        assert!(
            sqlite_version.starts_with("3."),
            "unexpected sqlite_version: {sqlite_version}"
        );
        conn.execute(
            "INSERT INTO search_documents_fts(title, body) VALUES ('bgp flap', 'core link down')",
            [],
        )
        .unwrap();
        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM search_documents_fts WHERE search_documents_fts MATCH 'bgp'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
        let prefix_hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM search_documents_fts WHERE search_documents_fts MATCH 'bg*'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(prefix_hits, 1);
    }

    #[test]
    fn v8_db_upgrades_to_v9_with_adapter_tables_and_registry() {
        // Simulate a Step 6 (v8) database: one incident + one outbox
        // row. After the v9 run the incident/outbox rows survive, the
        // Step 7 tables exist, the adapter registry holds all 10
        // platforms (generic-rest implemented, the rest registered as
        // not-implemented for Step 8), and the 3 new Step 7 event
        // types are registered.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations_with(
            &mut conn,
            &[
                MIGRATIONS[0],
                MIGRATIONS[1],
                MIGRATIONS[2],
                MIGRATIONS[3],
                MIGRATIONS[4],
                MIGRATIONS[5],
                MIGRATIONS[6],
                MIGRATIONS[7],
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO itsm_incidents(id, number, version, title, description, category, impact, urgency, priority, reporter_id, lifecycle_state, approval_state, execution_state, verification_state, sync_state_json, reopen_count, major_incident, tags_json, source, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES ('inc-1', 'INC-000001', 1, 'Old incident', '', 'other', 1, 1, 'P3', 'admin', 'new', 'not-required', 'not-applicable', 'not-applicable', '{}', 0, 0, '[]', 'api', 'molecule', '', 'molecule', 'admin', '2026-12-01T00:00:00Z', 'admin', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27, 28, 29, 30,
                31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        for t in [
            "integration_adapters",
            "integration_instances",
            "integration_connection_tests",
            "integration_capabilities",
            "integration_mappings",
            "integration_correlations",
            "integration_snapshots",
            "integration_sync_runs",
            "integration_review_queue",
            "integration_quarantine",
            "integration_generic_definitions",
        ] {
            assert!(table_exists(&conn, t).unwrap(), "missing {t}");
        }
        let adapters: i64 = conn
            .query_row("SELECT COUNT(*) FROM integration_adapters", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(adapters, 10);
        let implemented: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM integration_adapters WHERE implementation = 'implemented'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(implemented, 8);
        let generic: String = conn
            .query_row(
                "SELECT adapter_key FROM integration_adapters WHERE adapter_key = 'generic-rest' AND implementation = 'implemented'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(generic, "generic-rest");
        for evt in [
            "itsm.integration.connection_tested",
            "itsm.integration.mapping_changed",
            "itsm.integration.review_required",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM event_schemas WHERE event_type = ?1 AND version = 1",
                    rusqlite::params![evt],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing event schema {evt}");
        }
        let incident: String = conn
            .query_row(
                "SELECT title FROM itsm_incidents WHERE id = 'inc-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(incident, "Old incident");
    }

    #[test]
    fn v9_db_upgrades_to_v10_flipping_seven_adapters() {
        // Simulate a Step 7 (v9) database: one generic instance + one
        // mapping + one incident. After the v10 run the rows survive,
        // the 7 Step 8 adapters are implemented at v1.0.0, SMAX stays
        // not-implemented with the S-08 gate note, and custom-sdk is
        // untouched.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations_with(
            &mut conn,
            &[
                MIGRATIONS[0],
                MIGRATIONS[1],
                MIGRATIONS[2],
                MIGRATIONS[3],
                MIGRATIONS[4],
                MIGRATIONS[5],
                MIGRATIONS[6],
                MIGRATIONS[7],
                MIGRATIONS[8],
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO integration_instances(id, adapter_key, display_name, base_url, api_version, deployment, auth_method, enabled, allow_plaintext_loopback, trusted_auto_import, direction_defaults_json, ownership_json, health_state, created_by, created_at, updated_by, updated_at) VALUES ('inst_kept', 'generic-rest', 'Kept instance', 'http://127.0.0.1:9', '3.2', 'cloud', 'api-key', 1, 1, 0, '{}', '{}', 'unknown', 'admin', '2026-12-01T00:00:00Z', 'admin', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO integration_mappings(id, instance_id, aggregate, version, status, definition_json, created_by, created_at) VALUES ('map_kept', 'inst_kept', 'incident', 1, 'active', '{\"aggregate\":\"incident\",\"fields\":[]}', 'admin', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27, 28, 29, 30, 31,
                32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        for key in [
            "servicenow",
            "helix",
            "jira",
            "manageengine",
            "ivanti",
            "freshservice",
            "solarwinds",
        ] {
            let (implementation, version): (String, String) = conn
                .query_row(
                    "SELECT implementation, adapter_version FROM integration_adapters WHERE adapter_key = ?1",
                    rusqlite::params![key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(implementation, "implemented", "{key} not flipped");
            assert_eq!(version, "1.0.0", "{key} version");
        }
        let smax: (String, String, String) = conn
            .query_row(
                "SELECT implementation, adapter_version, notes FROM integration_adapters WHERE adapter_key = 'smax'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(smax.0, "not-implemented");
        assert_eq!(smax.1, "0.0.0");
        assert!(smax.2.contains("GATED (S-08)"), "SMAX gate note missing");
        let custom: String = conn
            .query_row(
                "SELECT implementation FROM integration_adapters WHERE adapter_key = 'custom-sdk'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(custom, "not-implemented");
        // Seeded Step 7 data survives the upgrade untouched.
        let kept: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM integration_instances WHERE id = 'inst_kept'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, 1);
        let kept_map: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM integration_mappings WHERE id = 'map_kept' AND status = 'active'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept_map, 1);
        // Re-running v10 is a no-op (UPDATEs are idempotent).
        assert!(run_migrations(&mut conn).unwrap().is_empty());
    }

    #[test]
    fn v10_db_upgrades_to_v14_with_es_and_step12_tables() {
        // Simulate a Step 8 (v10) database: one incident + one adapter
        // instance. After the v11+v12+v13+v14 run the rows survive, the intel
        // tables exist with the seeded providers / use cases / rule-pack
        // cards, and the laya-onnx + onnx-local providers are honest
        // not-configured stubs (never implemented). The v13 ES tables
        // exist with the provider DISABLED by default (never default-on)
        // and no credential value stored anywhere.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations_with(
            &mut conn,
            &[
                MIGRATIONS[0],
                MIGRATIONS[1],
                MIGRATIONS[2],
                MIGRATIONS[3],
                MIGRATIONS[4],
                MIGRATIONS[5],
                MIGRATIONS[6],
                MIGRATIONS[7],
                MIGRATIONS[8],
                MIGRATIONS[9],
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO itsm_incidents(id, number, version, title, description, category, subcategory, service, configuration_item_id, impact, urgency, priority, reporter_id, lifecycle_state, created_by, created_at, updated_by, updated_at) VALUES ('inc_kept', 'INC-000001', 1, 'Core switch down', 'The core switch stopped responding.', 'network.device-down', NULL, NULL, NULL, 1, 1, 'P1', 'admin', 'new', 'admin', '2026-12-01T00:00:00Z', 'admin', '2026-12-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![
                11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24, 25, 26, 27, 28, 29, 30, 31, 32,
                33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        // Seeded Step 8 data survives the upgrade untouched.
        let kept: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM itsm_incidents WHERE id = 'inc_kept'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, 1);
        // Provider seeds: rules implemented, Laya + ONNX stubs.
        let rules: (String, String) = conn
            .query_row(
                "SELECT status, version FROM intel_providers WHERE provider_id = 'rules'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(rules, ("implemented".to_string(), "1.0.0".to_string()));
        for stub in ["laya-onnx", "onnx-local"] {
            let (status, version, enabled): (String, String, i64) = conn
                .query_row(
                    "SELECT status, version, enabled FROM intel_providers WHERE provider_id = ?1",
                    rusqlite::params![stub],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(status, "not-configured", "{stub} must stay a stub");
            assert_eq!(version, "0.0.0");
            assert_eq!(enabled, 0);
        }
        // Use-case seeds: duplicate + classification active on rules,
        // change.risk gated with no provider.
        let dup: (String, String) = conn
            .query_row(
                "SELECT status, provider_id FROM intel_use_cases WHERE use_case = 'incident.duplicate_detection'",
                [],
                |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap())),
            )
            .unwrap();
        assert_eq!(dup, ("active".to_string(), "rules".to_string()));
        let risk: (String, Option<String>, String) = conn
            .query_row(
                "SELECT status, provider_id, gate_reason FROM intel_use_cases WHERE use_case = 'change.risk'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(risk.0, "gated");
        assert_eq!(risk.1, None);
        assert!(
            risk.2.contains("S-14"),
            "change.risk gate reason must cite S-14"
        );
        // Rule-pack cards seeded active.
        let cards: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM intel_models WHERE runtime = 'rules' AND status = 'active'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cards, 2);
        // Step 10 (v12) prototype tables exist and start empty; the
        // v11 data above is untouched by the v12 upgrade.
        assert!(table_exists(&conn, "intel_prototype_checkpoints").unwrap());
        assert!(table_exists(&conn, "intel_prototype_runs").unwrap());
        let proto: i64 = conn
            .query_row("SELECT COUNT(*) FROM intel_prototype_runs", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(proto, 0);
        // Step 11 (v13) ES tables exist; the provider is DISABLED by
        // default (explicit enable only, never default-on); the state
        // is not-configured; the pending queue and version table start
        // empty; the elasticsearch schema row is v1.
        assert!(table_exists(&conn, "search_elasticsearch_config").unwrap());
        assert!(table_exists(&conn, "search_elasticsearch_state").unwrap());
        assert!(table_exists(&conn, "search_es_pending").unwrap());
        assert!(table_exists(&conn, "search_es_doc_versions").unwrap());
        let (enabled, model, base_url, secret_id): (i64, String, String, Option<String>) = conn
            .query_row(
                "SELECT enabled, model, base_url, api_key_secret_id FROM search_elasticsearch_config WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(enabled, 0, "ES must be disabled by default");
        assert_eq!(model, "b", "Model B is the default deployment model");
        assert_eq!(base_url, "");
        assert_eq!(secret_id, None, "no credential value is ever seeded");
        let state: String = conn
            .query_row(
                "SELECT state FROM search_elasticsearch_state WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "not-configured");
        let es_schema: i64 = conn
            .query_row(
                "SELECT schema_version FROM search_schema_versions WHERE provider = 'elasticsearch'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(es_schema, 1);
        let pending: i64 = conn
            .query_row("SELECT COUNT(*) FROM search_es_pending", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pending, 0);
        // Step 12 (v14) tables exist and start empty; change.risk
        // gains its gate defaults (minHistoryPerClass 30, min_data 30)
        // while staying gated with no provider.
        assert!(table_exists(&conn, "intel_comparisons").unwrap());
        assert!(table_exists(&conn, "intel_calibrations").unwrap());
        assert!(table_exists(&conn, "intel_gate_verdicts").unwrap());
        let (risk_thresholds, risk_min_data): (String, Option<i64>) = conn
            .query_row(
                "SELECT thresholds_json, min_data FROM intel_use_cases WHERE use_case = 'change.risk'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(
            risk_thresholds.contains("\"minHistoryPerClass\":30"),
            "{risk_thresholds}"
        );
        assert_eq!(risk_min_data, Some(30));
        // Re-running v11+v12+v13+v14 is a no-op (seeds are INSERT OR IGNORE).
        assert!(run_migrations(&mut conn).unwrap().is_empty());
    }

    #[test]
    fn fresh_db_migrates_to_v15_with_es_and_step12_tables() {
        let mut conn = Connection::open_in_memory().unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        // v23 is reserved for issue #9 (no migration); v24, v25, v26, v27 and v28 apply.
        assert_eq!(
            applied,
            (1..=22)
                .chain([24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63])
                .collect::<Vec<u32>>()
        );
        let providers: i64 = conn
            .query_row("SELECT COUNT(*) FROM intel_providers", [], |r| r.get(0))
            .unwrap();
        assert_eq!(providers, 3);
        let use_cases: i64 = conn
            .query_row("SELECT COUNT(*) FROM intel_use_cases", [], |r| r.get(0))
            .unwrap();
        assert_eq!(use_cases, 3);
        // Step 10 prototype tables exist and start empty (no checkpoint
        // identity is seeded: registration is an admin action, and no
        // artifact is hash-verified yet).
        assert!(table_exists(&conn, "intel_prototype_checkpoints").unwrap());
        assert!(table_exists(&conn, "intel_prototype_runs").unwrap());
        let checkpoints: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM intel_prototype_checkpoints",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(checkpoints, 0);
        // Step 11 (v13) ES tables exist on a fresh DB, disabled by
        // default, with the elasticsearch schema row at v1.
        assert!(table_exists(&conn, "search_elasticsearch_config").unwrap());
        assert!(table_exists(&conn, "search_elasticsearch_state").unwrap());
        assert!(table_exists(&conn, "search_es_pending").unwrap());
        assert!(table_exists(&conn, "search_es_doc_versions").unwrap());
        let enabled: i64 = conn
            .query_row(
                "SELECT enabled FROM search_elasticsearch_config WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(enabled, 0, "ES must be disabled by default");
        // Step 12 (v14) tables exist and start empty; change.risk
        // gains its gate defaults (minHistoryPerClass 30, evaluation
        // thresholds, min_data 30) while staying gated.
        assert!(table_exists(&conn, "intel_comparisons").unwrap());
        assert!(table_exists(&conn, "intel_calibrations").unwrap());
        assert!(table_exists(&conn, "intel_gate_verdicts").unwrap());
        let (thresholds, min_data): (String, Option<i64>) = conn
            .query_row(
                "SELECT thresholds_json, min_data FROM intel_use_cases WHERE use_case = 'change.risk'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(thresholds.contains("minHistoryPerClass"), "{thresholds}");
        assert!(thresholds.contains("30"), "{thresholds}");
        assert_eq!(min_data, Some(30));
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
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
    }

    #[test]
    fn v24_adds_schema_version_and_catalogue() {
        // Fresh DB: v28 is now the latest migration; v24's effects are
        // verified against the v24 rows (catalogue v1 pinned explicitly).
        let mut conn = Connection::open_in_memory().unwrap();
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(applied.last(), Some(&63));
        assert_eq!(latest_version(), 63);
        // workflow_definitions gains schema_version (NOT NULL,
        // DEFAULT 0): historical rows keep 0 (legacy).
        let sv: i64 = conn
            .query_row(
                "SELECT schema_version FROM workflow_definitions WHERE id = 'wf-standard-change-execution' AND version = 2",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sv, 0, "historical rows keep schema_version 0 (legacy)");
        // Catalogue v1 seeded deterministically.
        let (version, raw, created_at): (i64, String, String) = conn
            .query_row(
                "SELECT version, catalogue_json, created_at FROM workflow_catalogue WHERE version = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(version, 1);
        assert_eq!(created_at, "2026-12-04T00:00:00Z");
        let cat: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(cat["format"], serde_json::json!("molecule-catalogue/1"));
        assert_eq!(cat["catalogueVersion"], serde_json::json!(1));
        assert_eq!(cat["actions"].as_array().unwrap().len(), 13);
        assert_eq!(cat["neverList"].as_array().unwrap().len(), 13);
        assert_eq!(cat["expressionOperators"].as_array().unwrap().len(), 9);
        assert_eq!(
            cat["relayCapabilities"],
            serde_json::json!([
                "inventory.collect",
                "config.fetch",
                "config.backup",
                "precheck.run"
            ])
        );
    }

    #[test]
    fn v22_db_upgrades_to_latest_preserving_definitions() {
        // A carried-over v22 database (the pre-Phase-1 sequence)
        // upgrades to the latest (v28) with all historical definition rows intact.
        let mut conn = Connection::open_in_memory().unwrap();
        let applied = run_migrations_with(&mut conn, &MIGRATIONS[..22]).unwrap();
        assert_eq!(applied.last(), Some(&22));
        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(
            applied,
            vec![24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63],
            "only v24, v25, v26, v27 and v28 apply on top of v22"
        );
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM workflow_definitions", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(n, 11, "9 seeds at v1 + 2 seeds at v2");
        let sv: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM workflow_definitions WHERE schema_version <> 0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sv, 0, "no historical row gains a canonical schema version");
        let cat: i64 = conn
            .query_row("SELECT COUNT(*) FROM workflow_catalogue", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cat, 8, "catalogue v1-v8 seeded by the upgrade");
    }

    #[test]
    fn failing_migration_aborts_cleanly_and_is_recoverable() {
        // NOTE: the throwaway version here is 23, not 22 — v22 is the
        // real issue-#15 seed fix (MIGRATIONS[21]), so reusing 22 would
        // collide with its recorded checksum instead of exercising the
        // abort path. (v21 is the real FortiOS migration,
        // MIGRATIONS[20]; v20 is the real credential-rotation migration,
        // MIGRATIONS[19]; v19 is the real Checks migration,
        // MIGRATIONS[18]; v18 is the real Relay migration,
        // MIGRATIONS[17]; v17 is the real Kafka-expansion migration,
        // MIGRATIONS[16].)
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn).unwrap();
        let bad = Migration {
            version: 23,
            description: "broken test migration",
            sql: "CREATE TABLE broken ( ;",
        };
        let list = [
            MIGRATIONS[0],
            MIGRATIONS[1],
            MIGRATIONS[2],
            MIGRATIONS[3],
            MIGRATIONS[4],
            MIGRATIONS[5],
            MIGRATIONS[6],
            MIGRATIONS[7],
            MIGRATIONS[8],
            MIGRATIONS[9],
            MIGRATIONS[10],
            MIGRATIONS[11],
            MIGRATIONS[12],
            MIGRATIONS[13],
            MIGRATIONS[14],
            MIGRATIONS[15],
            MIGRATIONS[16],
            MIGRATIONS[17],
            MIGRATIONS[18],
            MIGRATIONS[19],
            MIGRATIONS[20],
            MIGRATIONS[21],
            bad,
        ];
        let err = run_migrations_with(&mut conn, &list).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("migration v23") && msg.contains("rolled back"),
            "unexpected error: {msg}"
        );
        // Clean abort: no record for v23, no partial objects, v1-v22 and v24-v28 untouched.
        // (The failed v23 is NOT recorded: applied stays [1..22, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43].)
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        assert!(!table_exists(&conn, "broken").unwrap());
        assert!(table_exists(&conn, "users").unwrap());
        // Fix the migration and re-run: it resumes from the failed version.
        let good = Migration {
            version: 23,
            description: "fixed test migration",
            sql: "CREATE TABLE t2 (id INTEGER PRIMARY KEY);",
        };
        let applied = run_migrations_with(
            &mut conn,
            &[
                MIGRATIONS[0],
                MIGRATIONS[1],
                MIGRATIONS[2],
                MIGRATIONS[3],
                good,
            ],
        )
        .unwrap();
        assert_eq!(applied, vec![23]);
        assert!(table_exists(&conn, "t2").unwrap());
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
                24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
    }

    #[test]
    fn failing_migration_mid_batch_rolls_back_valid_statements() {
        // NB-4: the pre-existing failure test only fails on the FIRST
        // statement (a syntax error), so it never proves that a valid
        // statement earlier in the same migration is rolled back.
        // Here the CREATE + INSERT succeed and a later statement fails.
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn).unwrap();
        // Throwaway probe version: always one past the latest real
        // migration (v27 is real now), so a future migration never
        // collides with this probe.
        let probe_version = latest_version() + 1;
        let bad = Migration {
            version: probe_version,
            description: "NB-4 probe: valid statements then a failure",
            sql: "CREATE TABLE nb4_probe (id INTEGER PRIMARY KEY); \
                  INSERT INTO nb4_probe VALUES (1); \
                  CREATE TABLE nb4_probe (id INTEGER PRIMARY KEY);",
        };
        let err = run_migrations_with(&mut conn, &[bad]).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains(&format!("migration v{probe_version}")) && msg.contains("rolled back"),
            "unexpected error: {msg}"
        );
        // (a) No partial schema: the valid CREATE + INSERT are gone.
        assert!(!table_exists(&conn, "nb4_probe").unwrap());
        // (b) No version recorded; earlier versions untouched.
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
        // (c) Fix the SQL and re-run the FULL list: resumes from the probe version.
        let good = Migration {
            version: probe_version,
            description: "NB-4 probe fixed",
            sql: "CREATE TABLE nb4_probe (id INTEGER PRIMARY KEY); \
                  INSERT INTO nb4_probe VALUES (1);",
        };
        let mut list: Vec<Migration> = MIGRATIONS.to_vec();
        list.push(good);
        let applied = run_migrations_with(&mut conn, &list).unwrap();
        assert_eq!(applied, vec![probe_version]);
        assert!(table_exists(&conn, "nb4_probe").unwrap());
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM nb4_probe", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "the fixed migration's row is present");
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1,
                2,
                3,
                4,
                5,
                6,
                7,
                8,
                9,
                10,
                11,
                12,
                13,
                14,
                15,
                16,
                17,
                18,
                19,
                20,
                21,
                22,
                24,
                25,
                26,
                27,
                28,
                29,
                30,
                31,
                32,
                33,
                34,
                35,
                36,
                37,
                38,
                39,
                40,
                41,
                42,
                43,
                44,
                45,
                46,
                47,
                48,
                49,
                50,
                51,
                52,
                53,
                54,
                55,
                56,
                57,
                58,
                59,
                60,
                61,
                62, 63,
                probe_version
            ]
        );
        // Success half, for the record-ordering claim: the recorded
        // checksum matches the applied SQL.
        let recorded: String = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = ?1",
                params![probe_version],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(recorded, checksum(&good));
        // And re-running is a no-op.
        assert!(run_migrations_with(&mut conn, &list).unwrap().is_empty());
    }

    #[test]
    fn record_failure_rolls_back_the_migration_schema() {
        // NB-4: force `record_applied` to fail by pre-creating
        // `schema_migrations` with an extra NOT NULL column that has no
        // default, so the runner's INSERT violates the constraint. The
        // migration SQL itself is valid — it must still be rolled back.
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                checksum TEXT NOT NULL,
                applied_at TEXT NOT NULL,
                probe TEXT NOT NULL
            );",
        )
        .unwrap();
        let probe_version = latest_version() + 1;
        let m = Migration {
            version: probe_version,
            description: "NB-4 probe: record step fails",
            sql: "CREATE TABLE nb4_record_probe (id INTEGER PRIMARY KEY);",
        };
        let err = run_migrations_with(&mut conn, &[m]).unwrap_err();
        assert!(
            err.to_string().contains("failed to record"),
            "unexpected error: {err}"
        );
        assert!(!table_exists(&conn, "nb4_record_probe").unwrap());
        assert!(applied_versions(&conn).unwrap().is_empty());
    }

    #[test]
    fn version_record_is_visible_only_on_commit() {
        // Direct proof of the ordering claim: `record_applied` writes
        // inside the transaction, so dropping the tx without commit
        // leaves no record even though the INSERT succeeded.
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                checksum TEXT NOT NULL,
                applied_at TEXT NOT NULL
            );",
        )
        .unwrap();
        let probe_version = latest_version() + 1;
        let m = Migration {
            version: probe_version,
            description: "NB-4 probe",
            sql: "CREATE TABLE nb4_probe (id INTEGER PRIMARY KEY);",
        };
        {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(m.sql).unwrap();
            record_applied(&tx, &m).unwrap();
            // No commit: `tx` drops here and rolls back.
        }
        assert!(applied_versions(&conn).unwrap().is_empty());
        assert!(!table_exists(&conn, "nb4_probe").unwrap());
    }

    #[test]
    fn v56_rebuild_preserves_populated_gitops_events_with_fk_on() {
        // Regression for the 2026-12-15 live deploy failure: the
        // original v56 rebuilt only gitops_pipelines and dropped
        // it while gitops_events rows referenced it. The engine
        // opens the DB with PRAGMA foreign_keys=ON (engine.rs),
        // so DROP TABLE's implicit DELETE violated the FK and
        // the candidate rolled back to schema v55. Fresh-DB
        // tests missed it: no event rows, FK enforcement off.
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        let upto55 = &MIGRATIONS[..MIGRATIONS.len() - 8];
        assert_eq!(upto55.last().map(|m| m.version), Some(55));
        run_migrations_with(&mut conn, upto55).unwrap();

        // Populated v55 DB, shaped like the live one: pipelines
        // in several pre-v56 statuses, each with journal events.
        for (id, name, status) in [
            ("pipe-completed", "live-test-gitops", "completed"),
            ("pipe-awaiting", "awaiting-one", "awaiting_approval"),
            ("pipe-recovery", "recovery-one", "recovery_required"),
            ("pipe-idle", "idle-one", "idle"),
        ] {
            conn.execute(
                "INSERT INTO gitops_pipelines(id,name,repo_id,repo_slug,path,status,created_by,created_at,updated_at,running_config_json) \
                 VALUES (?1,?2,'repo-1','live-test','intent.json',?3,'muse-admin','2026-12-15T00:00:00Z','2026-12-15T00:00:00Z','{\"pre\":\"committed\"}')",
                params![id, name, status],
            )
            .unwrap();
            for (ev, event) in [("a", "reconciled"), ("b", "executed")] {
                conn.execute(
                    "INSERT INTO gitops_events(id,pipeline_id,event,state,payload_json,actor,created_at) \
                     VALUES (?1,?2,?3,'completed','{}','muse-admin','2026-12-15T00:00:00Z')",
                    params![format!("{id}-ev-{ev}"), id, event],
                )
                .unwrap();
            }
        }

        let applied = run_migrations(&mut conn).unwrap();
        assert_eq!(applied, vec![56, 57, 58, 59, 60, 61, 62, 63]);

        // Rows preserved verbatim, scenario_json added as NULL.
        let pipelines: i64 = conn
            .query_row("SELECT COUNT(*) FROM gitops_pipelines", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pipelines, 4);
        let events: i64 = conn
            .query_row("SELECT COUNT(*) FROM gitops_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(events, 8);
        let (status, running, scenario): (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT status,running_config_json,scenario_json FROM gitops_pipelines WHERE id='pipe-completed'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(status, "completed");
        assert_eq!(running.as_deref(), Some("{\"pre\":\"committed\"}"));
        assert_eq!(scenario, None);

        // FK integrity: check passes, child still references the
        // rebuilt parent by its final name, orphans refused.
        let fk_violations: i64 = conn
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(fk_violations, 0);
        let fk_target: String = conn
            .query_row(
                "SELECT \"table\" FROM pragma_foreign_key_list('gitops_events') WHERE \"from\"='pipeline_id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fk_target, "gitops_pipelines");
        assert!(conn
            .execute(
                "INSERT INTO gitops_events(id,pipeline_id,event,state,actor,created_at) \
                 VALUES ('orphan','no-such-pipe','executed','completed','muse-admin','2026-12-15T00:00:00Z')",
                [],
            )
            .is_err());

        // Indexes rebuilt on both tables.
        for idx in ["idx_gitops_pipelines_status", "idx_gitops_events_pipeline"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
                    params![idx],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "missing index {idx}");
        }

        // New v56 statuses insertable; PR-lite tables usable.
        for status in ["precheck_failed", "rolled_back"] {
            conn.execute(
                "UPDATE gitops_pipelines SET status=?1 WHERE id='pipe-idle'",
                params![status],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO gitops_prs(id,number,pipeline_id,repo_slug,source_branch,title,created_by,created_at) \
             VALUES ('pr-1',1,'pipe-completed','live-test','intent/switch01-vlan15','add user vlan','muse-admin','2026-12-15T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO gitops_pr_comments(id,pr_id,author,body,created_at) \
             VALUES ('c-1','pr-1','muse-admin','CHG-000004 VLAN 15 10.0.15.0/24 reserved inactive','2026-12-15T00:00:00Z')",
            [],
        )
        .unwrap();

        // A DB that applied the original v56 (identical schema)
        // is accepted via the superseded checksum, v56 only;
        // any other recorded checksum still aborts.
        conn.execute(
            "UPDATE schema_migrations SET checksum=?1 WHERE version=56",
            params![MIGRATION_V56_SUPERSEDED_CHECKSUM],
        )
        .unwrap();
        assert!(run_migrations(&mut conn).unwrap().is_empty());
        conn.execute(
            "UPDATE schema_migrations SET checksum='deadbeef' WHERE version=56",
            [],
        )
        .unwrap();
        let err = run_migrations(&mut conn).unwrap_err();
        assert!(
            err.to_string().contains("checksum mismatch"),
            "unexpected error: {err}"
        );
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
        assert_eq!(
            applied_versions(&conn).unwrap(),
            vec![
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 24,
                25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63
            ]
        );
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
    #[test]
    fn allowed_operations_validator_accepts_all_real_migrations() {
        for m in MIGRATIONS {
            validate_migration_sql(m.sql)
                .unwrap_or_else(|e| panic!("migration v{} rejected: {e}", m.version));
        }
    }

    #[test]
    fn allowed_operations_validator_rejects_bypasses() {
        for bad in [
            "DROP INDEX idx_users;",
            "DELETE FROM users;",
            "-- harmless comment\nDELETE FROM users;",
            "/* CREATE TABLE x (id INTEGER); */ VACUUM;",
            "PRAGMA journal_mode=DELETE;",
            "ATTACH DATABASE 'x.db' AS x;",
            "BEGIN; CREATE TABLE t (id INTEGER); COMMIT;",
            "CREATE TRIGGER trg AFTER INSERT ON users BEGIN SELECT 1; END;",
            "CREATE VIEW v AS SELECT * FROM users;",
            "ALTER TABLE users DROP COLUMN username;",
            "REPLACE INTO users VALUES ('x');",
            "WITH x AS (SELECT 1) DELETE FROM users;",
            "INSERT INTO t VALUES ('; DROP TABLE users; --'); DELETE FROM users;",
            "SELECT * FROM users;",
        ] {
            assert!(validate_migration_sql(bad).is_err(), "should reject: {bad}");
        }
        for good in [
            "CREATE TABLE t (id INTEGER PRIMARY KEY, note TEXT DEFAULT '; DROP TABLE x;');",
            "CREATE UNIQUE INDEX IF NOT EXISTS i ON t(a) WHERE a = 'x;y';",
            "CREATE VIRTUAL TABLE fts USING fts5(body);",
            "ALTER TABLE t ADD COLUMN c TEXT;",
            "ALTER TABLE t ADD c TEXT;",
            "CREATE TABLE t_new (id INTEGER); INSERT INTO t_new SELECT * FROM t; DROP TABLE t; ALTER TABLE t_new RENAME TO t;",
            "INSERT OR IGNORE INTO t VALUES (1, '-- not a comment');",
            "UPDATE OR IGNORE t SET a = '/*x*/' WHERE id = 1;",
            "-- comment with DELETE FROM users;\nCREATE INDEX i ON t(a);",
        ] {
            assert!(
                validate_migration_sql(good).is_ok(),
                "should accept: {good}"
            );
        }
    }

    #[test]
    fn disallowed_migration_rejected_before_transaction() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn).unwrap();
        let bad = Migration {
            version: latest_version() + 1,
            description: "disallowed probe",
            sql: "CREATE TABLE probe_ok (id INTEGER); DELETE FROM users;",
        };
        let err = run_migrations_with(&mut conn, &[bad]).unwrap_err();
        assert!(
            err.to_string().contains("rejected before applying"),
            "{err}"
        );
        // Nothing applied: not even the allowed first statement.
        assert!(!table_exists(&conn, "probe_ok").unwrap());
    }
}
