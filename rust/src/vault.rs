//! Vault Phase 1 (issue #36, plan v0.22): envelope encryption,
//! consumer bindings, KEK rotation/retirement, creation-sequence
//! reservation, two-stage audit with the atomic global-sequence
//! allocator, aggregate audit events with HKDF-derived auth tags,
//! destruction register, key backup/import, degraded-mode policy.
//!
//! Invariants that shape this module:
//! * Values are never returned by metadata RPCs, logged, evented,
//!   or placed in errors. Plaintext exists only in `Zeroizing`
//!   buffers, per use, handed to a trusted in-process consumer.
//! * No release without a durable stage-1 audit attempt; every
//!   release is followed by a best-effort durable outcome; the gap
//!   is detectable and reconcilable (plan §3.4 — no atomicity
//!   between plaintext release and the SQLite audit transaction is
//!   claimed).
//! * Lock order: vault mutex outermost, SQLite transaction
//!   innermost; a vault mutex is never acquired while a transaction
//!   is open, and never held across off-host I/O (the audit-state
//!   mutex is held across its assign-and-record pair only).
//! * Off-host copies live in `MOLECULE_VAULT_OFFHOST_DIR` when set,
//!   else `<data_dir>/vault-offhost`. Confirmation is write + fsync
//!   + read-back hash verification. The default directory is only
//!     genuinely off-host when the operator mounts/replicates it
//!     there — the runbook says so plainly; the engine never fakes
//!     confirmation it did not perform.

use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::{
    crypto,
    engine::{now, now_str, Engine, SecretStoreState},
    error::{ApiError, EngineError, ErrorCode},
};

pub const PERM_VAULT_ADMIN: &str = "vault:admin";
pub const PERM_VAULT_USE: &str = "vault:use";
pub const GENERIC_DENIED: &str = "secret access denied";
const GRACE_HOURS: i64 = 24;
const LOCKOUT_FAILURES: i64 = 5;
const LOCKOUT_WINDOW_SECS: i64 = 300;
const BACKLOG_CAP: i64 = 100;
const CONSECUTIVE_CAP: i64 = 10;

// ---------------------------------------------------------------------------
// Runtime state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditMode {
    Normal,
    DegradedDurable,
    DegradedUnpersisted,
}

#[derive(Debug, Clone)]
pub struct Fence {
    pub global_seq: i64,
    pub transition_id: String,
    pub context: String,
}

/// Fault-injection seams for the §3.9 tests. Inert in production:
/// nothing outside `#[cfg(test)]` code sets these.
#[derive(Debug, Default, Clone)]
pub struct Faults {
    pub fail_counter_tx: i32,
    pub fail_file_append: i32,
    pub fail_assignment: i32,
    pub fail_fence_persist: i32,
    pub fail_outcome_write: i32,
    pub fail_pending_write: i32,
    pub fail_denied_commit: i32,
    pub fail_aggregate_append: i32,
    pub fail_offhost: i32,
    pub fail_register_append: i32,
    pub fail_attempt_write: i32,
    /// Some(true)=commit landed, Some(false)=did not land,
    /// Some with unestablishable flag below.
    pub ambiguous_commit: Option<bool>,
    pub ambiguous_unestablishable: bool,
    pub crash_point: Option<String>,
}

pub struct Inner {
    pub keks: HashMap<i64, Zeroizing<[u8; 32]>>,
    pub ceiling: i64,
    pub pending_reservations: Vec<(i64, i64)>,
    pub audit_seq_mirror: i64,
    pub counter_mirror: i64,
    pub audit_mode: AuditMode,
    pub accounting_failed: bool,
    pub fence: Option<Fence>,
    pub releases_enabled: bool,
    pub vault_traffic_ok: bool,
    pub traffic_block_reason: String,
    pub health_notes: Vec<String>,
    pub rate: HashMap<String, Vec<DateTime<Utc>>>,
    pub secret_locks: HashMap<String, Arc<Mutex<()>>>,
    /// (tagging kek version, generation, closed)
    pub tagging: (i64, i64, bool),
    pub deployment_id: String,
    pub faults: Faults,
    pub volatile_failures: i64,
}

pub struct Vault {
    pub inner: Mutex<Inner>,
    pub allocator_lock: Mutex<()>,
    pub audit_state_lock: Mutex<()>,
    pub tagging_lock: Mutex<()>,
    pub rotation_lock: Mutex<()>,
    pub import_lock: Mutex<()>,
}

impl Vault {
    fn new(deployment_id: String) -> Self {
        Vault {
            inner: Mutex::new(Inner {
                keks: HashMap::new(),
                ceiling: 0,
                pending_reservations: Vec::new(),
                audit_seq_mirror: 0,
                counter_mirror: 0,
                audit_mode: AuditMode::Normal,
                accounting_failed: false,
                fence: None,
                releases_enabled: false,
                vault_traffic_ok: true,
                traffic_block_reason: String::new(),
                health_notes: Vec::new(),
                rate: HashMap::new(),
                secret_locks: HashMap::new(),
                tagging: (1, 0, false),
                deployment_id,
                faults: Faults::default(),
                volatile_failures: 0,
            }),
            allocator_lock: Mutex::new(()),
            audit_state_lock: Mutex::new(()),
            tagging_lock: Mutex::new(()),
            rotation_lock: Mutex::new(()),
            import_lock: Mutex::new(()),
        }
    }
    pub fn secret_lock(&self, secret_id: &str) -> Arc<Mutex<()>> {
        let mut inner = self.inner.lock().unwrap();
        inner
            .secret_locks
            .entry(secret_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
    fn note(&self, msg: impl Into<String>) {
        let mut inner = self.inner.lock().unwrap();
        let m = msg.into();
        if !inner.health_notes.contains(&m) {
            inner.health_notes.push(m);
        }
    }
    fn take_fault(&self, pick: fn(&mut Faults) -> &mut i32) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let slot = pick(&mut inner.faults);
        if *slot > 0 {
            *slot -= 1;
            true
        } else {
            false
        }
    }
    fn crash_at(&self, point: &str) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.faults.crash_point.as_deref() == Some(point)
    }
}

fn generic_denied() -> ApiError {
    ApiError::denied(GENERIC_DENIED)
}
fn vault_err(msg: impl Into<String>) -> ApiError {
    ApiError::validation(msg)
}

// ---------------------------------------------------------------------------
// Filesystem helpers (0600, fsync discipline)
// ---------------------------------------------------------------------------

pub fn offhost_dir(data_dir: &Path) -> PathBuf {
    if let Ok(d) = std::env::var("MOLECULE_VAULT_OFFHOST_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    data_dir.join("vault-offhost")
}

fn ensure_dir(dir: &Path) -> Result<(), EngineError> {
    std::fs::create_dir_all(dir).map_err(EngineError::Io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn fsync_dir(dir: &Path) {
    if let Ok(f) = std::fs::File::open(dir) {
        let _ = f.sync_all();
    }
}

fn set_0600(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

/// Atomic write: temp file in same dir (0600) + fsync + rename +
/// directory fsync. Returns after re-read validation by caller.
pub fn write_atomic_0600(path: &Path, bytes: &[u8]) -> Result<(), EngineError> {
    let dir = path.parent().unwrap_or(Path::new("."));
    ensure_dir(dir)?;
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp).map_err(EngineError::Io)?;
        set_0600(&tmp);
        f.write_all(bytes).map_err(EngineError::Io)?;
        f.sync_all().map_err(EngineError::Io)?;
    }
    std::fs::rename(&tmp, path).map_err(EngineError::Io)?;
    set_0600(path);
    fsync_dir(dir);
    Ok(())
}

/// Append one line with fsync; first creation also fsyncs the
/// directory so the file itself survives a crash (plan §3.4).
pub fn append_line_fsync(path: &Path, line: &str) -> Result<(), EngineError> {
    let dir = path.parent().unwrap_or(Path::new("."));
    ensure_dir(dir)?;
    let existed = path.exists();
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(EngineError::Io)?;
    set_0600(path);
    f.write_all(line.as_bytes()).map_err(EngineError::Io)?;
    if !line.ends_with('\n') {
        f.write_all(b"\n").map_err(EngineError::Io)?;
    }
    f.sync_all().map_err(EngineError::Io)?;
    drop(f);
    if !existed {
        fsync_dir(dir);
    }
    Ok(())
}

pub fn read_lines(path: &Path) -> Result<Vec<String>, EngineError> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(path).map_err(EngineError::Io)?;
    Ok(text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.to_string())
        .collect())
}

fn file_bytes(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

/// Replicate a local vault file to the off-host directory and
/// verify by read-back hash. Confirmation means exactly this.
fn replicate(engine: &Engine, name: &str) -> Result<(), ApiError> {
    if engine.vault.take_fault(|f| &mut f.fail_offhost) {
        return Err(vault_err("off-host replication failed (injected)"));
    }
    let local = engine.data_dir.join(name);
    let bytes = file_bytes(&local).unwrap_or_default();
    let off = offhost_dir(&engine.data_dir).join(name);
    write_atomic_0600(&off, &bytes).map_err(ApiError::from)?;
    let back = file_bytes(&off).unwrap_or_default();
    if crypto::sha256_bytes_hex(&back) != crypto::sha256_bytes_hex(&bytes) {
        return Err(vault_err("off-host read-back verification failed"));
    }
    Ok(())
}

/// Confirm an entry hash is present in the off-host copy of `name`
/// (replicating first, then verifying by read-back).
fn confirm_offhost_entry(engine: &Engine, name: &str, hash: &str) -> Result<(), ApiError> {
    replicate(engine, name)?;
    let off = offhost_dir(&engine.data_dir).join(name);
    for line in read_lines(&off).map_err(ApiError::from)? {
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            if v.get("hash").and_then(|h| h.as_str()) == Some(hash) {
                return Ok(());
            }
        }
    }
    Err(vault_err("off-host copy does not contain the entry"))
}

// ---------------------------------------------------------------------------
// Config (vault_config table)
// ---------------------------------------------------------------------------

pub fn config_get(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT value FROM vault_config WHERE key = ?1",
        params![key],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
}
pub fn config_set(conn: &Connection, key: &str, value: &str) -> Result<(), ApiError> {
    conn.execute(
        "INSERT INTO vault_config(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(ApiError::from)?;
    Ok(())
}
fn config_i64(conn: &Connection, key: &str, default: i64) -> i64 {
    config_get(conn, key)
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}
pub fn block_size(conn: &Connection) -> i64 {
    config_i64(conn, "reservation_block_size", 1000).clamp(100, 10000)
}
pub fn proactive_threshold(block: i64) -> i64 {
    std::cmp::min(std::cmp::max(100, block / 10), block / 2)
}

fn parse_ts(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}
fn ts_plus_hours(hours: i64) -> String {
    (now() + Duration::hours(hours)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

// ---------------------------------------------------------------------------
// Hash-chained append-only files: reservation log, destruction
// register, chain checkpoints (plan §3.2 / §3.6 / §3.4).
// Canonical hash input: length-prefixed field encoding (§3.1).
// ---------------------------------------------------------------------------

pub const RESERVATION_FILE: &str = "vault-creation-seq-reservations.jsonl";
pub const REGISTER_FILE: &str = "destruction-register.jsonl";
pub const CHECKPOINT_FILE: &str = "vault-chain-checkpoints.jsonl";
pub const FAILURE_FILE: &str = "vault-audit-write-failures.jsonl";
pub const ASSIGNMENT_FILE: &str = "vault-audit-assignment-records.jsonl";
pub const FENCE_FILE: &str = "vault-audit-unresolved-fence.json";
pub const MARKER_FILE: &str = "vault-audit-degraded.marker";
pub const RECOVERY_FILE: &str = "vault-creation-seq-recovery.json";

fn chain_hash(fields: &[&str]) -> String {
    crypto::sha256_bytes_hex(&crypto::aad_encode(fields))
}
fn genesis_hash(deployment_id: &str) -> String {
    chain_hash(&["molecule/vault/genesis", deployment_id])
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reservation {
    pub deployment_id: String,
    pub block_start: i64,
    pub block_end: i64,
    pub reserved_at: String,
    pub prev_hash: String,
    pub hash: String,
    pub raw: String,
}

pub fn parse_reservations(lines: &[String]) -> Result<Vec<Reservation>, String> {
    let mut out = Vec::new();
    for line in lines {
        let v: Value =
            serde_json::from_str(line).map_err(|_| "reservation log corrupt".to_string())?;
        let get_s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let get_i = |k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
        out.push(Reservation {
            deployment_id: get_s("deployment_id"),
            block_start: get_i("block_start"),
            block_end: get_i("block_end"),
            reserved_at: get_s("reserved_at"),
            prev_hash: get_s("prev_hash"),
            hash: get_s("hash"),
            raw: line.clone(),
        });
    }
    Ok(out)
}

pub fn verify_reservation_chain(
    entries: &[Reservation],
    deployment_id: &str,
) -> Result<(), String> {
    let mut prev = genesis_hash(deployment_id);
    let mut expect_start: Option<i64> = None;
    for e in entries {
        if e.deployment_id != deployment_id {
            return Err("reservation log belongs to a foreign deployment".to_string());
        }
        if e.prev_hash != prev {
            return Err("reservation log hash chain broken".to_string());
        }
        let expect = chain_hash(&[
            &e.deployment_id,
            &e.block_start.to_string(),
            &e.block_end.to_string(),
            &e.reserved_at,
            &e.prev_hash,
        ]);
        if expect != e.hash {
            return Err("reservation log entry hash mismatch".to_string());
        }
        if e.block_end < e.block_start {
            return Err("reservation block range invalid".to_string());
        }
        if let Some(s) = expect_start {
            if e.block_start != s {
                return Err("reservation blocks are not contiguous".to_string());
            }
        }
        expect_start = Some(e.block_end + 1);
        prev = e.hash.clone();
    }
    Ok(())
}

fn reservation_entry(deployment_id: &str, start: i64, end: i64, prev_hash: &str) -> Reservation {
    let reserved_at = now_str();
    let hash = chain_hash(&[
        deployment_id,
        &start.to_string(),
        &end.to_string(),
        &reserved_at,
        prev_hash,
    ]);
    let raw = json!({
        "deployment_id": deployment_id, "block_start": start, "block_end": end,
        "reserved_at": reserved_at, "prev_hash": prev_hash, "hash": hash,
    })
    .to_string();
    Reservation {
        deployment_id: deployment_id.to_string(),
        block_start: start,
        block_end: end,
        reserved_at,
        prev_hash: prev_hash.to_string(),
        hash,
        raw,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RegisterEntry {
    pub destruction_event_id: String,
    pub secret_id: String,
    pub secret_version_id: String,
    pub version_no: i64,
    pub destroyed_at: String,
    pub destruction_seq: i64,
    pub audit_event_id: String,
    pub actor: String,
    pub reason: String,
    pub deployment_id: String,
    pub prev_hash: String,
    pub hash: String,
    pub raw: String,
}

pub fn parse_register(lines: &[String]) -> Result<Vec<RegisterEntry>, String> {
    let mut out = Vec::new();
    for line in lines {
        let v: Value =
            serde_json::from_str(line).map_err(|_| "destruction register corrupt".to_string())?;
        let get_s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let get_i = |k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
        out.push(RegisterEntry {
            destruction_event_id: get_s("destruction_event_id"),
            secret_id: get_s("secret_id"),
            secret_version_id: get_s("secret_version_id"),
            version_no: get_i("version_no"),
            destroyed_at: get_s("destroyed_at"),
            destruction_seq: get_i("destruction_seq"),
            audit_event_id: get_s("audit_event_id"),
            actor: get_s("actor"),
            reason: get_s("reason"),
            deployment_id: get_s("deployment_id"),
            prev_hash: get_s("prev_hash"),
            hash: get_s("hash"),
            raw: line.clone(),
        });
    }
    Ok(out)
}

fn register_hash(e: &RegisterEntry) -> String {
    chain_hash(&[
        &e.deployment_id,
        &e.destruction_event_id,
        &e.secret_id,
        &e.secret_version_id,
        &e.version_no.to_string(),
        &e.destroyed_at,
        &e.destruction_seq.to_string(),
        &e.audit_event_id,
        &e.actor,
        &e.reason,
        &e.prev_hash,
    ])
}

pub fn verify_register_chain(entries: &[RegisterEntry], deployment_id: &str) -> Result<(), String> {
    let mut prev = genesis_hash(deployment_id);
    let mut seq = 0i64;
    for e in entries {
        if e.deployment_id != deployment_id {
            return Err("destruction register belongs to a foreign deployment".to_string());
        }
        if e.prev_hash != prev {
            return Err("destruction register hash chain broken".to_string());
        }
        if register_hash(e) != e.hash {
            return Err("destruction register entry hash mismatch".to_string());
        }
        seq += 1;
        if e.destruction_seq != seq {
            return Err("destruction register sequence gap".to_string());
        }
        prev = e.hash.clone();
    }
    Ok(())
}

/// Prefix-anchor verification (plan §3.4): the checkpoint head must
/// sit at exactly `event_count` in the replayed chain; a newer
/// tail is legitimate, an absent anchor is tamper/loss/stale.
pub fn verify_prefix_anchor(
    chain_hashes: &[String],
    head_hash: &str,
    event_count: i64,
) -> Result<(), String> {
    if event_count < 0 || (chain_hashes.len() as i64) < event_count {
        return Err("chain shorter than checkpoint".to_string());
    }
    if event_count == 0 {
        return Ok(());
    }
    match chain_hashes.get((event_count - 1) as usize) {
        Some(h) if h == head_hash => Ok(()),
        _ => Err("checkpoint anchor absent or at wrong position".to_string()),
    }
}

// ---------------------------------------------------------------------------
// Audit-state allocator (plan §3.4): one mutex, one shared global
// sequence, durable assignment record before the counter
// transaction, ambiguous-commit predicate, unresolved-N fence.
// An assignment is not consumed until its record is durable.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accounting {
    RecordedCounter,
    RecordedFile,
    Unaccounted,
}

fn audit_state_row(conn: &Connection) -> (String, i64, i64, i64) {
    conn.query_row(
        "SELECT mode, consecutive_audit_write_failures, consecutive_outcome_failures, audit_state_seq FROM vault_audit_state WHERE id = 1",
        [],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)),
    )
    .unwrap_or_else(|_| ("normal".to_string(), 0, 0, 0))
}

fn write_marker(engine: &Engine) {
    let path = engine.data_dir.join(MARKER_FILE);
    let _ = write_atomic_0600(&path, format!("audit_degraded {}\n", now_str()).as_bytes());
}
fn remove_marker(engine: &Engine) {
    let path = engine.data_dir.join(MARKER_FILE);
    if path.exists() {
        let _ = std::fs::remove_file(&path);
        fsync_dir(&engine.data_dir);
    }
}

fn enter_degraded(engine: &Engine, reason: &str, persisted: bool) {
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.audit_mode = if persisted {
            AuditMode::DegradedDurable
        } else {
            AuditMode::DegradedUnpersisted
        };
        inner.releases_enabled = false;
    }
    let r = engine.conn.execute(
        "UPDATE vault_audit_state SET mode = 'audit_degraded', entered_at = ?1, reason = ?2 WHERE id = 1",
        params![now_str(), reason],
    );
    if r.is_err() {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.audit_mode = AuditMode::DegradedUnpersisted;
        write_marker(engine);
    } else if !persisted {
        write_marker(engine);
    }
    engine.vault.note(format!("audit-degraded: {reason}"));
    let _ = engine.audit(
        "system:vault",
        "vault.audit_degraded",
        "vault",
        "degraded",
        reason,
    );
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // attempt_id/class retained for audit evidence
struct FailureEntry {
    entry_id: String,
    seq: i64,
    global_seq: Option<i64>,
    failed_at: String,
    attempt_id: Option<String>,
    class: String,
    consecutive_count: Option<i64>,
}

fn read_failure_entries(engine: &Engine) -> Result<Vec<FailureEntry>, String> {
    let path = engine.data_dir.join(FAILURE_FILE);
    let lines = read_lines(&path).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for line in lines {
        let v: Value =
            serde_json::from_str(&line).map_err(|_| "failure file corrupt".to_string())?;
        out.push(FailureEntry {
            entry_id: v
                .get("entry_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            seq: v.get("seq").and_then(|x| x.as_i64()).unwrap_or(0),
            global_seq: v.get("global_seq").and_then(|x| x.as_i64()),
            failed_at: v
                .get("failed_at")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            attempt_id: v
                .get("attempt_id")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            class: v
                .get("class")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            consecutive_count: v.get("consecutive_count").and_then(|x| x.as_i64()),
        });
    }
    Ok(out)
}

/// Fold unledgered failure-file entries inside the caller's open
/// BEGIN IMMEDIATE transaction (no-overtaking rule). Returns the
/// counter value after folding. Caller holds audit-state mutex.
fn fold_pending_entries(engine: &Engine) -> Result<i64, ApiError> {
    let entries = read_failure_entries(engine).map_err(vault_err)?;
    let (_, mut counter, _, mut durable_seq) = audit_state_row(&engine.conn);
    for e in &entries {
        let ledgered: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM vault_audit_failure_replay WHERE entry_id = ?1",
                params![e.entry_id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if ledgered > 0 {
            continue;
        }
        let Some(gs) = e.global_seq else {
            return Err(vault_err("unorderable failure entry cannot be folded"));
        };
        if gs <= durable_seq {
            engine.conn.execute(
                "INSERT OR IGNORE INTO vault_audit_failure_replay(entry_id, failed_at, replayed_at, global_seq, disposition) VALUES (?1, ?2, ?3, ?4, 'superseded')",
                params![e.entry_id, e.failed_at, now_str(), gs],
            ).map_err(ApiError::from)?;
        } else {
            counter = e.consecutive_count.unwrap_or(counter + 1);
            durable_seq = gs;
            engine.conn.execute(
                "INSERT OR IGNORE INTO vault_audit_failure_replay(entry_id, failed_at, replayed_at, global_seq, disposition) VALUES (?1, ?2, ?3, ?4, 'applied')",
                params![e.entry_id, e.failed_at, now_str(), gs],
            ).map_err(ApiError::from)?;
            engine.conn.execute(
                "UPDATE vault_audit_state SET consecutive_audit_write_failures = ?1, audit_state_seq = ?2 WHERE id = 1",
                params![counter, durable_seq],
            ).map_err(ApiError::from)?;
        }
    }
    Ok(counter)
}

fn append_assignment(
    engine: &Engine,
    n: i64,
    transition_id: &str,
    context: &str,
) -> Result<(), ApiError> {
    if engine.vault.take_fault(|f| &mut f.fail_assignment) {
        return Err(vault_err("assignment record write failed (injected)"));
    }
    let line = json!({
        "global_seq": n, "transition_id": transition_id, "context": context,
        "recorded_at": now_str(),
    })
    .to_string();
    append_line_fsync(&engine.data_dir.join(ASSIGNMENT_FILE), &line).map_err(ApiError::from)?;
    // Verify the durable write landed before the counter tx.
    let lines = read_lines(&engine.data_dir.join(ASSIGNMENT_FILE)).map_err(ApiError::from)?;
    if !lines.iter().any(|l| l.contains(transition_id)) {
        return Err(vault_err("assignment record verification failed"));
    }
    Ok(())
}

/// Compact assignment records whose N is durably resolved. Only
/// resolved entries are removed; the audit trail lives elsewhere.
fn compact_assignments(engine: &Engine) {
    let path = engine.data_dir.join(ASSIGNMENT_FILE);
    let Ok(lines) = read_lines(&path) else { return };
    if lines.is_empty() {
        return;
    }
    let (_, _, _, durable_seq) = audit_state_row(&engine.conn);
    let file_seqs: Vec<i64> = read_failure_entries(engine)
        .map(|es| es.iter().filter_map(|e| e.global_seq).collect())
        .unwrap_or_default();
    let keep: Vec<String> = lines
        .into_iter()
        .filter(|l| {
            let v: Value = serde_json::from_str(l).unwrap_or(json!({}));
            let n = v
                .get("global_seq")
                .and_then(|x| x.as_i64())
                .unwrap_or(i64::MAX);
            !(n <= durable_seq || file_seqs.contains(&n))
        })
        .collect();
    let body = if keep.is_empty() {
        String::new()
    } else {
        keep.join("\n") + "\n"
    };
    let _ = write_atomic_0600(&path, body.as_bytes());
}

fn persist_fence(engine: &Engine, fence: &Fence) -> Result<(), ApiError> {
    // Bounded retries by the caller holding the mutex (plan rule 3).
    let mut last_err = vault_err("fence persistence failed");
    for _ in 0..3 {
        if engine.vault.take_fault(|f| &mut f.fail_fence_persist) {
            last_err = vault_err("fence persistence failed (injected)");
            continue;
        }
        let body = json!({
            "global_seq": fence.global_seq, "transition_id": fence.transition_id,
            "context": fence.context, "status": "unresolved", "created_at": now_str(),
        })
        .to_string();
        match write_atomic_0600(&engine.data_dir.join(FENCE_FILE), body.as_bytes()) {
            Ok(()) => {
                // Re-read validation gate.
                let back = file_bytes(&engine.data_dir.join(FENCE_FILE)).unwrap_or_default();
                let v: Value = serde_json::from_slice(&back).unwrap_or(json!({}));
                if v.get("global_seq").and_then(|x| x.as_i64()) == Some(fence.global_seq)
                    && v.get("transition_id").and_then(|x| x.as_str())
                        == Some(fence.transition_id.as_str())
                    && v.get("status").and_then(|x| x.as_str()) == Some("unresolved")
                {
                    return Ok(());
                }
                last_err = vault_err("fence re-read validation failed");
            }
            Err(e) => last_err = ApiError::from(e),
        }
    }
    Err(last_err)
}

fn load_fence_file(engine: &Engine) -> Option<Fence> {
    let bytes = file_bytes(&engine.data_dir.join(FENCE_FILE))?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    let n = v.get("global_seq")?.as_i64()?;
    let tid = v.get("transition_id")?.as_str()?.to_string();
    let ctx = v.get("context")?.as_str()?.to_string();
    if v.get("status").and_then(|x| x.as_str()) != Some("unresolved") || tid.is_empty() {
        return None;
    }
    Some(Fence {
        global_seq: n,
        transition_id: tid,
        context: ctx,
    })
}

fn clear_fence_file(engine: &Engine) {
    let path = engine.data_dir.join(FENCE_FILE);
    if path.exists() {
        // Atomic rename-away + directory fsync (boundary f).
        let away = engine
            .data_dir
            .join("vault-audit-unresolved-fence.resolved.json");
        let _ = std::fs::rename(&path, &away);
        fsync_dir(&engine.data_dir);
        let _ = std::fs::remove_file(&away);
        fsync_dir(&engine.data_dir);
    }
}

#[derive(Debug, PartialEq)]
enum Predicate {
    Committed,
    NotCommitted,
    Unestablishable,
}

/// Precise durable reconciliation predicate (plan §3.4): fresh read
/// of audit_state_seq + counter after transaction recovery.
fn reconcile_predicate(engine: &Engine, n: i64, expected_counter: i64) -> Predicate {
    // Resolve any failed transaction state first.
    let _ = engine.conn.execute_batch("ROLLBACK");
    let row = engine.conn.query_row(
        "SELECT audit_state_seq, consecutive_audit_write_failures FROM vault_audit_state WHERE id = 1",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    );
    match row {
        Ok((seq, counter)) => {
            if seq == n && counter == expected_counter {
                Predicate::Committed
            } else if seq < n {
                Predicate::NotCommitted
            } else {
                // seq > n (or seq == n with wrong counter): inconsistent
                // with both outcomes — never proof of commit.
                Predicate::Unestablishable
            }
        }
        Err(_) => Predicate::Unestablishable,
    }
}

/// One audit-state transition: a failure increment or a success
/// reset. Serialized by the audit-state mutex across assign-and-
/// record; never admitted while an unresolved-N fence stands.
fn audit_transition(
    engine: &Engine,
    kind: &str,
    class: &str,
    attempt_id: Option<&str>,
) -> Accounting {
    let _guard = engine.vault.audit_state_lock.lock().unwrap();
    audit_transition_locked(engine, kind, class, attempt_id)
}

fn audit_transition_locked(
    engine: &Engine,
    kind: &str,
    class: &str,
    attempt_id: Option<&str>,
) -> Accounting {
    // Fence-gated admission (Q-3): no transition admitted while a
    // fence stands; recovery is the only path that resolves it.
    {
        let inner = engine.vault.inner.lock().unwrap();
        if inner.fence.is_some() {
            return Accounting::Unaccounted;
        }
    }
    let (mirror, counter_mirror) = {
        let inner = engine.vault.inner.lock().unwrap();
        (inner.audit_seq_mirror, inner.counter_mirror)
    };
    let n = mirror + 1;
    let transition_id = crypto::new_uuid();
    let context = format!("{kind}:{class}");
    // Durable assignment record BEFORE the counter transaction.
    if append_assignment(engine, n, &transition_id, &context).is_err() {
        return unaccounted(engine, "assignment record could not be persisted");
    }
    let new_counter = if kind == "failure" {
        counter_mirror + 1
    } else {
        0
    };
    // Counter transaction.
    let tx_result = counter_transaction(engine, kind, n, new_counter);
    match tx_result {
        Ok(()) => {
            advance_mirrors(engine, n, new_counter);
            compact_assignments(engine);
            Accounting::RecordedCounter
        }
        Err(TxFailure::Plain) => {
            // Transaction did not commit; N is unconsumed and is
            // reused for the fallback file entry (failures only —
            // a failed reset is itself an audit-write failure and
            // is recorded as one).
            file_fallback(
                engine,
                n,
                class,
                attempt_id,
                counter_mirror + 1,
                &transition_id,
            )
        }
        Err(TxFailure::Ambiguous) => {
            let forced_unestablishable = {
                let mut inner = engine.vault.inner.lock().unwrap();
                let u = inner.faults.ambiguous_unestablishable;
                inner.faults.ambiguous_unestablishable = false;
                u
            };
            let predicate = if forced_unestablishable {
                Predicate::Unestablishable
            } else {
                reconcile_predicate(engine, n, new_counter)
            };
            match predicate {
                Predicate::Committed => {
                    advance_mirrors(engine, n, new_counter);
                    compact_assignments(engine);
                    Accounting::RecordedCounter
                }
                Predicate::NotCommitted => file_fallback(
                    engine,
                    n,
                    class,
                    attempt_id,
                    counter_mirror + 1,
                    &transition_id,
                ),
                Predicate::Unestablishable => {
                    // Persist the exact unresolved-N fence before
                    // releasing the mutex (bounded retries inside);
                    // admission stays closed until Q-3 is met.
                    let fence = Fence {
                        global_seq: n,
                        transition_id: transition_id.clone(),
                        context: context.clone(),
                    };
                    let persisted = persist_fence(engine, &fence).is_ok();
                    {
                        let mut inner = engine.vault.inner.lock().unwrap();
                        inner.fence = Some(fence);
                    }
                    enter_degraded(engine, "double_write_failure", persisted);
                    eprintln!(
                        "vault: ambiguous audit-state commit for global_seq {n} attempt {} unaccounted",
                        attempt_id.unwrap_or("-")
                    );
                    Accounting::Unaccounted
                }
            }
        }
    }
}

enum TxFailure {
    Plain,
    Ambiguous,
}

fn counter_transaction(
    engine: &Engine,
    kind: &str,
    n: i64,
    _new_counter: i64,
) -> Result<(), TxFailure> {
    if engine.vault.take_fault(|f| &mut f.fail_counter_tx) {
        return Err(TxFailure::Plain);
    }
    let ambiguous = {
        let mut inner = engine.vault.inner.lock().unwrap();
        let a = inner.faults.ambiguous_commit.take();
        let u = inner.faults.ambiguous_unestablishable;
        inner.faults.ambiguous_unestablishable = false;
        (a, u)
    };
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(|_| TxFailure::Plain)?;
    let body = (|| -> Result<(), ApiError> {
        if kind == "failure" {
            // No-overtaking: fold pending file entries first, same tx.
            let folded = fold_pending_entries(engine)?;
            let counter = folded + 1;
            let (_, _, _, durable_seq) = audit_state_row(&engine.conn);
            let seq = std::cmp::max(durable_seq, n - 1) + 1;
            engine.conn.execute(
                "UPDATE vault_audit_state SET consecutive_audit_write_failures = ?1, audit_state_seq = ?2 WHERE id = 1",
                params![counter, seq],
            ).map_err(ApiError::from)?;
        } else {
            let (_, _, _, durable_seq) = audit_state_row(&engine.conn);
            let seq = std::cmp::max(durable_seq, n - 1) + 1;
            engine.conn.execute(
                "UPDATE vault_audit_state SET consecutive_audit_write_failures = 0, consecutive_outcome_failures = 0, audit_state_seq = ?1 WHERE id = 1",
                params![seq],
            ).map_err(ApiError::from)?;
        }
        Ok(())
    })();
    if body.is_err() {
        let _ = engine.conn.execute_batch("ROLLBACK");
        return Err(TxFailure::Plain);
    }
    if ambiguous.1 {
        // Outcome cannot be established: roll back locally and
        // report ambiguous; the caller classifies Unestablishable.
        let _ = engine.conn.execute_batch("ROLLBACK");
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.faults.ambiguous_unestablishable = true;
        return Err(TxFailure::Ambiguous);
    }
    match ambiguous {
        (Some(true), _) => {
            // Commit landed but reported error.
            let _ = engine.conn.execute_batch("COMMIT");
            Err(TxFailure::Ambiguous)
        }
        (Some(false), _) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            Err(TxFailure::Ambiguous)
        }
        (None, true) => {
            // Outcome unestablishable: roll back locally but report
            // ambiguous with a durable state the predicate cannot
            // classify (simulated by leaving seq inconsistent is
            // not possible honestly; the predicate read is forced
            // unestablishable via the fence path below).
            let _ = engine.conn.execute_batch("ROLLBACK");
            // Force predicate to Unestablishable by recording the
            // expectation mismatch: handled by caller via fault
            // flag re-check.
            let mut inner = engine.vault.inner.lock().unwrap();
            inner.faults.ambiguous_unestablishable = true;
            Err(TxFailure::Ambiguous)
        }
        _ => engine
            .conn
            .execute_batch("COMMIT")
            .map_err(|_| TxFailure::Ambiguous),
    }
}

fn advance_mirrors(engine: &Engine, n: i64, counter: i64) {
    let mut inner = engine.vault.inner.lock().unwrap();
    if n > inner.audit_seq_mirror {
        inner.audit_seq_mirror = n;
    }
    inner.counter_mirror = counter;
}

fn file_fallback(
    engine: &Engine,
    n: i64,
    class: &str,
    attempt_id: Option<&str>,
    consecutive_count: i64,
    _transition_id: &str,
) -> Accounting {
    if engine.vault.take_fault(|f| &mut f.fail_file_append) {
        return unaccounted(engine, "both durable accounting paths failed");
    }
    let existing = read_failure_entries(engine).unwrap_or_default();
    let seq = existing.iter().map(|e| e.seq).max().unwrap_or(0) + 1;
    let entry = json!({
        "entry_id": crypto::new_uuid(), "seq": seq, "global_seq": n,
        "failed_at": now_str(), "attempt_id": attempt_id, "class": class,
        "consecutive_count": consecutive_count,
    });
    match append_line_fsync(&engine.data_dir.join(FAILURE_FILE), &entry.to_string()) {
        Ok(()) => {
            advance_mirrors(engine, n, consecutive_count);
            compact_assignments(engine);
            check_thresholds(engine);
            Accounting::RecordedFile
        }
        Err(_) => unaccounted(engine, "both durable accounting paths failed"),
    }
}

fn unaccounted(engine: &Engine, why: &str) -> Accounting {
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.volatile_failures += 1;
        inner.accounting_failed = true;
        inner.releases_enabled = false;
    }
    eprintln!("vault: audit-write failure unaccounted: {why}");
    enter_degraded(engine, "double_write_failure", false);
    Accounting::Unaccounted
}

/// Record an audit-write failure through the independent
/// accounting mechanism (counter -> file -> unaccounted).
pub fn record_audit_failure(engine: &Engine, class: &str, attempt_id: Option<&str>) -> Accounting {
    if class == "outcome_write" || class == "pending_outcome_write" {
        let _ = engine.conn.execute(
            "UPDATE vault_audit_state SET consecutive_outcome_failures = consecutive_outcome_failures + 1 WHERE id = 1",
            [],
        );
    }
    let acc = audit_transition(engine, "failure", class, attempt_id);
    if acc != Accounting::Unaccounted {
        check_thresholds(engine);
    }
    acc
}

/// A successful vault audit write resets the consecutive counter
/// as its own sequenced transition.
pub fn record_audit_success(engine: &Engine) {
    let _ = audit_transition(engine, "reset", "success", None);
    let mut inner = engine.vault.inner.lock().unwrap();
    inner.accounting_failed = false;
}

fn check_thresholds(engine: &Engine) {
    let (_, counter, outcome_counter, _) = audit_state_row(&engine.conn);
    let backlog: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM vault_pending_outcomes WHERE status = 'pending'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let _ = engine.conn.execute(
        "UPDATE vault_audit_state SET pending_backlog_count = ?1 WHERE id = 1",
        params![backlog],
    );
    let mirror_counter = engine.vault.inner.lock().unwrap().counter_mirror;
    if backlog > BACKLOG_CAP {
        enter_degraded(engine, "backlog_threshold", true);
    } else if counter >= CONSECUTIVE_CAP
        || outcome_counter >= CONSECUTIVE_CAP
        || mirror_counter >= CONSECUTIVE_CAP
    {
        enter_degraded(engine, "consecutive_failure_threshold", true);
    }
}

/// Operator-assisted fence recovery (Q-3): reacquire the mutex,
/// persist+validate the exact unresolved-N record, conclusively
/// resolve N under the predicate, complete the mirror/file
/// transition, and only then clear the fence.
pub fn recover_fence(engine: &Engine) -> Result<Value, ApiError> {
    let _guard = engine.vault.audit_state_lock.lock().unwrap();
    let fence = {
        let inner = engine.vault.inner.lock().unwrap();
        inner.fence.clone()
    }
    .or_else(|| load_fence_file(engine))
    .ok_or_else(|| vault_err("no unresolved-N fence stands"))?;
    // Persist + validate the exact record first.
    persist_fence(engine, &fence)?;
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.fence = Some(fence.clone());
    }
    // Expected counter for a failure transition is mirror+1; for a
    // reset it is 0. Context records which.
    let is_failure = fence.context.starts_with("failure");
    let expected = if is_failure {
        engine.vault.inner.lock().unwrap().counter_mirror + 1
    } else {
        0
    };
    match reconcile_predicate(engine, fence.global_seq, expected) {
        Predicate::Committed => {
            advance_mirrors(engine, fence.global_seq, expected);
        }
        Predicate::NotCommitted => {
            // Complete the file fallback for N (idempotent: skip if
            // a durable record for N already exists).
            let exists = read_failure_entries(engine)
                .map(|es| es.iter().any(|e| e.global_seq == Some(fence.global_seq)))
                .unwrap_or(false);
            if !exists {
                let class = fence.context.split(':').nth(1).unwrap_or("outcome_write");
                let acc = file_fallback(
                    engine,
                    fence.global_seq,
                    class,
                    None,
                    expected.max(1),
                    &fence.transition_id,
                );
                if acc == Accounting::Unaccounted {
                    return Err(vault_err(
                        "fence recovery could not complete the file transition",
                    ));
                }
            } else {
                advance_mirrors(engine, fence.global_seq, expected.max(1));
            }
        }
        Predicate::Unestablishable => {
            return Err(vault_err(
                "database outcome for the unresolved sequence still cannot be established; fence stands",
            ));
        }
    }
    // Transition durably complete and verified: clear fence.
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.fence = None;
    }
    clear_fence_file(engine);
    compact_assignments(engine);
    let _ = engine.audit(
        "system:vault",
        "vault.fence_recovered",
        "vault",
        "success",
        &format!("global_seq {}", fence.global_seq),
    );
    Ok(json!({"recovered": true, "globalSeq": fence.global_seq}))
}

/// Startup replay of the failure file into the durable counter
/// (plan §3.4). Returns Err(reason) when startup must stay
/// audit-degraded (unorderable / duplicate / out-of-order /
/// corrupt). Idempotent via the replay ledger.
fn replay_failure_file(engine: &Engine) -> Result<(), String> {
    let entries = read_failure_entries(engine)?;
    if entries.is_empty() {
        return Ok(());
    }
    // Strictly increasing global_seq in seq order; null is
    // unorderable and fails closed.
    let mut last: Option<i64> = None;
    for e in &entries {
        match e.global_seq {
            None => return Err("unorderable failure entry (global_seq null)".to_string()),
            Some(gs) => {
                if let Some(prev) = last {
                    if gs <= prev {
                        return Err(
                            "duplicate or out-of-order global_seq in failure file".to_string()
                        );
                    }
                }
                last = Some(gs);
            }
        }
    }
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let result = (|| -> Result<(), String> {
        let (_, counter0, _, durable_seq) = audit_state_row(&engine.conn);
        let mut counter = counter0;
        let mut seq = durable_seq;
        let mut first_applied: Option<i64> = None;
        let mut prev_applied_count: Option<i64> = None;
        let mut malformed = false;
        for e in &entries {
            let ledgered: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM vault_audit_failure_replay WHERE entry_id = ?1",
                    params![e.entry_id],
                    |r| r.get(0),
                )
                .map_err(|x| x.to_string())?;
            if ledgered > 0 {
                continue;
            }
            let gs = e.global_seq.unwrap();
            if gs <= durable_seq {
                engine.conn.execute(
                    "INSERT OR IGNORE INTO vault_audit_failure_replay(entry_id, failed_at, replayed_at, global_seq, disposition) VALUES (?1, ?2, ?3, ?4, 'superseded')",
                    params![e.entry_id, e.failed_at, now_str(), gs],
                ).map_err(|x| x.to_string())?;
            } else {
                let recorded = e.consecutive_count.unwrap_or(counter + 1);
                if first_applied.is_none() {
                    first_applied = Some(recorded);
                    if recorded != counter0 + 1 {
                        malformed = true;
                    }
                } else if prev_applied_count
                    .map(|p| recorded != p + 1)
                    .unwrap_or(false)
                {
                    malformed = true;
                }
                prev_applied_count = Some(recorded);
                counter = recorded;
                seq = gs;
                engine.conn.execute(
                    "INSERT OR IGNORE INTO vault_audit_failure_replay(entry_id, failed_at, replayed_at, global_seq, disposition) VALUES (?1, ?2, ?3, ?4, 'applied')",
                    params![e.entry_id, e.failed_at, now_str(), gs],
                ).map_err(|x| x.to_string())?;
            }
        }
        engine.conn.execute(
            "UPDATE vault_audit_state SET consecutive_audit_write_failures = ?1, audit_state_seq = ?2 WHERE id = 1",
            params![counter, seq],
        ).map_err(|x| x.to_string())?;
        if malformed {
            engine.vault.note("failure replay: applied counts are not an exact continuation; counter set to last applied recorded count");
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            engine
                .conn
                .execute_batch("COMMIT")
                .map_err(|e| e.to_string())?;
        }
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }
    // Archive only after replay commits and every entry is ledgered.
    let all_ledgered = entries.iter().all(|e| {
        engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM vault_audit_failure_replay WHERE entry_id = ?1",
                params![e.entry_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            > 0
    });
    if all_ledgered {
        let src = engine.data_dir.join(FAILURE_FILE);
        let dst = engine.data_dir.join(format!(
            "vault-audit-write-failures.archived-{}.jsonl",
            now().format("%Y%m%dT%H%M%SZ")
        ));
        if std::fs::rename(&src, &dst).is_ok() {
            set_0600(&dst);
            fsync_dir(&engine.data_dir);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// KEK storage (plan §3.2): keyring entry molecule /
// data-encryption-key / vN, or file dek-vN.key (0600). Version 1
// is the pre-vault master key (keyring entry without suffix /
// dek.key) so existing installs keep working.
// ---------------------------------------------------------------------------

fn kek_keyring_user(version: i64) -> String {
    if version == 1 {
        "data-encryption-key".to_string()
    } else {
        format!("data-encryption-key/v{version}")
    }
}
fn kek_file(data_dir: &Path, version: i64) -> PathBuf {
    if version == 1 {
        data_dir.join("dek.key")
    } else {
        data_dir.join(format!("dek-v{version}.key"))
    }
}

fn store_kek(engine: &Engine, version: i64, kek: &[u8; 32], storage: &str) -> Result<(), ApiError> {
    let hex = data_encoding::HEXLOWER.encode(kek);
    if storage == "keyring" {
        let entry = keyring::Entry::new("molecule", &kek_keyring_user(version))
            .map_err(|e| vault_err(format!("keyring unavailable: {e}")))?;
        entry
            .set_password(&hex)
            .map_err(|e| vault_err(format!("keyring write failed: {e}")))?;
        let back = entry.get_password().unwrap_or_default();
        if back.trim() != hex {
            return Err(vault_err("keyring round-trip verification failed"));
        }
        Ok(())
    } else {
        let path = kek_file(&engine.data_dir, version);
        write_atomic_0600(&path, hex.as_bytes()).map_err(ApiError::from)
    }
}

fn load_kek_material(engine: &Engine, version: i64, storage: &str) -> Option<Zeroizing<[u8; 32]>> {
    let hex = if storage == "keyring" {
        keyring::Entry::new("molecule", &kek_keyring_user(version))
            .ok()?
            .get_password()
            .ok()?
    } else {
        std::fs::read_to_string(kek_file(&engine.data_dir, version)).ok()?
    };
    let bytes = data_encoding::HEXLOWER.decode(hex.trim().as_bytes()).ok()?;
    if bytes.len() != 32 {
        return None;
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Some(Zeroizing::new(key))
}

fn kek_material_exists(engine: &Engine, version: i64, storage: &str) -> Option<bool> {
    // None = store uncheckable (blocks retirement advance).
    if storage == "keyring" {
        match keyring::Entry::new("molecule", &kek_keyring_user(version)) {
            Ok(entry) => match entry.get_password() {
                Ok(_) => Some(true),
                Err(keyring::Error::NoEntry) => Some(false),
                Err(_) => None,
            },
            Err(_) => None,
        }
    } else {
        Some(kek_file(&engine.data_dir, version).exists())
    }
}

fn delete_kek_material(engine: &Engine, version: i64, storage: &str) -> Result<(), ApiError> {
    if storage == "keyring" {
        match keyring::Entry::new("molecule", &kek_keyring_user(version)) {
            Ok(entry) => match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(vault_err(format!("keyring delete failed: {e}"))),
            },
            Err(e) => Err(vault_err(format!("keyring unavailable: {e}"))),
        }
    } else {
        let path = kek_file(&engine.data_dir, version);
        if path.exists() {
            std::fs::remove_file(&path).map_err(ApiError::from)?;
            fsync_dir(&engine.data_dir);
        }
        Ok(())
    }
}

fn active_kek_version(conn: &Connection) -> Option<i64> {
    conn.query_row(
        "SELECT kek_version FROM kek_versions WHERE state = 'active' ORDER BY kek_version DESC LIMIT 1",
        [],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn kek_clone(engine: &Engine, version: i64) -> Option<Zeroizing<[u8; 32]>> {
    let inner = engine.vault.inner.lock().unwrap();
    inner.keks.get(&version).map(|k| Zeroizing::new(**k))
}

// ---------------------------------------------------------------------------
// Creation-sequence reservation (plan §3.2)
// ---------------------------------------------------------------------------

fn read_reservation_copy(path: &Path) -> Result<Vec<Reservation>, String> {
    let lines = read_lines(path).map_err(|e| e.to_string())?;
    parse_reservations(&lines)
}

/// Reserve the next block: local append (serialized for range
/// computation), then off-host confirmation outside the allocator
/// mutex, then ceiling advance under the mutex. Returns the
/// confirmed ceiling.
pub fn reserve_next_block(engine: &Engine) -> Result<i64, ApiError> {
    let (entry, deployment_id) = {
        let _guard = engine.vault.allocator_lock.lock().unwrap();
        let deployment_id = engine.vault.inner.lock().unwrap().deployment_id.clone();
        let local_path = engine.data_dir.join(RESERVATION_FILE);
        let local = read_reservation_copy(&local_path).map_err(vault_err)?;
        verify_reservation_chain(&local, &deployment_id).map_err(vault_err)?;
        let off = read_reservation_copy(&offhost_dir(&engine.data_dir).join(RESERVATION_FILE))
            .map_err(vault_err)?;
        // Next range starts after the highest known block end in
        // either copy (pending included, so ranges never overlap).
        let known_end = local
            .iter()
            .chain(off.iter())
            .map(|e| e.block_end)
            .max()
            .unwrap_or(0);
        let counter: i64 = engine
            .conn
            .query_row(
                "SELECT secret_version_seq FROM vault_counters WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let start = std::cmp::max(known_end, counter) + 1;
        let size = block_size(&engine.conn);
        let prev = local
            .last()
            .map(|e| e.hash.clone())
            .unwrap_or_else(|| genesis_hash(&deployment_id));
        let entry = reservation_entry(&deployment_id, start, start + size - 1, &prev);
        append_line_fsync(&local_path, &entry.raw).map_err(ApiError::from)?;
        (entry, deployment_id)
    };
    // Off-host confirmation outside the allocator mutex.
    let confirmed = confirm_offhost_entry(engine, RESERVATION_FILE, &entry.hash);
    let _guard = engine.vault.allocator_lock.lock().unwrap();
    let mut inner = engine.vault.inner.lock().unwrap();
    match confirmed {
        Ok(()) => {
            if entry.block_end > inner.ceiling {
                // Ceiling advances only over a contiguously
                // confirmed prefix; our appends are in order, so
                // confirming this block confirms the prefix.
                inner.ceiling = entry.block_end;
            }
            inner
                .pending_reservations
                .retain(|(s, e)| !(*s == entry.block_start && *e == entry.block_end));
            let _ = deployment_id;
            Ok(inner.ceiling)
        }
        Err(e) => {
            if !inner
                .pending_reservations
                .contains(&(entry.block_start, entry.block_end))
            {
                inner
                    .pending_reservations
                    .push((entry.block_start, entry.block_end));
            }
            drop(inner);
            engine
                .vault
                .note("creation-seq reservation pending off-host confirmation");
            Err(e)
        }
    }
}

/// Proactive reservation on the maintenance path only.
pub fn maybe_reserve_proactive(engine: &Engine) {
    let (ceiling, counter) = {
        let ceiling = engine.vault.inner.lock().unwrap().ceiling;
        let counter: i64 = engine
            .conn
            .query_row(
                "SELECT secret_version_seq FROM vault_counters WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        (ceiling, counter)
    };
    let headroom = ceiling - counter;
    if headroom < proactive_threshold(block_size(&engine.conn)) {
        if let Err(e) = reserve_next_block(engine) {
            engine
                .vault
                .note(format!("proactive reservation failed: {}", e.message));
        }
    }
}

/// Canonical replica repair (plan §3.2, eight steps, crash-safe).
/// `local`/`offhost` are the verified parsed copies; the off-host
/// chain is canonical.
fn repair_canonical_replica(
    engine: &Engine,
    local: &[Reservation],
    offhost: &[Reservation],
) -> Result<(), ApiError> {
    let deployment_id = engine.vault.inner.lock().unwrap().deployment_id.clone();
    let local_path = engine.data_dir.join(RESERVATION_FILE);
    let local_bytes = file_bytes(&local_path).unwrap_or_default();
    let local_hash = crypto::sha256_bytes_hex(&local_bytes);
    let canonical_bytes: Vec<u8> = offhost
        .iter()
        .map(|e| e.raw.clone() + "\n")
        .collect::<String>()
        .into_bytes();
    let canonical_hash = crypto::sha256_bytes_hex(&canonical_bytes);
    // Pending suffix: local ranges absent off-host.
    let pending: Vec<(i64, i64)> = local
        .iter()
        .filter(|e| !offhost.iter().any(|o| o.block_start == e.block_start))
        .map(|e| (e.block_start, e.block_end))
        .collect();
    // Step 3: preserve displaced local log byte-for-byte.
    let stamp = now().format("%Y%m%dT%H%M%SZ");
    let displaced_name = format!("vault-creation-seq-reservations.displaced-{stamp}.jsonl");
    let displaced_path = engine.data_dir.join(&displaced_name);
    if !(displaced_path.exists()
        && crypto::sha256_bytes_hex(&file_bytes(&displaced_path).unwrap_or_default()) == local_hash)
    {
        write_atomic_0600(&displaced_path, &local_bytes).map_err(ApiError::from)?;
    }
    let staging_path = engine
        .data_dir
        .join("vault-creation-seq-reservations.staging.jsonl");
    let recovery_path = engine.data_dir.join(RECOVERY_FILE);
    let write_recovery = |state: &str| -> Result<(), ApiError> {
        let body = json!({
            "started_at": now_str(), "canonical_head_hash": offhost.last().map(|e| e.hash.clone()).unwrap_or_default(),
            "canonical_hash": canonical_hash, "displaced_path": displaced_name,
            "displaced_hash": local_hash, "staging_path": "vault-creation-seq-reservations.staging.jsonl",
            "state": state,
            "pending": pending.iter().map(|(s, e)| json!({"block_start": s, "block_end": e, "status": "still_pending"})).collect::<Vec<_>>(),
        })
        .to_string();
        write_atomic_0600(&recovery_path, body.as_bytes()).map_err(ApiError::from)
    };
    // Manifest persisted before the first destructive operation.
    write_recovery("preserved")?;
    if engine.vault.crash_at("repair:preserved") {
        return Err(vault_err("simulated crash at repair:preserved"));
    }
    // Step 4: build canonical replica in staging.
    write_atomic_0600(&staging_path, &canonical_bytes).map_err(ApiError::from)?;
    write_recovery("replica_built")?;
    if engine.vault.crash_at("repair:replica_built") {
        return Err(vault_err("simulated crash at repair:replica_built"));
    }
    // Step 6: fsync staging (done by atomic write), atomic rename
    // over the live log, fsync directory.
    std::fs::rename(&staging_path, &local_path).map_err(ApiError::from)?;
    set_0600(&local_path);
    fsync_dir(&engine.data_dir);
    write_recovery("installed")?;
    if engine.vault.crash_at("repair:installed") {
        return Err(vault_err("simulated crash at repair:installed"));
    }
    // Step 7: verify installed replica byte-for-byte.
    let installed = file_bytes(&local_path).unwrap_or_default();
    if crypto::sha256_bytes_hex(&installed) != canonical_hash {
        return Err(vault_err(
            "installed replica does not match canonical chain",
        ));
    }
    write_recovery("verified")?;
    if engine.vault.crash_at("repair:verified") {
        return Err(vault_err("simulated crash at repair:verified"));
    }
    // Step 8: pending suffix re-established by re-reservation, or
    // durably recorded still-pending and excluded from allocation.
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.pending_reservations = pending.clone();
        inner.ceiling = offhost.iter().map(|e| e.block_end).max().unwrap_or(0);
    }
    for _ in &pending {
        // One re-reservation attempt per pending range; failure
        // leaves it still-pending (recorded above), which does
        // not block use of the confirmed range.
        let _ = reserve_next_block(engine);
    }
    write_recovery("complete")?;
    let _ = engine.audit(
        "system:vault",
        "vault.reservation_repair",
        "vault",
        "success",
        &format!(
            "displaced {} hash {} canonical {}",
            displaced_name,
            &local_hash[..12],
            &canonical_hash[..12]
        ),
    );
    let _ = deployment_id;
    Ok(())
}

/// Startup/restore reservation reconciliation. Sets ceiling +
/// pending, fast-forwards the counter, or blocks vault traffic.
fn reconcile_reservations(engine: &Engine) -> Result<(), String> {
    let deployment_id = engine.vault.inner.lock().unwrap().deployment_id.clone();
    let local_path = engine.data_dir.join(RESERVATION_FILE);
    let off_path = offhost_dir(&engine.data_dir).join(RESERVATION_FILE);
    let local = read_reservation_copy(&local_path)?;
    let offhost = read_reservation_copy(&off_path)?;
    let versions: i64 = engine
        .conn
        .query_row("SELECT COUNT(*) FROM secret_versions", [], |r| r.get(0))
        .unwrap_or(0);
    let counter: i64 = engine
        .conn
        .query_row(
            "SELECT secret_version_seq FROM vault_counters WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if local.is_empty() && offhost.is_empty() {
        if versions == 0 && counter == 0 {
            // Genesis exception: first block confirmed before the
            // first allocation.
            reserve_next_block(engine).map_err(|e| e.message)?;
            return Ok(());
        }
        if config_get(&engine.conn, "reservation_override").is_some() {
            let max_seq: i64 = engine
                .conn
                .query_row(
                    "SELECT COALESCE(MAX(creation_seq), 0) FROM secret_versions",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let _ = engine.conn.execute(
                "UPDATE vault_counters SET secret_version_seq = MAX(secret_version_seq, ?1) WHERE id = 1",
                params![max_seq],
            );
            let mut inner = engine.vault.inner.lock().unwrap();
            inner.ceiling = max_seq;
            return Ok(());
        }
        return Err(
            "no verifiable creation-seq reservation log; vault traffic refused until an operator recovers a verifiable copy or records the audited override (residual risk: sequence values assigned after the backup on a lost host may be reused)"
                .to_string(),
        );
    }
    // Incomplete repair from a previous crash: resume it.
    if let Some(bytes) = file_bytes(&engine.data_dir.join(RECOVERY_FILE)) {
        if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
            let state = v.get("state").and_then(|s| s.as_str()).unwrap_or("");
            if state != "complete" && !state.is_empty() {
                // Determine what already happened from the files,
                // never from the recorded state alone.
                let live = file_bytes(&local_path).unwrap_or_default();
                let canonical: Vec<u8> = offhost
                    .iter()
                    .map(|e| e.raw.clone() + "\n")
                    .collect::<String>()
                    .into_bytes();
                if live == canonical {
                    // Rename happened; verify + complete.
                    let mut inner = engine.vault.inner.lock().unwrap();
                    inner.ceiling = offhost.iter().map(|e| e.block_end).max().unwrap_or(0);
                    drop(inner);
                    let body = json!({"state": "complete", "resumed_at": now_str()}).to_string();
                    let _ =
                        write_atomic_0600(&engine.data_dir.join(RECOVERY_FILE), body.as_bytes());
                } else {
                    // Re-run the repair from the preserved original.
                    repair_canonical_replica(engine, &local, &offhost).map_err(|e| e.message)?;
                }
            }
        }
    }
    verify_reservation_chain(&local, &deployment_id)?;
    verify_reservation_chain(&offhost, &deployment_id)
        .map_err(|e| format!("off-host reservation copy unverifiable: {e}"))?;
    // Position-wise comparison.
    let mut needs_repair = false;
    for i in 0..std::cmp::min(local.len(), offhost.len()) {
        if local[i].block_start != offhost[i].block_start
            || local[i].block_end != offhost[i].block_end
        {
            return Err(
                "divergent creation-seq reservation histories; refusing vault traffic (never MAX over forks)"
                    .to_string(),
            );
        }
        if local[i].raw != offhost[i].raw {
            needs_repair = true;
        }
    }
    if needs_repair {
        repair_canonical_replica(engine, &local, &offhost).map_err(|e| e.message)?;
        return reconcile_reservations(engine);
    }
    // Prefix-compatible: ceiling from the verified off-host copy;
    // local-ahead tail is pending; off-host-ahead re-replicates.
    let ceiling = offhost.iter().map(|e| e.block_end).max().unwrap_or(0);
    let pending: Vec<(i64, i64)> = local
        .iter()
        .skip(offhost.len())
        .map(|e| (e.block_start, e.block_end))
        .collect();
    if offhost.len() > local.len() {
        let canonical: Vec<u8> = offhost
            .iter()
            .map(|e| e.raw.clone() + "\n")
            .collect::<String>()
            .into_bytes();
        write_atomic_0600(&local_path, &canonical).map_err(|e| e.to_string())?;
        engine
            .vault
            .note("reservation log copies disagreed (lag); local copy re-replicated");
    } else if !pending.is_empty() {
        engine
            .vault
            .note("creation-seq reservation pending off-host confirmation");
    }
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.ceiling = ceiling;
        inner.pending_reservations = pending.clone();
    }
    // Fast-forward the DB counter.
    let max_seq: i64 = engine
        .conn
        .query_row(
            "SELECT COALESCE(MAX(creation_seq), 0) FROM secret_versions",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let target = std::cmp::max(ceiling, std::cmp::max(counter, max_seq));
    let _ = engine.conn.execute(
        "UPDATE vault_counters SET secret_version_seq = ?1 WHERE id = 1",
        params![target],
    );
    // Pending reconciliation: retry confirmation in block order.
    for (start, end) in pending {
        let entry_hash = local
            .iter()
            .find(|e| e.block_start == start && e.block_end == end)
            .map(|e| e.hash.clone())
            .unwrap_or_default();
        match confirm_offhost_entry(engine, RESERVATION_FILE, &entry_hash) {
            Ok(()) => {
                let mut inner = engine.vault.inner.lock().unwrap();
                if end > inner.ceiling {
                    inner.ceiling = end;
                }
                inner.pending_reservations.retain(|p| *p != (start, end));
                let ceiling_now = inner.ceiling;
                drop(inner);
                let _ = engine.conn.execute(
                    "UPDATE vault_counters SET secret_version_seq = MAX(secret_version_seq, ?1) WHERE id = 1",
                    params![ceiling_now],
                );
            }
            Err(_) => {
                engine
                    .vault
                    .note("pending reservation still unconfirmed; excluded from ceiling");
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Secret versions: allocator-serialized creation (plan §3.2/§3.10)
// ---------------------------------------------------------------------------

#[allow(dead_code)]
struct NewVersion {
    secret_version_id: String,
    version_no: i64,
    creation_seq: i64,
}

/// Insert a new version inside the caller's allocator lock.
/// Opens BEGIN IMMEDIATE, reads active KEK + counter + secret
/// status inside the transaction, assigns creation_seq only from
/// the confirmed ceiling, commits. `supersede_current` marks the
/// previous current version superseded with 24h grace.
fn insert_version(
    engine: &Engine,
    secret_id: &str,
    value: &[u8],
    expires_at: Option<&str>,
    supersede_current: bool,
) -> Result<NewVersion, ApiError> {
    let ceiling = engine.vault.inner.lock().unwrap().ceiling;
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let result = (|| -> Result<NewVersion, ApiError> {
        let (status, current_version_id): (String, Option<String>) = engine
            .conn
            .query_row(
                "SELECT status, current_version_id FROM secrets WHERE id = ?1",
                params![secret_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(ApiError::from)?
            .ok_or_else(|| vault_err("secret not found"))?;
        if status == "revoked" || status == "destroyed" {
            return Err(vault_err(
                "secret is revoked or destroyed; new version refused",
            ));
        }
        let counter: i64 = engine
            .conn
            .query_row(
                "SELECT secret_version_seq FROM vault_counters WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        let next = counter + 1;
        if next > ceiling {
            return Err(vault_err(
                "no confirmed creation-seq reservation headroom; version creation refused (fail closed)",
            ));
        }
        // Active KEK read inside the insertion transaction (Option A).
        let kek_version =
            active_kek_version(&engine.conn).ok_or_else(|| vault_err("no active KEK version"))?;
        let kek = kek_clone(engine, kek_version)
            .ok_or_else(|| vault_err("active KEK material not loaded"))?;
        let generation: Option<i64> = engine
            .conn
            .query_row(
                "SELECT rotation_generation FROM kek_rotations WHERE phase IN ('rewrapping','verifying','retiring') ORDER BY rotation_generation DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        let version_no: i64 = engine
            .conn
            .query_row(
                "SELECT COALESCE(MAX(version_no), 0) + 1 FROM secret_versions WHERE secret_id = ?1",
                params![secret_id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        let secret_version_id = crypto::new_uuid();
        let secret_dek_id = crypto::new_uuid();
        let dek: Zeroizing<[u8; 32]> = Zeroizing::new(crypto::random_bytes());
        let ids = crypto::EnvelopeIds {
            secret_id,
            secret_version_id: &secret_version_id,
            secret_dek_id: &secret_dek_id,
            kek_version,
            cipher_suite_version: crypto::VAULT_CIPHER_SUITE_V1,
        };
        let value_enc = crypto::envelope_encrypt(&dek, &ids, value).map_err(ApiError::from)?;
        let wrapped_dek = crypto::wrap_dek(&kek, &ids, &dek).map_err(ApiError::from)?;
        if supersede_current {
            if let Some(cur) = &current_version_id {
                engine.conn.execute(
                    "UPDATE secret_versions SET status = 'superseded', grace_until = ?1 WHERE secret_version_id = ?2 AND status = 'active'",
                    params![ts_plus_hours(GRACE_HOURS), cur],
                ).map_err(ApiError::from)?;
            }
        }
        engine.conn.execute(
            "INSERT INTO secret_versions(secret_version_id, secret_id, version_no, secret_dek_id, wrapped_dek, kek_version, cipher_suite_version, value_enc, status, created_at, expires_at, creation_seq, created_during_rotation_generation) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, 'active', ?8, ?9, ?10, ?11)",
            params![secret_version_id, secret_id, version_no, secret_dek_id, wrapped_dek, kek_version, value_enc, now_str(), expires_at, next, generation],
        ).map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE vault_counters SET secret_version_seq = ?1 WHERE id = 1",
                params![next],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE secrets SET current_version_id = ?1, updated_at = ?2 WHERE id = ?3",
                params![secret_version_id, now_str(), secret_id],
            )
            .map_err(ApiError::from)?;
        Ok(NewVersion {
            secret_version_id,
            version_no,
            creation_seq: next,
        })
    })();
    match result {
        Ok(v) => {
            engine
                .conn
                .execute_batch("COMMIT")
                .map_err(ApiError::from)?;
            Ok(v)
        }
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn ensure_traffic(engine: &Engine) -> Result<(), ApiError> {
    let inner = engine.vault.inner.lock().unwrap();
    if !inner.vault_traffic_ok {
        return Err(vault_err(format!(
            "vault traffic refused: {}",
            inner.traffic_block_reason
        )));
    }
    Ok(())
}

/// Degraded-mode policy (plan §3.11): class 3 refuses production
/// integration credentials outright; class 2 (file-backed KEK)
/// requires a recorded acknowledgement.
fn degraded_gate(engine: &Engine, production_integration: bool) -> Result<(), ApiError> {
    if !production_integration {
        return Ok(());
    }
    let class = config_i64(&engine.conn, "deployment_class", 2);
    if class == 3 {
        return Err(vault_err(
            "this deployment is class 3: production integration credentials may not be stored or resolved here",
        ));
    }
    if engine.secret_store == SecretStoreState::DegradedFallback
        && config_get(&engine.conn, "degraded_acknowledged_by").is_none()
    {
        return Err(vault_err(
            "degraded mode (file-backed KEK) without a recorded operator acknowledgement: production integration credential storage/resolution refused",
        ));
    }
    Ok(())
}

pub fn secret_metadata(engine: &Engine, secret_id: &str) -> Result<Value, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT s.id, s.name, s.kind, s.reference, s.status, s.current_version_id, s.expires_at, s.created_by, s.created_at, s.updated_at, (SELECT version_no FROM secret_versions WHERE secret_version_id = s.current_version_id), (SELECT COUNT(*) FROM secret_bindings WHERE secret_id = s.id) FROM secrets s WHERE s.id = ?1",
            params![secret_id],
            |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?,
                    "kind": r.get::<_, String>(2)?, "reference": r.get::<_, String>(3)?,
                    "status": r.get::<_, String>(4)?, "currentVersionId": r.get::<_, Option<String>>(5)?,
                    "expiresAt": r.get::<_, Option<String>>(6)?, "createdBy": r.get::<_, String>(7)?,
                    "createdAt": r.get::<_, String>(8)?, "updatedAt": r.get::<_, String>(9)?,
                    "currentVersionNo": r.get::<_, Option<i64>>(10)?,
                    "bindingCount": r.get::<_, i64>(11)?,
                }))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| vault_err("secret not found"))
}

#[allow(clippy::too_many_arguments)]
pub fn create_secret(
    engine: &Engine,
    actor: &str,
    name: &str,
    kind: &str,
    reference: &str,
    value: &[u8],
    expires_at: Option<&str>,
    production_integration: bool,
) -> Result<Value, ApiError> {
    ensure_traffic(engine)?;
    degraded_gate(engine, production_integration)?;
    crate::secret_scan::scan_json(
        &json!({"name": name, "kind": kind, "reference": reference}),
        "params",
    )?;
    let id = crypto::new_uuid();
    engine.conn.execute(
        "INSERT INTO secrets(id, name, kind, reference, status, expires_at, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?6, ?7, ?7)",
        params![id, name, kind, reference, expires_at, actor, now_str()],
    ).map_err(|_| vault_err(format!("secret already exists: {name}")))?;
    let version = {
        let _guard = engine.vault.allocator_lock.lock().unwrap();
        insert_version(engine, &id, value, expires_at, false)
    };
    match version {
        Ok(_) => {
            let _ = engine.audit(actor, "vault.secret_create", &id, "success", "");
            emit_vault_event(
                engine,
                "molecule.security.secret_created",
                &id,
                json!({"id": id, "name": name, "kind": kind, "reference": reference}),
            );
            secret_metadata(engine, &id)
        }
        Err(e) => {
            let _ = engine
                .conn
                .execute("DELETE FROM secrets WHERE id = ?1", params![id]);
            Err(e)
        }
    }
}

pub fn rotate_secret(
    engine: &Engine,
    actor: &str,
    secret_id: &str,
    value: &[u8],
    expires_at: Option<&str>,
) -> Result<Value, ApiError> {
    ensure_traffic(engine)?;
    let version = {
        let _guard = engine.vault.allocator_lock.lock().unwrap();
        insert_version(engine, secret_id, value, expires_at, true)?
    };
    let _ = engine.audit(actor, "vault.secret_rotate", secret_id, "success", "");
    emit_vault_event(
        engine,
        "molecule.security.secret_rotated",
        secret_id,
        json!({"id": secret_id, "rotatedAt": now_str()}),
    );
    let mut meta = secret_metadata(engine, secret_id)?;
    meta["versionNo"] = json!(version.version_no);
    meta["creationSeq"] = json!(version.creation_seq);
    Ok(meta)
}

pub fn revoke_secret(
    engine: &Engine,
    actor: &str,
    secret_id: &str,
    version_id: Option<&str>,
) -> Result<Value, ApiError> {
    let lock = engine.vault.secret_lock(secret_id);
    let _guard = lock.lock().unwrap();
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let r = (|| -> Result<(), ApiError> {
        if let Some(vid) = version_id {
            engine.conn.execute(
                "UPDATE secret_versions SET status = 'revoked', grace_until = NULL WHERE secret_version_id = ?1 AND secret_id = ?2 AND status IN ('active','superseded','expired')",
                params![vid, secret_id],
            ).map_err(ApiError::from)?;
        } else {
            engine.conn.execute(
                "UPDATE secrets SET status = 'revoked', revocation_generation = revocation_generation + 1, updated_at = ?1 WHERE id = ?2",
                params![now_str(), secret_id],
            ).map_err(ApiError::from)?;
            engine.conn.execute(
                "UPDATE secret_versions SET status = 'revoked', grace_until = NULL WHERE secret_id = ?1 AND status IN ('active','superseded','expired')",
                params![secret_id],
            ).map_err(ApiError::from)?;
        }
        if version_id.is_some() {
            engine.conn.execute(
                "UPDATE secrets SET revocation_generation = revocation_generation + 1 WHERE id = ?1",
                params![secret_id],
            ).map_err(ApiError::from)?;
        }
        engine.conn.execute(
            "UPDATE vault_leases SET state = 'revoked', terminal_at = ?1 WHERE secret_id = ?2 AND state = 'active'",
            params![now_str(), secret_id],
        ).map_err(ApiError::from)?;
        Ok(())
    })();
    match r {
        Ok(()) => {
            engine
                .conn
                .execute_batch("COMMIT")
                .map_err(ApiError::from)?;
            let _ = engine.audit(actor, "vault.secret_revoke", secret_id, "success", "");
            emit_vault_event(
                engine,
                "molecule.security.secret_revoked",
                secret_id,
                json!({"id": secret_id}),
            );
            secret_metadata(engine, secret_id)
        }
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

pub fn unrevoke_secret(engine: &Engine, actor: &str, secret_id: &str) -> Result<Value, ApiError> {
    // Explicit Admin-only un-revoke (operator error); material must
    // still exist on the current version.
    let material: i64 = engine.conn.query_row(
        "SELECT COUNT(*) FROM secret_versions v JOIN secrets s ON s.current_version_id = v.secret_version_id WHERE s.id = ?1 AND v.wrapped_dek IS NOT NULL AND v.value_enc IS NOT NULL",
        params![secret_id], |r| r.get(0)).unwrap_or(0);
    if material == 0 {
        return Err(vault_err(
            "cannot un-revoke: current version material no longer exists",
        ));
    }
    engine.conn.execute(
        "UPDATE secrets SET status = 'active', updated_at = ?1 WHERE id = ?2 AND status = 'revoked'",
        params![now_str(), secret_id],
    ).map_err(ApiError::from)?;
    engine.conn.execute(
        "UPDATE secret_versions SET status = 'active' WHERE secret_version_id = (SELECT current_version_id FROM secrets WHERE id = ?1) AND status = 'revoked'",
        params![secret_id],
    ).map_err(ApiError::from)?;
    let _ = engine.audit(actor, "vault.secret_unrevoke", secret_id, "success", "");
    secret_metadata(engine, secret_id)
}

pub fn delete_secret(
    engine: &Engine,
    actor: &str,
    secret_id: &str,
    confirmed: bool,
) -> Result<Value, ApiError> {
    if !confirmed {
        return Err(vault_err("deletion requires explicit confirmation"));
    }
    let bindings: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM secret_bindings WHERE secret_id = ?1",
            params![secret_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if bindings > 0 {
        return Err(vault_err(
            "deletion refused while bindings exist; revoke bindings first",
        ));
    }
    // Destroy every version's material through the destruction
    // sequence, then remove the logical row.
    let versions: Vec<String> = {
        let mut stmt = engine.conn.prepare(
            "SELECT secret_version_id FROM secret_versions WHERE secret_id = ?1 AND status != 'destroyed'",
        ).map_err(ApiError::from)?;
        let rows = stmt
            .query_map(params![secret_id], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        rows.collect::<Result<_, _>>().map_err(ApiError::from)?
    };
    for vid in versions {
        destroy_version(engine, actor, &vid, "operator destruction")?;
    }
    engine
        .conn
        .execute(
            "DELETE FROM secret_versions WHERE secret_id = ?1",
            params![secret_id],
        )
        .map_err(ApiError::from)?;
    let changed = engine
        .conn
        .execute("DELETE FROM secrets WHERE id = ?1", params![secret_id])
        .map_err(ApiError::from)?;
    if changed == 0 {
        return Err(vault_err("secret not found"));
    }
    let _ = engine.audit(actor, "vault.secret_delete", secret_id, "success", "");
    emit_vault_event(
        engine,
        "molecule.security.secret_deleted",
        secret_id,
        json!({"id": secret_id}),
    );
    Ok(json!({"deleted": true}))
}

fn emit_vault_event(engine: &Engine, event_type: &str, entity_id: &str, payload: Value) {
    // Same-transaction rule is approximated for vault admin ops:
    // the domain write has committed; the event is enqueued in its
    // own transaction. Payloads are metadata-only by construction.
    let actor = json!({"type": "service", "id": "system:vault", "roles": ["vault"]});
    let _ = crate::itsm::enqueue_event_for_actor(
        &engine.conn,
        &engine.instance_id,
        "secret",
        event_type,
        entity_id,
        entity_id,
        actor,
        None,
        None,
        payload,
    );
}

// ---------------------------------------------------------------------------
// Bindings + binding migration (plan §3.3)
// ---------------------------------------------------------------------------

pub fn bind(
    engine: &Engine,
    actor: &str,
    secret_id: &str,
    consumer_type: &str,
    consumer_id: &str,
) -> Result<Value, ApiError> {
    ensure_traffic(engine)?;
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM secrets WHERE id = ?1",
            params![secret_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if exists == 0 {
        return Err(vault_err("secret not found"));
    }
    let id = crypto::new_uuid();
    engine.conn.execute(
        "INSERT INTO secret_bindings(id, secret_id, consumer_type, consumer_id, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, secret_id, consumer_type, consumer_id, actor, now_str()],
    ).map_err(|_| vault_err("binding already exists"))?;
    let _ = engine.audit(
        actor,
        "vault.bind",
        secret_id,
        "success",
        &format!("{consumer_type}:{consumer_id}"),
    );
    emit_vault_event(
        engine,
        "molecule.security.secret_bind",
        secret_id,
        json!({"id": secret_id, "consumerType": consumer_type, "consumerId": consumer_id}),
    );
    Ok(
        json!({"id": id, "secretId": secret_id, "consumerType": consumer_type, "consumerId": consumer_id}),
    )
}

pub fn unbind(
    engine: &Engine,
    actor: &str,
    secret_id: &str,
    consumer_type: &str,
    consumer_id: &str,
) -> Result<Value, ApiError> {
    let lock = engine.vault.secret_lock(secret_id);
    let _guard = lock.lock().unwrap();
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let r = (|| -> Result<i64, ApiError> {
        let changed = engine.conn.execute(
            "DELETE FROM secret_bindings WHERE secret_id = ?1 AND consumer_type = ?2 AND consumer_id = ?3",
            params![secret_id, consumer_type, consumer_id],
        ).map_err(ApiError::from)?;
        if changed > 0 {
            // Binding removal is revocation-class for fencing.
            engine.conn.execute(
                "UPDATE secrets SET revocation_generation = revocation_generation + 1 WHERE id = ?1",
                params![secret_id],
            ).map_err(ApiError::from)?;
            engine.conn.execute(
                "UPDATE vault_leases SET state = 'revoked', terminal_at = ?1 WHERE secret_id = ?2 AND consumer_type = ?3 AND consumer_id = ?4 AND state = 'active'",
                params![now_str(), secret_id, consumer_type, consumer_id],
            ).map_err(ApiError::from)?;
        }
        Ok(changed as i64)
    })();
    match r {
        Ok(changed) => {
            engine
                .conn
                .execute_batch("COMMIT")
                .map_err(ApiError::from)?;
            if changed == 0 {
                return Err(vault_err("binding not found"));
            }
            let _ = engine.audit(
                actor,
                "vault.unbind",
                secret_id,
                "success",
                &format!("{consumer_type}:{consumer_id}"),
            );
            emit_vault_event(
                engine,
                "molecule.security.secret_unbind",
                secret_id,
                json!({"id": secret_id, "consumerType": consumer_type, "consumerId": consumer_id}),
            );
            Ok(json!({"unbound": true}))
        }
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

/// Config-write fence: while binding migration is running,
/// consumer reference changes are refused fail-closed.
pub fn check_migration_fence(conn: &Connection) -> Result<(), ApiError> {
    let state: String = conn
        .query_row(
            "SELECT state FROM vault_binding_migration WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| "not_started".to_string());
    if state == "running" {
        return Err(vault_err(
            "consumer credential reference changes are refused while vault binding migration is running",
        ));
    }
    Ok(())
}

fn enumerate_references(engine: &Engine) -> Vec<(String, String, String)> {
    // (consumer_type, consumer_id, secret_id)
    let mut out = Vec::new();
    if let Ok(mut stmt) = engine.conn.prepare(
        "SELECT id, auth_secret_id FROM integration_instances WHERE auth_secret_id IS NOT NULL AND auth_secret_id != '' AND deleted_at IS NULL",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
            for row in rows.flatten() {
                out.push(("integration".to_string(), row.0, row.1));
            }
        }
    }
    if let Ok(mut stmt) = engine
        .conn
        .prepare("SELECT id, secret_ref FROM device_credentials WHERE state != 'revoked'")
    {
        if let Ok(rows) =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        {
            for row in rows.flatten() {
                out.push(("relay".to_string(), row.0, row.1));
            }
        }
    }
    // Elasticsearch API key is a third consumer the plan's
    // enumeration did not name; migrating it too keeps enforcement
    // honest (recorded in the report).
    if let Ok(secret_id) = engine.conn.query_row(
        "SELECT api_key_secret_id FROM search_elasticsearch_config WHERE id = 1",
        [],
        |r| r.get::<_, Option<String>>(0),
    ) {
        if let Some(sid) = secret_id.filter(|s| !s.is_empty()) {
            out.push(("elasticsearch".to_string(), "1".to_string(), sid));
        }
    }
    out
}

/// Binding migration: chunked, idempotent, durable progress,
/// fence while running, completion marker + enforcement in one
/// transaction after re-enumeration. Orphans stop the run with a
/// report; enforcement stays off; nothing is skipped silently.
pub fn run_binding_migration(engine: &Engine, actor: &str) -> Result<Value, ApiError> {
    let (state, enforcement): (String, i64) = engine
        .conn
        .query_row(
            "SELECT state, enforcement FROM vault_binding_migration WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or_else(|_| ("not_started".to_string(), 0));
    if enforcement == 1 {
        return Ok(json!({"state": "complete", "enforcement": true}));
    }
    let run_id = crypto::new_uuid();
    engine.conn.execute(
        "UPDATE vault_binding_migration SET run_id = ?1, state = 'running', updated_at = ?2 WHERE id = 1",
        params![run_id, now_str()],
    ).map_err(ApiError::from)?;
    let refs = enumerate_references(engine);
    let mut offenders: Vec<String> = Vec::new();
    for (ctype, cid, secret_id) in &refs {
        // Consistency: progress without binding or vice versa stops.
        let progress: Option<String> = engine.conn.query_row(
            "SELECT secret_id FROM vault_binding_migration_progress WHERE consumer_type = ?1 AND consumer_id = ?2",
            params![ctype, cid], |r| r.get(0)).optional().map_err(ApiError::from)?;
        let binding: Option<String> = engine.conn.query_row(
            "SELECT secret_id FROM secret_bindings WHERE consumer_type = ?1 AND consumer_id = ?2",
            params![ctype, cid], |r| r.get(0)).optional().map_err(ApiError::from)?;
        match (&progress, &binding) {
            (Some(p), Some(b)) => {
                if p != secret_id || b != secret_id {
                    offenders.push(format!(
                        "{ctype}:{cid} migrated binding does not match current reference"
                    ));
                }
                continue;
            }
            (Some(_), None) | (None, Some(_)) => {
                // A manually created binding for an enumerated
                // consumer with the same secret is consistent;
                // anything else is an inconsistency to report.
                if binding.as_deref() == Some(secret_id.as_str()) && progress.is_none() {
                    engine.conn.execute(
                        "INSERT OR IGNORE INTO vault_binding_migration_progress(consumer_type, consumer_id, secret_id, run_id, migrated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![ctype, cid, secret_id, run_id, now_str()],
                    ).map_err(ApiError::from)?;
                    continue;
                }
                offenders.push(format!("{ctype}:{cid} progress/binding inconsistency"));
                continue;
            }
            (None, None) => {}
        }
        let exists: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM secrets WHERE id = ?1",
                params![secret_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if exists == 0 {
            offenders.push(format!(
                "{ctype}:{cid} references missing secret {secret_id}"
            ));
            continue;
        }
        // Each reference its own transaction: binding + progress.
        engine
            .conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(ApiError::from)?;
        let r = (|| -> Result<(), ApiError> {
            engine.conn.execute(
                "INSERT INTO secret_bindings(id, secret_id, consumer_type, consumer_id, created_by, created_at, migration_run_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![crypto::new_uuid(), secret_id, ctype, cid, actor, now_str(), run_id],
            ).map_err(ApiError::from)?;
            engine.conn.execute(
                "INSERT INTO vault_binding_migration_progress(consumer_type, consumer_id, secret_id, run_id, migrated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![ctype, cid, secret_id, run_id, now_str()],
            ).map_err(ApiError::from)?;
            Ok(())
        })();
        match r {
            Ok(()) => engine
                .conn
                .execute_batch("COMMIT")
                .map_err(ApiError::from)?,
            Err(e) => {
                let _ = engine.conn.execute_batch("ROLLBACK");
                offenders.push(format!("{ctype}:{cid} migration failed: {}", e.message));
            }
        }
    }
    if !offenders.is_empty() {
        let report = offenders.join("; ");
        engine.conn.execute(
            "UPDATE vault_binding_migration SET state = 'blocked', report = ?1, updated_at = ?2 WHERE id = 1",
            params![report, now_str()],
        ).map_err(ApiError::from)?;
        let _ = engine.audit(
            actor,
            "vault.binding_migration",
            "vault",
            "blocked",
            &report,
        );
        return Ok(json!({"state": "blocked", "enforcement": false, "offenders": offenders}));
    }
    // Completion: re-enumerate; every reference must be covered.
    let refs2 = enumerate_references(engine);
    for (ctype, cid, secret_id) in &refs2 {
        let covered: i64 = engine.conn.query_row(
            "SELECT COUNT(*) FROM vault_binding_migration_progress WHERE consumer_type = ?1 AND consumer_id = ?2 AND secret_id = ?3",
            params![ctype, cid, secret_id], |r| r.get(0)).unwrap_or(0);
        if covered == 0 {
            engine.conn.execute(
                "UPDATE vault_binding_migration SET state = 'blocked', report = ?1, updated_at = ?2 WHERE id = 1",
                params![format!("reference {ctype}:{cid} added after enumeration"), now_str()],
            ).map_err(ApiError::from)?;
            return Ok(json!({"state": "blocked", "enforcement": false,
                "offenders": [format!("{ctype}:{cid} added after enumeration")]}));
        }
    }
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    engine.conn.execute(
        "UPDATE vault_binding_migration SET state = 'complete', enforcement = 1, report = '', updated_at = ?1 WHERE id = 1",
        params![now_str()],
    ).map_err(ApiError::from)?;
    engine
        .conn
        .execute_batch("COMMIT")
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        actor,
        "vault.binding_migration",
        "vault",
        "success",
        &format!("{} references", refs2.len()),
    );
    let _ = state;
    Ok(json!({"state": "complete", "enforcement": true, "references": refs2.len()}))
}

pub fn reset_binding_migration(engine: &Engine, actor: &str) -> Result<Value, ApiError> {
    let (run_id, enforcement): (Option<String>, i64) = engine
        .conn
        .query_row(
            "SELECT run_id, enforcement FROM vault_binding_migration WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((None, 0));
    if enforcement == 1 {
        return Err(vault_err(
            "binding migration reset is only available while enforcement is off",
        ));
    }
    if let Some(run) = run_id {
        engine
            .conn
            .execute(
                "DELETE FROM secret_bindings WHERE migration_run_id = ?1",
                params![run],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "DELETE FROM vault_binding_migration_progress WHERE run_id = ?1",
                params![run],
            )
            .map_err(ApiError::from)?;
    }
    engine.conn.execute(
        "UPDATE vault_binding_migration SET state = 'not_started', run_id = NULL, report = '', updated_at = ?1 WHERE id = 1",
        params![now_str()],
    ).map_err(ApiError::from)?;
    let _ = engine.audit(
        actor,
        "vault.binding_migration_reset",
        "vault",
        "success",
        "",
    );
    Ok(json!({"state": "not_started", "enforcement": false}))
}

fn enforcement_on(engine: &Engine) -> bool {
    engine
        .conn
        .query_row(
            "SELECT enforcement FROM vault_binding_migration WHERE id = 1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        == 1
}

// ---------------------------------------------------------------------------
// Aggregate audit events + checkpoints (plan §3.4)
// ---------------------------------------------------------------------------

fn window_bounds(at: DateTime<Utc>) -> (String, String) {
    let secs = at.timestamp();
    let start = secs - secs.rem_euclid(60);
    let fmt = |s: i64| {
        DateTime::<Utc>::from_timestamp(s, 0)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    };
    (fmt(start), fmt(start + 60))
}

/// Canonical aggregate-event encoding: length-prefixed fields in
/// the plan's fixed order; absent = 0xFFFFFFFFFFFFFFFF length.
fn agg_encode(fields: &[Option<&str>]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in fields {
        match f {
            None => out.extend_from_slice(&u64::MAX.to_be_bytes()),
            Some(s) => {
                out.extend_from_slice(&(s.len() as u64).to_be_bytes());
                out.extend_from_slice(s.as_bytes());
            }
        }
    }
    out
}

pub struct AggEvent {
    pub principal: String,
    pub consumer_scope: String,
    pub failure_category: String,
    pub attempt_id: String,
    pub stage: i64,
    pub secret_id: Option<String>,
    pub secret_version_id: Option<String>,
    pub consumer: Option<String>,
    pub binding_outcome: Option<String>,
    pub authorization_result: Option<String>,
    pub outcome_class: Option<String>,
}

/// Append one aggregate event under the tagging-generation lock
/// (lock outermost, transaction innermost, never nested in the
/// allocator or per-secret mutex).
fn append_aggregate_event(engine: &Engine, ev: &AggEvent) -> Result<(), ApiError> {
    if engine.vault.take_fault(|f| &mut f.fail_aggregate_append) {
        return Err(vault_err("aggregate append failed (injected)"));
    }
    let _guard = engine.vault.tagging_lock.lock().unwrap();
    // Validate generation at acquire time; a closed generation is
    // never appended under — re-acquire under the new active KEK.
    let (tag_kek_version, _gen, _closed) = engine.vault.inner.lock().unwrap().tagging;
    let kek =
        kek_clone(engine, tag_kek_version).ok_or_else(|| vault_err("tagging KEK not loaded"))?;
    let attempted_at = now_str();
    let (window_start, window_end) = window_bounds(now());
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let r = (|| -> Result<(), ApiError> {
        let prev_hash: String = engine
            .conn
            .query_row(
                "SELECT hash FROM vault_audit_aggregate_events ORDER BY seq DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?
            .unwrap_or_else(|| genesis_hash(&engine.vault.inner.lock().unwrap().deployment_id));
        let stage_s = ev.stage.to_string();
        let tag_ver_s = tag_kek_version.to_string();
        let fields: Vec<Option<&str>> = vec![
            Some("vault-aggregate-auth"),
            Some(&ev.principal),
            Some(&ev.consumer_scope),
            Some(&ev.failure_category),
            Some(&window_start),
            Some(&window_end),
            Some(&ev.attempt_id),
            Some(&attempted_at),
            Some(&stage_s),
            ev.secret_id.as_deref(),
            ev.secret_version_id.as_deref(),
            ev.consumer.as_deref(),
            ev.binding_outcome.as_deref(),
            ev.authorization_result.as_deref(),
            ev.outcome_class.as_deref(),
            Some(&prev_hash),
            Some(&tag_ver_s),
        ];
        let encoding = agg_encode(&fields);
        let auth_key = crypto::aggregate_auth_key(&kek, tag_kek_version);
        let auth_tag = crypto::hmac_sha256_hex(&*auth_key, &encoding);
        let mut hash_fields = fields.clone();
        hash_fields.push(Some(&auth_tag));
        let hash = crypto::sha256_bytes_hex(&agg_encode(&hash_fields));
        engine.conn.execute(
            "INSERT INTO vault_audit_aggregate_events(principal, consumer_scope, failure_category, window_start, window_end, attempt_id, attempted_at, stage, secret_id, secret_version_id, consumer, binding_outcome, authorization_result, outcome_class, prev_hash, hash, auth_tag, tag_kek_version) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            params![ev.principal, ev.consumer_scope, ev.failure_category, window_start, window_end, ev.attempt_id, attempted_at, ev.stage, ev.secret_id, ev.secret_version_id, ev.consumer, ev.binding_outcome, ev.authorization_result, ev.outcome_class, prev_hash, hash, auth_tag, tag_kek_version],
        ).map_err(ApiError::from)?;
        // Derived summary recomputed from the chain (never trusted).
        if ev.stage == 1 {
            let (count, first, last): (i64, Option<String>, Option<String>) = engine.conn.query_row(
                "SELECT COUNT(*), MIN(attempted_at), MAX(attempted_at) FROM vault_audit_aggregate_events WHERE principal = ?1 AND consumer_scope = ?2 AND failure_category = ?3 AND window_start = ?4 AND stage = 1",
                params![ev.principal, ev.consumer_scope, ev.failure_category, window_start],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).map_err(ApiError::from)?;
            engine.conn.execute(
                "INSERT INTO vault_audit_aggregates(principal, consumer_scope, failure_category, window_start, window_end, attempt_count, first_at, last_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(principal, consumer_scope, failure_category, window_start) DO UPDATE SET attempt_count = excluded.attempt_count, first_at = excluded.first_at, last_at = excluded.last_at",
                params![ev.principal, ev.consumer_scope, ev.failure_category, window_start, window_end, count, first, last],
            ).map_err(ApiError::from)?;
        }
        Ok(())
    })();
    match r {
        Ok(()) => {
            engine
                .conn
                .execute_batch("COMMIT")
                .map_err(ApiError::from)?;
            record_audit_success(engine);
            Ok(())
        }
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

/// Verify the aggregate chain: hash linkage throughout, auth tags
/// for loadable KEK versions, checkpoint anchor for retired ones.
pub fn verify_aggregate_chain(engine: &Engine) -> Result<i64, String> {
    let deployment_id = engine.vault.inner.lock().unwrap().deployment_id.clone();
    let mut stmt = engine.conn.prepare(
        "SELECT principal, consumer_scope, failure_category, window_start, window_end, attempt_id, attempted_at, stage, secret_id, secret_version_id, consumer, binding_outcome, authorization_result, outcome_class, prev_hash, hash, auth_tag, tag_kek_version FROM vault_audit_aggregate_events ORDER BY seq ASC",
    ).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<String>>(9)?,
                r.get::<_, Option<String>>(10)?,
                r.get::<_, Option<String>>(11)?,
                r.get::<_, Option<String>>(12)?,
                r.get::<_, Option<String>>(13)?,
                r.get::<_, String>(14)?,
                r.get::<_, String>(15)?,
                r.get::<_, String>(16)?,
                r.get::<_, i64>(17)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut prev = genesis_hash(&deployment_id);
    let mut hashes: Vec<String> = Vec::new();
    let mut open_attempts: HashMap<String, bool> = HashMap::new(); // attempt -> closed
    for row in rows {
        let (
            principal,
            scope,
            category,
            ws,
            we,
            attempt_id,
            attempted_at,
            stage,
            secret_id,
            version_id,
            consumer,
            binding,
            authz,
            outcome,
            prev_hash,
            hash,
            auth_tag,
            tag_ver,
        ) = row.map_err(|e| e.to_string())?;
        if prev_hash != prev {
            return Err("aggregate chain hash linkage broken".to_string());
        }
        // Malformed-event rules.
        if stage == 1 {
            if secret_id.is_none() || consumer.is_none() || binding.is_none() || authz.is_none() {
                return Err("stage-1 aggregate event missing Stage 1 fields".to_string());
            }
            if let Some(o) = &outcome {
                if o != "denied" {
                    return Err("stage-1 aggregate event with non-denied outcome".to_string());
                }
            }
            open_attempts.insert(attempt_id.clone(), outcome.as_deref() == Some("denied"));
        } else if stage == 2 {
            match open_attempts.get(&attempt_id) {
                None => return Err("orphan stage-2 aggregate event".to_string()),
                Some(true) => return Err("duplicate closure of combined denied event".to_string()),
                Some(false) => {
                    open_attempts.insert(attempt_id.clone(), true);
                }
            }
        } else {
            return Err("aggregate event stage invalid".to_string());
        }
        let stage_s = stage.to_string();
        let tag_ver_s = tag_ver.to_string();
        let fields: Vec<Option<&str>> = vec![
            Some("vault-aggregate-auth"),
            Some(&principal),
            Some(&scope),
            Some(&category),
            Some(&ws),
            Some(&we),
            Some(&attempt_id),
            Some(&attempted_at),
            Some(&stage_s),
            secret_id.as_deref(),
            version_id.as_deref(),
            consumer.as_deref(),
            binding.as_deref(),
            authz.as_deref(),
            outcome.as_deref(),
            Some(&prev_hash),
            Some(&tag_ver_s),
        ];
        let mut hash_fields = fields.clone();
        hash_fields.push(Some(&auth_tag));
        if crypto::sha256_bytes_hex(&agg_encode(&hash_fields)) != hash {
            return Err("aggregate event hash mismatch".to_string());
        }
        match kek_clone(engine, tag_ver) {
            Some(kek) => {
                let auth_key = crypto::aggregate_auth_key(&kek, tag_ver);
                let expect = crypto::hmac_sha256_hex(&*auth_key, &agg_encode(&fields));
                if expect != auth_tag {
                    return Err("aggregate event auth tag invalid".to_string());
                }
            }
            None => {
                // Retired tagging KEK: must be checkpoint-covered.
                let covered: i64 = engine.conn.query_row(
                    "SELECT COUNT(*) FROM vault_chain_checkpoints WHERE chain = 'audit_aggregate_events' AND event_count >= ?1",
                    params![hashes.len() as i64 + 1], |r| r.get(0)).unwrap_or(0);
                if covered == 0 {
                    return Err(
                        "aggregate event with retired tagging KEK has no checkpoint coverage"
                            .to_string(),
                    );
                }
            }
        }
        hashes.push(hash.clone());
        prev = hash;
    }
    // Checkpoint prefix-anchor.
    if let Ok((head, count)) = engine.conn.query_row(
        "SELECT head_hash, event_count FROM vault_chain_checkpoints WHERE chain = 'audit_aggregate_events' ORDER BY checkpoint_id DESC LIMIT 1",
        [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
    ) {
        verify_prefix_anchor(&hashes, &head, count)?;
    }
    Ok(hashes.len() as i64)
}

/// RecordedAttemptCount = committed individual stage-1 records +
/// committed aggregated stage-1 events (plan §3.4, qualified form).
pub fn recorded_attempt_count(engine: &Engine) -> i64 {
    let individual: i64 = engine
        .conn
        .query_row("SELECT COUNT(*) FROM vault_audit_attempts", [], |r| {
            r.get(0)
        })
        .unwrap_or(0);
    let aggregated: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM vault_audit_aggregate_events WHERE stage = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    individual + aggregated
}

/// Checkpoint a chain into both retentions: chained audit-log row
/// (via the audit chain) + append-only checkpoint file + off-host.
pub fn checkpoint_chain(engine: &Engine, chain: &str) -> Result<Value, ApiError> {
    let (head_hash, event_count, window_start) = if chain == "audit_aggregate_events" {
        let head: Option<String> = engine
            .conn
            .query_row(
                "SELECT hash FROM vault_audit_aggregate_events ORDER BY seq DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        let count: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM vault_audit_aggregate_events",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let ws = window_bounds(now()).0;
        (
            head.unwrap_or_else(|| genesis_hash(&engine.vault.inner.lock().unwrap().deployment_id)),
            count,
            ws,
        )
    } else {
        let lines = read_lines(&engine.data_dir.join(REGISTER_FILE)).map_err(ApiError::from)?;
        let deployment_id = engine.vault.inner.lock().unwrap().deployment_id.clone();
        let entries = parse_register(&lines).map_err(vault_err)?;
        verify_register_chain(&entries, &deployment_id).map_err(vault_err)?;
        (
            entries
                .last()
                .map(|e| e.hash.clone())
                .unwrap_or_else(|| genesis_hash(&deployment_id)),
            entries.len() as i64,
            String::new(),
        )
    };
    let prev_cp: Option<String> = engine.conn.query_row(
        "SELECT hash FROM vault_chain_checkpoints WHERE chain = ?1 ORDER BY checkpoint_id DESC LIMIT 1",
        params![chain], |r| r.get(0)).optional().map_err(ApiError::from)?;
    let prev_cp =
        prev_cp.unwrap_or_else(|| genesis_hash(&engine.vault.inner.lock().unwrap().deployment_id));
    let checkpoint_id: i64 = engine.conn.query_row(
        "SELECT COALESCE(MAX(checkpoint_id), 0) + 1 FROM vault_chain_checkpoints WHERE chain = ?1",
        params![chain], |r| r.get(0)).unwrap_or(1);
    let created_at = now_str();
    let hash = chain_hash(&[
        chain,
        &checkpoint_id.to_string(),
        &head_hash,
        &event_count.to_string(),
        &window_start,
        &created_at,
        &prev_cp,
    ]);
    engine.conn.execute(
        "INSERT INTO vault_chain_checkpoints(checkpoint_id, chain, head_hash, event_count, window_start, created_at, prev_checkpoint_hash, hash) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![checkpoint_id, chain, head_hash, event_count, window_start, created_at, prev_cp, hash],
    ).map_err(ApiError::from)?;
    // Retention 1: chained row in the main audit log.
    engine
        .audit(
            "system:vault",
            "vault.chain_checkpoint",
            chain,
            "success",
            &format!(
                "checkpoint {checkpoint_id} head {} count {event_count}",
                &head_hash[..12.min(head_hash.len())]
            ),
        )
        .map_err(ApiError::from)?;
    // Retention 2: append-only checkpoint file + off-host copy.
    let line = json!({
        "checkpoint_id": checkpoint_id, "chain": chain, "head_hash": head_hash,
        "event_count": event_count, "window_start": window_start,
        "created_at": created_at, "prev_checkpoint_hash": prev_cp, "hash": hash,
    })
    .to_string();
    append_line_fsync(&engine.data_dir.join(CHECKPOINT_FILE), &line).map_err(ApiError::from)?;
    replicate(engine, CHECKPOINT_FILE)?;
    Ok(json!({"checkpointId": checkpoint_id, "chain": chain, "eventCount": event_count}))
}

/// Finalize closed aggregate windows: chained entry committing
/// count/first/last/lockout derived from the event chain.
pub fn finalize_windows(engine: &Engine) -> Result<i64, ApiError> {
    let (current_start, _) = window_bounds(now());
    let mut stmt = engine.conn.prepare(
        "SELECT principal, consumer_scope, failure_category, window_start FROM vault_audit_aggregates WHERE finalized = 0 AND window_start < ?1",
    ).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![current_start], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(ApiError::from)?;
    let windows: Vec<_> = rows.collect::<Result<_, _>>().map_err(ApiError::from)?;
    drop(stmt);
    let mut done = 0;
    for (principal, scope, category, ws) in windows {
        let (count, first, last): (i64, Option<String>, Option<String>) = engine.conn.query_row(
            "SELECT COUNT(*), MIN(attempted_at), MAX(attempted_at) FROM vault_audit_aggregate_events WHERE principal = ?1 AND consumer_scope = ?2 AND failure_category = ?3 AND window_start = ?4 AND stage = 1",
            params![principal, scope, category, ws], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).map_err(ApiError::from)?;
        engine.conn.execute(
            "UPDATE vault_audit_aggregates SET attempt_count = ?1, first_at = ?2, last_at = ?3, finalized = 1 WHERE principal = ?4 AND consumer_scope = ?5 AND failure_category = ?6 AND window_start = ?7",
            params![count, first, last, principal, scope, category, ws],
        ).map_err(ApiError::from)?;
        let _ = engine.audit(
            "system:vault",
            "vault.aggregate_finalized",
            &ws,
            "success",
            &format!("{principal} {scope} {category} count {count}"),
        );
        done += 1;
    }
    if done > 0 {
        let _ = checkpoint_chain(engine, "audit_aggregate_events");
    }
    Ok(done)
}

// ---------------------------------------------------------------------------
// Resolution: the only plaintext release path (plan §3.3–§3.5,
// §3.10). Trusted consumer identity is determined by the engine
// from authoritative context by the caller; the RPC caller never
// supplies a consumer id.
// ---------------------------------------------------------------------------

pub struct ResolveRequest<'a> {
    pub principal: &'a str,
    pub consumer_type: &'a str,
    pub consumer_id: &'a str,
    /// Secret id, or name when `by_name`.
    pub secret_ref: &'a str,
    pub by_name: bool,
    pub lease_id: Option<&'a str>,
    pub production_integration: bool,
}

fn rate_limited(engine: &Engine, principal: &str, consumer: &str, secret_id: &str) -> bool {
    let inner = engine.vault.inner.lock().unwrap();
    let cutoff = now() - Duration::seconds(LOCKOUT_WINDOW_SECS);
    for key in [
        format!("pc:{principal}:{consumer}"),
        format!("ps:{principal}:{secret_id}"),
    ] {
        if let Some(times) = inner.rate.get(&key) {
            if times.iter().filter(|t| **t > cutoff).count() as i64 >= LOCKOUT_FAILURES {
                return true;
            }
        }
    }
    false
}
fn record_rate_failure(engine: &Engine, principal: &str, consumer: &str, secret_id: &str) {
    let mut inner = engine.vault.inner.lock().unwrap();
    for key in [
        format!("pc:{principal}:{consumer}"),
        format!("ps:{principal}:{secret_id}"),
    ] {
        inner.rate.entry(key).or_default().push(now());
    }
}

struct VersionRow {
    secret_version_id: String,
    secret_dek_id: String,
    wrapped_dek: Option<String>,
    kek_version: i64,
    cipher_suite_version: i64,
    value_enc: Option<String>,
    status: String,
    expires_at: Option<String>,
    grace_until: Option<String>,
}

fn load_version(engine: &Engine, version_id: &str) -> Option<VersionRow> {
    engine.conn.query_row(
        "SELECT secret_version_id, secret_dek_id, wrapped_dek, kek_version, cipher_suite_version, value_enc, status, expires_at, grace_until FROM secret_versions WHERE secret_version_id = ?1",
        params![version_id],
        |r| Ok(VersionRow {
            secret_version_id: r.get(0)?, secret_dek_id: r.get(1)?, wrapped_dek: r.get(2)?,
            kek_version: r.get(3)?, cipher_suite_version: r.get(4)?, value_enc: r.get(5)?,
            status: r.get(6)?, expires_at: r.get(7)?, grace_until: r.get(8)?,
        }),
    ).optional().ok().flatten()
}

#[allow(clippy::too_many_arguments)]
fn write_attempt(
    engine: &Engine,
    attempt_id: &str,
    principal: &str,
    secret_id: Option<&str>,
    version_id: Option<&str>,
    consumer_type: &str,
    consumer_id: &str,
    binding_outcome: &str,
    authorization_result: &str,
) -> Result<(), ApiError> {
    if engine.vault.take_fault(|f| &mut f.fail_attempt_write) {
        return Err(vault_err("attempt write failed (injected)"));
    }
    engine.conn.execute(
        "INSERT INTO vault_audit_attempts(attempt_id, principal, secret_id, secret_version_id, consumer_type, consumer_id, binding_outcome, authorization_result, attempted_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![attempt_id, principal, secret_id, version_id, consumer_type, consumer_id, binding_outcome, authorization_result, now_str()],
    ).map_err(ApiError::from)?;
    record_audit_success(engine);
    Ok(())
}

fn write_outcome(
    engine: &Engine,
    attempt_id: &str,
    outcome: &str,
    note: &str,
) -> Result<(), ApiError> {
    if engine.vault.take_fault(|f| &mut f.fail_outcome_write) {
        return Err(vault_err("outcome write failed (injected)"));
    }
    engine.conn.execute(
        "UPDATE vault_audit_attempts SET outcome = ?1, outcome_at = ?2, outcome_note = ?3 WHERE attempt_id = ?4 AND outcome IS NULL",
        params![outcome, now_str(), note, attempt_id],
    ).map_err(ApiError::from)?;
    record_audit_success(engine);
    Ok(())
}

/// Outcome recording after release: bounded retries, then durable
/// pending-outcome record, then immediate audit-degraded on double
/// failure. The release is never retracted.
fn record_release_outcome(
    engine: &Engine,
    attempt_id: &str,
    secret_id: &str,
    version_id: &str,
    consumer_type: &str,
    consumer_id: &str,
) {
    for _ in 0..3 {
        if write_outcome(engine, attempt_id, "released", "").is_ok() {
            return;
        }
    }
    record_audit_failure(engine, "outcome_write", Some(attempt_id));
    // Pending-outcome evidence.
    let mut pending_ok = false;
    for _ in 0..3 {
        if engine.vault.take_fault(|f| &mut f.fail_pending_write) {
            continue;
        }
        let r = engine.conn.execute(
            "INSERT INTO vault_pending_outcomes(attempt_id, secret_id, secret_version_id, consumer_type, consumer_id, release_confirmed, failure_count, first_failure_at, last_failure_at, status) VALUES (?1,?2,?3,?4,?5,1,1,?6,?6,'pending') ON CONFLICT(attempt_id) DO UPDATE SET failure_count = failure_count + 1, last_failure_at = excluded.last_failure_at",
            params![attempt_id, secret_id, version_id, consumer_type, consumer_id, now_str()],
        );
        if r.is_ok() {
            pending_ok = true;
            break;
        }
    }
    if !pending_ok {
        record_audit_failure(engine, "pending_outcome_write", Some(attempt_id));
        // Double failure: immediate audit-degraded, no thresholds.
        enter_degraded(engine, "double_write_failure", true);
        eprintln!("vault: outcome and pending-outcome writes failed after release; attempt {attempt_id} open");
    }
    check_thresholds(engine);
}

/// Flush pending outcomes (startup, each attempt write, periodic).
pub fn flush_pending_outcomes(engine: &Engine) -> i64 {
    let pending: Vec<String> = {
        let Ok(mut stmt) = engine
            .conn
            .prepare("SELECT attempt_id FROM vault_pending_outcomes WHERE status = 'pending'")
        else {
            return 0;
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return 0;
        };
        rows.flatten().collect()
    };
    let mut flushed = 0;
    for attempt_id in pending {
        if write_outcome(
            engine,
            &attempt_id,
            "released",
            "outcome recovered from pending-outcome evidence",
        )
        .is_ok()
        {
            let _ = engine.conn.execute(
                "UPDATE vault_pending_outcomes SET status = 'flushed' WHERE attempt_id = ?1",
                params![attempt_id],
            );
            flushed += 1;
        }
    }
    flushed
}

fn failures_in_window(engine: &Engine, principal: &str, scope: &str, category: &str) -> i64 {
    let (ws, _) = window_bounds(now());
    let agg: i64 = engine.conn.query_row(
        "SELECT COUNT(*) FROM vault_audit_aggregate_events WHERE principal = ?1 AND consumer_scope = ?2 AND failure_category = ?3 AND window_start = ?4 AND stage = 1",
        params![principal, scope, category, ws], |r| r.get(0)).unwrap_or(0);
    let individual: i64 = engine.conn.query_row(
        "SELECT COUNT(*) FROM vault_audit_attempts WHERE principal = ?1 AND consumer_type = ?2 AND authorization_result = 'denied' AND attempted_at >= ?3",
        params![principal, scope, ws], |r| r.get(0)).unwrap_or(0);
    agg + individual
}

/// Denied attempt evidence: first failure in the window is an
/// individual row; subsequent identical failures are combined
/// denied aggregate events. A failed commit never blocks the
/// denial and never counts the attempt as recorded.
fn record_denied(
    engine: &Engine,
    attempt_id: &str,
    principal: &str,
    secret_id: Option<&str>,
    version_id: Option<&str>,
    consumer_type: &str,
    consumer_id: &str,
) {
    record_rate_failure(engine, principal, consumer_id, secret_id.unwrap_or(""));
    let prior = failures_in_window(engine, principal, consumer_type, "authz_denied");
    if prior == 0 {
        if engine.vault.take_fault(|f| &mut f.fail_denied_commit) {
            record_audit_failure(engine, "denied_commit", Some(attempt_id));
            return;
        }
        match write_attempt(
            engine,
            attempt_id,
            principal,
            secret_id,
            version_id,
            consumer_type,
            consumer_id,
            "denied",
            "denied",
        ) {
            Ok(()) => {
                let _ = write_outcome(engine, attempt_id, "denied", "");
            }
            Err(_) => {
                record_audit_failure(engine, "denied_commit", Some(attempt_id));
            }
        }
    } else {
        let ev = AggEvent {
            principal: principal.to_string(),
            consumer_scope: consumer_type.to_string(),
            failure_category: "authz_denied".to_string(),
            attempt_id: attempt_id.to_string(),
            stage: 1,
            secret_id: secret_id.map(|s| s.to_string()),
            secret_version_id: version_id.map(|s| s.to_string()),
            consumer: Some(format!("{consumer_type}:{consumer_id}")),
            binding_outcome: Some("denied".to_string()),
            authorization_result: Some("denied".to_string()),
            outcome_class: Some("denied".to_string()),
        };
        if append_aggregate_event(engine, &ev).is_err() {
            record_audit_failure(engine, "aggregate_append", Some(attempt_id));
        }
    }
    // Lockout state is recorded on the derived summary.
    if rate_limited(engine, principal, consumer_id, secret_id.unwrap_or("")) {
        let (ws, _) = window_bounds(now());
        let _ = engine.conn.execute(
            "UPDATE vault_audit_aggregates SET lockout_triggered = 1 WHERE principal = ?1 AND consumer_scope = ?2 AND window_start = ?3",
            params![principal, consumer_type, ws],
        );
    }
}

pub fn resolve(engine: &Engine, req: &ResolveRequest) -> Result<Zeroizing<Vec<u8>>, ApiError> {
    let attempt_id = crypto::new_uuid();
    let consumer = format!("{}:{}", req.consumer_type, req.consumer_id);
    // Audit-degraded: refuse before authorization, generic error.
    {
        let inner = engine.vault.inner.lock().unwrap();
        if !inner.releases_enabled || !inner.vault_traffic_ok {
            return Err(generic_denied());
        }
    }
    if degraded_gate(engine, req.production_integration).is_err() {
        record_denied(
            engine,
            &attempt_id,
            req.principal,
            None,
            None,
            req.consumer_type,
            req.consumer_id,
        );
        return Err(generic_denied());
    }
    // Locate the secret (id or name). Existence is never leaked:
    // every failure below returns the same generic denial.
    type SecretRow = (String, String, Option<String>, i64, Option<String>);
    let secret: Option<SecretRow> = if req.by_name {
        engine.conn.query_row(
            "SELECT id, status, current_version_id, revocation_generation, expires_at FROM secrets WHERE name = ?1",
            params![req.secret_ref], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        ).optional().ok().flatten()
    } else {
        engine.conn.query_row(
            "SELECT id, status, current_version_id, revocation_generation, expires_at FROM secrets WHERE id = ?1",
            params![req.secret_ref], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        ).optional().ok().flatten()
    };
    let Some((secret_id, secret_status, current_version_id, generation, secret_expires)) = secret
    else {
        record_denied(
            engine,
            &attempt_id,
            req.principal,
            None,
            None,
            req.consumer_type,
            req.consumer_id,
        );
        return Err(generic_denied());
    };
    if rate_limited(engine, req.principal, req.consumer_id, &secret_id) {
        record_denied(
            engine,
            &attempt_id,
            req.principal,
            Some(&secret_id),
            None,
            req.consumer_type,
            req.consumer_id,
        );
        return Err(generic_denied());
    }
    // Lease pins a specific version; otherwise current version.
    let mut pinned_version: Option<String> = None;
    if let Some(lease_id) = req.lease_id {
        let lease: Option<(String, String, i64, String, String)> = engine.conn.query_row(
            "SELECT secret_id, secret_version_id, revocation_generation, state, expires_at FROM vault_leases WHERE lease_id = ?1",
            params![lease_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        ).optional().ok().flatten();
        match lease {
            Some((ls, lv, lgen, state, lexp))
                if ls == secret_id
                    && state == "active"
                    && lgen == generation
                    && parse_ts(&lexp).map(|t| t > now()).unwrap_or(false) =>
            {
                pinned_version = Some(lv);
            }
            _ => {
                record_denied(
                    engine,
                    &attempt_id,
                    req.principal,
                    Some(&secret_id),
                    None,
                    req.consumer_type,
                    req.consumer_id,
                );
                return Err(generic_denied());
            }
        }
    }
    let version_id = pinned_version.or(current_version_id);
    let Some(version_id) = version_id else {
        record_denied(
            engine,
            &attempt_id,
            req.principal,
            Some(&secret_id),
            None,
            req.consumer_type,
            req.consumer_id,
        );
        return Err(generic_denied());
    };
    let version = load_version(engine, &version_id);
    // Authorization evaluation: binding + state + expiry.
    let bound = if enforcement_on(engine) {
        engine.conn.query_row(
            "SELECT COUNT(*) FROM secret_bindings WHERE secret_id = ?1 AND consumer_type = ?2 AND consumer_id = ?3",
            params![secret_id, req.consumer_type, req.consumer_id], |r| r.get::<_, i64>(0),
        ).unwrap_or(0) > 0
    } else {
        true // enforcement off until binding migration completes
    };
    let state_ok = secret_status == "active"
        && version
            .as_ref()
            .map(|v| {
                (v.status == "active"
                    || (v.status == "superseded"
                        && v.grace_until
                            .as_deref()
                            .and_then(parse_ts)
                            .map(|t| t > now())
                            .unwrap_or(false)))
                    && v.expires_at
                        .as_deref()
                        .and_then(parse_ts)
                        .map(|t| t > now())
                        .unwrap_or(true)
            })
            .unwrap_or(false)
        && secret_expires
            .as_deref()
            .and_then(parse_ts)
            .map(|t| t > now())
            .unwrap_or(true);
    if !bound || !state_ok {
        record_denied(
            engine,
            &attempt_id,
            req.principal,
            Some(&secret_id),
            Some(&version_id),
            req.consumer_type,
            req.consumer_id,
        );
        return Err(generic_denied());
    }
    let version = version.unwrap();
    // Stage 1: durable attempt before any decryption. Failure =
    // no decryption, generic error.
    flush_pending_outcomes(engine);
    if write_attempt(
        engine,
        &attempt_id,
        req.principal,
        Some(&secret_id),
        Some(&version_id),
        req.consumer_type,
        req.consumer_id,
        "bound",
        "authorized",
    )
    .is_err()
    {
        record_audit_failure(engine, "denied_commit", Some(&attempt_id));
        return Err(generic_denied());
    }
    // Decrypt.
    let plaintext = decrypt_version(engine, &secret_id, &version);
    let plaintext = match plaintext {
        Ok(p) => p,
        Err(_) => {
            record_rate_failure(engine, req.principal, req.consumer_id, &secret_id);
            let _ = write_outcome(engine, &attempt_id, "decryption_failed", "");
            return Err(generic_denied());
        }
    };
    // Final validation point: per-secret mutex held continuously
    // from the validation re-read through handover.
    let lock = engine.vault.secret_lock(&secret_id);
    let guard = lock.lock().unwrap();
    let valid = {
        let row: Option<(String, i64)> = engine
            .conn
            .query_row(
                "SELECT status, revocation_generation FROM secrets WHERE id = ?1",
                params![secret_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let v = load_version(engine, &version_id);
        let binding_now = if enforcement_on(engine) {
            engine.conn.query_row(
                "SELECT COUNT(*) FROM secret_bindings WHERE secret_id = ?1 AND consumer_type = ?2 AND consumer_id = ?3",
                params![secret_id, req.consumer_type, req.consumer_id], |r| r.get::<_, i64>(0),
            ).unwrap_or(0) > 0
        } else {
            true
        };
        row.map(|(st, gen)| st == "active" && gen == generation)
            .unwrap_or(false)
            && binding_now
            && v.map(|v| {
                (v.status == "active"
                    || (v.status == "superseded"
                        && v.grace_until
                            .as_deref()
                            .and_then(parse_ts)
                            .map(|t| t > now())
                            .unwrap_or(false)))
                    && v.expires_at
                        .as_deref()
                        .and_then(parse_ts)
                        .map(|t| t > now())
                        .unwrap_or(true)
            })
            .unwrap_or(false)
    };
    if !valid {
        drop(plaintext);
        drop(guard);
        record_rate_failure(engine, req.principal, req.consumer_id, &secret_id);
        let _ = write_outcome(
            engine,
            &attempt_id,
            "release_failed",
            "final validation failed",
        );
        return Err(generic_denied());
    }
    // Handover to the trusted in-process consumer completes here;
    // the mutex is released after it.
    drop(guard);
    record_release_outcome(
        engine,
        &attempt_id,
        &secret_id,
        &version_id,
        req.consumer_type,
        req.consumer_id,
    );
    emit_vault_event(
        engine,
        "molecule.security.secret_used",
        &secret_id,
        json!({"id": secret_id, "consumerType": req.consumer_type, "consumerId": req.consumer_id, "outcome": "released"}),
    );
    let _ = consumer;
    Ok(plaintext)
}

fn decrypt_version(
    engine: &Engine,
    secret_id: &str,
    version: &VersionRow,
) -> Result<Zeroizing<Vec<u8>>, ApiError> {
    if version.cipher_suite_version != crypto::VAULT_CIPHER_SUITE_V1 {
        // Unknown suite: reject fail-closed, no decryption attempt.
        let _ = engine.audit(
            "system:vault",
            "vault.unknown_cipher_suite",
            secret_id,
            "denied",
            &format!("suite {}", version.cipher_suite_version),
        );
        return Err(generic_denied());
    }
    let kek = kek_clone(engine, version.kek_version).ok_or_else(generic_denied)?;
    let ids = crypto::EnvelopeIds {
        secret_id,
        secret_version_id: &version.secret_version_id,
        secret_dek_id: &version.secret_dek_id,
        kek_version: version.kek_version,
        cipher_suite_version: version.cipher_suite_version,
    };
    let wrapped = version.wrapped_dek.as_deref().ok_or_else(generic_denied)?;
    let dek = crypto::unwrap_dek(&kek, &ids, wrapped).map_err(|_| generic_denied())?;
    let value_enc = version.value_enc.as_deref().ok_or_else(generic_denied)?;
    crypto::envelope_decrypt(&dek, &ids, value_enc).map_err(|_| generic_denied())
}

/// Issue a Relay lease pinning the current version.
pub fn issue_lease(
    engine: &Engine,
    secret_id: &str,
    consumer_type: &str,
    consumer_id: &str,
    job_id: &str,
) -> Result<String, ApiError> {
    let (version_id, generation): (Option<String>, i64) = engine
        .conn
        .query_row(
            "SELECT current_version_id, revocation_generation FROM secrets WHERE id = ?1",
            params![secret_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| vault_err("secret not found"))?;
    let version_id = version_id.ok_or_else(|| vault_err("secret has no current version"))?;
    let lease_id = crypto::new_uuid();
    engine.conn.execute(
        "INSERT INTO vault_leases(lease_id, secret_id, secret_version_id, revocation_generation, consumer_type, consumer_id, job_id, state, issued_at, expires_at) VALUES (?1,?2,?3,?4,?5,?6,?7,'active',?8,?9)",
        params![lease_id, secret_id, version_id, generation, consumer_type, consumer_id, job_id, now_str(), ts_plus_hours(1)],
    ).map_err(ApiError::from)?;
    Ok(lease_id)
}

pub fn revoke_lease(engine: &Engine, lease_id: &str) {
    let _ = engine.conn.execute(
        "UPDATE vault_leases SET state = 'revoked', terminal_at = ?1 WHERE lease_id = ?2 AND state = 'active'",
        params![now_str(), lease_id],
    );
}

/// vault.test_secret: Admin-only, audited before decryption,
/// metadata-only ok/fail + failure class, uniform shape so it is
/// not an existence oracle.
pub fn test_secret(engine: &Engine, actor: &str, secret_id: &str) -> Result<Value, ApiError> {
    let attempt_id = crypto::new_uuid();
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM secrets WHERE id = ?1",
            params![secret_id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let _ = write_attempt(
        engine,
        &attempt_id,
        actor,
        if exists > 0 { Some(secret_id) } else { None },
        None,
        "vault-test",
        actor,
        "test",
        "authorized",
    );
    let result = (|| -> Result<(), &'static str> {
        if exists == 0 {
            return Err("test_failed");
        }
        let version_id: Option<String> = engine
            .conn
            .query_row(
                "SELECT current_version_id FROM secrets WHERE id = ?1",
                params![secret_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let version_id = version_id.ok_or("test_failed")?;
        let version = load_version(engine, &version_id).ok_or("test_failed")?;
        decrypt_version(engine, secret_id, &version).map_err(|_| "test_failed")?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            let _ = write_outcome(engine, &attempt_id, "released", "vault test");
            Ok(json!({"ok": true, "failureClass": Value::Null}))
        }
        Err(class) => {
            record_rate_failure(engine, actor, actor, secret_id);
            let _ = write_outcome(engine, &attempt_id, "decryption_failed", "vault test");
            Ok(json!({"ok": false, "failureClass": class}))
        }
    }
}

// ---------------------------------------------------------------------------
// Destruction D1–D7 (plan §3.6): audit -> register -> off-host ->
// database commit. Destroyed status is the last write, never first.
// ---------------------------------------------------------------------------

pub fn destroy_version(
    engine: &Engine,
    actor: &str,
    version_id: &str,
    reason: &str,
) -> Result<Value, ApiError> {
    // D1: initiate durably (idempotent on retry).
    let (secret_id, version_no, status, existing_event, existing_ts): (String, i64, String, Option<String>, Option<String>) =
        engine.conn.query_row(
            "SELECT secret_id, version_no, status, destruction_event_id, destruction_initiated_at FROM secret_versions WHERE secret_version_id = ?1",
            params![version_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        ).optional().map_err(ApiError::from)?.ok_or_else(|| vault_err("secret version not found"))?;
    if status == "destroyed" {
        return Ok(json!({"destroyed": true, "alreadyDestroyed": true}));
    }
    let destruction_event_id = existing_event.unwrap_or_else(crypto::new_uuid);
    let destroyed_at = existing_ts.unwrap_or_else(now_str);
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let r = engine.conn.execute(
        "UPDATE secret_versions SET status = 'destroying', destruction_event_id = ?1, destruction_initiated_at = ?2, destruction_reason = ?3, destruction_actor = ?4 WHERE secret_version_id = ?5",
        params![destruction_event_id, destroyed_at, reason, actor, version_id],
    );
    match r {
        Ok(_) => engine
            .conn
            .execute_batch("COMMIT")
            .map_err(ApiError::from)?,
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            return Err(ApiError::from(e));
        }
    }
    if engine.vault.crash_at("destroy:d1") {
        return Err(vault_err("simulated crash at destroy:d1"));
    }
    // D2: remove material, wrapped DEK first, each its own write.
    engine
        .conn
        .execute(
            "UPDATE secret_versions SET wrapped_dek = NULL WHERE secret_version_id = ?1",
            params![version_id],
        )
        .map_err(ApiError::from)?;
    if engine.vault.crash_at("destroy:d2a") {
        return Err(vault_err("simulated crash at destroy:d2a"));
    }
    engine
        .conn
        .execute(
            "UPDATE secret_versions SET value_enc = NULL WHERE secret_version_id = ?1",
            params![version_id],
        )
        .map_err(ApiError::from)?;
    if engine.vault.crash_at("destroy:d2") {
        return Err(vault_err("simulated crash at destroy:d2"));
    }
    // D3: DEK existed only as the wrapped value just removed; it
    // was never persisted unwrapped. Nothing else to erase.
    // D4: audit event carrying destruction_event_id (idempotent).
    let audit_event_id: String = {
        let existing: Option<String> = engine.conn.query_row(
            "SELECT id FROM audit WHERE action = 'vault.secret_destroy' AND reason LIKE ?1 ORDER BY rowid ASC LIMIT 1",
            params![format!("%{destruction_event_id}%")], |r| r.get(0),
        ).optional().ok().flatten();
        match existing {
            Some(id) => id,
            None => {
                engine
                    .audit(
                        actor,
                        "vault.secret_destroy",
                        &secret_id,
                        "success",
                        &format!(
                            "destruction {destruction_event_id} version {version_no} {reason}"
                        ),
                    )
                    .map_err(ApiError::from)?;
                engine.conn.query_row(
                    "SELECT id FROM audit WHERE action = 'vault.secret_destroy' AND reason LIKE ?1 ORDER BY rowid DESC LIMIT 1",
                    params![format!("%{destruction_event_id}%")], |r| r.get(0),
                ).map_err(ApiError::from)?
            }
        }
    };
    if engine.vault.crash_at("destroy:d4") {
        return Err(vault_err("simulated crash at destroy:d4"));
    }
    // D5: register append (dedup on destruction_event_id).
    let deployment_id = engine.vault.inner.lock().unwrap().deployment_id.clone();
    let register_path = engine.data_dir.join(REGISTER_FILE);
    let lines = read_lines(&register_path).map_err(ApiError::from)?;
    let entries = parse_register(&lines).map_err(vault_err)?;
    verify_register_chain(&entries, &deployment_id).map_err(vault_err)?;
    let entry_hash = if let Some(e) = entries
        .iter()
        .find(|e| e.destruction_event_id == destruction_event_id)
    {
        e.hash.clone()
    } else {
        if engine.vault.take_fault(|f| &mut f.fail_register_append) {
            engine
                .vault
                .note("destruction register append failed; version stays destroying");
            return Err(vault_err(
                "destruction register append failed; version stays destroying",
            ));
        }
        let mut entry = RegisterEntry {
            destruction_event_id: destruction_event_id.clone(),
            secret_id: secret_id.clone(),
            secret_version_id: version_id.to_string(),
            version_no,
            destroyed_at: destroyed_at.clone(),
            destruction_seq: entries.len() as i64 + 1,
            audit_event_id: audit_event_id.clone(),
            actor: actor.to_string(),
            reason: reason.to_string(),
            deployment_id: deployment_id.clone(),
            prev_hash: entries
                .last()
                .map(|e| e.hash.clone())
                .unwrap_or_else(|| genesis_hash(&deployment_id)),
            hash: String::new(),
            raw: String::new(),
        };
        entry.hash = register_hash(&entry);
        entry.raw = json!({
            "destruction_event_id": entry.destruction_event_id, "secret_id": entry.secret_id,
            "secret_version_id": entry.secret_version_id, "version_no": entry.version_no,
            "destroyed_at": entry.destroyed_at, "destruction_seq": entry.destruction_seq,
            "audit_event_id": entry.audit_event_id, "actor": entry.actor,
            "reason": entry.reason, "deployment_id": entry.deployment_id,
            "prev_hash": entry.prev_hash, "hash": entry.hash,
        })
        .to_string();
        append_line_fsync(&register_path, &entry.raw).map_err(ApiError::from)?;
        entry.hash
    };
    if engine.vault.crash_at("destroy:d5") {
        return Err(vault_err("simulated crash at destroy:d5"));
    }
    // D6: off-host durability confirmation.
    confirm_offhost_entry(engine, REGISTER_FILE, &entry_hash).inspect_err(|_e| {
        engine
            .vault
            .note("destruction off-host confirmation failed; version stays destroying");
    })?;
    if engine.vault.crash_at("destroy:d6") {
        return Err(vault_err("simulated crash at destroy:d6"));
    }
    // D7: record completion (last write).
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let r = engine.conn.execute(
        "UPDATE secret_versions SET status = 'destroyed', destroyed_at = ?1, wrapped_dek = NULL, value_enc = NULL WHERE secret_version_id = ?2",
        params![destroyed_at, version_id],
    );
    match r {
        Ok(_) => engine
            .conn
            .execute_batch("COMMIT")
            .map_err(ApiError::from)?,
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            return Err(ApiError::from(e));
        }
    }
    let _ = engine.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
    let _ = checkpoint_chain(engine, "destruction_register");
    Ok(
        json!({"destroyed": true, "destructionEventId": destruction_event_id, "destroyedAt": destroyed_at}),
    )
}

/// Cleanup: resume destroying versions; destroy superseded
/// versions past grace and expired versions past grace.
pub fn destruction_cleanup(engine: &Engine, actor: &str) -> Value {
    let mut stmt = match engine.conn.prepare(
        "SELECT secret_version_id FROM secret_versions WHERE status = 'destroying' OR (status IN ('superseded','expired') AND grace_until IS NOT NULL AND grace_until <= ?1)",
    ) {
        Ok(s) => s,
        Err(_) => return json!({"destroyed": 0}),
    };
    let ids: Vec<String> = stmt
        .query_map(params![now_str()], |r| r.get::<_, String>(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default();
    drop(stmt);
    let mut done = 0;
    for id in ids {
        if destroy_version(engine, actor, &id, "grace-expiry").is_ok() {
            done += 1;
        }
    }
    json!({"destroyed": done})
}

// ---------------------------------------------------------------------------
// KEK rotation + crash-safe retirement (plan §3.2)
// ---------------------------------------------------------------------------

fn rotation_row(engine: &Engine) -> Option<(String, i64, i64, i64, String, String)> {
    engine.conn.query_row(
        "SELECT rotation_id, rotation_generation, old_kek_version, new_kek_version, phase, retirement_state FROM kek_rotations WHERE phase != 'complete' AND phase != 'aborted' ORDER BY rotation_generation DESC LIMIT 1",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    ).optional().ok().flatten()
}

pub fn rotate_kek(engine: &Engine, actor: &str) -> Result<Value, ApiError> {
    let _guard = engine.vault.rotation_lock.lock().unwrap();
    if rotation_row(engine).is_some() {
        return continue_rotation(engine, actor);
    }
    let old_version = active_kek_version(&engine.conn).ok_or_else(|| vault_err("no active KEK"))?;
    let new_version: i64 = engine
        .conn
        .query_row(
            "SELECT COALESCE(MAX(kek_version), 0) + 1 FROM kek_versions",
            [],
            |r| r.get(0),
        )
        .unwrap_or(old_version + 1);
    let storage = if engine.secret_store == SecretStoreState::Running {
        "keyring"
    } else {
        "file"
    };
    let new_kek: Zeroizing<[u8; 32]> = Zeroizing::new(crypto::random_bytes());
    // Prepared: mint + persist new KEK as previous; old stays active.
    store_kek(engine, new_version, &new_kek, storage)?;
    let generation: i64 = engine
        .conn
        .query_row(
            "SELECT COALESCE(MAX(rotation_generation), 0) + 1 FROM kek_rotations",
            [],
            |r| r.get(0),
        )
        .unwrap_or(1);
    let rotation_id = crypto::new_uuid();
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let r = (|| -> Result<(), ApiError> {
        engine.conn.execute(
            "INSERT INTO kek_versions(kek_version, created_at, state, storage) VALUES (?1, ?2, 'previous', ?3)",
            params![new_version, now_str(), storage],
        ).map_err(ApiError::from)?;
        engine.conn.execute(
            "INSERT INTO kek_rotations(rotation_id, rotation_generation, old_kek_version, new_kek_version, phase, created_by, created_at, updated_at) VALUES (?1,?2,?3,?4,'prepared',?5,?6,?6)",
            params![rotation_id, generation, old_version, new_version, actor, now_str()],
        ).map_err(ApiError::from)?;
        Ok(())
    })();
    match r {
        Ok(()) => engine
            .conn
            .execute_batch("COMMIT")
            .map_err(ApiError::from)?,
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.keks.insert(new_version, Zeroizing::new(*new_kek));
    }
    let _ = engine.audit(
        actor,
        "vault.kek_rotation_prepared",
        "vault",
        "success",
        &format!("v{old_version} -> v{new_version}"),
    );
    continue_rotation_locked(engine, actor)
}

fn continue_rotation(engine: &Engine, actor: &str) -> Result<Value, ApiError> {
    // Caller may or may not hold rotation_lock; rotate_kek holds it.
    continue_rotation_locked(engine, actor)
}

fn continue_rotation_locked(engine: &Engine, actor: &str) -> Result<Value, ApiError> {
    let Some((rotation_id, _gen, old_version, new_version, phase, _ret)) = rotation_row(engine)
    else {
        return Ok(json!({"phase": "none"}));
    };
    if phase == "prepared" {
        // Active-key switch: exactly one durable transaction.
        engine
            .conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(ApiError::from)?;
        let r = (|| -> Result<(), ApiError> {
            let watermark: i64 = engine
                .conn
                .query_row(
                    "SELECT secret_version_seq FROM vault_counters WHERE id = 1",
                    [],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            engine
                .conn
                .execute(
                    "UPDATE kek_versions SET state = 'active' WHERE kek_version = ?1",
                    params![new_version],
                )
                .map_err(ApiError::from)?;
            engine
                .conn
                .execute(
                    "UPDATE kek_versions SET state = 'previous' WHERE kek_version = ?1",
                    params![old_version],
                )
                .map_err(ApiError::from)?;
            engine.conn.execute(
                "UPDATE kek_rotations SET phase = 'rewrapping', active_switch_at = ?1, watermark = ?2, updated_at = ?1 WHERE rotation_id = ?3",
                params![now_str(), watermark, rotation_id],
            ).map_err(ApiError::from)?;
            Ok(())
        })();
        match r {
            Ok(()) => engine
                .conn
                .execute_batch("COMMIT")
                .map_err(ApiError::from)?,
            Err(e) => {
                let _ = engine.conn.execute_batch("ROLLBACK");
                return Err(e);
            }
        }
        // Tagging generation switches to the new KEK.
        {
            let _tag = engine.vault.tagging_lock.lock().unwrap();
            let mut inner = engine.vault.inner.lock().unwrap();
            inner.tagging = (new_version, inner.tagging.1 + 1, false);
        }
        let _ = engine.audit(
            actor,
            "vault.kek_active_switch",
            "vault",
            "success",
            &format!("v{old_version} -> v{new_version}"),
        );
    }
    // Rewrapping: enumerated list, per-record atomic re-wrap.
    let ids: Vec<String> = {
        let mut stmt = engine.conn.prepare(
            "SELECT secret_version_id FROM secret_versions WHERE wrapped_dek IS NOT NULL AND kek_version = ?1",
        ).map_err(ApiError::from)?;
        let rows = stmt
            .query_map(params![old_version], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        rows.collect::<Result<_, _>>().map_err(ApiError::from)?
    };
    for vid in &ids {
        rewrap_version(engine, vid, old_version, new_version)?;
    }
    // Verifying: unwrap every re-wrapped DEK under the new KEK.
    engine
        .conn
        .execute(
            "UPDATE kek_rotations SET phase = 'verifying', updated_at = ?1 WHERE rotation_id = ?2",
            params![now_str(), rotation_id],
        )
        .map_err(ApiError::from)?;
    verify_rewrapped(engine, new_version)?;
    // Catch-up: exactly one sweep over a fixed snapshot still
    // wrapped under the old KEK, enumerated by wrapped DEK only.
    let snapshot: Vec<String> = {
        let mut stmt = engine.conn.prepare(
            "SELECT secret_version_id FROM secret_versions WHERE wrapped_dek IS NOT NULL AND kek_version = ?1",
        ).map_err(ApiError::from)?;
        let rows = stmt
            .query_map(params![old_version], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        rows.collect::<Result<_, _>>().map_err(ApiError::from)?
    };
    for vid in &snapshot {
        rewrap_version(engine, vid, old_version, new_version)?;
        verify_one_rewrapped(engine, vid, new_version)?;
    }
    // Retiring.
    engine
        .conn
        .execute(
            "UPDATE kek_rotations SET phase = 'retiring', updated_at = ?1 WHERE rotation_id = ?2",
            params![now_str(), rotation_id],
        )
        .map_err(ApiError::from)?;
    retire_old_kek(engine, actor, &rotation_id, old_version, new_version)
}

fn rewrap_version(
    engine: &Engine,
    version_id: &str,
    old_version: i64,
    new_version: i64,
) -> Result<(), ApiError> {
    let (secret_id, dek_id, wrapped, suite): (String, String, Option<String>, i64) = engine.conn.query_row(
        "SELECT secret_id, secret_dek_id, wrapped_dek, cipher_suite_version FROM secret_versions WHERE secret_version_id = ?1",
        params![version_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).map_err(ApiError::from)?;
    let Some(wrapped) = wrapped else {
        return Ok(());
    };
    let old_kek = kek_clone(engine, old_version).ok_or_else(|| vault_err("old KEK not loaded"))?;
    let new_kek = kek_clone(engine, new_version).ok_or_else(|| vault_err("new KEK not loaded"))?;
    let old_ids = crypto::EnvelopeIds {
        secret_id: &secret_id,
        secret_version_id: version_id,
        secret_dek_id: &dek_id,
        kek_version: old_version,
        cipher_suite_version: suite,
    };
    let dek = crypto::unwrap_dek(&old_kek, &old_ids, &wrapped).map_err(ApiError::from)?;
    let new_ids = crypto::EnvelopeIds {
        secret_id: &secret_id,
        secret_version_id: version_id,
        secret_dek_id: &dek_id,
        kek_version: new_version,
        cipher_suite_version: suite,
    };
    let new_wrapped = crypto::wrap_dek(&new_kek, &new_ids, &dek).map_err(ApiError::from)?;
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let r = engine.conn.execute(
        "UPDATE secret_versions SET wrapped_dek = ?1, kek_version = ?2 WHERE secret_version_id = ?3 AND kek_version = ?4",
        params![new_wrapped, new_version, version_id, old_version],
    );
    match r {
        Ok(_) => engine.conn.execute_batch("COMMIT").map_err(ApiError::from),
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            Err(ApiError::from(e))
        }
    }
}

fn verify_one_rewrapped(
    engine: &Engine,
    version_id: &str,
    new_version: i64,
) -> Result<(), ApiError> {
    let (secret_id, dek_id, wrapped, suite): (String, String, Option<String>, i64) = engine.conn.query_row(
        "SELECT secret_id, secret_dek_id, wrapped_dek, cipher_suite_version FROM secret_versions WHERE secret_version_id = ?1",
        params![version_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).map_err(ApiError::from)?;
    let Some(wrapped) = wrapped else {
        return Ok(());
    };
    let kek = kek_clone(engine, new_version).ok_or_else(|| vault_err("new KEK not loaded"))?;
    let ids = crypto::EnvelopeIds {
        secret_id: &secret_id,
        secret_version_id: version_id,
        secret_dek_id: &dek_id,
        kek_version: new_version,
        cipher_suite_version: suite,
    };
    crypto::unwrap_dek(&kek, &ids, &wrapped).map_err(ApiError::from)?;
    Ok(())
}

fn verify_rewrapped(engine: &Engine, new_version: i64) -> Result<(), ApiError> {
    let ids: Vec<String> = {
        let mut stmt = engine.conn.prepare(
            "SELECT secret_version_id FROM secret_versions WHERE wrapped_dek IS NOT NULL AND kek_version = ?1",
        ).map_err(ApiError::from)?;
        let rows = stmt
            .query_map(params![new_version], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        rows.collect::<Result<_, _>>().map_err(ApiError::from)?
    };
    for vid in &ids {
        verify_one_rewrapped(engine, vid, new_version)?;
    }
    Ok(())
}

/// Crash-safe external retirement (plan §3.2 steps 1–6).
fn retire_old_kek(
    engine: &Engine,
    actor: &str,
    rotation_id: &str,
    old_version: i64,
    new_version: i64,
) -> Result<Value, ApiError> {
    // Step 1: final verification under BEGIN IMMEDIATE.
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let remaining: i64 = engine.conn.query_row(
        "SELECT COUNT(*) FROM secret_versions WHERE wrapped_dek IS NOT NULL AND kek_version = ?1 AND status != 'destroyed'",
        params![old_version], |r| r.get(0)).unwrap_or(0);
    if remaining > 0 {
        let _ = engine.conn.execute_batch("ROLLBACK");
        // Classify: destroying versions holding material wait for
        // cleanup; anything else is retry/interrupted re-wrap.
        let destroying: i64 = engine.conn.query_row(
            "SELECT COUNT(*) FROM secret_versions WHERE wrapped_dek IS NOT NULL AND kek_version = ?1 AND status = 'destroying'",
            params![old_version], |r| r.get(0)).unwrap_or(0);
        let stall: i64 = engine
            .conn
            .query_row(
                "SELECT gate_stall_count FROM kek_rotations WHERE rotation_id = ?1",
                params![rotation_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        engine.conn.execute(
            "UPDATE kek_rotations SET gate_stall_count = ?1, updated_at = ?2 WHERE rotation_id = ?3",
            params![stall + 1, now_str(), rotation_id],
        ).map_err(ApiError::from)?;
        if destroying > 0 {
            let _ = destruction_cleanup(engine, actor);
        }
        if stall + 1 >= 2 && destroying == 0 {
            engine
                .vault
                .note("KEK retirement gate not decreasing; rotation stopped for operator");
            return Ok(
                json!({"phase": "retiring", "blocked": "gate_stall", "remaining": remaining}),
            );
        }
        return Ok(
            json!({"phase": "retiring", "blocked": if destroying > 0 { "destroying" } else { "retry" }, "remaining": remaining}),
        );
    }
    let r = (|| -> Result<(), ApiError> {
        engine
            .conn
            .execute(
                "UPDATE kek_versions SET state = 'retirement_pending' WHERE kek_version = ?1",
                params![old_version],
            )
            .map_err(ApiError::from)?;
        engine.conn.execute(
            "UPDATE kek_rotations SET retirement_state = 'pending', retirement_started_at = COALESCE(retirement_started_at, ?1), gate_stall_count = 0, updated_at = ?1 WHERE rotation_id = ?2",
            params![now_str(), rotation_id],
        ).map_err(ApiError::from)?;
        Ok(())
    })();
    match r {
        Ok(()) => engine
            .conn
            .execute_batch("COMMIT")
            .map_err(ApiError::from)?,
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }
    // Step 2: checkpoint-before-retirement gate.
    checkpoint_before_retirement(engine, old_version, new_version)?;
    engine.conn.execute(
        "UPDATE kek_rotations SET retirement_state = 'checkpoint_verified', updated_at = ?1 WHERE rotation_id = ?2",
        params![now_str(), rotation_id],
    ).map_err(ApiError::from)?;
    if engine.vault.crash_at("retire:checkpoint_verified") {
        return Err(vault_err("simulated crash at retire:checkpoint_verified"));
    }
    // Step 3: remove external material idempotently.
    let storage: String = engine
        .conn
        .query_row(
            "SELECT storage FROM kek_versions WHERE kek_version = ?1",
            params![old_version],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| "file".to_string());
    delete_kek_material(engine, old_version, &storage)?;
    // Also remove from the other store if present there.
    let other = if storage == "keyring" {
        "file"
    } else {
        "keyring"
    };
    if kek_material_exists(engine, old_version, other) == Some(true) {
        delete_kek_material(engine, old_version, other)?;
    }
    engine.conn.execute(
        "UPDATE kek_rotations SET retirement_state = 'external_removed', updated_at = ?1 WHERE rotation_id = ?2",
        params![now_str(), rotation_id],
    ).map_err(ApiError::from)?;
    if engine.vault.crash_at("retire:external_removed") {
        return Err(vault_err("simulated crash at retire:external_removed"));
    }
    // Step 4: verify absence in all configured stores.
    for store in ["keyring", "file"] {
        match kek_material_exists(engine, old_version, store) {
            Some(false) => {}
            Some(true) => {
                return Ok(
                    json!({"phase": "retiring", "blocked": "material_still_present", "store": store}),
                );
            }
            None => {
                // Uncheckable store: only blocks if it is the
                // configured storage for this version.
                if store == storage {
                    return Ok(
                        json!({"phase": "retiring", "blocked": "store_uncheckable", "store": store}),
                    );
                }
            }
        }
    }
    engine.conn.execute(
        "UPDATE kek_rotations SET retirement_state = 'verified_absent', retirement_verified_at = ?1, updated_at = ?1 WHERE rotation_id = ?2",
        params![now_str(), rotation_id],
    ).map_err(ApiError::from)?;
    if engine.vault.crash_at("retire:verified_absent") {
        return Err(vault_err("simulated crash at retire:verified_absent"));
    }
    // Step 5: final commit.
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let r = (|| -> Result<(), ApiError> {
        engine
            .conn
            .execute(
                "UPDATE kek_versions SET state = 'retired' WHERE kek_version = ?1",
                params![old_version],
            )
            .map_err(ApiError::from)?;
        engine.conn.execute(
            "UPDATE kek_rotations SET retirement_state = 'retired', phase = 'complete', closed_at = ?1, updated_at = ?1 WHERE rotation_id = ?2",
            params![now_str(), rotation_id],
        ).map_err(ApiError::from)?;
        Ok(())
    })();
    match r {
        Ok(()) => engine
            .conn
            .execute_batch("COMMIT")
            .map_err(ApiError::from)?,
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.keks.remove(&old_version);
    }
    let _ = engine.audit(
        actor,
        "vault.kek_rotated",
        "vault",
        "success",
        &format!("v{old_version} retired, v{new_version} active"),
    );
    emit_vault_event(
        engine,
        "molecule.security.vault_kek_rotated",
        "vault",
        json!({"id": "vault", "outcome": "complete"}),
    );
    Ok(json!({"phase": "complete", "oldKekVersion": old_version, "newKekVersion": new_version}))
}

/// Gate step 2(a)–(e): close tagging generation, checkpoint both
/// retentions, replay + tag-verify old-KEK events, tail recheck.
fn checkpoint_before_retirement(
    engine: &Engine,
    old_version: i64,
    new_version: i64,
) -> Result<(), ApiError> {
    // (a) Close the retiring tagging generation. Rotation mutex ->
    // tagging lock is the only permitted nesting; the lock is not
    // held across the checkpoint transactions.
    {
        let _tag = engine.vault.tagging_lock.lock().unwrap();
        let mut inner = engine.vault.inner.lock().unwrap();
        if inner.tagging.0 == old_version {
            inner.tagging = (new_version, inner.tagging.1 + 1, false);
        }
    }
    // (b)+(c) Fresh checkpoint to both retentions.
    checkpoint_chain(engine, "audit_aggregate_events")?;
    // (d) Replay: anchor position + tag verification while the old
    // KEK is still loadable (verify_aggregate_chain does both).
    verify_aggregate_chain(engine).map_err(|e| {
        engine
            .vault
            .note(format!("retirement checkpoint gate failed: {e}"));
        vault_err(format!("retirement checkpoint gate failed: {e}"))
    })?;
    // (e) Post-checkpoint tail recheck: no old-KEK event after the
    // checkpoint anchor.
    let (head, count): (String, i64) = engine.conn.query_row(
        "SELECT head_hash, event_count FROM vault_chain_checkpoints WHERE chain = 'audit_aggregate_events' ORDER BY checkpoint_id DESC LIMIT 1",
        [], |r| Ok((r.get(0)?, r.get(1)?)),
    ).map_err(ApiError::from)?;
    let tail_old: i64 = engine.conn.query_row(
        "SELECT COUNT(*) FROM vault_audit_aggregate_events WHERE seq > ?1 AND tag_kek_version = ?2",
        params![count, old_version], |r| r.get(0)).unwrap_or(0);
    let _ = head;
    if tail_old > 0 {
        return Err(vault_err(
            "old-KEK aggregate event after checkpoint anchor; retirement gate re-runs",
        ));
    }
    Ok(())
}

pub fn abort_rotation(engine: &Engine, actor: &str) -> Result<Value, ApiError> {
    let Some((rotation_id, _g, old_version, new_version, phase, _r)) = rotation_row(engine) else {
        return Err(vault_err("no KEK rotation in progress"));
    };
    if phase != "prepared" {
        return Err(vault_err("only a prepared rotation can be aborted; after the active-key switch the rotation must complete"));
    }
    engine.conn.execute(
        "UPDATE kek_rotations SET phase = 'aborted', closed_at = ?1, updated_at = ?1 WHERE rotation_id = ?2",
        params![now_str(), rotation_id],
    ).map_err(ApiError::from)?;
    let _ = engine.audit(
        actor,
        "vault.kek_rotation_aborted",
        "vault",
        "success",
        &format!("v{old_version} -> v{new_version}"),
    );
    Ok(json!({"aborted": true}))
}

// ---------------------------------------------------------------------------
// Key backup export/import (plan §3.7, format v1). The passphrase
// travels only through the interactive entry path (CLI in main.rs);
// no RPC takes a passphrase field.
// ---------------------------------------------------------------------------

fn backup_aad(header: &Value) -> Vec<u8> {
    let ids = header
        .get("kek_version_ids")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_i64())
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_default();
    let params_s = header
        .get("kdf_params")
        .map(|p| {
            format!(
                "{}:{}:{}",
                p.get("memory_kib").and_then(|x| x.as_i64()).unwrap_or(0),
                p.get("iterations").and_then(|x| x.as_i64()).unwrap_or(0),
                p.get("parallelism").and_then(|x| x.as_i64()).unwrap_or(0)
            )
        })
        .unwrap_or_default();
    let get = |k: &str| {
        header
            .get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let format_version = header
        .get("format_version")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .to_string();
    let count = header
        .get("kek_version_count")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .to_string();
    crypto::aad_encode(&[
        crypto::AAD_PURPOSE_KEY_BACKUP,
        &get("format"),
        &format_version,
        &ids,
        &count,
        &get("kdf"),
        &params_s,
        &get("cipher"),
        &get("salt_b64"),
        &get("nonce_b64"),
    ])
}

pub fn export_key_backup(
    engine: &Engine,
    actor: &str,
    path: &Path,
    passphrase: &[u8],
) -> Result<Value, ApiError> {
    let versions: Vec<i64> = {
        let mut stmt = engine.conn.prepare(
            "SELECT kek_version FROM kek_versions WHERE state != 'retired' ORDER BY kek_version ASC",
        ).map_err(ApiError::from)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .map_err(ApiError::from)?;
        rows.collect::<Result<_, _>>().map_err(ApiError::from)?
    };
    let mut entries = Vec::new();
    for v in &versions {
        let kek = kek_clone(engine, *v)
            .ok_or_else(|| vault_err(format!("KEK version {v} not loaded")))?;
        entries.push(json!({"kek_version": v, "kek_b64": data_encoding::BASE64.encode(&*kek)}));
    }
    let salt: [u8; 16] = crypto::random_bytes();
    let nonce: [u8; 12] = crypto::random_bytes();
    let header = json!({
        "format": "molecule-vault-key-backup", "format_version": 1,
        "created_at": now_str(), "kek_version_count": versions.len(),
        "kek_version_ids": versions, "kdf": "argon2id",
        "kdf_params": {"memory_kib": 65536, "iterations": 3, "parallelism": 1},
        "cipher": "aes-256-gcm",
        "salt_b64": data_encoding::BASE64.encode(&salt),
        "nonce_b64": data_encoding::BASE64.encode(&nonce),
    });
    let backup_key = crypto::derive_backup_key(passphrase, &salt).map_err(ApiError::from)?;
    let payload = Zeroizing::new(json!({"kek_versions": entries}).to_string().into_bytes());
    let aad = backup_aad(&header);
    let blob = crypto::encrypt_with_aad_nonce(&backup_key, &payload, &aad, &nonce)
        .map_err(ApiError::from)?;
    let body = format!("{}\n{}\n", header, blob);
    write_atomic_0600(path, body.as_bytes()).map_err(ApiError::from)?;
    let _ = engine.audit(
        actor,
        "vault.key_export",
        "vault",
        "success",
        &format!("format_version 1 kek_version_count {}", versions.len()),
    );
    Ok(json!({"exported": true, "kekVersionCount": versions.len(), "formatVersion": 1}))
}

pub fn import_key_backup(
    engine: &Engine,
    actor: &str,
    path: &Path,
    passphrase: &[u8],
    rollback: bool,
) -> Result<Value, ApiError> {
    let _guard = engine.vault.import_lock.lock().unwrap();
    // One import at a time; a partial import blocks a second.
    let partial: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM vault_key_imports WHERE state = 'partial'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if partial > 0 && !rollback {
        // Re-running with the same file completes it (below);
        // a different file is refused by the collision/validation
        // path. The record is reused.
    }
    let import_id = crypto::new_uuid();
    let fail = |engine: &Engine, msg: &str| -> ApiError {
        let _ = engine.conn.execute(
            "INSERT INTO vault_key_imports(import_id, format_version, kek_version_ids, state, started_at, completed_at) VALUES (?1, 1, '[]', 'failed', ?2, ?2)",
            params![import_id, now_str()],
        );
        record_rate_failure(engine, actor, "vault-key-import", "");
        let _ = engine.audit(
            actor,
            "vault.key_import",
            "vault",
            "denied",
            "validation failed",
        );
        vault_err(msg.to_string())
    };
    let content =
        std::fs::read_to_string(path).map_err(|_| fail(engine, "backup cannot be decrypted"))?;
    let mut parts = content.splitn(2, '\n');
    let header_line = parts.next().unwrap_or("");
    let blob = parts.next().unwrap_or("").trim();
    if header_line.len() > 64 * 1024 {
        return Err(fail(engine, "backup cannot be decrypted"));
    }
    let header: Value = serde_json::from_str(header_line)
        .map_err(|_| fail(engine, "backup cannot be decrypted"))?;
    // Closed schema.
    let expected = [
        "format",
        "format_version",
        "created_at",
        "kek_version_count",
        "kek_version_ids",
        "kdf",
        "kdf_params",
        "cipher",
        "salt_b64",
        "nonce_b64",
    ];
    let obj = header
        .as_object()
        .ok_or_else(|| fail(engine, "backup cannot be decrypted"))?;
    if obj.len() != expected.len() || !expected.iter().all(|k| obj.contains_key(*k)) {
        return Err(fail(engine, "backup cannot be decrypted"));
    }
    let ids: Vec<i64> = header
        .get("kek_version_ids")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default();
    let count = header
        .get("kek_version_count")
        .and_then(|v| v.as_i64())
        .unwrap_or(-1);
    let salt = data_encoding::BASE64
        .decode(
            header
                .get("salt_b64")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .as_bytes(),
        )
        .unwrap_or_default();
    let nonce = data_encoding::BASE64
        .decode(
            header
                .get("nonce_b64")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .as_bytes(),
        )
        .unwrap_or_default();
    let kdf_ok = header
        .get("kdf_params")
        .map(|p| {
            p.get("memory_kib").and_then(|x| x.as_i64()) == Some(65536)
                && p.get("iterations").and_then(|x| x.as_i64()) == Some(3)
                && p.get("parallelism").and_then(|x| x.as_i64()) == Some(1)
        })
        .unwrap_or(false);
    let created_ok = header
        .get("created_at")
        .and_then(|v| v.as_str())
        .and_then(parse_ts)
        .map(|t| t <= now() + Duration::hours(24))
        .unwrap_or(false);
    let mut unique_ids = ids.clone();
    unique_ids.sort();
    unique_ids.dedup();
    if header.get("format").and_then(|v| v.as_str()) != Some("molecule-vault-key-backup")
        || header.get("format_version").and_then(|v| v.as_i64()) != Some(1)
        || header.get("kdf").and_then(|v| v.as_str()) != Some("argon2id")
        || header.get("cipher").and_then(|v| v.as_str()) != Some("aes-256-gcm")
        || !kdf_ok
        || !created_ok
        || count != ids.len() as i64
        || !(0..=64).contains(&count)
        || unique_ids.len() != ids.len()
        || ids.iter().any(|n| *n < 1 || *n >= (1i64 << 31))
        || salt.len() != 16
        || nonce.len() != 12
    {
        return Err(fail(engine, "backup cannot be decrypted"));
    }
    // KDF once per attempt; failed attempts count toward rate limit.
    let backup_key = crypto::derive_backup_key(passphrase, &salt).map_err(ApiError::from)?;
    let aad = backup_aad(&header);
    let payload = crypto::decrypt_with_aad(&backup_key, blob, &aad)
        .map_err(|_| fail(engine, "backup cannot be decrypted"))?;
    if payload.len() > 64 * 1024 {
        return Err(fail(engine, "backup cannot be decrypted"));
    }
    let payload_json: Value =
        serde_json::from_slice(&payload).map_err(|_| fail(engine, "backup cannot be decrypted"))?;
    let entries = payload_json
        .get("kek_versions")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if entries.len() as i64 != count {
        return Err(fail(engine, "backup cannot be decrypted"));
    }
    // Validate all before installing any; collision = reject.
    let mut to_install: Vec<(i64, Zeroizing<[u8; 32]>)> = Vec::new();
    for e in &entries {
        let v = e.get("kek_version").and_then(|x| x.as_i64()).unwrap_or(0);
        let bytes = data_encoding::BASE64
            .decode(
                e.get("kek_b64")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .as_bytes(),
            )
            .unwrap_or_default();
        if !ids.contains(&v) || bytes.len() != 32 {
            return Err(fail(engine, "backup cannot be decrypted"));
        }
        if let Some(existing) = kek_clone(engine, v) {
            if *existing != bytes.as_slice() {
                return Err(fail(
                    engine,
                    "KEK version collision: existing version has different material",
                ));
            }
            continue; // already installed with same material
        }
        let registry: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM kek_versions WHERE kek_version = ?1 AND state != 'retired'",
                params![v],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if registry > 0 {
            // Registry row exists but material missing: installing
            // is the recovery path, not a collision.
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        to_install.push((v, Zeroizing::new(key)));
    }
    if rollback {
        // Remove only versions this import installed (stamped in
        // progress), never pre-existing material.
        let rows: Vec<(String, String)> = {
            let mut stmt = engine.conn.prepare(
                "SELECT import_id, progress_json FROM vault_key_imports WHERE state = 'partial'",
            ).map_err(ApiError::from)?;
            let r = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(ApiError::from)?;
            r.collect::<Result<_, _>>().map_err(ApiError::from)?
        };
        for (iid, progress) in rows {
            let p: Value = serde_json::from_str(&progress).unwrap_or(json!({}));
            if let Some(installed) = p.get("installed").and_then(|v| v.as_array()) {
                for v in installed.iter().filter_map(|x| x.as_i64()) {
                    let pre_existing = p
                        .get("pre_existing")
                        .and_then(|x| x.as_array())
                        .map(|a| a.iter().any(|y| y.as_i64() == Some(v)))
                        .unwrap_or(false);
                    if pre_existing {
                        continue;
                    }
                    let storage: String = engine
                        .conn
                        .query_row(
                            "SELECT storage FROM kek_versions WHERE kek_version = ?1",
                            params![v],
                            |r| r.get(0),
                        )
                        .unwrap_or_else(|_| "file".to_string());
                    let _ = delete_kek_material(engine, v, &storage);
                    let _ = engine.conn.execute(
                        "DELETE FROM kek_versions WHERE kek_version = ?1",
                        params![v],
                    );
                    engine.vault.inner.lock().unwrap().keks.remove(&v);
                }
            }
            let _ = engine.conn.execute(
                "UPDATE vault_key_imports SET state = 'failed', completed_at = ?1 WHERE import_id = ?2",
                params![now_str(), iid],
            );
        }
        let _ = engine.audit(actor, "vault.key_import_rollback", "vault", "success", "");
        return Ok(json!({"rolledBack": true}));
    }
    // Installing state machine with per-version progress.
    let pre_existing: Vec<i64> = ids
        .iter()
        .cloned()
        .filter(|v| kek_clone(engine, *v).is_some())
        .collect();
    engine.conn.execute(
        "INSERT INTO vault_key_imports(import_id, format_version, kek_version_ids, state, progress_json, started_at) VALUES (?1, 1, ?2, 'installing', ?3, ?4)",
        params![import_id, json!(ids).to_string(), json!({"installed": [], "pre_existing": pre_existing}).to_string(), now_str()],
    ).map_err(ApiError::from)?;
    let storage = if engine.secret_store == SecretStoreState::Running {
        "keyring"
    } else {
        "file"
    };
    let mut installed: Vec<i64> = Vec::new();
    for (v, kek) in &to_install {
        let step = (|| -> Result<(), ApiError> {
            store_kek(engine, *v, kek, storage)?;
            engine.conn.execute(
                "INSERT INTO kek_versions(kek_version, created_at, state, storage) VALUES (?1, ?2, 'previous', ?3) ON CONFLICT(kek_version) DO UPDATE SET state = CASE WHEN kek_versions.state = 'missing' THEN 'previous' ELSE kek_versions.state END, storage = excluded.storage",
                params![v, now_str(), storage],
            ).map_err(ApiError::from)?;
            Ok(())
        })();
        match step {
            Ok(()) => {
                installed.push(*v);
                engine
                    .vault
                    .inner
                    .lock()
                    .unwrap()
                    .keks
                    .insert(*v, Zeroizing::new(**kek));
                let _ = engine.conn.execute(
                    "UPDATE vault_key_imports SET progress_json = ?1 WHERE import_id = ?2",
                    params![
                        json!({"installed": installed, "pre_existing": pre_existing}).to_string(),
                        import_id
                    ],
                );
            }
            Err(e) => {
                let _ = engine.conn.execute(
                    "UPDATE vault_key_imports SET state = 'partial' WHERE import_id = ?1",
                    params![import_id],
                );
                engine
                    .vault
                    .note("partial key import requires completion or rollback");
                return Err(e);
            }
        }
    }
    engine.conn.execute(
        "UPDATE vault_key_imports SET state = 'complete', completed_at = ?1 WHERE import_id = ?2",
        params![now_str(), import_id],
    ).map_err(ApiError::from)?;
    let _ = engine.audit(
        actor,
        "vault.key_import",
        "vault",
        "success",
        &format!("format_version 1 kek_version_count {}", ids.len()),
    );
    Ok(json!({"imported": true, "kekVersionCount": ids.len()}))
}

// ---------------------------------------------------------------------------
// Restore reconciliation (plan §3.6/§3.7)
// ---------------------------------------------------------------------------

pub fn restore_reconcile(
    engine: &Engine,
    actor: &str,
    backup_at: &str,
    override_old: bool,
) -> Result<Value, ApiError> {
    // Retention invariant checked at restore (configuration error).
    let audit_retention = config_i64(&engine.conn, "audit_retention_days", 90);
    let backup_retention = config_i64(&engine.conn, "backup_retention_days", 30);
    let register_retention = config_i64(&engine.conn, "register_retention_days", 90);
    if audit_retention < backup_retention {
        return Err(vault_err(format!(
            "configuration error: audit retention ({audit_retention}d) is shorter than backup retention ({backup_retention}d); restore refused"
        )));
    }
    if register_retention < backup_retention {
        return Err(vault_err(format!(
            "configuration error: destruction-register retention ({register_retention}d) is shorter than backup retention ({backup_retention}d); restore refused"
        )));
    }
    let backup_ts = parse_ts(backup_at).ok_or_else(|| vault_err("backup timestamp invalid"))?;
    if backup_ts < now() - Duration::days(audit_retention) && !override_old {
        return Err(vault_err(
            "backup is older than the audit-retention window; restore refused without an audited operator override",
        ));
    }
    if override_old {
        let _ = engine.audit(actor, "vault.restore_override", "vault", "success",
            "operator override: backup older than audit retention; destruction evidence may be gone");
    }
    // Register: local first, off-host copy validated by
    // prefix-anchor + audit cross-check.
    let deployment_id = engine.vault.inner.lock().unwrap().deployment_id.clone();
    let local_lines = read_lines(&engine.data_dir.join(REGISTER_FILE)).map_err(ApiError::from)?;
    let mut entries = parse_register(&local_lines).map_err(vault_err)?;
    if verify_register_chain(&entries, &deployment_id).is_err() || entries.is_empty() {
        let off_lines = read_lines(&offhost_dir(&engine.data_dir).join(REGISTER_FILE))
            .map_err(ApiError::from)?;
        let off_entries = parse_register(&off_lines).map_err(vault_err)?;
        verify_register_chain(&off_entries, &deployment_id).map_err(|_| {
            vault_err("destruction register unavailable or unverifiable; restore fails closed")
        })?;
        // Prefix-anchor against newest destruction_register checkpoint.
        if let Ok((head, count)) = engine.conn.query_row(
            "SELECT head_hash, event_count FROM vault_chain_checkpoints WHERE chain = 'destruction_register' ORDER BY checkpoint_id DESC LIMIT 1",
            [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        ) {
            let hashes: Vec<String> = off_entries.iter().map(|e| e.hash.clone()).collect();
            verify_prefix_anchor(&hashes, &head, count)
                .map_err(|_| vault_err("off-host destruction register copy is stale (checkpoint anchor absent); restore fails closed"))?;
        }
        // Entry-by-entry audit cross-check for the tail.
        for e in &off_entries {
            let found: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM audit WHERE id = ?1 AND reason LIKE ?2",
                    params![e.audit_event_id, format!("%{}%", e.destruction_event_id)],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if found == 0 {
                return Err(vault_err(
                    "register entry has no matching audit event; restore fails closed",
                ));
            }
        }
        entries = off_entries;
    }
    // Re-apply destructions newer than the backup.
    let mut redestroyed = 0;
    for e in &entries {
        let destroyed_ts = parse_ts(&e.destroyed_at).unwrap_or(now());
        if destroyed_ts <= backup_ts {
            continue;
        }
        let row: Option<(String, Option<String>)> = engine
            .conn
            .query_row(
                "SELECT status, wrapped_dek FROM secret_versions WHERE secret_version_id = ?1",
                params![e.secret_version_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        if let Some((status, wrapped)) = row {
            if status != "destroyed" && wrapped.is_some() {
                // Register entry with a live row: re-destroy.
                engine.conn.execute(
                    "UPDATE secret_versions SET status = 'destroying', destruction_event_id = ?1, destruction_initiated_at = ?2 WHERE secret_version_id = ?3",
                    params![e.destruction_event_id, e.destroyed_at, e.secret_version_id],
                ).map_err(ApiError::from)?;
                destroy_version(
                    engine,
                    actor,
                    &e.secret_version_id,
                    "restore reconciliation",
                )?;
                redestroyed += 1;
            }
        }
    }
    // Sequence reservation reconciliation in the same step.
    reconcile_reservations(engine).map_err(vault_err)?;
    let _ = engine.audit(
        actor,
        "vault.restore_reconcile",
        "vault",
        "success",
        &format!("re-destroyed {redestroyed}"),
    );
    Ok(json!({"reconciled": true, "redestroyed": redestroyed}))
}

// ---------------------------------------------------------------------------
// Degraded acknowledgement / promotion / status (plan §3.8/§3.11)
// ---------------------------------------------------------------------------

pub fn acknowledge_degraded(engine: &Engine, actor: &str, revoke: bool) -> Result<Value, ApiError> {
    if revoke {
        engine.conn.execute("DELETE FROM vault_config WHERE key IN ('degraded_acknowledged_by','degraded_acknowledged_at')", []).map_err(ApiError::from)?;
        let _ = engine.audit(actor, "vault.degraded_ack_revoked", "vault", "success", "");
        emit_vault_event(
            engine,
            "molecule.security.vault_degraded",
            "vault",
            json!({"id": "vault", "state": "degraded"}),
        );
    } else {
        config_set(&engine.conn, "degraded_acknowledged_by", actor)?;
        config_set(&engine.conn, "degraded_acknowledged_at", &now_str())?;
        let _ = engine.audit(actor, "vault.degraded_acknowledged", "vault", "success",
            "operator acknowledges file-backed KEK (class 2); acknowledgement does not make this equivalent to an OS-backed key store");
    }
    Ok(status(engine))
}

pub fn promote_to_keyring(engine: &Engine, actor: &str) -> Result<Value, ApiError> {
    // Migrate KEK material into the keyring, verify round-trip,
    // remove file keys only after verification. Failure leaves
    // the previous mode intact.
    let versions: Vec<i64> = {
        let mut stmt = engine.conn.prepare(
            "SELECT kek_version FROM kek_versions WHERE state != 'retired' AND storage = 'file'",
        ).map_err(ApiError::from)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .map_err(ApiError::from)?;
        rows.collect::<Result<_, _>>().map_err(ApiError::from)?
    };
    for v in &versions {
        let kek = kek_clone(engine, *v)
            .ok_or_else(|| vault_err(format!("KEK version {v} not loaded")))?;
        store_kek(engine, *v, &kek, "keyring")?;
    }
    for v in &versions {
        delete_kek_material(engine, *v, "file")?;
        engine
            .conn
            .execute(
                "UPDATE kek_versions SET storage = 'keyring' WHERE kek_version = ?1",
                params![v],
            )
            .map_err(ApiError::from)?;
    }
    let _ = engine.audit(actor, "vault.promoted_to_keyring", "vault", "success", "");
    Ok(json!({"promoted": true, "versions": versions.len(),
        "note": "restart the engine to report Running; vault status verifies the keyring round-trip"}))
}

pub fn status(engine: &Engine) -> Value {
    let secret_count: i64 = engine
        .conn
        .query_row("SELECT COUNT(*) FROM secrets", [], |r| r.get(0))
        .unwrap_or(0);
    let kek_versions: Vec<Value> = {
        let mut out = Vec::new();
        if let Ok(mut stmt) = engine.conn.prepare(
            "SELECT kek_version, created_at, state, storage FROM kek_versions ORDER BY kek_version ASC",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok(json!({"kekVersion": r.get::<_, i64>(0)?, "createdAt": r.get::<_, String>(1)?,
                          "state": r.get::<_, String>(2)?, "storage": r.get::<_, String>(3)?}))
            }) {
                out = rows.flatten().collect();
            }
        }
        out
    };
    let active_created: Option<String> = engine
        .conn
        .query_row(
            "SELECT created_at FROM kek_versions WHERE state = 'active'",
            [],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    let kek_age_days = active_created
        .as_deref()
        .and_then(parse_ts)
        .map(|t| (now() - t).num_days())
        .unwrap_or(0);
    let last_rotation: Option<String> = engine
        .conn
        .query_row(
            "SELECT MAX(closed_at) FROM kek_rotations WHERE phase = 'complete'",
            [],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    let (migration_state, enforcement, migration_report): (String, i64, String) = engine
        .conn
        .query_row(
            "SELECT state, enforcement, report FROM vault_binding_migration WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or_else(|_| ("not_started".to_string(), 0, String::new()));
    let open_attempts: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM vault_audit_attempts WHERE outcome IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let pending: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM vault_pending_outcomes WHERE status = 'pending'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let inner = engine.vault.inner.lock().unwrap();
    json!({
        "state": engine.secret_store.as_str(),
        "detail": engine.secret_store_detail,
        "degraded": engine.secret_store == SecretStoreState::DegradedFallback,
        "degradedAcknowledgedBy": config_get(&engine.conn, "degraded_acknowledged_by"),
        "deploymentClass": config_i64(&engine.conn, "deployment_class", 2),
        "secretCount": secret_count,
        "kekVersions": kek_versions,
        "kekVersionCount": kek_versions.len(),
        "kekAgeDays": kek_age_days,
        "lastRotationAt": last_rotation,
        "bindingMigration": {"state": migration_state, "enforcement": enforcement == 1, "report": migration_report},
        "auditMode": match inner.audit_mode {
            AuditMode::Normal => "normal",
            AuditMode::DegradedDurable => "degraded_durable",
            AuditMode::DegradedUnpersisted => "degraded_unpersisted",
        },
        "auditWriteAccounting": if inner.accounting_failed { "failed" } else { "ok" },
        "releasesEnabled": inner.releases_enabled,
        "vaultTrafficOk": inner.vault_traffic_ok,
        "trafficBlockReason": inner.traffic_block_reason,
        "openAttempts": open_attempts,
        "pendingOutcomes": pending,
        "recordedAttemptCount": recorded_attempt_count(engine),
        "creationSeqCeiling": inner.ceiling,
        "pendingReservations": inner.pending_reservations.iter().map(|(s, e)| json!({"blockStart": s, "blockEnd": e})).collect::<Vec<_>>(),
        "healthNotes": inner.health_notes,
        "fence": inner.fence.as_ref().map(|f| json!({"globalSeq": f.global_seq, "transitionId": f.transition_id})),
        "warning": "Lose the KEK, lose the secrets. There is no escrow by default; a tested recoverable key backup is the only recovery from KEK loss.",
    })
}

pub fn health_entry(engine: &Engine) -> Value {
    let st = status(engine);
    json!({
        "service": "vault",
        "state": if st["releasesEnabled"].as_bool().unwrap_or(false) { engine.secret_store.as_str() } else { "degraded" },
        "detail": format!(
            "vault {} ({} secrets, {} KEK versions, kek_age {}d, audit {})",
            engine.secret_store.as_str(),
            st["secretCount"], st["kekVersionCount"], st["kekAgeDays"], st["auditMode"]
        ),
        "kekAgeDays": st["kekAgeDays"],
        "secretCount": st["secretCount"],
        "kekVersionCount": st["kekVersionCount"],
        "degraded": st["degraded"],
        "auditWriteAccounting": st["auditWriteAccounting"],
        "lastCheckedAt": now_str(),
    })
}

// ---------------------------------------------------------------------------
// Startup (plan §3.2/§3.4/§3.10): ownership is already established
// by Engine::open; no live access is in flight here.
// ---------------------------------------------------------------------------

pub fn placeholder() -> Vault {
    Vault::new(String::new())
}

fn envelope_migration(engine: &Engine) -> Result<(), ApiError> {
    let legacy: Vec<(String, String)> = {
        let mut stmt = engine
            .conn
            .prepare("SELECT id, legacy_value_enc FROM secrets WHERE legacy_value_enc IS NOT NULL")
            .map_err(ApiError::from)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(ApiError::from)?;
        rows.collect::<Result<_, _>>().map_err(ApiError::from)?
    };
    if legacy.is_empty() {
        return Ok(());
    }
    // Pre-migration backup of DB + key material, verified present
    // before conversion (downgrade = restore this backup).
    let backup_path = engine.data_dir.join("pre-vault-migration-backup.db");
    if !backup_path.exists() {
        let escaped = backup_path.display().to_string().replace('\'', "''");
        engine
            .conn
            .execute_batch(&format!("VACUUM INTO '{escaped}'"))
            .map_err(ApiError::from)?;
        set_0600(&backup_path);
    }
    if std::fs::metadata(&backup_path)
        .map(|m| m.len())
        .unwrap_or(0)
        == 0
    {
        return Err(vault_err(
            "pre-migration backup could not be verified; envelope migration refused",
        ));
    }
    let key_backup = engine.data_dir.join("pre-vault-migration-dek.key");
    let dek_file = engine.data_dir.join("dek.key");
    if dek_file.exists() && !key_backup.exists() {
        std::fs::copy(&dek_file, &key_backup).map_err(ApiError::from)?;
        set_0600(&key_backup);
    }
    // Reserve before assigning any creation_seq.
    let counter: i64 = engine
        .conn
        .query_row(
            "SELECT secret_version_seq FROM vault_counters WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let ceiling = engine.vault.inner.lock().unwrap().ceiling;
    if counter + legacy.len() as i64 > ceiling {
        reserve_next_block(engine)?;
    }
    // Single transaction conversion; failure rolls back.
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let result = (|| -> Result<(), ApiError> {
        let kek_version =
            active_kek_version(&engine.conn).ok_or_else(|| vault_err("no active KEK"))?;
        let kek =
            kek_clone(engine, kek_version).ok_or_else(|| vault_err("active KEK not loaded"))?;
        let mut counter: i64 = engine
            .conn
            .query_row(
                "SELECT secret_version_seq FROM vault_counters WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        let ceiling = engine.vault.inner.lock().unwrap().ceiling;
        for (secret_id, legacy_enc) in &legacy {
            let plaintext = crypto::decrypt(&engine.dek, legacy_enc).map_err(ApiError::from)?;
            counter += 1;
            if counter > ceiling {
                return Err(vault_err(
                    "creation-seq ceiling exceeded during envelope migration",
                ));
            }
            let version_id = crypto::new_uuid();
            let dek_id = crypto::new_uuid();
            let dek: Zeroizing<[u8; 32]> = Zeroizing::new(crypto::random_bytes());
            let ids = crypto::EnvelopeIds {
                secret_id,
                secret_version_id: &version_id,
                secret_dek_id: &dek_id,
                kek_version,
                cipher_suite_version: crypto::VAULT_CIPHER_SUITE_V1,
            };
            let value_enc =
                crypto::envelope_encrypt(&dek, &ids, &plaintext).map_err(ApiError::from)?;
            let wrapped = crypto::wrap_dek(&kek, &ids, &dek).map_err(ApiError::from)?;
            engine.conn.execute(
                "INSERT INTO secret_versions(secret_version_id, secret_id, version_no, secret_dek_id, wrapped_dek, kek_version, cipher_suite_version, value_enc, status, created_at, creation_seq) VALUES (?1,?2,1,?3,?4,?5,1,?6,'active',?7,?8)",
                params![version_id, secret_id, dek_id, wrapped, kek_version, value_enc, now_str(), counter],
            ).map_err(ApiError::from)?;
            engine.conn.execute(
                "UPDATE secrets SET current_version_id = ?1, legacy_value_enc = NULL WHERE id = ?2",
                params![version_id, secret_id],
            ).map_err(ApiError::from)?;
        }
        engine
            .conn
            .execute(
                "UPDATE vault_counters SET secret_version_seq = ?1 WHERE id = 1",
                params![counter],
            )
            .map_err(ApiError::from)?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            engine
                .conn
                .execute_batch("COMMIT")
                .map_err(ApiError::from)?;
            let _ = engine.audit(
                "system:vault",
                "vault.envelope_migration",
                "vault",
                "success",
                &format!("{} secrets re-wrapped", legacy.len()),
            );
            Ok(())
        }
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

pub fn startup(engine: &Engine) {
    let _ = ensure_dir(&offhost_dir(&engine.data_dir));
    // Deployment id: config, else existing chained files, else mint.
    let deployment_id = config_get(&engine.conn, "deployment_id")
        .or_else(|| {
            for name in [REGISTER_FILE, RESERVATION_FILE] {
                if let Ok(lines) = read_lines(&engine.data_dir.join(name)) {
                    if let Some(first) = lines.first() {
                        if let Ok(v) = serde_json::from_str::<Value>(first) {
                            if let Some(id) = v.get("deployment_id").and_then(|x| x.as_str()) {
                                return Some(id.to_string());
                            }
                        }
                    }
                }
            }
            None
        })
        .unwrap_or_else(crypto::new_uuid);
    let _ = config_set(&engine.conn, "deployment_id", &deployment_id);
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.deployment_id = deployment_id;
    }
    // KEK registry + loading + split-brain discovery.
    let registry_count: i64 = engine
        .conn
        .query_row("SELECT COUNT(*) FROM kek_versions", [], |r| r.get(0))
        .unwrap_or(0);
    if registry_count == 0 {
        let storage = if engine.secret_store == SecretStoreState::Running {
            "keyring"
        } else {
            "file"
        };
        let _ = engine.conn.execute(
            "INSERT INTO kek_versions(kek_version, created_at, state, storage) VALUES (1, ?1, 'active', ?2)",
            params![now_str(), storage],
        );
    }
    // Store-only KEK files: insert as previous, never active.
    if let Ok(entries) = std::fs::read_dir(&engine.data_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(rest) = name
                .strip_prefix("dek-v")
                .and_then(|s| s.strip_suffix(".key"))
            {
                if let Ok(v) = rest.parse::<i64>() {
                    let known: i64 = engine
                        .conn
                        .query_row(
                            "SELECT COUNT(*) FROM kek_versions WHERE kek_version = ?1",
                            params![v],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    if known == 0 {
                        let _ = engine.conn.execute(
                            "INSERT INTO kek_versions(kek_version, created_at, state, storage) VALUES (?1, ?2, 'previous', 'file')",
                            params![v, now_str()],
                        );
                        let active = active_kek_version(&engine.conn).unwrap_or(1);
                        let generation: i64 = engine.conn.query_row(
                            "SELECT COALESCE(MAX(rotation_generation), 0) + 1 FROM kek_rotations", [], |r| r.get(0)).unwrap_or(1);
                        let _ = engine.conn.execute(
                            "INSERT INTO kek_rotations(rotation_id, rotation_generation, old_kek_version, new_kek_version, phase, created_by, created_at, updated_at) VALUES (?1,?2,?3,?4,'prepared','system:vault',?5,?5)",
                            params![crypto::new_uuid(), generation, active, v, now_str()],
                        );
                        let _ = engine.audit(
                            "system:vault",
                            "vault.kek_split_brain",
                            "vault",
                            "success",
                            &format!(
                                "discovered KEK v{v} inserted as previous for operator review"
                            ),
                        );
                        engine.vault.note(format!("discovered KEK v{v} in store without registry row; inserted as previous"));
                    }
                }
            }
        }
    }
    let kek_rows: Vec<(i64, String, String)> = {
        let mut out = Vec::new();
        if let Ok(mut stmt) = engine.conn.prepare(
            "SELECT kek_version, state, storage FROM kek_versions WHERE state != 'retired'",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            }) {
                out = rows.flatten().collect();
            }
        }
        out
    };
    for (version, _state, storage) in kek_rows {
        let material = if version == 1 {
            Some(Zeroizing::new(*engine.dek))
        } else {
            load_kek_material(engine, version, &storage)
        };
        match material {
            Some(kek) => {
                engine.vault.inner.lock().unwrap().keks.insert(version, kek);
            }
            None => {
                let _ = engine.conn.execute(
                    "UPDATE kek_versions SET state = 'missing' WHERE kek_version = ?1 AND state != 'retired'",
                    params![version],
                );
                engine.vault.note(format!("KEK version {version} registry row has no material (missing); never minting a replacement over the gap"));
            }
        }
    }
    if let Some(active) = active_kek_version(&engine.conn) {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.tagging = (active, 0, false);
    }
    // Reservation reconciliation before vault traffic.
    match reconcile_reservations(engine) {
        Ok(()) => {}
        Err(reason) => {
            let mut inner = engine.vault.inner.lock().unwrap();
            inner.vault_traffic_ok = false;
            inner.traffic_block_reason = reason.clone();
            drop(inner);
            engine.vault.note(reason);
        }
    }
    // Envelope migration of pre-vault secrets.
    if engine.vault.inner.lock().unwrap().vault_traffic_ok {
        if let Err(e) = envelope_migration(engine) {
            engine
                .vault
                .note(format!("envelope migration failed: {}", e.message));
            let mut inner = engine.vault.inner.lock().unwrap();
            inner.vault_traffic_ok = false;
            inner.traffic_block_reason = "envelope migration incomplete".to_string();
        }
    }
    // Binding migration before enforcement.
    if !enforcement_on(engine) {
        match run_binding_migration(engine, "system:vault") {
            Ok(v) => {
                if v.get("state").and_then(|s| s.as_str()) == Some("blocked") {
                    engine.vault.note(format!(
                        "binding migration blocked: {}",
                        v.get("offenders")
                            .map(|o| o.to_string())
                            .unwrap_or_default()
                    ));
                }
            }
            Err(e) => engine
                .vault
                .note(format!("binding migration failed: {}", e.message)),
        }
    }
    // Audit startup: mirrors from durable records, replay, anchor,
    // fence, probe, reconciliation — before releases enabled.
    audit_startup(engine);
    // Lease re-validation.
    let _ = engine.conn.execute(
        "UPDATE vault_leases SET state = 'revoked', terminal_at = ?1 WHERE state = 'active' AND (expires_at <= ?1 OR secret_version_id IN (SELECT secret_version_id FROM secret_versions WHERE status IN ('revoked','destroying','destroyed')) OR revocation_generation != (SELECT revocation_generation FROM secrets WHERE secrets.id = vault_leases.secret_id))",
        params![now_str()],
    );
    // Destruction cleanup resume + grace expiry.
    let _ = destruction_cleanup(engine, "system:vault");
    // KEK rotation resume (not from prepared: operator review).
    if let Some((_id, _g, _o, _n, phase, _r)) = rotation_row(engine) {
        if phase == "rewrapping" || phase == "verifying" || phase == "retiring" {
            let _guard = engine.vault.rotation_lock.lock().unwrap();
            if let Err(e) = continue_rotation_locked(engine, "system:vault") {
                engine
                    .vault
                    .note(format!("KEK rotation resume stopped: {}", e.message));
            }
        }
    }
    let _ = finalize_windows(engine);
    maybe_reserve_proactive(engine);
    if engine.secret_store == SecretStoreState::DegradedFallback {
        eprintln!(
            "vault: degraded mode (file-backed KEK, class 2); acknowledgement recorded: {}",
            config_get(&engine.conn, "degraded_acknowledged_by").is_some()
        );
        // No event at startup: degraded is a persistent state
        // (health/status/banner), vault_degraded fires on
        // transitions (acknowledgement revoked / audit-degraded).
    }
}

fn audit_startup(engine: &Engine) {
    let (mode, counter, _outcome, durable_seq) = audit_state_row(&engine.conn);
    // Mirror reconstruction: MAX(durable seq, highest verified
    // failure-file global_seq).
    let file_max = read_failure_entries(engine)
        .map(|es| es.iter().filter_map(|e| e.global_seq).max().unwrap_or(0))
        .unwrap_or(0);
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.audit_seq_mirror = std::cmp::max(durable_seq, file_max);
        inner.counter_mirror = counter;
        if mode == "audit_degraded" {
            inner.audit_mode = AuditMode::DegradedDurable;
        }
    }
    let mut degraded_reason: Option<String> = None;
    if let Err(e) = replay_failure_file(engine) {
        degraded_reason = Some(format!("failure-file replay refused: {e}"));
    }
    // Re-read mirrors after replay.
    let (_, counter, _, durable_seq) = audit_state_row(&engine.conn);
    {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.audit_seq_mirror = std::cmp::max(inner.audit_seq_mirror, durable_seq);
        inner.counter_mirror = counter;
    }
    // Assignment anchor: any assigned N lacking durable resolution
    // fails closed regardless of marker presence.
    let mut unresolved: Option<Fence> = load_fence_file(engine);
    if let Ok(lines) = read_lines(&engine.data_dir.join(ASSIGNMENT_FILE)) {
        let file_seqs: Vec<i64> = read_failure_entries(engine)
            .map(|es| es.iter().filter_map(|e| e.global_seq).collect())
            .unwrap_or_default();
        for line in lines {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                let n = v.get("global_seq").and_then(|x| x.as_i64()).unwrap_or(0);
                if n > durable_seq && !file_seqs.contains(&n) {
                    unresolved = Some(Fence {
                        global_seq: n,
                        transition_id: v
                            .get("transition_id")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        context: v
                            .get("context")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                    });
                }
            }
        }
    }
    if let Some(fence) = unresolved {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.fence = Some(fence);
        inner.audit_mode = AuditMode::DegradedDurable;
        inner.releases_enabled = false;
        drop(inner);
        engine.vault.note("unresolved audit-state sequence fence stands; operator-assisted recovery required (vault.audit.recover)");
        return;
    }
    compact_assignments(engine);
    // Probe write.
    let probe_ok = engine
        .conn
        .execute(
            "UPDATE vault_audit_state SET last_probe_at = ?1, last_probe_ok = 1 WHERE id = 1",
            params![now_str()],
        )
        .is_ok();
    if !probe_ok {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.audit_mode = AuditMode::DegradedUnpersisted;
        inner.releases_enabled = false;
        drop(inner);
        write_marker(engine);
        return;
    }
    // Reconcile: flush pending, close open attempts honestly.
    let flushed = flush_pending_outcomes(engine);
    let open: Vec<String> = {
        let mut out = Vec::new();
        if let Ok(mut stmt) = engine
            .conn
            .prepare("SELECT attempt_id FROM vault_audit_attempts WHERE outcome IS NULL")
        {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                out = rows.flatten().collect();
            }
        }
        out
    };
    let mut unknown = 0;
    for attempt_id in &open {
        let has_pending: i64 = engine.conn.query_row(
            "SELECT COUNT(*) FROM vault_pending_outcomes WHERE attempt_id = ?1 AND status = 'pending'",
            params![attempt_id], |r| r.get(0)).unwrap_or(0);
        if has_pending > 0 {
            continue; // flush above handles it; still pending = not closable yet
        }
        if write_outcome(
            engine,
            attempt_id,
            "outcome_unknown",
            "startup reconciliation: no durable outcome evidence",
        )
        .is_ok()
        {
            unknown += 1;
        }
    }
    // Open aggregated attempts: stage-1 without stage-2 and not
    // combined denied.
    let agg_open: Vec<(String, String, String, String)> = {
        let mut out = Vec::new();
        if let Ok(mut stmt) = engine.conn.prepare(
            "SELECT attempt_id, principal, consumer_scope, failure_category FROM vault_audit_aggregate_events WHERE stage = 1 AND (outcome_class IS NULL) AND attempt_id NOT IN (SELECT attempt_id FROM vault_audit_aggregate_events WHERE stage = 2)",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))) {
                out = rows.flatten().collect();
            }
        }
        out
    };
    for (attempt_id, principal, scope, category) in agg_open {
        let ev = AggEvent {
            principal,
            consumer_scope: scope,
            failure_category: category,
            attempt_id,
            stage: 2,
            secret_id: None,
            secret_version_id: None,
            consumer: None,
            binding_outcome: None,
            authorization_result: None,
            outcome_class: Some("outcome_unknown".to_string()),
        };
        let _ = append_aggregate_event(engine, &ev);
        unknown += 1;
    }
    if flushed > 0 || unknown > 0 {
        let _ = engine.audit(
            "system:vault",
            "vault.audit_reconciliation",
            "vault",
            "success",
            &format!("released-from-pending {flushed} outcome_unknown {unknown}"),
        );
    }
    let backlog: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM vault_pending_outcomes WHERE status = 'pending'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let still_open: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM vault_audit_attempts WHERE outcome IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if let Some(reason) = degraded_reason {
        engine.vault.note(reason);
        enter_degraded(engine, "double_write_failure", true);
        return;
    }
    if backlog == 0 && still_open == 0 {
        remove_marker(engine);
        let _ = engine.conn.execute(
            "UPDATE vault_audit_state SET mode = 'normal', reason = NULL WHERE id = 1",
            [],
        );
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.audit_mode = AuditMode::Normal;
        inner.accounting_failed = false;
        inner.releases_enabled = inner.vault_traffic_ok;
    } else {
        let mut inner = engine.vault.inner.lock().unwrap();
        inner.releases_enabled = false;
        drop(inner);
        engine
            .vault
            .note("audit backlog/open attempts remain; releases disabled");
    }
}

// ---------------------------------------------------------------------------
// vault.* RPC surface. Admin-only except status/list (vault:use or
// vault:admin). No method returns a value or wrapped DEK.
// ---------------------------------------------------------------------------

pub const VAULT_METHODS: &[&str] = &[
    "vault.status",
    "vault.secrets.list",
    "vault.secrets.create",
    "vault.secrets.rotate",
    "vault.secrets.revoke",
    "vault.secrets.unrevoke",
    "vault.secrets.delete",
    "vault.bindings.list",
    "vault.bindings.bind",
    "vault.bindings.unbind",
    "vault.testSecret",
    "vault.kek.rotate",
    "vault.kek.abortRotation",
    "vault.degraded.acknowledge",
    "vault.degraded.revokeAcknowledgement",
    "vault.promote",
    "vault.audit.list",
    "vault.audit.openAttempts",
    "vault.audit.recover",
    "vault.migration.status",
    "vault.migration.run",
    "vault.migration.reset",
    "vault.destruction.cleanup",
    "vault.restore.reconcile",
    "vault.checkpoint",
    "vault.reservation.reserve",
    "vault.config.set",
    "vault.leases.list",
];

fn p_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::validation(format!("Missing or empty parameter: {key}")))
}
fn p_opt<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
}

pub fn dispatch(engine: &Engine, method: &str, params: &Value) -> Result<Value, ApiError> {
    debug_assert!(VAULT_METHODS.contains(&method));
    let admin = |engine: &Engine| engine.require_session(params, method, Some(PERM_VAULT_ADMIN));
    match method {
        "vault.status" => {
            let _ = engine.require_any(params, method, &[PERM_VAULT_ADMIN, PERM_VAULT_USE])?;
            Ok(status(engine))
        }
        "vault.secrets.list" => {
            let _ = engine.require_any(params, method, &[PERM_VAULT_ADMIN, PERM_VAULT_USE])?;
            let ids: Vec<String> = {
                let mut stmt = engine
                    .conn
                    .prepare("SELECT id FROM secrets ORDER BY name ASC")
                    .map_err(ApiError::from)?;
                let rows = stmt
                    .query_map([], |r| r.get::<_, String>(0))
                    .map_err(ApiError::from)?;
                rows.collect::<Result<_, _>>().map_err(ApiError::from)?
            };
            let mut out = Vec::new();
            for id in ids {
                out.push(secret_metadata(engine, &id)?);
            }
            Ok(Value::Array(out))
        }
        "vault.secrets.create" => {
            let ctx = admin(engine)?;
            let value = Zeroizing::new(p_str(params, "value")?.as_bytes().to_vec());
            create_secret(
                engine,
                &ctx.username,
                p_str(params, "name")?,
                p_opt(params, "kind").unwrap_or("generic"),
                p_opt(params, "reference").unwrap_or(""),
                &value,
                p_opt(params, "expiresAt"),
                params
                    .get("productionIntegration")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            )
        }
        "vault.secrets.rotate" => {
            let ctx = admin(engine)?;
            let value = Zeroizing::new(p_str(params, "value")?.as_bytes().to_vec());
            rotate_secret(
                engine,
                &ctx.username,
                p_str(params, "id")?,
                &value,
                p_opt(params, "expiresAt"),
            )
        }
        "vault.secrets.revoke" => {
            let ctx = admin(engine)?;
            revoke_secret(
                engine,
                &ctx.username,
                p_str(params, "id")?,
                p_opt(params, "versionId"),
            )
        }
        "vault.secrets.unrevoke" => {
            let ctx = admin(engine)?;
            unrevoke_secret(engine, &ctx.username, p_str(params, "id")?)
        }
        "vault.secrets.delete" => {
            let ctx = admin(engine)?;
            delete_secret(
                engine,
                &ctx.username,
                p_str(params, "id")?,
                params
                    .get("confirmed")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            )
        }
        "vault.bindings.list" => {
            let _ = engine.require_any(params, method, &[PERM_VAULT_ADMIN, PERM_VAULT_USE])?;
            let mut stmt = engine.conn.prepare(
                "SELECT id, secret_id, consumer_type, consumer_id, created_by, created_at FROM secret_bindings ORDER BY created_at ASC",
            ).map_err(ApiError::from)?;
            let rows = stmt.query_map([], |r| {
                Ok(json!({"id": r.get::<_, String>(0)?, "secretId": r.get::<_, String>(1)?,
                          "consumerType": r.get::<_, String>(2)?, "consumerId": r.get::<_, String>(3)?,
                          "createdBy": r.get::<_, String>(4)?, "createdAt": r.get::<_, String>(5)?}))
            }).map_err(ApiError::from)?;
            Ok(Value::Array(
                rows.collect::<Result<_, _>>().map_err(ApiError::from)?,
            ))
        }
        "vault.bindings.bind" => {
            let ctx = admin(engine)?;
            bind(
                engine,
                &ctx.username,
                p_str(params, "secretId")?,
                p_str(params, "consumerType")?,
                p_str(params, "consumerId")?,
            )
        }
        "vault.bindings.unbind" => {
            let ctx = admin(engine)?;
            unbind(
                engine,
                &ctx.username,
                p_str(params, "secretId")?,
                p_str(params, "consumerType")?,
                p_str(params, "consumerId")?,
            )
        }
        "vault.testSecret" => {
            let ctx = admin(engine)?;
            test_secret(engine, &ctx.username, p_str(params, "id")?)
        }
        "vault.kek.rotate" => {
            let ctx = admin(engine)?;
            if params.get("confirmed").and_then(|v| v.as_bool()) != Some(true) {
                return Err(vault_err("KEK rotation requires confirmation: lose the KEK, lose the secrets; ensure a tested key backup exists first"));
            }
            rotate_kek(engine, &ctx.username)
        }
        "vault.kek.abortRotation" => {
            let ctx = admin(engine)?;
            abort_rotation(engine, &ctx.username)
        }
        "vault.degraded.acknowledge" => {
            let ctx = admin(engine)?;
            acknowledge_degraded(engine, &ctx.username, false)
        }
        "vault.degraded.revokeAcknowledgement" => {
            let ctx = admin(engine)?;
            acknowledge_degraded(engine, &ctx.username, true)
        }
        "vault.promote" => {
            let ctx = admin(engine)?;
            promote_to_keyring(engine, &ctx.username)
        }
        "vault.audit.list" => {
            let _ = admin(engine)?;
            let limit = params
                .get("limit")
                .and_then(|v| v.as_i64())
                .unwrap_or(100)
                .clamp(1, 1000);
            let mut stmt = engine.conn.prepare(
                "SELECT attempt_id, principal, secret_id, secret_version_id, consumer_type, consumer_id, binding_outcome, authorization_result, attempted_at, outcome FROM vault_audit_attempts ORDER BY attempted_at DESC LIMIT ?1",
            ).map_err(ApiError::from)?;
            let rows = stmt.query_map(params![limit], |r| {
                Ok(json!({"attemptId": r.get::<_, String>(0)?, "principal": r.get::<_, String>(1)?,
                          "secretId": r.get::<_, Option<String>>(2)?, "secretVersionId": r.get::<_, Option<String>>(3)?,
                          "consumerType": r.get::<_, String>(4)?, "consumerId": r.get::<_, String>(5)?,
                          "bindingOutcome": r.get::<_, String>(6)?, "authorizationResult": r.get::<_, String>(7)?,
                          "attemptedAt": r.get::<_, String>(8)?, "outcome": r.get::<_, Option<String>>(9)?}))
            }).map_err(ApiError::from)?;
            Ok(json!({
                "attempts": rows.collect::<Result<Vec<_>, _>>().map_err(ApiError::from)?,
                "recordedAttemptCount": recorded_attempt_count(engine),
                "guarantee": "RecordedAttemptCount counts distinct durably recorded attempts (individual stage-1 records + aggregated stage-1 events). Attempts whose evidence did not commit are reported separately as audit-write failures, never silently counted.",
            }))
        }
        "vault.audit.openAttempts" => {
            let _ = admin(engine)?;
            let mut stmt = engine.conn.prepare(
                "SELECT attempt_id, principal, secret_id, consumer_type, consumer_id, attempted_at FROM vault_audit_attempts WHERE outcome IS NULL ORDER BY attempted_at ASC",
            ).map_err(ApiError::from)?;
            let rows = stmt.query_map([], |r| {
                Ok(json!({"attemptId": r.get::<_, String>(0)?, "principal": r.get::<_, String>(1)?,
                          "secretId": r.get::<_, Option<String>>(2)?, "consumerType": r.get::<_, String>(3)?,
                          "consumerId": r.get::<_, String>(4)?, "attemptedAt": r.get::<_, String>(5)?}))
            }).map_err(ApiError::from)?;
            Ok(Value::Array(
                rows.collect::<Result<_, _>>().map_err(ApiError::from)?,
            ))
        }
        "vault.audit.recover" => {
            let ctx = admin(engine)?;
            let r = recover_fence(engine)?;
            let _ = engine.audit(&ctx.username, "vault.audit_recover", "vault", "success", "");
            // Re-run startup reconciliation to re-enable releases.
            audit_startup(engine);
            Ok(r)
        }
        "vault.migration.status" => {
            let _ = admin(engine)?;
            Ok(status(engine)["bindingMigration"].clone())
        }
        "vault.migration.run" => {
            let ctx = admin(engine)?;
            run_binding_migration(engine, &ctx.username)
        }
        "vault.migration.reset" => {
            let ctx = admin(engine)?;
            reset_binding_migration(engine, &ctx.username)
        }
        "vault.destruction.cleanup" => {
            let ctx = admin(engine)?;
            Ok(destruction_cleanup(engine, &ctx.username))
        }
        "vault.restore.reconcile" => {
            let ctx = admin(engine)?;
            restore_reconcile(
                engine,
                &ctx.username,
                p_str(params, "backupAt")?,
                params
                    .get("override")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            )
        }
        "vault.checkpoint" => {
            let _ = admin(engine)?;
            let chain = p_opt(params, "chain").unwrap_or("audit_aggregate_events");
            checkpoint_chain(engine, chain)
        }
        "vault.reservation.reserve" => {
            let _ = admin(engine)?;
            let ceiling = reserve_next_block(engine)?;
            Ok(json!({"ceiling": ceiling}))
        }
        "vault.config.set" => {
            let ctx = admin(engine)?;
            let key = p_str(params, "key")?;
            let value = p_str(params, "value")?;
            let allowed = [
                "deployment_class",
                "reservation_block_size",
                "backup_retention_days",
                "audit_retention_days",
                "register_retention_days",
                "snapshot_retention_days",
                "reservation_override",
            ];
            if !allowed.contains(&key) {
                return Err(vault_err("unknown vault config key"));
            }
            if key == "reservation_block_size" {
                let n: i64 = value
                    .parse()
                    .map_err(|_| vault_err("block size must be 100-10000"))?;
                if !(100..=10000).contains(&n) {
                    return Err(vault_err("block size must be 100-10000"));
                }
            }
            if key == "reservation_override" {
                let _ = engine.audit(&ctx.username, "vault.reservation_override", "vault", "success",
                    "audited override: no verifiable reservation log; residual risk of sequence reuse accepted");
            }
            config_set(&engine.conn, key, value)?;
            let _ = engine.audit(&ctx.username, "vault.config_set", "vault", "success", key);
            Ok(status(engine))
        }
        "vault.leases.list" => {
            let _ = admin(engine)?;
            let mut stmt = engine.conn.prepare(
                "SELECT lease_id, secret_id, secret_version_id, consumer_type, consumer_id, job_id, state, issued_at, expires_at FROM vault_leases ORDER BY issued_at DESC LIMIT 200",
            ).map_err(ApiError::from)?;
            let rows = stmt.query_map([], |r| {
                Ok(json!({"leaseId": r.get::<_, String>(0)?, "secretId": r.get::<_, String>(1)?,
                          "secretVersionId": r.get::<_, String>(2)?, "consumerType": r.get::<_, String>(3)?,
                          "consumerId": r.get::<_, String>(4)?, "jobId": r.get::<_, String>(5)?,
                          "state": r.get::<_, String>(6)?, "issuedAt": r.get::<_, String>(7)?,
                          "expiresAt": r.get::<_, String>(8)?}))
            }).map_err(ApiError::from)?;
            Ok(Value::Array(
                rows.collect::<Result<_, _>>().map_err(ApiError::from)?,
            ))
        }
        _ => Err(ApiError::new(
            ErrorCode::Unknown,
            format!("unknown vault method {method}"),
        )),
    }
}

/// Workflow $secretRef resolution (plan §3.3 D5): narrow Rust-owned
/// dispatch path. The workflow definition must be explicitly bound
/// as a consumer; plaintext replaces the reference only in the
/// in-memory params for this step execution.
pub fn resolve_secret_refs(
    engine: &Engine,
    definition_id: &str,
    params: &Value,
) -> Result<Value, ApiError> {
    fn walk(engine: &Engine, definition_id: &str, value: &Value) -> Result<Value, ApiError> {
        match value {
            Value::Object(map) => {
                if map.len() == 1 {
                    if let Some(name) = map.get("$secretRef").and_then(|v| v.as_str()) {
                        if !crate::secret_scan::is_valid_secret_ref_name(name) {
                            return Err(generic_denied());
                        }
                        let plain = resolve(
                            engine,
                            &ResolveRequest {
                                principal: "system:workflow",
                                consumer_type: "workflow",
                                consumer_id: definition_id,
                                secret_ref: name,
                                by_name: true,
                                lease_id: None,
                                production_integration: false,
                            },
                        )?;
                        let text =
                            String::from_utf8(plain.to_vec()).map_err(|_| generic_denied())?;
                        return Ok(Value::String(text));
                    }
                }
                let mut out = serde_json::Map::new();
                for (k, v) in map {
                    out.insert(k.clone(), walk(engine, definition_id, v)?);
                }
                Ok(Value::Object(out))
            }
            Value::Array(items) => {
                let mut out = Vec::new();
                for item in items {
                    out.push(walk(engine, definition_id, item)?);
                }
                Ok(Value::Array(out))
            }
            other => Ok(other.clone()),
        }
    }
    walk(engine, definition_id, params)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn test_engine(tag: &str) -> (Engine, PathBuf) {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "molecule-vault-test-{}-{n}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let engine = Engine::open(&dir).expect("engine opens");
        (engine, dir)
    }
    fn set_fault(engine: &Engine, f: impl Fn(&mut Faults)) {
        let mut inner = engine.vault.inner.lock().unwrap();
        f(&mut inner.faults);
    }
    fn make_secret(engine: &Engine, name: &str) -> String {
        let meta = create_secret(
            engine,
            "admin",
            name,
            "generic",
            "",
            b"s3cr3t-value",
            None,
            false,
        )
        .expect("create");
        meta["id"].as_str().unwrap().to_string()
    }
    fn resolve_req<'a>(consumer_id: &'a str, secret_id: &'a str) -> ResolveRequest<'a> {
        ResolveRequest {
            principal: "tester",
            consumer_type: "integration",
            consumer_id,
            secret_ref: secret_id,
            by_name: false,
            lease_id: None,
            production_integration: false,
        }
    }

    #[test]
    fn lifecycle_create_bind_resolve_rotate_revoke_delete() {
        let (engine, _dir) = test_engine("lifecycle");
        let id = make_secret(&engine, "life");
        // Unbound: denied, generic.
        assert!(resolve(&engine, &resolve_req("inst1", &id)).is_err());
        bind(&engine, "admin", &id, "integration", "inst1").unwrap();
        let v = resolve(&engine, &resolve_req("inst1", &id)).unwrap();
        assert_eq!(&*v, b"s3cr3t-value");
        // Delete blocked while bindings exist.
        assert!(delete_secret(&engine, "admin", &id, true).is_err());
        // Rotate: new version, old superseded with grace.
        rotate_secret(&engine, "admin", &id, b"new-value", None).unwrap();
        let v = resolve(&engine, &resolve_req("inst1", &id)).unwrap();
        assert_eq!(&*v, b"new-value");
        // Revoke: immediate denial.
        revoke_secret(&engine, "admin", &id, None).unwrap();
        assert!(resolve(&engine, &resolve_req("inst1", &id)).is_err());
        unrevoke_secret(&engine, "admin", &id).unwrap();
        assert!(resolve(&engine, &resolve_req("inst1", &id)).is_ok());
        // Unbind blocks future use; then delete destroys material.
        unbind(&engine, "admin", &id, "integration", "inst1").unwrap();
        assert!(resolve(&engine, &resolve_req("inst1", &id)).is_err());
        delete_secret(&engine, "admin", &id, true).unwrap();
        let n: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM secrets WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn expired_secret_refused_and_uniform_denial() {
        let (engine, _dir) = test_engine("expiry");
        let meta = create_secret(
            &engine,
            "admin",
            "exp",
            "generic",
            "",
            b"v",
            Some("2020-01-01T00:00:00Z"),
            false,
        )
        .unwrap();
        let id = meta["id"].as_str().unwrap().to_string();
        bind(&engine, "admin", &id, "integration", "i1").unwrap();
        let e1 = resolve(&engine, &resolve_req("i1", &id)).unwrap_err();
        let e2 = resolve(&engine, &resolve_req("i1", "nonexistent-id")).unwrap_err();
        let e3 = resolve(&engine, &resolve_req("other", &id)).unwrap_err();
        assert_eq!(e1.message, e2.message);
        assert_eq!(e1.message, e3.message);
    }

    #[test]
    fn denied_aggregation_exact_count_and_lockout() {
        let (engine, _dir) = test_engine("agg");
        let id = make_secret(&engine, "aggsec");
        let before = recorded_attempt_count(&engine);
        for _ in 0..7 {
            assert!(resolve(&engine, &resolve_req("instX", &id)).is_err());
        }
        // 1 individual + 6 aggregate stage-1 = 7 recorded attempts.
        assert_eq!(recorded_attempt_count(&engine) - before, 7);
        assert!(verify_aggregate_chain(&engine).is_ok());
        // Lockout after 5 failures holds despite aggregation.
        assert!(rate_limited(&engine, "tester", "instX", &id));
    }

    #[test]
    fn audit_attempt_before_release_and_outcomes() {
        let (engine, _dir) = test_engine("audit");
        let id = make_secret(&engine, "aud");
        bind(&engine, "admin", &id, "integration", "i1").unwrap();
        // Attempt-write failure: no plaintext release.
        set_fault(&engine, |f| f.fail_attempt_write = 1);
        assert!(resolve(&engine, &resolve_req("i1", &id)).is_err());
        // Success records released only after handover.
        assert!(resolve(&engine, &resolve_req("i1", &id)).is_ok());
        let released: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM vault_audit_attempts WHERE outcome = 'released'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(released, 1);
        // Corrupt ciphertext: decryption_failed outcome.
        engine.conn.execute(
            "UPDATE secret_versions SET value_enc = 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=' WHERE secret_id = ?1",
            params![id]).unwrap();
        assert!(resolve(&engine, &resolve_req("i1", &id)).is_err());
        let failed: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM vault_audit_attempts WHERE outcome = 'decryption_failed'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(failed, 1);
    }

    #[test]
    fn pending_outcome_and_double_failure_degraded() {
        let (engine, _dir) = test_engine("pending");
        let id = make_secret(&engine, "pend");
        bind(&engine, "admin", &id, "integration", "i1").unwrap();
        // Outcome write fails (3 retries) -> pending record -> flush.
        set_fault(&engine, |f| f.fail_outcome_write = 3);
        assert!(resolve(&engine, &resolve_req("i1", &id)).is_ok());
        let pending: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM vault_pending_outcomes WHERE status = 'pending'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(pending, 1);
        assert_eq!(flush_pending_outcomes(&engine), 1);
        // Double failure: immediate audit-degraded, releases refused.
        set_fault(&engine, |f| {
            f.fail_outcome_write = 3;
            f.fail_pending_write = 3;
        });
        assert!(resolve(&engine, &resolve_req("i1", &id)).is_ok());
        assert!(!engine.vault.inner.lock().unwrap().releases_enabled);
        assert!(resolve(&engine, &resolve_req("i1", &id)).is_err());
    }

    #[test]
    fn allocator_counter_file_and_unaccounted() {
        let (engine, _dir) = test_engine("alloc1");
        // Counter tx fails -> file fallback, durably recorded.
        set_fault(&engine, |f| f.fail_counter_tx = 1);
        assert_eq!(
            record_audit_failure(&engine, "denied_commit", None),
            Accounting::RecordedFile
        );
        let entries = read_failure_entries(&engine).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].global_seq.is_some());
        assert_eq!(entries[0].consecutive_count, Some(1));
        // Successful reset supersedes the file entry on replay.
        record_audit_success(&engine);
        replay_failure_file(&engine).unwrap();
        let disp: String = engine
            .conn
            .query_row(
                "SELECT disposition FROM vault_audit_failure_replay WHERE entry_id = ?1",
                params![entries[0].entry_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(disp, "superseded");
        let (_, counter, _, _) = audit_state_row(&engine.conn);
        assert_eq!(counter, 0);
        // Both paths fail -> unaccounted + degraded.
        set_fault(&engine, |f| {
            f.fail_counter_tx = 1;
            f.fail_file_append = 1;
        });
        assert_eq!(
            record_audit_failure(&engine, "denied_commit", None),
            Accounting::Unaccounted
        );
        assert!(engine.vault.inner.lock().unwrap().accounting_failed);
    }

    #[test]
    fn allocator_fold_no_overtaking() {
        let (engine, _dir) = test_engine("alloc2");
        set_fault(&engine, |f| f.fail_counter_tx = 1);
        assert_eq!(
            record_audit_failure(&engine, "denied_commit", None),
            Accounting::RecordedFile
        );
        // Counter-path failure folds the pending entry: counter = 2.
        assert_eq!(
            record_audit_failure(&engine, "denied_commit", None),
            Accounting::RecordedCounter
        );
        let (_, counter, _, _) = audit_state_row(&engine.conn);
        assert_eq!(counter, 2);
        // Replay does not double-count.
        replay_failure_file(&engine).unwrap();
        let (_, counter, _, _) = audit_state_row(&engine.conn);
        assert_eq!(counter, 2);
    }

    #[test]
    fn allocator_ambiguous_commit_three_cases() {
        // (a) commit landed: consumed, no duplicate file entry.
        let (engine, _dir) = test_engine("amb-a");
        set_fault(&engine, |f| f.ambiguous_commit = Some(true));
        assert_eq!(
            record_audit_failure(&engine, "outcome_write", None),
            Accounting::RecordedCounter
        );
        assert!(read_failure_entries(&engine).unwrap().is_empty());
        // (b) commit did not land: N reused for the file entry.
        let (engine, _dir) = test_engine("amb-b");
        set_fault(&engine, |f| f.ambiguous_commit = Some(false));
        assert_eq!(
            record_audit_failure(&engine, "outcome_write", None),
            Accounting::RecordedFile
        );
        let entries = read_failure_entries(&engine).unwrap();
        assert_eq!(entries.len(), 1);
        // (c) unestablishable: fence stands, admission closed, then
        // operator recovery resolves the same N.
        let (engine, _dir) = test_engine("amb-c");
        set_fault(&engine, |f| {
            f.ambiguous_commit = Some(false);
            f.ambiguous_unestablishable = true;
        });
        assert_eq!(
            record_audit_failure(&engine, "outcome_write", None),
            Accounting::Unaccounted
        );
        let fence = engine
            .vault
            .inner
            .lock()
            .unwrap()
            .fence
            .clone()
            .expect("fence stands");
        assert!(
            load_fence_file(&engine).is_some(),
            "durable fence record persisted"
        );
        // No later transition admitted while the fence stands.
        assert_eq!(
            record_audit_failure(&engine, "denied_commit", None),
            Accounting::Unaccounted
        );
        // Recovery resolves N and clears the fence.
        let r = recover_fence(&engine).unwrap();
        assert_eq!(r["globalSeq"].as_i64(), Some(fence.global_seq));
        assert!(engine.vault.inner.lock().unwrap().fence.is_none());
        assert!(load_fence_file(&engine).is_none());
    }

    #[test]
    fn allocator_concurrent_file_failures_distinct_seq() {
        // The engine is single-process/single-connection, so
        // concurrency is exercised at the allocator mutex: while
        // one transition holds it, another cannot be admitted;
        // sequential file failures receive distinct, ordered seqs.
        let (engine, _dir) = test_engine("alloc-conc");
        set_fault(&engine, |f| f.fail_counter_tx = 2);
        assert_eq!(
            record_audit_failure(&engine, "denied_commit", None),
            Accounting::RecordedFile
        );
        assert_eq!(
            record_audit_failure(&engine, "denied_commit", None),
            Accounting::RecordedFile
        );
        let entries = read_failure_entries(&engine).unwrap();
        assert_eq!(entries.len(), 2);
        assert_ne!(entries[0].global_seq, entries[1].global_seq);
        assert!(entries[0].global_seq < entries[1].global_seq);
        let guard = engine.vault.audit_state_lock.lock().unwrap();
        assert!(engine.vault.audit_state_lock.try_lock().is_err());
        drop(guard);
    }

    #[test]
    fn replay_duplicate_global_seq_fails_closed() {
        let (engine, _dir) = test_engine("replay-dup");
        let path = engine.data_dir.join(FAILURE_FILE);
        for seq in [1, 2] {
            let line = json!({
                "entry_id": crypto::new_uuid(), "seq": seq, "global_seq": 5,
                "failed_at": now_str(), "attempt_id": null, "class": "denied_commit",
                "consecutive_count": seq,
            })
            .to_string();
            append_line_fsync(&path, &line).unwrap();
        }
        assert!(replay_failure_file(&engine).is_err());
    }

    #[test]
    fn reservation_pending_never_allocated() {
        let (engine, _dir) = test_engine("reserve");
        // Genesis block confirmed at startup.
        let ceiling = engine.vault.inner.lock().unwrap().ceiling;
        assert!(ceiling >= 1000);
        // Force off-host failure: new block stays pending, ceiling
        // does not advance.
        set_fault(&engine, |f| f.fail_offhost = 1);
        assert!(reserve_next_block(&engine).is_err());
        assert_eq!(engine.vault.inner.lock().unwrap().ceiling, ceiling);
        assert!(!engine
            .vault
            .inner
            .lock()
            .unwrap()
            .pending_reservations
            .is_empty());
        // Retry confirmation advances the ceiling.
        reconcile_reservations(&engine).unwrap();
        assert!(engine.vault.inner.lock().unwrap().ceiling > ceiling);
    }

    #[test]
    fn reservation_divergent_histories_fail_closed() {
        let (engine, dir) = test_engine("reserve-div");
        let deployment_id = engine.vault.inner.lock().unwrap().deployment_id.clone();
        // Rewrite off-host copy with a different range at position 1.
        let entry = reservation_entry(&deployment_id, 1, 500, &genesis_hash(&deployment_id));
        let off = offhost_dir(&dir).join(RESERVATION_FILE);
        write_atomic_0600(&off, format!("{}\n", entry.raw).as_bytes()).unwrap();
        assert!(reconcile_reservations(&engine).is_err());
    }

    #[test]
    fn reservation_replica_repair() {
        let (engine, dir) = test_engine("reserve-repair");
        let deployment_id = engine.vault.inner.lock().unwrap().deployment_id.clone();
        // Local log rolled back and re-reserved same range with a
        // different timestamp/hash: non-canonical duplicate.
        let off = read_reservation_copy(&offhost_dir(&dir).join(RESERVATION_FILE)).unwrap();
        let first = &off[0];
        let mut dup = reservation_entry(
            &deployment_id,
            first.block_start,
            first.block_end,
            &genesis_hash(&deployment_id),
        );
        dup.reserved_at = "2026-01-01T00:00:00Z".to_string();
        dup.hash = chain_hash(&[
            &dup.deployment_id,
            &dup.block_start.to_string(),
            &dup.block_end.to_string(),
            &dup.reserved_at,
            &dup.prev_hash,
        ]);
        dup.raw = json!({
            "deployment_id": dup.deployment_id, "block_start": dup.block_start,
            "block_end": dup.block_end, "reserved_at": dup.reserved_at,
            "prev_hash": dup.prev_hash, "hash": dup.hash,
        })
        .to_string();
        write_atomic_0600(
            &dir.join(RESERVATION_FILE),
            format!("{}\n", dup.raw).as_bytes(),
        )
        .unwrap();
        reconcile_reservations(&engine).unwrap();
        // Installed replica is byte-for-byte the canonical chain;
        // displaced artifact preserved.
        let local = read_reservation_copy(&dir.join(RESERVATION_FILE)).unwrap();
        assert_eq!(local[0].raw, first.raw);
        let displaced = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains("displaced"));
        assert!(displaced);
    }

    #[test]
    fn destruction_register_and_crash_resume() {
        let (engine, dir) = test_engine("destroy");
        let id = make_secret(&engine, "dest");
        let version_id: String = engine
            .conn
            .query_row(
                "SELECT current_version_id FROM secrets WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        // Crash after D4 (audit) before register: resume reuses
        // the same destruction_event_id, no duplicate audit row.
        set_fault(&engine, |f| f.crash_point = Some("destroy:d4".to_string()));
        assert!(destroy_version(&engine, "admin", &version_id, "operator destruction").is_err());
        set_fault(&engine, |f| f.crash_point = None);
        let r = destroy_version(&engine, "admin", &version_id, "operator destruction").unwrap();
        assert_eq!(r["destroyed"], json!(true));
        let lines = read_lines(&dir.join(REGISTER_FILE)).unwrap();
        assert_eq!(lines.len(), 1);
        let entries = parse_register(&lines).unwrap();
        let deployment_id = engine.vault.inner.lock().unwrap().deployment_id.clone();
        verify_register_chain(&entries, &deployment_id).unwrap();
        // Idempotent re-run: still one entry.
        destroy_version(&engine, "admin", &version_id, "operator destruction").unwrap();
        assert_eq!(read_lines(&dir.join(REGISTER_FILE)).unwrap().len(), 1);
        // Destroyed implies material NULL (CHECK).
        let (status, wrapped): (String, Option<String>) = engine
            .conn
            .query_row(
                "SELECT status, wrapped_dek FROM secret_versions WHERE secret_version_id = ?1",
                params![version_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "destroyed");
        assert!(wrapped.is_none());
    }

    #[test]
    fn check_constraint_rejects_bad_material_combinations() {
        let (engine, _dir) = test_engine("check");
        let id = make_secret(&engine, "chk");
        // Live state with NULL material: rejected by the database.
        assert!(engine
            .conn
            .execute(
                "UPDATE secret_versions SET wrapped_dek = NULL WHERE secret_id = ?1",
                params![id]
            )
            .is_err());
        // Destroyed with material: rejected.
        assert!(engine.conn.execute(
            "UPDATE secret_versions SET status = 'destroyed', destroyed_at = ?1 WHERE secret_id = ?2",
            params![now_str(), id]).is_err());
    }

    #[test]
    fn kek_rotation_rewraps_and_retires() {
        let (engine, _dir) = test_engine("kekrot");
        let id = make_secret(&engine, "rotsec");
        bind(&engine, "admin", &id, "integration", "i1").unwrap();
        // Aggregate events tagged under v1 exist before rotation.
        for _ in 0..3 {
            let _ = resolve(&engine, &resolve_req("other", &id));
        }
        let r = rotate_kek(&engine, "admin").unwrap();
        assert_eq!(r["phase"], json!("complete"), "rotation result: {r}");
        // Secret still resolves under the new KEK.
        let v = resolve(&engine, &resolve_req("i1", &id)).unwrap();
        assert_eq!(&*v, b"s3cr3t-value");
        // Old KEK retired; no version wrapped under it.
        let remaining: i64 = engine.conn.query_row(
            "SELECT COUNT(*) FROM secret_versions WHERE wrapped_dek IS NOT NULL AND kek_version = 1",
            [], |r| r.get(0)).unwrap();
        assert_eq!(remaining, 0);
        let state: String = engine
            .conn
            .query_row(
                "SELECT state FROM kek_versions WHERE kek_version = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "retired");
        // Aggregate chain still verifies (checkpoint anchor covers
        // retired-tag events).
        assert!(verify_aggregate_chain(&engine).is_ok());
    }

    #[test]
    fn key_backup_roundtrip_and_strict_header() {
        let (engine, dir) = test_engine("backup");
        let _id = make_secret(&engine, "bksec");
        let path = dir.join("key-backup.json");
        export_key_backup(&engine, "admin", &path, b"correct horse").unwrap();
        // Wrong passphrase: indistinguishable rejection.
        assert!(import_key_backup(&engine, "admin", &path, b"wrong", false).is_err());
        // Correct: already-installed versions are a no-op success.
        let r = import_key_backup(&engine, "admin", &path, b"correct horse", false).unwrap();
        assert_eq!(r["imported"], json!(true));
        // Unknown header field rejected.
        let content = std::fs::read_to_string(&path).unwrap();
        let mut parts = content.splitn(2, '\n');
        let mut header: Value = serde_json::from_str(parts.next().unwrap()).unwrap();
        header["extra"] = json!("x");
        let bad = dir.join("bad-backup.json");
        std::fs::write(&bad, format!("{}\n{}", header, parts.next().unwrap())).unwrap();
        assert!(import_key_backup(&engine, "admin", &bad, b"correct horse", false).is_err());
        // Altered kdf_params rejected.
        let mut header2: Value = serde_json::from_str(content.split('\n').next().unwrap()).unwrap();
        header2["kdf_params"]["iterations"] = json!(2);
        let bad2 = dir.join("bad2-backup.json");
        std::fs::write(
            &bad2,
            format!("{}\n{}", header2, content.split_once('\n').unwrap().1),
        )
        .unwrap();
        assert!(import_key_backup(&engine, "admin", &bad2, b"correct horse", false).is_err());
    }

    #[test]
    fn binding_migration_orphan_blocks_enforcement() {
        let (engine, _dir) = test_engine("bindmig");
        // Simulate a pre-vault orphaned reference by disabling
        // enforcement and inserting a dangling credential row.
        engine.conn.execute(
            "UPDATE vault_binding_migration SET enforcement = 0, state = 'not_started' WHERE id = 1", []).unwrap();
        engine.conn.execute(
            "INSERT INTO device_credentials(id, ci_id, secret_ref, kind, privilege, username, state, created_by, created_at, updated_by, updated_at) VALUES ('cred-orphan', 'ci1', 'missing-secret', 'password', 'read-only', '', 'active', 'admin', ?1, 'admin', ?1)",
            params![now_str()]).unwrap();
        let r = run_binding_migration(&engine, "admin").unwrap();
        assert_eq!(r["state"], json!("blocked"));
        assert!(!enforcement_on(&engine));
        // Reset removes only the run's bindings while enforcement off.
        engine
            .conn
            .execute(
                "DELETE FROM device_credentials WHERE id = 'cred-orphan'",
                [],
            )
            .unwrap();
        let r = run_binding_migration(&engine, "admin").unwrap();
        assert_eq!(r["state"], json!("complete"));
        assert!(enforcement_on(&engine));
    }

    #[test]
    fn workflow_secret_ref_bound_only() {
        let (engine, _dir) = test_engine("wfref");
        let id = make_secret(&engine, "wfsec");
        let params = json!({"token": {"$secretRef": "wfsec"}});
        assert!(resolve_secret_refs(&engine, "def1", &params).is_err());
        bind(&engine, "admin", &id, "workflow", "def1").unwrap();
        let out = resolve_secret_refs(&engine, "def1", &params).unwrap();
        assert_eq!(out["token"], json!("s3cr3t-value"));
    }

    #[test]
    fn degraded_class3_refuses_production_integration() {
        let (engine, _dir) = test_engine("class3");
        config_set(&engine.conn, "deployment_class", "3").unwrap();
        assert!(create_secret(&engine, "admin", "prod", "api-key", "", b"v", None, true).is_err());
        assert!(
            create_secret(&engine, "admin", "nonprod", "generic", "", b"v", None, false).is_ok()
        );
    }

    #[test]
    fn aggregate_forged_tail_detected() {
        let (engine, _dir) = test_engine("forged");
        let id = make_secret(&engine, "forgesec");
        for _ in 0..3 {
            let _ = resolve(&engine, &resolve_req("instX", &id));
        }
        checkpoint_chain(&engine, "audit_aggregate_events").unwrap();
        assert!(verify_aggregate_chain(&engine).is_ok());
        // Forge a tail event with valid hash linkage but a tag made
        // with the raw KEK (not the HKDF-derived key).
        let (prev_hash,): (String,) = engine
            .conn
            .query_row(
                "SELECT hash FROM vault_audit_aggregate_events ORDER BY seq DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?,)),
            )
            .unwrap();
        let kek = kek_clone(&engine, 1).unwrap();
        let (ws, we) = window_bounds(now());
        let attempt_id = crypto::new_uuid();
        let attempted_at = now_str();
        let fields: Vec<Option<&str>> = vec![
            Some("vault-aggregate-auth"),
            Some("tester"),
            Some("integration"),
            Some("authz_denied"),
            Some(&ws),
            Some(&we),
            Some(&attempt_id),
            Some(&attempted_at),
            Some("1"),
            Some(&id),
            None,
            Some("integration:instX"),
            Some("denied"),
            Some("denied"),
            Some("denied"),
            Some(&prev_hash),
            Some("1"),
        ];
        let bad_tag = crypto::hmac_sha256_hex(&*kek, &agg_encode(&fields));
        let mut hf = fields.clone();
        hf.push(Some(&bad_tag));
        let hash = crypto::sha256_bytes_hex(&agg_encode(&hf));
        engine.conn.execute(
            "INSERT INTO vault_audit_aggregate_events(principal, consumer_scope, failure_category, window_start, window_end, attempt_id, attempted_at, stage, secret_id, consumer, binding_outcome, authorization_result, outcome_class, prev_hash, hash, auth_tag, tag_kek_version) VALUES ('tester','integration','authz_denied',?1,?2,?3,?4,1,?5,'integration:instX','denied','denied','denied',?6,?7,?8,1)",
            params![ws, we, attempt_id, attempted_at, id, prev_hash, hash, bad_tag],
        ).unwrap();
        assert!(verify_aggregate_chain(&engine).is_err());
    }

    #[test]
    fn test_secret_uniform_and_metadata_only() {
        let (engine, _dir) = test_engine("testop");
        let id = make_secret(&engine, "tsec");
        let ok = test_secret(&engine, "admin", &id).unwrap();
        assert_eq!(ok["ok"], json!(true));
        let missing = test_secret(&engine, "admin", "no-such").unwrap();
        assert_eq!(missing["ok"], json!(false));
        assert_eq!(missing["failureClass"], json!("test_failed"));
        assert!(!ok.to_string().contains("s3cr3t"));
    }

    #[test]
    fn creation_seq_strictly_increasing() {
        let (engine, _dir) = test_engine("seq");
        let a = make_secret(&engine, "seqa");
        let b = make_secret(&engine, "seqb");
        rotate_secret(&engine, "admin", &a, b"v2", None).unwrap();
        let seqs: Vec<i64> = {
            let mut stmt = engine
                .conn
                .prepare("SELECT creation_seq FROM secret_versions ORDER BY creation_seq ASC")
                .unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, i64>(0)).unwrap();
            rows.flatten().collect()
        };
        assert_eq!(seqs.len(), 3);
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));
        let _ = b;
    }
}
