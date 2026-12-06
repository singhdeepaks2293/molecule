//! Integration tests for the self-update feature (GitHub issue
//! #35) over the real stdio NDJSON JSON-RPC transport. Each test
//! spawns a fresh engine binary with its own temporary data
//! directory. Covers: `update.check` (light availability check +
//! non-canonical remote rejection), `update.prepare` (fetch +
//! verify + classify + manifest, with the operation row recorded
//! and failed attempts left auditable), `update.status`,
//! `update.set_stage` (state-machine enforcement),
//! `update.begin_maintenance` (maintenance mode + the
//! `workflow.start` refusal), `update.handover` (drain + W4 lease
//! release), `update.health` (layered report),
//! `update.rollback_decision` (schema-aware decision), and
//! `update.record_outcome` (terminal outcome + exit maintenance
//! mode). Admin-only enforcement and the per-launch maintenance
//! token path (as the supervisor uses it) are both exercised.
//!
//! The fetch flow is tested offline: the engine is spawned with
//! the test-only `MOLECULE_TEST_UPDATE_REMOTE` override pointing at
//! a local bare git repo (the same pattern as
//! `MOLECULE_TEST_CRASH_POINT`), so `update.prepare` runs end to
//! end without the network. The production default (unset) is the
//! canonical GitHub remote, and the override is never set by the
//! supervisor.

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fresh_token() -> [u8; 32] {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let mut t = [0xA5u8; 32];
    t[0..8].copy_from_slice(&n.to_le_bytes());
    t
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

struct Rpc {
    child: Option<Child>,
    stdin: Option<std::process::ChildStdin>,
    reader: Option<BufReader<std::process::ChildStdout>>,
    next_id: u64,
    dir: std::path::PathBuf,
    token: Option<[u8; 32]>,
    /// Test-only override for the canonical update remote
    /// (`MOLECULE_TEST_UPDATE_REMOTE`), set on the engine.
    update_remote: Option<String>,
    /// Whether the engine is spawned with the per-launch token.
    with_token: bool,
}

impl Rpc {
    fn new() -> Self {
        Self::new_inner(None, false)
    }

    fn with_update_remote(remote: &str) -> Self {
        Self::new_inner(Some(remote.to_string()), false)
    }

    fn with_token_and_update_remote(remote: &str) -> Self {
        Self::new_inner(Some(remote.to_string()), true)
    }

    fn new_inner(update_remote: Option<String>, with_token: bool) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-update-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut rpc = Rpc {
            child: None,
            stdin: None,
            reader: None,
            next_id: 1,
            dir,
            token: None,
            update_remote,
            with_token,
        };
        rpc.spawn();
        rpc
    }

    fn spawn(&mut self) {
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut cmd = Command::new(bin);
        cmd.env("MOLECULE_DATA_DIR", &self.dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(remote) = &self.update_remote {
            cmd.env("MOLECULE_TEST_UPDATE_REMOTE", remote);
        }
        if self.with_token {
            let token = fresh_token();
            // Pipe for the token (as in workflow_w6_tests.rs):
            // parent writes 32 bytes and closes the write end; the
            // read end is dup'd onto fd 3 in the child. The pipe is
            // O_CLOEXEC so the token cannot leak into a sibling
            // engine spawned concurrently by another test.
            let mut fds = [0i32; 2];
            let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
            assert_eq!(rc, 0, "pipe2() for the maintenance token failed");
            let (read_fd, write_fd) = (fds[0], fds[1]);
            let mut written = 0usize;
            while written < 32 {
                let n = unsafe {
                    libc::write(
                        write_fd,
                        token[written..].as_ptr() as *const libc::c_void,
                        (32 - written) as libc::size_t,
                    )
                };
                assert!(n > 0, "writing the maintenance token to the pipe failed");
                written += n as usize;
            }
            unsafe { libc::close(write_fd) };
            unsafe {
                cmd.pre_exec(move || {
                    if libc::dup2(read_fd, 3) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if read_fd != 3 {
                        libc::close(read_fd);
                    }
                    if libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            self.token = Some(token);
            let mut child = cmd.spawn().expect("spawn molecule-engine");
            // The parent no longer needs the read end (the child
            // has it as fd 3 now).
            unsafe { libc::close(read_fd) };
            let stdin = child.stdin.take().unwrap();
            let stdout = child.stdout.take().unwrap();
            self.stdin = Some(stdin);
            self.reader = Some(BufReader::new(stdout));
            self.child = Some(child);
            return;
        }
        let mut child = cmd.spawn().expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        self.stdin = Some(stdin);
        self.reader = Some(BufReader::new(stdout));
        self.child = Some(child);
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stdin = None;
        self.reader = None;
        self.token = None;
    }

    fn token_hex(&self) -> String {
        hex_lower(self.token.as_ref().expect("spawned without fd 3"))
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        let stdin = self.stdin.as_mut().expect("engine stdin");
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        let mut out = String::new();
        self.reader
            .as_mut()
            .expect("engine stdout")
            .read_line(&mut out)
            .unwrap();
        assert!(!out.is_empty(), "engine closed stdout unexpectedly");
        let resp: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], id);
        resp["result"].clone()
    }

    fn api(&mut self, method: &str, params: Value) -> Result<Value, (String, String)> {
        let result = self.call(method, params);
        if result["ok"] == true {
            Ok(result["data"].clone())
        } else {
            Err((
                result["error"]["code"].as_str().unwrap_or("?").to_string(),
                result["error"]["message"]
                    .as_str()
                    .unwrap_or("?")
                    .to_string(),
            ))
        }
    }

    fn ok(&mut self, method: &str, params: Value) -> Value {
        self.api(method, params)
            .unwrap_or_else(|e| panic!("{method} expected ok, got error {}: {}", e.0, e.1))
    }

    fn err(&mut self, method: &str, params: Value) -> (String, String) {
        match self.api(method, params) {
            Ok(v) => panic!("{method} expected error, got ok: {v}"),
            Err(e) => e,
        }
    }

    fn first_admin(&mut self) -> String {
        self.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
        );
        let login = self.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        );
        login["sessionId"].as_str().unwrap().to_string()
    }

    fn db(&self) -> Connection {
        let path = self.dir.join("molecule.db");
        let conn = Connection::open(path).unwrap();
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        conn
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------
// Git helpers (test repos, offline)
// ---------------------------------------------------------------------------

fn git(repo: &std::path::Path, args: &[&str]) -> String {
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

fn temp_dir(prefix: &str) -> std::path::PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!(
        "molecule-update-{prefix}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A source repo with one commit (package.json v0.1.0 + README).
fn init_src_repo() -> std::path::PathBuf {
    let d = temp_dir("src");
    git(&d, &["init", "-b", "main"]);
    git(&d, &["config", "user.email", "test@example.com"]);
    git(&d, &["config", "user.name", "Update Test"]);
    std::fs::write(
        d.join("package.json"),
        "{\"name\":\"molecule\",\"version\":\"0.1.0\"}",
    )
    .unwrap();
    std::fs::write(d.join("README.md"), "# Molecule\n").unwrap();
    git(&d, &["add", "."]);
    git(&d, &["commit", "-m", "initial"]);
    d
}

/// A bare `origin` + a working clone of it. Returns
/// `(src, bare, clone)`: `src` is the repo that pushes to the bare
/// origin (so the origin can be advanced), `clone` is the working
/// checkout the engine's `update.*` calls point at (its `origin`
/// is the bare repo).
fn make_origin_and_clone() -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let src = init_src_repo();
    let bare = temp_dir("bare").join("origin.git");
    git(
        &src,
        &[
            "clone",
            "--bare",
            src.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    git(&src, &["remote", "add", "origin", bare.to_str().unwrap()]);
    let clone = temp_dir("clone").join("work");
    git(
        &src,
        &["clone", bare.to_str().unwrap(), clone.to_str().unwrap()],
    );
    git(&clone, &["config", "user.email", "test@example.com"]);
    git(&clone, &["config", "user.name", "Update Test"]);
    (src, bare, clone)
}

/// Advance the bare origin by one commit (an engine file + README
/// change, so the candidate's classification is engine + docs).
fn advance_origin(src: &std::path::Path, bare: &std::path::Path) {
    let _ = bare;
    let _ = std::fs::create_dir_all(src.join("rust").join("src"));
    std::fs::write(
        src.join("rust").join("src").join("engine.rs"),
        "pub fn x() {}\n",
    )
    .unwrap();
    std::fs::write(src.join("README.md"), "# Molecule\n\nUpdated.\n").unwrap();
    git(src, &["add", "."]);
    git(src, &["commit", "-m", "advance: engine + docs"]);
    git(src, &["push", "origin", "main"]);
}

fn create_def(rpc: &mut Rpc, admin: &str, id: &str) {
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": id,
            "name": format!("Update test definition {id}"),
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [{"key": "n", "type": "notification.send", "params": {"to": ["op1"], "title": "t", "body": "b"}}],
        }),
    );
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn update_status_no_operation_returns_null() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    let out = rpc.ok("update.status", json!({"sessionId": admin}));
    assert_eq!(out["operation"], Value::Null);
}

#[test]
fn update_requires_admin() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    // No session and no maintenance token: the engine's normal
    // "no session" error (the caller is unauthenticated, not
    // merely unprivileged).
    let (code, _) = rpc.err("update.check", json!({}));
    assert_eq!(code, "SESSION_EXPIRED");
    // A non-admin user (operator role) is refused.
    rpc.ok(
        "users.create",
        json!({"sessionId": admin, "username": "op1", "password": "correct-horse-battery", "displayName": "op1", "roles": ["Network Engineer-Operator"]}),
    );
    let op = rpc.ok(
        "auth.login",
        json!({"username": "op1", "password": "correct-horse-battery"}),
    )["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, _) = rpc.err("update.check", json!({"sessionId": op}));
    assert_eq!(code, "PERMISSION_DENIED");
}

#[test]
fn update_check_rejects_non_canonical_remote() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    // A repo whose origin is a fork (not the canonical remote).
    let repo = init_src_repo();
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/other/fork.git",
        ],
    );
    let out = rpc.ok(
        "update.check",
        json!({"sessionId": admin, "repoDir": repo.to_str().unwrap()}),
    );
    // A remote that cannot be used is a `{checked: false}` answer,
    // not an error — the UI shows "couldn't check".
    assert_eq!(out["checked"], false);
    assert_eq!(out["available"], false);
    assert!(out["reason"].as_str().unwrap().contains("non-canonical"));
    let _ = std::fs::remove_dir_all(&repo);
}

#[test]
fn update_prepare_rejects_non_canonical_remote_and_records_failed_operation() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    let repo = init_src_repo();
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/other/fork.git",
        ],
    );
    let (code, _) = rpc.err(
        "update.prepare",
        json!({"sessionId": admin, "repoDir": repo.to_str().unwrap()}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // The attempt is durable: the operation row is left in
    // `failed` with the reason, never silent.
    let out = rpc.ok("update.status", json!({"sessionId": admin}));
    let op = &out["operation"];
    assert_eq!(op["state"], "failed");
    assert!(op["failureReason"]
        .as_str()
        .unwrap()
        .contains("non-canonical"));
    let _ = std::fs::remove_dir_all(&repo);
}

#[test]
fn update_check_with_maintenance_token() {
    let (src, bare, clone) = make_origin_and_clone();
    let mut rpc = Rpc::with_token_and_update_remote(bare.to_str().unwrap());
    // The supervisor's path: the per-launch token, no session.
    let out = rpc.ok(
        "update.check",
        json!({"maintenanceToken": rpc.token_hex(), "repoDir": clone.to_str().unwrap()}),
    );
    // No update yet (clone is at origin's HEAD).
    assert_eq!(out["checked"], true);
    assert_eq!(out["available"], false);
    // A wrong token is refused.
    let (code, _) = rpc.err(
        "update.check",
        json!({"maintenanceToken": "00".repeat(32), "repoDir": clone.to_str().unwrap()}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&bare);
    let _ = std::fs::remove_dir_all(clone.parent().unwrap());
}

#[test]
fn update_prepare_full_lifecycle_with_local_origin() {
    let (src, bare, clone) = make_origin_and_clone();
    advance_origin(&src, &bare);
    let mut rpc = Rpc::with_update_remote(bare.to_str().unwrap());
    let admin = rpc.first_admin();
    let repo_dir = clone.to_str().unwrap().to_string();

    // check: an update is available.
    let check = rpc.ok(
        "update.check",
        json!({"sessionId": admin, "repoDir": repo_dir}),
    );
    assert_eq!(check["checked"], true);
    assert_eq!(check["available"], true);
    let candidate = check["candidateCommit"].as_str().unwrap().to_string();

    // prepare: fetch + verify + classify + manifest. The operation
    // is left in `verifying` (the supervisor builds next).
    let prepared = rpc.ok(
        "update.prepare",
        json!({"sessionId": admin, "repoDir": repo_dir}),
    );
    assert_eq!(prepared["available"], true);
    let op = &prepared["operation"];
    assert_eq!(op["state"], "verifying");
    assert_eq!(op["candidateCommit"], candidate);
    let manifest = &prepared["manifest"];
    assert_eq!(manifest["commit"], candidate);
    assert_eq!(manifest["version"], "0.1.0");
    assert_eq!(manifest["engineRestart"], true);
    assert_eq!(manifest["migrationRequired"], false);
    assert!(manifest["components"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "engine"));
    let operation_id = op["operationId"].as_str().unwrap().to_string();

    // set_stage: no skipping (verifying -> maintenance is refused).
    let (code, _) = rpc.err(
        "update.set_stage",
        json!({"sessionId": admin, "operationId": operation_id, "stage": "maintenance"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // begin_maintenance also refuses until the operation is in
    // `preflight`.
    let (code, _) = rpc.err(
        "update.begin_maintenance",
        json!({"sessionId": admin, "operationId": operation_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");

    // Walk the lifecycle: building -> preflight.
    let out = rpc.ok(
        "update.set_stage",
        json!({"sessionId": admin, "operationId": operation_id, "stage": "building", "result": {"ok": true}}),
    );
    assert_eq!(out["operation"]["state"], "building");
    let out = rpc.ok(
        "update.set_stage",
        json!({"sessionId": admin, "operationId": operation_id, "stage": "preflight", "result": {"ok": true}}),
    );
    assert_eq!(out["operation"]["state"], "preflight");

    // begin_maintenance: the engine enters maintenance mode.
    let out = rpc.ok(
        "update.begin_maintenance",
        json!({"sessionId": admin, "operationId": operation_id}),
    );
    assert_eq!(out["operation"]["state"], "maintenance");
    assert_eq!(out["maintenance"], true);

    // health (before handover, while the engine still owns the DB):
    // all layers pass on the old engine.
    let health = rpc.ok(
        "update.health",
        json!({"sessionId": admin, "operationId": operation_id}),
    );
    assert_eq!(health["passed"], true);
    let layers: Vec<&str> = health["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap())
        .collect();
    for name in [
        "process",
        "protocol",
        "version",
        "db",
        "ownership",
        "recovery",
        "application",
    ] {
        assert!(layers.contains(&name), "health layer '{name}' missing");
    }

    // handover: nothing is running, so the drain is clean and the
    // W4 lease is released.
    let handover = rpc.ok(
        "update.handover",
        json!({"sessionId": admin, "operationId": operation_id}),
    );
    assert_eq!(handover["released"], true);
    assert_eq!(handover["runningNodes"], 0);

    // record_outcome: cancel (the candidate is not promoted in
    // this test — the supervisor's restart is a live-host flow).
    // The operation is terminal and maintenance mode exits.
    let out = rpc.ok(
        "update.record_outcome",
        json!({"sessionId": admin, "operationId": operation_id, "outcome": "cancelled"}),
    );
    assert_eq!(out["operation"]["state"], "cancelled");
    // No transition out of a terminal state.
    let (code, _) = rpc.err(
        "update.set_stage",
        json!({"sessionId": admin, "operationId": operation_id, "stage": "building"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // The operation row is durable in the DB.
    let db = rpc.db();
    let state: String = db
        .query_row(
            "SELECT state FROM update_operations WHERE operation_id = ?1",
            params![operation_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "cancelled");
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&bare);
    let _ = std::fs::remove_dir_all(clone.parent().unwrap());
}

#[test]
fn update_maintenance_mode_refuses_workflow_start() {
    let (src, bare, clone) = make_origin_and_clone();
    advance_origin(&src, &bare);
    let mut rpc = Rpc::with_update_remote(bare.to_str().unwrap());
    let admin = rpc.first_admin();
    let repo_dir = clone.to_str().unwrap().to_string();
    create_def(&mut rpc, &admin, "update-test-def");

    // Prepare + walk to maintenance.
    let prepared = rpc.ok(
        "update.prepare",
        json!({"sessionId": admin, "repoDir": repo_dir}),
    );
    let operation_id = prepared["operation"]["operationId"]
        .as_str()
        .unwrap()
        .to_string();
    rpc.ok(
        "update.set_stage",
        json!({"sessionId": admin, "operationId": operation_id, "stage": "building"}),
    );
    rpc.ok(
        "update.set_stage",
        json!({"sessionId": admin, "operationId": operation_id, "stage": "preflight"}),
    );
    rpc.ok(
        "update.begin_maintenance",
        json!({"sessionId": admin, "operationId": operation_id}),
    );
    // NEW workflow executions are refused while in maintenance
    // mode (the update must drain cleanly).
    let (code, _) = rpc.err(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "update-test-def", "input": {}}),
    );
    assert_eq!(code, "MAINTENANCE_MODE");
    // Cancel the update: maintenance mode exits and new starts
    // work again.
    rpc.ok(
        "update.record_outcome",
        json!({"sessionId": admin, "operationId": operation_id, "outcome": "cancelled"}),
    );
    let started = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "update-test-def", "input": {}}),
    );
    // The start succeeded (the notification step completes
    // immediately, so the instance is already `completed` — the
    // point is the start was accepted, not refused).
    assert!(started["id"].as_str().is_some());
    let _ = std::fs::remove_dir_all(&src);
    let _ = std::fs::remove_dir_all(&bare);
    let _ = std::fs::remove_dir_all(clone.parent().unwrap());
}

#[test]
fn update_rollback_decision_rpc() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    // Incompatible schema + verified backup -> restore the backup
    // then restart the previous release.
    let out = rpc.ok(
        "update.rollback_decision",
        json!({"sessionId": admin, "candidateSchema": 27, "maxRollbackSchema": 26, "candidateAcceptedWrites": false, "migrationFailed": false, "verifiedBackupAvailable": true}),
    );
    assert_eq!(out["decision"], "restore_backup_then_restart_previous");
    // The candidate accepted real writes -> recovery, never a
    // backup restore (a backup is NOT a general rollback).
    let out = rpc.ok(
        "update.rollback_decision",
        json!({"sessionId": admin, "candidateSchema": 27, "maxRollbackSchema": 26, "candidateAcceptedWrites": true, "migrationFailed": false, "verifiedBackupAvailable": true}),
    );
    assert_eq!(out["decision"], "recovery");
    // Compatible schema -> just restart the previous release.
    let out = rpc.ok(
        "update.rollback_decision",
        json!({"sessionId": admin, "candidateSchema": 26, "maxRollbackSchema": 26, "candidateAcceptedWrites": false, "migrationFailed": false, "verifiedBackupAvailable": false}),
    );
    assert_eq!(out["decision"], "restart_previous");
    // Incompatible schema, no verified backup -> recovery (never
    // claim rollback is safe just because the old binary exists).
    let out = rpc.ok(
        "update.rollback_decision",
        json!({"sessionId": admin, "candidateSchema": 27, "maxRollbackSchema": 26, "candidateAcceptedWrites": false, "migrationFailed": false, "verifiedBackupAvailable": false}),
    );
    assert_eq!(out["decision"], "recovery");
}

#[test]
fn update_health_returns_layered_report() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    let health = rpc.ok("update.health", json!({"sessionId": admin}));
    assert_eq!(health["passed"], true);
    assert!(health["schemaVersion"].as_u64().unwrap() >= 27);
    let layers = health["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 7);
    assert!(layers.iter().all(|l| l["passed"] == true));
}
