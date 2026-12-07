//! Engine state: SQLite storage, data-encryption key, auth policy,
//! sessions, RBAC, audit hash chain, and secret encryption.
//!
//! Storage: a single SQLite file `molecule.db` in `MOLECULE_DATA_DIR`
//! (default `~/.local/share/molecule`), WAL mode, prepared statements only,
//! file `0600`, directory `0700`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

use chrono::{DateTime, Duration, Utc};
use rand::RngExt;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::{
    crypto,
    error::{ApiError, EngineError, ErrorCode},
};

pub const API_VERSION: &str = "1";
pub const APP_VERSION: &str = "0.1.0";

/// Granular permissions from the Phase C contract, plus the ITSM
/// Step 2 additive set (D-01 minimal additive permissions).
pub const ALL_PERMISSIONS: &[&str] = &[
    "aaa.intent:read",
    "aaa.intent:write",
    "aaa.apply:request",
    "change:approve",
    "device:backup:read",
    "audit:read",
    "user:admin",
    "role:admin",
    "secret:reference:read",
    "secret:reference:manage",
    "session:revoke",
    "policy:admin",
    "service:admin",
    "itsm.incident:read",
    "itsm.incident:write",
    "itsm.custom-fields:manage",
    "itsm.record:delete",
    "itsm.change:read",
    "itsm.change:write",
    "itsm.change:approve",
    "itsm.change:execute",
    "itsm.change:verify",
    "itsm.problem:read",
    "itsm.problem:write",
    "itsm.request:read",
    "itsm.request:write",
    "itsm.cmdb:read",
    "itsm.cmdb:write",
    "itsm.catalog:read",
    "itsm.catalog:write",
    "itsm.sla:read",
    "itsm.sla:manage",
    "itsm.knowledge:read",
    "itsm.knowledge:write",
    "itsm.approval:decide",
    "events:read",
    "events:manage",
    "workflow:read",
    "workflow:manage",
    "workflow:signal",
    // Automation Studio Phase 2 W6 (OD-17): `workflow.recover` —
    // Admin only (Admin holds ALL_PERMISSIONS; no other built-in
    // role lists it). The maintenance tick does not use this
    // permission — it authenticates with the per-launch token
    // (OD-18) as actor `system:maintenance`.
    "workflow:recover",
    // Self-update (issue #35, Q7): `update.*` — Admin only (Admin
    // holds ALL_PERMISSIONS; no other built-in role lists it). The
    // Electron-main update supervisor authenticates with the
    // per-launch maintenance token instead of a session (same
    // pattern as the W6 tick), as actor `system:update`.
    "update:admin",
    "search:admin",
    "integration:admin",
    "itsm.sync:manage",
    "intel:admin",
    "relay:read",
    "relay:manage",
    "relay:submit",
    "relay:hostkey_trust",
    "relay:evidence_read",
    // ITSM Step 17 (§10): pre/post check packs + TextFSM templates.
    "checks:read",
    "checks:manage",
    "checks:publish",
    // Vault Phase 1 (issue #36): Admin only (Admin holds
    // ALL_PERMISSIONS; no other built-in role lists them).
    "vault:admin",
    "vault:use",
];

/// Built-in roles: (name, permissions, description).
pub const BUILTIN_ROLES: &[(&str, &[&str], &str)] = &[
    (
        "Admin",
        ALL_PERMISSIONS,
        "Full administration of Molecule AAA.",
    ),
    (
        "Network Engineer-Operator",
        &[
            "aaa.intent:read",
            "aaa.intent:write",
            "aaa.apply:request",
            "device:backup:read",
            "itsm.incident:read",
            "itsm.incident:write",
            "itsm.change:read",
            "itsm.change:write",
            "itsm.change:execute",
            "itsm.change:verify",
            "itsm.problem:read",
            "itsm.problem:write",
            "itsm.request:read",
            "itsm.request:write",
            "itsm.cmdb:read",
            "itsm.cmdb:write",
            "itsm.catalog:read",
            "itsm.sla:read",
            "itsm.knowledge:read",
            "itsm.knowledge:write",
            "itsm.sync:manage",
            "events:read",
            "workflow:read",
            "workflow:signal",
            "relay:read",
            // ITSM Step 17 (§10): Operator reads + manages checks
            // (drafts, pack.test, precheck.run vs lab CI); publish
            // stays Admin-only.
            "checks:read",
            "checks:manage",
        ],
        "Builds and requests network changes; no user/role administration, no self-approval. Writes ITSM incidents (D-01) and changes (Step 3: read/write/execute/verify, NOT approve). Step 4 decision (matrix OPEN-2 option (a) recommendation — needs user confirmation): Operator also writes problems, requests, CIs, and knowledge, and reads the catalog and SLA policies; catalog write and SLA management stay Admin-only. Step 7 decision (needs user confirmation): Operator holds `itsm.sync:manage` (configure/run sync, resolve conflicts) but NOT `integration:admin` (instance/credential administration stays Admin-only).",
    ),
    (
        "Read-Only",
        &[
            "aaa.intent:read",
            "audit:read",
            "device:backup:read",
            "itsm.incident:read",
            "itsm.change:read",
            "itsm.problem:read",
            "itsm.request:read",
            "itsm.cmdb:read",
            "itsm.catalog:read",
            "itsm.sla:read",
            "itsm.knowledge:read",
            "events:read",
            "workflow:read",
            "relay:read",
            // ITSM Step 17 (§10): Read-Only reads checks.
            "checks:read",
        ],
        "Read-only access to intents, audit, backups, and ITSM incidents, changes, problems, requests, CMDB, catalog, SLA policies, and knowledge (D-01; Step 4 reads added).",
    ),
    (
        "Approver",
        &[
            "change:approve",
            "aaa.intent:read",
            "audit:read",
            "device:backup:read",
            "itsm.change:approve",
            "itsm.change:read",
            "itsm.approval:decide",
            "itsm.request:read",
            "itsm.knowledge:read",
            "events:read",
        ],
        "Approves requested changes; cannot approve own requests. Step 3: holds itsm.change:approve plus itsm.change:read as a necessary companion (D-01 literal would blind the approver; see permission-matrix Step 3 decision — needs user confirmation). change:approve (AAA) and itsm.change:approve are DISTINCT permissions (matrix OPEN-6 recommendation). Holds no itsm.incident:read in Step 3. Step 4 decision (needs user confirmation): holds itsm.approval:decide (matrix OPEN-3 recommendation: one shared decide permission) plus itsm.request:read and itsm.knowledge:read as necessary companions — the same logic as the Step 3 change:read companion, since an approver cannot decide a request or knowledge-publish approval it cannot read. Holds no itsm.incident:read (matrix OPEN-8, still open).",
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretStoreState {
    /// Key held in the OS credential store.
    Running,
    /// Key held in a 0600 key file because no OS credential store exists.
    DegradedFallback,
}

impl SecretStoreState {
    pub fn as_str(&self) -> &'static str {
        match self {
            SecretStoreState::Running => "running",
            SecretStoreState::DegradedFallback => "degraded",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthPolicy {
    #[serde(default = "default_min_password_length")]
    pub min_password_length: usize,
    #[serde(default = "default_lockout_threshold")]
    pub lockout_threshold: u32,
    #[serde(default = "default_lockout_minutes")]
    pub lockout_minutes: i64,
    #[serde(default = "default_session_idle_minutes")]
    pub session_idle_minutes: i64,
    #[serde(default = "default_session_absolute_hours")]
    pub session_absolute_hours: i64,
    #[serde(default = "default_mfa_required_roles")]
    pub mfa_required_roles: Vec<String>,
    #[serde(default = "default_recovery_codes_count")]
    pub recovery_codes_count: usize,
}

fn default_min_password_length() -> usize {
    12
}
fn default_lockout_threshold() -> u32 {
    5
}
fn default_lockout_minutes() -> i64 {
    15
}
fn default_session_idle_minutes() -> i64 {
    30
}
fn default_session_absolute_hours() -> i64 {
    8
}
fn default_mfa_required_roles() -> Vec<String> {
    vec!["Admin".to_string(), "Approver".to_string()]
}
fn default_recovery_codes_count() -> usize {
    10
}

impl Default for AuthPolicy {
    fn default() -> Self {
        Self {
            min_password_length: default_min_password_length(),
            lockout_threshold: default_lockout_threshold(),
            lockout_minutes: default_lockout_minutes(),
            session_idle_minutes: default_session_idle_minutes(),
            session_absolute_hours: default_session_absolute_hours(),
            mfa_required_roles: default_mfa_required_roles(),
            recovery_codes_count: default_recovery_codes_count(),
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // Row fields are part of the stored user record; not all are read by handlers.
pub struct UserRow {
    pub username: String,
    pub display_name: String,
    pub password_hash: String,
    pub mfa_secret_enc: Option<String>,
    pub mfa_enabled: bool,
    pub recovery_code_hashes: Vec<String>,
    pub status: String,
    pub roles: Vec<String>,
    pub created_at: String,
    pub last_login_at: Option<String>,
    pub failed_attempts: u32,
    pub locked_until: Option<String>,
    /// Step 13: set by an admin (user creation with a temporary
    /// password, or `auth.adminResetPassword`). While set, login
    /// returns a pending session with `passwordChangeRequired`
    /// instead of a full session.
    pub must_change_password: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // roles / mfa_verified are part of the session context contract.
pub struct SessionCtx {
    pub id: String,
    pub username: String,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
    pub mfa_verified: bool,
}

impl SessionCtx {
    pub fn has(&self, permission: &str) -> bool {
        self.permissions.iter().any(|p| p == permission)
    }
}

#[allow(dead_code)] // data_dir is retained for diagnostics / future use.
pub struct Engine {
    pub conn: Connection,
    pub dek: Zeroizing<[u8; 32]>,
    pub secret_store: SecretStoreState,
    pub secret_store_detail: String,
    pub data_dir: PathBuf,
    pub instance_id: String,
    /// Automation Studio Phase 2 W4 (OD-14): the owner token for
    /// this engine process — a UUID minted fresh at each
    /// `Engine::open`, held in memory only, never logged or
    /// returned. It is the `locked_by` / `owner_token` value this
    /// process stamps when it claims an instance or locks a node;
    /// a token minted by a crashed process is simply abandoned and
    /// its leases expire. Also persisted to settings (key
    /// `owner_token`, replacing any previous value) for
    /// diagnostics, per Gate 1 doc D §6.1.
    pub owner_token: String,
    /// Automation Studio Phase 2 W6 (OD-18): the per-launch
    /// maintenance token — 32 random bytes minted by the Electron
    /// main process at engine spawn, passed over the inherited pipe
    /// (fd 3), read once at startup, held in memory only (never
    /// persisted, logged, or returned). `None` when the engine was
    /// started without the token fd (manual launch, tests) — the
    /// tick path is then unavailable and only the Admin session path
    /// can call `workflow.recover`. Set once by `main` via
    /// `set_maintenance_token`, before the request loop starts.
    pub maintenance_token: Option<Zeroizing<[u8; 32]>>,
    /// Self-update (issue #35, Q2): maintenance mode. While set,
    /// the engine refuses NEW workflow executions (`workflow.start`
    /// → `MAINTENANCE_MODE`) and any other work that could create
    /// a new ownership claim, so the update supervisor can drain
    /// and hand ownership over. Existing (resumable) work is
    /// unaffected. Set by `update.begin_maintenance` (or at startup
    /// via `MOLECULE_START_MAINTENANCE=1`, which the supervisor
    /// passes when it spawns a candidate engine that must not
    /// accept work until it is promoted); cleared by
    /// `update.record_outcome`. Process-lifetime only — a restart
    /// clears it unless the supervisor passes the env var again.
    pub maintenance_mode: AtomicBool,
    /// Highest schema-migration version applied to this database.
    pub schema_version: u32,
    /// Versions newly applied by this startup's migration run (empty on a
    /// no-op run, e.g. an already-current database).
    pub migrations_applied: Vec<u32>,
    /// Step 16 Relay supervisor (D4 engine-side supervision): owns the
    /// Python worker child process — 5 s startup budget, 30 s heartbeat
    /// watchdog, ONE auto-restart per failure episode, then an honest
    /// down state. Held behind a Mutex because handlers take `&Engine`;
    /// the engine's stdio loop is single-threaded, so the lock is never
    /// contended. The Step 13 watchdog lives in the Electron main and
    /// `scripts/web-server.mjs` has no restart logic, so in the
    /// Docker-first topology the ENGINE must supervise the worker —
    /// this field is that supervision.
    pub relay: Mutex<crate::relay::RelaySupervisor>,
    /// Vault Phase 1 (issue #36) runtime state.
    pub vault: crate::vault::Vault,
    dummy_hash: String,
}

pub fn now() -> DateTime<Utc> {
    Utc::now()
}

pub fn now_str() -> String {
    now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

// Schema DDL lives in migrations.rs (MIGRATION_V1_SQL, migration v1).

impl Engine {
    pub fn open(data_dir: &Path) -> Result<Self, EngineError> {
        std::fs::create_dir_all(data_dir).map_err(EngineError::Io)?;
        // P-D (NB-3): read the test-only crash-point env var once,
        // before restart recovery runs (K8 fires during recovery).
        // Unset = the hook is entirely inert.
        crate::workflow::init_crash_points(data_dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(data_dir, std::fs::Permissions::from_mode(0o700))
                .map_err(EngineError::Io)?;
        }
        let db_path = data_dir.join("molecule.db");
        let mut conn = Connection::open(&db_path)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
        // Versioned schema migrations (rust/src/migrations.rs). A failed
        // migration aborts startup via `?` — the engine never starts on a
        // half-migrated database. Pre-migration Phase C databases adopt v1
        // without re-running its DDL (see the v1 baseline rule there).
        let migrations_applied = crate::migrations::run_migrations(&mut conn)?;
        let schema_version = crate::migrations::latest_version();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&db_path, std::fs::Permissions::from_mode(0o600))
                .map_err(EngineError::Io)?;
        }

        // Seed built-in roles (idempotent).
        for (name, perms, desc) in BUILTIN_ROLES {
            conn.execute(
                "INSERT OR IGNORE INTO roles(name, display_name, builtin, description) VALUES (?1, ?2, 1, ?3)",
                params![name, name, desc],
            )?;
            for perm in *perms {
                conn.execute(
                    "INSERT OR IGNORE INTO role_permissions(role, permission) VALUES (?1, ?2)",
                    params![name, perm],
                )?;
            }
        }

        // Instance id, persisted once.
        let instance_id = match Self::get_setting(&conn, "instance_id")? {
            Some(v) => v,
            None => {
                let id = crypto::new_uuid();
                Self::set_setting(&conn, "instance_id", &id)?;
                id
            }
        };

        // Automation Studio Phase 2 W4 (OD-14, Gate 1 doc D §6.1):
        // mint this process's owner token fresh at every open, before
        // restart recovery runs (recovery claims instances with it).
        // Persisted to settings, replacing any previous owner's
        // token; the in-memory value is what fencing uses. A crashed
        // process's token is abandoned; its leases expire after at
        // most 300 s and the next recovery reclaims them.
        let owner_token = crypto::new_uuid();
        Self::set_setting(&conn, "owner_token", &owner_token)?;

        // Step 14 restart recovery: non-terminal workflow instances
        // resume after a restart — stale step leases expire, the
        // per-instance recovery event is emitted
        // (`resumed_after_restart` for this startup pass;
        // maintenance / on-demand passes emit
        // `molecule.workflow.recovered` — W8, Gate 1 doc D §7), and
        // uncertain steps are marked for state-check
        // before any retry (never a blind re-execute). Runs after
        // migrations (the workflow tables exist) and after the
        // instance id is known (recovery events carry it). A
        // recovery failure aborts startup: a half-recovered
        // workflow store must not serve requests.
        crate::workflow::restart_recovery(&conn, &instance_id, &owner_token, "startup")
            .map_err(EngineError::Api)?;

        // Data-encryption key: OS credential store first, key-file fallback.
        let (dek, secret_store, secret_store_detail) = Self::load_dek(data_dir)?;

        // Dummy Argon2 hash so unknown-user logins cost the same as a
        // wrong-password login (no account-enumeration timing leak).
        let dummy_hash = crypto::hash_password("molecule-dummy-unknown-user-password")?;

        // Step 16: evidence orphan sweep (best-effort, never aborts
        // startup): files under the evidence dir with no row, older
        // than 24 h, are deleted and audited as a count.
        crate::relay::orphan_sweep(&conn, data_dir);

        // Issue #21: prune a stale local-worker `relays` row left by
        // a previous engine process (best-effort, never aborts
        // startup) — the worker is a child of the engine process,
        // so a surviving row can only describe a dead launch.
        crate::relay::prune_stale_local_node_row(&conn);

        let engine = Self {
            conn,
            dek,
            secret_store,
            secret_store_detail,
            data_dir: data_dir.to_path_buf(),
            instance_id,
            owner_token,
            // W6 (OD-18): no token until `main` reads fd 3 (or the
            // engine was started without it — manual launch, tests).
            maintenance_token: None,
            // Self-update (issue #35, Q2): a candidate engine is
            // spawned in maintenance mode by the supervisor
            // (`MOLECULE_START_MAINTENANCE=1`) so it cannot accept
            // new work until it is promoted; a normal launch starts
            // with maintenance mode off.
            maintenance_mode: AtomicBool::new(
                std::env::var("MOLECULE_START_MAINTENANCE")
                    .map(|v| v == "1")
                    .unwrap_or(false),
            ),
            schema_version,
            migrations_applied,
            relay: Mutex::new(crate::relay::RelaySupervisor::new()),
            vault: crate::vault::placeholder(),
            dummy_hash,
        };
        // Vault startup reconciliation runs before any request is
        // served: KEK loading, reservation reconciliation, envelope
        // migration, binding migration, audit replay/reconciliation.
        crate::vault::startup(&engine);
        Ok(engine)
    }

    /// Self-update (issue #35, Q2): enter or leave maintenance
    /// mode. Called by `update.begin_maintenance` /
    /// `update.record_outcome`. Process-lifetime only.
    pub fn set_maintenance_mode(&self, on: bool) {
        self.maintenance_mode.store(on, Ordering::SeqCst);
    }

    /// Self-update (issue #35, Q2): whether maintenance mode is on.
    pub fn is_maintenance_mode(&self) -> bool {
        self.maintenance_mode.load(Ordering::SeqCst)
    }

    /// Set the per-launch maintenance token (Automation Studio
    /// Phase 2 W6, OD-18). Called once by `main` after reading fd 3,
    /// before the request loop starts. Never called by tests or by
    /// any other path — the token is minted by the Electron main
    /// process at engine spawn, not by the engine.
    pub fn set_maintenance_token(&mut self, token: Zeroizing<[u8; 32]>) {
        self.maintenance_token = Some(token);
    }

    /// Load the data-encryption key (DEK).
    ///
    /// Step 13 hardening (fail-closed re-keying): the previous code
    /// minted a FRESH key whenever the stored key material could not
    /// be read or decoded — a corrupt `dek.key` (partial write, disk
    /// glitch) or a corrupt keyring entry silently destroyed access
    /// to every encrypted secret (MFA secrets, secret values). Now:
    /// key material that EXISTS but is invalid aborts startup with a
    /// clear error instead of re-keying; a fresh key is minted ONLY
    /// when no key material exists anywhere. Recovery is explicit:
    /// restore `dek.key` (or the keyring entry) from backup; if it
    /// is unrecoverable, encrypted secrets must be re-created
    /// (there is no DEK rotation / escrow — D-17, known limitation).
    /// A valid key file whose mode drifted from 0600 is repaired in
    /// place and the repair is reported in the health detail.
    fn load_dek(
        data_dir: &Path,
    ) -> Result<(Zeroizing<[u8; 32]>, SecretStoreState, String), EngineError> {
        let key_file = data_dir.join("dek.key");
        // 1. Try the OS credential store.
        if let Ok(entry) = keyring::Entry::new("molecule", "data-encryption-key") {
            if let Ok(stored) = entry.get_password() {
                match data_encoding::HEXLOWER.decode(stored.trim().as_bytes()) {
                    Ok(bytes) if bytes.len() == 32 => {
                        let mut key = [0u8; 32];
                        key.copy_from_slice(&bytes);
                        return Ok((
                            Zeroizing::new(key),
                            SecretStoreState::Running,
                            "Data-encryption key held in the OS credential store.".to_string(),
                        ));
                    }
                    _ => {
                        return Err(EngineError::Crypto(
                            "Stored data-encryption key in the OS credential store is corrupt (not 32-byte hex). Refusing to mint a replacement key: re-keying would destroy access to all encrypted secrets. Restore the keyring entry 'molecule / data-encryption-key' from backup, or delete it only if you accept losing encrypted secrets.".to_string(),
                        ));
                    }
                }
            }
        }
        // 2. Existing key file (created by an earlier fallback run).
        if key_file.exists() {
            let hex = std::fs::read_to_string(&key_file).map_err(|e| {
                EngineError::Crypto(format!(
                    "Stored data-encryption key file {} cannot be read ({e}). Refusing to mint a replacement key: re-keying would destroy access to all encrypted secrets. Restore dek.key from backup.",
                    key_file.display()
                ))
            })?;
            let bytes = data_encoding::HEXLOWER.decode(hex.trim().as_bytes()).map_err(|_| {
                EngineError::Crypto(format!(
                    "Stored data-encryption key file {} is corrupt (not hex). Refusing to mint a replacement key: re-keying would destroy access to all encrypted secrets. Restore dek.key from backup, or delete it only if you accept losing encrypted secrets.",
                    key_file.display()
                ))
            })?;
            if bytes.len() != 32 {
                return Err(EngineError::Crypto(format!(
                    "Stored data-encryption key file {} is corrupt (not 32 bytes). Refusing to mint a replacement key: re-keying would destroy access to all encrypted secrets. Restore dek.key from backup, or delete it only if you accept losing encrypted secrets.",
                    key_file.display()
                )));
            }
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            // Repair a drifted mode; report it so the operator knows.
            let mut detail = "OS credential store unavailable; data-encryption key held in a 0600 key file under the data directory.".to_string();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = std::fs::metadata(&key_file) {
                    if meta.permissions().mode() & 0o777 != 0o600
                        && std::fs::set_permissions(
                            &key_file,
                            std::fs::Permissions::from_mode(0o600),
                        )
                        .is_ok()
                    {
                        detail.push_str(" Key file permissions were repaired to 0600.");
                    }
                }
            }
            return Ok((
                Zeroizing::new(key),
                SecretStoreState::DegradedFallback,
                detail,
            ));
        }
        // 3. Fresh key: try to store it in the OS credential store first.
        let fresh: [u8; 32] = rand::rng().random();
        let hex = data_encoding::HEXLOWER.encode(&fresh);
        if let Ok(entry) = keyring::Entry::new("molecule", "data-encryption-key") {
            if entry.set_password(&hex).is_ok() {
                // Verify it round-trips before trusting it.
                if entry
                    .get_password()
                    .map(|v| v.trim() == hex)
                    .unwrap_or(false)
                {
                    return Ok((
                        Zeroizing::new(fresh),
                        SecretStoreState::Running,
                        "Data-encryption key held in the OS credential store.".to_string(),
                    ));
                }
            }
        }
        // 4. Fallback: key file, 0600.
        std::fs::write(&key_file, &hex).map_err(EngineError::Io)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o600))
                .map_err(EngineError::Io)?;
        }
        Ok((
            Zeroizing::new(fresh),
            SecretStoreState::DegradedFallback,
            "OS credential store unavailable (no libsecret/dbus secret service on this host); data-encryption key held in a 0600 key file under the data directory.".to_string(),
        ))
    }

    // ----- settings -----

    pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>, EngineError> {
        let v: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(v)
    }

    pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<(), EngineError> {
        conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_auth_policy(&self) -> Result<AuthPolicy, EngineError> {
        match Self::get_setting(&self.conn, "auth_policy")? {
            Some(v) => Ok(serde_json::from_str(&v).unwrap_or_default()),
            None => Ok(AuthPolicy::default()),
        }
    }

    pub fn set_auth_policy(&self, policy: &AuthPolicy) -> Result<(), EngineError> {
        Self::set_setting(&self.conn, "auth_policy", &serde_json::to_string(policy)?)
    }

    // ----- audit (append-only, SHA-256 hash chain) -----

    pub fn audit(
        &self,
        actor: &str,
        action: &str,
        resource: &str,
        result: &str,
        reason: &str,
    ) -> Result<(), EngineError> {
        // BLOCKER-2 (Automation Studio Phase 1): fail-closed validation
        // boundary. Hash-chained rows must never carry credentials and
        // must never be rewritten, so unsafe content is REJECTED here,
        // before persistence — never redacted after the fact. Callers
        // that ignore this Result drop the row; the secret is still
        // never persisted, which is the security property that matters.
        crate::secret_scan::validate_audit_content(actor, action, resource, result, reason)
            .map_err(EngineError::from)?;
        let prev_hash: String = self
            .conn
            .query_row(
                "SELECT hash FROM audit ORDER BY rowid DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| "GENESIS".to_string());
        let timestamp = now_str();
        let canonical =
            format!("{actor}|{action}|{resource}|{timestamp}|{result}|{reason}|{prev_hash}");
        let hash = crypto::sha256_hex(&canonical);
        self.conn.execute(
            "INSERT INTO audit(id, actor, action, resource, timestamp, result, reason, prev_hash, hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![crypto::new_uuid(), actor, action, resource, timestamp, result, reason, prev_hash, hash],
        )?;
        Ok(())
    }

    /// Recompute the whole chain. Returns (valid, rows_checked, first_bad_id).
    pub fn verify_audit_chain(&self) -> Result<(bool, i64, Option<String>), EngineError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, actor, action, resource, timestamp, result, reason, prev_hash, hash FROM audit ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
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
            ))
        })?;
        let mut prev = "GENESIS".to_string();
        let mut checked: i64 = 0;
        for row in rows {
            let (id, actor, action, resource, timestamp, result, reason, prev_hash, hash) = row?;
            if prev_hash != prev {
                return Ok((false, checked, Some(id)));
            }
            let canonical =
                format!("{actor}|{action}|{resource}|{timestamp}|{result}|{reason}|{prev_hash}");
            if crypto::sha256_hex(&canonical) != hash {
                return Ok((false, checked, Some(id)));
            }
            prev = hash;
            checked += 1;
        }
        Ok((true, checked, None))
    }

    // ----- users -----

    pub fn user_count(&self) -> Result<i64, EngineError> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?)
    }

    pub fn get_user(&self, username: &str) -> Result<Option<UserRow>, EngineError> {
        let row = self
            .conn
            .query_row(
                "SELECT username, display_name, password_hash, mfa_secret_enc, mfa_enabled, recovery_codes_json, status, roles_json, created_at, last_login_at, failed_attempts, locked_until, must_change_password FROM users WHERE username = ?1",
                params![username],
                |r| {
                    let codes_json: String = r.get(5)?;
                    let roles_json: String = r.get(7)?;
                    Ok(UserRow {
                        username: r.get(0)?,
                        display_name: r.get(1)?,
                        password_hash: r.get(2)?,
                        mfa_secret_enc: r.get(3)?,
                        mfa_enabled: r.get::<_, i64>(4)? != 0,
                        recovery_code_hashes: serde_json::from_str(&codes_json)
                            .unwrap_or_default(),
                        status: r.get(6)?,
                        roles: serde_json::from_str(&roles_json).unwrap_or_default(),
                        created_at: r.get(8)?,
                        last_login_at: r.get(9)?,
                        failed_attempts: r.get::<_, i64>(10)? as u32,
                        locked_until: r.get(11)?,
                        must_change_password: r.get::<_, i64>(12)? != 0,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn roles_exist(&self, roles: &[String]) -> Result<bool, EngineError> {
        for role in roles {
            let exists: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM roles WHERE name = ?1",
                params![role],
                |r| r.get(0),
            )?;
            if exists == 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn permissions_for_roles(&self, roles: &[String]) -> Result<Vec<String>, EngineError> {
        let mut out: Vec<String> = Vec::new();
        for role in roles {
            let mut stmt = self
                .conn
                .prepare("SELECT permission FROM role_permissions WHERE role = ?1")?;
            let perms = stmt.query_map(params![role], |r| r.get::<_, String>(0))?;
            for p in perms {
                let p = p?;
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    // ----- sessions -----

    pub fn create_session(
        &self,
        username: &str,
        auth_method: &str,
        mfa_verified: bool,
        pending: bool,
        policy: &AuthPolicy,
    ) -> Result<(String, String), EngineError> {
        // Returns (session_id, token).
        let id = crypto::new_uuid();
        let token = crypto::new_token();
        let created = now();
        let expires = created + Duration::hours(policy.session_absolute_hours);
        self.conn.execute(
            "INSERT INTO sessions(id, token_hash, username, created_at, last_activity_at, expires_at, auth_method, mfa_verified, state, pending) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'active', ?9)",
            params![
                id,
                crypto::token_hash(&token),
                username,
                created.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                created.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                expires.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                auth_method,
                if mfa_verified { 1 } else { 0 },
                if pending { 1 } else { 0 },
            ],
        )?;
        Ok((id, token))
    }

    pub fn revoke_session_by_id(&self, id: &str) -> Result<(), EngineError> {
        self.conn.execute(
            "UPDATE sessions SET state = 'revoked' WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn revoke_sessions_for_user(
        &self,
        username: &str,
        except_id: Option<&str>,
    ) -> Result<(), EngineError> {
        match except_id {
            Some(except) => {
                self.conn.execute(
                    "UPDATE sessions SET state = 'revoked' WHERE username = ?1 AND id != ?2",
                    params![username, except],
                )?;
            }
            None => {
                self.conn.execute(
                    "UPDATE sessions SET state = 'revoked' WHERE username = ?1",
                    params![username],
                )?;
            }
        }
        Ok(())
    }

    /// Validate a bearer token and return the session context. Refreshes
    /// last-activity. `required` is enforced here so every handler gets the
    /// same check; denials are recorded as access decisions + audit.
    pub fn require_session(
        &self,
        params: &Value,
        method: &str,
        required: Option<&str>,
    ) -> Result<SessionCtx, ApiError> {
        let token = params
            .get("sessionId")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if token.is_empty() {
            return Err(ApiError::new(
                ErrorCode::SessionExpired,
                "No session supplied",
            ));
        }
        let policy = self.get_auth_policy().map_err(ApiError::from)?;
        let row = self
            .conn
            .query_row(
                "SELECT id, username, created_at, last_activity_at, expires_at, auth_method, mfa_verified, state, pending FROM sessions WHERE token_hash = ?1",
                params![crypto::token_hash(token)],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, i64>(8)?,
                    ))
                },
            )
            .optional()
            .map_err(ApiError::from)?;
        let (
            id,
            username,
            _created,
            last_activity,
            expires_at,
            _method,
            mfa_verified,
            state,
            pending,
        ) = match row {
            Some(r) => r,
            None => {
                return Err(ApiError::new(
                    ErrorCode::SessionExpired,
                    "Session expired or revoked",
                ))
            }
        };
        if state != "active" || pending != 0 {
            return Err(ApiError::new(
                ErrorCode::SessionExpired,
                "Session expired or revoked",
            ));
        }
        let now_dt = now();
        if let Some(exp) = parse_time(&expires_at) {
            if now_dt > exp {
                let _ = self.revoke_session_by_id(&id);
                return Err(ApiError::new(ErrorCode::SessionExpired, "Session expired"));
            }
        }
        if let Some(last) = parse_time(&last_activity) {
            if now_dt - last > Duration::minutes(policy.session_idle_minutes) {
                let _ = self.revoke_session_by_id(&id);
                return Err(ApiError::new(
                    ErrorCode::SessionExpired,
                    "Session expired due to inactivity",
                ));
            }
        }
        // Refresh activity.
        let _ = self.conn.execute(
            "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
            params![now_str(), id],
        );
        let user = self
            .get_user(&username)
            .map_err(ApiError::from)?
            .ok_or_else(|| ApiError::new(ErrorCode::SessionExpired, "Session expired"))?;
        if user.status != "active" {
            return Err(ApiError::new(
                ErrorCode::AccountDisabled,
                "Account is not active",
            ));
        }
        // Step 13: a user flagged `must_change_password` (admin reset
        // or temporary password) may do exactly two things with an
        // existing session — change the password, or log out. Every
        // other call fails with PASSWORD_CHANGE_REQUIRED so a session
        // created before the flag was set cannot keep working past
        // it. (A *new* login with the flag set never creates a usable
        // session at all — see `login`.)
        if user.must_change_password && method != "auth.changePassword" && method != "auth.logout" {
            return Err(ApiError::new(
                ErrorCode::PasswordChangeRequired,
                "Password change required: change your password before continuing.",
            ));
        }
        let permissions = self
            .permissions_for_roles(&user.roles)
            .map_err(ApiError::from)?;
        let ctx = SessionCtx {
            id,
            username: username.clone(),
            roles: user.roles,
            permissions,
            mfa_verified: mfa_verified != 0,
        };
        if let Some(perm) = required {
            if !ctx.has(perm) {
                self.record_denial(&username, method, &format!("missing permission {perm}"));
                return Err(ApiError::denied(format!("Missing permission: {perm}")));
            }
        }
        Ok(ctx)
    }

    /// `any_of`: the caller needs at least one of the listed permissions.
    pub fn require_any(
        &self,
        params: &Value,
        method: &str,
        perms: &[&str],
    ) -> Result<SessionCtx, ApiError> {
        let ctx = self.require_session(params, method, None)?;
        if perms.iter().any(|p| ctx.has(p)) {
            Ok(ctx)
        } else {
            self.record_denial(
                &ctx.username,
                method,
                &format!("missing one of {}", perms.join(", ")),
            );
            Err(ApiError::denied(format!(
                "Missing permission: one of {}",
                perms.join(", ")
            )))
        }
    }

    fn record_denial(&self, actor: &str, resource: &str, reason: &str) {
        let _ = self.conn.execute(
            "INSERT INTO access_decisions(id, actor, resource, decision, reason, timestamp) VALUES (?1, ?2, ?3, 'denied', ?4, ?5)",
            params![crypto::new_uuid(), actor, resource, reason, now_str()],
        );
        let _ = self.audit(actor, resource, resource, "denied", reason);
    }

    // ----- secrets (AES-256-GCM) -----

    pub fn encrypt_value(&self, plaintext: &[u8]) -> Result<String, EngineError> {
        crypto::encrypt(&self.dek, plaintext)
    }

    pub fn decrypt_value(&self, blob: &str) -> Result<Zeroizing<Vec<u8>>, EngineError> {
        crypto::decrypt(&self.dek, blob)
    }

    pub fn dummy_hash(&self) -> &str {
        &self.dummy_hash
    }

    pub fn user_summaries(&self) -> Result<Vec<Value>, EngineError> {
        let mut stmt = self.conn.prepare(
            "SELECT username, display_name, roles_json, status, mfa_enabled, last_login_at, created_at, must_change_password FROM users ORDER BY username ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (
                username,
                display_name,
                roles_json,
                status,
                mfa_enabled,
                last_login,
                created,
                must_change,
            ) = row?;
            let roles: Vec<String> = serde_json::from_str(&roles_json).unwrap_or_default();
            out.push(json!({
                "username": username,
                "displayName": display_name,
                "roles": roles,
                "status": status,
                "mfaEnabled": mfa_enabled != 0,
                "lastLoginAt": last_login,
                "createdAt": created,
                "mustChangePassword": must_change != 0,
            }));
        }
        Ok(out)
    }

    pub fn all_permissions_map(&self) -> Result<HashMap<String, Vec<String>>, EngineError> {
        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        let mut stmt = self
            .conn
            .prepare("SELECT role, permission FROM role_permissions")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (role, perm) = row?;
            map.entry(role).or_default().push(perm);
        }
        for v in map.values_mut() {
            v.sort();
        }
        Ok(map)
    }
}
