//! Integration tests for the #1 verification loop engine
//! (checks.verify.run mode table, final verdict + dimensions,
//! soak sweep on restart, rollback offer/execute honesty,
//! migration v30) over the real stdio JSON-RPC transport.
//!
//! NOTE: dispatching a live verify.run Relay job also needs the
//! relay engine side to admit the `verify.run` capability
//! (rust/src/relay.rs READ_ONLY_CAPABILITIES — owned by the relay
//! child); these tests seed run/change state directly and cover
//! everything engine-side of that dispatch, plus the mode-table
//! refusals that happen before it.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Rpc {
    child: Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: u64,
    dir: std::path::PathBuf,
}

impl Rpc {
    fn spawn(dir: &std::path::Path) -> Self {
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut child = Command::new(bin)
            .env("MOLECULE_DATA_DIR", dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        Rpc {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
            dir: dir.to_path_buf(),
        }
    }

    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-verify-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self::spawn(&dir)
    }

    fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        *self = Self::spawn(&self.dir.clone());
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        let mut out = String::new();
        self.reader.read_line(&mut out).unwrap();
        assert!(!out.is_empty(), "engine closed stdout unexpectedly");
        let resp: Value = serde_json::from_str(&out).unwrap();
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

    fn admin(&mut self) -> String {
        self.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
        );
        self.login()
    }

    fn login(&mut self) -> String {
        let login = self.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        );
        login["sessionId"].as_str().unwrap().to_string()
    }

    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.dir.join("molecule.db")).unwrap()
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const NOW: &str = "2026-12-07T00:00:00Z";

fn seed_pack_change(db: &rusqlite::Connection) {
    // Pack with one configuration compare check (halt, soak 30s)
    // and one operational check (halt).
    let post = json!([
        {"name":"config-stable","collect":"config.running","parse":"textfsm:passwords","assert":{"test":"unchanged","key":"username"},"on_fail":"halt","dimension":"configuration","wait_up_to":"30s"},
        {"name":"login-still-works","collect":"reachability","assert":"auth == true","on_fail":"halt","dimension":"operational","auto_rollback_on":["lockout"]}
    ]);
    db.execute(
        "INSERT INTO check_packs(id, name, change_type, platform, current_version, created_by, created_at) VALUES ('pack-verify','verify-pack','standard','ios-xe',1,'admin',?1)",
        [NOW],
    )
    .unwrap();
    db.execute(
        "INSERT INTO check_pack_versions(id, pack_id, version, parameters_json, pre_json, post_json, source_yaml, created_by, created_at, status) VALUES ('pack-verify-v1','pack-verify',1,'[]','[]',?1,'','admin',?2,'published')",
        rusqlite::params![post.to_string(), NOW],
    )
    .unwrap();
    db.execute(
        "INSERT INTO itsm_changes(id, number, title, change_type, origin, requester_id, lifecycle_state, execution_state, verification_state, configuration_item_ids_json, backup_ref, created_by, created_at, updated_by, updated_at, check_pack_id, check_pack_version, check_pre_run_id) VALUES ('chg-1','CHG-1','verify me','standard','api','admin','executed','executed','not-verified','[\"ci-1\",\"ci-2\"]','backup-ref-1','admin',?1,'admin',?1,'pack-verify',1,'run-pre')",
        [NOW],
    )
    .unwrap();
}

#[test]
fn migration_v30_schema_and_mode_table() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let db = rpc.db();
    let version: i64 = db
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(version, 30);
    for table in [
        "check_auth_contexts",
        "check_rollbacks",
        "workflow_check_attachments",
    ] {
        let n: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "table {table}");
    }
    seed_pack_change(&db);
    drop(db);

    // Mode table (V2): changeId without mode refused; device-health
    // with changeId refused; change-linked without changeId refused.
    let (_, msg) = rpc.err(
        "checks.verify.run",
        json!({"sessionId": admin, "changeId": "chg-1", "packId": "pack-verify"}),
    );
    assert!(msg.contains("explicit mode 'change-linked'"), "{msg}");
    let (_, msg) = rpc.err(
        "checks.verify.run",
        json!({"sessionId": admin, "changeId": "chg-1", "mode": "device-health", "packId": "pack-verify"}),
    );
    assert!(msg.contains("must not name a changeId"), "{msg}");
    let (_, msg) = rpc.err(
        "checks.verify.run",
        json!({"sessionId": admin, "mode": "change-linked", "packId": "pack-verify"}),
    );
    assert!(msg.contains("requires changeId"), "{msg}");
    let (_, msg) = rpc.err(
        "checks.verify.run",
        json!({"sessionId": admin, "mode": "bogus", "packId": "pack-verify"}),
    );
    assert!(msg.contains("unknown"), "{msg}");
}

#[test]
fn run_get_reports_final_verdict_dimensions_and_pending_soak() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let db = rpc.db();
    seed_pack_change(&db);
    // Immediate post run: config pass (soak pending), operational pass.
    db.execute(
        "INSERT INTO check_runs(id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at, mode, target_ci_ids_json) VALUES ('run-post','chg-1','pack-verify',1,'post','completed','pass',?1,?1,'change-linked','[\"ci-1\",\"ci-2\"]')",
        [NOW],
    )
    .unwrap();
    db.execute(
        "INSERT INTO check_results(id, run_id, check_name, status, expected_json, observed_json, evidence_ids_json, dimension, soak_due_at, soak_state) VALUES ('res-1','run-post','config-stable','pass','null','null','[]','configuration','2999-01-01T00:00:00Z','pending')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO check_results(id, run_id, check_name, status, expected_json, observed_json, evidence_ids_json, dimension) VALUES ('res-2','run-post','login-still-works','pass','null','null','[]','operational')",
        [],
    )
    .unwrap();
    drop(db);

    // Immediate PASS + pending mandatory soak != final VERIFIED.
    let run = rpc.ok(
        "checks.run.get",
        json!({"sessionId": admin, "runId": "run-post"}),
    );
    assert_eq!(run["verdict"], "pass");
    assert!(run["finalVerdict"].is_null(), "{run}");
    assert_eq!(run["pendingSoak"], true);
    assert_eq!(run["dimensions"]["configuration"], "pass");
    assert_eq!(run["dimensions"]["operational"], "pass");
    assert_eq!(run["pendingSoaks"][0]["checkName"], "config-stable");
}

#[test]
fn soak_sweep_on_restart_expired_context_records_unevaluated_and_finalizes() {
    let mut rpc = Rpc::new();
    let _admin = rpc.admin();
    let db = rpc.db();
    seed_pack_change(&db);
    // Auth context already expired (24h bound passed).
    db.execute(
        "INSERT INTO check_auth_contexts(id, run_id, change_id, pack_id, pack_version, operation, authorizing_identity, target_ci_ids_json, state, issued_at, expires_at) VALUES ('auth-1','run-post','chg-1','pack-verify',1,'verify.run','admin','[\"ci-1\",\"ci-2\"]','active','2020-01-01T00:00:00Z','2020-01-02T00:00:00Z')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO check_runs(id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at, mode, auth_context_id, pre_run_id, target_ci_ids_json) VALUES ('run-post','chg-1','pack-verify',1,'post','completed','pass',?1,?1,'change-linked','auth-1','run-pre','[\"ci-1\",\"ci-2\"]')",
        [NOW],
    )
    .unwrap();
    db.execute(
        "INSERT INTO check_results(id, run_id, check_name, status, expected_json, observed_json, evidence_ids_json, dimension, soak_due_at, soak_state) VALUES ('res-1','run-post','config-stable','pass','null','null','[]','configuration','2020-01-01T00:00:00Z','pending')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO check_results(id, run_id, check_name, status, expected_json, observed_json, evidence_ids_json, dimension) VALUES ('res-2','run-post','login-still-works','pass','null','null','[]','operational')",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE itsm_changes SET check_post_verdict='pass', check_post_run_id='run-post' WHERE id='chg-1'",
        [],
    )
    .unwrap();
    drop(db);

    // Restart: startup sweep claims the due soak, refuses the
    // expired context (restart never reauthorizes), records
    // unevaluated, and finalizes the change verification-failed.
    rpc.restart();
    let admin = rpc.login();
    let run = rpc.ok(
        "checks.run.get",
        json!({"sessionId": admin, "runId": "run-post"}),
    );
    assert_eq!(run["pendingSoak"], false, "{run}");
    assert_eq!(run["finalVerdict"], "unevaluated", "{run}");
    let db = rpc.db();
    let (final_verdict, verification_state, reason): (Option<String>, String, Option<String>) = db
        .query_row(
            "SELECT check_final_verdict, verification_state, verification_failure_reason FROM itsm_changes WHERE id='chg-1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(final_verdict.as_deref(), Some("unevaluated"));
    assert_eq!(verification_state, "verification-failed");
    assert_eq!(reason.as_deref(), Some("soak"));
    // Exactly one verification_failed event.
    let events: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE event_type='molecule.checks.verification_failed'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(events, 1);
    let offered: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE event_type='molecule.checks.rollback_offered'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(offered, 1);
    // Rollback offer lists ALL targeted devices (monolithic).
    drop(db);
    let rb = rpc.ok(
        "checks.rollback.get",
        json!({"sessionId": admin, "changeId": "chg-1"}),
    );
    assert_eq!(rb["label"], "Restore pre-change configuration");
    assert_eq!(rb["state"], "offered", "{rb}");
    assert_eq!(rb["devices"].as_array().unwrap().len(), 2);
    assert_eq!(rb["capabilityAvailable"], false);

    // Execute: authorization recorded, then honest refusal (no
    // restore capability in the Relay contract); nothing restored.
    let (_, msg) = rpc.err(
        "checks.rollback.execute",
        json!({"sessionId": admin, "changeId": "chg-1"}),
    );
    assert!(msg.contains("no restore capability"), "{msg}");
    let rb = rpc.ok(
        "checks.rollback.get",
        json!({"sessionId": admin, "changeId": "chg-1"}),
    );
    assert_eq!(rb["state"], "failed", "{rb}");
    assert_eq!(rb["outcome"], "not-restored");
    assert_eq!(rb["rollback"]["authorizedBy"], "admin");
    // No false rollback_executed event.
    let db = rpc.db();
    let executed: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE event_type='molecule.checks.rollback_executed'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(executed, 0);
}
