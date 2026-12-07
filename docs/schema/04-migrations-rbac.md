# Molecule — Migrations (schema v28) and RBAC permissions

Schema reference for GitHub issue #14. Sources, all read at committed state:

- Repo `~/workspace/molecule`, HEAD `6c2953c` (W11 refresh 2026-12-07).
- Migrations: `rust/src/migrations.rs` (8,225 lines; `MIGRATIONS` list at line 5915, runner `run_migrations` at line 6095, per-version SQL consts `MIGRATION_V1_SQL` … `MIGRATION_V28_SQL`).
- RBAC: `rust/src/engine.rs` (`ALL_PERMISSIONS` line 34, `BUILTIN_ROLES` line 102, `all_permissions_map` line 1089, `require_session` line 875), `rust/src/handlers.rs` (`dispatch` line 651 and per-method permission gates, `ensure_not_last_active_admin` line 2471), and the per-module `PERM_*` constants in `rust/src/itsm.rs`, `rust/src/workflow.rs`, `rust/src/checks.rs`, `rust/src/relay.rs`, `rust/src/events.rs`, `rust/src/search.rs`, `rust/src/itsm_step7.rs`, `rust/src/itsm_step9.rs`.
- Existing docs compared: `docs/itsm/MOLECULE_ITSM_PERMISSION_MATRIX.md` (921 lines), `docs/itsm/MOLECULE_ITSM_SEPARATION_OF_DUTIES.md` (349 lines), `docs/itsm/MOLECULE_ITSM_EVENT_CATALOGUE.md` (for the v17 drop list).

**Read-only note.** The first draft treated the tree as read-only. The W11 refresh (2026-12-07) documents the **committed** state at HEAD `6c2953c` (schema v28).

**How the counts in this file were verified.** Migration count: **27 entries** in the `MIGRATIONS` static (versions 1–22 and 24–28, strictly increasing; v23 is reserved for issue #9 and has no migration; `run_migrations_with` rejects a non-increasing list). Table count: 129 migration-created tables (121 at v24 — per-version: v1 15, v2 8, v3 12, v4 24, v5 0, v6 0, v7 6, v8 4, v9 11, v10 0, v11 8, v12 2, v13 4, v14 3, v15 0, v16 5, v17 0, v18 10, v19 8, v20 0, v21 0, v22 0, v24 1 — plus v25 7, v26 0, v27 1, v28 0), plus the runner-owned `schema_migrations` table = **130 tables at v28**, plus 1 FTS5 virtual table (`search_documents_fts`, with SQLite-managed shadow tables). Permission count: **54** string literals in `ALL_PERMISSIONS` (`rust/src/engine.rs:34-100`), counted programmatically; the Admin role holds exactly that set. Event-row counts (v7 141, v9 3, v15 4, v16 20, v17 181, v18 58, v19 16, v20 1, v25 5, v26 1; total 430) were verified by counting `INSERT OR IGNORE INTO event_schemas` statements in migrations.rs. Schema version 28 was verified three ways (see 'Schema version: verification').

---

# Part A — Migrations (schema v28)

## The migration runner

Source: `rust/src/migrations.rs` module docs, `MIGRATIONS` at line 5915, `latest_version()` at line 6054, runner `run_migrations` at line 6095.

- **Shape.** One `Migration` = `{ version: u32, description: &'static str, sql: &'static str }`. The `MIGRATIONS` static lists v1–v22 and v24–v28 in order (v23 is reserved for issue #9 and has no migration); versions must be strictly increasing — `run_migrations_with` returns `EngineError::Migration("migrations out of order…")` otherwise.
- **When it runs.** `Engine::open` (`rust/src/engine.rs:338-339`) calls `crate::migrations::run_migrations(&mut conn)` **before the engine answers any request**, immediately after `PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;`. A failed migration aborts startup via `?` — the engine never starts on a half-migrated database. Workflow restart recovery and the Relay evidence orphan sweep run *after* migrations.
- **Tracking.** The runner owns a `schema_migrations` table, created by the runner itself (not by any migration): `version INTEGER PRIMARY KEY, description TEXT NOT NULL, checksum TEXT NOT NULL, applied_at TEXT NOT NULL` (RFC 3339 UTC, via `engine::now_str`). `checksum(m)` is the SHA-256 hex of the migration SQL (`crypto::sha256_hex`). `record_applied` inserts one row per applied version; `applied_versions(conn)` returns applied versions ascending; `latest_version()` returns the max version in `MIGRATIONS` (0 if empty).
- **One transaction per migration.** Each not-yet-applied migration runs inside a single transaction: its SQL is executed with `execute_batch`, then the `schema_migrations` row is recorded in the same transaction, then commit. If the SQL fails, the transaction is dropped (rolls back), nothing is recorded for that version, and startup aborts with `migration v<N> (<description>): failed, rolled back, startup aborted: <error>`. Re-running after fixing the cause resumes from the failed version.
- **Idempotent re-runs.** A version already recorded **with a matching checksum is skipped**. A recorded version whose checksum no longer matches the code is a **startup error**: `migration v<N> checksum mismatch (recorded <old>, code has <new>): an applied migration was edited; write a new migration instead`. Applied migrations are never silently edited; an undo is a new, later migration (forward-only — there is **no downgrade path**).
- **v1 baseline rule (legacy adoption).** Phase C created the schema with plain `CREATE TABLE IF NOT EXISTS` and no version table. v1 is that exact Phase C DDL, moved verbatim into `MIGRATION_V1_SQL` ('Never edit this string: its SHA-256 is recorded'). When the runner opens a database that has **no `schema_migrations` rows but already has the Phase C `users` table**, it records v1 as applied **without re-running its SQL** (in its own transaction), so pre-existing databases migrate forward with zero data loss. A fresh database runs v1 normally. (`run_migrations_with`, migrations.rs:3405-3417; tested by `legacy_phase_c_db_adopts_v1_without_data_loss`.)
- **What `run_migrations` returns.** `Ok(Vec<u32>)` — the versions newly applied by this run (empty when the database was already up to date). `Engine` stores this as `migrations_applied` and the code's latest version as `schema_version` (engine.rs:338-339, 401).
- **Failure behaviour, summarised.** Out-of-order list → startup error. Checksum mismatch on an applied version → startup error. SQL failure → rollback of that version only, no record, startup aborted. Failure to record or to commit → same rollback + abort. There is no partial-migration state and no automatic repair.

## Schema version: verification

The schema version is **28**. Verified three independent ways, all from the code:

1. `MIGRATIONS` contains versions 1–22 and 24–28 and nothing higher (the v28 entry is the last; v23 is reserved for issue #9).
2. `latest_version()` (migrations.rs:6054) returns `MIGRATIONS.iter().map(|m| m.version).max()` = 28; the fresh-DB migration test applies `run_migrations` to an in-memory database and asserts the applied list is exactly `[1, 2, …, 22, 24, 25, 26, 27, 28]`.
3. `Engine::open` (engine.rs:370) sets `schema_version = crate::migrations::latest_version()` after a successful `run_migrations`, so a running engine reports 28; `main.rs:134` surfaces `engine.schema_version`. Note the value is the *code's* latest version, not `MAX(version)` read back from `schema_migrations` — the two coincide in practice because startup aborts unless every migration applied, but the field is not a re-read of the ledger.

---

## Migration v1

> Phase C AAA schema (users, roles, sessions, audit, secrets, approvals, policies, services, accounting)

**Tables created (15):**

### `users` — User accounts: credentials, MFA, recovery codes, status, roles, lockout.

    - `username TEXT PRIMARY KEY`
    - `display_name TEXT NOT NULL`
    - `password_hash TEXT NOT NULL`
    - `mfa_secret_enc TEXT`
    - `mfa_enabled INTEGER NOT NULL DEFAULT 0`
    - `recovery_codes_json TEXT NOT NULL DEFAULT '[]'`
    - `status TEXT NOT NULL DEFAULT 'active'`
    - `roles_json TEXT NOT NULL DEFAULT '[]'`
    - `created_at TEXT NOT NULL`
    - `last_login_at TEXT`
    - `failed_attempts INTEGER NOT NULL DEFAULT 0`
    - `locked_until TEXT`

### `roles` — Role definitions (built-in vs custom).

    - `name TEXT PRIMARY KEY`
    - `display_name TEXT NOT NULL`
    - `builtin INTEGER NOT NULL DEFAULT 0`
    - `description TEXT NOT NULL DEFAULT ''`

### `role_permissions` — Role → permission grants (the stored RBAC matrix).

    - `role TEXT NOT NULL`
    - `permission TEXT NOT NULL`
    - `PRIMARY KEY (role, permission)`

### `sessions` — Login sessions (token hash, expiry, MFA state, pending flag).

    - `id TEXT PRIMARY KEY`
    - `token_hash TEXT NOT NULL`
    - `username TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `last_activity_at TEXT NOT NULL`
    - `expires_at TEXT NOT NULL`
    - `auth_method TEXT NOT NULL DEFAULT 'password'`
    - `mfa_verified INTEGER NOT NULL DEFAULT 0`
    - `state TEXT NOT NULL DEFAULT 'active'`
    - `pending INTEGER NOT NULL DEFAULT 0`

### `settings` — Engine key/value settings (incl. persisted `instance_id`).

    - `key TEXT PRIMARY KEY`
    - `value TEXT NOT NULL`

### `audit` — Append-only audit trail with hash chain (`prev_hash`/`hash`).

    - `id TEXT PRIMARY KEY`
    - `actor TEXT NOT NULL`
    - `action TEXT NOT NULL`
    - `resource TEXT NOT NULL DEFAULT ''`
    - `timestamp TEXT NOT NULL`
    - `result TEXT NOT NULL`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `prev_hash TEXT NOT NULL`
    - `hash TEXT NOT NULL`

### `secrets` — Secret references: encrypted values by reference.

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL UNIQUE`
    - `kind TEXT NOT NULL DEFAULT 'generic'`
    - `reference TEXT NOT NULL DEFAULT ''`
    - `value_enc TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `approvals` — Phase C AAA approval requests and decisions.

    - `id TEXT PRIMARY KEY`
    - `title TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `requested_by TEXT NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'pending'`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `decided_by TEXT`
    - `created_at TEXT NOT NULL`
    - `decided_at TEXT`

### `aaa_policies` — AAA policies (`rules_json`).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL UNIQUE`
    - `description TEXT NOT NULL DEFAULT ''`
    - `rules_json TEXT NOT NULL DEFAULT '{}'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `service_config` — Per-service configuration JSON.

    - `service TEXT PRIMARY KEY`
    - `config_json TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `clients` — AAA clients (RADIUS/AAA endpoints, encrypted secrets).

    - `id TEXT PRIMARY KEY`
    - `service TEXT NOT NULL`
    - `name TEXT NOT NULL`
    - `address TEXT NOT NULL`
    - `secret_enc TEXT NOT NULL`
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `server_groups` — AAA server groups and members.

    - `id TEXT PRIMARY KEY`
    - `service TEXT NOT NULL`
    - `name TEXT NOT NULL`
    - `members_json TEXT NOT NULL DEFAULT '[]'`
    - `description TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`

### `accounting` — AAA accounting records.

    - `id TEXT PRIMARY KEY`
    - `service TEXT NOT NULL`
    - `username TEXT NOT NULL DEFAULT ''`
    - `client TEXT NOT NULL DEFAULT ''`
    - `action TEXT NOT NULL`
    - `started_at TEXT NOT NULL`
    - `stopped_at TEXT`
    - `result TEXT NOT NULL DEFAULT ''`
    - `details_json TEXT NOT NULL DEFAULT '{}'`

### `security_events` — Security events (login failures, lockouts, etc.).

    - `id TEXT PRIMARY KEY`
    - `event_type TEXT NOT NULL`
    - `severity TEXT NOT NULL DEFAULT 'info'`
    - `actor TEXT NOT NULL DEFAULT ''`
    - `detail TEXT NOT NULL DEFAULT ''`
    - `timestamp TEXT NOT NULL`

### `access_decisions` — Allow/deny decisions, incl. recorded permission denials.

    - `id TEXT PRIMARY KEY`
    - `actor TEXT NOT NULL`
    - `resource TEXT NOT NULL`
    - `decision TEXT NOT NULL`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `timestamp TEXT NOT NULL`

**Indexes created (2):** `idx_sessions_token` on `sessions`(token_hash), `idx_sessions_user` on `sessions`(username)

No seed rows. The v1 DDL is the Phase C schema moved verbatim; see the module docstring (migrations.rs:20-31).

---

## Migration v2

> ITSM Step 2: native incident management (incidents, activities, watchers, links, attachments, custom fields, outbox)

**Tables created (8):**

### `itsm_incidents` — Incident management (Step 2).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `title TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `category TEXT NOT NULL`
    - `subcategory TEXT`
    - `service TEXT`
    - `configuration_item_id TEXT`
    - `impact INTEGER NOT NULL`
    - `urgency INTEGER NOT NULL`
    - `priority TEXT NOT NULL`
    - `priority_override TEXT`
    - `priority_override_by TEXT`
    - `priority_override_reason TEXT`
    - `reporter_id TEXT NOT NULL`
    - `reported_for_id TEXT`
    - `assignee_id TEXT`
    - `assignment_group TEXT`
    - `lifecycle_state TEXT NOT NULL DEFAULT 'new'`
    - `approval_state TEXT NOT NULL DEFAULT 'not-required'`
    - `execution_state TEXT NOT NULL DEFAULT 'not-applicable'`
    - `verification_state TEXT NOT NULL DEFAULT 'not-applicable'`
    - `sync_state_json TEXT NOT NULL DEFAULT '{}'`
    - `resolution_code TEXT`
    - `resolution_notes TEXT`
    - `duplicate_of_id TEXT REFERENCES itsm_incidents(id)`
    - `work_started_at TEXT`
    - `first_response_at TEXT`
    - `resolved_at TEXT`
    - `closed_at TEXT`
    - `cancelled_reason TEXT`
    - `reopen_count INTEGER NOT NULL DEFAULT 0`
    - `major_incident INTEGER NOT NULL DEFAULT 0`
    - `major_incident_manager_id TEXT`
    - `parent_incident_id TEXT REFERENCES itsm_incidents(id)`
    - `linked_problem_id TEXT`
    - `sla_policy_id TEXT`
    - `response_due_at TEXT`
    - `resolution_due_at TEXT`
    - `response_breached INTEGER NOT NULL DEFAULT 0`
    - `resolution_breached INTEGER NOT NULL DEFAULT 0`
    - `sla_paused INTEGER NOT NULL DEFAULT 0`
    - `total_paused_minutes INTEGER NOT NULL DEFAULT 0`
    - `pending_reason TEXT`
    - `tags_json TEXT NOT NULL DEFAULT '[]'`
    - `source TEXT NOT NULL DEFAULT 'api'`
    - `external_id TEXT`
    - `origin_system TEXT NOT NULL DEFAULT 'molecule'`
    - `origin_instance TEXT NOT NULL DEFAULT ''`
    - `ownership TEXT NOT NULL DEFAULT 'molecule'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

### `itsm_incident_activities` — Incident management (Step 2).

    - `id TEXT PRIMARY KEY`
    - `incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `kind TEXT NOT NULL`
    - `actor TEXT NOT NULL`
    - `body TEXT NOT NULL DEFAULT ''`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `created_at TEXT NOT NULL`

### `itsm_incident_watchers` — Incident management (Step 2).

    - `incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `user_id TEXT NOT NULL`
    - `added_by TEXT NOT NULL`
    - `added_at TEXT NOT NULL`
    - `PRIMARY KEY (incident_id, user_id)`

### `itsm_incident_links` — Incident management (Step 2).

    - `id TEXT PRIMARY KEY`
    - `from_incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `to_incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `link_type TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (from_incident_id, to_incident_id, link_type)`

### `itsm_incident_attachments` — Incident management (Step 2).

    - `id TEXT PRIMARY KEY`
    - `incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `file_name TEXT NOT NULL`
    - `size_bytes INTEGER NOT NULL DEFAULT 0`
    - `content_hash TEXT NOT NULL DEFAULT ''`
    - `external_ref TEXT NOT NULL`
    - `uploaded_by TEXT NOT NULL`
    - `uploaded_at TEXT NOT NULL`

### `itsm_custom_field_defs` — Custom-field definitions/values (Step 2).

    - `id TEXT PRIMARY KEY`
    - `record_type TEXT NOT NULL`
    - `key TEXT NOT NULL`
    - `label TEXT NOT NULL`
    - `field_type TEXT NOT NULL`
    - `required INTEGER NOT NULL DEFAULT 0`
    - `options_json TEXT NOT NULL DEFAULT '[]'`
    - `min_value TEXT`
    - `max_value TEXT`
    - `max_length INTEGER`
    - `status TEXT NOT NULL DEFAULT 'active'`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (record_type, key)`

### `itsm_custom_field_values` — Custom-field definitions/values (Step 2).

    - `id TEXT PRIMARY KEY`
    - `record_type TEXT NOT NULL`
    - `record_id TEXT NOT NULL`
    - `definition_id TEXT NOT NULL REFERENCES itsm_custom_field_defs(id)`
    - `definition_version INTEGER NOT NULL`
    - `value_json TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (record_type, record_id, definition_id)`

### `itsm_outbox` — Transactional outbox for events (Step 2; envelope columns added v7, v17).

    - `event_id TEXT PRIMARY KEY`
    - `event_type TEXT NOT NULL`
    - `event_version INTEGER NOT NULL DEFAULT 1`
    - `occurred_at TEXT NOT NULL`
    - `producer TEXT NOT NULL DEFAULT 'molecule-engine'`
    - `entity_type TEXT NOT NULL`
    - `entity_id TEXT NOT NULL`
    - `aggregate_id TEXT NOT NULL`
    - `actor_json TEXT NOT NULL DEFAULT '{}'`
    - `correlation_id TEXT`
    - `causation_id TEXT`
    - `aggregate_sequence INTEGER NOT NULL`
    - `payload_json TEXT NOT NULL DEFAULT '{}'`
    - `status TEXT NOT NULL DEFAULT 'pending'`
    - `attempts INTEGER NOT NULL DEFAULT 0`
    - `next_attempt_at TEXT`
    - `created_at TEXT NOT NULL`
    - `dispatched_at TEXT`
    - `last_error TEXT`

**Indexes created (12):** `idx_itsm_incidents_state` on `itsm_incidents`(lifecycle_state), `idx_itsm_incidents_priority` on `itsm_incidents`(priority), `idx_itsm_incidents_assignee` on `itsm_incidents`(assignee_id), `idx_itsm_incidents_category` on `itsm_incidents`(category), `idx_itsm_incidents_created` on `itsm_incidents`(created_at), `idx_itsm_activities_incident` on `itsm_incident_activities`(incident_id, created_at), `idx_itsm_links_from` on `itsm_incident_links`(from_incident_id), `idx_itsm_links_to` on `itsm_incident_links`(to_incident_id), `idx_itsm_attachments_incident` on `itsm_incident_attachments`(incident_id), `idx_itsm_cf_values_record` on `itsm_custom_field_values`(record_type, record_id), `idx_itsm_outbox_status` on `itsm_outbox`(status, created_at), `idx_itsm_outbox_entity` on `itsm_outbox`(entity_id, aggregate_sequence)

No seed rows.

---

## Migration v3

> ITSM Step 3: change management (changes, steps, checks, approvals, templates, execution log, links, calendar, conflicts, activities, attachments)

**Tables created (12):**

### `itsm_changes` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `title TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `change_type TEXT NOT NULL`
    - `origin TEXT NOT NULL`
    - `template_id TEXT`
    - `template_version INTEGER`
    - `requester_id TEXT NOT NULL`
    - `lifecycle_state TEXT NOT NULL DEFAULT 'draft'`
    - `approval_state TEXT NOT NULL DEFAULT 'not-required'`
    - `execution_state TEXT NOT NULL DEFAULT 'not-executed'`
    - `verification_state TEXT NOT NULL DEFAULT 'not-verified'`
    - `rollback_state TEXT NOT NULL DEFAULT 'not-required'`
    - `risk_level TEXT`
    - `risk_assessment TEXT`
    - `impact_assessment TEXT`
    - `implementation_plan TEXT`
    - `verification_plan TEXT`
    - `backout_plan TEXT`
    - `backout_not_applicable INTEGER NOT NULL DEFAULT 0`
    - `backout_not_applicable_reason TEXT`
    - `configuration_item_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `no_ci INTEGER NOT NULL DEFAULT 0`
    - `no_ci_reason TEXT`
    - `scheduled_start TEXT`
    - `scheduled_end TEXT`
    - `window_timezone TEXT`
    - `unscheduled INTEGER NOT NULL DEFAULT 0`
    - `executed_at TEXT`
    - `executed_by TEXT`
    - `verified_at TEXT`
    - `verified_by TEXT`
    - `approval_policy_json TEXT NOT NULL DEFAULT '{}'`
    - `approval_instance_id TEXT`
    - `conflict_checked_at TEXT`
    - `dry_run_result_json TEXT`
    - `backup_ref TEXT`
    - `policy_violation_json TEXT`
    - `cancelled_reason TEXT`
    - `closed_reason TEXT`
    - `closure_notes TEXT`
    - `failure_kind TEXT`
    - `failure_note TEXT`
    - `linked_incident_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `linked_problem_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `linked_request_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `deviation_from_template TEXT`
    - `source TEXT NOT NULL DEFAULT 'api'`
    - `external_id TEXT`
    - `origin_system TEXT NOT NULL DEFAULT 'molecule'`
    - `origin_instance TEXT NOT NULL DEFAULT ''`
    - `ownership TEXT NOT NULL DEFAULT 'molecule'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

### `itsm_change_steps` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `position INTEGER NOT NULL`
    - `title TEXT NOT NULL`
    - `ci_id TEXT`
    - `action TEXT NOT NULL DEFAULT ''`
    - `expected_outcome TEXT NOT NULL DEFAULT ''`
    - `state TEXT NOT NULL DEFAULT 'pending'`
    - `dry_run_supported INTEGER NOT NULL DEFAULT 1`
    - `backup_supported INTEGER NOT NULL DEFAULT 1`
    - `lockout_risk INTEGER NOT NULL DEFAULT 0`
    - `detail TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (change_id, position)`

### `itsm_change_checks` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `kind TEXT NOT NULL`
    - `name TEXT NOT NULL`
    - `required INTEGER NOT NULL DEFAULT 1`
    - `result TEXT NOT NULL DEFAULT 'pending'`
    - `evidence TEXT`
    - `checked_by TEXT`
    - `checked_at TEXT`
    - `UNIQUE (change_id, kind, name)`

### `itsm_change_approvals` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `policy_type TEXT NOT NULL`
    - `policy_json TEXT NOT NULL DEFAULT '{}'`
    - `state TEXT NOT NULL DEFAULT 'pending'`
    - `current_step INTEGER NOT NULL DEFAULT 0`
    - `deciders_json TEXT NOT NULL DEFAULT '[]'`
    - `delegations_json TEXT NOT NULL DEFAULT '[]'`
    - `expires_at TEXT`
    - `requested_by TEXT NOT NULL`
    - `requested_at TEXT NOT NULL`
    - `decided_at TEXT`
    - `decided_by TEXT`
    - `revoked_by TEXT`
    - `revoked_reason TEXT`
    - `pre_approved_template INTEGER NOT NULL DEFAULT 0`
    - `template_id TEXT`
    - `template_version INTEGER`
    - `revalidation_reason TEXT`

### `itsm_change_approval_decisions` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `approval_id TEXT NOT NULL REFERENCES itsm_change_approvals(id)`
    - `step_index INTEGER NOT NULL DEFAULT 0`
    - `decider TEXT NOT NULL`
    - `decision TEXT NOT NULL`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `delegated_from TEXT`
    - `decided_at TEXT NOT NULL`

### `itsm_change_templates` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT NOT NULL`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `name TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `steps_json TEXT NOT NULL DEFAULT '[]'`
    - `verification_plan TEXT NOT NULL DEFAULT ''`
    - `backout_plan TEXT NOT NULL DEFAULT ''`
    - `risk_level TEXT NOT NULL DEFAULT 'medium'`
    - `allowed_ci_scope_json TEXT NOT NULL DEFAULT '[]'`
    - `allowed_windows_json TEXT NOT NULL DEFAULT '[]'`
    - `approval_policy_id TEXT`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `deactivated_at TEXT`
    - `deactivated_by TEXT`
    - `PRIMARY KEY (id, version)`

### `itsm_change_execution_log` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `step_position INTEGER`
    - `step_title TEXT`
    - `started_at TEXT`
    - `finished_at TEXT`
    - `outcome TEXT NOT NULL`
    - `failure_kind TEXT`
    - `detail TEXT NOT NULL DEFAULT ''`
    - `actor TEXT NOT NULL`
    - `created_at TEXT NOT NULL`

### `itsm_change_links` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `target_type TEXT NOT NULL`
    - `target_id TEXT NOT NULL`
    - `link_type TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (change_id, target_type, target_id, link_type)`

### `itsm_change_calendar` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `kind TEXT NOT NULL`
    - `name TEXT NOT NULL`
    - `ci_scope_json TEXT NOT NULL DEFAULT '[]'`
    - `start_at TEXT NOT NULL`
    - `end_at TEXT NOT NULL`
    - `timezone TEXT NOT NULL DEFAULT 'UTC'`
    - `owner TEXT NOT NULL DEFAULT ''`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`

### `itsm_change_conflicts` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `other_type TEXT NOT NULL`
    - `other_id TEXT NOT NULL`
    - `other_number TEXT`
    - `shared_ci_json TEXT NOT NULL DEFAULT '[]'`
    - `overlap_start TEXT NOT NULL`
    - `overlap_end TEXT NOT NULL`
    - `conflict_kind TEXT NOT NULL`
    - `state TEXT NOT NULL DEFAULT 'open'`
    - `resolver TEXT`
    - `reason TEXT`
    - `created_at TEXT NOT NULL`
    - `resolved_at TEXT`

### `itsm_change_activities` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `kind TEXT NOT NULL`
    - `actor TEXT NOT NULL`
    - `body TEXT NOT NULL DEFAULT ''`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `created_at TEXT NOT NULL`

### `itsm_change_attachments` — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `file_name TEXT NOT NULL`
    - `size_bytes INTEGER NOT NULL DEFAULT 0`
    - `content_hash TEXT NOT NULL DEFAULT ''`
    - `external_ref TEXT NOT NULL`
    - `uploaded_by TEXT NOT NULL`
    - `uploaded_at TEXT NOT NULL`

**Indexes created (17):** `idx_itsm_changes_state` on `itsm_changes`(lifecycle_state), `idx_itsm_changes_type` on `itsm_changes`(change_type), `idx_itsm_changes_risk` on `itsm_changes`(risk_level), `idx_itsm_changes_created` on `itsm_changes`(created_at), `idx_itsm_changes_window` on `itsm_changes`(scheduled_start, scheduled_end), `idx_itsm_change_steps_change` on `itsm_change_steps`(change_id, position), `idx_itsm_change_checks_change` on `itsm_change_checks`(change_id, kind), `idx_itsm_change_approvals_change` on `itsm_change_approvals`(change_id, requested_at), `idx_itsm_change_decisions_approval` on `itsm_change_approval_decisions`(approval_id, decided_at), `idx_itsm_change_templates_name` on `itsm_change_templates`(name, version), `idx_itsm_change_exec_log` on `itsm_change_execution_log`(change_id, created_at), `idx_itsm_change_links_change` on `itsm_change_links`(change_id), `idx_itsm_change_links_target` on `itsm_change_links`(target_type, target_id), `idx_itsm_change_calendar_window` on `itsm_change_calendar`(start_at, end_at), `idx_itsm_change_conflicts_change` on `itsm_change_conflicts`(change_id, state), `idx_itsm_change_activities_change` on `itsm_change_activities`(change_id, created_at), `idx_itsm_change_attachments_change` on `itsm_change_attachments`(change_id)

No seed rows.

---

## Migration v4

> ITSM Step 4: problems, service requests, CMDB, service catalog, SLA evaluation, knowledge (problems, requests, generic approvals, CMDB classes/CIs/relationships/reconciliation, catalog items, SLA policies/calendars/evaluations, knowledge articles/revisions)

**Tables created (24):**

### `itsm_problems` — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `title TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `lifecycle_state TEXT NOT NULL DEFAULT 'new'`
    - `approval_state TEXT NOT NULL DEFAULT 'not-required'`
    - `execution_state TEXT NOT NULL DEFAULT 'not-applicable'`
    - `verification_state TEXT NOT NULL DEFAULT 'not-verified'`
    - `owner_id TEXT`
    - `assignment_group TEXT`
    - `investigation_team_json TEXT NOT NULL DEFAULT '[]'`
    - `cause_category TEXT`
    - `root_cause TEXT`
    - `workaround TEXT`
    - `known_error INTEGER NOT NULL DEFAULT 0`
    - `impact_assessment TEXT`
    - `trend_notes TEXT`
    - `fix_change_id TEXT`
    - `resolution_code TEXT`
    - `resolution_notes TEXT`
    - `resolved_at TEXT`
    - `closed_at TEXT`
    - `cancelled_reason TEXT`
    - `reopen_count INTEGER NOT NULL DEFAULT 0`
    - `review_cadence_days INTEGER NOT NULL DEFAULT 30`
    - `next_review_at TEXT`
    - `ci_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `affected_services_json TEXT NOT NULL DEFAULT '[]'`
    - `source TEXT NOT NULL DEFAULT 'api'`
    - `external_id TEXT`
    - `origin_system TEXT NOT NULL DEFAULT 'molecule'`
    - `origin_instance TEXT NOT NULL DEFAULT ''`
    - `ownership TEXT NOT NULL DEFAULT 'molecule'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

### `itsm_problem_incidents` — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `problem_id TEXT NOT NULL REFERENCES itsm_problems(id)`
    - `incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `linked_by TEXT NOT NULL`
    - `linked_at TEXT NOT NULL`
    - `UNIQUE (problem_id, incident_id)`

### `itsm_problem_action_items` — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `problem_id TEXT NOT NULL REFERENCES itsm_problems(id)`
    - `title TEXT NOT NULL`
    - `owner_id TEXT`
    - `state TEXT NOT NULL DEFAULT 'pending'`
    - `due_date TEXT`
    - `evidence TEXT`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `itsm_problem_evidence` — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `problem_id TEXT NOT NULL REFERENCES itsm_problems(id)`
    - `kind TEXT NOT NULL`
    - `reference TEXT NOT NULL`
    - `note TEXT NOT NULL DEFAULT ''`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`

### `itsm_problem_activities` — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `problem_id TEXT NOT NULL REFERENCES itsm_problems(id)`
    - `kind TEXT NOT NULL`
    - `actor TEXT NOT NULL`
    - `body TEXT NOT NULL DEFAULT ''`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `created_at TEXT NOT NULL`

### `itsm_problem_attachments` — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `problem_id TEXT NOT NULL REFERENCES itsm_problems(id)`
    - `file_name TEXT NOT NULL`
    - `size_bytes INTEGER NOT NULL DEFAULT 0`
    - `content_hash TEXT NOT NULL DEFAULT ''`
    - `external_ref TEXT NOT NULL`
    - `uploaded_by TEXT NOT NULL`
    - `uploaded_at TEXT NOT NULL`

### `itsm_requests` — Service requests (Step 4).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `title TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `catalog_item_id TEXT`
    - `catalog_item_version INTEGER`
    - `request_type TEXT NOT NULL DEFAULT 'uncatalogued'`
    - `requester_id TEXT NOT NULL`
    - `requested_for_id TEXT`
    - `assignee_id TEXT`
    - `assignment_group TEXT`
    - `lifecycle_state TEXT NOT NULL DEFAULT 'submitted'`
    - `approval_state TEXT NOT NULL DEFAULT 'not-required'`
    - `execution_state TEXT NOT NULL DEFAULT 'not-executed'`
    - `verification_state TEXT NOT NULL DEFAULT 'not-verified'`
    - `approval_instance_id TEXT`
    - `requested_fields_json TEXT NOT NULL DEFAULT '{}'`
    - `fulfilment_evidence TEXT`
    - `cost REAL`
    - `cost_currency TEXT`
    - `due_date TEXT`
    - `response_due_at TEXT`
    - `fulfilment_due_at TEXT`
    - `response_breached INTEGER NOT NULL DEFAULT 0`
    - `fulfilment_breached INTEGER NOT NULL DEFAULT 0`
    - `sla_paused INTEGER NOT NULL DEFAULT 0`
    - `total_paused_minutes INTEGER NOT NULL DEFAULT 0`
    - `sla_policy_id TEXT`
    - `ci_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `linked_change_id TEXT`
    - `linked_incident_id TEXT`
    - `cancelled_reason TEXT`
    - `rejected_reason TEXT`
    - `closed_reason TEXT`
    - `reopen_count INTEGER NOT NULL DEFAULT 0`
    - `fulfilled_at TEXT`
    - `closed_at TEXT`
    - `source TEXT NOT NULL DEFAULT 'api'`
    - `external_id TEXT`
    - `origin_system TEXT NOT NULL DEFAULT 'molecule'`
    - `origin_instance TEXT NOT NULL DEFAULT ''`
    - `ownership TEXT NOT NULL DEFAULT 'molecule'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

### `itsm_request_tasks` — Service requests (Step 4).

    - `id TEXT PRIMARY KEY`
    - `request_id TEXT NOT NULL REFERENCES itsm_requests(id)`
    - `position INTEGER NOT NULL`
    - `title TEXT NOT NULL`
    - `owner_id TEXT`
    - `state TEXT NOT NULL DEFAULT 'pending'`
    - `evidence TEXT`
    - `depends_on_json TEXT NOT NULL DEFAULT '[]'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (request_id, position)`

### `itsm_request_activities` — Service requests (Step 4).

    - `id TEXT PRIMARY KEY`
    - `request_id TEXT NOT NULL REFERENCES itsm_requests(id)`
    - `kind TEXT NOT NULL`
    - `actor TEXT NOT NULL`
    - `body TEXT NOT NULL DEFAULT ''`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `created_at TEXT NOT NULL`

### `itsm_request_attachments` — Service requests (Step 4).

    - `id TEXT PRIMARY KEY`
    - `request_id TEXT NOT NULL REFERENCES itsm_requests(id)`
    - `file_name TEXT NOT NULL`
    - `size_bytes INTEGER NOT NULL DEFAULT 0`
    - `content_hash TEXT NOT NULL DEFAULT ''`
    - `external_ref TEXT NOT NULL`
    - `uploaded_by TEXT NOT NULL`
    - `uploaded_at TEXT NOT NULL`

### `itsm_approvals` — Shared (generic) approvals (Step 4).

    - `id TEXT PRIMARY KEY`
    - `record_type TEXT NOT NULL`
    - `record_id TEXT NOT NULL`
    - `record_number TEXT`
    - `policy_type TEXT NOT NULL`
    - `policy_json TEXT NOT NULL DEFAULT '{}'`
    - `state TEXT NOT NULL DEFAULT 'pending'`
    - `current_step INTEGER NOT NULL DEFAULT 0`
    - `deciders_json TEXT NOT NULL DEFAULT '[]'`
    - `delegations_json TEXT NOT NULL DEFAULT '[]'`
    - `expires_at TEXT`
    - `requested_by TEXT NOT NULL`
    - `requested_at TEXT NOT NULL`
    - `decided_at TEXT`
    - `decided_by TEXT`
    - `revoked_by TEXT`
    - `revoked_reason TEXT`

### `itsm_approval_decisions` — Shared (generic) approvals (Step 4).

    - `id TEXT PRIMARY KEY`
    - `approval_id TEXT NOT NULL REFERENCES itsm_approvals(id)`
    - `step_index INTEGER NOT NULL DEFAULT 0`
    - `decider TEXT NOT NULL`
    - `decision TEXT NOT NULL`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `delegated_from TEXT`
    - `decided_at TEXT NOT NULL`

### `itsm_cmdb_classes` — CMDB (Step 4).

    - `class_name TEXT PRIMARY KEY`
    - `parent_class TEXT`
    - `display_name TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `attributes_json TEXT NOT NULL DEFAULT '[]'`
    - `allowed_relationships_json TEXT NOT NULL DEFAULT '[]'`
    - `lifecycle_states_json TEXT NOT NULL DEFAULT '["proposed","active","maintenance","decommissioned","superseded","cancelled"]'`
    - `abstract INTEGER NOT NULL DEFAULT 0`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL DEFAULT 'system'`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `itsm_cmdb_cis` — CMDB (Step 4).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `ci_class TEXT NOT NULL`
    - `ci_class_version INTEGER NOT NULL DEFAULT 1`
    - `name TEXT NOT NULL`
    - `display_name TEXT`
    - `description TEXT NOT NULL DEFAULT ''`
    - `attributes_json TEXT NOT NULL DEFAULT '{}'`
    - `status TEXT NOT NULL DEFAULT 'unknown'`
    - `operational_state TEXT NOT NULL DEFAULT 'in-service'`
    - `criticality TEXT NOT NULL DEFAULT 'medium'`
    - `owner_id TEXT`
    - `owner_group TEXT`
    - `site TEXT`
    - `serial_number TEXT`
    - `asset_tag TEXT`
    - `discovery_source TEXT`
    - `last_verified_at TEXT`
    - `confidence TEXT NOT NULL DEFAULT 'unverified'`
    - `lifecycle_state TEXT NOT NULL DEFAULT 'proposed'`
    - `superseded_by_id TEXT`
    - `source TEXT NOT NULL DEFAULT 'api'`
    - `external_id TEXT`
    - `origin_system TEXT NOT NULL DEFAULT 'molecule'`
    - `origin_instance TEXT NOT NULL DEFAULT ''`
    - `ownership TEXT NOT NULL DEFAULT 'molecule'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

### `itsm_cmdb_rels` — CMDB (Step 4).

    - `id TEXT PRIMARY KEY`
    - `rel_type TEXT NOT NULL`
    - `from_ci_id TEXT NOT NULL REFERENCES itsm_cmdb_cis(id)`
    - `to_ci_id TEXT NOT NULL REFERENCES itsm_cmdb_cis(id)`
    - `attributes_json TEXT NOT NULL DEFAULT '{}'`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (rel_type, from_ci_id, to_ci_id)`

### `itsm_cmdb_recon_conflicts` — CMDB (Step 4).

    - `id TEXT PRIMARY KEY`
    - `ci_id TEXT NOT NULL REFERENCES itsm_cmdb_cis(id)`
    - `attribute TEXT NOT NULL`
    - `values_json TEXT NOT NULL DEFAULT '{}'`
    - `state TEXT NOT NULL DEFAULT 'open'`
    - `resolution_json TEXT`
    - `source TEXT NOT NULL DEFAULT ''`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `resolved_by TEXT`
    - `resolved_at TEXT`

### `itsm_catalog_items` — Service catalog (Step 4).

    - `id TEXT NOT NULL`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `name TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `category TEXT NOT NULL`
    - `subcategory TEXT`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `owner_group TEXT`
    - `support_group TEXT`
    - `form_fields_json TEXT NOT NULL DEFAULT '[]'`
    - `approval_required INTEGER NOT NULL DEFAULT 0`
    - `approval_policy_json TEXT NOT NULL DEFAULT '{}'`
    - `auto_approve_when_json TEXT`
    - `fulfilment_type TEXT NOT NULL DEFAULT 'manual'`
    - `fulfilment_tasks_json TEXT NOT NULL DEFAULT '[]'`
    - `expected_duration_minutes INTEGER`
    - `fulfilment_group TEXT`
    - `cost REAL`
    - `cost_currency TEXT`
    - `sla_policy_id TEXT`
    - `visible_to_roles_json TEXT NOT NULL DEFAULT '[]'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deactivated_at TEXT`
    - `deactivated_by TEXT`
    - `PRIMARY KEY (id, version)`

### `itsm_sla_calendars` — SLA policies, calendars, evaluations (Step 4).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `timezone TEXT NOT NULL DEFAULT 'UTC'`
    - `offset_minutes INTEGER NOT NULL DEFAULT 0`
    - `dst_transitions_json TEXT NOT NULL DEFAULT '[]'`
    - `working_hours_json TEXT NOT NULL DEFAULT '{}'`
    - `holidays_json TEXT NOT NULL DEFAULT '[]'`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `itsm_sla_policies` — SLA policies, calendars, evaluations (Step 4).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `scope_json TEXT NOT NULL DEFAULT '{}'`
    - `response_minutes_json TEXT NOT NULL DEFAULT '{}'`
    - `resolution_minutes_json TEXT NOT NULL DEFAULT '{}'`
    - `fulfilment_minutes_json TEXT NOT NULL DEFAULT '{}'`
    - `calendar_id TEXT NOT NULL`
    - `warning_percent INTEGER NOT NULL DEFAULT 75`
    - `pause_on_pending_requester INTEGER NOT NULL DEFAULT 1`
    - `escalation_json TEXT NOT NULL DEFAULT '{}'`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `itsm_sla_evaluations` — SLA policies, calendars, evaluations (Step 4).

    - `id TEXT PRIMARY KEY`
    - `entity_type TEXT NOT NULL`
    - `entity_id TEXT NOT NULL`
    - `policy_id TEXT NOT NULL`
    - `target TEXT NOT NULL`
    - `due_at TEXT`
    - `state TEXT NOT NULL DEFAULT 'active'`
    - `warned_at TEXT`
    - `breached_at TEXT`
    - `paused_total_minutes INTEGER NOT NULL DEFAULT 0`
    - `pause_started_at TEXT`
    - `evaluated_at TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (entity_type, entity_id, target)`

### `itsm_knowledge_articles` — Knowledge base (Step 4).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `current_version INTEGER NOT NULL DEFAULT 1`
    - `state TEXT NOT NULL DEFAULT 'draft'`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

### `itsm_knowledge_revisions` — Knowledge base (Step 4).

    - `id TEXT PRIMARY KEY`
    - `article_id TEXT NOT NULL REFERENCES itsm_knowledge_articles(id)`
    - `version INTEGER NOT NULL`
    - `title TEXT NOT NULL`
    - `summary TEXT NOT NULL DEFAULT ''`
    - `body TEXT NOT NULL DEFAULT ''`
    - `category TEXT NOT NULL DEFAULT 'general'`
    - `tags_json TEXT NOT NULL DEFAULT '[]'`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `state TEXT NOT NULL DEFAULT 'draft'`
    - `author_id TEXT NOT NULL`
    - `reviewer_id TEXT`
    - `review_due_at TEXT`
    - `published_at TEXT`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (article_id, version)`

### `itsm_knowledge_links` — Knowledge base (Step 4).

    - `id TEXT PRIMARY KEY`
    - `article_id TEXT NOT NULL REFERENCES itsm_knowledge_articles(id)`
    - `article_version INTEGER NOT NULL`
    - `target_type TEXT NOT NULL`
    - `target_id TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (article_id, target_type, target_id)`

### `itsm_knowledge_feedback` — Knowledge base (Step 4).

    - `id TEXT PRIMARY KEY`
    - `article_id TEXT NOT NULL REFERENCES itsm_knowledge_articles(id)`
    - `article_version INTEGER NOT NULL`
    - `helpful INTEGER NOT NULL`
    - `note TEXT NOT NULL DEFAULT ''`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`

**Indexes created (25):** `idx_itsm_problems_state` on `itsm_problems`(lifecycle_state), `idx_itsm_problems_owner` on `itsm_problems`(owner_id), `idx_itsm_problem_incidents_problem` on `itsm_problem_incidents`(problem_id), `idx_itsm_problem_incidents_incident` on `itsm_problem_incidents`(incident_id), `idx_itsm_problem_actions_problem` on `itsm_problem_action_items`(problem_id), `idx_itsm_problem_evidence_problem` on `itsm_problem_evidence`(problem_id), `idx_itsm_problem_activities_problem` on `itsm_problem_activities`(problem_id, created_at), `idx_itsm_requests_state` on `itsm_requests`(lifecycle_state), `idx_itsm_requests_requester` on `itsm_requests`(requester_id), `idx_itsm_requests_catalog` on `itsm_requests`(catalog_item_id), `idx_itsm_request_tasks_request` on `itsm_request_tasks`(request_id, position), `idx_itsm_request_activities_request` on `itsm_request_activities`(request_id, created_at), `idx_itsm_approvals_record` on `itsm_approvals`(record_type, record_id, requested_at), `idx_itsm_approval_decisions_approval` on `itsm_approval_decisions`(approval_id, decided_at), `idx_itsm_cmdb_cis_class` on `itsm_cmdb_cis`(ci_class, name), `idx_itsm_cmdb_cis_serial` on `itsm_cmdb_cis`(ci_class, serial_number), `idx_itsm_cmdb_cis_asset` on `itsm_cmdb_cis`(asset_tag), `idx_itsm_cmdb_cis_state` on `itsm_cmdb_cis`(lifecycle_state, status), `idx_itsm_cmdb_rels_from` on `itsm_cmdb_rels`(from_ci_id, rel_type), `idx_itsm_cmdb_rels_to` on `itsm_cmdb_rels`(to_ci_id, rel_type), `idx_itsm_cmdb_recon_ci` on `itsm_cmdb_recon_conflicts`(ci_id, state), `idx_itsm_catalog_category` on `itsm_catalog_items`(category, active), `idx_itsm_sla_eval_entity` on `itsm_sla_evaluations`(entity_type, entity_id), `idx_itsm_kb_revisions_article` on `itsm_knowledge_revisions`(article_id, version), `idx_itsm_kb_feedback_article` on `itsm_knowledge_feedback`(article_id, article_version)

**Seed rows (`INSERT`, statements per table):** `itsm_catalog_items` ×1, `itsm_cmdb_classes` ×1, `itsm_sla_calendars` ×1, `itsm_sla_policies` ×1

Seed rows (all `INSERT OR IGNORE`, `created_by='system'`, `2026-12-01T00:00:00Z`): **24 CMDB classes** in `itsm_cmdb_classes` (hierarchy: `configuration-item` root; `hardware` > `network-device` > `device` > `switch`/`router`/`firewall`/`wireless-controller`/`access-point`; `hardware` > `server` > `physical-server`/`virtual-machine`; `logical` > `service` > `network-service`/`service-offering`, `application` > `business-application`; `network` > `link`/`vlan`/`subnet`/`ip-address`/`vpn-tunnel`); **2 SLA policies** (`sla-incident-default`, `sla-request-standard`); **2 SLA calendars** (`cal-24x7` UTC, `cal-business` Asia/Kolkata UTC+5:30); **10 catalog items** (`cat-vlan`, `cat-firewall-rule`, `cat-vpn-access`, `cat-dns-dhcp`, `cat-port-activation`, `cat-ip-allocation`, `cat-wireless-access`, `cat-circuit`, `cat-device-onboarding`, `cat-network-maintenance`).

---

## Migration v5

> ITSM Step 4 fix: add updated_by to itsm_sla_policies and itsm_sla_calendars (v4 created the tables without it, but updatePolicy/updateCalendar write it — both methods failed with UNKNOWN until this migration)

**Columns added (2):**

- `itsm_sla_policies`: `ADD COLUMN updated_by TEXT NOT NULL DEFAULT ''`
- `itsm_sla_calendars`: `ADD COLUMN updated_by TEXT NOT NULL DEFAULT ''`

No seed rows. Pure fix migration (see description).

---

## Migration v6

> ITSM Step 4 fix: add skipped_reason to itsm_request_tasks (updateTask required a reason when skipping, then discarded it — the reason was validated and never stored)

**Columns added (1):**

- `itsm_request_tasks`: `ADD COLUMN skipped_reason TEXT`

No seed rows. Pure fix migration (see description).

---

## Migration v7

> ITSM Step 5: universal event envelope + schema registry (141 event types at v1), per-consumer deliveries, ECA rules (4 seeded), Kafka config; outbox gains source/workspace/schema_id with in-place backfill

**Tables created (6):**

### `event_schemas` — Event envelope / schema registry / deliveries (Step 5).

    - `event_type TEXT NOT NULL`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `schema_id TEXT NOT NULL UNIQUE`
    - `compatibility TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `superseded_by TEXT`
    - `PRIMARY KEY (event_type, version)`

### `event_deliveries` — Event envelope / schema registry / deliveries (Step 5).

    - `event_id TEXT NOT NULL`
    - `consumer TEXT NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'pending'`
    - `attempts INTEGER NOT NULL DEFAULT 0`
    - `next_attempt_at TEXT`
    - `last_error TEXT`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `PRIMARY KEY (event_id, consumer)`

### `eca_rules` — Event-condition-action rules, versions, runs (Step 5).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `trigger_event_type TEXT NOT NULL`
    - `condition_json TEXT NOT NULL DEFAULT '{}'`
    - `actions_json TEXT NOT NULL DEFAULT '[]'`
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `eca_rule_versions` — Event-condition-action rules, versions, runs (Step 5).

    - `id TEXT PRIMARY KEY`
    - `rule_id TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `condition_json TEXT NOT NULL DEFAULT '{}'`
    - `actions_json TEXT NOT NULL DEFAULT '[]'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`

### `eca_rule_runs` — Event-condition-action rules, versions, runs (Step 5).

    - `id TEXT PRIMARY KEY`
    - `rule_id TEXT NOT NULL`
    - `rule_version INTEGER NOT NULL`
    - `triggering_event_id TEXT NOT NULL`
    - `correlation_id TEXT`
    - `condition_result INTEGER NOT NULL DEFAULT 0`
    - `actions_json TEXT NOT NULL DEFAULT '[]'`
    - `duration_ms INTEGER NOT NULL DEFAULT 0`
    - `created_at TEXT NOT NULL`

### `kafka_config` — Kafka producer configuration (Step 5).

    - `id TEXT PRIMARY KEY`
    - `broker TEXT NOT NULL`
    - `tls INTEGER NOT NULL DEFAULT 0`
    - `sasl_mechanism TEXT NOT NULL DEFAULT 'none'`
    - `sasl_username TEXT NOT NULL DEFAULT ''`
    - `password_secret_ref TEXT`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

**Columns added (3):**

- `itsm_outbox`: `ADD COLUMN source TEXT NOT NULL DEFAULT 'molecule'`
- `itsm_outbox`: `ADD COLUMN workspace TEXT NOT NULL DEFAULT 'default'`
- `itsm_outbox`: `ADD COLUMN schema_id TEXT NOT NULL DEFAULT ''`

**Indexes created (5):** `idx_itsm_outbox_type` on `itsm_outbox`(event_type, created_at), `idx_event_deliveries_status` on `event_deliveries`(status, next_attempt_at), `idx_eca_rule_versions_rule` on `eca_rule_versions`(rule_id, version), `idx_eca_rule_runs_rule` on `eca_rule_runs`(rule_id, created_at), `idx_eca_rule_runs_event` on `eca_rule_runs`(triggering_event_id)

**Data migrations (`UPDATE`, 1):**

- `UPDATE itsm_outbox SET schema_id = event_type || '/v' || event_version WHERE schema_id = '';`

**Seed rows (`INSERT`, statements per table):** `eca_rules` ×1, `event_schemas` ×141

**141 `event_schemas` rows** (v1 of the event catalogue: `itsm.incident.*`, `itsm.change.*`, `itsm.problem.*`, `itsm.request.*`, `itsm.task.*`, `itsm.cmdb.*`, `itsm.catalog.*`, `itsm.sla.*`, `itsm.approval.*`, `itsm.knowledge.*`, `itsm.notification.*`, `itsm.integration.*`, `itsm.sync.*`, `itsm.webhook.*`, `itsm.customfield.*`, `molecule.security.*`, `molecule.network.*` — count verified by counting `INSERT INTO event_schemas` statements in `MIGRATION_V7_SQL`). **4 seeded ECA rules** in `eca_rules`: `itsm.sla.evaluate-on-incident-created` (on `itsm.incident.created` → `sla.evaluate`), `itsm.sla.breach-notify`, `itsm.change.approved-reminder`, `itsm.knowledge.published-notify`. **1 `kafka_config` row** is *not* seeded here — `kafka_config` is created empty (see table list); the description's 'Kafka config' refers to the table, not a seed row. Data migration (backfill): `UPDATE itsm_outbox SET schema_id = event_type || '/v' || event_version WHERE schema_id = ''` — populates the new `schema_id` column on pre-existing outbox rows.

---

## Migration v8

> ITSM Step 6: global search (SQLite FTS5) — search_documents + standalone FTS5 table (no triggers), versioned search_mappings (v1 seeds), search_schema_versions, search_index_state; itsm.incident.sla_breached marked superseded by itsm.sla.breached

**Tables created (4):**

### `search_documents` — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `id INTEGER PRIMARY KEY`
    - `molecule_id TEXT NOT NULL UNIQUE`
    - `source_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `record_version INTEGER`
    - `number TEXT`
    - `title TEXT NOT NULL`
    - `body TEXT NOT NULL`
    - `status TEXT`
    - `assignee TEXT`
    - `owner TEXT`
    - `category TEXT`
    - `filters_json TEXT NOT NULL DEFAULT '{}'`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `indexed_at TEXT NOT NULL`
    - `schema_version INTEGER NOT NULL`

### `search_mappings` — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `record_type TEXT PRIMARY KEY`
    - `mapping_version INTEGER NOT NULL DEFAULT 1`
    - `text_fields_json TEXT NOT NULL`
    - `filter_fields_json TEXT NOT NULL`
    - `never_indexed_json TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL DEFAULT 'system'`

### `search_schema_versions` — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `provider TEXT PRIMARY KEY`
    - `schema_version INTEGER NOT NULL`
    - `tokenizer TEXT NOT NULL`
    - `prefix TEXT NOT NULL`
    - `bm25_title_weight REAL NOT NULL`
    - `bm25_body_weight REAL NOT NULL`
    - `updated_at TEXT NOT NULL`

### `search_index_state` — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `id TEXT PRIMARY KEY`
    - `last_indexed_event_id TEXT`
    - `last_audit_rowid INTEGER NOT NULL DEFAULT 0`
    - `backfill_done INTEGER NOT NULL DEFAULT 0`
    - `backfill_total INTEGER NOT NULL DEFAULT 0`
    - `backfill_indexed INTEGER NOT NULL DEFAULT 0`
    - `reindex_state_json TEXT NOT NULL DEFAULT '{}'`
    - `last_reconcile_json TEXT`
    - `updated_at TEXT NOT NULL`

**Virtual table:** `search_documents_fts` — FTS5 virtual table (`title, body, record_type UNINDEXED, status UNINDEXED, assignee UNINDEXED, owner UNINDEXED, category UNINDEXED, tokenize = 'unicode61 remove_diacritics 2', prefix = '2 3 4'`). SQLite also maintains its shadow tables (`search_documents_fts_data`, `search_documents_fts_idx`, `search_documents_fts_content`, `search_documents_fts_docsize`, `search_documents_fts_config`); those are SQLite-managed and do not appear in the migration DDL.

**Indexes created (2):** `idx_search_documents_type` on `search_documents`(record_type), `idx_search_documents_source` on `search_documents`(record_type, source_id)

**Data migrations (`UPDATE`, 1):**

- `UPDATE event_schemas SET superseded_by = 'itsm.sla.breached' WHERE event_type = 'itsm.incident.sla_breached' AND version = 1;`

**Seed rows (`INSERT`, statements per table):** `search_index_state` ×1, `search_mappings` ×11, `search_schema_versions` ×1

**11 `search_mappings` rows** (record types: `incident`, `change`, `problem`, `request`, `cmdb`, `knowledge`, `audit`, `user`, `device`, `secret`, `role` — v1 mapping seeds). **1 `search_schema_versions` row** (`fts5`, schema_version 1, tokenizer `unicode61 remove_diacritics 2`, prefix `2 3 4`, bm25 weights title 10.0 / body 1.0). **1 `search_index_state` row** (initial index state). Data migration: `UPDATE event_schemas SET superseded_by = 'itsm.sla.breached' WHERE event_type = 'itsm.incident.sla_breached' AND version = 1` — marks the incident-scoped SLA-breach event superseded by the SLA-scoped one.

---

## Migration v9

> ITSM Step 7: adapter framework — versioned adapter registry (10 platforms seeded; generic-rest implemented, 8 platform adapters registered as not-implemented for Step 8, custom SDK post-v1), instances + connection tests + capabilities (spec §6.2 seven states), versioned mappings, 1:1 correlations, Layer-3 snapshots, sync runs, manual-review queue, unknown-field quarantine, generic OpenAPI connector definitions; 3 new event types (connection_tested, mapping_changed, review_required)

**Tables created (11):**

### `integration_adapters` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `adapter_key TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `platform TEXT NOT NULL`
    - `adapter_version TEXT NOT NULL`
    - `api_versions_json TEXT NOT NULL DEFAULT '[]'`
    - `min_api_version TEXT NOT NULL DEFAULT ''`
    - `capabilities_json TEXT NOT NULL DEFAULT '[]'`
    - `event_types_json TEXT NOT NULL DEFAULT '[]'`
    - `implementation TEXT NOT NULL DEFAULT 'not-implemented'`
    - `notes TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`

### `integration_instances` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `adapter_key TEXT NOT NULL`
    - `display_name TEXT NOT NULL`
    - `base_url TEXT NOT NULL`
    - `api_version TEXT NOT NULL`
    - `deployment TEXT NOT NULL DEFAULT 'cloud'`
    - `auth_method TEXT NOT NULL DEFAULT 'api-key'`
    - `auth_secret_id TEXT`
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `allow_plaintext_loopback INTEGER NOT NULL DEFAULT 0`
    - `trusted_auto_import INTEGER NOT NULL DEFAULT 0`
    - `direction_defaults_json TEXT NOT NULL DEFAULT '{}'`
    - `ownership_json TEXT NOT NULL DEFAULT '{}'`
    - `health_state TEXT NOT NULL DEFAULT 'unknown'`
    - `last_tested_at TEXT`
    - `last_test_result_json TEXT`
    - `rate_limit_until TEXT`
    - `consecutive_429 INTEGER NOT NULL DEFAULT 0`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

### `integration_connection_tests` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `tested_at TEXT NOT NULL`
    - `tested_by TEXT NOT NULL`
    - `outcome TEXT NOT NULL`
    - `checks_json TEXT NOT NULL DEFAULT '{}'`
    - `error_code TEXT`
    - `error_message TEXT`
    - `latency_ms INTEGER NOT NULL DEFAULT 0`

### `integration_capabilities` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `instance_id TEXT NOT NULL`
    - `capability TEXT NOT NULL`
    - `state TEXT NOT NULL`
    - `limits_json TEXT NOT NULL DEFAULT '[]'`
    - `verified_at TEXT`
    - `basis TEXT NOT NULL DEFAULT ''`
    - `updated_at TEXT NOT NULL`
    - `PRIMARY KEY (instance_id, capability)`

### `integration_mappings` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `aggregate TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'draft'`
    - `definition_json TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `approved_by TEXT`
    - `approved_at TEXT`
    - `superseded_at TEXT`

### `integration_correlations` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `molecule_id TEXT NOT NULL`
    - `external_id TEXT NOT NULL`
    - `external_url TEXT`
    - `direction TEXT NOT NULL DEFAULT 'inbound'`
    - `field_direction_json TEXT NOT NULL DEFAULT '{}'`
    - `ownership_json TEXT NOT NULL DEFAULT '{}'`
    - `sync_state TEXT NOT NULL DEFAULT 'in_sync'`
    - `last_sync_at TEXT`
    - `last_external_version TEXT`
    - `last_synced_json TEXT NOT NULL DEFAULT '{}'`
    - `loop_count INTEGER NOT NULL DEFAULT 0`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `disabled_reason TEXT`
    - `UNIQUE(instance_id, record_type, external_id)`
    - `UNIQUE(instance_id, record_type, molecule_id)`

### `integration_snapshots` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `correlation_id TEXT`
    - `instance_id TEXT NOT NULL`
    - `external_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `fetched_at TEXT NOT NULL`
    - `fetch_method TEXT NOT NULL`
    - `payload_json TEXT NOT NULL`
    - `payload_bytes INTEGER NOT NULL`
    - `created_at TEXT NOT NULL`

### `integration_sync_runs` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `kind TEXT NOT NULL DEFAULT 'poll'`
    - `direction TEXT NOT NULL DEFAULT 'inbound'`
    - `status TEXT NOT NULL`
    - `mapping_version INTEGER`
    - `definition_version INTEGER`
    - `started_at TEXT NOT NULL`
    - `finished_at TEXT`
    - `counts_json TEXT NOT NULL DEFAULT '{}'`
    - `error_code TEXT`
    - `error_message TEXT`
    - `duration_ms INTEGER`
    - `started_by TEXT NOT NULL`

### `integration_review_queue` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `molecule_id TEXT`
    - `external_id TEXT`
    - `kind TEXT NOT NULL`
    - `field_name TEXT`
    - `old_value_json TEXT`
    - `incoming_value_json TEXT`
    - `current_value_json TEXT`
    - `ownership TEXT`
    - `proposed_resolution TEXT`
    - `reason TEXT NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'open'`
    - `sync_run_id TEXT`
    - `snapshot_id TEXT`
    - `created_at TEXT NOT NULL`
    - `resolved_by TEXT`
    - `resolved_at TEXT`
    - `resolution TEXT`
    - `resolution_note TEXT`

### `integration_quarantine` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `external_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `field_name TEXT NOT NULL`
    - `field_value_json TEXT`
    - `reason TEXT NOT NULL`
    - `sync_run_id TEXT`
    - `status TEXT NOT NULL DEFAULT 'open'`
    - `created_at TEXT NOT NULL`
    - `resolved_by TEXT`
    - `resolved_at TEXT`
    - `resolution TEXT`

### `integration_generic_definitions` — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'draft'`
    - `openapi_hash TEXT NOT NULL`
    - `openapi_version TEXT NOT NULL`
    - `document_json TEXT NOT NULL`
    - `selected_endpoints_json TEXT NOT NULL DEFAULT '[]'`
    - `allowlist_json TEXT NOT NULL DEFAULT '[]'`
    - `allow_write INTEGER NOT NULL DEFAULT 0`
    - `allow_delete INTEGER NOT NULL DEFAULT 0`
    - `pagination_json TEXT NOT NULL DEFAULT '{}'`
    - `rate_limit_json TEXT NOT NULL DEFAULT '{}'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `tested_at TEXT`
    - `tested_by TEXT`
    - `superseded_at TEXT`

**Indexes created (8):** `idx_integration_tests_instance` on `integration_connection_tests`(instance_id, tested_at), `idx_integration_mappings_instance` on `integration_mappings`(instance_id, aggregate, version), `idx_integration_corr_molecule` on `integration_correlations`(record_type, molecule_id), `idx_integration_snapshots_instance` on `integration_snapshots`(instance_id, external_id, fetched_at), `idx_integration_runs_instance` on `integration_sync_runs`(instance_id, started_at), `idx_integration_review_instance` on `integration_review_queue`(instance_id, status, created_at), `idx_integration_quarantine_instance` on `integration_quarantine`(instance_id, status, created_at), `idx_integration_generic_instance` on `integration_generic_definitions`(instance_id, version)

**Seed rows (`INSERT`, statements per table):** `event_schemas` ×3, `integration_adapters` ×10

**10 `integration_adapters` rows** (one `INSERT` per adapter, `adapter_version`/`implementation` as seeded): `servicenow` (ServiceNow, Table API v2, 0.0.0), `helix` (BMC Helix ITSM, 26.2, 0.0.0), `jira` (Jira Service Management, v3, 0.0.0), `manageengine` (ManageEngine ServiceDesk Plus, v3, 0.0.0), `ivanti` (Ivanti Neurons for ITSM, OData v2, 0.0.0), `freshservice` (Freshservice, v2, 0.0.0), `smax` (OpenText SMAX, no API versions, 0.0.0), `solarwinds` (SolarWinds Service Desk, v2.1, 0.0.0), `generic-rest` (Generic REST / OpenAPI, 3.x, **1.0.0, the only one seeded as implemented**), `custom-sdk` (Custom SDK (future), no API versions, 0.0.0, `not-implemented`, post-v1 only per S-09). The migration description's '8 platform adapters registered as not-implemented' is the 8 named platforms (ServiceNow, Helix, Jira, ManageEngine, Ivanti, Freshservice, SMAX, SolarWinds); `custom-sdk` is a 9th not-implemented row. **3 `event_schemas` rows**: `itsm.integration.connection_tested`, `itsm.integration.mapping_changed`, `itsm.integration.review_required`.

---

## Migration v10

> ITSM Step 8: external platform adapters (D-12 order) — 7 adapters flip to implemented v1.0.0 (ServiceNow Table API v2, Helix SaaS 26.2, Jira Cloud v3, ManageEngine v3, Ivanti OData v2, Freshservice v2, SolarWinds v2.1); SMAX stays not-implemented, gated (S-08: no version floor pinnable from verified docs). Registry rows only; no tables added, no instance/mapping/correlation data touched.

**Data migrations (`UPDATE`, 8):**

- `UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #1), v1.0.0. Table API v2 pinned;`
- `UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #2), v1.0.0. First profile: Helix ITSM SaaS 26.2 platform REST API + CMDB 23.3 read (S-06 RESOLVED-CONDITIONAL: if the estate is not SaaS 26.2, this profile switches and 26.2 findings become supported_untested). AR-JWT auth — token stored as an engine secret;`
- `UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #3), v1.0.0. Jira Cloud only in v1 (S-07 RESOLVED-CONDITIONAL;`
- `UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #4), v1.0.0. API v3;`
- `UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #5), v1.0.0. OData v2 + REST V2;`
- `UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #6), v1.0.0. API v2;`
- `UPDATE integration_adapters SET implementation = 'implemented', adapter_version = '1.0.0', notes = 'Step 8 adapter (D-12 order #8), v1.0.0. API v2.1 via Accept header (application/vnd.samanage.v2.1+json);`
- `UPDATE integration_adapters SET notes = 'Step 8 adapter (D-12 order #7). GATED (S-08): no version floor can be pinned from verified docs — the EMS REST API is versioned by product release (2022.11, 2023.05, 24.x, 25.x, 26.x), not by a URI version, and no version endpoint exists to refuse below at connect time. Web re-check 2026-12-01 confirmed EMS docs across releases with no pinnable API version. Adapter stays not-implemented until a version is pinned from verified docs + tenant test.' WHERE adapter_key = 'smax';`

No new rows. **8 `UPDATE` statements on `integration_adapters`** — 7 flip `implementation` to `'implemented'` and `adapter_version` to `'1.0.0'` (ServiceNow D-12 #1, Helix #2, Jira #3, ManageEngine #4, Ivanti #5, Freshservice #6, SolarWinds #8); the 8th only rewrites the `notes` of SMAX (D-12 #7) and leaves it gated/not-implemented (S-08: no version floor pinnable from verified docs). No tables added; no instance/mapping/correlation data touched.

---

## Migration v11

> ITSM Step 9: intelligence foundation — provider registry (rules implemented; laya-onnx + onnx-local not-configured stubs), versioned use-case registry (duplicate detection + classification active on rules; change.risk gated), model registry / model cards (2 seeded rule-pack cards, active), decision records with provenance, append-only feedback, versioned datasets (train/calibration/held-out), evaluation runs.

**Tables created (8):**

### `intel_providers` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `provider_id TEXT PRIMARY KEY`
    - `display_name TEXT NOT NULL`
    - `kind TEXT NOT NULL`
    - `status TEXT NOT NULL`
    - `version TEXT NOT NULL`
    - `adapter_version TEXT NOT NULL`
    - `capabilities_json TEXT NOT NULL DEFAULT '[]'`
    - `use_cases_json TEXT NOT NULL DEFAULT '[]'`
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `health TEXT NOT NULL DEFAULT 'unknown'`
    - `health_reason TEXT NOT NULL DEFAULT ''`
    - `health_checked_at TEXT`
    - `notes TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `intel_use_cases` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `use_case TEXT PRIMARY KEY`
    - `decision_type TEXT NOT NULL`
    - `provider_id TEXT`
    - `status TEXT NOT NULL`
    - `schema_version INTEGER NOT NULL DEFAULT 1`
    - `context_schema_json TEXT NOT NULL DEFAULT '{}'`
    - `option_set_json TEXT`
    - `thresholds_json TEXT NOT NULL DEFAULT '{}'`
    - `min_data INTEGER`
    - `gate_reason TEXT NOT NULL DEFAULT ''`
    - `notes TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `intel_models` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `model_id TEXT NOT NULL`
    - `version TEXT NOT NULL`
    - `use_case TEXT NOT NULL`
    - `kind TEXT NOT NULL`
    - `runtime TEXT NOT NULL`
    - `status TEXT NOT NULL`
    - `owner TEXT NOT NULL`
    - `input_schema_version INTEGER NOT NULL DEFAULT 1`
    - `output_schema_version INTEGER NOT NULL DEFAULT 1`
    - `feature_extractor_version INTEGER NOT NULL DEFAULT 1`
    - `licence TEXT NOT NULL DEFAULT ''`
    - `training_provenance_json TEXT NOT NULL DEFAULT '{}'`
    - `evaluation_summary_json TEXT NOT NULL DEFAULT '{}'`
    - `min_records INTEGER`
    - `calibration_status TEXT NOT NULL DEFAULT 'not-applicable'`
    - `integrity_sha256 TEXT`
    - `registered_by TEXT NOT NULL`
    - `approved_by TEXT`
    - `approved_at TEXT`
    - `approval_conditions TEXT NOT NULL DEFAULT ''`
    - `evaluation_id TEXT`
    - `activated_at TEXT`
    - `review_due_at TEXT`
    - `limitations TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (model_id, version)`

### `intel_decisions` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `use_case TEXT NOT NULL`
    - `decision_type TEXT NOT NULL`
    - `state TEXT NOT NULL`
    - `kind TEXT`
    - `provider_id TEXT`
    - `provider_version TEXT`
    - `model_id TEXT`
    - `model_version TEXT`
    - `input_schema_version INTEGER NOT NULL DEFAULT 1`
    - `feature_extractor_version INTEGER NOT NULL DEFAULT 1`
    - `source_record_type TEXT NOT NULL`
    - `source_record_id TEXT NOT NULL`
    - `source_record_version INTEGER NOT NULL`
    - `request_json TEXT NOT NULL DEFAULT '{}'`
    - `result_json TEXT NOT NULL DEFAULT '{}'`
    - `evidence_json TEXT NOT NULL DEFAULT '{}'`
    - `confidence REAL`
    - `validation_status TEXT NOT NULL DEFAULT 'validated'`
    - `validation_reason TEXT NOT NULL DEFAULT ''`
    - `duration_ms INTEGER NOT NULL DEFAULT 0`
    - `requested_by TEXT NOT NULL`
    - `requested_at TEXT NOT NULL`
    - `trigger_event_id TEXT`
    - `expires_at TEXT`
    - `human_decision TEXT`
    - `human_decision_by TEXT`
    - `human_decision_at TEXT`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `intel_feedback` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `decision_id TEXT NOT NULL REFERENCES intel_decisions(id)`
    - `original_recommendation_json TEXT NOT NULL`
    - `final_decision TEXT NOT NULL`
    - `final_values_json TEXT`
    - `correction_reason TEXT NOT NULL DEFAULT ''`
    - `note TEXT NOT NULL DEFAULT ''`
    - `reviewer TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (decision_id)`

### `intel_datasets` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `dataset_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `split TEXT NOT NULL`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `status TEXT NOT NULL DEFAULT 'active'`
    - `provenance_json TEXT NOT NULL DEFAULT '{}'`
    - `row_count INTEGER NOT NULL DEFAULT 0`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `quarantined_at TEXT`
    - `quarantine_reason TEXT NOT NULL DEFAULT ''`

### `intel_dataset_rows` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `dataset_id TEXT NOT NULL REFERENCES intel_datasets(id)`
    - `record_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `record_version INTEGER NOT NULL`
    - `label_json TEXT NOT NULL`
    - `features_json TEXT NOT NULL DEFAULT '{}'`
    - `source TEXT NOT NULL DEFAULT 'manual'`
    - `added_by TEXT NOT NULL`
    - `added_at TEXT NOT NULL`
    - `UNIQUE (dataset_id, record_id)`

### `intel_evaluations` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `evaluation_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `model_id TEXT NOT NULL`
    - `model_version TEXT NOT NULL`
    - `dataset_id TEXT NOT NULL`
    - `dataset_version INTEGER NOT NULL`
    - `harness_version TEXT NOT NULL`
    - `thresholds_json TEXT NOT NULL DEFAULT '{}'`
    - `metrics_json TEXT NOT NULL DEFAULT '{}'`
    - `baseline_metrics_json TEXT NOT NULL DEFAULT '{}'`
    - `baseline_margin REAL`
    - `calibration_status TEXT NOT NULL DEFAULT 'not-applicable'`
    - `passed INTEGER NOT NULL DEFAULT 0`
    - `rows_evaluated INTEGER NOT NULL DEFAULT 0`
    - `rows_skipped INTEGER NOT NULL DEFAULT 0`
    - `evaluated_by TEXT NOT NULL`
    - `evaluated_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`

**Indexes created (4):** `idx_intel_decisions_use_case_state` on `intel_decisions`(use_case, state), `idx_intel_decisions_source` on `intel_decisions`(source_record_type, source_record_id), `idx_intel_decisions_trigger` on `intel_decisions`(trigger_event_id), `idx_intel_dataset_rows_record` on `intel_dataset_rows`(record_id)

**Seed rows (`INSERT`, statements per table):** `intel_models` ×1, `intel_providers` ×1, `intel_use_cases` ×1

Seed rows (all `INSERT OR IGNORE`): **1 `intel_providers` row** (`rules` — 'Rules provider (deterministic, in-process)', `rule_based`, status `implemented`, version `1.0.0`, capabilities `choice`/`abstention`, use cases `incident.duplicate_detection` + `incident.classification`); **3 `intel_use_cases` rows** (`incident.duplicate_detection` active on `rules`, `incident.classification` active on `rules`, `change.risk` gated); **2 `intel_models` rows** (`model_rules_duplicate_v1`, `model_rules_classification_v1` — the '2 seeded rule-pack cards, active' of the description). `laya-onnx` / `onnx-local` providers are *not* seeded as rows — the description's 'not-configured stubs' means they exist only as code-level provider ids, not database rows.

---

## Migration v12

> ITSM Step 10: Laya prototype (evaluation-only) — prototype checkpoint identity registry (classic checkpoints only, opset 18, no artifact bundled) and prototype harness runs (rules-baseline metrics + calibration/abstention analysis vs the Step 9 baseline; runs against a not-configured provider recorded as blocked with the reason, never faked).

**Tables created (2):**

### `intel_prototype_checkpoints` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `checkpoint_id TEXT NOT NULL`
    - `revision TEXT`
    - `licence TEXT NOT NULL`
    - `opset INTEGER NOT NULL`
    - `source_url TEXT NOT NULL`
    - `sha256 TEXT`
    - `artifact_size_bytes INTEGER`
    - `export_provenance_json TEXT NOT NULL DEFAULT '{}'`
    - `status TEXT NOT NULL DEFAULT 'proposed'`
    - `registered_by TEXT NOT NULL`
    - `registered_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE(checkpoint_id, revision)`

### `intel_prototype_runs` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `run_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `provider_id TEXT NOT NULL`
    - `checkpoint_id TEXT`
    - `dataset_id TEXT NOT NULL`
    - `dataset_version INTEGER NOT NULL`
    - `harness_version TEXT NOT NULL`
    - `status TEXT NOT NULL`
    - `blocked_reason TEXT`
    - `metrics_json TEXT`
    - `calibration_json TEXT`
    - `abstention_json TEXT`
    - `baseline_metrics_json TEXT`
    - `baseline_margin REAL`
    - `thresholds_json TEXT NOT NULL`
    - `passed INTEGER`
    - `rows_evaluated INTEGER NOT NULL DEFAULT 0`
    - `rows_skipped INTEGER NOT NULL DEFAULT 0`
    - `evaluated_by TEXT NOT NULL`
    - `evaluated_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`

**Indexes created (3):** `idx_prototype_runs_use_case` on `intel_prototype_runs`(use_case), `idx_prototype_runs_dataset` on `intel_prototype_runs`(dataset_id), `idx_prototype_checkpoints_status` on `intel_prototype_checkpoints`(status)

No seed rows.

---

## Migration v13

> ITSM Step 11: Elasticsearch provider — search_elasticsearch_config (disabled by default; API key by secret reference only, never a value), search_elasticsearch_state (cached last-known state + last indexed event id + counts), search_es_pending (dual-write retry queue, never silently dropped), search_es_doc_versions (idempotent version guard; deletes win over earlier upserts), search_schema_versions gains the elasticsearch provider row (v1, index molecule_itsm_v1).

**Tables created (4):**

### `search_elasticsearch_config` — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `id INTEGER PRIMARY KEY CHECK (id = 1)`
    - `enabled INTEGER NOT NULL DEFAULT 0`
    - `model TEXT NOT NULL DEFAULT 'b'`
    - `base_url TEXT NOT NULL DEFAULT ''`
    - `api_key_secret_id TEXT`
    - `index_name TEXT NOT NULL DEFAULT 'molecule_itsm_v1'`
    - `created_by TEXT NOT NULL DEFAULT 'system'`
    - `updated_by TEXT NOT NULL DEFAULT 'system'`
    - `updated_at TEXT NOT NULL`

### `search_elasticsearch_state` — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `id INTEGER PRIMARY KEY CHECK (id = 1)`
    - `state TEXT NOT NULL DEFAULT 'not-configured'`
    - `last_probe_at TEXT`
    - `last_error TEXT`
    - `last_indexed_event_id TEXT`
    - `consecutive_failures INTEGER NOT NULL DEFAULT 0`
    - `counts_json TEXT`
    - `updated_at TEXT NOT NULL`

### `search_es_pending` — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `molecule_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `op TEXT NOT NULL`
    - `attempts INTEGER NOT NULL DEFAULT 0`
    - `last_error TEXT`
    - `next_retry_at TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `PRIMARY KEY (molecule_id, record_type)`

### `search_es_doc_versions` — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `molecule_id TEXT PRIMARY KEY`
    - `record_type TEXT NOT NULL`
    - `record_version INTEGER`
    - `deleted INTEGER NOT NULL DEFAULT 0`
    - `updated_at TEXT NOT NULL`

**Indexes created (1):** `idx_search_es_pending_retry` on `search_es_pending`(next_retry_at)

**Seed rows (`INSERT`, statements per table):** `search_elasticsearch_config` ×1, `search_elasticsearch_state` ×1, `search_schema_versions` ×1

Seed rows (all `INSERT OR IGNORE`): **1 `search_elasticsearch_config` row** (`id=1`, `enabled=0`, `model='b'`, `base_url=''`, `api_key_secret_id=NULL`, `index_name='molecule_itsm_v1'`, i.e. disabled by default, API key by secret reference only); **1 `search_elasticsearch_state` row** (`id=1`, state `not-configured`, all probe/error/count fields NULL/0); **1 `search_schema_versions` row** (`elasticsearch`, schema_version 1, tokenizer `standard`, prefix `''`, bm25 weights 10.0/1.0).

---

## Migration v14

> ITSM Step 12: advanced intelligence — intel_comparisons (rules-baseline vs configured providers on held-out data; not-configured providers recorded blocked, never faked), intel_calibrations (temperature-scaling fits on calibration-split data; classification not-applicable, blocked/insufficient-data recorded honestly; fitted values are analysis artifacts, never applied to live decisions), intel_gate_verdicts (S-14 change-risk gate verdicts with per-condition evidence), change.risk gains Step 12 gate defaults (minHistoryPerClass 30, evaluation thresholds, min_data 30).

**Tables created (3):**

### `intel_comparisons` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `comparison_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `dataset_id TEXT NOT NULL`
    - `dataset_version INTEGER NOT NULL`
    - `harness_version TEXT NOT NULL`
    - `thresholds_json TEXT NOT NULL DEFAULT '{}'`
    - `results_json TEXT NOT NULL DEFAULT '{}'`
    - `baseline_provider TEXT NOT NULL DEFAULT 'rules'`
    - `evaluated_by TEXT NOT NULL`
    - `evaluated_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`

### `intel_calibrations` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `calibration_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `provider_id TEXT NOT NULL`
    - `dataset_id TEXT NOT NULL`
    - `dataset_version INTEGER NOT NULL`
    - `method TEXT NOT NULL`
    - `status TEXT NOT NULL`
    - `temperature REAL`
    - `ece_before REAL`
    - `ece_after REAL`
    - `bins_json TEXT`
    - `blocked_reason TEXT`
    - `rows_evaluated INTEGER NOT NULL DEFAULT 0`
    - `rows_skipped INTEGER NOT NULL DEFAULT 0`
    - `fitted_by TEXT NOT NULL`
    - `fitted_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`

### `intel_gate_verdicts` — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `verdict_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `verdict TEXT NOT NULL`
    - `conditions_json TEXT NOT NULL DEFAULT '[]'`
    - `evidence_json TEXT NOT NULL DEFAULT '{}'`
    - `evaluated_by TEXT NOT NULL`
    - `evaluated_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`

**Indexes created (4):** `idx_intel_comparisons_use_case` on `intel_comparisons`(use_case), `idx_intel_comparisons_dataset` on `intel_comparisons`(dataset_id), `idx_intel_calibrations_use_case` on `intel_calibrations`(use_case), `idx_intel_gate_verdicts_use_case` on `intel_gate_verdicts`(use_case)

**Data migrations (`UPDATE`, 1):**

- `UPDATE intel_use_cases SET thresholds_json = '{"minHistoryPerClass":30,"minPrecision":0.70,"minRecall":0.60,"minF1":0.65,"maxFalsePositiveRate":0.25,"maxAbstentionRate":0.50}', min_data = 30, updated_at = '2026-12-01T00:00:00Z' WHERE use_case = 'change.risk';`

No seed rows. Data migration: `UPDATE intel_use_cases SET thresholds_json = '{"minHistoryPerClass":30,"minPrecision":0.70,"minRecall":0.60,"minF1":0.65,"maxFalsePositiveRate":0.25,"maxAbstentionRate":0.50}', min_data = 30, updated_at = '2026-12-01T00:00:00Z' WHERE use_case = 'change.risk'` — gives the Step 12 gate its defaults on the v11-seeded `change.risk` row.

---

## Migration v15

> ITSM Step 13: hardening — users.must_change_password (password-change-required flow), security_events.acknowledged_by/acknowledged_at (security-event acknowledge), event_schemas rows for molecule.security.user_deleted / password_reset / mfa_reset / security_event_acknowledged.

**Columns added (3):**

- `users`: `ADD COLUMN must_change_password INTEGER NOT NULL DEFAULT 0`
- `security_events`: `ADD COLUMN acknowledged_by TEXT`
- `security_events`: `ADD COLUMN acknowledged_at TEXT`

**Seed rows (`INSERT`, statements per table):** `event_schemas` ×4

**4 `event_schemas` rows**: `molecule.security.user_deleted`, `molecule.security.password_reset`, `molecule.security.mfa_reset`, `molecule.security.security_event_acknowledged`. No other seeds.

---

## Migration v16

> ITSM Step 14: workflow foundation — workflow_definitions (versioned) / workflow_instances (idempotent start) / workflow_steps / workflow_timers / workflow_signals, 20 molecule.workflow.* event_schemas rows, workflow:* permission grants, 9 seeded workflow definitions.

**Tables created (5):**

### `workflow_definitions` — Workflow engine (Step 14).

    - `id TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `name TEXT NOT NULL`
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `trigger_json TEXT NOT NULL DEFAULT '{}'`
    - `steps_json TEXT NOT NULL DEFAULT '{"steps":[]}'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `PRIMARY KEY (id, version)`

### `workflow_instances` — Workflow engine (Step 14).

    - `id TEXT PRIMARY KEY`
    - `definition_id TEXT NOT NULL`
    - `definition_version INTEGER NOT NULL`
    - `status TEXT NOT NULL`
    - `trigger_event_id TEXT NOT NULL`
    - `correlation_id TEXT`
    - `aggregate_type TEXT`
    - `aggregate_id TEXT`
    - `state_json TEXT NOT NULL DEFAULT '{}'`
    - `current_step TEXT`
    - `started_by TEXT NOT NULL`
    - `authorized_by TEXT`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `completed_at TEXT`
    - `UNIQUE (definition_id, trigger_event_id)`

### `workflow_steps` — Workflow engine (Step 14).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `step_key TEXT NOT NULL`
    - `status TEXT NOT NULL`
    - `attempt INTEGER NOT NULL DEFAULT 0`
    - `max_attempts INTEGER NOT NULL DEFAULT 3`
    - `next_attempt_at TEXT`
    - `idempotency_key TEXT UNIQUE`
    - `locked_by TEXT`
    - `lease_expires_at TEXT`
    - `input_ref TEXT`
    - `output_ref TEXT`
    - `error_code TEXT`

### `workflow_timers` — Workflow engine (Step 14).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `fire_at TEXT NOT NULL`
    - `purpose TEXT NOT NULL`
    - `fired INTEGER NOT NULL DEFAULT 0`

### `workflow_signals` — Workflow engine (Step 14).

    - `id INTEGER PRIMARY KEY AUTOINCREMENT`
    - `instance_id TEXT NOT NULL`
    - `name TEXT NOT NULL`
    - `payload_json TEXT NOT NULL DEFAULT '{}'`
    - `consumed INTEGER NOT NULL DEFAULT 0`
    - `created_at TEXT NOT NULL`

**Indexes created (4):** `idx_workflow_instances_status` on `workflow_instances`(status, updated_at), `idx_workflow_steps_instance` on `workflow_steps`(instance_id, step_key), `idx_workflow_timers_due` on `workflow_timers`(fired, fire_at), `idx_workflow_signals_instance` on `workflow_signals`(instance_id, consumed)

**Seed rows (`INSERT`, statements per table):** `event_schemas` ×20, `role_permissions` ×6, `workflow_definitions` ×9

**9 seeded workflow definitions** in `workflow_definitions` (all version 1, `enabled=1`, `created_by='migration-v16'`, `created_at='2026-12-02T00:00:00Z'`):

  | id | name | trigger event | steps (key: type) |
  |---|---|---|---|
  | `wf-standard-change-execution` | Standard change execution | `itsm.change.approved` | check-conflicts: `itsm.change.checkConflicts`, start-precheck: `itsm.change.startPrecheck`, complete-precheck: `itsm.change.completePrecheck`, submit-relay-job: `relay.job.submit` |
  | `wf-emergency-change` | Emergency change | `itsm.change.created` (condition: `payload.changeType == "emergency"`) | notify-requester: `notification.send`, request-approval: `itsm.change.requestApproval`, wait-ecab: `wait.signal`, submit-relay-job: `relay.job.submit` |
  | `wf-approval-escalation` | Approval escalation | `itsm.change.approval_requested` | wait-one-hour: `wait.timer` (3600 s), notify-approvers: `notification.send` |
  | `wf-scheduled-config-backup` | Scheduled config backup | `itsm.change.scheduled` | notify-owner: `notification.send` |
  | `wf-discovery-run-per-relay-group` | Discovery run per Relay Group | `itsm.cmdb.reconciliation_completed` | render-scan: `automation.render`, notify-complete: `notification.send` |
  | `wf-relay-enrollment-approval` | Relay enrollment approval | `molecule.network.server_group_changed` | notify-members: `notification.send`, wait-enrollment-decision: `wait.signal` |
  | `wf-failed-verification-recovery` | Failed-verification recovery | `itsm.change.verification_failed` | notify-executor: `notification.send`, notify-oncall: `notification.send`, human-decision: `human.task` — compensation: notify-oncall: `notification.send` (the only seed with a non-empty `compensation` array) |
  | `wf-sla-breach-followup` | SLA breach follow-up | `itsm.sla.breached` | evaluate-sla: `sla.evaluate`, notify-group: `notification.send` |
  | `wf-drift-remediation-proposal` | Drift remediation proposal | `itsm.cmdb.ci_conflict_detected` | notify-owner: `notification.send` |

  (Step keys/types above were extracted per `INSERT` statement; `wf-approval-escalation`'s wait step is `wait.timer` with `durationSeconds: 3600`. Full `trigger_json`/`steps_json`/`compensation` JSON is in `MIGRATION_V16_SQL` and is not reproduced here.) **20 `event_schemas` rows**, all `molecule.workflow.*`: `definition_created`, `definition_updated`, `enabled`, `disabled`, `trigger_matched`, `trigger_skipped_duplicate`, `started`, `step_started`, `step_completed`, `step_failed`, `step_retried`, `waiting`, `signal_received`, `timer_fired`, `compensation_started`, `compensation_completed`, `completed`, `failed`, `cancelled`, `resumed_after_restart`. **6 `role_permissions` grants** (workflow grants): Admin ← `workflow:read`, `workflow:manage`, `workflow:signal`; Network Engineer-Operator ← `workflow:read`, `workflow:signal`; Read-Only ← `workflow:read`; Approver ← none.

---

## Migration v17

> Kafka event catalogue expansion (proposal §4): 181 new event_schemas rows (185 proposed minus 4 audit drops — ci.discovered, ci.reconciliation_conflict, record_quarantined, definition_deprecated), 3 nullable outbox envelope columns (trace_id, idempotency_key, data_classification); Relay Step 16's migration becomes v18

**Columns added (3):**

- `itsm_outbox`: `ADD COLUMN trace_id TEXT`
- `itsm_outbox`: `ADD COLUMN idempotency_key TEXT`
- `itsm_outbox`: `ADD COLUMN data_classification TEXT`

**Seed rows (`INSERT`, statements per table):** `event_schemas` ×181

**181 `event_schemas` rows** (count verified by counting `INSERT INTO event_schemas` statements in `MIGRATION_V17_SQL`; all 181 event types distinct). Grouped by prefix: `itsm.change` 23, `molecule.security` 17, `itsm.incident` 16, `molecule.workflow` 14, `itsm.cmdb` 13, `itsm.integration` 11, `molecule.network` 10, `itsm.approval` 10, `itsm.sync` 10, `itsm.problem` 9, `itsm.request` 8, `itsm.sla` 8, `itsm.webhook` 8, `itsm.task` 7, `itsm.knowledge` 6, `itsm.notification` 6, `itsm.catalog` 3, `itsm.customfield` 2. The description's arithmetic is consistent with the catalogue doc: 185 proposed minus 4 audit drops (`itsm.cmdb.ci.discovered`, `itsm.cmdb.ci.reconciliation_conflict`, `itsm.sync.record_quarantined`, `itsm.customfield.definition_deprecated` — the dropped names are listed in `docs/itsm/MOLECULE_ITSM_EVENT_CATALOGUE.md` §'4 drops' and in the migration test at migrations.rs:3590-3593; the kept equivalents are `itsm.cmdb.ci_discovered`, `itsm.cmdb.ci_conflict_detected`, `itsm.sync.quarantined`, and the still-current custom-field definition events). The 181 individual event types are *not* listed here — they are in `MIGRATION_V17_SQL` (migrations.rs:2291-2513). No new tables; only the 3 nullable `itsm_outbox` envelope columns (see Alters).

---

## Migration v18

> ITSM Step 16: Local Relay (lab-only) — device_endpoints / device_platform_facts / device_credentials / device_platform_capabilities (IOS-XE seed only, verified_at NULL) / relay_groups (+ rollout_stage, lab_only) / relay_group_members / relays / relay_jobs / relay_host_keys / device_evidence, 58 molecule.relay.* + itsm.cmdb.* event_schemas rows, relay:* permission grants.

**Tables created (10):**

### `device_endpoints` — Relay device endpoints, platform facts, credentials, capabilities (Step 16; credential rotation v20).

    - `id TEXT PRIMARY KEY`
    - `ci_id TEXT NOT NULL`
    - `kind TEXT NOT NULL`
    - `address TEXT NOT NULL`
    - `port INTEGER NOT NULL`
    - `transport TEXT NOT NULL`
    - `is_primary INTEGER NOT NULL DEFAULT 0`
    - `state TEXT NOT NULL DEFAULT 'active'`
    - `last_reachable_at TEXT`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `device_platform_facts` — Relay device endpoints, platform facts, credentials, capabilities (Step 16; credential rotation v20).

    - `ci_id TEXT PRIMARY KEY`
    - `platform TEXT NOT NULL DEFAULT 'unknown'`
    - `platform_version TEXT`
    - `model TEXT`
    - `serial_from_device TEXT`
    - `source TEXT NOT NULL DEFAULT 'manual'`
    - `collected_at TEXT`
    - `confidence TEXT NOT NULL DEFAULT 'unverified'`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `device_credentials` — Relay device endpoints, platform facts, credentials, capabilities (Step 16; credential rotation v20).

    - `id TEXT PRIMARY KEY`
    - `ci_id TEXT NOT NULL`
    - `endpoint_id TEXT`
    - `secret_ref TEXT NOT NULL`
    - `kind TEXT NOT NULL DEFAULT 'password'`
    - `privilege TEXT NOT NULL DEFAULT 'read-only'`
    - `username TEXT NOT NULL DEFAULT ''`
    - `state TEXT NOT NULL DEFAULT 'active'`
    - `expires_at TEXT`
    - `last_used_at TEXT`
    - `auth_failures INTEGER NOT NULL DEFAULT 0`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `device_platform_capabilities` — Relay device endpoints, platform facts, credentials, capabilities (Step 16; credential rotation v20).

    - `platform TEXT PRIMARY KEY`
    - `dry_run TEXT NOT NULL DEFAULT 'not-supported'`
    - `commit_confirm TEXT NOT NULL DEFAULT 'not-supported'`
    - `config_replace TEXT NOT NULL DEFAULT 'not-supported'`
    - `rollback TEXT NOT NULL DEFAULT 'via-backup-only'`
    - `candidate_config TEXT NOT NULL DEFAULT 'not-supported'`
    - `netconf TEXT NOT NULL DEFAULT 'not-supported'`
    - `notes TEXT NOT NULL DEFAULT ''`
    - `source TEXT NOT NULL DEFAULT ''`
    - `verified_at TEXT`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `relay_groups` — Local Relay: groups, members, relays, jobs, host keys (Step 16).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `site TEXT`
    - `description TEXT NOT NULL DEFAULT ''`
    - `rollout_stage TEXT NOT NULL DEFAULT 'canary'`
    - `lab_only INTEGER NOT NULL DEFAULT 0`
    - `state TEXT NOT NULL DEFAULT 'active'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `relay_group_members` — Local Relay: groups, members, relays, jobs, host keys (Step 16).

    - `group_id TEXT NOT NULL`
    - `ci_id TEXT NOT NULL`
    - `assigned_by TEXT NOT NULL`
    - `assigned_at TEXT NOT NULL`
    - `PRIMARY KEY (group_id, ci_id)`
    - `UNIQUE (ci_id)`

### `relays` — See migration description.

    - `id TEXT PRIMARY KEY`
    - `group_id TEXT NOT NULL`
    - `display_name TEXT NOT NULL`
    - `identity_ref TEXT NOT NULL DEFAULT ''`
    - `state TEXT NOT NULL DEFAULT 'enrolled'`
    - `last_heartbeat_at TEXT`
    - `version TEXT NOT NULL DEFAULT ''`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### `relay_jobs` — Local Relay: groups, members, relays, jobs, host keys (Step 16).

    - `id TEXT PRIMARY KEY`
    - `idempotency_key TEXT NOT NULL UNIQUE`
    - `capability TEXT NOT NULL`
    - `ci_id TEXT NOT NULL`
    - `target_ci_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `group_id TEXT NOT NULL`
    - `relay_id TEXT`
    - `change_id TEXT`
    - `workflow_instance_id TEXT`
    - `step_ref TEXT`
    - `status TEXT NOT NULL DEFAULT 'created'`
    - `phase TEXT`
    - `nonce TEXT NOT NULL`
    - `expires_at TEXT NOT NULL`
    - `failure_kind TEXT`
    - `failure_code TEXT`
    - `result_json TEXT NOT NULL DEFAULT '{}'`
    - `evidence_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `authorized_by TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `started_at TEXT`
    - `finished_at TEXT`

### `relay_host_keys` — Local Relay: groups, members, relays, jobs, host keys (Step 16).

    - `id TEXT PRIMARY KEY`
    - `endpoint_id TEXT NOT NULL`
    - `fingerprint TEXT NOT NULL`
    - `algorithm TEXT NOT NULL DEFAULT 'ssh-ed25519'`
    - `state TEXT NOT NULL DEFAULT 'trusted'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `revoked_at TEXT`
    - `revoked_by TEXT`

### `device_evidence` — Relay device endpoints, platform facts, credentials, capabilities (Step 16; credential rotation v20).

    - `id TEXT PRIMARY KEY`
    - `sha256 TEXT NOT NULL`
    - `kind TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `record_id TEXT NOT NULL`
    - `job_id TEXT`
    - `storage_ref TEXT NOT NULL`
    - `size_bytes INTEGER NOT NULL`
    - `retention_class TEXT NOT NULL DEFAULT 'standard'`
    - `sensitivity TEXT NOT NULL DEFAULT 'internal'`
    - `redacted INTEGER NOT NULL DEFAULT 0`
    - `redaction_log TEXT NOT NULL DEFAULT '[]'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`
    - `UNIQUE (sha256, kind, record_id)`

**Indexes created (10):** `idx_device_endpoints_ci` on `device_endpoints`(ci_id, kind), `idx_device_credentials_ci` on `device_credentials`(ci_id, state), `idx_relay_group_members_ci` on `relay_group_members`(ci_id), `idx_relays_group` on `relays`(group_id, state), `idx_relay_jobs_group_status` on `relay_jobs`(group_id, status), `idx_relay_jobs_ci` on `relay_jobs`(ci_id, created_at), `idx_relay_host_keys_endpoint` on `relay_host_keys`(endpoint_id, state), `idx_device_evidence_record` on `device_evidence`(record_type, record_id), `idx_device_evidence_hash` on `device_evidence`(sha256), `idx_device_evidence_job` on `device_evidence`(job_id)

**Seed rows (`INSERT`, statements per table):** `device_platform_capabilities` ×1, `event_schemas` ×58, `role_permissions` ×7

**58 `event_schemas` rows** (count verified): 51 `molecule.relay.*` (`job.created`, `job.validated`, `job.dispatched`, `job.acknowledged`, `job.rejected`, `job.started`, `job.completed`, `job.failed`, `job.expired`, `job.timed_out`, `job.cancelled`, `job.cancel_requested`, `job.approved`, `job.evaluated`, `job.closed`, `job.offline_buffered`, `job.reconciled`, `job.credential_lease_issued`, `job.credential_lease_revoked`, `evidence_stored`, `node.enrollment_requested`, `node.enrolled`, `node.enrollment_rejected`, `node.identity_rotated`, `node.revoked`, `node.connected`, `node.disconnected`, `node.heartbeat_missed`, `node.health_changed`, `node.version_changed`, `node.capabilities_reported`, `node.capability_changed`, `group_created`, `group_updated`, `group_member_added`, `group_member_removed`, `worker_started`, `worker_stopped`, `worker_crashed`, `worker_restarted`, `worker_unresponsive`, `runtime_unavailable`, `runtime_recovered`, `capability_changed`, `suspended`, `resumed`, `endpoint_changed`, `credential_ref_changed`, `host_key_trusted`, `host_key_rotated`, `host_key_mismatch`) and 7 `itsm.cmdb.*` (`endpoint_created`, `endpoint_updated`, `endpoint_retired`, `device_platform_facts_updated`, `device_credential_created`, `device_credential_revoked`, `device_credential_suspended`). **1 `device_platform_capabilities` row** (`ios-xe`: `dry_run='not-supported'`, `commit_confirm='supported'`, `config_replace='supported'`, `rollback='via-backup-only'`, `candidate_config='not-supported'`, `netconf='supported'`, `verified_at=NULL`, notes record the per-capability rationale). **7 `role_permissions` grants** (relay grants): Admin ← `relay:read`, `relay:manage`, `relay:submit`, `relay:hostkey_trust`, `relay:evidence_read`; Network Engineer-Operator ← `relay:read`; Read-Only ← `relay:read`; Approver ← none.

---

## Migration v19

> ITSM Step 17: pre/post checks + TextFSM templates — check_packs / check_pack_versions / check_runs / check_results / check_snapshots / textfsm_templates / textfsm_template_versions / check_command_allowlist, 16 molecule.checks.* + molecule.textfsm.* event_schemas rows, checks:* permission grants, EOS capability row (verified_at NULL), built-in template seeds (ntc-templates 9.4.1 subset + Molecule passwords template) + Appendix A password-encryption pack v1, itsm_changes check-gate columns, search mappings for check_pack/check_run/textfsm_template.

**Tables created (8):**

### `check_packs` — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `change_type TEXT NOT NULL`
    - `platform TEXT NOT NULL`
    - `current_version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (name, platform)`

### `check_pack_versions` — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `id TEXT PRIMARY KEY`
    - `pack_id TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `parameters_json TEXT NOT NULL DEFAULT '[]'`
    - `pre_json TEXT NOT NULL DEFAULT '[]'`
    - `post_json TEXT NOT NULL DEFAULT '[]'`
    - `source_yaml TEXT NOT NULL DEFAULT ''`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'draft'`
    - `UNIQUE (pack_id, version)`

### `check_runs` — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT`
    - `pack_id TEXT NOT NULL`
    - `pack_version INTEGER NOT NULL`
    - `phase TEXT NOT NULL`
    - `state TEXT NOT NULL DEFAULT 'running'`
    - `verdict TEXT`
    - `started_at TEXT NOT NULL`
    - `finished_at TEXT`

### `check_results` — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `id TEXT PRIMARY KEY`
    - `run_id TEXT NOT NULL`
    - `check_name TEXT NOT NULL`
    - `status TEXT NOT NULL CHECK (status IN ('pass', 'fail', 'skip', 'unevaluated'))`
    - `reason TEXT`
    - `expected_json TEXT NOT NULL DEFAULT 'null'`
    - `observed_json TEXT NOT NULL DEFAULT 'null'`
    - `evidence_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `duration_ms INTEGER NOT NULL DEFAULT 0`

### `check_snapshots` — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `id TEXT PRIMARY KEY`
    - `run_id TEXT NOT NULL`
    - `device TEXT NOT NULL`
    - `command TEXT NOT NULL`
    - `template_id TEXT`
    - `template_version INTEGER`
    - `template_sha256 TEXT`
    - `raw_sha256 TEXT NOT NULL`
    - `raw_text TEXT`
    - `rows_json TEXT NOT NULL DEFAULT '[]'`
    - `captured_at TEXT NOT NULL`

### `textfsm_templates` — TextFSM templates and versions (Step 17).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `platform TEXT NOT NULL`
    - `command TEXT NOT NULL`
    - `scope TEXT NOT NULL`
    - `scope_id TEXT NOT NULL`
    - `current_version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (platform, name, scope, scope_id)`

### `textfsm_template_versions` — TextFSM templates and versions (Step 17).

    - `id TEXT PRIMARY KEY`
    - `template_id TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `platform TEXT NOT NULL`
    - `command TEXT NOT NULL`
    - `scope TEXT NOT NULL`
    - `scope_id TEXT NOT NULL`
    - `body TEXT NOT NULL`
    - `body_sha256 TEXT NOT NULL`
    - `source TEXT NOT NULL DEFAULT ''`
    - `base_builtin_version INTEGER`
    - `stale_flag INTEGER NOT NULL DEFAULT 0`
    - `status TEXT NOT NULL DEFAULT 'draft'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (template_id, version)`

### `check_command_allowlist` — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `platform TEXT NOT NULL`
    - `command TEXT NOT NULL`
    - `PRIMARY KEY (platform, command)`

**Columns added (6):**

- `itsm_changes`: `ADD COLUMN check_pack_id TEXT`
- `itsm_changes`: `ADD COLUMN check_pack_version INTEGER`
- `itsm_changes`: `ADD COLUMN check_parameters_json TEXT NOT NULL DEFAULT '{}'`
- `itsm_changes`: `ADD COLUMN check_baseline_snapshot_id TEXT`
- `itsm_changes`: `ADD COLUMN check_pre_verdict TEXT`
- `itsm_changes`: `ADD COLUMN check_pre_run_id TEXT`

**Indexes created (6):** `idx_check_runs_change` on `check_runs`(change_id, started_at), `idx_check_runs_pack` on `check_runs`(pack_id, pack_version, started_at), `idx_check_results_run` on `check_results`(run_id, check_name), `idx_check_snapshots_run` on `check_snapshots`(run_id, command), `idx_textfsm_one_published_winner` on `textfsm_template_versions`(platform, command, scope, scope_id), `idx_textfsm_templates_platform_command` on `textfsm_templates`(platform, command, scope)

**Seed rows (`INSERT`, statements per table):** `check_command_allowlist` ×10, `check_pack_versions` ×1, `check_packs` ×1, `device_platform_capabilities` ×1, `event_schemas` ×16, `role_permissions` ×6, `search_mappings` ×3, `textfsm_template_versions` ×7, `textfsm_templates` ×7

**8 tables, 7 + 7 template rows, 1 pack, 10 allowlist rows, 1 capability row, 3 search mappings, 16 events, 6 grants** (all `INSERT OR IGNORE`): **7 `textfsm_templates` rows** — `tmpl_builtin_ios-xe_show_version` (`show_version`, ios-xe), `tmpl_builtin_ios-xe_show_inventory` (`show_inventory`, ios-xe), `tmpl_builtin_ios-xe_show_ip_interface_brief` (`show_ip_interface_brief`, ios-xe), `tmpl_builtin_eos_show_version` (`show_version`, eos), `tmpl_builtin_eos_show_inventory` (`show_inventory`, eos), `tmpl_builtin_eos_show_ip_interface_brief` (`show_ip_interface_brief`, eos), `tmpl_builtin_ios-xe_passwords` (`passwords`, ios-xe, the 'Molecule passwords template'); **7 matching `textfsm_template_versions` rows** (`<template_id>_v1`, version 1, status published — the ntc-templates 9.4.1 subset); **1 `check_packs` row** (`pack_password-encryption`, 'password-encryption', change_type `password-change`, platform `ios-xe`, current_version 1 — the Appendix A password-encryption pack v1) with **1 `check_pack_versions` row** (`packver_password-encryption_v1`, version 1, parameters `[{username, string, optional}]`, pre-check `no-plaintext-passwords` collecting `config.running` parsed as `passwords`); **10 `check_command_allowlist` rows** — ios-xe and eos × `show version`, `show inventory`, `show ip interface brief`, `show running-config`, `show startup-config`; **1 `device_platform_capabilities` row** (`eos`: `dry_run='not-supported'`, `commit_confirm`/`config_replace`/`rollback`/`candidate_config`/`netconf` all `'supported'`, `verified_at=NULL`, notes record the EOS rationale incl. configure-session commit timer and native checkpoints); **3 `search_mappings` rows** (`check_pack`, `check_run`, `textfsm_template`); **16 `event_schemas` rows** — `molecule.checks.*` (10): `pack_created`, `pack_published`, `pack_retired`, `run_started`, `run_completed`, `run_blocked`, `verification_failed`, `check_unevaluated`, `rollback_offered`, `rollback_executed`; `molecule.textfsm.*` (6): `template_created`, `template_published`, `template_overridden`, `template_stale_flagged`, `parse_failed`, `hash_mismatch`; **6 `role_permissions` grants** (checks grants): Admin ← `checks:read`, `checks:manage`, `checks:publish`; Network Engineer-Operator ← `checks:read`, `checks:manage`; Read-Only ← `checks:read`; Approver ← none.

---

## Migration v20

> Step 17 release: explicit credential rotation — device_credentials gains superseded_by / revoked_at / superseded_at, relay_jobs gains credential_id (nullable, no backfill), molecule.relay.credential_rotated v1 registered. No new permission (relay:manage covers relay.device.rotateCredential).

**Columns added (4):**

- `device_credentials`: `ADD COLUMN superseded_by TEXT`
- `device_credentials`: `ADD COLUMN revoked_at TEXT`
- `device_credentials`: `ADD COLUMN superseded_at TEXT`
- `relay_jobs`: `ADD COLUMN credential_id TEXT`

**Seed rows (`INSERT`, statements per table):** `event_schemas` ×1

**1 `event_schemas` row**: `molecule.relay.credential_rotated` (v1, schema_id `molecule.relay.credential_rotated/v1`). No new permission — the description states `relay:manage` covers `relay.device.rotateCredential`. No backfill: the new `relay_jobs.credential_id` column is nullable and existing rows keep NULL.

---

## Migration v21

> Issue #17: FortiOS as a Relay platform (v0, EXPERIMENTAL — Drones emulator only) — 2 builtin FortiOS TextFSM templates + versions (7.4.x, Drones DRN-FGT), fortios-device-health pack v1 (published), 3 allowlist rows, fortios device_platform_capabilities row (verified_at NULL), relays.capabilities_json TEXT (nullable) for worker capability advertisement. No new event types.

**Columns added (1):**

- `relays`: `ADD COLUMN capabilities_json TEXT`

**Seed rows (`INSERT`, statements per table):** `device_platform_capabilities` ×1, `textfsm_templates` ×2, `textfsm_template_versions` ×2, `check_packs` ×1, `check_pack_versions` ×1, `check_command_allowlist` ×3

**1 `device_platform_capabilities` row**: `fortios` — `dry_run: not-supported, commit_confirm: not-supported, config_replace: not-supported, rollback: not-supported, candidate_config: not-supported, netconf: supported` (netconf records **device** capability only — FortiOS 6.2+ exposes a NETCONF server; Relay v0 has no NETCONF client), `verified_at` NULL, notes carry the EXPERIMENTAL marking ("Drones emulator only (DRN-FGT v7.4.1,build2463); NOT verified against a physical FortiGate; production support requires real-device verification").

**2 `textfsm_templates` rows + 2 `textfsm_template_versions` rows**: `tmpl_builtin_fortios_get_system_status` (`get system status`, values `MODEL, VERSION, SERIAL, HOSTNAME, OPERATION_MODE, VIRTUAL_DOMAIN, HA_MODE, HA_ROLE, RELEASE_VERSION, BIOS_VERSION, FIPS_CC_MODE`, sha `7f95f2fe1720…`) and `tmpl_builtin_fortios_get_system_interface` (`get system interface`, values `NAME, MODE, IP_ADDRESS, NETMASK, STATUS, TYPE, MTU, SPEED, ALLOWACCESS, ROLE`, sha `c653a6f13144…`). Both are Molecule-written for FortiOS 7.4 output, verified against Drones DRN-FGT v7.4.1,build2463 (emulator only); **not** ntc-templates. The template bodies are byte-identical to the worker constants in `relay/molecule_relay/textfsm_parse.py` (no automated cross-check exists — see issue #17 finding (i)).

**1 `check_packs` row + 1 `check_pack_versions` row**: `pack_fortios-device-health` v1, `published`, `change_type: "device-health"`, platform `fortios`, no parameters. Pre checks (5): `login-works`, `identity-present`, `operation-mode-known`, `ha-mode-known`, `interfaces-up` (all `on_fail: block`); post checks (2): `login-still-works`, `identity-still-present` (both `on_fail: halt`). See 03 §C.5 for the full check definitions.

**3 `check_command_allowlist` rows**: `fortios` — `get system status`, `get system interface`, `show full-configuration`.

**0 new tables. 0 new event types.** No new permission. No stored-facts migration (the #13 three-layer contract needed no schema change — facts are JSON in the stored outcome). Note: the v21 SQL header comment says "the local worker's advertisement is surfaced via relay.health — it has no relays row, so nothing writes this column" — that was written before issue #21; at this HEAD the local worker **does** have a `relays` row (`id: "local"`) and the column **is** written from the current launch's validated advertisement (see 03 §A.14). The header comment is stale on that point; the migration SQL itself is unaffected.

---

## Migration v22

> Issue #15: seeded relay steps missing capability — workflow_definitions gains version-2 rows for wf-standard-change-execution and wf-emergency-change (their relay.job.submit step now carries capability config.backup); v1 rows are kept (definitions are append-only). No new tables, no new event types, no new permission. (Issue #9 was slated to take v22; it moves to v23.)

**Columns added (0).**

**Seed rows (`INSERT OR IGNORE ... SELECT`, statements per table):** `workflow_definitions` ×2 (version-2 rows, minted only where the v1 row still exists; a user-minted v2 is left untouched)

**2 `workflow_definitions` rows**: `wf-standard-change-execution` v2 and `wf-emergency-change` v2. Each is byte-identical to its v1 row (same name, trigger, enabled) except the `submit-relay-job` step's params, which gain `"capability": "config.backup"`. The capability fits change execution (backup-before-apply: the workflow's own precheck demands a backup be present, and the execution step records a fresh backup of the affected device config). Targets still come from the change's steps at dispatch, so the seeds name no `ciId`/`targetCiIds`. `validate_step` now also refuses a `relay.job.submit` step without a supported capability at authoring time (workflow.rs), and the dispatch error message in `submit_for_workflow` (relay.rs) now lists all four read-only capabilities (it omitted `precheck.run`).

**0 new tables. 0 new event types.** No new permission. No stored-facts migration (the v1 rows are kept as history; instances pin the version they started with).

---

## Migration v24

> Automation Studio Phase 1 (issue #26): Rust-owned workflow catalogue + definition schema version. `workflow_definitions` gains `schema_version INTEGER NOT NULL DEFAULT 0` (0 = legacy, 1 = canonical `molecule-flow/1`); new `workflow_catalogue` table seeded deterministically with catalogue v1 (13 actions, 13 NEVER entries, control steps, trigger types, 9 expression operators, 4 Relay capabilities). v23 stays reserved for issue #9. No new event types, no new permissions.

**Columns added (1).** `workflow_definitions.schema_version INTEGER NOT NULL DEFAULT 0` — every historical row keeps `0` (legacy); nothing is rewritten, no backfill.

**New table (1).** `workflow_catalogue`:

- `version INTEGER PRIMARY KEY` — catalogue version (v1 seeded by this migration).
- `catalogue_json TEXT NOT NULL` — the versioned catalogue (`format: "molecule-catalogue/1"`).
- `created_at TEXT NOT NULL` — fixed seed timestamp `2026-12-04T00:00:00Z` (deterministic; no clock reads).

**Seed rows:** `workflow_catalogue` ×1 (version 1). The catalogue JSON is the single source of truth for the renderer: `workflow.catalog.get` returns it verbatim, and the renderer must consume it rather than duplicate the lists (the Step 14 copies in `src/renderer/lib/step14.ts` were removed in Phase 1 after the catalogue fetch was verified). Catalogue v1 contents: 13 actions (the engine's `SUPPORTED_ACTION_TYPES`, each with `version`/`versions` `["1.0.0"]`, display name, category, description, input/output schemas, required permissions, `requiresDelegation`, `supported`, `supportNote`, `simulation` — `automation.render` and `human.task` are `supported: false` with honest notes, `relay.job.submit` runs for real), 13 NEVER entries (the engine's `NEVER_ACTION_TYPES` with reasons), 3 control steps (`wait.signal`, `wait.timer`, `wait.window`), 4 trigger types (`event`/`manual` supported; `schedule` Phase 6; `webhook` deferred from v1), 9 expression operators (the 9 `eval_condition` actually supports: `==`, `!=`, `contains`, `in`, `exists`, `>`, `>=`, `<`, `<=`), 4 Relay capabilities.

**1 new table. 0 new event types.** No new permission. The migration is forward-only and transactional (one `ALTER TABLE`, one `CREATE TABLE`, one `INSERT`); a carried-over v22 database upgrades to v24 with all 11 historical definition rows intact (tested by `v22_db_upgrades_to_v24_preserving_definitions`).

---


## Migration v25

> Automation Studio Phase 2 W1 (issue #26, D-1–D-15 agreed, D-14 amended
> nullable): 7 new tables, `relay_jobs` reconciliation columns, 11
> `workflow_instances` additions, catalogue v2 seed, `workflow:recover`
> Admin-only grant, 5 new event types (registry 424 → 429).
> `workflow_steps` untouched; no backfill; new tables start empty.

**New tables (7):** `workflow_exec_nodes` (interpreter node rows, OD-4),
`workflow_branch_decisions`, `workflow_loop_items`,
`workflow_instance_inputs` (immutable instance inputs, OD-13; D-14:
`trigger_event_id` TEXT NULL for manual starts),
`workflow_trigger_archive` (content-addressed trigger-envelope overflow,
used by the W10 64 KiB inline cap), `workflow_variables`
(immutable-per-write variable history), `workflow_reconciliation_verdicts`
(incl. `source` and `evidence_source`, NB-2/D-6 — two distinct fields).

**Columns added:** `relay_jobs.logical_operation_id` +
`reconciliation_status`; 11 `workflow_instances` additions (incl.
`compensation_phase`, `interpreter_version` OD-15, `snapshot_hash`
OD-13, `executed_steps` — the column the W10 5,000-step cap counts in).

**Seed:** catalogue v2 (`relay.job.submit`
`idempotencySupport`/`reconciliationSupport` = `none`/`none`, NB-1
Option B; `matches`/`changed` operators `supported:false`); 5 event types
(`molecule.workflow.node.uncertain`, `.node.reconciled`,
`.compensation.started`, `.compensation.completed`, `.recovered`).

## Migration v26

> Automation Studio Phase 2 W8 (issue #26): one event registration only —
> `molecule.workflow.compensation.unblocked` v1 (B5 contract matrix §6;
> emission wired in W8). No table, column, permission, or seed change.
> Event registry 429 → 430. v23 stays reserved for issue #9.

## Migration v27

> Self-update (issue #35): one new table, `update_operations` (durable
> staged-update operation record: state, per-stage result JSON, release
> manifest, failure reason); `update:admin` Admin-only grant. No
> event-type registration, no seed change. v23 stays reserved for #9.

## Migration v28

> Automation Studio Phase 2 W9 (issue #26, Gate 4): catalogue v3 seed —
> 7 new v1 expression operators (`not_in`, `missing`, `is_empty`,
> `is_true`, `is_false`, `starts_with`, `ends_with`; 18 operators total);
> `matches`/`changed` stay `supported:false`, deferred to v1.1
> (G4-OD-1/G4-OD-3). Catalogue v2 rows kept (append-only by version).
> No table, column, event type, or permission. v23 stays reserved for #9.

---

## Final schema inventory at v28

Every table in a v28 database: **129 tables created by migrations v1–v22 and v24–v28** (per-version counts in the verification note above; the v25/v27 additions are listed in their sections above and are not repeated column-by-column in this inventory) **+ `schema_migrations`** (runner-owned, §'The migration runner') **= 130 tables**, plus the FTS5 virtual table `search_documents_fts` (v8; SQLite-managed shadow tables `search_documents_fts_data/_idx/_content/_docsize/_config` are not listed as separate tables). Full column lists for v1–v24 are given in the per-version sections above; this inventory repeats them so the schema can be read in one place. Column types are SQLite types as written in the DDL (`TEXT`, `INTEGER`, `REAL`); Molecule stores JSON in `TEXT` (`*_json` columns), booleans as `INTEGER 0/1`, and timestamps as RFC 3339 `TEXT`. No `FOREIGN KEY` clauses appear in any migration DDL — relationships are by convention (id strings) and enforced in code, not by SQLite (although `Engine::open` enables `PRAGMA foreign_keys=ON`, there are no declared foreign keys for it to enforce).

### Since v1 — Phase C AAA schema (users, roles, sessions, audit, secrets, 

#### `users` (v1) — User accounts: credentials, MFA, recovery codes, status, roles, lockout.

    - `username TEXT PRIMARY KEY`
    - `display_name TEXT NOT NULL`
    - `password_hash TEXT NOT NULL`
    - `mfa_secret_enc TEXT`
    - `mfa_enabled INTEGER NOT NULL DEFAULT 0`
    - `recovery_codes_json TEXT NOT NULL DEFAULT '[]'`
    - `status TEXT NOT NULL DEFAULT 'active'`
    - `roles_json TEXT NOT NULL DEFAULT '[]'`
    - `created_at TEXT NOT NULL`
    - `last_login_at TEXT`
    - `failed_attempts INTEGER NOT NULL DEFAULT 0`
    - `locked_until TEXT`

#### `roles` (v1) — Role definitions (built-in vs custom).

    - `name TEXT PRIMARY KEY`
    - `display_name TEXT NOT NULL`
    - `builtin INTEGER NOT NULL DEFAULT 0`
    - `description TEXT NOT NULL DEFAULT ''`

#### `role_permissions` (v1) — Role → permission grants (the stored RBAC matrix).

    - `role TEXT NOT NULL`
    - `permission TEXT NOT NULL`
    - `PRIMARY KEY (role, permission)`

#### `sessions` (v1) — Login sessions (token hash, expiry, MFA state, pending flag).

    - `id TEXT PRIMARY KEY`
    - `token_hash TEXT NOT NULL`
    - `username TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `last_activity_at TEXT NOT NULL`
    - `expires_at TEXT NOT NULL`
    - `auth_method TEXT NOT NULL DEFAULT 'password'`
    - `mfa_verified INTEGER NOT NULL DEFAULT 0`
    - `state TEXT NOT NULL DEFAULT 'active'`
    - `pending INTEGER NOT NULL DEFAULT 0`

#### `settings` (v1) — Engine key/value settings (incl. persisted `instance_id`).

    - `key TEXT PRIMARY KEY`
    - `value TEXT NOT NULL`

#### `audit` (v1) — Append-only audit trail with hash chain (`prev_hash`/`hash`).

    - `id TEXT PRIMARY KEY`
    - `actor TEXT NOT NULL`
    - `action TEXT NOT NULL`
    - `resource TEXT NOT NULL DEFAULT ''`
    - `timestamp TEXT NOT NULL`
    - `result TEXT NOT NULL`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `prev_hash TEXT NOT NULL`
    - `hash TEXT NOT NULL`

#### `secrets` (v1) — Secret references: encrypted values by reference.

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL UNIQUE`
    - `kind TEXT NOT NULL DEFAULT 'generic'`
    - `reference TEXT NOT NULL DEFAULT ''`
    - `value_enc TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `approvals` (v1) — Phase C AAA approval requests and decisions.

    - `id TEXT PRIMARY KEY`
    - `title TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `requested_by TEXT NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'pending'`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `decided_by TEXT`
    - `created_at TEXT NOT NULL`
    - `decided_at TEXT`

#### `aaa_policies` (v1) — AAA policies (`rules_json`).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL UNIQUE`
    - `description TEXT NOT NULL DEFAULT ''`
    - `rules_json TEXT NOT NULL DEFAULT '{}'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `service_config` (v1) — Per-service configuration JSON.

    - `service TEXT PRIMARY KEY`
    - `config_json TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `clients` (v1) — AAA clients (RADIUS/AAA endpoints, encrypted secrets).

    - `id TEXT PRIMARY KEY`
    - `service TEXT NOT NULL`
    - `name TEXT NOT NULL`
    - `address TEXT NOT NULL`
    - `secret_enc TEXT NOT NULL`
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `server_groups` (v1) — AAA server groups and members.

    - `id TEXT PRIMARY KEY`
    - `service TEXT NOT NULL`
    - `name TEXT NOT NULL`
    - `members_json TEXT NOT NULL DEFAULT '[]'`
    - `description TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`

#### `accounting` (v1) — AAA accounting records.

    - `id TEXT PRIMARY KEY`
    - `service TEXT NOT NULL`
    - `username TEXT NOT NULL DEFAULT ''`
    - `client TEXT NOT NULL DEFAULT ''`
    - `action TEXT NOT NULL`
    - `started_at TEXT NOT NULL`
    - `stopped_at TEXT`
    - `result TEXT NOT NULL DEFAULT ''`
    - `details_json TEXT NOT NULL DEFAULT '{}'`

#### `security_events` (v1) — Security events (login failures, lockouts, etc.).

    - `id TEXT PRIMARY KEY`
    - `event_type TEXT NOT NULL`
    - `severity TEXT NOT NULL DEFAULT 'info'`
    - `actor TEXT NOT NULL DEFAULT ''`
    - `detail TEXT NOT NULL DEFAULT ''`
    - `timestamp TEXT NOT NULL`

#### `access_decisions` (v1) — Allow/deny decisions, incl. recorded permission denials.

    - `id TEXT PRIMARY KEY`
    - `actor TEXT NOT NULL`
    - `resource TEXT NOT NULL`
    - `decision TEXT NOT NULL`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `timestamp TEXT NOT NULL`

### Since v2 — ITSM Step 2

#### `itsm_incidents` (v2) — Incident management (Step 2).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `title TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `category TEXT NOT NULL`
    - `subcategory TEXT`
    - `service TEXT`
    - `configuration_item_id TEXT`
    - `impact INTEGER NOT NULL`
    - `urgency INTEGER NOT NULL`
    - `priority TEXT NOT NULL`
    - `priority_override TEXT`
    - `priority_override_by TEXT`
    - `priority_override_reason TEXT`
    - `reporter_id TEXT NOT NULL`
    - `reported_for_id TEXT`
    - `assignee_id TEXT`
    - `assignment_group TEXT`
    - `lifecycle_state TEXT NOT NULL DEFAULT 'new'`
    - `approval_state TEXT NOT NULL DEFAULT 'not-required'`
    - `execution_state TEXT NOT NULL DEFAULT 'not-applicable'`
    - `verification_state TEXT NOT NULL DEFAULT 'not-applicable'`
    - `sync_state_json TEXT NOT NULL DEFAULT '{}'`
    - `resolution_code TEXT`
    - `resolution_notes TEXT`
    - `duplicate_of_id TEXT REFERENCES itsm_incidents(id)`
    - `work_started_at TEXT`
    - `first_response_at TEXT`
    - `resolved_at TEXT`
    - `closed_at TEXT`
    - `cancelled_reason TEXT`
    - `reopen_count INTEGER NOT NULL DEFAULT 0`
    - `major_incident INTEGER NOT NULL DEFAULT 0`
    - `major_incident_manager_id TEXT`
    - `parent_incident_id TEXT REFERENCES itsm_incidents(id)`
    - `linked_problem_id TEXT`
    - `sla_policy_id TEXT`
    - `response_due_at TEXT`
    - `resolution_due_at TEXT`
    - `response_breached INTEGER NOT NULL DEFAULT 0`
    - `resolution_breached INTEGER NOT NULL DEFAULT 0`
    - `sla_paused INTEGER NOT NULL DEFAULT 0`
    - `total_paused_minutes INTEGER NOT NULL DEFAULT 0`
    - `pending_reason TEXT`
    - `tags_json TEXT NOT NULL DEFAULT '[]'`
    - `source TEXT NOT NULL DEFAULT 'api'`
    - `external_id TEXT`
    - `origin_system TEXT NOT NULL DEFAULT 'molecule'`
    - `origin_instance TEXT NOT NULL DEFAULT ''`
    - `ownership TEXT NOT NULL DEFAULT 'molecule'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

#### `itsm_incident_activities` (v2) — Incident management (Step 2).

    - `id TEXT PRIMARY KEY`
    - `incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `kind TEXT NOT NULL`
    - `actor TEXT NOT NULL`
    - `body TEXT NOT NULL DEFAULT ''`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `created_at TEXT NOT NULL`

#### `itsm_incident_watchers` (v2) — Incident management (Step 2).

    - `incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `user_id TEXT NOT NULL`
    - `added_by TEXT NOT NULL`
    - `added_at TEXT NOT NULL`
    - `PRIMARY KEY (incident_id, user_id)`

#### `itsm_incident_links` (v2) — Incident management (Step 2).

    - `id TEXT PRIMARY KEY`
    - `from_incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `to_incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `link_type TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (from_incident_id, to_incident_id, link_type)`

#### `itsm_incident_attachments` (v2) — Incident management (Step 2).

    - `id TEXT PRIMARY KEY`
    - `incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `file_name TEXT NOT NULL`
    - `size_bytes INTEGER NOT NULL DEFAULT 0`
    - `content_hash TEXT NOT NULL DEFAULT ''`
    - `external_ref TEXT NOT NULL`
    - `uploaded_by TEXT NOT NULL`
    - `uploaded_at TEXT NOT NULL`

#### `itsm_custom_field_defs` (v2) — Custom-field definitions/values (Step 2).

    - `id TEXT PRIMARY KEY`
    - `record_type TEXT NOT NULL`
    - `key TEXT NOT NULL`
    - `label TEXT NOT NULL`
    - `field_type TEXT NOT NULL`
    - `required INTEGER NOT NULL DEFAULT 0`
    - `options_json TEXT NOT NULL DEFAULT '[]'`
    - `min_value TEXT`
    - `max_value TEXT`
    - `max_length INTEGER`
    - `status TEXT NOT NULL DEFAULT 'active'`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (record_type, key)`

#### `itsm_custom_field_values` (v2) — Custom-field definitions/values (Step 2).

    - `id TEXT PRIMARY KEY`
    - `record_type TEXT NOT NULL`
    - `record_id TEXT NOT NULL`
    - `definition_id TEXT NOT NULL REFERENCES itsm_custom_field_defs(id)`
    - `definition_version INTEGER NOT NULL`
    - `value_json TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (record_type, record_id, definition_id)`

#### `itsm_outbox` (v2) — Transactional outbox for events (Step 2; envelope columns added v7, v17).

    - `event_id TEXT PRIMARY KEY`
    - `event_type TEXT NOT NULL`
    - `event_version INTEGER NOT NULL DEFAULT 1`
    - `occurred_at TEXT NOT NULL`
    - `producer TEXT NOT NULL DEFAULT 'molecule-engine'`
    - `entity_type TEXT NOT NULL`
    - `entity_id TEXT NOT NULL`
    - `aggregate_id TEXT NOT NULL`
    - `actor_json TEXT NOT NULL DEFAULT '{}'`
    - `correlation_id TEXT`
    - `causation_id TEXT`
    - `aggregate_sequence INTEGER NOT NULL`
    - `payload_json TEXT NOT NULL DEFAULT '{}'`
    - `status TEXT NOT NULL DEFAULT 'pending'`
    - `attempts INTEGER NOT NULL DEFAULT 0`
    - `next_attempt_at TEXT`
    - `created_at TEXT NOT NULL`
    - `dispatched_at TEXT`
    - `last_error TEXT`

### Since v3 — ITSM Step 3

#### `itsm_changes` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `title TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `change_type TEXT NOT NULL`
    - `origin TEXT NOT NULL`
    - `template_id TEXT`
    - `template_version INTEGER`
    - `requester_id TEXT NOT NULL`
    - `lifecycle_state TEXT NOT NULL DEFAULT 'draft'`
    - `approval_state TEXT NOT NULL DEFAULT 'not-required'`
    - `execution_state TEXT NOT NULL DEFAULT 'not-executed'`
    - `verification_state TEXT NOT NULL DEFAULT 'not-verified'`
    - `rollback_state TEXT NOT NULL DEFAULT 'not-required'`
    - `risk_level TEXT`
    - `risk_assessment TEXT`
    - `impact_assessment TEXT`
    - `implementation_plan TEXT`
    - `verification_plan TEXT`
    - `backout_plan TEXT`
    - `backout_not_applicable INTEGER NOT NULL DEFAULT 0`
    - `backout_not_applicable_reason TEXT`
    - `configuration_item_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `no_ci INTEGER NOT NULL DEFAULT 0`
    - `no_ci_reason TEXT`
    - `scheduled_start TEXT`
    - `scheduled_end TEXT`
    - `window_timezone TEXT`
    - `unscheduled INTEGER NOT NULL DEFAULT 0`
    - `executed_at TEXT`
    - `executed_by TEXT`
    - `verified_at TEXT`
    - `verified_by TEXT`
    - `approval_policy_json TEXT NOT NULL DEFAULT '{}'`
    - `approval_instance_id TEXT`
    - `conflict_checked_at TEXT`
    - `dry_run_result_json TEXT`
    - `backup_ref TEXT`
    - `policy_violation_json TEXT`
    - `cancelled_reason TEXT`
    - `closed_reason TEXT`
    - `closure_notes TEXT`
    - `failure_kind TEXT`
    - `failure_note TEXT`
    - `linked_incident_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `linked_problem_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `linked_request_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `deviation_from_template TEXT`
    - `source TEXT NOT NULL DEFAULT 'api'`
    - `external_id TEXT`
    - `origin_system TEXT NOT NULL DEFAULT 'molecule'`
    - `origin_instance TEXT NOT NULL DEFAULT ''`
    - `ownership TEXT NOT NULL DEFAULT 'molecule'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

#### `itsm_change_steps` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `position INTEGER NOT NULL`
    - `title TEXT NOT NULL`
    - `ci_id TEXT`
    - `action TEXT NOT NULL DEFAULT ''`
    - `expected_outcome TEXT NOT NULL DEFAULT ''`
    - `state TEXT NOT NULL DEFAULT 'pending'`
    - `dry_run_supported INTEGER NOT NULL DEFAULT 1`
    - `backup_supported INTEGER NOT NULL DEFAULT 1`
    - `lockout_risk INTEGER NOT NULL DEFAULT 0`
    - `detail TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (change_id, position)`

#### `itsm_change_checks` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `kind TEXT NOT NULL`
    - `name TEXT NOT NULL`
    - `required INTEGER NOT NULL DEFAULT 1`
    - `result TEXT NOT NULL DEFAULT 'pending'`
    - `evidence TEXT`
    - `checked_by TEXT`
    - `checked_at TEXT`
    - `UNIQUE (change_id, kind, name)`

#### `itsm_change_approvals` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `policy_type TEXT NOT NULL`
    - `policy_json TEXT NOT NULL DEFAULT '{}'`
    - `state TEXT NOT NULL DEFAULT 'pending'`
    - `current_step INTEGER NOT NULL DEFAULT 0`
    - `deciders_json TEXT NOT NULL DEFAULT '[]'`
    - `delegations_json TEXT NOT NULL DEFAULT '[]'`
    - `expires_at TEXT`
    - `requested_by TEXT NOT NULL`
    - `requested_at TEXT NOT NULL`
    - `decided_at TEXT`
    - `decided_by TEXT`
    - `revoked_by TEXT`
    - `revoked_reason TEXT`
    - `pre_approved_template INTEGER NOT NULL DEFAULT 0`
    - `template_id TEXT`
    - `template_version INTEGER`
    - `revalidation_reason TEXT`

#### `itsm_change_approval_decisions` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `approval_id TEXT NOT NULL REFERENCES itsm_change_approvals(id)`
    - `step_index INTEGER NOT NULL DEFAULT 0`
    - `decider TEXT NOT NULL`
    - `decision TEXT NOT NULL`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `delegated_from TEXT`
    - `decided_at TEXT NOT NULL`

#### `itsm_change_templates` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT NOT NULL`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `name TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `steps_json TEXT NOT NULL DEFAULT '[]'`
    - `verification_plan TEXT NOT NULL DEFAULT ''`
    - `backout_plan TEXT NOT NULL DEFAULT ''`
    - `risk_level TEXT NOT NULL DEFAULT 'medium'`
    - `allowed_ci_scope_json TEXT NOT NULL DEFAULT '[]'`
    - `allowed_windows_json TEXT NOT NULL DEFAULT '[]'`
    - `approval_policy_id TEXT`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `deactivated_at TEXT`
    - `deactivated_by TEXT`
    - `PRIMARY KEY (id, version)`

#### `itsm_change_execution_log` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `step_position INTEGER`
    - `step_title TEXT`
    - `started_at TEXT`
    - `finished_at TEXT`
    - `outcome TEXT NOT NULL`
    - `failure_kind TEXT`
    - `detail TEXT NOT NULL DEFAULT ''`
    - `actor TEXT NOT NULL`
    - `created_at TEXT NOT NULL`

#### `itsm_change_links` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `target_type TEXT NOT NULL`
    - `target_id TEXT NOT NULL`
    - `link_type TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (change_id, target_type, target_id, link_type)`

#### `itsm_change_calendar` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `kind TEXT NOT NULL`
    - `name TEXT NOT NULL`
    - `ci_scope_json TEXT NOT NULL DEFAULT '[]'`
    - `start_at TEXT NOT NULL`
    - `end_at TEXT NOT NULL`
    - `timezone TEXT NOT NULL DEFAULT 'UTC'`
    - `owner TEXT NOT NULL DEFAULT ''`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`

#### `itsm_change_conflicts` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `other_type TEXT NOT NULL`
    - `other_id TEXT NOT NULL`
    - `other_number TEXT`
    - `shared_ci_json TEXT NOT NULL DEFAULT '[]'`
    - `overlap_start TEXT NOT NULL`
    - `overlap_end TEXT NOT NULL`
    - `conflict_kind TEXT NOT NULL`
    - `state TEXT NOT NULL DEFAULT 'open'`
    - `resolver TEXT`
    - `reason TEXT`
    - `created_at TEXT NOT NULL`
    - `resolved_at TEXT`

#### `itsm_change_activities` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `kind TEXT NOT NULL`
    - `actor TEXT NOT NULL`
    - `body TEXT NOT NULL DEFAULT ''`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `created_at TEXT NOT NULL`

#### `itsm_change_attachments` (v3) — Change management (Step 3; check-gate columns added v19).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT NOT NULL REFERENCES itsm_changes(id)`
    - `file_name TEXT NOT NULL`
    - `size_bytes INTEGER NOT NULL DEFAULT 0`
    - `content_hash TEXT NOT NULL DEFAULT ''`
    - `external_ref TEXT NOT NULL`
    - `uploaded_by TEXT NOT NULL`
    - `uploaded_at TEXT NOT NULL`

### Since v4 — ITSM Step 4

#### `itsm_problems` (v4) — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `title TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `lifecycle_state TEXT NOT NULL DEFAULT 'new'`
    - `approval_state TEXT NOT NULL DEFAULT 'not-required'`
    - `execution_state TEXT NOT NULL DEFAULT 'not-applicable'`
    - `verification_state TEXT NOT NULL DEFAULT 'not-verified'`
    - `owner_id TEXT`
    - `assignment_group TEXT`
    - `investigation_team_json TEXT NOT NULL DEFAULT '[]'`
    - `cause_category TEXT`
    - `root_cause TEXT`
    - `workaround TEXT`
    - `known_error INTEGER NOT NULL DEFAULT 0`
    - `impact_assessment TEXT`
    - `trend_notes TEXT`
    - `fix_change_id TEXT`
    - `resolution_code TEXT`
    - `resolution_notes TEXT`
    - `resolved_at TEXT`
    - `closed_at TEXT`
    - `cancelled_reason TEXT`
    - `reopen_count INTEGER NOT NULL DEFAULT 0`
    - `review_cadence_days INTEGER NOT NULL DEFAULT 30`
    - `next_review_at TEXT`
    - `ci_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `affected_services_json TEXT NOT NULL DEFAULT '[]'`
    - `source TEXT NOT NULL DEFAULT 'api'`
    - `external_id TEXT`
    - `origin_system TEXT NOT NULL DEFAULT 'molecule'`
    - `origin_instance TEXT NOT NULL DEFAULT ''`
    - `ownership TEXT NOT NULL DEFAULT 'molecule'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

#### `itsm_problem_incidents` (v4) — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `problem_id TEXT NOT NULL REFERENCES itsm_problems(id)`
    - `incident_id TEXT NOT NULL REFERENCES itsm_incidents(id)`
    - `linked_by TEXT NOT NULL`
    - `linked_at TEXT NOT NULL`
    - `UNIQUE (problem_id, incident_id)`

#### `itsm_problem_action_items` (v4) — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `problem_id TEXT NOT NULL REFERENCES itsm_problems(id)`
    - `title TEXT NOT NULL`
    - `owner_id TEXT`
    - `state TEXT NOT NULL DEFAULT 'pending'`
    - `due_date TEXT`
    - `evidence TEXT`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `itsm_problem_evidence` (v4) — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `problem_id TEXT NOT NULL REFERENCES itsm_problems(id)`
    - `kind TEXT NOT NULL`
    - `reference TEXT NOT NULL`
    - `note TEXT NOT NULL DEFAULT ''`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`

#### `itsm_problem_activities` (v4) — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `problem_id TEXT NOT NULL REFERENCES itsm_problems(id)`
    - `kind TEXT NOT NULL`
    - `actor TEXT NOT NULL`
    - `body TEXT NOT NULL DEFAULT ''`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `created_at TEXT NOT NULL`

#### `itsm_problem_attachments` (v4) — Problem management (Step 4).

    - `id TEXT PRIMARY KEY`
    - `problem_id TEXT NOT NULL REFERENCES itsm_problems(id)`
    - `file_name TEXT NOT NULL`
    - `size_bytes INTEGER NOT NULL DEFAULT 0`
    - `content_hash TEXT NOT NULL DEFAULT ''`
    - `external_ref TEXT NOT NULL`
    - `uploaded_by TEXT NOT NULL`
    - `uploaded_at TEXT NOT NULL`

#### `itsm_requests` (v4) — Service requests (Step 4).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `title TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `catalog_item_id TEXT`
    - `catalog_item_version INTEGER`
    - `request_type TEXT NOT NULL DEFAULT 'uncatalogued'`
    - `requester_id TEXT NOT NULL`
    - `requested_for_id TEXT`
    - `assignee_id TEXT`
    - `assignment_group TEXT`
    - `lifecycle_state TEXT NOT NULL DEFAULT 'submitted'`
    - `approval_state TEXT NOT NULL DEFAULT 'not-required'`
    - `execution_state TEXT NOT NULL DEFAULT 'not-executed'`
    - `verification_state TEXT NOT NULL DEFAULT 'not-verified'`
    - `approval_instance_id TEXT`
    - `requested_fields_json TEXT NOT NULL DEFAULT '{}'`
    - `fulfilment_evidence TEXT`
    - `cost REAL`
    - `cost_currency TEXT`
    - `due_date TEXT`
    - `response_due_at TEXT`
    - `fulfilment_due_at TEXT`
    - `response_breached INTEGER NOT NULL DEFAULT 0`
    - `fulfilment_breached INTEGER NOT NULL DEFAULT 0`
    - `sla_paused INTEGER NOT NULL DEFAULT 0`
    - `total_paused_minutes INTEGER NOT NULL DEFAULT 0`
    - `sla_policy_id TEXT`
    - `ci_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `linked_change_id TEXT`
    - `linked_incident_id TEXT`
    - `cancelled_reason TEXT`
    - `rejected_reason TEXT`
    - `closed_reason TEXT`
    - `reopen_count INTEGER NOT NULL DEFAULT 0`
    - `fulfilled_at TEXT`
    - `closed_at TEXT`
    - `source TEXT NOT NULL DEFAULT 'api'`
    - `external_id TEXT`
    - `origin_system TEXT NOT NULL DEFAULT 'molecule'`
    - `origin_instance TEXT NOT NULL DEFAULT ''`
    - `ownership TEXT NOT NULL DEFAULT 'molecule'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

#### `itsm_request_tasks` (v4) — Service requests (Step 4).

    - `id TEXT PRIMARY KEY`
    - `request_id TEXT NOT NULL REFERENCES itsm_requests(id)`
    - `position INTEGER NOT NULL`
    - `title TEXT NOT NULL`
    - `owner_id TEXT`
    - `state TEXT NOT NULL DEFAULT 'pending'`
    - `evidence TEXT`
    - `depends_on_json TEXT NOT NULL DEFAULT '[]'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (request_id, position)`

#### `itsm_request_activities` (v4) — Service requests (Step 4).

    - `id TEXT PRIMARY KEY`
    - `request_id TEXT NOT NULL REFERENCES itsm_requests(id)`
    - `kind TEXT NOT NULL`
    - `actor TEXT NOT NULL`
    - `body TEXT NOT NULL DEFAULT ''`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `created_at TEXT NOT NULL`

#### `itsm_request_attachments` (v4) — Service requests (Step 4).

    - `id TEXT PRIMARY KEY`
    - `request_id TEXT NOT NULL REFERENCES itsm_requests(id)`
    - `file_name TEXT NOT NULL`
    - `size_bytes INTEGER NOT NULL DEFAULT 0`
    - `content_hash TEXT NOT NULL DEFAULT ''`
    - `external_ref TEXT NOT NULL`
    - `uploaded_by TEXT NOT NULL`
    - `uploaded_at TEXT NOT NULL`

#### `itsm_approvals` (v4) — Shared (generic) approvals (Step 4).

    - `id TEXT PRIMARY KEY`
    - `record_type TEXT NOT NULL`
    - `record_id TEXT NOT NULL`
    - `record_number TEXT`
    - `policy_type TEXT NOT NULL`
    - `policy_json TEXT NOT NULL DEFAULT '{}'`
    - `state TEXT NOT NULL DEFAULT 'pending'`
    - `current_step INTEGER NOT NULL DEFAULT 0`
    - `deciders_json TEXT NOT NULL DEFAULT '[]'`
    - `delegations_json TEXT NOT NULL DEFAULT '[]'`
    - `expires_at TEXT`
    - `requested_by TEXT NOT NULL`
    - `requested_at TEXT NOT NULL`
    - `decided_at TEXT`
    - `decided_by TEXT`
    - `revoked_by TEXT`
    - `revoked_reason TEXT`

#### `itsm_approval_decisions` (v4) — Shared (generic) approvals (Step 4).

    - `id TEXT PRIMARY KEY`
    - `approval_id TEXT NOT NULL REFERENCES itsm_approvals(id)`
    - `step_index INTEGER NOT NULL DEFAULT 0`
    - `decider TEXT NOT NULL`
    - `decision TEXT NOT NULL`
    - `reason TEXT NOT NULL DEFAULT ''`
    - `delegated_from TEXT`
    - `decided_at TEXT NOT NULL`

#### `itsm_cmdb_classes` (v4) — CMDB (Step 4).

    - `class_name TEXT PRIMARY KEY`
    - `parent_class TEXT`
    - `display_name TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `attributes_json TEXT NOT NULL DEFAULT '[]'`
    - `allowed_relationships_json TEXT NOT NULL DEFAULT '[]'`
    - `lifecycle_states_json TEXT NOT NULL DEFAULT '["proposed","active","maintenance","decommissioned","superseded","cancelled"]'`
    - `abstract INTEGER NOT NULL DEFAULT 0`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL DEFAULT 'system'`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `itsm_cmdb_cis` (v4) — CMDB (Step 4).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `ci_class TEXT NOT NULL`
    - `ci_class_version INTEGER NOT NULL DEFAULT 1`
    - `name TEXT NOT NULL`
    - `display_name TEXT`
    - `description TEXT NOT NULL DEFAULT ''`
    - `attributes_json TEXT NOT NULL DEFAULT '{}'`
    - `status TEXT NOT NULL DEFAULT 'unknown'`
    - `operational_state TEXT NOT NULL DEFAULT 'in-service'`
    - `criticality TEXT NOT NULL DEFAULT 'medium'`
    - `owner_id TEXT`
    - `owner_group TEXT`
    - `site TEXT`
    - `serial_number TEXT`
    - `asset_tag TEXT`
    - `discovery_source TEXT`
    - `last_verified_at TEXT`
    - `confidence TEXT NOT NULL DEFAULT 'unverified'`
    - `lifecycle_state TEXT NOT NULL DEFAULT 'proposed'`
    - `superseded_by_id TEXT`
    - `source TEXT NOT NULL DEFAULT 'api'`
    - `external_id TEXT`
    - `origin_system TEXT NOT NULL DEFAULT 'molecule'`
    - `origin_instance TEXT NOT NULL DEFAULT ''`
    - `ownership TEXT NOT NULL DEFAULT 'molecule'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

#### `itsm_cmdb_rels` (v4) — CMDB (Step 4).

    - `id TEXT PRIMARY KEY`
    - `rel_type TEXT NOT NULL`
    - `from_ci_id TEXT NOT NULL REFERENCES itsm_cmdb_cis(id)`
    - `to_ci_id TEXT NOT NULL REFERENCES itsm_cmdb_cis(id)`
    - `attributes_json TEXT NOT NULL DEFAULT '{}'`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (rel_type, from_ci_id, to_ci_id)`

#### `itsm_cmdb_recon_conflicts` (v4) — CMDB (Step 4).

    - `id TEXT PRIMARY KEY`
    - `ci_id TEXT NOT NULL REFERENCES itsm_cmdb_cis(id)`
    - `attribute TEXT NOT NULL`
    - `values_json TEXT NOT NULL DEFAULT '{}'`
    - `state TEXT NOT NULL DEFAULT 'open'`
    - `resolution_json TEXT`
    - `source TEXT NOT NULL DEFAULT ''`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `resolved_by TEXT`
    - `resolved_at TEXT`

#### `itsm_catalog_items` (v4) — Service catalog (Step 4).

    - `id TEXT NOT NULL`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `name TEXT NOT NULL`
    - `description TEXT NOT NULL DEFAULT ''`
    - `category TEXT NOT NULL`
    - `subcategory TEXT`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `owner_group TEXT`
    - `support_group TEXT`
    - `form_fields_json TEXT NOT NULL DEFAULT '[]'`
    - `approval_required INTEGER NOT NULL DEFAULT 0`
    - `approval_policy_json TEXT NOT NULL DEFAULT '{}'`
    - `auto_approve_when_json TEXT`
    - `fulfilment_type TEXT NOT NULL DEFAULT 'manual'`
    - `fulfilment_tasks_json TEXT NOT NULL DEFAULT '[]'`
    - `expected_duration_minutes INTEGER`
    - `fulfilment_group TEXT`
    - `cost REAL`
    - `cost_currency TEXT`
    - `sla_policy_id TEXT`
    - `visible_to_roles_json TEXT NOT NULL DEFAULT '[]'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deactivated_at TEXT`
    - `deactivated_by TEXT`
    - `PRIMARY KEY (id, version)`

#### `itsm_sla_calendars` (v4) — SLA policies, calendars, evaluations (Step 4).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `timezone TEXT NOT NULL DEFAULT 'UTC'`
    - `offset_minutes INTEGER NOT NULL DEFAULT 0`
    - `dst_transitions_json TEXT NOT NULL DEFAULT '[]'`
    - `working_hours_json TEXT NOT NULL DEFAULT '{}'`
    - `holidays_json TEXT NOT NULL DEFAULT '[]'`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `itsm_sla_policies` (v4) — SLA policies, calendars, evaluations (Step 4).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `scope_json TEXT NOT NULL DEFAULT '{}'`
    - `response_minutes_json TEXT NOT NULL DEFAULT '{}'`
    - `resolution_minutes_json TEXT NOT NULL DEFAULT '{}'`
    - `fulfilment_minutes_json TEXT NOT NULL DEFAULT '{}'`
    - `calendar_id TEXT NOT NULL`
    - `warning_percent INTEGER NOT NULL DEFAULT 75`
    - `pause_on_pending_requester INTEGER NOT NULL DEFAULT 1`
    - `escalation_json TEXT NOT NULL DEFAULT '{}'`
    - `active INTEGER NOT NULL DEFAULT 1`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `itsm_sla_evaluations` (v4) — SLA policies, calendars, evaluations (Step 4).

    - `id TEXT PRIMARY KEY`
    - `entity_type TEXT NOT NULL`
    - `entity_id TEXT NOT NULL`
    - `policy_id TEXT NOT NULL`
    - `target TEXT NOT NULL`
    - `due_at TEXT`
    - `state TEXT NOT NULL DEFAULT 'active'`
    - `warned_at TEXT`
    - `breached_at TEXT`
    - `paused_total_minutes INTEGER NOT NULL DEFAULT 0`
    - `pause_started_at TEXT`
    - `evaluated_at TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (entity_type, entity_id, target)`

#### `itsm_knowledge_articles` (v4) — Knowledge base (Step 4).

    - `id TEXT PRIMARY KEY`
    - `number TEXT NOT NULL UNIQUE`
    - `current_version INTEGER NOT NULL DEFAULT 1`
    - `state TEXT NOT NULL DEFAULT 'draft'`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

#### `itsm_knowledge_revisions` (v4) — Knowledge base (Step 4).

    - `id TEXT PRIMARY KEY`
    - `article_id TEXT NOT NULL REFERENCES itsm_knowledge_articles(id)`
    - `version INTEGER NOT NULL`
    - `title TEXT NOT NULL`
    - `summary TEXT NOT NULL DEFAULT ''`
    - `body TEXT NOT NULL DEFAULT ''`
    - `category TEXT NOT NULL DEFAULT 'general'`
    - `tags_json TEXT NOT NULL DEFAULT '[]'`
    - `visibility TEXT NOT NULL DEFAULT 'internal'`
    - `state TEXT NOT NULL DEFAULT 'draft'`
    - `author_id TEXT NOT NULL`
    - `reviewer_id TEXT`
    - `review_due_at TEXT`
    - `published_at TEXT`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (article_id, version)`

#### `itsm_knowledge_links` (v4) — Knowledge base (Step 4).

    - `id TEXT PRIMARY KEY`
    - `article_id TEXT NOT NULL REFERENCES itsm_knowledge_articles(id)`
    - `article_version INTEGER NOT NULL`
    - `target_type TEXT NOT NULL`
    - `target_id TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (article_id, target_type, target_id)`

#### `itsm_knowledge_feedback` (v4) — Knowledge base (Step 4).

    - `id TEXT PRIMARY KEY`
    - `article_id TEXT NOT NULL REFERENCES itsm_knowledge_articles(id)`
    - `article_version INTEGER NOT NULL`
    - `helpful INTEGER NOT NULL`
    - `note TEXT NOT NULL DEFAULT ''`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`

### Since v7 — ITSM Step 5

#### `event_schemas` (v7) — Event envelope / schema registry / deliveries (Step 5).

    - `event_type TEXT NOT NULL`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `schema_id TEXT NOT NULL UNIQUE`
    - `compatibility TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `superseded_by TEXT`
    - `PRIMARY KEY (event_type, version)`

#### `event_deliveries` (v7) — Event envelope / schema registry / deliveries (Step 5).

    - `event_id TEXT NOT NULL`
    - `consumer TEXT NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'pending'`
    - `attempts INTEGER NOT NULL DEFAULT 0`
    - `next_attempt_at TEXT`
    - `last_error TEXT`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `PRIMARY KEY (event_id, consumer)`

#### `eca_rules` (v7) — Event-condition-action rules, versions, runs (Step 5).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `trigger_event_type TEXT NOT NULL`
    - `condition_json TEXT NOT NULL DEFAULT '{}'`
    - `actions_json TEXT NOT NULL DEFAULT '[]'`
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `eca_rule_versions` (v7) — Event-condition-action rules, versions, runs (Step 5).

    - `id TEXT PRIMARY KEY`
    - `rule_id TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `condition_json TEXT NOT NULL DEFAULT '{}'`
    - `actions_json TEXT NOT NULL DEFAULT '[]'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`

#### `eca_rule_runs` (v7) — Event-condition-action rules, versions, runs (Step 5).

    - `id TEXT PRIMARY KEY`
    - `rule_id TEXT NOT NULL`
    - `rule_version INTEGER NOT NULL`
    - `triggering_event_id TEXT NOT NULL`
    - `correlation_id TEXT`
    - `condition_result INTEGER NOT NULL DEFAULT 0`
    - `actions_json TEXT NOT NULL DEFAULT '[]'`
    - `duration_ms INTEGER NOT NULL DEFAULT 0`
    - `created_at TEXT NOT NULL`

#### `kafka_config` (v7) — Kafka producer configuration (Step 5).

    - `id TEXT PRIMARY KEY`
    - `broker TEXT NOT NULL`
    - `tls INTEGER NOT NULL DEFAULT 0`
    - `sasl_mechanism TEXT NOT NULL DEFAULT 'none'`
    - `sasl_username TEXT NOT NULL DEFAULT ''`
    - `password_secret_ref TEXT`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

### Since v8 — ITSM Step 6

#### `search_documents` (v8) — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `id INTEGER PRIMARY KEY`
    - `molecule_id TEXT NOT NULL UNIQUE`
    - `source_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `record_version INTEGER`
    - `number TEXT`
    - `title TEXT NOT NULL`
    - `body TEXT NOT NULL`
    - `status TEXT`
    - `assignee TEXT`
    - `owner TEXT`
    - `category TEXT`
    - `filters_json TEXT NOT NULL DEFAULT '{}'`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `indexed_at TEXT NOT NULL`
    - `schema_version INTEGER NOT NULL`

#### `search_mappings` (v8) — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `record_type TEXT PRIMARY KEY`
    - `mapping_version INTEGER NOT NULL DEFAULT 1`
    - `text_fields_json TEXT NOT NULL`
    - `filter_fields_json TEXT NOT NULL`
    - `never_indexed_json TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL DEFAULT 'system'`

#### `search_schema_versions` (v8) — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `provider TEXT PRIMARY KEY`
    - `schema_version INTEGER NOT NULL`
    - `tokenizer TEXT NOT NULL`
    - `prefix TEXT NOT NULL`
    - `bm25_title_weight REAL NOT NULL`
    - `bm25_body_weight REAL NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `search_index_state` (v8) — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `id TEXT PRIMARY KEY`
    - `last_indexed_event_id TEXT`
    - `last_audit_rowid INTEGER NOT NULL DEFAULT 0`
    - `backfill_done INTEGER NOT NULL DEFAULT 0`
    - `backfill_total INTEGER NOT NULL DEFAULT 0`
    - `backfill_indexed INTEGER NOT NULL DEFAULT 0`
    - `reindex_state_json TEXT NOT NULL DEFAULT '{}'`
    - `last_reconcile_json TEXT`
    - `updated_at TEXT NOT NULL`

### Since v9 — ITSM Step 7

#### `integration_adapters` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `adapter_key TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `platform TEXT NOT NULL`
    - `adapter_version TEXT NOT NULL`
    - `api_versions_json TEXT NOT NULL DEFAULT '[]'`
    - `min_api_version TEXT NOT NULL DEFAULT ''`
    - `capabilities_json TEXT NOT NULL DEFAULT '[]'`
    - `event_types_json TEXT NOT NULL DEFAULT '[]'`
    - `implementation TEXT NOT NULL DEFAULT 'not-implemented'`
    - `notes TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`

#### `integration_instances` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `adapter_key TEXT NOT NULL`
    - `display_name TEXT NOT NULL`
    - `base_url TEXT NOT NULL`
    - `api_version TEXT NOT NULL`
    - `deployment TEXT NOT NULL DEFAULT 'cloud'`
    - `auth_method TEXT NOT NULL DEFAULT 'api-key'`
    - `auth_secret_id TEXT`
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `allow_plaintext_loopback INTEGER NOT NULL DEFAULT 0`
    - `trusted_auto_import INTEGER NOT NULL DEFAULT 0`
    - `direction_defaults_json TEXT NOT NULL DEFAULT '{}'`
    - `ownership_json TEXT NOT NULL DEFAULT '{}'`
    - `health_state TEXT NOT NULL DEFAULT 'unknown'`
    - `last_tested_at TEXT`
    - `last_test_result_json TEXT`
    - `rate_limit_until TEXT`
    - `consecutive_429 INTEGER NOT NULL DEFAULT 0`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`

#### `integration_connection_tests` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `tested_at TEXT NOT NULL`
    - `tested_by TEXT NOT NULL`
    - `outcome TEXT NOT NULL`
    - `checks_json TEXT NOT NULL DEFAULT '{}'`
    - `error_code TEXT`
    - `error_message TEXT`
    - `latency_ms INTEGER NOT NULL DEFAULT 0`

#### `integration_capabilities` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `instance_id TEXT NOT NULL`
    - `capability TEXT NOT NULL`
    - `state TEXT NOT NULL`
    - `limits_json TEXT NOT NULL DEFAULT '[]'`
    - `verified_at TEXT`
    - `basis TEXT NOT NULL DEFAULT ''`
    - `updated_at TEXT NOT NULL`
    - `PRIMARY KEY (instance_id, capability)`

#### `integration_mappings` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `aggregate TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'draft'`
    - `definition_json TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `approved_by TEXT`
    - `approved_at TEXT`
    - `superseded_at TEXT`

#### `integration_correlations` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `molecule_id TEXT NOT NULL`
    - `external_id TEXT NOT NULL`
    - `external_url TEXT`
    - `direction TEXT NOT NULL DEFAULT 'inbound'`
    - `field_direction_json TEXT NOT NULL DEFAULT '{}'`
    - `ownership_json TEXT NOT NULL DEFAULT '{}'`
    - `sync_state TEXT NOT NULL DEFAULT 'in_sync'`
    - `last_sync_at TEXT`
    - `last_external_version TEXT`
    - `last_synced_json TEXT NOT NULL DEFAULT '{}'`
    - `loop_count INTEGER NOT NULL DEFAULT 0`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `disabled_reason TEXT`
    - `UNIQUE(instance_id, record_type, external_id)`
    - `UNIQUE(instance_id, record_type, molecule_id)`

#### `integration_snapshots` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `correlation_id TEXT`
    - `instance_id TEXT NOT NULL`
    - `external_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `fetched_at TEXT NOT NULL`
    - `fetch_method TEXT NOT NULL`
    - `payload_json TEXT NOT NULL`
    - `payload_bytes INTEGER NOT NULL`
    - `created_at TEXT NOT NULL`

#### `integration_sync_runs` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `kind TEXT NOT NULL DEFAULT 'poll'`
    - `direction TEXT NOT NULL DEFAULT 'inbound'`
    - `status TEXT NOT NULL`
    - `mapping_version INTEGER`
    - `definition_version INTEGER`
    - `started_at TEXT NOT NULL`
    - `finished_at TEXT`
    - `counts_json TEXT NOT NULL DEFAULT '{}'`
    - `error_code TEXT`
    - `error_message TEXT`
    - `duration_ms INTEGER`
    - `started_by TEXT NOT NULL`

#### `integration_review_queue` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `molecule_id TEXT`
    - `external_id TEXT`
    - `kind TEXT NOT NULL`
    - `field_name TEXT`
    - `old_value_json TEXT`
    - `incoming_value_json TEXT`
    - `current_value_json TEXT`
    - `ownership TEXT`
    - `proposed_resolution TEXT`
    - `reason TEXT NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'open'`
    - `sync_run_id TEXT`
    - `snapshot_id TEXT`
    - `created_at TEXT NOT NULL`
    - `resolved_by TEXT`
    - `resolved_at TEXT`
    - `resolution TEXT`
    - `resolution_note TEXT`

#### `integration_quarantine` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `external_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `field_name TEXT NOT NULL`
    - `field_value_json TEXT`
    - `reason TEXT NOT NULL`
    - `sync_run_id TEXT`
    - `status TEXT NOT NULL DEFAULT 'open'`
    - `created_at TEXT NOT NULL`
    - `resolved_by TEXT`
    - `resolved_at TEXT`
    - `resolution TEXT`

#### `integration_generic_definitions` (v9) — External-platform adapter framework (Step 7; adapters implemented Step 8).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'draft'`
    - `openapi_hash TEXT NOT NULL`
    - `openapi_version TEXT NOT NULL`
    - `document_json TEXT NOT NULL`
    - `selected_endpoints_json TEXT NOT NULL DEFAULT '[]'`
    - `allowlist_json TEXT NOT NULL DEFAULT '[]'`
    - `allow_write INTEGER NOT NULL DEFAULT 0`
    - `allow_delete INTEGER NOT NULL DEFAULT 0`
    - `pagination_json TEXT NOT NULL DEFAULT '{}'`
    - `rate_limit_json TEXT NOT NULL DEFAULT '{}'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `tested_at TEXT`
    - `tested_by TEXT`
    - `superseded_at TEXT`

### Since v11 — ITSM Step 9

#### `intel_providers` (v11) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `provider_id TEXT PRIMARY KEY`
    - `display_name TEXT NOT NULL`
    - `kind TEXT NOT NULL`
    - `status TEXT NOT NULL`
    - `version TEXT NOT NULL`
    - `adapter_version TEXT NOT NULL`
    - `capabilities_json TEXT NOT NULL DEFAULT '[]'`
    - `use_cases_json TEXT NOT NULL DEFAULT '[]'`
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `health TEXT NOT NULL DEFAULT 'unknown'`
    - `health_reason TEXT NOT NULL DEFAULT ''`
    - `health_checked_at TEXT`
    - `notes TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `intel_use_cases` (v11) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `use_case TEXT PRIMARY KEY`
    - `decision_type TEXT NOT NULL`
    - `provider_id TEXT`
    - `status TEXT NOT NULL`
    - `schema_version INTEGER NOT NULL DEFAULT 1`
    - `context_schema_json TEXT NOT NULL DEFAULT '{}'`
    - `option_set_json TEXT`
    - `thresholds_json TEXT NOT NULL DEFAULT '{}'`
    - `min_data INTEGER`
    - `gate_reason TEXT NOT NULL DEFAULT ''`
    - `notes TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `intel_models` (v11) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `model_id TEXT NOT NULL`
    - `version TEXT NOT NULL`
    - `use_case TEXT NOT NULL`
    - `kind TEXT NOT NULL`
    - `runtime TEXT NOT NULL`
    - `status TEXT NOT NULL`
    - `owner TEXT NOT NULL`
    - `input_schema_version INTEGER NOT NULL DEFAULT 1`
    - `output_schema_version INTEGER NOT NULL DEFAULT 1`
    - `feature_extractor_version INTEGER NOT NULL DEFAULT 1`
    - `licence TEXT NOT NULL DEFAULT ''`
    - `training_provenance_json TEXT NOT NULL DEFAULT '{}'`
    - `evaluation_summary_json TEXT NOT NULL DEFAULT '{}'`
    - `min_records INTEGER`
    - `calibration_status TEXT NOT NULL DEFAULT 'not-applicable'`
    - `integrity_sha256 TEXT`
    - `registered_by TEXT NOT NULL`
    - `approved_by TEXT`
    - `approved_at TEXT`
    - `approval_conditions TEXT NOT NULL DEFAULT ''`
    - `evaluation_id TEXT`
    - `activated_at TEXT`
    - `review_due_at TEXT`
    - `limitations TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE (model_id, version)`

#### `intel_decisions` (v11) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `use_case TEXT NOT NULL`
    - `decision_type TEXT NOT NULL`
    - `state TEXT NOT NULL`
    - `kind TEXT`
    - `provider_id TEXT`
    - `provider_version TEXT`
    - `model_id TEXT`
    - `model_version TEXT`
    - `input_schema_version INTEGER NOT NULL DEFAULT 1`
    - `feature_extractor_version INTEGER NOT NULL DEFAULT 1`
    - `source_record_type TEXT NOT NULL`
    - `source_record_id TEXT NOT NULL`
    - `source_record_version INTEGER NOT NULL`
    - `request_json TEXT NOT NULL DEFAULT '{}'`
    - `result_json TEXT NOT NULL DEFAULT '{}'`
    - `evidence_json TEXT NOT NULL DEFAULT '{}'`
    - `confidence REAL`
    - `validation_status TEXT NOT NULL DEFAULT 'validated'`
    - `validation_reason TEXT NOT NULL DEFAULT ''`
    - `duration_ms INTEGER NOT NULL DEFAULT 0`
    - `requested_by TEXT NOT NULL`
    - `requested_at TEXT NOT NULL`
    - `trigger_event_id TEXT`
    - `expires_at TEXT`
    - `human_decision TEXT`
    - `human_decision_by TEXT`
    - `human_decision_at TEXT`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `intel_feedback` (v11) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `decision_id TEXT NOT NULL REFERENCES intel_decisions(id)`
    - `original_recommendation_json TEXT NOT NULL`
    - `final_decision TEXT NOT NULL`
    - `final_values_json TEXT`
    - `correction_reason TEXT NOT NULL DEFAULT ''`
    - `note TEXT NOT NULL DEFAULT ''`
    - `reviewer TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (decision_id)`

#### `intel_datasets` (v11) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `dataset_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `split TEXT NOT NULL`
    - `version INTEGER NOT NULL DEFAULT 1`
    - `status TEXT NOT NULL DEFAULT 'active'`
    - `provenance_json TEXT NOT NULL DEFAULT '{}'`
    - `row_count INTEGER NOT NULL DEFAULT 0`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `quarantined_at TEXT`
    - `quarantine_reason TEXT NOT NULL DEFAULT ''`

#### `intel_dataset_rows` (v11) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `dataset_id TEXT NOT NULL REFERENCES intel_datasets(id)`
    - `record_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `record_version INTEGER NOT NULL`
    - `label_json TEXT NOT NULL`
    - `features_json TEXT NOT NULL DEFAULT '{}'`
    - `source TEXT NOT NULL DEFAULT 'manual'`
    - `added_by TEXT NOT NULL`
    - `added_at TEXT NOT NULL`
    - `UNIQUE (dataset_id, record_id)`

#### `intel_evaluations` (v11) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `evaluation_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `model_id TEXT NOT NULL`
    - `model_version TEXT NOT NULL`
    - `dataset_id TEXT NOT NULL`
    - `dataset_version INTEGER NOT NULL`
    - `harness_version TEXT NOT NULL`
    - `thresholds_json TEXT NOT NULL DEFAULT '{}'`
    - `metrics_json TEXT NOT NULL DEFAULT '{}'`
    - `baseline_metrics_json TEXT NOT NULL DEFAULT '{}'`
    - `baseline_margin REAL`
    - `calibration_status TEXT NOT NULL DEFAULT 'not-applicable'`
    - `passed INTEGER NOT NULL DEFAULT 0`
    - `rows_evaluated INTEGER NOT NULL DEFAULT 0`
    - `rows_skipped INTEGER NOT NULL DEFAULT 0`
    - `evaluated_by TEXT NOT NULL`
    - `evaluated_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`

### Since v12 — ITSM Step 10

#### `intel_prototype_checkpoints` (v12) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `checkpoint_id TEXT NOT NULL`
    - `revision TEXT`
    - `licence TEXT NOT NULL`
    - `opset INTEGER NOT NULL`
    - `source_url TEXT NOT NULL`
    - `sha256 TEXT`
    - `artifact_size_bytes INTEGER`
    - `export_provenance_json TEXT NOT NULL DEFAULT '{}'`
    - `status TEXT NOT NULL DEFAULT 'proposed'`
    - `registered_by TEXT NOT NULL`
    - `registered_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `UNIQUE(checkpoint_id, revision)`

#### `intel_prototype_runs` (v12) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `run_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `provider_id TEXT NOT NULL`
    - `checkpoint_id TEXT`
    - `dataset_id TEXT NOT NULL`
    - `dataset_version INTEGER NOT NULL`
    - `harness_version TEXT NOT NULL`
    - `status TEXT NOT NULL`
    - `blocked_reason TEXT`
    - `metrics_json TEXT`
    - `calibration_json TEXT`
    - `abstention_json TEXT`
    - `baseline_metrics_json TEXT`
    - `baseline_margin REAL`
    - `thresholds_json TEXT NOT NULL`
    - `passed INTEGER`
    - `rows_evaluated INTEGER NOT NULL DEFAULT 0`
    - `rows_skipped INTEGER NOT NULL DEFAULT 0`
    - `evaluated_by TEXT NOT NULL`
    - `evaluated_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`

### Since v13 — ITSM Step 11

#### `search_elasticsearch_config` (v13) — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `id INTEGER PRIMARY KEY CHECK (id = 1)`
    - `enabled INTEGER NOT NULL DEFAULT 0`
    - `model TEXT NOT NULL DEFAULT 'b'`
    - `base_url TEXT NOT NULL DEFAULT ''`
    - `api_key_secret_id TEXT`
    - `index_name TEXT NOT NULL DEFAULT 'molecule_itsm_v1'`
    - `created_by TEXT NOT NULL DEFAULT 'system'`
    - `updated_by TEXT NOT NULL DEFAULT 'system'`
    - `updated_at TEXT NOT NULL`

#### `search_elasticsearch_state` (v13) — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `id INTEGER PRIMARY KEY CHECK (id = 1)`
    - `state TEXT NOT NULL DEFAULT 'not-configured'`
    - `last_probe_at TEXT`
    - `last_error TEXT`
    - `last_indexed_event_id TEXT`
    - `consecutive_failures INTEGER NOT NULL DEFAULT 0`
    - `counts_json TEXT`
    - `updated_at TEXT NOT NULL`

#### `search_es_pending` (v13) — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `molecule_id TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `op TEXT NOT NULL`
    - `attempts INTEGER NOT NULL DEFAULT 0`
    - `last_error TEXT`
    - `next_retry_at TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `PRIMARY KEY (molecule_id, record_type)`

#### `search_es_doc_versions` (v13) — Global search: documents, mappings, schema versions, index state (Step 6; Elasticsearch provider Step 11).

    - `molecule_id TEXT PRIMARY KEY`
    - `record_type TEXT NOT NULL`
    - `record_version INTEGER`
    - `deleted INTEGER NOT NULL DEFAULT 0`
    - `updated_at TEXT NOT NULL`

### Since v14 — ITSM Step 12

#### `intel_comparisons` (v14) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `comparison_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `dataset_id TEXT NOT NULL`
    - `dataset_version INTEGER NOT NULL`
    - `harness_version TEXT NOT NULL`
    - `thresholds_json TEXT NOT NULL DEFAULT '{}'`
    - `results_json TEXT NOT NULL DEFAULT '{}'`
    - `baseline_provider TEXT NOT NULL DEFAULT 'rules'`
    - `evaluated_by TEXT NOT NULL`
    - `evaluated_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`

#### `intel_calibrations` (v14) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `calibration_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `provider_id TEXT NOT NULL`
    - `dataset_id TEXT NOT NULL`
    - `dataset_version INTEGER NOT NULL`
    - `method TEXT NOT NULL`
    - `status TEXT NOT NULL`
    - `temperature REAL`
    - `ece_before REAL`
    - `ece_after REAL`
    - `bins_json TEXT`
    - `blocked_reason TEXT`
    - `rows_evaluated INTEGER NOT NULL DEFAULT 0`
    - `rows_skipped INTEGER NOT NULL DEFAULT 0`
    - `fitted_by TEXT NOT NULL`
    - `fitted_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`

#### `intel_gate_verdicts` (v14) — Decision intelligence: providers, use cases, models, decisions, feedback, datasets, evaluations (Step 9; comparisons/calibrations/gate verdicts Step 12; prototype checkpoints/runs Step 10).

    - `id TEXT PRIMARY KEY`
    - `verdict_id TEXT NOT NULL UNIQUE`
    - `use_case TEXT NOT NULL`
    - `verdict TEXT NOT NULL`
    - `conditions_json TEXT NOT NULL DEFAULT '[]'`
    - `evidence_json TEXT NOT NULL DEFAULT '{}'`
    - `evaluated_by TEXT NOT NULL`
    - `evaluated_at TEXT NOT NULL`
    - `notes TEXT NOT NULL DEFAULT ''`

### Since v16 — ITSM Step 14

#### `workflow_definitions` (v16) — Workflow engine (Step 14).

    - `id TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `name TEXT NOT NULL`
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `trigger_json TEXT NOT NULL DEFAULT '{}'`
    - `steps_json TEXT NOT NULL DEFAULT '{"steps":[]}'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `schema_version INTEGER NOT NULL DEFAULT 0` (v24 — Automation Studio Phase 1: 0 = legacy old-shape row, 1 = canonical `molecule-flow/1` definition)
    - `PRIMARY KEY (id, version)`

#### `workflow_catalogue` (v24) — Rust-owned workflow catalogue (Automation Studio Phase 1).

    - `version INTEGER PRIMARY KEY` (catalogue version; v1 seeded by migration v24)
    - `catalogue_json TEXT NOT NULL` (the versioned catalogue, `format: "molecule-catalogue/1"`)
    - `created_at TEXT NOT NULL` (fixed seed timestamp `2026-12-04T00:00:00Z`)

#### `workflow_instances` (v16) — Workflow engine (Step 14).

    - `id TEXT PRIMARY KEY`
    - `definition_id TEXT NOT NULL`
    - `definition_version INTEGER NOT NULL`
    - `status TEXT NOT NULL`
    - `trigger_event_id TEXT NOT NULL`
    - `correlation_id TEXT`
    - `aggregate_type TEXT`
    - `aggregate_id TEXT`
    - `state_json TEXT NOT NULL DEFAULT '{}'`
    - `current_step TEXT`
    - `started_by TEXT NOT NULL`
    - `authorized_by TEXT`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `completed_at TEXT`
    - `UNIQUE (definition_id, trigger_event_id)`

#### `workflow_steps` (v16) — Workflow engine (Step 14).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `step_key TEXT NOT NULL`
    - `status TEXT NOT NULL`
    - `attempt INTEGER NOT NULL DEFAULT 0`
    - `max_attempts INTEGER NOT NULL DEFAULT 3`
    - `next_attempt_at TEXT`
    - `idempotency_key TEXT UNIQUE`
    - `locked_by TEXT`
    - `lease_expires_at TEXT`
    - `input_ref TEXT`
    - `output_ref TEXT`
    - `error_code TEXT`

#### `workflow_timers` (v16) — Workflow engine (Step 14).

    - `id TEXT PRIMARY KEY`
    - `instance_id TEXT NOT NULL`
    - `fire_at TEXT NOT NULL`
    - `purpose TEXT NOT NULL`
    - `fired INTEGER NOT NULL DEFAULT 0`

#### `workflow_signals` (v16) — Workflow engine (Step 14).

    - `id INTEGER PRIMARY KEY AUTOINCREMENT`
    - `instance_id TEXT NOT NULL`
    - `name TEXT NOT NULL`
    - `payload_json TEXT NOT NULL DEFAULT '{}'`
    - `consumed INTEGER NOT NULL DEFAULT 0`
    - `created_at TEXT NOT NULL`

### Since v18 — ITSM Step 16

#### `device_endpoints` (v18) — Relay device endpoints, platform facts, credentials, capabilities (Step 16; credential rotation v20).

    - `id TEXT PRIMARY KEY`
    - `ci_id TEXT NOT NULL`
    - `kind TEXT NOT NULL`
    - `address TEXT NOT NULL`
    - `port INTEGER NOT NULL`
    - `transport TEXT NOT NULL`
    - `is_primary INTEGER NOT NULL DEFAULT 0`
    - `state TEXT NOT NULL DEFAULT 'active'`
    - `last_reachable_at TEXT`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `device_platform_facts` (v18) — Relay device endpoints, platform facts, credentials, capabilities (Step 16; credential rotation v20).

    - `ci_id TEXT PRIMARY KEY`
    - `platform TEXT NOT NULL DEFAULT 'unknown'`
    - `platform_version TEXT`
    - `model TEXT`
    - `serial_from_device TEXT`
    - `source TEXT NOT NULL DEFAULT 'manual'`
    - `collected_at TEXT`
    - `confidence TEXT NOT NULL DEFAULT 'unverified'`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `device_credentials` (v18) — Relay device endpoints, platform facts, credentials, capabilities (Step 16; credential rotation v20).

    - `id TEXT PRIMARY KEY`
    - `ci_id TEXT NOT NULL`
    - `endpoint_id TEXT`
    - `secret_ref TEXT NOT NULL`
    - `kind TEXT NOT NULL DEFAULT 'password'`
    - `privilege TEXT NOT NULL DEFAULT 'read-only'`
    - `username TEXT NOT NULL DEFAULT ''`
    - `state TEXT NOT NULL DEFAULT 'active'`
    - `expires_at TEXT`
    - `last_used_at TEXT`
    - `auth_failures INTEGER NOT NULL DEFAULT 0`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `device_platform_capabilities` (v18) — Relay device endpoints, platform facts, credentials, capabilities (Step 16; credential rotation v20).

    - `platform TEXT PRIMARY KEY`
    - `dry_run TEXT NOT NULL DEFAULT 'not-supported'`
    - `commit_confirm TEXT NOT NULL DEFAULT 'not-supported'`
    - `config_replace TEXT NOT NULL DEFAULT 'not-supported'`
    - `rollback TEXT NOT NULL DEFAULT 'via-backup-only'`
    - `candidate_config TEXT NOT NULL DEFAULT 'not-supported'`
    - `netconf TEXT NOT NULL DEFAULT 'not-supported'`
    - `notes TEXT NOT NULL DEFAULT ''`
    - `source TEXT NOT NULL DEFAULT ''`
    - `verified_at TEXT`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `relay_groups` (v18) — Local Relay: groups, members, relays, jobs, host keys (Step 16).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `site TEXT`
    - `description TEXT NOT NULL DEFAULT ''`
    - `rollout_stage TEXT NOT NULL DEFAULT 'canary'`
    - `lab_only INTEGER NOT NULL DEFAULT 0`
    - `state TEXT NOT NULL DEFAULT 'active'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `relay_group_members` (v18) — Local Relay: groups, members, relays, jobs, host keys (Step 16).

    - `group_id TEXT NOT NULL`
    - `ci_id TEXT NOT NULL`
    - `assigned_by TEXT NOT NULL`
    - `assigned_at TEXT NOT NULL`
    - `PRIMARY KEY (group_id, ci_id)`
    - `UNIQUE (ci_id)`

#### `relays` (v18) — See migration description.

    - `id TEXT PRIMARY KEY`
    - `group_id TEXT NOT NULL`
    - `display_name TEXT NOT NULL`
    - `identity_ref TEXT NOT NULL DEFAULT ''`
    - `state TEXT NOT NULL DEFAULT 'enrolled'`
    - `last_heartbeat_at TEXT`
    - `version TEXT NOT NULL DEFAULT ''`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_by TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`

#### `relay_jobs` (v18) — Local Relay: groups, members, relays, jobs, host keys (Step 16).

    - `id TEXT PRIMARY KEY`
    - `idempotency_key TEXT NOT NULL UNIQUE`
    - `capability TEXT NOT NULL`
    - `ci_id TEXT NOT NULL`
    - `target_ci_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `group_id TEXT NOT NULL`
    - `relay_id TEXT`
    - `change_id TEXT`
    - `workflow_instance_id TEXT`
    - `step_ref TEXT`
    - `status TEXT NOT NULL DEFAULT 'created'`
    - `phase TEXT`
    - `nonce TEXT NOT NULL`
    - `expires_at TEXT NOT NULL`
    - `failure_kind TEXT`
    - `failure_code TEXT`
    - `result_json TEXT NOT NULL DEFAULT '{}'`
    - `evidence_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `authorized_by TEXT NOT NULL`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `updated_at TEXT NOT NULL`
    - `started_at TEXT`
    - `finished_at TEXT`

#### `relay_host_keys` (v18) — Local Relay: groups, members, relays, jobs, host keys (Step 16).

    - `id TEXT PRIMARY KEY`
    - `endpoint_id TEXT NOT NULL`
    - `fingerprint TEXT NOT NULL`
    - `algorithm TEXT NOT NULL DEFAULT 'ssh-ed25519'`
    - `state TEXT NOT NULL DEFAULT 'trusted'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `revoked_at TEXT`
    - `revoked_by TEXT`

#### `device_evidence` (v18) — Relay device endpoints, platform facts, credentials, capabilities (Step 16; credential rotation v20).

    - `id TEXT PRIMARY KEY`
    - `sha256 TEXT NOT NULL`
    - `kind TEXT NOT NULL`
    - `record_type TEXT NOT NULL`
    - `record_id TEXT NOT NULL`
    - `job_id TEXT`
    - `storage_ref TEXT NOT NULL`
    - `size_bytes INTEGER NOT NULL`
    - `retention_class TEXT NOT NULL DEFAULT 'standard'`
    - `sensitivity TEXT NOT NULL DEFAULT 'internal'`
    - `redacted INTEGER NOT NULL DEFAULT 0`
    - `redaction_log TEXT NOT NULL DEFAULT '[]'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `deleted_at TEXT`
    - `deleted_by TEXT`
    - `UNIQUE (sha256, kind, record_id)`

### Since v19 — ITSM Step 17

#### `check_packs` (v19) — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `change_type TEXT NOT NULL`
    - `platform TEXT NOT NULL`
    - `current_version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (name, platform)`

#### `check_pack_versions` (v19) — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `id TEXT PRIMARY KEY`
    - `pack_id TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `parameters_json TEXT NOT NULL DEFAULT '[]'`
    - `pre_json TEXT NOT NULL DEFAULT '[]'`
    - `post_json TEXT NOT NULL DEFAULT '[]'`
    - `source_yaml TEXT NOT NULL DEFAULT ''`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `status TEXT NOT NULL DEFAULT 'draft'`
    - `UNIQUE (pack_id, version)`

#### `check_runs` (v19) — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `id TEXT PRIMARY KEY`
    - `change_id TEXT`
    - `pack_id TEXT NOT NULL`
    - `pack_version INTEGER NOT NULL`
    - `phase TEXT NOT NULL`
    - `state TEXT NOT NULL DEFAULT 'running'`
    - `verdict TEXT`
    - `started_at TEXT NOT NULL`
    - `finished_at TEXT`

#### `check_results` (v19) — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `id TEXT PRIMARY KEY`
    - `run_id TEXT NOT NULL`
    - `check_name TEXT NOT NULL`
    - `status TEXT NOT NULL CHECK (status IN ('pass', 'fail', 'skip', 'unevaluated'))`
    - `reason TEXT`
    - `expected_json TEXT NOT NULL DEFAULT 'null'`
    - `observed_json TEXT NOT NULL DEFAULT 'null'`
    - `evidence_ids_json TEXT NOT NULL DEFAULT '[]'`
    - `duration_ms INTEGER NOT NULL DEFAULT 0`

#### `check_snapshots` (v19) — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `id TEXT PRIMARY KEY`
    - `run_id TEXT NOT NULL`
    - `device TEXT NOT NULL`
    - `command TEXT NOT NULL`
    - `template_id TEXT`
    - `template_version INTEGER`
    - `template_sha256 TEXT`
    - `raw_sha256 TEXT NOT NULL`
    - `raw_text TEXT`
    - `rows_json TEXT NOT NULL DEFAULT '[]'`
    - `captured_at TEXT NOT NULL`

#### `textfsm_templates` (v19) — TextFSM templates and versions (Step 17).

    - `id TEXT PRIMARY KEY`
    - `name TEXT NOT NULL`
    - `platform TEXT NOT NULL`
    - `command TEXT NOT NULL`
    - `scope TEXT NOT NULL`
    - `scope_id TEXT NOT NULL`
    - `current_version INTEGER NOT NULL DEFAULT 1`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (platform, name, scope, scope_id)`

#### `textfsm_template_versions` (v19) — TextFSM templates and versions (Step 17).

    - `id TEXT PRIMARY KEY`
    - `template_id TEXT NOT NULL`
    - `version INTEGER NOT NULL`
    - `platform TEXT NOT NULL`
    - `command TEXT NOT NULL`
    - `scope TEXT NOT NULL`
    - `scope_id TEXT NOT NULL`
    - `body TEXT NOT NULL`
    - `body_sha256 TEXT NOT NULL`
    - `source TEXT NOT NULL DEFAULT ''`
    - `base_builtin_version INTEGER`
    - `stale_flag INTEGER NOT NULL DEFAULT 0`
    - `status TEXT NOT NULL DEFAULT 'draft'`
    - `created_by TEXT NOT NULL`
    - `created_at TEXT NOT NULL`
    - `UNIQUE (template_id, version)`

#### `check_command_allowlist` (v19) — Pre/post checks: packs, versions, runs, results, snapshots, command allowlist (Step 17).

    - `platform TEXT NOT NULL`
    - `command TEXT NOT NULL`
    - `PRIMARY KEY (platform, command)`

#### `schema_migrations` (runner-owned, no version) — Migration ledger.

    - `version INTEGER PRIMARY KEY`
    - `description TEXT NOT NULL`
    - `checksum TEXT NOT NULL`
    - `applied_at TEXT NOT NULL`

#### `search_documents_fts` (v8, FTS5 virtual table) — Full-text index over `search_documents`: columns `title`, `body`, `record_type UNINDEXED`, `status UNINDEXED`, `assignee UNINDEXED`, `owner UNINDEXED`, `category UNINDEXED`; `tokenize = 'unicode61 remove_diacritics 2'`, `prefix = '2 3 4'`.

**Alters folded into the v22 schema (columns added after table creation).** `itsm_outbox`: `source`, `workspace`, `schema_id` (v7), `trace_id`, `idempotency_key`, `data_classification` (v17, all nullable). `itsm_sla_policies`, `itsm_sla_calendars`: `updated_by` (v5). `itsm_request_tasks`: `skipped_reason` (v6). `users`: `must_change_password` (v15). `security_events`: `acknowledged_by`, `acknowledged_at` (v15). `itsm_changes`: `check_pack_id`, `check_pack_version`, `check_parameters_json`, `check_baseline_snapshot_id`, `check_pre_verdict`, `check_pre_run_id` (v19). `device_credentials`: `superseded_by`, `revoked_at`, `superseded_at` (v20). `relay_jobs`: `credential_id` (v20, nullable, no backfill). `relays`: `capabilities_json` (v21, nullable).

---

# Part B — RBAC permissions (54)

## The permission list

Source of truth: `ALL_PERMISSIONS` in `rust/src/engine.rs:34-100`. Count verified programmatically: **54 string literals, no duplicates** (52 before W6 added `workflow:recover`; 53 before #35 added `update:admin`). The list is a flat string set — there is no hierarchy, wildcard, or namespacing rule in code; a permission is granted iff its exact string appears in the caller's role grants. Grouping below (AAA / ITSM / events / workflow / search / integration / intelligence / relay / checks) follows the naming prefixes and the step that introduced each permission; the groups are editorial, not a code construct.

| # | Permission | Admin | Operator | Read-Only | Approver | Meaning |
|---|---|---|---|---|---|---|
| 1 | `aaa.intent:read` | ● | ● | ● | ● | Read AAA intents and AAA state (list/get). Also the read fallback in several `require_any` list endpoints. |
| 2 | `aaa.intent:write` | ● | ● | — | — | Create/update AAA policies (intents). |
| 3 | `aaa.apply:request` | ● | ● | — | — | Request an AAA apply (submit an intent for approval/execution). |
| 4 | `change:approve` | ● | — | — | ● | Decide a Phase C AAA approval request (approve/reject). DISTINCT from `itsm.change:approve` (see Discrepancies |
| 5 | `device:backup:read` | ● | ● | ● | ● | Read device backups |
| 6 | `audit:read` | ● | — | ● | ● | Read the audit trail / audit events. |
| 7 | `user:admin` | ● | — | — | — | Administer users (create/update/delete/suspend, admin password & MFA reset, list). |
| 8 | `role:admin` | ● | — | — | — | Administer roles (create/update/delete, list). |
| 9 | `secret:reference:read` | ● | — | — | — | Read secret references (metadata/reference — not secret values). |
| 10 | `secret:reference:manage` | ● | — | — | — | Create/update/rotate secret references. |
| 11 | `session:revoke` | ● | — | — | — | Revoke sessions (all sessions of a user, or any session). A user revoking their OWN session does not need it ( |
| 12 | `policy:admin` | ● | — | — | — | Administer auth/AAA policy (incl. `policies.setAuth`). |
| 13 | `service:admin` | ● | — | — | — | Administer services, AAA clients and server groups. |
| 14 | `itsm.incident:read` | ● | ● | ● | — | Read incidents. |
| 15 | `itsm.incident:write` | ● | ● | — | — | Create/update incidents; an assignee must hold it (itsm.rs:953 refuses assigning to a user who does not hold i |
| 16 | `itsm.custom-fields:manage` | ● | — | — | — | Manage custom-field definitions (create/update/deprecate). |
| 17 | `itsm.record:delete` | ● | — | — | — | Hard-delete ITSM records. Admin-only in practice (no other role holds it). |
| 18 | `itsm.change:read` | ● | ● | ● | ● | Read changes. |
| 19 | `itsm.change:write` | ● | ● | — | — | Create/update/schedule changes. |
| 20 | `itsm.change:approve` | ● | — | — | ● | Approve a change (approval step). DISTINCT from AAA `change:approve`. |
| 21 | `itsm.change:execute` | ● | ● | — | — | Execute a change (run / apply). Subject to SoD R2 (approver ≠ executor for high-risk changes). |
| 22 | `itsm.change:verify` | ● | ● | — | — | Verify an executed change. Subject to SoD R3 (executor ≠ verifier). |
| 23 | `itsm.problem:read` | ● | ● | ● | — | Read problems. |
| 24 | `itsm.problem:write` | ● | ● | — | — | Create/update problems. |
| 25 | `itsm.request:read` | ● | ● | ● | ● | Read service requests. |
| 26 | `itsm.request:write` | ● | ● | — | — | Create/update service requests. |
| 27 | `itsm.cmdb:read` | ● | ● | ● | — | Read CMDB CIs and relationships. |
| 28 | `itsm.cmdb:write` | ● | ● | — | — | Create/update CMDB CIs and relationships. |
| 29 | `itsm.catalog:read` | ● | ● | ● | — | Read service-catalog items. |
| 30 | `itsm.catalog:write` | ● | — | — | — | Create/update service-catalog items. Admin-only in practice. |
| 31 | `itsm.sla:read` | ● | ● | ● | — | Read SLA policies, calendars and evaluations. |
| 32 | `itsm.sla:manage` | ● | — | — | — | Manage SLA policies and calendars. Admin-only in practice. |
| 33 | `itsm.knowledge:read` | ● | ● | ● | ● | Read knowledge articles. |
| 34 | `itsm.knowledge:write` | ● | ● | — | — | Create/update knowledge articles. |
| 35 | `itsm.approval:decide` | ● | — | — | ● | Decide a shared ITSM approval (any record type). Subject to SoD R1 (requester ≠ approver). |
| 36 | `events:read` | ● | ● | ● | ● | Read events, event schemas and deliveries. |
| 37 | `events:manage` | ● | — | — | — | Manage events / ECA rules / Kafka configuration. Admin-only in practice. |
| 38 | `workflow:read` | ● | ● | ● | — | Read workflow definitions, instances, steps and signals. |
| 39 | `workflow:manage` | ● | — | — | — | Create/update/enable/disable workflow definitions. Admin-only in practice. |
| 40 | `workflow:signal` | ● | ● | — | — | Send a signal to a waiting workflow instance. |
| 41 | `search:admin` | ● | — | — | — | Administer search (rebuild, reconcile, provider and mapping management). |
| 42 | `integration:admin` | ● | — | — | — | Administer integration instances and credentials. Admin-only in practice. |
| 43 | `itsm.sync:manage` | ● | ● | — | — | Configure/run synchronisation, resolve sync conflicts. |
| 44 | `intel:admin` | ● | — | — | — | Administer intelligence providers, use cases and models. Admin-only in practice. |
| 45 | `relay:read` | ● | ● | ● | — | Read relay groups, nodes, jobs and evidence metadata. |
| 46 | `relay:manage` | ● | — | — | — | Manage relay groups, nodes and jobs; also covers `relay.device.rotateCredential` (v20: no separate permission) |
| 47 | `relay:submit` | ● | — | — | — | Submit relay jobs. Admin-only in practice (note: `system:workflow` submits jobs via its own actor identity, no |
| 48 | `relay:hostkey_trust` | ● | — | — | — | Trust / rotate relay host keys. Admin-only in practice. |
| 49 | `relay:evidence_read` | ● | — | — | — | Read relay evidence. Admin-only in practice |
| 50 | `checks:read` | ● | ● | ● | — | Read check packs, check runs and TextFSM templates. |
| 51 | `checks:manage` | ● | ● | — | — | Manage check packs (drafts, `pack.test`, precheck runs vs lab CI). Publish stays Admin-only. |
| 52 | `checks:publish` | ● | — | — | — | Publish / retire check packs. Admin-only in practice. |
| 53 | `workflow:recover` | ● | — | — | — | Run the workflow recovery pass on demand (Admin on-demand path). Admin-only. The maintenance tick does not use this permission (per-launch token, actor `system:maintenance`). |
| 54 | `update:admin` | ● | — | — | — | Staged self-update (`update.*`, issue #35). Admin-only. The Electron-main supervisor does not use this permission (per-launch token, actor `system:update`). |

Role totals (counted from `BUILTIN_ROLES`, engine.rs:102): Admin **54** (all — `ALL_PERMISSIONS` by reference), Network Engineer-Operator **27**, Read-Only **15**, Approver **10**. Full per-permission meanings and enforcement sites follow.

### 1. `aaa.intent:read`

- **Held by:** Admin, Operator, Read-Only, Approver.
- **Meaning:** Read AAA intents and AAA state (list/get). Also the read fallback in several `require_any` list endpoints.
- **Enforced at:** handlers.rs:782, 790 (`aaa.*` list/read); handlers.rs:707/742/774/817/826/830/834 as the `require_any` alternative to the matching `*:admin` permission; search.rs `can_read` fallback for `user`/`device`/`role`.

### 2. `aaa.intent:write`

- **Held by:** Admin, Operator.
- **Meaning:** Create/update AAA policies (intents).
- **Enforced at:** handlers.rs:3199 (`aaa.policies.create`), 3232 (`aaa.policies.update`). Also on the `system:workflow` NEVER list (workflow.rs:162) — the workflow actor must never perform it.

### 3. `aaa.apply:request`

- **Held by:** Admin, Operator.
- **Meaning:** Request an AAA apply (submit an intent for approval/execution).
- **Enforced at:** handlers.rs:3356 (`aaa.approvals.request`). Also on the `system:workflow` NEVER list (workflow.rs:161). Referenced in itsm.rs:8771.

### 4. `change:approve`

- **Held by:** Admin, Approver.
- **Meaning:** Decide a Phase C AAA approval request (approve/reject). DISTINCT from `itsm.change:approve` (see Discrepancies D4 in the matrix doc's OPEN-6).
- **Enforced at:** handlers.rs:3387 (`aaa.approvals.decide`) plus the no-self-approval check at handlers.rs:3406-3420.

### 5. `device:backup:read`

- **Held by:** Admin, Operator, Read-Only, Approver.
- **Meaning:** Read device backups. NOTE: no `require_session(..., "device:backup:read")` or `ctx.has("device:backup:read")` call site was found anywhere in `rust/src/` — the permission exists only in `ALL_PERMISSIONS` and the role grants. How (or whether) backup reads are gated could not be established from the code; see 'Not documented'.
- **Enforced at:** No enforcement call site found in rust/src (only engine.rs:36, 100, 135, 158 — definition and role grants).

### 6. `audit:read`

- **Held by:** Admin, Read-Only, Approver.
- **Meaning:** Read the audit trail / audit events.
- **Enforced at:** handlers.rs:759, 763, 826, 830, 834 (audit list/get endpoints, as `require_session` or the `require_any` alternative to `aaa.intent:read`). Search indexes audit rows only for holders of this permission (search.rs:143).

### 7. `user:admin`

- **Held by:** Admin.
- **Meaning:** Administer users (create/update/delete/suspend, admin password & MFA reset, list).
- **Enforced at:** handlers.rs:718 (users.list, via `require_any` with `aaa.intent:read`), 2191 (`auth.adminResetPassword`), 2258 (`auth.adminResetMfa`), 2307 (`users.create`), 2373 (`users.update`), 2538 (`users.setStatus` path), 2599 (`users.delete`).

### 8. `role:admin`

- **Held by:** Admin.
- **Meaning:** Administer roles (create/update/delete, list).
- **Enforced at:** handlers.rs:742 (roles.list, via `require_any` with `aaa.intent:read`), 2681 (`roles.create`), 2737 (`roles.update`), 2825 (`roles.delete`).

### 9. `secret:reference:read`

- **Held by:** Admin.
- **Meaning:** Read secret references (metadata/reference — not secret values).
- **Enforced at:** handlers.rs:841. Search gates the `secret` record type on it (search.rs `read_permission`). Also on the `system:workflow` NEVER list (workflow.rs:160).

### 10. `secret:reference:manage`

- **Held by:** Admin.
- **Meaning:** Create/update/rotate secret references.
- **Enforced at:** handlers.rs:4292, 4333, 4380. Also on the `system:workflow` NEVER list (workflow.rs:160).

### 11. `session:revoke`

- **Held by:** Admin.
- **Meaning:** Revoke sessions (all sessions of a user, or any session). A user revoking their OWN session does not need it (handlers.rs:2949: `if !own && !ctx.has("session:revoke")`).
- **Enforced at:** handlers.rs:2949 (`sessions.revoke`), 2987 (`sessions.revokeAll`); 751 (`sessions.list` via `require_any` with `user:admin`).

### 12. `policy:admin`

- **Held by:** Admin.
- **Meaning:** Administer auth/AAA policy (incl. `policies.setAuth`).
- **Enforced at:** handlers.rs:774, 854, 3095 (`policies.setAuth`).

### 13. `service:admin`

- **Held by:** Admin.
- **Meaning:** Administer services, AAA clients and server groups.
- **Enforced at:** handlers.rs:817, 3451-3531 (`aaa.*.listClients` and related service endpoints, via `require_any` with `aaa.intent:read` in places). Search gates the `device` record type on `service:admin` or `aaa.intent:read` (search.rs `can_read`).

### 14. `itsm.incident:read`

- **Held by:** Admin, Operator, Read-Only.
- **Meaning:** Read incidents.
- **Enforced at:** itsm.rs:1304 (`itsm.incident.get`), 1314 (`itsm.incident.list`), 1412, 1452 (search/list paths). `record_permissions` in itsm_step9.rs:214 and search.rs `read_permission` map the `incident` record type to it.

### 15. `itsm.incident:write`

- **Held by:** Admin, Operator.
- **Meaning:** Create/update incidents; an assignee must hold it (itsm.rs:953 refuses assigning to a user who does not hold it).
- **Enforced at:** itsm.rs:1496 (`itsm.incident.create`), 1677 (`itsm.incident.update`), 2495 (shared write helper).

### 16. `itsm.custom-fields:manage`

- **Held by:** Admin.
- **Meaning:** Manage custom-field definitions (create/update/deprecate).
- **Enforced at:** itsm.rs:4010-4032, 4196, 4332.

### 17. `itsm.record:delete`

- **Held by:** Admin.
- **Meaning:** Hard-delete ITSM records. Admin-only in practice (no other role holds it).
- **Enforced at:** itsm.rs:3352 (`itsm.incident.delete`). itsm.rs:11311 comment: 'Operator cannot delete (needs itsm.record:delete, Admin-only)'.

### 18. `itsm.change:read`

- **Held by:** Admin, Operator, Read-Only, Approver.
- **Meaning:** Read changes.
- **Enforced at:** itsm.rs `PERM_CHANGE_READ` (itsm.rs:4602); required by change read methods. `system:workflow` holds it (workflow.rs `WORKFLOW_PERMISSIONS`).

### 19. `itsm.change:write`

- **Held by:** Admin, Operator.
- **Meaning:** Create/update/schedule changes.
- **Enforced at:** itsm.rs `PERM_CHANGE_WRITE` (itsm.rs:4603). `system:workflow` holds it (workflow.rs `WORKFLOW_PERMISSIONS`); workflow.rs:116, 3506.

### 20. `itsm.change:approve`

- **Held by:** Admin, Approver.
- **Meaning:** Approve a change (approval step). DISTINCT from AAA `change:approve`.
- **Enforced at:** itsm.rs `PERM_CHANGE_APPROVE` (itsm.rs:4604); workflow.rs:3503 (referenced by the NEVER-list enforcement — the workflow actor must never approve).

### 21. `itsm.change:execute`

- **Held by:** Admin, Operator.
- **Meaning:** Execute a change (run / apply). Subject to SoD R2 (approver ≠ executor for high-risk changes).
- **Enforced at:** itsm.rs `PERM_CHANGE_EXECUTE` (itsm.rs:4605); SoD R2 gate at itsm.rs:8982-8985; relay.rs:3962. On the `system:workflow` NEVER list.

### 22. `itsm.change:verify`

- **Held by:** Admin, Operator.
- **Meaning:** Verify an executed change. Subject to SoD R3 (executor ≠ verifier).
- **Enforced at:** itsm.rs `PERM_CHANGE_VERIFY` (itsm.rs:4606); SoD R3 gate at itsm.rs:9744-9747. On the `system:workflow` NEVER list.

### 23. `itsm.problem:read`

- **Held by:** Admin, Operator, Read-Only.
- **Meaning:** Read problems.
- **Enforced at:** itsm.rs `PERM_PROBLEM_READ` (itsm.rs:188); itsm_step9.rs:216.

### 24. `itsm.problem:write`

- **Held by:** Admin, Operator.
- **Meaning:** Create/update problems.
- **Enforced at:** itsm.rs `PERM_PROBLEM_WRITE` (itsm.rs:189); itsm_step9.rs:216.

### 25. `itsm.request:read`

- **Held by:** Admin, Operator, Read-Only, Approver.
- **Meaning:** Read service requests.
- **Enforced at:** itsm.rs `PERM_REQUEST_READ` (itsm.rs:190); itsm_step9.rs:217.

### 26. `itsm.request:write`

- **Held by:** Admin, Operator.
- **Meaning:** Create/update service requests.
- **Enforced at:** itsm.rs `PERM_REQUEST_WRITE` (itsm.rs:191); itsm_step9.rs:217.

### 27. `itsm.cmdb:read`

- **Held by:** Admin, Operator, Read-Only.
- **Meaning:** Read CMDB CIs and relationships.
- **Enforced at:** itsm.rs `PERM_CMDB_READ` (itsm.rs:192).

### 28. `itsm.cmdb:write`

- **Held by:** Admin, Operator.
- **Meaning:** Create/update CMDB CIs and relationships.
- **Enforced at:** itsm.rs `PERM_CMDB_WRITE` (itsm.rs:193).

### 29. `itsm.catalog:read`

- **Held by:** Admin, Operator, Read-Only.
- **Meaning:** Read service-catalog items.
- **Enforced at:** itsm.rs `PERM_CATALOG_READ` (itsm.rs:194).

### 30. `itsm.catalog:write`

- **Held by:** Admin.
- **Meaning:** Create/update service-catalog items. Admin-only in practice.
- **Enforced at:** itsm.rs `PERM_CATALOG_WRITE` (itsm.rs:195).

### 31. `itsm.sla:read`

- **Held by:** Admin, Operator, Read-Only.
- **Meaning:** Read SLA policies, calendars and evaluations.
- **Enforced at:** itsm.rs `PERM_SLA_READ` (itsm.rs:196). `system:workflow` holds it (workflow.rs:116, 3507).

### 32. `itsm.sla:manage`

- **Held by:** Admin.
- **Meaning:** Manage SLA policies and calendars. Admin-only in practice.
- **Enforced at:** itsm.rs `PERM_SLA_MANAGE` (itsm.rs:197).

### 33. `itsm.knowledge:read`

- **Held by:** Admin, Operator, Read-Only, Approver.
- **Meaning:** Read knowledge articles.
- **Enforced at:** itsm.rs `PERM_KNOWLEDGE_READ` (itsm.rs:198); itsm_step9.rs:218.

### 34. `itsm.knowledge:write`

- **Held by:** Admin, Operator.
- **Meaning:** Create/update knowledge articles.
- **Enforced at:** itsm.rs `PERM_KNOWLEDGE_WRITE` (itsm.rs:199); itsm_step9.rs:218.

### 35. `itsm.approval:decide`

- **Held by:** Admin, Approver.
- **Meaning:** Decide a shared ITSM approval (any record type). Subject to SoD R1 (requester ≠ approver).
- **Enforced at:** itsm.rs `PERM_APPROVAL_DECIDE` (itsm.rs:200); SoD R1 decision-time check at itsm.rs:8248.

### 36. `events:read`

- **Held by:** Admin, Operator, Read-Only, Approver.
- **Meaning:** Read events, event schemas and deliveries.
- **Enforced at:** events.rs `PERM_EVENTS_READ` (events.rs:54). All four built-in roles hold it (Operator/Read-Only/Approver hold `events:read` only in the events family).

### 37. `events:manage`

- **Held by:** Admin.
- **Meaning:** Manage events / ECA rules / Kafka configuration. Admin-only in practice.
- **Enforced at:** events.rs `PERM_EVENTS_MANAGE` (events.rs:55).

### 38. `workflow:read`

- **Held by:** Admin, Operator, Read-Only.
- **Meaning:** Read workflow definitions, instances, steps and signals.
- **Enforced at:** workflow.rs `PERM_WORKFLOW_READ` (workflow.rs:95). Seeded by migration v16.

### 39. `workflow:manage`

- **Held by:** Admin.
- **Meaning:** Create/update/enable/disable workflow definitions. Admin-only in practice.
- **Enforced at:** workflow.rs `PERM_WORKFLOW_MANAGE` (workflow.rs:96). Seeded by migration v16.

### 40. `workflow:signal`

- **Held by:** Admin, Operator.
- **Meaning:** Send a signal to a waiting workflow instance.
- **Enforced at:** workflow.rs `PERM_WORKFLOW_SIGNAL` (workflow.rs:97). Seeded by migration v16; held by Admin and Operator.

### 41. `search:admin`

- **Held by:** Admin.
- **Meaning:** Administer search (rebuild, reconcile, provider and mapping management).
- **Enforced at:** search.rs `PERM_SEARCH_ADMIN` (search.rs:80); enforced at search.rs:138, 3005, 3395, 3557.

### 42. `integration:admin`

- **Held by:** Admin.
- **Meaning:** Administer integration instances and credentials. Admin-only in practice.
- **Enforced at:** itsm_step7.rs `PERM_INTEGRATION_ADMIN` (itsm_step7.rs:87).

### 43. `itsm.sync:manage`

- **Held by:** Admin, Operator.
- **Meaning:** Configure/run synchronisation, resolve sync conflicts.
- **Enforced at:** itsm_step7.rs `PERM_SYNC_MANAGE` (itsm_step7.rs:88). Held by Admin and Operator.

### 44. `intel:admin`

- **Held by:** Admin.
- **Meaning:** Administer intelligence providers, use cases and models. Admin-only in practice.
- **Enforced at:** itsm_step9.rs `PERM_INTEL_ADMIN` (itsm_step9.rs:123).

### 45. `relay:read`

- **Held by:** Admin, Operator, Read-Only.
- **Meaning:** Read relay groups, nodes, jobs and evidence metadata.
- **Enforced at:** relay.rs `PERM_RELAY_READ` (relay.rs:79). Seeded by migration v18.

### 46. `relay:manage`

- **Held by:** Admin.
- **Meaning:** Manage relay groups, nodes and jobs; also covers `relay.device.rotateCredential` (v20: no separate permission). Admin-only in practice.
- **Enforced at:** relay.rs `PERM_RELAY_MANAGE` (relay.rs:80). Seeded by migration v18.

### 47. `relay:submit`

- **Held by:** Admin.
- **Meaning:** Submit relay jobs. Admin-only in practice (note: `system:workflow` submits jobs via its own actor identity, not this permission — see workflow.rs `SUPPORTED_ACTION_TYPES`).
- **Enforced at:** relay.rs `PERM_RELAY_SUBMIT` (relay.rs:81). Seeded by migration v18.

### 48. `relay:hostkey_trust`

- **Held by:** Admin.
- **Meaning:** Trust / rotate relay host keys. Admin-only in practice.
- **Enforced at:** relay.rs `PERM_RELAY_HOSTKEY_TRUST` (relay.rs:82). Seeded by migration v18.

### 49. `relay:evidence_read`

- **Held by:** Admin.
- **Meaning:** Read relay evidence. Admin-only in practice. (relay.rs:5299 comments `relay.evidence.delete` as 'Admin only (`relay:evidence_read`)' — i.e. the delete path is gated on the read permission, not a separate delete permission; taken as written.)
- **Enforced at:** relay.rs `PERM_RELAY_EVIDENCE_READ` (relay.rs:83). Seeded by migration v18.

### 50. `checks:read`

- **Held by:** Admin, Operator, Read-Only.
- **Meaning:** Read check packs, check runs and TextFSM templates.
- **Enforced at:** checks.rs `PERM_CHECKS_READ` (checks.rs:86). Seeded by migration v19; search gates `check_pack`/`check_run`/`textfsm_template` record types on it (search.rs:147).

### 51. `checks:manage`

- **Held by:** Admin, Operator.
- **Meaning:** Manage check packs (drafts, `pack.test`, precheck runs vs lab CI). Publish stays Admin-only.
- **Enforced at:** checks.rs `PERM_CHECKS_MANAGE` (checks.rs:87). Seeded by migration v19; held by Admin and Operator.

### 52. `checks:publish`

- **Held by:** Admin.
- **Meaning:** Publish / retire check packs. Admin-only in practice.
- **Enforced at:** checks.rs `PERM_CHECKS_PUBLISH` (checks.rs:88). Seeded by migration v19.

### 53. `workflow:recover`

- **Held by:** Admin.
- **Meaning:** Run the workflow recovery pass (`workflow.recover`) on demand. Admin-only. The maintenance tick does not use this permission — it authenticates with the per-launch token (OD-18) as actor `system:maintenance`.
- **Enforced at:** workflow.rs `PERM_WORKFLOW_RECOVER` (`workflow::recover`). Added in Automation Studio Phase 2 W6.

### 54. `update:admin`

- **Held by:** Admin.
- **Meaning:** Staged self-update (`update.*` methods, issue #35). Admin-only. The Electron-main update supervisor authenticates with the per-launch maintenance token as actor `system:update`, not with this permission.
- **Enforced at:** handlers.rs `update.*` dispatch arms / update.rs. Added in #35 (migration v27 grant).

## Built-in roles

Source: `BUILTIN_ROLES` in `rust/src/engine.rs:102` — `(name, permissions, description)` tuples. There are exactly **4 built-in roles**. Custom roles can be created at runtime (`roles.create`, `role:admin`), but built-in roles are engine-owned: their permission sets live in code, not in configuration.

### Admin (54 permissions)

> Full administration of Molecule AAA.

`aaa.intent:read`, `aaa.intent:write`, `aaa.apply:request`, `change:approve`, `device:backup:read`, `audit:read`, `user:admin`, `role:admin`, `secret:reference:read`, `secret:reference:manage`, `session:revoke`, `policy:admin`, `service:admin`, `itsm.incident:read`, `itsm.incident:write`, `itsm.custom-fields:manage`, `itsm.record:delete`, `itsm.change:read`, `itsm.change:write`, `itsm.change:approve`, `itsm.change:execute`, `itsm.change:verify`, `itsm.problem:read`, `itsm.problem:write`, `itsm.request:read`, `itsm.request:write`, `itsm.cmdb:read`, `itsm.cmdb:write`, `itsm.catalog:read`, `itsm.catalog:write`, `itsm.sla:read`, `itsm.sla:manage`, `itsm.knowledge:read`, `itsm.knowledge:write`, `itsm.approval:decide`, `events:read`, `events:manage`, `workflow:read`, `workflow:manage`, `workflow:signal`, `workflow:recover`, `update:admin`, `search:admin`, `integration:admin`, `itsm.sync:manage`, `intel:admin`, `relay:read`, `relay:manage`, `relay:submit`, `relay:hostkey_trust`, `relay:evidence_read`, `checks:read`, `checks:manage`, `checks:publish`

### Network Engineer-Operator (27 permissions)

> Builds and requests network changes; no user/role administration, no self-approval. Writes ITSM incidents (D-01) and changes (Step 3: read/write/execute/verify, NOT approve). Step 4 decision (matrix OPEN-2 option (a)): also writes problems, requests, CIs, and knowledge, and reads the catalog and SLA policies; catalog write and SLA management stay Admin-only. Step 7 decision: holds `itsm.sync:manage` but NOT `integration:admin`. Step 17 (§10): reads + manages checks (drafts, `pack.test`, precheck runs vs lab CI); publish stays Admin-only.

`aaa.intent:read`, `aaa.intent:write`, `aaa.apply:request`, `device:backup:read`, `itsm.incident:read`, `itsm.incident:write`, `itsm.change:read`, `itsm.change:write`, `itsm.change:execute`, `itsm.change:verify`, `itsm.problem:read`, `itsm.problem:write`, `itsm.request:read`, `itsm.request:write`, `itsm.cmdb:read`, `itsm.cmdb:write`, `itsm.catalog:read`, `itsm.sla:read`, `itsm.knowledge:read`, `itsm.knowledge:write`, `itsm.sync:manage`, `events:read`, `workflow:read`, `workflow:signal`, `relay:read`, `checks:read`, `checks:manage`

### Read-Only (15 permissions)

> Read-only access to intents, audit, backups, and ITSM incidents, changes, problems, requests, CMDB, catalog, SLA policies, and knowledge (D-01; Step 4 reads added). Step 17 (§10): reads checks.

`aaa.intent:read`, `audit:read`, `device:backup:read`, `itsm.incident:read`, `itsm.change:read`, `itsm.problem:read`, `itsm.request:read`, `itsm.cmdb:read`, `itsm.catalog:read`, `itsm.sla:read`, `itsm.knowledge:read`, `events:read`, `workflow:read`, `relay:read`, `checks:read`

### Approver (10 permissions)

> Approves requested changes; cannot approve own requests. Holds `itsm.change:approve` plus `itsm.change:read` as a necessary companion (matrix Step 3 decision); `change:approve` (AAA) and `itsm.change:approve` are DISTINCT permissions (matrix OPEN-6). Step 4 decision: holds `itsm.approval:decide` plus `itsm.request:read` and `itsm.knowledge:read` as necessary companions. Holds no `itsm.incident:read` (matrix OPEN-8, still open).

`change:approve`, `aaa.intent:read`, `audit:read`, `device:backup:read`, `itsm.change:approve`, `itsm.change:read`, `itsm.approval:decide`, `itsm.request:read`, `itsm.knowledge:read`, `events:read`

### The Admin permission set

**Yes — Admin holds all 52.** Verified: the Admin entry in `BUILTIN_ROLES` is `ALL_PERMISSIONS` by reference (engine.rs:90-92, `("Admin", ALL_PERMISSIONS, "Full administration of Molecule AAA.")`), and `set(Admin grants) == set(ALL_PERMISSIONS)` was checked programmatically. There is no permission outside `ALL_PERMISSIONS` that Admin lacks, and no separate 'super-admin' flag — Admin is exactly the union of the 52. (Note the description string still says 'Full administration of Molecule AAA' — a Phase C wording — while the set now spans ITSM, Relay, workflow, checks, search, integration and intelligence.)

## How permissions are stored and seeded

- **Storage.** `roles(name TEXT PRIMARY KEY, display_name, builtin INTEGER, description)` and `role_permissions(role, permission, PRIMARY KEY (role, permission))` (v1). A user's roles live as JSON in `users.roles_json`; permissions are *not* stored on the user — they are resolved from roles at login/session time.
- **Seeding at startup.** `Engine::open` re-seeds built-in roles idempotently at **every** startup (engine.rs:348-360): `INSERT OR IGNORE INTO roles(name, display_name, builtin, description)` with `builtin=1`, then `INSERT OR IGNORE INTO role_permissions` for each permission in `BUILTIN_ROLES`. Consequence: a code change to `BUILTIN_ROLES` propagates to an existing database on next startup without a migration. Migrations v16/v18/v19 *also* insert the new grants (`workflow:*`, `relay:*`, `checks:*`) via `INSERT OR IGNORE INTO role_permissions` — belt-and-braces for databases whose roles table predates the startup re-seed behaviour; the two mechanisms agree.
- **Validation.** `validate_permissions` (handlers.rs:2673-2679) rejects any permission string not in `ALL_PERMISSIONS` with `Unknown permission: <p>` when a role is created/updated. Custom roles can therefore hold any subset of the 52, but cannot invent a permission.
- **Built-in role protection.** `roles.update` refuses permission changes on built-in roles (`Built-in roles cannot have their permissions changed`, handlers.rs:2753-2759); `roles.delete` refuses to delete a built-in role (handlers.rs:2825-2845, both by `BUILTIN_ROLES` name match and by the `builtin` flag), and refuses to delete a custom role assigned to any user (`Role is assigned to N user(s) and cannot be deleted`). Built-in role *descriptions* can be updated; their permission sets cannot — changing them is a code change to `BUILTIN_ROLES` (+ the re-seed picks it up).
- **Read-back.** `all_permissions_map` (engine.rs:975-990) returns `HashMap<role, sorted Vec<permission>>` from a `SELECT role, permission FROM role_permissions`; `permissions_for_roles` (engine.rs:678-695) unions and sorts the permissions of a list of roles (deduplicated).

## How permissions are checked

### 1. Dispatch — `handlers.rs:628`

`pub fn dispatch(engine, method, params)` is a single `match method` over JSON-RPC method names. There is **no central permission table at the dispatcher**: each method arm calls `engine.require_session(params, method, <required>)` (or `require_any`) as its first step, with the required permission as a literal (or a `PERM_*` constant imported from the owning module). Methods that any authenticated user may call pass `None` as the required permission (session validity only).

### 2. Session + permission gate — `Engine::require_session` / `require_any` (engine.rs:~820-915)

`require_session(params, method, required: Option<&str>) -> Result<SessionCtx, ApiError>`:

1. Validates the session (token, expiry, idle/absolute timeouts) and refreshes `last_activity_at`.
2. Loads the user; a non-`active` user gets `AccountDisabled` (`Account is not active`).
3. Step 13 gate: a user flagged `must_change_password` may do exactly two things with an existing session — `auth.changePassword` or `auth.logout`. Every other call fails with `PASSWORD_CHANGE_REQUIRED` (a *new* login with the flag set never creates a usable session at all).
4. Resolves permissions with `permissions_for_roles(&user.roles)` and builds a `SessionCtx { id, username, roles, permissions, mfa_verified }`.
5. If `required` is `Some(perm)` and `!ctx.has(perm)`, records the denial (`record_denial`: an `access_decisions` row with decision `denied` + an audit row) and returns `ApiError::denied("Missing permission: <perm>")`.

`SessionCtx::has(permission)` (engine.rs:275-277) is an exact string equality check over the resolved permission list — no wildcards, no prefix matching.

`require_any(params, method, perms: &[&str])` (engine.rs:887-910): the caller needs **at least one** of the listed permissions. Used for list/read endpoints that two audiences may call, e.g. `users.list` (`user:admin` **or** `aaa.intent:read`, handlers.rs:707), `roles.list` (`role:admin` or `aaa.intent:read`, :742), `sessions.list` (`session:revoke` or `user:admin`, :751), `policies.*` (`policy:admin` or `aaa.intent:read`, :774), `aaa.*.listClients` (`service:admin` or `aaa.intent:read`, :817), audit reads (`audit:read` or `aaa.intent:read`, :826/830/834). On failure it records the denial and returns `Missing permission: one of <a, b>`.

### 3. Per-module enforcement

- **AAA / users / roles / sessions / policies / services** — directly in `handlers.rs` via `require_session`/`require_any` (see the per-permission 'Enforced at' list).
- **ITSM records** — in `rust/src/itsm.rs`, via `require_session(params, method, Some(PERM_*))` at the top of each handler (e.g. `itsm.incident.get`/:1304, `create`/:1496, `update`/:1677, `delete`/:3352 with `PERM_RECORD_DELETE`), using the module constants `PERM_INCIDENT_READ/WRITE`, `PERM_PROBLEM_*`, `PERM_REQUEST_*`, `PERM_CMDB_*`, `PERM_CATALOG_*`, `PERM_SLA_*`, `PERM_KNOWLEDGE_*`, `PERM_APPROVAL_DECIDE`, `PERM_CUSTOM_FIELDS_MANAGE`, `PERM_RECORD_DELETE` (itsm.rs:184-202) and `PERM_CHANGE_*` (itsm.rs:4602-4606). Additional *data* checks sit beside the permission gate, e.g. an incident assignee must hold `itsm.incident:write` (itsm.rs:953).
- **Events** — `events.rs:54-55` (`PERM_EVENTS_READ`/`PERM_EVENTS_MANAGE`); `users_with_permission(engine, perm)` (itsm.rs:4885) resolves holders for notification/approval addressing.
- **Workflow** — `workflow.rs:95-97` (`PERM_WORKFLOW_READ/MANAGE/SIGNAL`); enforced in `workflow.rs` handler functions (e.g. :2541-3230). The workflow *actor* `system:workflow` is a separate identity (no session/password/TOTP) with a **fixed** permission set `WORKFLOW_PERMISSIONS = ["itsm.change:read", "itsm.change:write", "itsm.sla:read"]` (workflow.rs:118-126) — it can request approvals, schedule changes, check conflicts and evaluate SLA, but holds no execute/approve/verify, no `aaa.*` write and no secret permission.
- **Search** — `search.rs:80` (`PERM_SEARCH_ADMIN`); `read_permission(record_type)` / `can_read(ctx, record_type)` (search.rs:135-165) map each searchable record type to the permission that gates reading it (`incident` → `itsm.incident:read`, …, `audit` → `audit:read`, `secret` → `secret:reference:read`, `check_pack`/`check_run`/`textfsm_template` → `checks:read`; `user` → `user:admin` or `aaa.intent:read`, `device` → `service:admin` or `aaa.intent:read`, `role` → `role:admin` or `aaa.intent:read`; unknown types are never readable). Intelligence feature extraction reuses the record's own read/write permission (`record_permissions`, itsm_step9.rs:214-222).
- **Integration / sync** — `itsm_step7.rs:87-88` (`PERM_INTEGRATION_ADMIN`, `PERM_SYNC_MANAGE`).
- **Intelligence** — `itsm_step9.rs:123` (`PERM_INTEL_ADMIN`).
- **Relay** — `relay.rs:79-83` (`PERM_RELAY_READ/MANAGE/SUBMIT/HOSTKEY_TRUST/EVIDENCE_READ`); enforced across relay.rs handler functions (e.g. :4038-6758).
- **Checks / TextFSM** — `checks.rs:86-88` (`PERM_CHECKS_READ/MANAGE/PUBLISH`).
- **Denials are audited.** Every `require_session`/`require_any` denial writes an `access_decisions` row (`decision='denied'`, reason `missing permission …`) and an audit row via `record_denial` (engine.rs:~908-915). SoD denials are additionally audited with the rule named (see below).

## Last-admin guard

Source: `ensure_not_last_active_admin` (handlers.rs:2504-2534) and its three call sites. There is **no** 'last admin' concept in the permission list itself — it is a guard in the user-management handlers that prevents the system from being left with zero active administrators (from the code comment: otherwise the account could be left 'with nobody left to reactivate the account — and no recovery endpoint exists').

- **The check.** Load the target user; if the target is not `active` or does not hold the `Admin` role, the guard passes (nothing to protect). Otherwise count `SELECT COUNT(*) FROM users WHERE status = 'active' AND roles_json LIKE '%"Admin"%'`. If the count is `<= 1`, refuse with `ApiError::validation("Cannot <action> <username>: they are the last active administrator. Create or reactivate another administrator first.")`. Note the count is a substring match on the JSON roles array — it counts users whose `roles_json` contains `"Admin"` (this is the implementation as written).
- **Call sites (all require `user:admin` first).** (1) `users.update` — suspending/disabling via a status change (`status != 'active'`, handlers.rs:2403-2408) **and** removing the `Admin` role from the user (handlers.rs:2410-2417; the Step 13 comment notes the role-removal case was originally unguarded and was fixed as an 'A-D1-adjacent hazard'). (2) `users_set_status` / `users.suspend` / `users.disable` — any move to a non-`active` status (handlers.rs:2548-2553); a non-active move also revokes the user's sessions. (3) `users.delete` (handlers.rs:2613) — plus a separate rule that an admin cannot delete their own account (`You cannot delete your own account. Another administrator must delete it.`, handlers.rs:2601-2606).
- **What the guard does NOT cover.** It does not guard `roles.delete` (built-in roles cannot be deleted at all, so the Admin role cannot be removed that way), it does not guard demoting the last admin via a *custom* role change that keeps the `Admin` role string (not applicable — the check is on the `Admin` role itself), and it does not apply to API clients or the `system:workflow` actor (neither holds roles). Reactivating a suspended admin (status back to `active`) is not guarded — the guard only fires on the way *out* of the active-admin set.

## Separation of duties (SoD) as implemented

Source of the rules: `docs/itsm/MOLECULE_ITSM_SEPARATION_OF_DUTIES.md` (§1 rule table R1–R7). Source of the enforcement: `rust/src/itsm.rs` (change approval decision, execution gate, verification step) and `rust/src/handlers.rs` (AAA approvals). What follows states, per rule, what the **code** does; the doc's 'VERIFIED or DECIDED' labels are the doc's, not this file's.

- **R1 — Requester ≠ approver, always.** Implemented in two places. (a) ITSM change approvals: in the decision handler (itsm.rs:8248-8257), if `decider == row.requester_id` the attempt is audited (`itsm.change.approval.decide.denied`, reason `SoD R1: requester cannot approve own record`) and refused with `ApiError::denied("SoD R1: the requester cannot approve their own change")`; the decision is not recorded. Eligibility is then checked separately: the decider must be a current-step decider or a recorded delegate of one, else `You are not an eligible decider for the current approval step`. (b) AAA approvals: handlers.rs:3406-3420 — if `requested_by == ctx.username`, audit `denied` with reason `self-approval refused` and return `ApiError::denied("You cannot decide your own approval request")` (covers self-rejection too). The role descriptions in `BUILTIN_ROLES` state the same rule ('cannot approve own requests'; Operator has no approve permission at all, so R1 can only trigger for Approver/Admin).
- **R2 — Approver ≠ executor for high-risk changes only.** Implemented at the change execution gate (itsm.rs:8982-8985): an approver of a high-risk change attempting to execute it is refused with `PERMISSION_DENIED` (`SoD R2: approver cannot execute a high-risk change` / `SoD R2: an approver of this high-risk change cannot execute it`); execution is not attempted. workflow.rs:866 applies the same rule to delegation executors (`delegation executor '<x>' approved change '<y>' (SoD R2: …)`). The doc's request-time 'no eligible executor distinct from approvers' (`VALIDATION_FAILED`) check was **not** traced in this pass — see 'Not documented'.
- **R3 — Executor ≠ verifier, always.** Implemented at the verification step (itsm.rs:9744-9747): if the verifier is the executor, refused with `PERMISSION_DENIED` (`SoD R3: executor cannot verify own execution` / `SoD R3: the executor cannot verify their own execution`); verification is not recorded. The doc's fallback (single-operator deployment stays `executed-but-unverified`, never auto-verified) is a doc statement; the code path for it was not traced in this pass.
- **R4 — Approver ≠ executor for the step that approves execution.** The SoD doc itself flags this as a contradiction with the change doc (§4, 'flagged, not resolved') and folds it into R1 applied to the execution-approval step. No separate R4 code path was found; the R1 decision-time check above is the enforcement that covers it.
- **R5 — Delegation never defeats SoD.** Partially visible in code: the R1 eligibility check accepts a *recorded delegate of a current-step decider* (itsm.rs:8258-8269), and the doc requires delegation-time refusal for ineligible delegates (incl. the requester) plus a decision-time backstop. Whether the delegation-*time* refusal is implemented (and whether a delegate who *is* the requester is refused at delegation time) was **not** verified in this pass — see 'Not documented'.
- **R6 — Revocation and revalidation are SoD-neutral but audited.** Revocation/revalidation themselves do not decide a record; the fresh approval that follows is subject to R1–R5. No separate code path was traced in this pass — see 'Not documented'.
- **R7 — Quorum: deferred.** No quorum rule is in force per the doc. Whether `quorum`-type approval policies are actually non-creatable in code (the doc's requirement until R7 is commissioned) was **not** verified in this pass — see 'Not documented'.
- **Who the rules apply to.** By construction: Read-Only can never trigger them (no decide permission); Operator can trigger R2/R3 (holds execute/verify but no approve permission — R2 bites when an Operator who *approved* via a second role… in practice an Operator holding only Operator cannot approve, so R2/R3 bind Admins and users with mixed/custom roles); Approver triggers R1; Admin can trigger all of them (Admin holds every permission, so SoD — not the permission set — is the only thing stopping an Admin approving their own change).
- **`system:workflow` and SoD.** The workflow actor's NEVER list (workflow.rs:144-162) bars it from `itsm.change.approve`, `itsm.change.decideApproval`, `itsm.approval.decide`, `itsm.change.verify`, `itsm.change.recordExecution`, `itsm.change.execute`, `aaa.secrets.read`, `aaa.secrets.rotate`, `secret.read`, `secret:reference:read`, `secret:reference:manage`, `aaa.apply:request`, `aaa.intent:write` — plus, fail-closed, any `aaa.*` operation or anything naming secret material (`is_never_action_type`, workflow.rs:172-180). The NEVER list is enforced at definition-save time **and** at step-dispatch time (defense in depth — a hand-edited definition row cannot bypass the save-time check); a denied attempt is audited with the rule named (`workflow.never-list`).

---

## Discrepancies

Code vs existing docs. 'Code' is `rust/src/engine.rs`, `rust/src/handlers.rs`, `rust/src/migrations.rs` and the per-module `PERM_*` constants at HEAD `3675af7`; 'doc' is the named file. Each item says which side is stale or which side wins.

### Permission matrix doc (`docs/itsm/MOLECULE_ITSM_PERMISSION_MATRIX.md`) vs `ALL_PERMISSIONS` / `BUILTIN_ROLES`

- **D1 — The matrix doc's baseline is 13 permissions; the code has 53.** Matrix §0 ('Verified baseline') says 'the engine enforces exactly 13 permissions' with Admin holding all 13, Operator 4 (`aaa.intent:read`, `aaa.intent:write`, `aaa.apply:request`, `device:backup:read`), Read-Only 3, Approver 4. That was the Phase C baseline. The code now enforces 53 (`ALL_PERMISSIONS`, engine.rs:31-86) with Operator 27, Read-Only 15, Approver 10. The doc's §0 table is stale; the code wins. (The doc's own later sections do record the additive ITSM grants, but §0 was never updated.)
- **D2 — The matrix doc does not mention 11 of the 53 permissions at all.** A string search of the matrix doc for each of the 53 permission names finds 42 present and 11 absent: `workflow:read`, `workflow:manage`, `workflow:signal` (Step 14), `relay:read`, `relay:manage`, `relay:submit`, `relay:hostkey_trust`, `relay:evidence_read` (Step 16), `checks:read`, `checks:manage`, `checks:publish` (Step 17). The doc's newest sections cover Steps 5–12 (events, search, integration, intelligence); there is no Step 14/16/17 section. Role grants for those 11 live only in code (`BUILTIN_ROLES`, the v16/v18/v19 migration grants, and the module comments in workflow.rs:93-97, relay.rs:72-76, checks.rs:82-88). The doc is incomplete, not contradictory, for these 11.
- **D3 — `itsm.sync:manage` for Operator: doc table says OPEN, code grants it.** Matrix §2's role-assignment table marks Operator/`itsm.sync:manage` as '○ OPEN-5', while `BUILTIN_ROLES` (engine.rs:117) grants it to Operator and the Operator description (engine.rs:128) records the 'Step 7 decision' as the basis. The grant is implemented; the doc table was not updated to close OPEN-5. (The matrix §5 open-questions section still carries OPEN-5 as open — the doc and code disagree about whether this decision is closed.)
- **D4 — `ml:configure` exists in the doc, not in the code.** Matrix §0 (D-01) and §2 assign Admin a permission `ml:configure` ('Admin gets all, including `integration:admin`, `search:admin`, `ml:configure`'). No `ml:configure` string exists anywhere in `rust/src/` (checked by grep). The implemented intelligence permission is `intel:admin` (itsm_step9.rs:123; matrix §2 does list `intel:admin` as Admin-only in a later row). The doc's `ml:configure` is a never-implemented proposal name; `intel:admin` is the real permission.
- **D5 — Approver + `itsm.incident:read`: doc and code agree it is NOT implemented — but the doc's §2 table is misleading.** Matrix §2 marks Approver/`itsm.incident:read` as '● (2026-12-01 resolution — APPROVED, NOT YET IMPLEMENTED)' and the note below it says the grant is 'approved direction only; no code change is authorized … the engine still does not grant it'. The code confirms: Approver's list (engine.rs:153-165) has no `itsm.incident:read`. The ● in the table overstates the state; the note is accurate. No code change needed — the doc table cell should be ○/pending, not ●.
- **D6 — 'Built-in roles cannot have their permissions changed … needs a migration' is half stale.** Matrix §0 (VERIFIED) says adding an ITSM permission to a built-in role 'means changing the `BUILTIN_ROLES` seed in the engine — a code change, not a runtime configuration change — and any deployment that already seeded its `role_permissions` table needs a migration to pick it up', with an OPEN item about automatic seeding. The runtime half still holds (`roles.update` refuses builtin permission changes, handlers.rs:2753-2759). The migration half is now false: `Engine::open` re-seeds `BUILTIN_ROLES` grants idempotently at **every** startup (`INSERT OR IGNORE`, engine.rs:348-360), so a `BUILTIN_ROLES` code change propagates without a migration. Migrations v16/v18/v19 additionally insert the grants, but the startup re-seed alone would have sufficed. The doc's OPEN item ('Recommendation: automatic seeding on upgrade, audited') is effectively implemented by the startup re-seed — but no audit row is written for the re-seed (the inserts are silent `INSERT OR IGNORE`s), so the 'audited' part of the recommendation is not met.
- **D7 — Matrix §3 operation × role tables predate Steps 14/16/17.** §3.1–§3.14 cover incidents, changes, problems, requests, CMDB, SLA, knowledge, approvals, integrations, search, ML, audit, custom fields and dashboards. There are no operation × role tables for workflow definitions/instances, Relay groups/jobs/evidence, or check packs/runs/TextFSM templates. Same root cause as D2 (doc predates those steps).
- **D8 — Matrix §0 says the Operator role description is 'Builds and requests network changes' — the code's description is longer but consistent.** Not a contradiction: engine.rs:128 keeps that wording and appends the Step 4/7/17 decisions. The doc's short description is a subset.

### Separation of duties doc (`docs/itsm/MOLECULE_ITSM_SEPARATION_OF_DUTIES.md`) vs code

- **D9 — R1, R2, R3 match the code at the gates checked; R4–R7 are doc-level.** R1 (itsm.rs:8248-8257; handlers.rs:3406-3420), R2 (itsm.rs:8982-8985; workflow.rs:866) and R3 (itsm.rs:9744-9747) were found implemented with the exact error strings the doc names. R4 is flagged *in the doc itself* as a contradiction ('flagged, not resolved', §4) — no separate code path exists; the doc folds it into R1. R5's delegation-time refusal, R6's revocation/revalidation handling and R7's quorum gate were not traced to code in this pass (see 'Not documented') — the doc presents them as engine-enforced, so either the code is elsewhere (e.g. in approval-policy creation paths not sampled) or the doc overstates. Unresolved either way.
- **D10 — The SoD doc does not mention the last-admin guard.** A search of the SoD doc for 'last active' finds nothing, and the last-admin guard lives in `handlers.rs` (`ensure_not_last_active_admin`), not in any SoD rule table. The guard is a user-administration safety rule, not a separation-of-duties rule — the omission is a scoping gap in the doc, not a contradiction. (The guard is documented in Part B above.)
- **D11 — SoD doc §0 cites `rust/src/engine.rs` (`ensure_not_last_active_admin` pattern) as a source** (line 18 of the doc) — but `ensure_not_last_active_admin` is defined in `rust/src/handlers.rs:2504`, not `engine.rs`. The doc's file citation is wrong; the function exists and behaves as the doc's §3 describes for the guard pattern.

### Migration docs vs `migrations.rs`

- **D12 — No migration doc contradicts `migrations.rs`; the per-step design docs lag the migration list.** The Step 14 workflow doc, Step 16/17 design docs and the event catalogue were spot-checked, not exhaustively diffed. Two confirmed consistencies: (a) v17's '181 new rows (185 proposed minus 4 audit drops)' matches the catalogue doc's '4 drops (NOT registered)' list (`MOLECULE_ITSM_EVENT_CATALOGUE.md:651-655`) and the migration test's drop list (migrations.rs:3590-3593); (b) v9's '10 platforms seeded; generic-rest implemented, 8 platform adapters not-implemented' matches the 10 `integration_adapters` rows (generic-rest 1.0.0/implemented; the 8 named platforms 0.0.0; `custom-sdk` a 9th not-implemented row, counted separately as 'custom SDK post-v1'). One lag: the migration list is the only place that records the v18–v22 sequence (Relay migration 'becomes v18' per the v17 description — i.e. the Relay migration was renumbered when the Kafka expansion took v17); design docs that cite a Relay migration number should be checked against v18, not assumed.
- **D13 — `Engine.schema_version` is the code's latest, not the ledger's max.** Not a doc discrepancy but a code-vs-expectation note: `schema_version` is set from `latest_version()` (engine.rs:339), not from `MAX(version)` in `schema_migrations`. A reader expecting the field to be a read-back of the ledger will be misled; in practice the values coincide because startup aborts unless all migrations apply.
- **D14 — The v1 description in `MIGRATIONS` says 'Phase C AAA schema (users, roles, sessions, audit, secrets, approvals, policies, services, accounting)'** — the parenthetical names 9 of the 15 tables v1 creates; it omits `aaa_policies` (covered by 'policies'), `service_config` (covered by 'services'), `clients`, `server_groups`, `security_events`, `access_decisions`. The description is a summary, not an inventory; the full list is in §'Migration v1' above.

## Not documented

Things this file could not document from the code, and why. Nothing here is guessed; each item names what would settle it.

- **Full method → permission map.** There are hundreds of JSON-RPC methods; this file records the permission list, the role grants, the dispatch/gate mechanism, and representative enforcement sites per permission. A complete table of every method and its required permission was not generated — it would require walking every arm of `handlers.rs::dispatch` and every handler in `itsm.rs`, `workflow.rs`, `relay.rs`, `checks.rs`, `events.rs`, `search.rs` and `itsm_step7/9.rs`. The per-permission 'Enforced at' entries give the primary site for each permission; the rest is a mechanical grep away (`require_session(params, …, Some(PERM_*))`).
- **`device:backup:read` enforcement.** No `require_session`/`ctx.has` call site for this permission exists in `rust/src/` (only the definition and the three role grants). It could not be established whether backup reads are gated by this permission somewhere outside the Rust engine (e.g. a frontend check or a different code path), or whether the permission is currently unenforced dead weight. Settles by: searching the frontend / CLI for the string, or adding an enforcement site.
- **SoD R2 request-time check.** The doc requires that, at approval-request/creation time, the engine refuse when no eligible executor distinct from approvers exists (`VALIDATION_FAILED`, 'no eligible executor distinct from approvers'). Only the execution-time gate (itsm.rs:8982) was verified. Settles by: reading the change-approval request path in `itsm.rs` for that check.
- **SoD R3 single-operator fallback.** The doc says a change with no eligible verifier stays `executed-but-unverified` and is never auto-verified. The refusal itself (itsm.rs:9744) was verified; the reporting path for 'executed-but-unverified' was not traced. Settles by: reading the change-verification listing/status code.
- **SoD R5 delegation-time refusal.** Whether delegating to the requester (or to an ineligible user) is refused at delegation time with `VALIDATION_FAILED`, and whether a delegation that would leave zero eligible deciders is refused, was not verified. Only the decision-time eligibility check (step decider or recorded delegate, itsm.rs:8258-8269) was read. Settles by: reading the delegation creation path in `itsm.rs`.
- **SoD R6 revocation/revalidation.** Whether material-field edits after approval set `revalidation-required` automatically and whether the execution gate refuses until re-approval was not traced. Settles by: reading the change-update and execution-gate paths.
- **SoD R7 quorum.** Whether `quorum`-type approval policies are actually non-creatable in code (the doc's requirement while quorum is deferred) was not verified. Settles by: reading approval-policy creation/validation in `itsm.rs` for a quorum rejection.
- **v20 event emission.** v20 registers `molecule.relay.credential_rotated` in `event_schemas`, and its description says `relay:manage` covers `relay.device.rotateCredential`. The emission site (whether `rotateCredential` in `relay.rs` actually emits the event, and with what payload) was not verified in this pass. Settles by: grepping `relay.rs` for `credential_rotated` / `rotateCredential`.
- **JSON blob schemas.** Most tables store structured data as `TEXT` JSON (`rules_json`, `trigger_json`, `steps_json`, `parameters_json`, `capabilities_json`, `thresholds_json`, …). The column types are documented; the *contents* (field names, required/optional, value ranges) are defined by the Rust structs / handler validation in `itsm.rs`, `workflow.rs`, `checks.rs` etc., not by the migrations, and were not inventoried here. (The one exception sampled: `workflow_definitions.steps_json` — step keys/types are listed per seed in §'Migration v16'.) A full JSON-contract inventory belongs to the schema-docs track's contract section, not to this migration/RBAC file.
- **The 181 v17 event types, listed individually.** Counted (181, all distinct) and grouped by prefix (§'Migration v17'), but the full list is not reproduced — it is in `MIGRATION_V17_SQL` (migrations.rs:2291-2513). The same applies to the 141 v7 event types (grouped, not listed). The event-catalogue track owns the canonical event list.
- **Seed workflow full JSON.** `trigger_json`, `steps_json` (beyond step keys/types and the 3600 s wait) and `compensation` JSON for the 9 v16 seed workflows are in `MIGRATION_V16_SQL` and were not reproduced in full. Same for the v4 seed JSON blobs (CMDB class attributes, SLA response/resolution minutes, catalog form fields) and the v11 model/use-case JSON (context schemas, thresholds, option sets).
- **FTS5 shadow tables.** `search_documents_fts_data/_idx/_content/_docsize/_config` are SQLite-managed; their columns are determined by SQLite's FTS5 implementation, not by Molecule DDL, and are listed by name only.
- **Pre-v1 (Phase C) provenance.** v1's DDL is stated in-code to be the Phase C DDL 'moved verbatim'. Whether it is byte-for-byte identical to the historical Phase C `CREATE TABLE` statements was not verified (no Phase C source was compared).
- **Runtime behaviour not exercised.** No database was migrated during this work and no test was run; all statements above are from reading the code. The migration tests in `migrations.rs` (e.g. `fresh_db_migrates_to_latest`, `v15_db_upgrades_to_latest_with_user_data_intact`, `failing_migration_aborts_cleanly_and_is_recoverable`) assert the runner behaviour described in Part A, but they were read, not executed.

---

*Generated from `~/workspace/molecule` at HEAD `3675af7` for issue #14. Counts verified as described in the header note; anything not verifiable from the code is listed under 'Not documented' rather than asserted.*

> Vault amendment (2026-12-07, issue #36 Phase 1): migration **v29**
> (next free after v28; v23 stays reserved for issue #9) — envelope
> encryption schema: `secrets` becomes the logical record
> (`legacy_value_enc` staged for the startup re-wrap, then cleared),
> `secret_versions` (material-nullability CHECK), `secret_bindings`
> + binding-migration progress/state, `kek_versions`/`kek_rotations`,
> `vault_counters`, vault audit tables (attempts, pending outcomes,
> state, aggregates, aggregate events, failure replay, chain
> checkpoints), `vault_key_imports`, `vault_leases`, `vault_config`.
> Permissions **56** (54 + `vault:admin`, `vault:use`, Admin only).
> Event registry **436** (430 + 6 `molecule.security.*` vault events).
> See `docs/vault-runbook.md`.

> Verify-loop amendment (2026-12-07, issue #1): migration **v30**
> (v23 stays reserved for issue #9) — `itsm_changes` gains
> `check_post_verdict/run_id`, `check_final_verdict/run_id`,
> `verification_failure_reason`, and rollback lifecycle fields
> (`rollback_lifecycle_state`, offered/authorized/executed/
> verified timestamps, `rollback_delegation_id`,
> `rollback_outcome`, `rollback_targets_json`,
> `rollback_per_device_json`, `rollback_verification_run_id`);
> `check_runs` gains `parent_run_id`, `template_versions_json`,
> `mode`, `config_dimension_state`,
> `operational_dimension_state`, `auth_context_id`, `pre_run_id`,
> `target_ci_ids_json`, `parameters_json`,
> `verification_failure_reason`; `check_results` gains
> `soak_due_at`, `soak_run_id`, `dimension`, `soak_state`,
> `soak_lease_owner/expires_at`, `soak_attempts`. New tables:
> `check_auth_contexts` (bounded 24 h authorization),
> `check_rollbacks` (monolithic restore record, per-device
> outcomes), `workflow_check_attachments` (#22 index; workflow
> definition version authoritative). No new permission, no new
> event types (registry stays **436**). Migration v30 also seeds
> workflow catalogue **v4** (derived from v3, historical rows
> kept): 15 actions incl. `checks.precheck.run` /
> `checks.verify.run`, `relayCapabilities` incl. `verify.run`.
