//! Self-update (issue #35): staged self-update with exclusive
//! engine handover and rollback — NOT true blue-green.
//!
//! The design (agreed by Muse, Qwen, ChatGPT under the owner's CEO
//! instruction, `mol-update-button-design-agreement.md`) renames the
//! objective: prepare and validate a replacement before making it
//! active, but two engines never serve simultaneously against one
//! SQLite database. The trade-off is a short maintenance window,
//! not guaranteed zero downtime.
//!
//! The engine owns the durable, verifiable core:
//! - the release manifest + component-aware restart classification
//!   (Q5);
//! - the durable update operation record (Q7 audit, recoverable
//!   across process crashes);
//! - fetch + verification against the fixed canonical remote
//!   (Q7: fast-forward, clean tree, tag pinning);
//! - maintenance mode + explicit W4 ownership handover (Q2);
//! - layered health checks (Q6) and the schema-aware rollback
//!   decision (Q6);
//! - SQLite backup verification (Q3).
//!
//! The Electron main process (`src/main/update-supervisor.ts`) is
//! the supervisor: it clones the candidate into a versioned
//! `staged` release directory, builds it, drives the handover
//! (maintenance → drain → release → stop old engine), backs the
//! SQLite file up and verifies the backup, starts the new engine,
//! polls `update.health`, and promotes or rolls back. The engine
//! never restarts itself and never touches the release directories.
//!
//! Open-item choices (Qwen's list, settled here):
//! - Fetch mechanism: **`git clone` into a fresh `staged`
//!   directory** (not `git pull` in place, not a release tarball).
//!   The running checkout is never touched; the candidate is a
//!   clean tree at exactly the verified commit; tag pinning is a
//!   natural `git clone --branch <tag>`.
//! - Rebuild steps (in `staged`, in order): `npm ci` → `npm run
//!   build` (tsc + vite + copy-engine) → `cargo build --release`.
//!   Any step failing aborts the update at the build stage and the
//!   candidate is discarded; the old engine is untouched.
//! - Rollback: versioned release dirs (`current` / `previous` /
//!   `staged`) + a verified pre-migration SQLite backup + the
//!   schema-aware rollback decision (`update.rollback_decision`).
//!   Rollback = stop the candidate, swap the release dirs back to
//!   `previous`, restart the previous engine, health-check. The
//!   backup is restored ONLY when the candidate never accepted
//!   writes and the previous release cannot open the migrated
//!   schema; it is NEVER restored after the candidate accepted
//!   real workflow writes (that enters `recovery` instead).
//! - Notification: on-demand. An Admin opens Settings → Updates
//!   and presses "Check for updates" (`update.check`); when an
//!   update is available the page shows the candidate commit, the
//!   component classification and the restart requirements, and an
//!   "Update now" button (`update.prepare` → supervisor run).
//!   There is no background auto-check timer (no surprise network
//!   fetch) and no push notification.
//! - Testing: Rust unit tests for the pure logic (classification,
//!   manifest, rollback decision, state machine, git verification
//!   against temp repos, backup verification) + stdio integration
//!   tests (`rust/tests/update_tests.rs`) for the RPCs. The
//!   supervisor is typechecked + built (`npm run typecheck`,
//!   `npm run build`); its end-to-end flow (clone → build →
//!   handover → restart → health → promote) needs a live Fedora
//!   host run and is NOT claimed as verified here.
//!
//! What this module deliberately does NOT do (design scope):
//! - No Docker Compose adapter (Phase 2, separate adapter).
//! - No new event types: the update is a control-plane operation,
//!   audited through the audit hash chain + the durable
//!   `update_operations` row, not the workflow event stream.
//! - No signed-release verification (Phase 1): the owner accepts
//!   the residual risk of updating from the public branch. The
//!   updater records provenance (remote, branch, commits, tag)
//!   and NEVER claims cryptographic verification it does not
//!   perform.
//! - No reverse proxy and no second engine owner: the supervisor
//!   confirms the old engine process has exited before the new
//!   engine starts (non-negotiable 1).

use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    crypto,
    engine::{now_str, Engine},
    error::ApiError,
};

/// The only repository the updater ever fetches from (Q7). Any
/// other remote is rejected.
pub const CANONICAL_REMOTE_URL: &str = "https://github.com/singhdeepaks2293/molecule.git";
/// The same remote without the `.git` suffix (accepted as equal).
pub const CANONICAL_REMOTE_URL_BARE: &str = "https://github.com/singhdeepaks2293/molecule";
/// The only branch the updater ever fetches (Q7).
pub const CANONICAL_BRANCH: &str = "main";

/// Test-only override for the canonical remote (mirrors the
/// `MOLECULE_TEST_CRASH_POINT` pattern): when
/// `MOLECULE_TEST_UPDATE_REMOTE` is set, `verify_remote` accepts
/// that URL instead of the canonical one, so the full prepare flow
/// can be tested offline against a local bare repo. NEVER set in
/// production — the updater must only ever fetch from the canonical
/// remote, and the supervisor never sets this variable. An attacker
/// who can set the engine's environment can already run arbitrary
/// code; this override changes nothing about the production
/// default (canonical remote when unset).
fn canonical_remote() -> String {
    if let Ok(v) = std::env::var("MOLECULE_TEST_UPDATE_REMOTE") {
        if !v.is_empty() {
            return v;
        }
    }
    CANONICAL_REMOTE_URL.to_string()
}
/// Timeout for a single `git` invocation (fetch / ls-remote /
/// rev-parse). The updater never waits on the network forever.
pub const GIT_TIMEOUT_SECS: u64 = 120;
/// The permission that gates every `update.*` method (Q7,
/// Admin-only; no other built-in role lists it).
pub const PERM_UPDATE_ADMIN: &str = "update:admin";
/// Actor recorded for supervisor (maintenance-token) calls.
pub const UPDATE_ACTOR_ID: &str = "system:update";

// ---------------------------------------------------------------------------
// Q5 — Release manifest + component-aware restart classification
// ---------------------------------------------------------------------------

/// A component a changed file belongs to (Q5). The classification
/// is conservative: anything unrecognised is `Unknown`, and
/// `Unknown` forces a full restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Component {
    Docs,
    Tests,
    Renderer,
    Engine,
    EngineDeps,
    ElectronMain,
    Preload,
    Migrations,
    SharedContracts,
    BuildConfig,
    Unknown,
}

impl Component {
    pub fn as_str(&self) -> &'static str {
        match self {
            Component::Docs => "docs",
            Component::Tests => "tests",
            Component::Renderer => "renderer",
            Component::Engine => "engine",
            Component::EngineDeps => "engine_deps",
            Component::ElectronMain => "electron_main",
            Component::Preload => "preload",
            Component::Migrations => "migrations",
            Component::SharedContracts => "shared_contracts",
            Component::BuildConfig => "build_config",
            Component::Unknown => "unknown",
        }
    }
}

/// What a release requires, derived from its changed components
/// (Q5). Conservative: unknown/unclassified changes force a full
/// restart (engine + Electron).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestartRequirements {
    pub engine_restart: bool,
    pub electron_restart: bool,
    pub renderer_reload: bool,
    pub migration_required: bool,
    /// True only when every change is docs/tests (no restart at all).
    pub no_restart: bool,
}

impl Default for RestartRequirements {
    fn default() -> Self {
        Self {
            engine_restart: false,
            electron_restart: false,
            renderer_reload: false,
            migration_required: false,
            no_restart: true,
        }
    }
}

/// The release manifest (Q5): what a candidate release is, what
/// changed, what must be built, and what must restart. Written by
/// the supervisor into the staged release directory as
/// `release-manifest.json` and stored on the update operation row.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseManifest {
    /// App version (from the candidate's `package.json`).
    pub version: String,
    /// Candidate commit (the verified fast-forward descendant).
    pub commit: String,
    /// Commit the update starts from.
    pub previous_commit: String,
    /// Changed components, sorted, de-duplicated.
    pub components: Vec<String>,
    /// Build targets the candidate needs: subset of `npm`, `cargo`.
    pub build_targets: Vec<String>,
    /// The Rust engine must restart (engine / deps / migrations /
    /// shared contracts / build config).
    pub engine_restart: bool,
    /// Electron (main + preload) must restart (full app restart).
    pub electron_restart: bool,
    /// The renderer can reload instead of restarting the app.
    pub renderer_reload: bool,
    /// The candidate carries a DB migration (engine restart +
    /// migration on startup).
    pub migration_required: bool,
    /// Explicit schema expectation for candidate health:
    /// `"bump"` (schema must advance), `"unchanged"` (must stay),
    /// `"data-only"` (migrations-component change with no schema
    /// bump, declared), or `"unknown"` (bump may or may not
    /// happen — a migrations component must then advance, while
    /// conservative Unknown-path candidates may stay equal).
    /// `None` on legacy manifests; the updater infers from
    /// components/`migration_required` then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_expectation: Option<String>,
    /// Oldest schema version the candidate can open. The candidate
    /// migrates forward from the schema it starts on, so this is
    /// the pre-update schema version.
    pub min_compatible_schema: u32,
    /// Newest schema version the PREVIOUS release can open. If the
    /// candidate migrates the DB beyond this, the previous release
    /// cannot open the migrated DB and rollback needs the verified
    /// backup (or recovery). Set to the pre-update schema version.
    pub max_rollback_schema: u32,
    /// The release declares longer migration/startup work, so the
    /// supervisor uses the 120 s health deadline instead of 60 s.
    /// Set when the candidate carries a migration (Q6).
    pub long_startup: bool,
}

/// Classify one changed path into a component (Q5). The map is a
/// conservative path-to-component table; anything unrecognised is
/// `Unknown` (full restart).
pub fn classify_path(path: &str) -> Component {
    // Migrations first: they live under rust/src/ but are their own
    // component (engine restart + migration). Both the Rust
    // migration module and any SQL migration files.
    if path == "rust/src/migrations.rs"
        || path.starts_with("rust/src/migrations/")
        || path.starts_with("rust/migrations/")
    {
        return Component::Migrations;
    }
    if path.starts_with("docs/") || path == "README.md" || path.ends_with(".md") {
        return Component::Docs;
    }
    if path.starts_with("rust/tests/")
        || path.starts_with("tests/")
        || path.contains("/tests/")
        || path.ends_with("_test.rs")
        || path.ends_with("_tests.rs")
    {
        return Component::Tests;
    }
    if path.starts_with("src/renderer/") {
        return Component::Renderer;
    }
    if path.starts_with("src/main/") {
        return Component::ElectronMain;
    }
    if path.starts_with("src/preload/") {
        return Component::Preload;
    }
    if path.starts_with("src/shared/") {
        return Component::SharedContracts;
    }
    if path == "Cargo.toml"
        || path.ends_with("/Cargo.toml")
        || path == "Cargo.lock"
        || path.ends_with("/Cargo.lock")
    {
        return Component::EngineDeps;
    }
    if path.starts_with("rust/src/") || path.starts_with("rust/") {
        return Component::Engine;
    }
    if path == "package.json"
        || path == "package-lock.json"
        || path == "vite.config.ts"
        || path == "tsconfig.json"
        || path == "tsconfig.node.json"
        || path == "Dockerfile"
        || path == "Dockerfile.web"
        || path == "docker-compose.yml"
        || path == "docker-compose.web.yml"
    {
        return Component::BuildConfig;
    }
    Component::Unknown
}

/// Classify a set of changed paths into components + restart
/// requirements (Q5). Empty input (no changes) is `no_restart`.
pub fn classify_changed_paths(paths: &[String]) -> (Vec<Component>, RestartRequirements) {
    let mut components: Vec<Component> = Vec::new();
    for p in paths {
        let c = classify_path(p);
        if !components.contains(&c) {
            components.push(c);
        }
    }
    components.sort_by_key(|c| c.as_str());
    let mut req = RestartRequirements::default();
    if paths.is_empty() {
        return (components, req);
    }
    // Docs/tests only → no restart. Any other component clears it.
    let only_docs_tests = components
        .iter()
        .all(|c| matches!(c, Component::Docs | Component::Tests));
    if only_docs_tests {
        return (components, req);
    }
    req.no_restart = false;
    for c in &components {
        match c {
            Component::Docs | Component::Tests => {}
            Component::Renderer => {
                req.renderer_reload = true;
            }
            Component::Engine | Component::EngineDeps => {
                req.engine_restart = true;
            }
            Component::ElectronMain | Component::Preload => {
                req.electron_restart = true;
            }
            Component::Migrations => {
                req.engine_restart = true;
                req.migration_required = true;
            }
            Component::SharedContracts | Component::BuildConfig => {
                // Shared contracts and build config affect both
                // sides (and the renderer, which loads them).
                req.engine_restart = true;
                req.electron_restart = true;
                req.renderer_reload = true;
            }
            Component::Unknown => {
                // Unknown is conservative: a full restart, and
                // assume a migration may be involved (longer
                // startup timeout + verified backup) rather than
                // risk a schema the previous release cannot open.
                req.engine_restart = true;
                req.electron_restart = true;
                req.renderer_reload = true;
                req.migration_required = true;
            }
        }
    }
    // A renderer-only change reloads the renderer; it never needs
    // an engine or Electron restart on its own. (The loop above
    // only sets renderer_reload for Renderer, so this is already
    // the case — the check documents the invariant.)
    (components, req)
}

/// Explicit schema expectation from classification. A migrations
/// component (or conservative Unknown) is `"unknown"`: path
/// classification cannot tell a version bump from a data-only
/// migration change, so the updater requires the schema to
/// advance for a migrations component unless an exact target or
/// a declared `"data-only"` policy says otherwise. Everything
/// else is `"unchanged"`.
pub fn schema_expectation_for(req: &RestartRequirements) -> &'static str {
    if req.migration_required {
        "unknown"
    } else {
        "unchanged"
    }
}

/// Build targets a candidate needs, from its components (Q5).
pub fn build_targets_for(components: &[Component]) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    let needs_npm = components.iter().any(|c| {
        matches!(
            c,
            Component::Renderer
                | Component::ElectronMain
                | Component::Preload
                | Component::SharedContracts
                | Component::BuildConfig
        )
    });
    let needs_cargo = components.iter().any(|c| {
        matches!(
            c,
            Component::Engine | Component::EngineDeps | Component::Migrations
        )
    });
    if needs_npm {
        targets.push("npm".to_string());
    }
    if needs_cargo {
        targets.push("cargo".to_string());
    }
    targets
}

// ---------------------------------------------------------------------------
// Update operation — durable state machine (Q7 audit)
// ---------------------------------------------------------------------------

/// Lifecycle stages (agreed lifecycle, §"Staged self-update
/// lifecycle"). The operation row records the stage the update has
/// reached; the supervisor advances it as stages complete, so a
/// crash leaves an honest, recoverable record.
pub const UPDATE_STATES: &[&str] = &[
    "requested",
    "fetching",
    "verifying",
    "building",
    "preflight",
    "maintenance",
    "migrating",
    "validating",
    "promoted",
    "rolling_back",
    "rolled_back",
    "recovery",
    "failed",
    "cancelled",
];

/// Terminal states: the operation is over and the state never moves
/// again (a terminal instance is never reopened — same rule as the
/// workflow compensation phases).
pub fn is_terminal_state(state: &str) -> bool {
    matches!(
        state,
        "promoted" | "rolled_back" | "recovery" | "failed" | "cancelled"
    )
}

/// Allowed transitions. Forward through the lifecycle, or to a
/// terminal state from any non-terminal state (fail/cancel at any
/// point). A candidate that fails migration or health rolls back:
/// `migrating` / `validating` → `rolling_back` is an explicit
/// allowed transition (it is not the +1 step, and `promoted` is
/// terminal so the rollback cannot go through it). No transition
/// out of a terminal state, and no skipping backwards.
pub fn can_transition(from: &str, to: &str) -> bool {
    if is_terminal_state(from) {
        return false;
    }
    if is_terminal_state(to) {
        return true;
    }
    if to == "rolling_back" && matches!(from, "migrating" | "validating") {
        return true;
    }
    let order = |s: &str| UPDATE_STATES.iter().position(|x| *x == s);
    match (order(from), order(to)) {
        (Some(f), Some(t)) => t == f + 1,
        _ => false,
    }
}

/// One row of `update_operations` (migration v27).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateOperation {
    pub operation_id: String,
    pub state: String,
    pub requested_by: String,
    pub requested_at: String,
    pub remote_url: String,
    pub branch: String,
    pub previous_commit: Option<String>,
    pub candidate_commit: Option<String>,
    pub tag: Option<String>,
    pub verification_result: Option<Value>,
    pub build_result: Option<Value>,
    pub preflight_result: Option<Value>,
    pub migration_result: Option<Value>,
    pub handover_result: Option<Value>,
    pub health_result: Option<Value>,
    pub activation_result: Option<Value>,
    pub failure_reason: Option<String>,
    pub manifest: Option<ReleaseManifest>,
    pub created_at: String,
    pub updated_at: String,
}

fn parse_opt_json(s: Option<String>) -> Option<Value> {
    s.and_then(|v| serde_json::from_str(&v).ok())
}

fn row_to_operation(row: &rusqlite::Row) -> rusqlite::Result<UpdateOperation> {
    let manifest_json: Option<String> = row.get(17)?;
    Ok(UpdateOperation {
        operation_id: row.get(0)?,
        state: row.get(1)?,
        requested_by: row.get(2)?,
        requested_at: row.get(3)?,
        remote_url: row.get(4)?,
        branch: row.get(5)?,
        previous_commit: row.get(6)?,
        candidate_commit: row.get(7)?,
        tag: row.get(8)?,
        verification_result: parse_opt_json(row.get(9)?),
        build_result: parse_opt_json(row.get(10)?),
        preflight_result: parse_opt_json(row.get(11)?),
        migration_result: parse_opt_json(row.get(12)?),
        handover_result: parse_opt_json(row.get(13)?),
        health_result: parse_opt_json(row.get(14)?),
        activation_result: parse_opt_json(row.get(15)?),
        failure_reason: row.get(16)?,
        manifest: manifest_json.and_then(|v| serde_json::from_str(&v).ok()),
        created_at: row.get(18)?,
        updated_at: row.get(19)?,
    })
}

const OPERATION_COLS: &str = "operation_id, state, requested_by, requested_at, remote_url, branch, previous_commit, candidate_commit, tag, verification_result, build_result, preflight_result, migration_result, handover_result, health_result, activation_result, failure_reason, manifest_json, created_at, updated_at";

/// Create an operation row in state `requested`. Returns the id.
pub fn create_operation(
    conn: &rusqlite::Connection,
    requested_by: &str,
    remote_url: &str,
    branch: &str,
    tag: Option<&str>,
) -> Result<String, ApiError> {
    let id = crypto::new_uuid();
    let now = now_str();
    conn.execute(
        "INSERT INTO update_operations(operation_id, state, requested_by, requested_at, remote_url, branch, previous_commit, candidate_commit, tag, verification_result, build_result, preflight_result, migration_result, handover_result, health_result, activation_result, failure_reason, manifest_json, created_at, updated_at) VALUES (?1, 'requested', ?2, ?3, ?4, ?5, NULL, NULL, ?6, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, ?3, ?3)",
        params![id, requested_by, now, remote_url, branch, tag],
    )
    .map_err(ApiError::from)?;
    Ok(id)
}

/// Atomically create an operation only if no fresh non-terminal
/// operation exists. The check and insert run under one
/// `BEGIN IMMEDIATE` write transaction, closing the race between
/// `refuse_if_fresh_nonterminal` and a concurrent prepare creating
/// the duplicate row that broke the attestation/latest binding
/// live (2026-12-07). This is the enforceable equivalent of a
/// unique partial index on non-terminal rows: a literal index
/// cannot express the stale-prebuilding exception, and creating
/// one by migration would fail (or, if deduped by recency, cancel
/// the actually-running operation) on a database that already
/// holds a duplicate beside a running update.
pub fn create_operation_if_no_fresh_nonterminal(
    conn: &rusqlite::Connection,
    requested_by: &str,
    remote_url: &str,
    branch: &str,
    tag: Option<&str>,
) -> Result<String, ApiError> {
    conn.execute_batch("BEGIN IMMEDIATE").map_err(ApiError::from)?;
    let result = (|| -> Result<String, ApiError> {
        refuse_if_fresh_nonterminal(conn, "update.prepare", None)?;
        create_operation(conn, requested_by, remote_url, branch, tag)
    })();
    match result {
        Ok(id) => {
            conn.execute_batch("COMMIT").map_err(ApiError::from)?;
            Ok(id)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

/// Load an operation by id.
pub fn get_operation(
    conn: &rusqlite::Connection,
    operation_id: &str,
) -> Result<UpdateOperation, ApiError> {
    conn.query_row(
        &format!("SELECT {OPERATION_COLS} FROM update_operations WHERE operation_id = ?1"),
        params![operation_id],
        row_to_operation,
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Unknown update operation '{operation_id}'")))
}

/// The most recent operation, if any.
pub fn get_latest_operation(
    conn: &rusqlite::Connection,
) -> Result<Option<UpdateOperation>, ApiError> {
    conn.query_row(
        &format!("SELECT {OPERATION_COLS} FROM update_operations ORDER BY created_at DESC, rowid DESC LIMIT 1"),
        [],
        row_to_operation,
    )
    .optional()
    .map_err(ApiError::from)
}

/// How long a pre-building operation (requested/fetching/
/// verifying) may sit untouched before a fresh prepare may
/// supersede it. An accepted operation claims `building` within
/// seconds (sidecar acceptRun), and a prepared operation the
/// Admin is about to confirm is minutes old at most; anything
/// younger than this may be running or about to run and must
/// never be duplicated or cancelled by a second check/prepare
/// (live 2026-12-07: duplicate verifying operation created
/// during a running build became the latest row, the promotion
/// attestation bound the running operation, and the mismatch
/// gated sign-in / failed candidate health). Two hours is far
/// beyond any build; an abandoned prepare older than that is
/// stale and supersedeable.
pub const PREBUILDING_STALE_AFTER_SECS: i64 = 2 * 60 * 60;

/// Whether a pre-building operation is stale enough to supersede:
/// untouched for longer than `PREBUILDING_STALE_AFTER_SECS`.
/// An unparseable timestamp is never stale (fail closed).
pub fn prebuilding_is_stale(op: &UpdateOperation, now_unix: i64) -> bool {
    if !matches!(op.state.as_str(), "requested" | "fetching" | "verifying") {
        return false;
    }
    match chrono::DateTime::parse_from_rfc3339(&op.updated_at) {
        Ok(t) => now_unix - t.timestamp() > PREBUILDING_STALE_AFTER_SECS,
        Err(_) => false,
    }
}

/// Supersede stale pre-building operations: when a fresh
/// `update.prepare` succeeds (or finds the deployment already up
/// to date), every OTHER operation still in
/// requested/fetching/verifying AND stale (untouched for over
/// `PREBUILDING_STALE_AFTER_SECS`) is cancelled — its candidate
/// may no longer be origin's head, and leaving it `verifying`
/// lets a later trigger reuse it (live 2026-12-07: stale 567acc3
/// operation reused after origin moved to 9e24004). A FRESH
/// pre-building operation is never cancelled here: it may be
/// accepted/running (the duplicate-operation live failure), and
/// `prepare` refuses instead of creating a second operation
/// beside it. Operations at building or beyond are an update
/// actually in flight and are never touched. Returns the
/// superseded operation ids.
pub fn supersede_stale_operations(
    conn: &rusqlite::Connection,
    keep_operation_id: &str,
) -> Result<Vec<String>, ApiError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {OPERATION_COLS} FROM update_operations \
             WHERE operation_id != ?1 AND state IN ('requested', 'fetching', 'verifying') \
             ORDER BY created_at ASC, rowid ASC"
        ))
        .map_err(ApiError::from)?;
    let ops: Vec<UpdateOperation> = stmt
        .query_map(params![keep_operation_id], row_to_operation)
        .map_err(ApiError::from)?
        .collect::<Result<_, _>>()
        .map_err(ApiError::from)?;
    drop(stmt);
    let now_unix = chrono::Utc::now().timestamp();
    let ids: Vec<String> = ops
        .into_iter()
        .filter(|op| prebuilding_is_stale(op, now_unix))
        .map(|op| op.operation_id)
        .collect();
    let reason = format!("superseded by update operation {keep_operation_id}");
    for id in &ids {
        transition_operation(conn, id, "cancelled", Some(&reason))?;
    }
    Ok(ids)
}

/// Non-terminal states beyond `verifying`: an update is actually
/// in flight (building or later). `update.check`/`update.prepare`
/// must refuse while one exists — a second candidate must never be
/// prepared (or advertised) over the top of a running update.
/// Fresh pre-building states (requested/fetching/verifying) block
/// `prepare` from creating a second operation too: it reuses an
/// exact-match verifying operation or refuses; only a stale
/// pre-building operation may be superseded.
pub fn is_beyond_verifying(state: &str) -> bool {
    matches!(
        state,
        "building" | "preflight" | "maintenance" | "migrating" | "validating" | "rolling_back"
    )
}

/// The oldest operation still in flight beyond `verifying`, if any.
pub fn blocking_operation(
    conn: &rusqlite::Connection,
) -> Result<Option<UpdateOperation>, ApiError> {
    conn.query_row(
        &format!(
            "SELECT {OPERATION_COLS} FROM update_operations \
             WHERE state IN ('building', 'preflight', 'maintenance', 'migrating', 'validating', 'rolling_back') \
             ORDER BY created_at ASC, rowid ASC LIMIT 1"
        ),
        [],
        row_to_operation,
    )
    .optional()
    .map_err(ApiError::from)
}

/// Refuse `method` (check/prepare) while an update is in flight
/// beyond `verifying`. The in-flight operation is left untouched.
pub fn refuse_if_update_in_flight(
    conn: &rusqlite::Connection,
    method: &str,
) -> Result<(), ApiError> {
    if let Some(op) = blocking_operation(conn)? {
        return Err(ApiError::new(
            crate::error::ErrorCode::Conflict,
            format!(
                "{method} refused: update operation '{}' is already in flight (state '{}'); wait for it to reach a terminal state",
                op.operation_id, op.state
            ),
        ));
    }
    Ok(())
}

/// The oldest non-terminal operation that must not be duplicated:
/// anything beyond `verifying` (any age — actually in flight), or
/// a fresh pre-building operation (may be accepted/running or
/// about to be confirmed). `exclude_operation_id` is the exact
/// reusable verifying operation a prepare is about to reuse.
/// Stale pre-building operations do not block; prepare supersedes
/// them. Terminal operations never block.
pub fn fresh_nonterminal_operation(
    conn: &rusqlite::Connection,
    exclude_operation_id: Option<&str>,
) -> Result<Option<UpdateOperation>, ApiError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {OPERATION_COLS} FROM update_operations \
             WHERE state IN ('requested', 'fetching', 'verifying', 'building', \
             'preflight', 'maintenance', 'migrating', 'validating', 'rolling_back') \
             ORDER BY created_at ASC, rowid ASC"
        ))
        .map_err(ApiError::from)?;
    let ops: Vec<UpdateOperation> = stmt
        .query_map([], row_to_operation)
        .map_err(ApiError::from)?
        .collect::<Result<_, _>>()
        .map_err(ApiError::from)?;
    let now_unix = chrono::Utc::now().timestamp();
    Ok(ops.into_iter().find(|op| {
        Some(op.operation_id.as_str()) != exclude_operation_id
            && !prebuilding_is_stale(op, now_unix)
    }))
}

/// Refuse `method` while a fresh non-terminal operation exists
/// (other than `exclude_operation_id`, the reusable operation
/// being reused). No new operation row is created and the
/// existing operation is left untouched — a duplicate row beside
/// a running update becomes the latest operation and breaks the
/// attestation/latest-operation binding (live 2026-12-07).
pub fn refuse_if_fresh_nonterminal(
    conn: &rusqlite::Connection,
    method: &str,
    exclude_operation_id: Option<&str>,
) -> Result<(), ApiError> {
    if let Some(op) = fresh_nonterminal_operation(conn, exclude_operation_id)? {
        return Err(ApiError::new(
            crate::error::ErrorCode::Conflict,
            format!(
                "{method} refused: update operation '{}' is already {} — an update is prepared or running; wait for it to reach a terminal state instead of preparing a second operation",
                op.operation_id, op.state
            ),
        ));
    }
    Ok(())
}

fn same_remote(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().trim_end_matches(".git").to_string();
    norm(a) == norm(b)
}

/// Whether an existing operation can be reused for a fresh prepare
/// of exactly this candidate from exactly this previous commit:
/// still `verifying`, same candidate + previous + tag + remote +
/// branch, and a stored manifest for the same pair at the current
/// schema version. Anything else is superseded by a fresh prepare
/// (never reused on a partial match).
pub fn operation_reusable_for(
    op: &UpdateOperation,
    candidate: &str,
    previous: &str,
    tag: Option<&str>,
    remote_url: &str,
    schema_version: u32,
) -> bool {
    if op.state != "verifying"
        || op.candidate_commit.as_deref() != Some(candidate)
        || op.previous_commit.as_deref() != Some(previous)
        || op.tag.as_deref() != tag
        || op.branch != CANONICAL_BRANCH
        || !same_remote(&op.remote_url, remote_url)
    {
        return false;
    }
    match &op.manifest {
        Some(m) => {
            m.commit == candidate
                && m.previous_commit == previous
                && m.min_compatible_schema == schema_version
                && m.max_rollback_schema == schema_version
        }
        None => false,
    }
}

/// The newest reusable `verifying` operation for this
/// candidate/previous pair, if one exists.
pub fn reusable_verifying_operation(
    conn: &rusqlite::Connection,
    candidate: &str,
    previous: &str,
    tag: Option<&str>,
    remote_url: &str,
    schema_version: u32,
) -> Result<Option<UpdateOperation>, ApiError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {OPERATION_COLS} FROM update_operations \
             WHERE state = 'verifying' ORDER BY created_at DESC, rowid DESC"
        ))
        .map_err(ApiError::from)?;
    let ops: Vec<UpdateOperation> = stmt
        .query_map([], row_to_operation)
        .map_err(ApiError::from)?
        .collect::<Result<_, _>>()
        .map_err(ApiError::from)?;
    Ok(ops.into_iter().find(|op| {
        operation_reusable_for(op, candidate, previous, tag, remote_url, schema_version)
    }))
}

/// Move an operation to a new state, enforcing the state machine.
/// Also refreshes `updated_at`. Returns the updated row.
pub fn transition_operation(
    conn: &rusqlite::Connection,
    operation_id: &str,
    to_state: &str,
    failure_reason: Option<&str>,
) -> Result<UpdateOperation, ApiError> {
    if !UPDATE_STATES.contains(&to_state) {
        return Err(ApiError::validation(format!(
            "Unknown update state '{to_state}'"
        )));
    }
    let current = get_operation(conn, operation_id)?;
    if !can_transition(&current.state, to_state) {
        return Err(ApiError::validation(format!(
            "Update operation '{}' cannot move from '{}' to '{}'",
            operation_id, current.state, to_state
        )));
    }
    let now = now_str();
    conn.execute(
        "UPDATE update_operations SET state = ?1, failure_reason = COALESCE(?2, failure_reason), updated_at = ?3 WHERE operation_id = ?4",
        params![to_state, failure_reason, now, operation_id],
    )
    .map_err(ApiError::from)?;
    get_operation(conn, operation_id)
}

/// Record a per-stage result JSON on an operation (`verification`,
/// `build`, `migration`, `handover`, `health`, `activation`).
pub fn set_operation_result(
    conn: &rusqlite::Connection,
    operation_id: &str,
    stage: &str,
    result: &Value,
) -> Result<(), ApiError> {
    let col = match stage {
        "verification" => "verification_result",
        "build" => "build_result",
        "preflight" => "preflight_result",
        "migration" => "migration_result",
        "handover" => "handover_result",
        "health" => "health_result",
        "activation" => "activation_result",
        _ => {
            return Err(ApiError::validation(format!(
                "Unknown update result stage '{stage}'"
            )))
        }
    };
    let now = now_str();
    conn.execute(
        &format!(
            "UPDATE update_operations SET {col} = ?1, updated_at = ?2 WHERE operation_id = ?3"
        ),
        params![
            serde_json::to_string(result).map_err(ApiError::from)?,
            now,
            operation_id
        ],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// Store the release manifest + commits on an operation.
pub fn set_operation_manifest(
    conn: &rusqlite::Connection,
    operation_id: &str,
    manifest: &ReleaseManifest,
) -> Result<(), ApiError> {
    let now = now_str();
    conn.execute(
        "UPDATE update_operations SET manifest_json = ?1, previous_commit = ?2, candidate_commit = ?3, updated_at = ?4 WHERE operation_id = ?5",
        params![
            serde_json::to_string(manifest).map_err(ApiError::from)?,
            manifest.previous_commit,
            manifest.commit,
            now,
            operation_id
        ],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// JSON shape of an operation for RPC responses (the manifest is
/// inlined; the per-stage results are inlined as parsed JSON).
pub fn operation_json(op: &UpdateOperation) -> Value {
    json!({
        "operationId": op.operation_id,
        "state": op.state,
        "requestedBy": op.requested_by,
        "requestedAt": op.requested_at,
        "remoteUrl": op.remote_url,
        "branch": op.branch,
        "previousCommit": op.previous_commit,
        "candidateCommit": op.candidate_commit,
        "tag": op.tag,
        "verificationResult": op.verification_result,
        "buildResult": op.build_result,
        "preflightResult": op.preflight_result,
        "migrationResult": op.migration_result,
        "handoverResult": op.handover_result,
        "healthResult": op.health_result,
        "activationResult": op.activation_result,
        "failureReason": op.failure_reason,
        "manifest": op.manifest,
        "createdAt": op.created_at,
        "updatedAt": op.updated_at,
    })
}

// ---------------------------------------------------------------------------
// Git — fetch + verification against the fixed canonical remote (Q7)
// ---------------------------------------------------------------------------

/// Run `git` with the given args in `repo_dir`, with a timeout.
/// Returns stdout on success. On failure the error carries the
/// exit status + stderr (never a secret — git is never given a
/// credential here; the remote is public and the fetch is anonymous).
/// A timeout kills the child and reports it as such.
pub fn run_git(repo_dir: &Path, args: &[&str], timeout_secs: u64) -> Result<String, ApiError> {
    let mut cmd = Command::new("git");
    // Shared /repo volume is seeded by the sidecar UID / root-owned
    // volume root, engine runs as its own UID: scope safe.directory
    // to this repo so git does not refuse dubious ownership (#35).
    cmd.arg("-c")
        .arg(format!("safe.directory={}", repo_dir.display()))
        .args(args)
        .current_dir(repo_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child: Child = cmd
        .spawn()
        .map_err(|e| ApiError::unknown(format!("Failed to run git {}: {e}", args.join(" "))))?;
    // Drain stdout/stderr on reader threads so a large output can
    // never wedge the child on a full pipe while we poll for exit.
    let mut out_reader = child.stdout.take();
    let mut err_reader = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(r) = out_reader.as_mut() {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(r) = err_reader.as_mut() {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = out_handle.join().unwrap_or_default();
                let err = err_handle.join().unwrap_or_default();
                if status.success() {
                    return Ok(String::from_utf8_lossy(&out).trim_end().to_string());
                }
                let detail = String::from_utf8_lossy(&err).trim().to_string();
                return Err(ApiError::unknown(format!(
                    "git {} failed (exit {}): {}",
                    args.join(" "),
                    status.code().unwrap_or(-1),
                    if detail.is_empty() {
                        "no detail".to_string()
                    } else {
                        detail
                    }
                )));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(ApiError::unknown(format!(
                        "git {} timed out after {timeout_secs}s",
                        args.join(" ")
                    )));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                return Err(ApiError::unknown(format!(
                    "Failed to wait for git {}: {e}",
                    args.join(" ")
                )));
            }
        }
    }
}

/// Resolve the repository directory for an update operation, in
/// order: explicit `repoDir` param, `MOLECULE_REPO_DIR` env, walk
/// up from the current working directory looking for a `.git`
/// directory. The supervisor passes the explicit release dir; a
/// manual launch resolves from its cwd (the checkout).
pub fn resolve_repo_dir(explicit: Option<&str>) -> Result<PathBuf, ApiError> {
    if let Some(dir) = explicit.filter(|d| !d.is_empty()) {
        let p = PathBuf::from(dir);
        if p.join(".git").exists() {
            return Ok(p);
        }
        return Err(ApiError::validation(format!(
            "'{dir}' is not a git checkout (no .git directory)"
        )));
    }
    if let Ok(dir) = std::env::var("MOLECULE_REPO_DIR") {
        if !dir.is_empty() {
            let p = PathBuf::from(&dir);
            if p.join(".git").exists() {
                return Ok(p);
            }
        }
    }
    let mut dir = std::env::current_dir()
        .map_err(|e| ApiError::unknown(format!("Cannot determine the working directory: {e}")))?;
    loop {
        if dir.join(".git").exists() {
            return Ok(dir);
        }
        if !dir.pop() {
            break;
        }
    }
    Err(ApiError::validation(
        "No git checkout found: pass repoDir, set MOLECULE_REPO_DIR, or run from inside the Molecule checkout",
    ))
}

/// Verify the `origin` remote is exactly the canonical remote
/// (Q7). Returns the remote URL. Any other remote — including a
/// redirect, a fork, or a user-supplied URL — is rejected.
pub fn verify_remote(repo_dir: &Path) -> Result<String, ApiError> {
    let url = run_git(repo_dir, &["remote", "get-url", "origin"], GIT_TIMEOUT_SECS)?;
    let url = url.trim();
    let canonical = canonical_remote();
    if url == canonical || url == CANONICAL_REMOTE_URL || url == CANONICAL_REMOTE_URL_BARE {
        Ok(url.to_string())
    } else {
        Err(ApiError::denied(format!(
            "Refusing to update from non-canonical remote '{url}': only {CANONICAL_REMOTE_URL} is allowed"
        )))
    }
}

/// The current HEAD commit of the checkout.
pub fn current_commit(repo_dir: &Path) -> Result<String, ApiError> {
    let out = run_git(repo_dir, &["rev-parse", "HEAD"], GIT_TIMEOUT_SECS)?;
    Ok(out.trim().to_string())
}

/// Deployed commit baked into the running image
/// (`MOLECULE_COMMIT`, Docker adapter): the truth for
/// previous/current, NOT the shared /repo checkout HEAD — that
/// volume is seeded at adoption and only advances after a
/// promotion, so after a manual bootstrap promotion its HEAD is
/// stale (live 2026-12-07: repo 78b3a62, running 7b384d2, manifest
/// previousCommit 78b3a62 refused at provenance). Native/Electron
/// builds carry no baked commit and fall back to the checkout.
pub fn deployed_commit() -> Option<String> {
    parse_deployed_commit(std::env::var("MOLECULE_COMMIT").ok().as_deref())
}

pub fn parse_deployed_commit(raw: Option<&str>) -> Option<String> {
    let v = raw?.trim();
    if v.len() == 40 && v.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(v.to_ascii_lowercase())
    } else {
        None
    }
}

/// Resolve the current/previous commit from the baked
/// `MOLECULE_COMMIT` value. In Docker mode the baked commit is the
/// only truth: a missing/invalid value fails closed and NEVER
/// falls back to the shared checkout HEAD (which is stale by
/// design — see `deployed_commit`). Native/Electron builds carry
/// no baked commit and fall back to the checkout.
pub fn resolve_current_commit(
    docker_mode: bool,
    raw_deployed: Option<&str>,
    repo_head: impl FnOnce() -> Result<String, ApiError>,
) -> Result<String, ApiError> {
    match parse_deployed_commit(raw_deployed) {
        Some(c) => Ok(c),
        None if docker_mode => Err(ApiError::validation(
            "MOLECULE_COMMIT is missing or not a full 40-hex commit in docker-web mode; refusing to fall back to the checkout HEAD",
        )),
        None => repo_head(),
    }
}

/// Current/previous commit for check+prepare. Docker detection is
/// the union of the engine's captured gate mode and the
/// `MOLECULE_DEPLOYMENT_MODE` env helper, so either signal fails
/// closed on an invalid baked commit.
pub fn current_or_deployed_commit(engine: &Engine, repo_dir: &Path) -> Result<String, ApiError> {
    let docker_mode = engine.is_docker_mode() || crate::docker_gate::is_docker_mode();
    resolve_current_commit(
        docker_mode,
        std::env::var("MOLECULE_COMMIT").ok().as_deref(),
        || current_commit(repo_dir),
    )
}

/// The candidate commit on the canonical remote, without touching
/// local state (`ls-remote` only). Used by the lightweight
/// `update.check`.
pub fn ls_remote_candidate(repo_dir: &Path) -> Result<String, ApiError> {
    let out = run_git(
        repo_dir,
        &[
            "ls-remote",
            "origin",
            &format!("refs/heads/{CANONICAL_BRANCH}"),
        ],
        GIT_TIMEOUT_SECS,
    )?;
    let first = out.split_whitespace().next().unwrap_or("");
    if first.len() == 40 && first.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(first.to_string())
    } else {
        Err(ApiError::unknown(
            "The canonical remote did not return a commit for main",
        ))
    }
}

/// Fetch `origin/main` (updating remote-tracking refs only — the
/// working tree is never touched) and return the candidate commit.
pub fn fetch_candidate(repo_dir: &Path) -> Result<String, ApiError> {
    run_git(
        repo_dir,
        &[
            "fetch",
            "--quiet",
            "--no-progress",
            "origin",
            CANONICAL_BRANCH,
        ],
        GIT_TIMEOUT_SECS,
    )?;
    let out = run_git(
        repo_dir,
        &["rev-parse", &format!("origin/{CANONICAL_BRANCH}")],
        GIT_TIMEOUT_SECS,
    )?;
    Ok(out.trim().to_string())
}

/// Whether the working tree is clean. An update is refused on a
/// dirty tree (Q7) unless a separately designed safe preservation
/// process exists — none does in Phase 1.
pub fn is_clean_tree(repo_dir: &Path) -> Result<bool, ApiError> {
    let out = run_git(repo_dir, &["status", "--porcelain"], GIT_TIMEOUT_SECS)?;
    Ok(out.trim().is_empty())
}

/// Whether `from` is an ancestor of `to` (fast-forward check, Q7).
/// A non-descendant candidate means history was rewritten or
/// force-pushed, and the update is refused.
pub fn is_fast_forward(repo_dir: &Path, from: &str, to: &str) -> Result<bool, ApiError> {
    let mut cmd = Command::new("git");
    cmd.arg("-c")
        .arg(format!("safe.directory={}", repo_dir.display()))
        .args(["merge-base", "--is-ancestor", from, to])
        .current_dir(repo_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let status = cmd
        .status()
        .map_err(|e| ApiError::unknown(format!("Failed to run git merge-base: {e}")))?;
    Ok(status.success())
}

/// Paths changed between two commits (for the Q5 classification).
pub fn changed_paths(repo_dir: &Path, from: &str, to: &str) -> Result<Vec<String>, ApiError> {
    let out = run_git(
        repo_dir,
        &["diff", "--name-only", from, to],
        GIT_TIMEOUT_SECS,
    )?;
    Ok(out
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

/// A tag is a plain name (no path traversal, no shell characters).
/// The updater passes tags as argv, never through a shell, but the
/// format is validated anyway so a crafted tag cannot smuggle a
/// refspec.
pub fn validate_tag(tag: &str) -> Result<(), ApiError> {
    if tag.is_empty() || tag.len() > 128 {
        return Err(ApiError::validation("Tag must be 1-128 characters"));
    }
    // Plain names only: no `/` (no hierarchical/path-like tags),
    // no `..`, no leading `-` or `.`, no trailing `.lock` (git
    // ref-format rules). The tag is interpolated into git arguments
    // (`fetch origin tag <tag>`, `rev-parse <tag>^{commit}`) and
    // into `git clone --branch <tag>` — a plain name keeps it a
    // single argument and a single ref, never a path.
    if !tag
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
        || tag.starts_with('-')
        || tag.starts_with('.')
        || tag.ends_with(".lock")
        || tag.contains("..")
    {
        return Err(ApiError::validation(format!(
            "Tag '{tag}' is not a plain tag name"
        )));
    }
    Ok(())
}

/// Resolve a tag to its commit (tag pinning, Q7). Fails when the
/// tag does not exist.
pub fn resolve_tag(repo_dir: &Path, tag: &str) -> Result<String, ApiError> {
    validate_tag(tag)?;
    let out = run_git(
        repo_dir,
        &["rev-parse", &format!("{tag}^{{commit}}")],
        GIT_TIMEOUT_SECS,
    )?;
    Ok(out.trim().to_string())
}

// ---------------------------------------------------------------------------
// Q6 — Layered health checks + schema-aware rollback decision
// ---------------------------------------------------------------------------

/// One health layer (Q6). The layers run in order: process →
/// protocol → version → DB → ownership → recovery → application.
/// A successful process launch is NOT a successful update — every
/// layer must pass.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthLayer {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

/// The layered health report (Q6).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthReport {
    pub passed: bool,
    pub layers: Vec<HealthLayer>,
    pub schema_version: u32,
    pub app_version: String,
    /// Build identity baked into the image (MOLECULE_COMMIT) or the
    /// release manifest commit: the updater requires this to equal
    /// the candidate before promotion, so a health answer from a
    /// different build never counts. None on builds that carry
    /// neither (pre-identity engines).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// Verify a SQLite file's integrity (Q3): open it read-only and
/// run `PRAGMA integrity_check` (+ `foreign_key_check`). Returns
/// `(ok, detail)`. Used by the supervisor's `--verify-db` step
/// after it copies the pre-migration backup, and by unit tests.
pub fn verify_db_file(path: &Path) -> (bool, String) {
    let uri = format!("file:{}?mode=ro", path.display());
    let conn = match rusqlite::Connection::open_with_flags(
        &uri,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    ) {
        Ok(c) => c,
        Err(e) => return (false, format!("Cannot open {}: {e}", path.display())),
    };
    let integrity: Result<String, _> = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0));
    match integrity {
        Ok(v) if v == "ok" => {}
        Ok(v) => return (false, format!("integrity_check failed: {v}")),
        Err(e) => return (false, format!("integrity_check error: {e}")),
    }
    let fk: Result<i64, _> =
        conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        });
    match fk {
        Ok(0) => (
            true,
            "integrity_check ok, foreign_key_check clean".to_string(),
        ),
        Ok(n) => (false, format!("foreign_key_check found {n} violation(s)")),
        Err(e) => (false, format!("foreign_key_check error: {e}")),
    }
}

/// The layered health check (Q6). `expected_commit` / `expected_schema`
/// come from the release manifest (the supervisor passes them); when
/// absent, the version / DB layers report the live values without
/// comparing. The `application` layer is verified by the caller:
/// this RPC succeeding over the stdio channel IS the evidence that
/// Electron main can communicate with the engine — the layer records
/// that explicitly instead of pretending the engine checked it.
pub fn health_report(
    engine: &Engine,
    repo_dir: Option<&Path>,
    expected_commit: Option<&str>,
    expected_schema: Option<u32>,
) -> HealthReport {
    let mut layers: Vec<HealthLayer> = Vec::new();
    let mut passed = true;
    let push = |layers: &mut Vec<HealthLayer>,
                passed_all: &mut bool,
                name: &str,
                ok: bool,
                detail: String| {
        if !ok {
            *passed_all = false;
        }
        layers.push(HealthLayer {
            name: name.to_string(),
            passed: ok,
            detail,
        });
    };

    // 1. Process alive: this RPC is being answered by the process.
    push(
        &mut layers,
        &mut passed,
        "process",
        true,
        format!("engine process alive (pid {})", std::process::id()),
    );
    // 2. Protocol / RPC handshake: the NDJSON JSON-RPC call decoded
    // and dispatched.
    push(
        &mut layers,
        &mut passed,
        "protocol",
        true,
        "JSON-RPC handshake ok (update.health answered)".to_string(),
    );
    // 3. Version: expected release + API version.
    let (version_ok, version_detail) = match (expected_commit, repo_dir) {
        (Some(expected), Some(dir)) => {
            let manifest_path = dir.join("release-manifest.json");
            match std::fs::read_to_string(&manifest_path) {
                Ok(text) => match serde_json::from_str::<ReleaseManifest>(&text) {
                    Ok(m) if m.commit == expected => (
                        true,
                        format!(
                            "release manifest commit {} matches expected (app {})",
                            m.commit,
                            crate::engine::APP_VERSION
                        ),
                    ),
                    Ok(m) => (
                        false,
                        format!(
                            "release manifest commit {} does not match expected {}",
                            m.commit, expected
                        ),
                    ),
                    Err(e) => (
                        false,
                        format!(
                            "release manifest at {} is unreadable: {e}",
                            manifest_path.display()
                        ),
                    ),
                },
                Err(_) => match std::env::var("MOLECULE_COMMIT") {
                    Ok(commit) if commit == expected => (
                        true,
                        format!("no release manifest; MOLECULE_COMMIT {commit} matches expected"),
                    ),
                    _ => (
                        false,
                        format!(
                            "no release manifest at {} and MOLECULE_COMMIT does not match expected commit {}",
                            manifest_path.display(),
                            expected
                        ),
                    ),
                },
            }
        }
        (Some(expected), None) => {
            // Docker adapter #35 (D9 item 5): MOLECULE_COMMIT env
            // is the version layer when no release-manifest file
            // is present (container images cannot carry one).
            match std::env::var("MOLECULE_COMMIT") {
                Ok(commit) if commit == expected => (
                    true,
                    format!("MOLECULE_COMMIT {commit} matches expected (app {})", crate::engine::APP_VERSION),
                ),
                Ok(commit) if !commit.is_empty() => (
                    false,
                    format!("MOLECULE_COMMIT {commit} does not match expected {expected}"),
                ),
                _ => (
                    false,
                    format!("expected commit {expected} but no release manifest or MOLECULE_COMMIT to check it against"),
                ),
            }
        }
        (None, _) => (
            true,
            format!(
                "app version {} (no expected commit supplied, version not compared)",
                crate::engine::APP_VERSION
            ),
        ),
    };
    push(
        &mut layers,
        &mut passed,
        "version",
        version_ok,
        version_detail,
    );
    // 4. DB: migration completed (schema version matches expected)
    // + integrity. A read-only smoke check only — never a workflow
    // execution (side effects, complicates rollback).
    let (db_ok, db_detail) = match expected_schema {
        Some(expected) if expected != engine.schema_version => (
            false,
            format!(
                "schema version {} does not match expected {} (migration incomplete or wrong release)",
                engine.schema_version, expected
            ),
        ),
        Some(expected) => {
            let (ok, detail) = db_integrity(engine);
            (
                ok,
                format!("schema version {expected} matches; {detail}"),
            )
        }
        None => {
            let (ok, detail) = db_integrity(engine);
            (
                ok,
                format!("schema version {}; {detail}", engine.schema_version),
            )
        }
    };
    push(&mut layers, &mut passed, "db", db_ok, db_detail);
    // 5. Ownership: W4 ownership acquired (this process's token is
    // the persisted owner) + how many instances it owns.
    let (own_ok, own_detail) = ownership_layer(engine);
    push(&mut layers, &mut passed, "ownership", own_ok, own_detail);
    // 6. Recovery: startup recovery ran (Engine::open aborts on a
    // recovery failure, so a running engine completed it). Counts
    // are informational — `uncertain` / `state-check` nodes await
    // operator resolution (W7) and are not a fatal error.
    let (rec_ok, rec_detail) = recovery_layer(engine);
    push(&mut layers, &mut passed, "recovery", rec_ok, rec_detail);
    // 7. Application: Electron main + renderer can communicate
    // with the engine. The engine cannot check this itself; the
    // evidence is the supervisor's successful RPC call.
    push(
        &mut layers,
        &mut passed,
        "application",
        true,
        "verified by the caller: this RPC succeeded over the engine channel".to_string(),
    );
    // 8. Gate (Docker adapter #35): consistent gated or
    // triple-consistent ungated passes; inconsistent evidence,
    // an ephemeral gated DEK, or an unbindable RPC socket fails
    // with the cause (approval/maintenance unavailable, D9 3a).
    if engine.is_docker_mode() {
        let gate = engine.gate_state();
        let mut ok = matches!(
            gate.decision,
            crate::docker_gate::GateDecision::Normal
                | crate::docker_gate::GateDecision::Fresh
                | crate::docker_gate::GateDecision::GatedConsistent
        );
        let mut detail = format!(
            "deployment {} decision {}: {}",
            gate.deployment_mode,
            gate.decision.as_str(),
            gate.reasons.join("; ")
        );
        if engine.dek_ephemeral_gated {
            ok = false;
            detail.push_str("; DEK missing while gated (ephemeral key, nothing created)");
        }
        if let Some(socket_error) = &gate.socket_error {
            ok = false;
            detail.push_str(&format!("; RPC socket unavailable: {socket_error}"));
        }
        push(&mut layers, &mut passed, "gate", ok, detail);
    }

    let commit = std::env::var("MOLECULE_COMMIT")
        .ok()
        .filter(|c| !c.is_empty())
        .or_else(|| {
            repo_dir.and_then(|dir| {
                std::fs::read_to_string(dir.join("release-manifest.json"))
                    .ok()
                    .and_then(|text| serde_json::from_str::<ReleaseManifest>(&text).ok())
                    .map(|m| m.commit)
            })
        });
    HealthReport {
        passed,
        layers,
        schema_version: engine.schema_version,
        app_version: crate::engine::APP_VERSION.to_string(),
        commit,
    }
}

/// Read-only DB smoke check for the health `db` layer.
fn db_integrity(engine: &Engine) -> (bool, String) {
    let integrity: Result<String, rusqlite::Error> =
        engine
            .conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0));
    match integrity {
        Ok(v) if v == "ok" => {
            let fk: Result<i64, rusqlite::Error> =
                engine
                    .conn
                    .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
                        r.get(0)
                    });
            match fk {
                Ok(0) => (
                    true,
                    "integrity_check ok, foreign_key_check clean".to_string(),
                ),
                Ok(n) => (false, format!("foreign_key_check found {n} violation(s)")),
                Err(e) => (false, format!("foreign_key_check error: {e}")),
            }
        }
        Ok(v) => (false, format!("integrity_check failed: {v}")),
        Err(e) => (false, format!("integrity_check error: {e}")),
    }
}

/// W4 ownership layer: this process's owner token is the persisted
/// owner, and the count of instances it currently owns.
fn ownership_layer(engine: &Engine) -> (bool, String) {
    if engine.is_gated() {
        return (
            true,
            "ownership claim deferred while gated (candidate claims no workflow ownership until ungated)".to_string(),
        );
    }
    let persisted: Result<Option<String>, rusqlite::Error> = engine
        .conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'owner_token'",
            [],
            |r| r.get(0),
        )
        .optional();
    match persisted {
        Ok(Some(v)) if v == engine.owner_token => {
            let owned: Result<i64, rusqlite::Error> = engine.conn.query_row(
                "SELECT COUNT(*) FROM workflow_instances WHERE owner_token = ?1",
                params![engine.owner_token],
                |r| r.get(0),
            );
            match owned {
                Ok(n) => (
                    true,
                    format!("W4 ownership acquired (owner generation current; {n} instance(s) owned by this process)"),
                ),
                Err(e) => (false, format!("ownership count failed: {e}")),
            }
        }
        Ok(Some(_)) => (
            false,
            "persisted owner_token does not match this process (another engine owns the database)"
                .to_string(),
        ),
        Ok(None) => (
            false,
            "no persisted owner_token (ownership never established)".to_string(),
        ),
        Err(e) => (false, format!("ownership read failed: {e}")),
    }
}

/// Restart-recovery layer: startup recovery completed (a running
/// engine got past it). Reports instance/node counts so the
/// supervisor can see what recovery left behind.
fn recovery_layer(engine: &Engine) -> (bool, String) {
    if engine.is_gated() {
        return (
            true,
            "restart recovery deferred while gated (runs on ungating / normal startup)".to_string(),
        );
    }
    let counts = |sql: &str| -> i64 { engine.conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
    let running = counts("SELECT COUNT(*) FROM workflow_instances WHERE status = 'running'");
    let waiting = counts("SELECT COUNT(*) FROM workflow_instances WHERE status = 'waiting'");
    let uncertain = counts("SELECT COUNT(*) FROM workflow_exec_nodes WHERE status = 'uncertain'");
    let state_check =
        counts("SELECT COUNT(*) FROM workflow_exec_nodes WHERE status = 'state-check'");
    (
        true,
        format!(
            "startup recovery completed (running {running}, waiting {waiting}, uncertain {uncertain}, state-check {state_check} — uncertain/state-check await operator resolution, not a fatal error)"
        ),
    )
}

/// The schema-aware rollback decision (Q6). Pure function, unit
/// tested. Never claims rollback is safe just because the old
/// binary still exists (non-negotiable 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackDecision {
    /// The candidate never migrated (or its migration rolled back)
    /// and never accepted writes: stop it, restart the previous
    /// release on the untouched database.
    RestartPrevious,
    /// The candidate migrated beyond what the previous release can
    /// open, but never accepted writes, and a verified pre-migration
    /// backup exists: restore the backup, then restart the previous
    /// release.
    RestoreBackupThenRestartPrevious,
    /// Do NOT roll back: the candidate accepted real workflow writes
    /// (restoring the backup would discard legitimate work), or the
    /// previous release cannot open the migrated schema and no
    /// verified backup exists. Keep the DB intact and enter an
    /// explicit recovery state — never force an incompatible
    /// downgrade.
    Recovery,
}

impl RollbackDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            RollbackDecision::RestartPrevious => "restart_previous",
            RollbackDecision::RestoreBackupThenRestartPrevious => {
                "restore_backup_then_restart_previous"
            }
            RollbackDecision::Recovery => "recovery",
        }
    }
}

/// Decide the rollback path (Q6). `candidate_schema` is the schema
/// version the candidate engine reports (from `update.health`);
/// `max_rollback_schema` is the manifest's `max_rollback_schema`
/// (the newest schema the previous release can open).
/// Rollback rule version (journaled with CLI/RPC decisions; a
/// manifest declaring a rule version the helper does not
/// implement decides `recovery`, never a guessed evaluation).
pub const ROLLBACK_RULE_VERSION: u32 = 1;

pub fn rollback_decision(
    candidate_schema: u32,
    max_rollback_schema: u32,
    candidate_accepted_writes: bool,
    migration_failed: bool,
    verified_backup_available: bool,
) -> RollbackDecision {
    // Non-negotiable: never restore a backup after the candidate
    // accepted real workflow writes — that would discard legitimate
    // work. Enter recovery instead.
    if candidate_accepted_writes {
        return RollbackDecision::Recovery;
    }
    // Migration failed and its transaction rolled back: the DB is
    // at the pre-migration schema, which the previous release can
    // open. No backup restore needed.
    if migration_failed {
        return RollbackDecision::RestartPrevious;
    }
    // The previous release can open the schema the candidate left
    // behind: restart it directly.
    if candidate_schema <= max_rollback_schema {
        return RollbackDecision::RestartPrevious;
    }
    // The candidate migrated beyond the previous release. A verified
    // backup is the only safe way back.
    if verified_backup_available {
        return RollbackDecision::RestoreBackupThenRestartPrevious;
    }
    // No verified backup and the previous release cannot open the
    // migrated schema: keep the DB intact, require recovery.
    RollbackDecision::Recovery
}

// ---------------------------------------------------------------------------
// Q2 — Explicit cooperative handover: drain + release W4 ownership
// ---------------------------------------------------------------------------

/// Count exec nodes that are actively executing (`running`) on
/// non-terminal instances. A non-zero count means the update must
/// wait (drain) — never silently terminate a workflow
/// mid-operation. `waiting` nodes (timer/signal) are durable
/// resumable checkpoints and do NOT block the drain.
pub fn running_nodes_count(engine: &Engine) -> Result<usize, ApiError> {
    let n: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes n JOIN workflow_instances i ON i.id = n.instance_id WHERE n.status = 'running' AND i.status NOT IN ('succeeded', 'failed', 'cancelled')",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(n as usize)
}

/// Explicitly release this engine's W4 ownership (Q2): expire the
/// instance leases this process holds, so the new engine's claim
/// (W4, lease lapsed → claim, generation bump) succeeds
/// immediately instead of waiting up to the 300 s lease TTL.
/// Only instances owned by THIS process's token are released, and
/// only while the engine is in maintenance mode (the drain must
/// have happened first). Returns the number of instances released.
/// The owner_token is kept (audit trail); only the lease expiry is
/// moved into the past. The generation is NOT bumped on release —
/// only a claim bumps it.
pub fn release_ownership(engine: &Engine) -> Result<usize, ApiError> {
    if !engine.is_maintenance_mode() {
        return Err(ApiError::validation(
            "Cannot release ownership outside maintenance mode (call update.begin_maintenance first)",
        ));
    }
    let past = (chrono::Utc::now() - chrono::Duration::seconds(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let now = now_str();
    let released = engine
        .conn
        .execute(
            "UPDATE workflow_instances SET instance_lease_expires_at = ?1 WHERE owner_token = ?2 AND instance_lease_expires_at >= ?3",
            params![past, engine.owner_token, now],
        )
        .map_err(ApiError::from)?;
    Ok(released)
}

// ---------------------------------------------------------------------------
// Auth — Admin session or the supervisor's per-launch token (Q7)
// ---------------------------------------------------------------------------

/// Authenticate an `update.*` call. The per-launch maintenance
/// token (presented by the Electron-main supervisor, which holds
/// it) is checked FIRST and fail-closed: a present-but-invalid
/// token never falls through to the session path (same rule as
/// `workflow.recover`, W6). Otherwise an Admin session with
/// `update:admin` is required. Returns (actor, auth kind).
pub fn require_update_auth(
    engine: &Engine,
    params: &Value,
    method: &str,
) -> Result<(String, &'static str), ApiError> {
    // Docker adapter #35 (D2): signed maintenance envelope. A
    // present-but-invalid envelope never falls through to the
    // token/session paths (fail closed, same rule as the token).
    if params.get("maintenanceAuth").is_some() {
        return verify_signed_maintenance(engine, params, method)
            .map(|()| (UPDATE_ACTOR_ID.to_string(), "signed"));
    }
    if params.get("maintenanceToken").is_some() {
        let presented = params
            .get("maintenanceToken")
            .and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::denied("Invalid maintenance token"))?;
        let presented_bytes = data_encoding::HEXLOWER
            .decode(presented.trim().as_bytes())
            .map_err(|_| ApiError::denied("Invalid maintenance token"))?;
        let presented_arr: [u8; 32] = presented_bytes
            .try_into()
            .map_err(|_| ApiError::denied("Invalid maintenance token"))?;
        match &engine.maintenance_token {
            Some(held) if crate::crypto::ct_eq_32(held, &presented_arr) => {
                return Ok((UPDATE_ACTOR_ID.to_string(), "token"));
            }
            _ => {
                if engine.is_gated() {
                    engine.note_denied_write();
                } else {
                    let _ = engine.audit(
                        UPDATE_ACTOR_ID,
                        method,
                        method,
                        "denied",
                        "invalid maintenance token",
                    );
                }
                return Err(ApiError::denied("Invalid maintenance token"));
            }
        }
    }
    let ctx = engine.require_session(params, method, Some(PERM_UPDATE_ADMIN))?;
    Ok((ctx.username, "session"))
}

/// Pure binding rules for a signed envelope's operation id:
/// - a `params.operationId`, when present, must be a non-empty
///   string exactly equal to the envelope's operation id (a null
///   envelope never authorises a params operation);
/// - a null envelope is only for the read methods that may run
///   with no operation yet (status/health/rollback_decision —
///   the status-none case);
/// - check/prepare never accept signed proof.
/// Existence of a named operation is checked separately, after
/// signature verification (see `unknown_signed_operation_allowed`).
pub fn validate_signed_operation_binding(
    method: &str,
    envelope_operation_id: Option<&str>,
    params_operation_id: Option<&Value>,
) -> Result<(), String> {
    if matches!(method, "update.check" | "update.prepare") {
        return Err(
            "signed maintenance auth is not accepted for update.check/update.prepare".to_string(),
        );
    }
    if let Some(param_op) = params_operation_id {
        let param_op = param_op
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "params.operationId is not a non-empty string".to_string())?;
        if envelope_operation_id != Some(param_op) {
            return Err(
                "maintenanceAuth.operationId does not match params.operationId".to_string(),
            );
        }
    }
    if envelope_operation_id.is_none()
        && !matches!(
            method,
            "update.status" | "update.health" | "update.rollback_decision"
        )
    {
        return Err("maintenanceAuth.operationId is required".to_string());
    }
    Ok(())
}

/// Whether a signed envelope may name an operation that does not
/// exist yet. Only reconstruction creates the operation record
/// (expectedState `none` after a backup restore); every other
/// method naming an unknown operation is denied, so a signed
/// envelope cannot be replayed against a fabricated id.
pub fn unknown_signed_operation_allowed(method: &str) -> bool {
    method == "update.reconstruct"
}

/// Signed maintenance envelope verification (D2, correction 9).
///
/// Envelope: `maintenanceAuth {alg, operationId, method, sequence,
/// expectedState, expiresAt, payloadHash, signature}` (hex).
/// `payloadHash` is SHA-256 of the canonical JSON of params
/// excluding `maintenanceAuth` (same canonical rules as the
/// attestation — Qwen observation 1); the signature covers
/// `method\noperationId\nsequence\nexpectedState\nexpiresAt\npayloadHash`.
/// Expiry at most 120 s out. Replay protection is durable: the
/// last consumed sequence per operation
/// (`update_signed_seq:<operationId>`) is persisted BEFORE the
/// method's effect (this function runs at handler entry) and any
/// sequence <= last consumed, wrong operation, or expected-state
/// mismatch is refused without consuming. A handler that then
/// fails validation has still consumed its sequence — the sidecar
/// retries with the next sequence; idempotent no-op cases
/// (set_stage to current stage, begin_maintenance already gated
/// for the same operation) succeed under a fresh sequence.
fn verify_signed_maintenance(
    engine: &Engine,
    params: &Value,
    method: &str,
) -> Result<(), ApiError> {
    let deny = |engine: &Engine, reason: &str| -> ApiError {
        if engine.is_gated() {
            engine.note_denied_write();
        } else {
            let _ = engine.audit(UPDATE_ACTOR_ID, method, method, "denied", reason);
        }
        ApiError::denied(format!("Signed maintenance auth refused: {reason}"))
    };
    let env = params
        .get("maintenanceAuth")
        .and_then(|v| v.as_object())
        .ok_or_else(|| deny(engine, "maintenanceAuth is not an object"))?;
    let env_str = |key: &str| -> Result<String, ApiError> {
        env.get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| deny(engine, &format!("maintenanceAuth.{key} missing")))
    };
    if env_str("alg")? != "ed25519" {
        return Err(deny(engine, "maintenanceAuth.alg is not ed25519"));
    }
    if env_str("method")? != method {
        return Err(deny(
            engine,
            "maintenanceAuth.method does not match the RPC method",
        ));
    }
    // operationId may be null only for read methods with no
    // operation yet (status/health/check/rollback_decision).
    let operation_id: Option<String> = match env.get("operationId") {
        Some(Value::Null) => None,
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => return Err(deny(engine, "maintenanceAuth.operationId missing")),
    };
    // Params/envelope operation binding (incl. signed proof never
    // creating an operation via check/prepare — Admin-session
    // methods, approval witnessing is separate, D2).
    if let Err(reason) = validate_signed_operation_binding(
        method,
        operation_id.as_deref(),
        params.get("operationId"),
    ) {
        return Err(deny(engine, &reason));
    }
    let sequence = env
        .get("sequence")
        .and_then(|v| v.as_i64())
        .filter(|s| *s >= 1)
        .ok_or_else(|| deny(engine, "maintenanceAuth.sequence is not a positive integer"))?;
    let expected_state = env_str("expectedState")?;
    // expiresAt: RFC 3339 string (canonical signing form) or unix
    // seconds integer; the signing string uses its textual form.
    let (expires_text, expires_unix) = match env.get("expiresAt") {
        Some(Value::String(s)) => {
            let parsed = chrono::DateTime::parse_from_rfc3339(s)
                .map_err(|_| deny(engine, "maintenanceAuth.expiresAt is not RFC 3339"))?;
            (s.clone(), parsed.timestamp())
        }
        Some(Value::Number(n)) => {
            let unix = n
                .as_i64()
                .ok_or_else(|| deny(engine, "maintenanceAuth.expiresAt is not an integer"))?;
            (unix.to_string(), unix)
        }
        _ => return Err(deny(engine, "maintenanceAuth.expiresAt missing")),
    };
    let now_unix = chrono::Utc::now().timestamp();
    if expires_unix <= now_unix {
        return Err(deny(engine, "maintenanceAuth envelope expired"));
    }
    if expires_unix - now_unix > 120 {
        return Err(deny(
            engine,
            "maintenanceAuth expiry is more than 120 seconds out",
        ));
    }
    let payload_hash = env_str("payloadHash")?;
    if !crate::docker_gate::is_lower_hex(&payload_hash, 64) {
        return Err(deny(
            engine,
            "maintenanceAuth.payloadHash is not lowercase hex SHA-256",
        ));
    }
    let mut unsigned_params = params.clone();
    if let Some(obj) = unsigned_params.as_object_mut() {
        obj.remove("maintenanceAuth");
    }
    let canonical = crate::docker_gate::canonical_json(&unsigned_params)
        .map_err(|e| deny(engine, &format!("params are not canonicalizable: {e}")))?;
    let computed_hash = crate::docker_gate::sha256_hex_bytes(canonical.as_bytes());
    if computed_hash != payload_hash {
        return Err(deny(
            engine,
            "maintenanceAuth.payloadHash does not match the received arguments",
        ));
    }
    let signature_hex = env_str("signature")?;
    if !crate::docker_gate::is_lower_hex(&signature_hex, 128) {
        return Err(deny(
            engine,
            "maintenanceAuth.signature is not lowercase hex Ed25519",
        ));
    }
    let gate = engine.gate_state();
    let public_key = gate
        .public_key
        .ok_or_else(|| deny(engine, "no update public key is loaded (control volume)"))?;
    let signing_string = format!(
        "{method}\n{}\n{sequence}\n{expected_state}\n{expires_text}\n{payload_hash}",
        operation_id.as_deref().unwrap_or("")
    );
    let signature =
        crate::docker_gate::hex_decode(&signature_hex, true).map_err(|e| deny(engine, &e))?;
    if !crate::docker_gate::ed25519_verify(&public_key, signing_string.as_bytes(), &signature) {
        return Err(deny(
            engine,
            "maintenanceAuth signature verification failed",
        ));
    }
    // Expected-state binding against the operation's current
    // state. An envelope naming an unknown operation is denied
    // (after signature verification, without consuming the
    // sequence) — except reconstruction, which creates the record
    // and binds to expectedState "none". A null envelope binds to
    // the latest operation, or "none" when there is none
    // (status-none).
    let current_state =
        match &operation_id {
            Some(id) => {
                let state: Option<String> = engine
                    .conn
                    .query_row(
                        "SELECT state FROM update_operations WHERE operation_id = ?1",
                        params![id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(ApiError::from)?;
                match state {
                    Some(state) => state,
                    None if unknown_signed_operation_allowed(method) => "none".to_string(),
                    None => return Err(deny(
                        engine,
                        &format!(
                            "maintenanceAuth.operationId '{id}' is not a known update operation"
                        ),
                    )),
                }
            }
            None => match get_latest_operation(&engine.conn)? {
                Some(op) => op.state,
                None => "none".to_string(),
            },
        };
    if expected_state != current_state {
        return Err(deny(
            engine,
            &format!(
                "maintenanceAuth.expectedState '{expected_state}' does not match current state '{current_state}'"
            ),
        ));
    }
    // Durable replay protection: persist before the method effect.
    let seq_key = format!(
        "update_signed_seq:{}",
        operation_id.as_deref().unwrap_or("none")
    );
    let last_consumed: i64 = Engine::get_setting(&engine.conn, &seq_key)
        .map_err(ApiError::from)?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if sequence <= last_consumed {
        return Err(deny(
            engine,
            &format!("maintenanceAuth.sequence {sequence} already consumed (last {last_consumed})"),
        ));
    }
    Engine::set_setting(&engine.conn, &seq_key, &sequence.to_string()).map_err(ApiError::from)?;
    Ok(())
}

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

fn p_opt_bool(params: &Value, key: &str) -> Option<bool> {
    params.get(key).and_then(|v| v.as_bool())
}

// ---------------------------------------------------------------------------
// RPC handlers — `update.*` (all Admin-only, Q7)
// ---------------------------------------------------------------------------

/// Read the candidate's `package.json` version without checking
/// it out (`git show <commit>:package.json`).
fn candidate_version(repo_dir: &Path, candidate: &str) -> Result<String, ApiError> {
    let out = run_git(
        repo_dir,
        &["show", &format!("{candidate}:package.json")],
        GIT_TIMEOUT_SECS,
    )?;
    let v: Value = serde_json::from_str(&out)
        .map_err(|_| ApiError::unknown("The candidate's package.json is not valid JSON"))?;
    v.get("version")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .ok_or_else(|| ApiError::unknown("The candidate's package.json has no version"))
}

/// Availability verdict for `update.check`: an update is
/// available ONLY when the candidate differs from current AND is
/// a fast-forward descendant of it. A diverged/rewritten candidate
/// is reported unavailable with the reason (prepare would refuse
/// it, so check must never advertise it).
pub fn check_availability(
    current: &str,
    candidate: &str,
    fast_forward: bool,
) -> (bool, Option<String>) {
    if candidate == current {
        (false, None)
    } else if fast_forward {
        (true, None)
    } else {
        (
            false,
            Some(format!(
                "Candidate {candidate} is not a fast-forward descendant of {current} (history rewritten or force-pushed) — refusing"
            )),
        )
    }
}

/// `update.check` — lightweight availability check (notification
/// mechanism, open item 4). No operation row. `git ls-remote`
/// first; a differing candidate is fetched (remote-tracking refs
/// only, working tree untouched) so availability is only ever
/// advertised for a verified fast-forward. Refused while an
/// update is in flight beyond `verifying`. Returns `{checked,
/// available, currentCommit, candidateCommit, reason?}`. A remote
/// that cannot be reached is a `{checked: false}` answer, not an
/// error, so the UI can show "couldn't check" instead of failing
/// the page.
pub fn check(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (actor, _) = require_update_auth(engine, params, "update.check")?;
    if engine.is_gated() {
        return Err(ApiError::maintenance_mode(
            "update.check is refused while the engine is gated for a self-update",
        ));
    }
    refuse_if_update_in_flight(&engine.conn, "update.check")?;
    let repo_dir = match resolve_repo_dir(p_opt_str(params, "repoDir")) {
        Ok(d) => d,
        Err(e) => {
            return Ok(json!({
                "checked": false,
                "available": false,
                "reason": e.message,
            }));
        }
    };
    if let Err(e) = verify_remote(&repo_dir) {
        return Ok(json!({
            "checked": false,
            "available": false,
            "reason": e.message,
        }));
    }
    let current = match current_or_deployed_commit(engine, &repo_dir) {
        Ok(c) => c,
        Err(e) => {
            return Ok(json!({
                "checked": false,
                "available": false,
                "reason": e.message,
            }));
        }
    };
    let mut candidate = match ls_remote_candidate(&repo_dir) {
        Ok(c) => c,
        Err(e) => {
            return Ok(json!({
                "checked": false,
                "available": false,
                "currentCommit": current,
                "reason": e.message,
            }));
        }
    };
    let mut fast_forward = candidate == current;
    if candidate != current {
        // Fetch so the ancestry test has the candidate's objects;
        // origin may have moved since ls-remote, so the fetched
        // head is the candidate that gets judged and reported.
        candidate = match fetch_candidate(&repo_dir) {
            Ok(c) => c,
            Err(e) => {
                return Ok(json!({
                    "checked": false,
                    "available": false,
                    "currentCommit": current,
                    "reason": e.message,
                }));
            }
        };
        fast_forward = candidate == current
            || match is_fast_forward(&repo_dir, &current, &candidate) {
                Ok(ff) => ff,
                Err(e) => {
                    return Ok(json!({
                        "checked": false,
                        "available": false,
                        "currentCommit": current,
                        "candidateCommit": candidate,
                        "reason": e.message,
                    }));
                }
            };
    }
    let (available, reason) = check_availability(&current, &candidate, fast_forward);
    let _ = engine.audit(
        &actor,
        "update.check",
        "update.check",
        "success",
        &format!(
            "checked for updates: current {current}, candidate {candidate}, available {available}{}",
            reason.as_deref().map(|r| format!(" ({r})")).unwrap_or_default()
        ),
    );
    let mut out = json!({
        "checked": true,
        "available": available,
        "currentCommit": current,
        "candidateCommit": candidate,
    });
    if let Some(reason) = reason {
        out["reason"] = json!(reason);
    }
    Ok(out)
}

/// `update.prepare` — fetch + verify + classify a candidate and
/// record the operation (Q7). Refused while an update is in
/// flight beyond `verifying`. The candidate is fetched before a
/// row is created so an existing `verifying` operation for the
/// exact same candidate + previous commit is reused instead of
/// duplicated. Any OTHER fresh non-terminal operation refuses
/// the prepare outright — no second row is created beside a
/// prepared/running update (live 2026-12-07 duplicate verifying
/// operation during a build); only a stale pre-building
/// operation (untouched >2h) may be superseded by a fresh one.
/// A fetch/verify failure still records a durable `failed`
/// operation (the attempt is auditable, never silent) unless a
/// fresh non-terminal operation exists, beside which no row is
/// created at all. Returns the operation + the release
/// manifest. Does NOT build the candidate (the supervisor builds
/// in `staged`) and does NOT touch the running release.
pub fn prepare(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (actor, _) = require_update_auth(engine, params, "update.prepare")?;
    if engine.is_gated() {
        return Err(ApiError::maintenance_mode(
            "update.prepare is refused while the engine is gated for a self-update",
        ));
    }
    refuse_if_update_in_flight(&engine.conn, "update.prepare")?;
    let repo_dir = resolve_repo_dir(p_opt_str(params, "repoDir"))?;
    let tag = p_opt_str(params, "tag");
    if let Some(t) = tag {
        validate_tag(t)?;
    }
    // Fetch phase (no row yet): verify the remote, fetch the
    // candidate, resolve the previous commit. Previous =
    // running/deployed commit (baked MOLECULE_COMMIT, fail-closed
    // in Docker mode), never the stale shared-repo HEAD; resolved
    // after the fetch so the deployed object is present locally
    // for the fast-forward/diff checks below.
    let fetched = (|| -> Result<(String, String, String), ApiError> {
        let remote_url = verify_remote(&repo_dir)?;
        let candidate = if let Some(t) = tag {
            // Tag pinning (Q7): fetch the tag, then resolve it.
            run_git(
                &repo_dir,
                &["fetch", "--quiet", "--no-progress", "origin", "tag", t],
                GIT_TIMEOUT_SECS,
            )?;
            resolve_tag(&repo_dir, t)?
        } else {
            fetch_candidate(&repo_dir)?
        };
        let current = current_or_deployed_commit(engine, &repo_dir)?;
        Ok((remote_url, candidate, current))
    })();
    let (remote_url, candidate, current) = match fetched {
        Ok(v) => v,
        Err(e) => {
            // The failed attempt is durable even though no row
            // existed during the fetch — unless a fresh
            // non-terminal operation exists: creating any row
            // beside a prepared/running update makes it the
            // latest operation and breaks the attestation
            // binding, so the error is returned row-less.
            if fresh_nonterminal_operation(&engine.conn, None)?.is_some() {
                return Err(e);
            }
            if let Ok(id) = create_operation_if_no_fresh_nonterminal(
                &engine.conn,
                &actor,
                &canonical_remote(),
                CANONICAL_BRANCH,
                tag,
            ) {
                let _ = transition_operation(&engine.conn, &id, "fetching", None);
                let _ = transition_operation(&engine.conn, &id, "failed", Some(&e.message));
            }
            return Err(e);
        }
    };
    // An update may have moved beyond verifying during the fetch.
    refuse_if_update_in_flight(&engine.conn, "update.prepare")?;
    if candidate == current {
        // Up to date, but a fresh prepared/running operation must
        // not gain a duplicate cancelled row beside it (nor be
        // superseded): refuse and leave it untouched.
        refuse_if_fresh_nonterminal(&engine.conn, "update.prepare", None)?;
        // No update: record the no-op as cancelled rather than
        // leaving a dangling row.
        let operation_id = create_operation_if_no_fresh_nonterminal(
            &engine.conn,
            &actor,
            &canonical_remote(),
            CANONICAL_BRANCH,
            tag,
        )?;
        transition_operation(&engine.conn, &operation_id, "fetching", None)?;
        let _ = transition_operation(
            &engine.conn,
            &operation_id,
            "cancelled",
            Some("already up to date"),
        );
        // Up to date: any older verifying operation is stale.
        let superseded = supersede_stale_operations(&engine.conn, &operation_id)?;
        return Ok(json!({
            "available": false,
            "reused": false,
            "currentCommit": current,
            "candidateCommit": candidate,
            "supersededOperationIds": superseded,
            "operation": operation_json(&get_operation(&engine.conn, &operation_id)?),
        }));
    }
    // Reuse an existing verifying operation for exactly this
    // candidate + previous commit (double check/prepare, retry
    // after a refused approval) instead of duplicating it. The
    // fast-forward and clean-tree checks are re-run: a candidate
    // that is no longer a fast-forward is not reused (the fresh
    // path below refuses it), and a dirty tree refuses now but
    // leaves the operation reusable once the tree is clean.
    // Any other fresh non-terminal operation — a non-matching
    // verifying row (e.g. stale previousCommit), a requested/
    // fetching row, or anything beyond verifying — refuses the
    // prepare: no second operation is created beside a
    // prepared/running update, and the existing one is never
    // supersede-cancelled while fresh. Only stale pre-building
    // rows fall through to the fresh path, which supersedes them.
    let reusable = reusable_verifying_operation(
        &engine.conn,
        &candidate,
        &current,
        tag,
        &remote_url,
        engine.schema_version,
    )?;
    refuse_if_fresh_nonterminal(
        &engine.conn,
        "update.prepare",
        reusable.as_ref().map(|op| op.operation_id.as_str()),
    )?;
    if let Some(existing) = reusable {
        match is_fast_forward(&repo_dir, &current, &candidate) {
            Ok(true) => {
                match is_clean_tree(&repo_dir) {
                    Ok(true) => {}
                    Ok(false) => {
                        return Err(ApiError::denied(
                            "Working tree has uncommitted changes — refusing to update (no safe preservation process exists in Phase 1)",
                        ));
                    }
                    Err(e) => return Err(e),
                }
                let paths = changed_paths(&repo_dir, &current, &candidate)?;
                let manifest = existing
                    .manifest
                    .clone()
                    .expect("reusable operation carries a manifest");
                let superseded = supersede_stale_operations(&engine.conn, &existing.operation_id)?;
                let _ = engine.audit(
                    &actor,
                    "update.prepare",
                    &existing.operation_id,
                    "success",
                    &format!(
                        "reused verifying update operation {} -> {} (tag {:?})",
                        current, candidate, tag
                    ),
                );
                return Ok(json!({
                    "available": true,
                    "reused": true,
                    "operation": operation_json(&get_operation(&engine.conn, &existing.operation_id)?),
                    "manifest": manifest,
                    "changedPaths": paths,
                    "supersededOperationIds": superseded,
                }));
            }
            // No longer a fast-forward: refuse without creating a
            // second row beside the existing verifying operation
            // (it is superseded only once stale, by a later
            // prepare).
            Ok(false) => {
                return Err(ApiError::denied(format!(
                    "Candidate {candidate} is not a fast-forward descendant of {current} (history rewritten or force-pushed) — refusing"
                )));
            }
            Err(e) => return Err(e),
        }
    }
    // Fresh operation: durable from here, transitioning as the
    // verification/classification stages complete.
    let operation_id = create_operation_if_no_fresh_nonterminal(
        &engine.conn,
        &actor,
        &canonical_remote(),
        CANONICAL_BRANCH,
        tag,
    )?;
    let fail_op = |conn: &rusqlite::Connection, id: &str, reason: &str| {
        let _ = transition_operation(conn, id, "failed", Some(reason));
    };
    transition_operation(&engine.conn, &operation_id, "fetching", None)?;
    // verifying: fast-forward + clean tree + classification.
    transition_operation(&engine.conn, &operation_id, "verifying", None)?;
    let verification = json!({
        "remoteUrl": remote_url,
        "branch": CANONICAL_BRANCH,
        "previousCommit": current,
        "candidateCommit": candidate,
        "tag": tag,
    });
    match is_fast_forward(&repo_dir, &current, &candidate) {
        Ok(true) => {}
        Ok(false) => {
            let reason = format!(
                "Candidate {candidate} is not a fast-forward descendant of {current} (history rewritten or force-pushed) — refusing"
            );
            set_operation_result(&engine.conn, &operation_id, "verification", &verification)?;
            fail_op(&engine.conn, &operation_id, &reason);
            // The stale pre-building rows (incl. a verifying row
            // for this now-refused candidate) must not be reused.
            let _ = supersede_stale_operations(&engine.conn, &operation_id);
            return Err(ApiError::denied(reason));
        }
        Err(e) => {
            fail_op(&engine.conn, &operation_id, &e.message);
            return Err(e);
        }
    }
    match is_clean_tree(&repo_dir) {
        Ok(true) => {}
        Ok(false) => {
            let reason = "Working tree has uncommitted changes — refusing to update (no safe preservation process exists in Phase 1)".to_string();
            set_operation_result(&engine.conn, &operation_id, "verification", &verification)?;
            fail_op(&engine.conn, &operation_id, &reason);
            return Err(ApiError::denied(reason));
        }
        Err(e) => {
            fail_op(&engine.conn, &operation_id, &e.message);
            return Err(e);
        }
    }
    let paths = match changed_paths(&repo_dir, &current, &candidate) {
        Ok(p) => p,
        Err(e) => {
            fail_op(&engine.conn, &operation_id, &e.message);
            return Err(e);
        }
    };
    let (components, req) = classify_changed_paths(&paths);
    let version = match candidate_version(&repo_dir, &candidate) {
        Ok(v) => v,
        Err(e) => {
            fail_op(&engine.conn, &operation_id, &e.message);
            return Err(e);
        }
    };
    let manifest = ReleaseManifest {
        version,
        commit: candidate.clone(),
        previous_commit: current.clone(),
        components: components.iter().map(|c| c.as_str().to_string()).collect(),
        build_targets: build_targets_for(&components),
        engine_restart: req.engine_restart,
        electron_restart: req.electron_restart,
        renderer_reload: req.renderer_reload,
        migration_required: req.migration_required,
        schema_expectation: Some(schema_expectation_for(&req).to_string()),
        // The candidate migrates forward from the schema it starts
        // on, so the pre-update schema is both the oldest the
        // candidate can open and the newest the previous release
        // can open. A candidate migration beyond this makes the
        // previous release unable to open the DB (rollback decision).
        min_compatible_schema: engine.schema_version,
        max_rollback_schema: engine.schema_version,
        // A migration implies potentially longer startup (Q6).
        long_startup: req.migration_required,
    };
    set_operation_result(&engine.conn, &operation_id, "verification", &verification)?;
    set_operation_manifest(&engine.conn, &operation_id, &manifest)?;
    // The fresh candidate wins: cancel older pre-building
    // operations so no trigger can reuse a stale candidate.
    let superseded = supersede_stale_operations(&engine.conn, &operation_id)?;
    let _ = engine.audit(
        &actor,
        "update.prepare",
        &operation_id,
        "success",
        &format!(
            "prepared update {} -> {} (tag {:?}, components {:?}, engine_restart {}, electron_restart {}, migration {})",
            current, candidate, tag, manifest.components, manifest.engine_restart, manifest.electron_restart, manifest.migration_required
        ),
    );
    Ok(json!({
        "available": true,
        "reused": false,
        "operation": operation_json(&get_operation(&engine.conn, &operation_id)?),
        "manifest": manifest,
        "changedPaths": paths,
        "supersededOperationIds": superseded,
    }))
}

/// `update.status` — the latest operation, or one by id. Read-only.
pub fn status(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (actor, proof) = require_update_auth(engine, params, "update.status")?;
    let _ = (actor, proof);
    let gate = engine.gate_state();
    let info = json!({
        "deploymentMode": gate.deployment_mode,
        // Validated: only a full 40-hex baked commit is reported;
        // a missing/invalid MOLECULE_COMMIT is null, never echoed.
        "commit": deployed_commit(),
        "publicKeyFingerprint": gate.public_key_fingerprint,
        "gate": gate.status_json(engine.denied_write_count()),
        "maintenance": engine.is_maintenance_mode(),
        "schemaVersion": engine.schema_version,
        "instanceId": engine.instance_id,
    });
    let op = match p_opt_str(params, "operationId") {
        Some(id) => Some(get_operation(&engine.conn, id)?),
        None => get_latest_operation(&engine.conn)?,
    };
    match op {
        Some(op) => Ok(json!({ "operation": operation_json(&op), "deployment": info })),
        None => Ok(json!({ "operation": Value::Null, "deployment": info })),
    }
}

/// `update.set_stage` — the supervisor records a stage transition
/// (building / preflight / migrating / rolling_back) as it
/// executes it, with an optional per-stage result JSON. The state
/// machine is enforced: no skipping, no leaving a terminal state.
pub fn set_stage(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (actor, _) = require_update_auth(engine, params, "update.set_stage")?;
    let operation_id = p_str(params, "operationId")?;
    let stage = p_str(params, "stage")?;
    // Idempotent signed replay (D2): set_stage to the current
    // stage is a no-op success.
    let current = get_operation(&engine.conn, operation_id)?;
    let op = if current.state == stage {
        current
    } else {
        transition_operation(&engine.conn, operation_id, stage, None)?
    };
    if let Some(result) = params.get("result") {
        // Map the stage to its result column where one exists.
        let result_stage = match stage {
            "building" => Some("build"),
            "preflight" => Some("preflight"),
            "migrating" => Some("migration"),
            "rolling_back" => Some("activation"),
            _ => None,
        };
        if let Some(rs) = result_stage {
            set_operation_result(&engine.conn, operation_id, rs, result)?;
        }
    }
    let _ = engine.audit(
        &actor,
        "update.set_stage",
        operation_id,
        "success",
        &format!("update stage -> {stage}"),
    );
    Ok(json!({ "operation": operation_json(&op) }))
}

/// `update.begin_maintenance` — enter maintenance mode (Q2). The
/// operation must be in `preflight` (the supervisor has built and
/// preflighted the candidate). From here the engine refuses NEW
/// workflow executions (`MAINTENANCE_MODE`) until the update is
/// promoted, rolled back, or cancelled.
pub fn begin_maintenance(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (actor, proof) = require_update_auth(engine, params, "update.begin_maintenance")?;
    let operation_id = p_str(params, "operationId")?;
    // Docker adapter #35 (D4 step 5/D6 set transition): in
    // docker-web mode the durable gate file must already be set
    // by the sidecar before maintenance is acknowledged. Electron
    // mode is unchanged (no gate file).
    if engine.is_docker_mode() {
        engine.recheck_gate();
        let gate = engine.gate_state();
        if gate.gate_present != Some(true) {
            return Err(ApiError::denied(
                "update.begin_maintenance refused: durable gate file is not set in the control volume",
            ));
        }
        if let Some(gate_op) = &gate.gate_operation_id {
            if gate_op != operation_id {
                return Err(ApiError::denied(format!(
                    "update.begin_maintenance refused: gate file names operation '{gate_op}', not '{operation_id}'"
                )));
            }
        }
    }
    // Idempotent signed replay (D2): already gated/in maintenance
    // for the same operation is a no-op success.
    let current = get_operation(&engine.conn, operation_id)?;
    let op = if current.state == "maintenance" && engine.is_maintenance_mode() {
        current
    } else {
        transition_operation(&engine.conn, operation_id, "maintenance", None)?
    };
    let _ = proof;
    engine.set_maintenance_mode(true);
    let _ = engine.audit(
        &actor,
        "update.begin_maintenance",
        operation_id,
        "success",
        "engine entered maintenance mode (new workflow executions refused)",
    );
    Ok(json!({
        "operation": operation_json(&op),
        "maintenance": true,
    }))
}

/// `update.handover` — drain + release W4 ownership (Q2). Returns
/// `{released, runningNodes, releasedInstances}`. When workflows
/// are still actively executing (`runningNodes > 0`) the handover
/// is NOT performed — the supervisor waits and retries, and defers
/// the update if the drain never completes. The state stays
/// `maintenance`; the supervisor stops the engine process after a
/// successful release and confirms the exit before starting the
/// new engine.
pub fn handover(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (actor, _) = require_update_auth(engine, params, "update.handover")?;
    let operation_id = p_str(params, "operationId")?;
    let op = get_operation(&engine.conn, operation_id)?;
    if op.state != "maintenance" {
        return Err(ApiError::validation(format!(
            "Update operation '{}' is in state '{}', not 'maintenance' (call update.begin_maintenance first)",
            operation_id, op.state
        )));
    }
    let running = running_nodes_count(engine)?;
    if running > 0 {
        return Ok(json!({
            "released": false,
            "drained": false,
            "runningNodes": running,
            "releasedInstances": 0,
            "reason": format!("{running} workflow node(s) still actively executing — drain first, never terminate mid-operation"),
        }));
    }
    let released = release_ownership(engine)?;
    let result = json!({
        "released": true,
        "drained": true,
        "runningNodes": 0,
        "releasedInstances": released,
    });
    set_operation_result(&engine.conn, operation_id, "handover", &result)?;
    let _ = engine.audit(
        &actor,
        "update.handover",
        operation_id,
        "success",
        &format!("W4 ownership released ({released} instance lease(s) expired)"),
    );
    Ok(json!({
        "released": true,
        "drained": true,
        "runningNodes": 0,
        "releasedInstances": released,
    }))
}

/// `update.health` — the layered health report (Q6). When an
/// operation id is given and the operation is in `migrating`, the
/// call moves it to `validating` (the new engine is being
/// validated); later polls only refresh the recorded result.
pub fn health(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (actor, _) = require_update_auth(engine, params, "update.health")?;
    let repo_dir = resolve_repo_dir(p_opt_str(params, "repoDir")).ok();
    let expected_commit = p_opt_str(params, "expectedCommit");
    let expected_schema = params
        .get("expectedSchema")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32);
    let report = health_report(
        engine,
        repo_dir.as_deref(),
        expected_commit,
        expected_schema,
    );
    if let Some(operation_id) = p_opt_str(params, "operationId") {
        if let Ok(op) = get_operation(&engine.conn, operation_id) {
            if op.state == "migrating" {
                let _ = transition_operation(&engine.conn, operation_id, "validating", None);
            }
            let _ = set_operation_result(
                &engine.conn,
                operation_id,
                "health",
                &serde_json::to_value(&report).unwrap_or(json!({})),
            );
        }
    }
    let _ = actor;
    Ok(json!({
        "passed": report.passed,
        "layers": report.layers,
        "schemaVersion": report.schema_version,
        "appVersion": report.app_version,
        "commit": std::env::var("MOLECULE_COMMIT").ok().filter(|v| !v.is_empty()),
        "deploymentMode": engine.gate_state().deployment_mode,
        "gated": engine.is_gated(),
        "gate": engine.gate_state().status_json(engine.denied_write_count()),
    }))
}

/// `update.rollback_decision` — the schema-aware rollback decision
/// (Q6). Pure: no state change. The supervisor calls it when the
/// candidate fails health, with the candidate's schema (from
/// `update.health`), the manifest's `max_rollback_schema`, and
/// whether the candidate accepted writes / the migration failed /
/// a verified backup exists.
pub fn rollback_decision_rpc(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (actor, _) = require_update_auth(engine, params, "update.rollback_decision")?;
    let candidate_schema = params
        .get("candidateSchema")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| ApiError::validation("Missing or invalid parameter: candidateSchema"))?
        as u32;
    let max_rollback_schema = params
        .get("maxRollbackSchema")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| ApiError::validation("Missing or invalid parameter: maxRollbackSchema"))?
        as u32;
    let candidate_accepted_writes = p_opt_bool(params, "candidateAcceptedWrites").unwrap_or(false);
    let migration_failed = p_opt_bool(params, "migrationFailed").unwrap_or(false);
    let verified_backup_available = p_opt_bool(params, "verifiedBackupAvailable").unwrap_or(false);
    let decision = rollback_decision(
        candidate_schema,
        max_rollback_schema,
        candidate_accepted_writes,
        migration_failed,
        verified_backup_available,
    );
    let _ = actor;
    Ok(json!({
        "decision": decision.as_str(),
        "ruleVersion": ROLLBACK_RULE_VERSION,
        "candidateSchema": candidate_schema,
        "maxRollbackSchema": max_rollback_schema,
        "candidateAcceptedWrites": candidate_accepted_writes,
        "migrationFailed": migration_failed,
        "verifiedBackupAvailable": verified_backup_available,
    }))
}

/// What `update.record_outcome` should do for a current state +
/// requested terminal outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordOutcomeDecision {
    /// Non-terminal: apply the transition.
    Apply,
    /// Already terminal in exactly this state: idempotent replay,
    /// succeed without moving the state or overwriting the record.
    AlreadyRecorded,
    /// Already terminal in a different state: refuse — a terminal
    /// outcome is never rewritten.
    RefuseDifferentTerminal,
}

pub fn record_outcome_decision(current_state: &str, outcome: &str) -> RecordOutcomeDecision {
    if current_state == outcome && is_terminal_state(outcome) {
        RecordOutcomeDecision::AlreadyRecorded
    } else if is_terminal_state(current_state) {
        RecordOutcomeDecision::RefuseDifferentTerminal
    } else {
        RecordOutcomeDecision::Apply
    }
}

/// `update.record_outcome` — record the terminal outcome (Q7) and
/// leave maintenance mode. `outcome` is one of `promoted`,
/// `rolled_back`, `recovery`, `failed`, `cancelled`. The state
/// machine is enforced, except that recording the SAME terminal
/// outcome again is an idempotent no-op success (signed replay
/// under a fresh sequence, supervisor retry after a lost
/// response); a different terminal outcome is refused. On
/// `promoted` / `rolled_back` the activation result is recorded;
/// on `recovery` / `failed` the failure reason is recorded (never
/// claim rollback is safe just because the old binary exists —
/// the reason says why).
pub fn record_outcome(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let (actor, _) = require_update_auth(engine, params, "update.record_outcome")?;
    let operation_id = p_str(params, "operationId")?;
    let outcome = p_str(params, "outcome")?;
    if !is_terminal_state(outcome) {
        return Err(ApiError::validation(format!(
            "Outcome '{outcome}' is not a terminal update state (promoted / rolled_back / recovery / failed / cancelled)"
        )));
    }
    let failure_reason = p_opt_str(params, "failureReason");
    let current = get_operation(&engine.conn, operation_id)?;
    let already_recorded = match record_outcome_decision(&current.state, outcome) {
        RecordOutcomeDecision::Apply => false,
        RecordOutcomeDecision::AlreadyRecorded => true,
        RecordOutcomeDecision::RefuseDifferentTerminal => {
            return Err(ApiError::validation(format!(
                "Update operation '{}' is already terminal in state '{}'; outcome '{}' refused",
                operation_id, current.state, outcome
            )));
        }
    };
    let op = if already_recorded {
        // Fill a missing activation result (crash between the
        // transition and recording it), never overwrite one.
        if matches!(outcome, "promoted" | "rolled_back") && current.activation_result.is_none() {
            let result = json!({
                "outcome": outcome,
                "failureReason": current.failure_reason,
            });
            set_operation_result(&engine.conn, operation_id, "activation", &result)?;
            get_operation(&engine.conn, operation_id)?
        } else {
            current
        }
    } else {
        let op = transition_operation(&engine.conn, operation_id, outcome, failure_reason)?;
        if matches!(outcome, "promoted" | "rolled_back") {
            let result = json!({
                "outcome": outcome,
                "failureReason": failure_reason,
            });
            set_operation_result(&engine.conn, operation_id, "activation", &result)?;
        }
        op
    };
    // Docker adapter #35 (D6): recording the outcome does NOT
    // ungate in docker-web mode — the gate file + attestation B
    // govern maintenance exit (dispatch recheck). Electron mode
    // leaves maintenance here, unchanged (also on replay).
    if !engine.is_docker_mode() {
        engine.set_maintenance_mode(false);
    }
    let _ = engine.audit(
        &actor,
        "update.record_outcome",
        operation_id,
        "success",
        &format!(
            "update outcome: {outcome}{}{}",
            failure_reason
                .map(|r| format!(" ({r})"))
                .unwrap_or_default(),
            if already_recorded {
                " (idempotent replay, already recorded)"
            } else {
                ""
            }
        ),
    );
    Ok(json!({
        "operation": operation_json(&op),
        "alreadyRecorded": already_recorded,
    }))
}

// ---------------------------------------------------------------------------
// Docker adapter #35 (D6 item 8 / D9 item 7) — atomic audit
// reconstruction after backup restore. Signed proof only. One
// BEGIN IMMEDIATE transaction: operation record + every
// reconstructed audit row (chain extended from the restored DB's
// current head inside the same transaction) + idempotency record
// + final operation state commit or roll back together. The
// existing audit hash implementation is reused; chain
// verification passes before and after or nothing commits and
// the gate stays set.
// ---------------------------------------------------------------------------

pub fn reconstruct(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    if params.get("maintenanceAuth").is_none() {
        return Err(ApiError::denied(
            "update.reconstruct requires the signed maintenance envelope",
        ));
    }
    let (actor, proof) = require_update_auth(engine, params, "update.reconstruct")?;
    if proof != "signed" {
        return Err(ApiError::denied("update.reconstruct requires signed proof"));
    }
    let operation_id = p_str(params, "operationId")?.to_string();
    let journal_hash = params
        .get("journalHash")
        .or_else(|| params.get("journalRangeHash"))
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ApiError::validation("Missing parameter: journalHash"))?
        .to_string();
    let final_state = params
        .get("finalState")
        .or_else(|| params.get("outcome"))
        .and_then(|v| v.as_str())
        .unwrap_or("rolled_back")
        .to_string();
    if !is_terminal_state(&final_state) {
        return Err(ApiError::validation(format!(
            "reconstruction finalState '{final_state}' is not terminal"
        )));
    }
    let entries = params
        .get("auditEntries")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if entries.len() > 1000 {
        return Err(ApiError::validation(
            "reconstruction auditEntries exceeds 1000 rows",
        ));
    }
    // Validate + secret-scan every row BEFORE the transaction opens.
    struct ReconRow {
        actor: String,
        action: String,
        resource: String,
        result: String,
        reason: String,
        timestamp: String,
    }
    let mut rows: Vec<ReconRow> = Vec::new();
    for entry in &entries {
        let field = |key: &str, default: &str| -> String {
            entry
                .get(key)
                .and_then(|v| v.as_str())
                .filter(|v| !v.is_empty())
                .unwrap_or(default)
                .to_string()
        };
        let mut reason = field("reason", "");
        if !reason.contains("reconstructed-from-journal") {
            reason = if reason.is_empty() {
                "reconstructed-from-journal".to_string()
            } else {
                format!("[reconstructed-from-journal] {reason}")
            };
        }
        let row = ReconRow {
            actor: field("actor", UPDATE_ACTOR_ID),
            action: field("action", "update.reconstruct"),
            resource: field("resource", &operation_id),
            result: field("result", "success"),
            reason,
            timestamp: field("timestamp", &now_str()),
        };
        if chrono::DateTime::parse_from_rfc3339(&row.timestamp).is_err() {
            return Err(ApiError::validation(
                "reconstruction audit timestamp is not RFC 3339",
            ));
        }
        crate::secret_scan::validate_audit_content(
            &row.actor,
            &row.action,
            &row.resource,
            &row.result,
            &row.reason,
        )?;
        rows.push(row);
    }
    // Chain must verify on the restored DB before reconstruction.
    let (valid, _checked, first_bad) = engine.verify_audit_chain().map_err(ApiError::from)?;
    if !valid {
        return Err(ApiError::denied(format!(
            "audit chain verification failed on the restored database (first bad row {:?}); reconstruction refused, gate stays set",
            first_bad
        )));
    }
    let idempotency_key = format!("update_recon:{operation_id}");
    if let Some(existing) =
        Engine::get_setting(&engine.conn, &idempotency_key).map_err(ApiError::from)?
    {
        if existing == journal_hash {
            let op = get_operation(&engine.conn, &operation_id).ok();
            return Ok(json!({
                "reconstructed": false,
                "alreadyApplied": true,
                "operation": op.as_ref().map(operation_json),
                "auditRowsAppended": 0,
            }));
        }
        return Err(ApiError::denied(
            "reconstruction idempotency record exists for a different journal range; refusing",
        ));
    }
    let op_params = params
        .get("operation")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let op_str = |key: &str| -> Option<String> {
        op_params
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string())
            .or_else(|| {
                params
                    .get(key)
                    .and_then(|v| v.as_str())
                    .filter(|v| !v.is_empty())
                    .map(|v| v.to_string())
            })
    };
    let backup_hash = op_str("backupHash").or_else(|| op_str("restoredBackupHash"));
    let failure_reason = op_str("failureReason").or_else(|| {
        backup_hash
            .as_ref()
            .map(|h| format!("reconstructed from journal; restored backup {h}"))
    });

    let conn = &engine.conn;
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let tx_result = (|| -> Result<usize, ApiError> {
        // Operation record: create or advance to the final state.
        let existing_state: Option<String> = conn
            .query_row(
                "SELECT state FROM update_operations WHERE operation_id = ?1",
                params![operation_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        let now = now_str();
        match existing_state {
            None => {
                conn.execute(
                    "INSERT INTO update_operations(operation_id, state, requested_by, requested_at, remote_url, branch, previous_commit, candidate_commit, tag, verification_result, build_result, preflight_result, migration_result, handover_result, health_result, activation_result, failure_reason, manifest_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, NULL, NULL, NULL, NULL, NULL, ?10, ?11, NULL, ?4, ?4)",
                    params![
                        operation_id,
                        final_state,
                        op_str("requestedBy").unwrap_or_else(|| UPDATE_ACTOR_ID.to_string()),
                        op_str("requestedAt").unwrap_or_else(|| now.clone()),
                        op_str("remoteUrl").unwrap_or_else(canonical_remote),
                        op_str("branch").unwrap_or_else(|| CANONICAL_BRANCH.to_string()),
                        op_str("previousCommit"),
                        op_str("candidateCommit"),
                        op_str("tag"),
                        serde_json::to_string(&json!({
                            "outcome": final_state,
                            "reconstructedFromJournal": true,
                            "backupHash": backup_hash,
                            "journalHash": journal_hash,
                        }))
                        .map_err(ApiError::from)?,
                        failure_reason,
                    ],
                )
                .map_err(ApiError::from)?;
            }
            Some(state) if is_terminal_state(&state) && state != final_state => {
                return Err(ApiError::denied(format!(
                    "operation '{operation_id}' is already terminal in state '{state}'; reconstruction to '{final_state}' refused"
                )));
            }
            Some(_) => {
                conn.execute(
                    "UPDATE update_operations SET state = ?1, failure_reason = COALESCE(?2, failure_reason), updated_at = ?3 WHERE operation_id = ?4",
                    params![final_state, failure_reason, now, operation_id],
                )
                .map_err(ApiError::from)?;
            }
        }
        // Audit rows: chain extended from the current head inside
        // this same transaction.
        let mut prev_hash: String = conn
            .query_row(
                "SELECT hash FROM audit ORDER BY rowid DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?
            .unwrap_or_else(|| "GENESIS".to_string());
        for row in &rows {
            let hash = Engine::audit_hash(
                &row.actor,
                &row.action,
                &row.resource,
                &row.timestamp,
                &row.result,
                &row.reason,
                &prev_hash,
            );
            conn.execute(
                "INSERT INTO audit(id, actor, action, resource, timestamp, result, reason, prev_hash, hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    crypto::new_uuid(),
                    row.actor,
                    row.action,
                    row.resource,
                    row.timestamp,
                    row.result,
                    row.reason,
                    prev_hash,
                    hash,
                ],
            )
            .map_err(ApiError::from)?;
            prev_hash = hash;
        }
        // Idempotency record inside the same transaction.
        conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2)",
            params![idempotency_key, journal_hash],
        )
        .map_err(ApiError::from)?;
        // Chain verification inside the transaction, before commit.
        let (valid, _checked, _bad) = engine.verify_audit_chain().map_err(ApiError::from)?;
        if !valid {
            return Err(ApiError::denied(
                "audit chain verification failed during reconstruction; rolled back",
            ));
        }
        Ok(rows.len())
    })();
    match tx_result {
        Ok(appended) => {
            conn.execute_batch("COMMIT").map_err(ApiError::from)?;
            let (valid, checked, _bad) = engine.verify_audit_chain().map_err(ApiError::from)?;
            if !valid {
                return Err(ApiError::denied(
                    "audit chain verification failed after reconstruction commit; gate stays set, recovery required",
                ));
            }
            let _ = engine.audit(
                &actor,
                "update.reconstruct",
                &operation_id,
                "success",
                &format!(
                    "reconstructed {appended} audit row(s) from journal (proof signed); chain verified ({checked} rows)"
                ),
            );
            let op = get_operation(&engine.conn, &operation_id)?;
            Ok(json!({
                "reconstructed": true,
                "alreadyApplied": false,
                "operation": operation_json(&op),
                "auditRowsAppended": appended,
            }))
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// Docker adapter #35 (D9 item 4) — CLI helper modes. Executed in
// production only by the trusted helper image; the same modes in
// the candidate binary do not make candidate code a trusted
// executor.
// ---------------------------------------------------------------------------

/// `--backup-db <src> <dst>`: SQLite Online Backup API from a
/// read-only source, fsync file + directory, JSON result with
/// hash/size/schema. Refuses to overwrite an existing destination.
pub fn backup_db_cli(src: &Path, dst: &Path) -> Result<Value, String> {
    // O_EXCL pre-create at the artifact contract mode 0640: a
    // symlink (even broken) or existing file at dst is refused,
    // never followed/overwritten, and there is no window where the
    // backup exists other-readable or sidecar-unreadable (0600
    // helper-owned locked the sidecar's group verify/delete out).
    // SQLite accepts the 0-byte file as an empty database.
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o640);
        }
        opts.open(dst).map_err(|e| {
            format!(
                "backup destination {} already exists or cannot be created exclusively: {e}",
                dst.display()
            )
        })?;
    }
    let src_conn = crate::docker_gate::open_readonly(src)?;
    let mut dst_conn = rusqlite::Connection::open(dst)
        .map_err(|e| format!("cannot create backup {}: {e}", dst.display()))?;
    {
        let backup = rusqlite::backup::Backup::new(&src_conn, &mut dst_conn)
            .map_err(|e| format!("backup init failed: {e}"))?;
        backup
            .run_to_completion(100, std::time::Duration::from_millis(10), None)
            .map_err(|e| format!("backup failed: {e}"))?;
    }
    drop(dst_conn);
    drop(src_conn);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dst, std::fs::Permissions::from_mode(0o640))
            .map_err(|e| format!("cannot chmod backup {} to 0640: {e}", dst.display()))?;
    }
    // fsync the file and its directory after the final mode lands.
    let file = std::fs::File::open(dst).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    if let Some(parent) = dst.parent() {
        if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    let meta = std::fs::symlink_metadata(dst).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!("backup {} is not a regular file", dst.display()));
    }
    #[cfg(unix)]
    let (uid, gid, mode) = {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        (meta.uid(), meta.gid(), meta.permissions().mode() & 0o777)
    };
    #[cfg(not(unix))]
    let (uid, gid, mode) = (0u32, 0u32, 0o640u32);
    if mode != 0o640 {
        return Err(format!(
            "backup {} mode {mode:o} != 0640 artifact contract",
            dst.display()
        ));
    }
    let bytes = std::fs::read(dst).map_err(|e| e.to_string())?;
    let schema = db_schema_version_cli(dst)?;
    Ok(json!({
        "ok": true,
        "path": dst.display().to_string(),
        "sha256": crate::docker_gate::sha256_hex_bytes(&bytes),
        "sizeBytes": bytes.len(),
        "schemaVersion": schema,
        "uid": uid,
        "gid": gid,
        "mode": mode,
    }))
}

/// `--db-schema-version <path>`: read-only MAX(version).
pub fn db_schema_version_cli(path: &Path) -> Result<i64, String> {
    let conn = crate::docker_gate::open_readonly(path)?;
    let ev = crate::docker_gate::db_evidence_from_conn(&conn);
    if let Some(err) = ev.error {
        return Err(err);
    }
    Ok(ev.schema_version.unwrap_or(0))
}

/// `--db-operation-evidence <path>`: helper-readonly evidence for
/// the sidecar's attestation (latest operation, schema, instance).
pub fn db_operation_evidence_cli(path: &Path) -> Result<Value, String> {
    let conn = crate::docker_gate::open_readonly(path)?;
    let ev = crate::docker_gate::db_evidence_from_conn(&conn);
    if let Some(err) = ev.error {
        return Err(err);
    }
    let state = ev.latest_state_or_none().to_string();
    Ok(json!({
        "operationId": ev.latest_operation_id,
        "operationState": state,
        "operationTerminal": state == "none" || is_terminal_state(&state),
        "schemaVersion": ev.schema_version.unwrap_or(0),
        "instanceId": ev.instance_id,
        "source": "helper-readonly",
        "observedAt": now_str(),
    }))
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir() -> std::path::PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let d =
            std::env::temp_dir().join(format!("molecule-update-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn git(repo: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .expect("git must be available for update tests");
        assert!(
            out.status.success(),
            "git {} failed in {}: {}",
            args.join(" "),
            repo.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// A temp repo with one commit on `main` (plus a package.json).
    fn init_repo() -> std::path::PathBuf {
        let d = temp_dir();
        git(&d, &["init", "-b", "main"]);
        git(&d, &["config", "user.email", "test@example.com"]);
        git(&d, &["config", "user.name", "Update Test"]);
        std::fs::write(
            d.join("package.json"),
            "{\"name\":\"molecule\",\"version\":\"0.1.0\"}",
        )
        .unwrap();
        git(&d, &["add", "."]);
        git(&d, &["commit", "-m", "initial"]);
        d
    }

    #[test]
    fn supersede_cancels_stale_prebuilding_only() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE update_operations (operation_id TEXT PRIMARY KEY, state TEXT NOT NULL, \
             requested_by TEXT NOT NULL, requested_at TEXT NOT NULL, remote_url TEXT NOT NULL, \
             branch TEXT NOT NULL, previous_commit TEXT, candidate_commit TEXT, tag TEXT, \
             verification_result TEXT, build_result TEXT, preflight_result TEXT, \
             migration_result TEXT, handover_result TEXT, health_result TEXT, \
             activation_result TEXT, failure_reason TEXT, manifest_json TEXT, \
             created_at TEXT NOT NULL, updated_at TEXT NOT NULL);",
        )
        .unwrap();
        let mk = |state: &str| {
            let id = create_operation(&conn, "admin", "https://example.invalid/r", "main", None)
                .unwrap();
            // Walk forward one legal step at a time to the target.
            let path: &[&str] = match state {
                "requested" => &[],
                "verifying" => &["fetching", "verifying"],
                "building" => &["fetching", "verifying", "building"],
                "failed" => &["failed"],
                _ => unreachable!(),
            };
            for s in path {
                transition_operation(&conn, &id, s, None).unwrap();
            }
            id
        };
        let stale_verifying = mk("verifying");
        let stale_requested = mk("requested");
        // Only pre-building rows untouched for over the stale
        // threshold may be superseded; backdate these two.
        let old = (chrono::Utc::now()
            - chrono::Duration::seconds(PREBUILDING_STALE_AFTER_SECS + 60))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        for id in [&stale_verifying, &stale_requested] {
            conn.execute(
                "UPDATE update_operations SET updated_at = ?1 WHERE operation_id = ?2",
                params![old, id],
            )
            .unwrap();
        }
        let in_flight = mk("building");
        let terminal = mk("failed");
        let keep = mk("verifying");
        let superseded = supersede_stale_operations(&conn, &keep).unwrap();
        assert_eq!(
            superseded,
            vec![stale_verifying.clone(), stale_requested.clone()]
        );
        assert_eq!(
            get_operation(&conn, &stale_verifying).unwrap().state,
            "cancelled"
        );
        assert_eq!(
            get_operation(&conn, &stale_requested).unwrap().state,
            "cancelled"
        );
        assert_eq!(get_operation(&conn, &in_flight).unwrap().state, "building");
        assert_eq!(get_operation(&conn, &terminal).unwrap().state, "failed");
        assert_eq!(get_operation(&conn, &keep).unwrap().state, "verifying");
        assert!(get_operation(&conn, &stale_verifying)
            .unwrap()
            .failure_reason
            .unwrap()
            .contains(&keep));
    }

    #[test]
    fn classify_path_docs_tests_renderer_engine_migrations_unknown() {
        assert_eq!(classify_path("README.md"), Component::Docs);
        assert_eq!(
            classify_path("docs/schema/01-json-rpc-methods.md"),
            Component::Docs
        );
        assert_eq!(classify_path("rust/tests/foo_tests.rs"), Component::Tests);
        assert_eq!(classify_path("rust/src/engine.rs"), Component::Engine);
        assert_eq!(
            classify_path("rust/src/migrations.rs"),
            Component::Migrations
        );
        assert_eq!(
            classify_path("rust/migrations/001.sql"),
            Component::Migrations
        );
        assert_eq!(
            classify_path("src/renderer/pages/Settings.tsx"),
            Component::Renderer
        );
        assert_eq!(classify_path("src/main/bridge.ts"), Component::ElectronMain);
        assert_eq!(classify_path("src/preload/preload.ts"), Component::Preload);
        assert_eq!(
            classify_path("src/shared/ipc.ts"),
            Component::SharedContracts
        );
        assert_eq!(classify_path("Cargo.toml"), Component::EngineDeps);
        assert_eq!(classify_path("rust/Cargo.lock"), Component::EngineDeps);
        assert_eq!(classify_path("package.json"), Component::BuildConfig);
        assert_eq!(classify_path("vite.config.ts"), Component::BuildConfig);
        assert_eq!(classify_path("random/file.txt"), Component::Unknown);
        assert_eq!(classify_path(""), Component::Unknown);
    }

    #[test]
    fn classify_changed_paths_docs_and_tests_need_no_restart() {
        let (components, req) =
            classify_changed_paths(&["README.md".to_string(), "rust/tests/x.rs".to_string()]);
        assert!(components.contains(&Component::Docs));
        assert!(components.contains(&Component::Tests));
        assert!(!req.engine_restart);
        assert!(!req.electron_restart);
        assert!(!req.renderer_reload);
        assert!(!req.migration_required);
    }

    #[test]
    fn classify_changed_paths_engine_needs_engine_restart() {
        let (components, req) = classify_changed_paths(&["rust/src/engine.rs".to_string()]);
        assert!(components.contains(&Component::Engine));
        assert!(req.engine_restart);
        assert!(!req.electron_restart);
        assert!(!req.migration_required);
    }

    #[test]
    fn classify_changed_paths_migrations_need_engine_restart_and_migration() {
        let (components, req) = classify_changed_paths(&["rust/src/migrations.rs".to_string()]);
        assert!(components.contains(&Component::Migrations));
        assert!(req.engine_restart);
        assert!(req.migration_required);
    }

    #[test]
    fn classify_changed_paths_unknown_is_conservative_full_restart() {
        let (components, req) = classify_changed_paths(&["some/new/file.bin".to_string()]);
        assert!(components.contains(&Component::Unknown));
        assert!(req.engine_restart);
        assert!(req.electron_restart);
        assert!(req.renderer_reload);
        assert!(req.migration_required);
    }

    #[test]
    fn schema_expectation_unknown_for_migrations_and_unknown_unchanged_otherwise() {
        let (_, req) = classify_changed_paths(&["rust/src/migrations.rs".to_string()]);
        assert_eq!(schema_expectation_for(&req), "unknown");
        let (_, req) = classify_changed_paths(&["some/new/file.bin".to_string()]);
        assert_eq!(schema_expectation_for(&req), "unknown");
        let (_, req) = classify_changed_paths(&["rust/src/engine.rs".to_string()]);
        assert_eq!(schema_expectation_for(&req), "unchanged");
        // Legacy manifest JSON without the field still parses, and
        // re-serializes without inventing an expectation.
        let legacy: ReleaseManifest = serde_json::from_str(
            r#"{"version":"0.1.0","commit":"a","previousCommit":"b","components":["engine"],
                "buildTargets":["cargo"],"engineRestart":true,"electronRestart":false,
                "rendererReload":false,"migrationRequired":false,"minCompatibleSchema":30,
                "maxRollbackSchema":30,"longStartup":false}"#,
        )
        .unwrap();
        assert_eq!(legacy.schema_expectation, None);
        assert!(!serde_json::to_string(&legacy)
            .unwrap()
            .contains("schemaExpectation"));
    }

    #[test]
    fn classify_changed_paths_renderer_only_needs_reload() {
        let (components, req) =
            classify_changed_paths(&["src/renderer/pages/Settings.tsx".to_string()]);
        assert!(components.contains(&Component::Renderer));
        assert!(!req.engine_restart);
        assert!(!req.electron_restart);
        assert!(req.renderer_reload);
    }

    #[test]
    fn classify_changed_paths_mixed_engine_and_renderer() {
        let (components, req) = classify_changed_paths(&[
            "rust/src/engine.rs".to_string(),
            "src/renderer/pages/Settings.tsx".to_string(),
        ]);
        assert!(components.contains(&Component::Engine));
        assert!(components.contains(&Component::Renderer));
        assert!(req.engine_restart);
        assert!(req.renderer_reload);
    }

    #[test]
    fn classify_changed_paths_empty_is_no_restart() {
        let (components, req) = classify_changed_paths(&[]);
        assert!(components.is_empty());
        assert!(!req.engine_restart);
        assert!(!req.electron_restart);
        assert!(!req.renderer_reload);
        assert!(!req.migration_required);
    }

    #[test]
    fn build_targets_cover_engine_and_renderer() {
        let (components, _) = classify_changed_paths(&["rust/src/engine.rs".to_string()]);
        let targets = build_targets_for(&components);
        assert_eq!(targets, vec!["cargo".to_string()]);
        let (components, _) = classify_changed_paths(&["src/renderer/App.tsx".to_string()]);
        let targets = build_targets_for(&components);
        assert_eq!(targets, vec!["npm".to_string()]);
        let (components, _) = classify_changed_paths(&[
            "rust/src/engine.rs".to_string(),
            "src/renderer/App.tsx".to_string(),
        ]);
        let targets = build_targets_for(&components);
        assert_eq!(targets, vec!["npm".to_string(), "cargo".to_string()]);
        let (components, _) = classify_changed_paths(&["README.md".to_string()]);
        assert!(build_targets_for(&components).is_empty());
    }

    #[test]
    fn can_transition_forward_only_and_terminal_blocked() {
        assert!(can_transition("requested", "fetching"));
        assert!(can_transition("fetching", "verifying"));
        assert!(can_transition("verifying", "building"));
        assert!(can_transition("building", "preflight"));
        assert!(can_transition("preflight", "maintenance"));
        assert!(can_transition("maintenance", "migrating"));
        assert!(can_transition("migrating", "validating"));
        assert!(can_transition("validating", "promoted"));
        assert!(can_transition("validating", "rolling_back"));
        assert!(can_transition("rolling_back", "rolled_back"));
        // Terminal targets from any non-terminal state.
        assert!(can_transition("fetching", "failed"));
        assert!(can_transition("maintenance", "cancelled"));
        assert!(can_transition("validating", "recovery"));
        // No skipping, no leaving a terminal state, no self-loops.
        assert!(!can_transition("requested", "verifying"));
        assert!(!can_transition("promoted", "failed"));
        assert!(!can_transition("failed", "requested"));
        assert!(!can_transition("validating", "validating"));
        assert!(!can_transition("bogus", "fetching"));
        assert!(!can_transition("requested", "bogus"));
    }

    #[test]
    fn is_terminal_state_covers_all_terminal_stages() {
        for s in ["promoted", "rolled_back", "recovery", "failed", "cancelled"] {
            assert!(is_terminal_state(s), "{s} should be terminal");
        }
        for s in [
            "requested",
            "fetching",
            "verifying",
            "building",
            "preflight",
            "maintenance",
            "migrating",
            "validating",
            "rolling_back",
        ] {
            assert!(!is_terminal_state(s), "{s} should not be terminal");
        }
    }

    #[test]
    fn rollback_decision_accepted_writes_means_recovery() {
        assert_eq!(
            rollback_decision(27, 26, true, false, true),
            RollbackDecision::Recovery
        );
        // Even a migration failure cannot restore a backup once
        // the candidate accepted real writes.
        assert_eq!(
            rollback_decision(27, 26, true, true, true),
            RollbackDecision::Recovery
        );
    }

    #[test]
    fn rollback_decision_migration_failure_restarts_previous() {
        assert_eq!(
            rollback_decision(27, 26, false, true, false),
            RollbackDecision::RestartPrevious
        );
    }

    #[test]
    fn rollback_decision_compatible_schema_restarts_previous() {
        // Candidate schema <= max the previous release can open.
        assert_eq!(
            rollback_decision(26, 26, false, false, false),
            RollbackDecision::RestartPrevious
        );
        assert_eq!(
            rollback_decision(25, 26, false, false, false),
            RollbackDecision::RestartPrevious
        );
    }

    #[test]
    fn rollback_decision_incompatible_schema_needs_verified_backup() {
        assert_eq!(
            rollback_decision(27, 26, false, false, true),
            RollbackDecision::RestoreBackupThenRestartPrevious
        );
        // No verified backup -> recovery (never claim a rollback
        // is safe just because the old binary exists).
        assert_eq!(
            rollback_decision(27, 26, false, false, false),
            RollbackDecision::Recovery
        );
    }

    #[test]
    fn validate_tag_accepts_plain_names_and_rejects_tricks() {
        assert!(validate_tag("v1.2.3").is_ok());
        assert!(validate_tag("release-2026-12").is_ok());
        for bad in [
            "", "../x", "a b", "a/b", "a:b", "a?b", "a*b", "a[b", "a\\b", "-x", ".x", "a..b",
            "a.lock",
        ] {
            assert!(validate_tag(bad).is_err(), "'{bad}' should be rejected");
        }
    }

    #[test]
    fn verify_db_file_accepts_valid_and_rejects_missing_and_corrupt() {
        // Valid: create a real SQLite file.
        let d = temp_dir();
        let path = d.join("test.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT)", [])
                .unwrap();
            conn.execute("INSERT INTO t (v) VALUES ('hello')", [])
                .unwrap();
        }
        assert!(verify_db_file(&path).0);
        // Missing file.
        assert!(!verify_db_file(&d.join("nope.db")).0);
        // Corrupt: not a SQLite file.
        let corrupt = d.join("corrupt.db");
        std::fs::write(&corrupt, b"this is not a sqlite database at all").unwrap();
        assert!(!verify_db_file(&corrupt).0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn git_helpers_current_commit_clean_tree_fast_forward_and_changed_paths() {
        let repo = init_repo();
        let head = current_commit(&repo).unwrap();
        assert_eq!(head.len(), 40);
        assert!(is_clean_tree(&repo).unwrap());
        // A second commit on main: fast-forward from head.
        let _ = std::fs::create_dir_all(repo.join("rust"));
        std::fs::write(repo.join("rust").join("x.rs"), "fn main() {}").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "second"]);
        let head2 = current_commit(&repo).unwrap();
        assert_ne!(head, head2);
        assert!(is_fast_forward(&repo, &head, &head2).unwrap());
        assert!(!is_fast_forward(&repo, &head2, &head).unwrap());
        let paths = changed_paths(&repo, &head, &head2).unwrap();
        assert!(paths.contains(&"rust/x.rs".to_string()));
        // Dirty tree.
        std::fs::write(repo.join("package.json"), "{\"version\":\"9.9.9\"}").unwrap();
        assert!(!is_clean_tree(&repo).unwrap());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn git_helpers_resolve_tag_and_reject_non_canonical_remote() {
        let repo = init_repo();
        let head = current_commit(&repo).unwrap();
        git(&repo, &["tag", "v1.2.3"]);
        assert_eq!(resolve_tag(&repo, "v1.2.3").unwrap(), head);
        assert!(resolve_tag(&repo, "nope").is_err());
        // A non-canonical remote is rejected.
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/other/fork.git",
            ],
        );
        assert!(verify_remote(&repo).is_err());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn git_helpers_fetch_and_ls_remote_from_local_bare_origin() {
        // A local bare repo as `origin` (offline): the fetch +
        // ls-remote path works end to end.
        let src = init_repo();
        let bare = temp_dir().join("origin.git");
        git(
            &src,
            &[
                "clone",
                "--bare",
                src.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        let clone = temp_dir().join("clone");
        git(
            &src,
            &["clone", bare.to_str().unwrap(), clone.to_str().unwrap()],
        );
        git(&clone, &["config", "user.email", "test@example.com"]);
        git(&clone, &["config", "user.name", "Update Test"]);
        let current = current_commit(&clone).unwrap();
        // Advance the bare origin: commit on the source, push.
        // (`init_repo` never added an origin, so point the source
        // at the bare repo first.)
        git(&src, &["remote", "add", "origin", bare.to_str().unwrap()]);
        std::fs::write(src.join("README.md"), "# New\n").unwrap();
        git(&src, &["add", "."]);
        git(&src, &["commit", "-m", "advance origin"]);
        git(&src, &["push", "origin", "main"]);
        let candidate = ls_remote_candidate(&clone).unwrap();
        assert_ne!(candidate, current);
        let fetched = fetch_candidate(&clone).unwrap();
        assert_eq!(fetched, candidate);
        assert!(is_fast_forward(&clone, &current, &candidate).unwrap());
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&bare);
        let _ = std::fs::remove_dir_all(&clone);
    }

    #[test]
    fn deployed_commit_parse_requires_full_hex() {
        let full = "7b384d29e2e6662ec8e3550405170cedd5472701";
        assert_eq!(parse_deployed_commit(Some(full)).as_deref(), Some(full));
        assert_eq!(
            parse_deployed_commit(Some(" 7B384D29E2E6662EC8E3550405170CEDD5472701 ")).as_deref(),
            Some(full)
        );
        assert_eq!(parse_deployed_commit(Some("78b3a62")), None);
        assert_eq!(parse_deployed_commit(Some("")), None);
        assert_eq!(parse_deployed_commit(None), None);
        assert_eq!(
            parse_deployed_commit(Some("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz")),
            None
        );
    }

    fn operations_conn() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE update_operations (operation_id TEXT PRIMARY KEY, state TEXT NOT NULL, \
             requested_by TEXT NOT NULL, requested_at TEXT NOT NULL, remote_url TEXT NOT NULL, \
             branch TEXT NOT NULL, previous_commit TEXT, candidate_commit TEXT, tag TEXT, \
             verification_result TEXT, build_result TEXT, preflight_result TEXT, \
             migration_result TEXT, handover_result TEXT, health_result TEXT, \
             activation_result TEXT, failure_reason TEXT, manifest_json TEXT, \
             created_at TEXT NOT NULL, updated_at TEXT NOT NULL);",
        )
        .unwrap();
        conn
    }

    fn walk_to(conn: &rusqlite::Connection, id: &str, state: &str) {
        let path: &[&str] = match state {
            "requested" => &[],
            "fetching" => &["fetching"],
            "verifying" => &["fetching", "verifying"],
            "building" => &["fetching", "verifying", "building"],
            "preflight" => &["fetching", "verifying", "building", "preflight"],
            "failed" => &["failed"],
            _ => unreachable!(),
        };
        for s in path {
            transition_operation(conn, id, s, None).unwrap();
        }
    }

    #[test]
    fn beyond_verifying_blocks_check_and_prepare_only_when_in_flight() {
        for s in [
            "building",
            "preflight",
            "maintenance",
            "migrating",
            "validating",
            "rolling_back",
        ] {
            assert!(is_beyond_verifying(s), "{s} should block");
        }
        for s in [
            "requested",
            "fetching",
            "verifying",
            "promoted",
            "rolled_back",
            "recovery",
            "failed",
            "cancelled",
            "bogus",
        ] {
            assert!(!is_beyond_verifying(s), "{s} should not block");
        }
        let conn = operations_conn();
        let verifying =
            create_operation(&conn, "admin", CANONICAL_REMOTE_URL, "main", None).unwrap();
        walk_to(&conn, &verifying, "verifying");
        assert!(blocking_operation(&conn).unwrap().is_none());
        assert!(refuse_if_update_in_flight(&conn, "update.check").is_ok());
        let building =
            create_operation(&conn, "admin", CANONICAL_REMOTE_URL, "main", None).unwrap();
        walk_to(&conn, &building, "building");
        assert_eq!(
            blocking_operation(&conn).unwrap().unwrap().operation_id,
            building
        );
        for method in ["update.check", "update.prepare"] {
            let err = refuse_if_update_in_flight(&conn, method).unwrap_err();
            assert!(err.message.contains(&building), "{}", err.message);
            assert!(err.message.contains("building"), "{}", err.message);
        }
        // The in-flight operation is untouched by the refusal.
        assert_eq!(get_operation(&conn, &building).unwrap().state, "building");
    }

    #[test]
    fn fresh_nonterminal_blocks_duplicate_prepare_until_stale_or_terminal() {
        // Live 2026-12-07: a duplicate verifying operation created
        // during a running build became the latest row and broke
        // the attestation binding. Prepare must reuse an exact
        // verifying operation or refuse — never create a second
        // row beside a fresh non-terminal one, and never
        // supersede-cancel a fresh one.
        let conn = operations_conn();
        let verifying =
            create_operation(&conn, "admin", CANONICAL_REMOTE_URL, "main", None).unwrap();
        walk_to(&conn, &verifying, "verifying");
        // Fresh verifying blocks a duplicate prepare...
        let err = refuse_if_fresh_nonterminal(&conn, "update.prepare", None).unwrap_err();
        assert!(err.message.contains(&verifying), "{}", err.message);
        assert!(err.message.contains("verifying"), "{}", err.message);
        // ...unless it is the exact operation being reused.
        assert!(refuse_if_fresh_nonterminal(&conn, "update.prepare", Some(&verifying)).is_ok());
        // A fresh verifying row is never supersede-cancelled.
        let keep = create_operation(&conn, "admin", CANONICAL_REMOTE_URL, "main", None).unwrap();
        walk_to(&conn, &keep, "verifying");
        assert!(supersede_stale_operations(&conn, &keep).unwrap().is_empty());
        assert_eq!(get_operation(&conn, &verifying).unwrap().state, "verifying");
        // Once stale (untouched > threshold) it no longer blocks
        // and may be superseded.
        let old = (chrono::Utc::now()
            - chrono::Duration::seconds(PREBUILDING_STALE_AFTER_SECS + 60))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        conn.execute(
            "UPDATE update_operations SET updated_at = ?1 WHERE operation_id = ?2",
            params![old, verifying],
        )
        .unwrap();
        assert!(prebuilding_is_stale(
            &get_operation(&conn, &verifying).unwrap(),
            chrono::Utc::now().timestamp()
        ));
        assert_eq!(
            fresh_nonterminal_operation(&conn, None)
                .unwrap()
                .unwrap()
                .operation_id,
            keep
        );
        assert_eq!(
            supersede_stale_operations(&conn, &keep).unwrap(),
            vec![verifying.clone()]
        );
        assert_eq!(get_operation(&conn, &verifying).unwrap().state, "cancelled");
        // Beyond verifying blocks at any age, even backdated.
        transition_operation(&conn, &keep, "building", None).unwrap();
        conn.execute(
            "UPDATE update_operations SET updated_at = ?1 WHERE operation_id = ?2",
            params![old, keep],
        )
        .unwrap();
        assert!(!prebuilding_is_stale(
            &get_operation(&conn, &keep).unwrap(),
            chrono::Utc::now().timestamp()
        ));
        assert!(refuse_if_fresh_nonterminal(&conn, "update.prepare", None).is_err());
        // Terminal operations never block.
        transition_operation(&conn, &keep, "failed", Some("done")).unwrap();
        assert!(refuse_if_fresh_nonterminal(&conn, "update.prepare", None).is_ok());
    }

    #[test]
    fn guarded_create_is_atomic_against_fresh_nonterminal() {
        let conn = operations_conn();
        let first = create_operation_if_no_fresh_nonterminal(
            &conn, "admin", CANONICAL_REMOTE_URL, "main", None).unwrap();
        walk_to(&conn, &first, "verifying");
        // A concurrent/duplicate prepare cannot insert a second
        // non-terminal row; the refusal leaves exactly one row.
        let err = create_operation_if_no_fresh_nonterminal(
            &conn, "admin", CANONICAL_REMOTE_URL, "main", None).unwrap_err();
        assert!(err.message.contains(&first), "{}", err.message);
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM update_operations", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
        // Once terminal, creation succeeds again.
        transition_operation(&conn, &first, "cancelled", Some("done")).unwrap();
        assert!(create_operation_if_no_fresh_nonterminal(
            &conn, "admin", CANONICAL_REMOTE_URL, "main", None).is_ok());
    }

    #[test]
    fn reusable_verifying_requires_exact_candidate_previous_and_manifest() {
        let conn = operations_conn();
        let candidate = "a".repeat(40);
        let previous = "b".repeat(40);
        let manifest = ReleaseManifest {
            version: "0.1.0".to_string(),
            commit: candidate.clone(),
            previous_commit: previous.clone(),
            components: vec!["engine".to_string()],
            build_targets: vec!["cargo".to_string()],
            engine_restart: true,
            electron_restart: false,
            renderer_reload: false,
            migration_required: false,
            schema_expectation: Some("unchanged".to_string()),
            min_compatible_schema: 30,
            max_rollback_schema: 30,
            long_startup: false,
        };
        let id = create_operation(&conn, "admin", CANONICAL_REMOTE_URL, "main", None).unwrap();
        walk_to(&conn, &id, "verifying");
        // No manifest yet (crash window): not reusable.
        assert!(reusable_verifying_operation(
            &conn,
            &candidate,
            &previous,
            None,
            CANONICAL_REMOTE_URL_BARE,
            30
        )
        .unwrap()
        .is_none());
        set_operation_manifest(&conn, &id, &manifest).unwrap();
        // Exact match (bare remote form counts as the same remote).
        let found = reusable_verifying_operation(
            &conn,
            &candidate,
            &previous,
            None,
            CANONICAL_REMOTE_URL_BARE,
            30,
        )
        .unwrap()
        .unwrap();
        assert_eq!(found.operation_id, id);
        // Any mismatch refuses reuse.
        for (cand, prev, tag, schema) in [
            ("c".repeat(40), previous.clone(), None, 30),
            (candidate.clone(), "c".repeat(40), None, 30),
            (candidate.clone(), previous.clone(), Some("v1"), 30),
            (candidate.clone(), previous.clone(), None, 31),
        ] {
            assert!(reusable_verifying_operation(
                &conn,
                &cand,
                &prev,
                tag,
                CANONICAL_REMOTE_URL,
                schema
            )
            .unwrap()
            .is_none());
        }
        // Once it moves beyond verifying it is in flight, not reusable.
        transition_operation(&conn, &id, "building", None).unwrap();
        assert!(reusable_verifying_operation(
            &conn,
            &candidate,
            &previous,
            None,
            CANONICAL_REMOTE_URL,
            30
        )
        .unwrap()
        .is_none());
    }

    #[test]
    fn resolve_current_commit_docker_invalid_fails_closed_no_repo_fallback() {
        let full = "7b384d29e2e6662ec8e3550405170cedd5472701";
        // Docker + valid baked commit: used, repo never consulted.
        assert_eq!(
            resolve_current_commit(true, Some(full), || panic!("repo fallback consulted")).unwrap(),
            full
        );
        // Docker + missing/invalid: error, repo never consulted.
        for raw in [None, Some(""), Some("78b3a62"), Some("testcommit123")] {
            let err = resolve_current_commit(true, raw, || panic!("repo fallback consulted"))
                .unwrap_err();
            assert!(err.message.contains("MOLECULE_COMMIT"), "{}", err.message);
        }
        // Native + valid baked commit wins; native + absent/invalid
        // falls back to the checkout HEAD.
        assert_eq!(
            resolve_current_commit(false, Some(full), || Ok("repo".to_string())).unwrap(),
            full
        );
        assert_eq!(
            resolve_current_commit(false, None, || Ok("repo".to_string())).unwrap(),
            "repo"
        );
        assert_eq!(
            resolve_current_commit(false, Some("junk"), || Ok("repo".to_string())).unwrap(),
            "repo"
        );
    }

    #[test]
    fn check_availability_only_fast_forward_different_candidate() {
        let cur = "a".repeat(40);
        let cand = "b".repeat(40);
        assert_eq!(check_availability(&cur, &cur, true), (false, None));
        assert_eq!(check_availability(&cur, &cur, false), (false, None));
        assert_eq!(check_availability(&cur, &cand, true), (true, None));
        let (available, reason) = check_availability(&cur, &cand, false);
        assert!(!available);
        assert!(reason.unwrap().contains("not a fast-forward"));
    }

    #[test]
    fn record_outcome_decision_idempotent_same_terminal_only() {
        for outcome in ["promoted", "rolled_back", "recovery", "failed", "cancelled"] {
            assert_eq!(
                record_outcome_decision(outcome, outcome),
                RecordOutcomeDecision::AlreadyRecorded
            );
            assert_eq!(
                record_outcome_decision("validating", outcome),
                RecordOutcomeDecision::Apply
            );
        }
        assert_eq!(
            record_outcome_decision("promoted", "failed"),
            RecordOutcomeDecision::RefuseDifferentTerminal
        );
        assert_eq!(
            record_outcome_decision("failed", "promoted"),
            RecordOutcomeDecision::RefuseDifferentTerminal
        );
    }

    #[test]
    fn signed_operation_binding_params_must_match_envelope() {
        let op = json!("op-1");
        // Matching params + envelope.
        assert!(validate_signed_operation_binding(
            "update.record_outcome",
            Some("op-1"),
            Some(&op)
        )
        .is_ok());
        // Mismatched params operation.
        assert!(validate_signed_operation_binding(
            "update.record_outcome",
            Some("op-2"),
            Some(&op)
        )
        .is_err());
        // Null envelope never authorises a params operation.
        assert!(validate_signed_operation_binding("update.status", None, Some(&op)).is_err());
        assert!(validate_signed_operation_binding("update.health", None, Some(&op)).is_err());
        // Non-string / empty params operation.
        assert!(
            validate_signed_operation_binding("update.status", Some("op-1"), Some(&json!(42)))
                .is_err()
        );
        assert!(validate_signed_operation_binding(
            "update.status",
            Some("op-1"),
            Some(&Value::Null)
        )
        .is_err());
        // Status-none: null envelope, no params operation.
        assert!(validate_signed_operation_binding("update.status", None, None).is_ok());
        assert!(validate_signed_operation_binding("update.health", None, None).is_ok());
        assert!(validate_signed_operation_binding("update.rollback_decision", None, None).is_ok());
        // Null envelope refused for state-changing methods.
        assert!(validate_signed_operation_binding("update.set_stage", None, None).is_err());
        assert!(validate_signed_operation_binding("update.record_outcome", None, None).is_err());
        assert!(validate_signed_operation_binding("update.reconstruct", None, None).is_err());
        // Signed proof never for check/prepare, even bound.
        assert!(
            validate_signed_operation_binding("update.check", Some("op-1"), Some(&op)).is_err()
        );
        assert!(validate_signed_operation_binding("update.prepare", None, None).is_err());
        // Unknown operation: only reconstruction may create it.
        assert!(unknown_signed_operation_allowed("update.reconstruct"));
        for m in [
            "update.status",
            "update.health",
            "update.set_stage",
            "update.begin_maintenance",
            "update.handover",
            "update.record_outcome",
            "update.rollback_decision",
        ] {
            assert!(!unknown_signed_operation_allowed(m), "{m}");
        }
    }

    #[test]
    fn candidate_version_reads_from_git_show() {
        let repo = init_repo();
        let head = current_commit(&repo).unwrap();
        assert_eq!(candidate_version(&repo, &head).unwrap(), "0.1.0");
        // A commit without a package.json fails.
        let empty = temp_dir();
        git(&empty, &["init", "-b", "main"]);
        git(&empty, &["config", "user.email", "test@example.com"]);
        git(&empty, &["config", "user.name", "Update Test"]);
        git(&empty, &["commit", "--allow-empty", "-m", "empty"]);
        let head2 = current_commit(&empty).unwrap();
        assert!(candidate_version(&empty, &head2).is_err());
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&empty);
    }
}
