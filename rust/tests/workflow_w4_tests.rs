//! Integration tests for Automation Studio Phase 2 W4 (resume +
//! checkpointing + lease recovery) over the real stdio NDJSON
//! JSON-RPC transport. Each test spawns a fresh engine binary with
//! its own temporary data directory, drives an instance to a
//! crash-like state, restarts the engine on the same data dir
//! (restart recovery runs on startup), and asserts the durable
//! state. Covers: resume never re-executes completed nodes,
//! `uncertain` classification for a relay node with a job row,
//! `state-check` for stale nodes with no job row, limbo completion,
//! and the live-lease skip (an instance owned by another live
//! process is not recovered until its lease lapses).
//!
//! Seeding is used ONLY where real time cannot be waited out: the
//! instance/step leases are 300 s, so after a stop the leases are
//! moved into the past (engine stopped) to stand in for 300 s
//! passing — labelled as such in each test. The `uncertain` /
//! `state-check` node rows are seeded the same way the W3 tests
//! seed node rows (a crashed `running` leaf is a durable row, not
//! a live dispatch); the live-dispatch proof is the kill suite's
//! `kill_during_relay_dispatch_marks_uncertain`.

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Rpc {
    child: Option<Child>,
    stdin: Option<std::process::ChildStdin>,
    reader: Option<BufReader<std::process::ChildStdout>>,
    next_id: u64,
    dir: std::path::PathBuf,
}

impl Rpc {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-w4-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut rpc = Rpc {
            child: None,
            stdin: None,
            reader: None,
            next_id: 1,
            dir,
        };
        rpc.spawn();
        rpc
    }

    fn spawn(&mut self) {
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut child = Command::new(bin)
            .env("MOLECULE_DATA_DIR", &self.dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        self.stdin = Some(stdin);
        self.reader = Some(BufReader::new(stdout));
        self.child = Some(child);
    }

    /// SIGKILL the engine without deleting the data directory.
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stdin = None;
        self.reader = None;
    }

    /// Restart the engine on the same data directory (restart
    /// recovery runs on startup) with a fresh owner token.
    fn restart(&mut self) {
        self.stop();
        self.spawn();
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

    fn create_user(&mut self, admin: &str, username: &str, roles: Value) {
        self.ok(
            "users.create",
            json!({"sessionId": admin, "username": username, "password": "correct-horse-battery", "displayName": username, "roles": roles}),
        );
    }

    fn users(&mut self) -> (String, String) {
        let admin = self.first_admin();
        self.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
        let op = self.ok(
            "auth.login",
            json!({"username": "op1", "password": "correct-horse-battery"}),
        )["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        (admin, op)
    }

    /// Direct read-only access to the engine's SQLite file (assert
    /// node rows / outbox events). Writes only while the engine is
    /// stopped (lease seeding).
    fn db(&self) -> Connection {
        Connection::open(self.dir.join("molecule.db")).unwrap()
    }

    fn describe(&mut self, admin: &str, instance_id: &str) -> Value {
        self.ok(
            "workflow.describe",
            json!({"sessionId": admin, "instanceId": instance_id}),
        )
    }

    /// Find an exec node by path in a describe response.
    fn node<'a>(desc: &'a Value, path: &str) -> Option<&'a Value> {
        desc["execNodes"]
            .as_array()
            .and_then(|nodes| nodes.iter().find(|n| n["nodePath"] == path))
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Seed helper — ONLY where real time cannot be waited out: the
/// instance lease is 300 s, so it is moved into the past (engine
/// stopped) to stand in for 300 s passing, letting the restarted
/// engine claim the instance. Without this the new engine would
/// (correctly) refuse the instance as INSTANCE_LEASED.
fn expire_instance_lease(db: &Connection, instance_id: &str) {
    let n = db
        .execute(
            "UPDATE workflow_instances SET instance_lease_expires_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
    assert_eq!(n, 1, "expected exactly one instance lease to expire");
}

fn owner_token(db: &Connection, instance_id: &str) -> String {
    db.query_row(
        "SELECT owner_token FROM workflow_instances WHERE id = ?1",
        params![instance_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn create_def(rpc: &mut Rpc, admin: &str, id: &str, steps: Value) {
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": id,
            "name": format!("W4 test definition {id}"),
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": steps,
        }),
    );
}

fn start(rpc: &mut Rpc, admin: &str, definition_id: &str, input: Value) -> Value {
    rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": definition_id, "input": input}),
    )
}

fn advance(rpc: &mut Rpc, admin: &str, instance_id: &str) -> Value {
    rpc.ok(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    )
}

fn outbox_count(db: &Connection, instance_id: &str, event_type: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = ?2",
        params![instance_id, event_type],
        |r| r.get(0),
    )
    .unwrap()
}

fn make_change(rpc: &mut Rpc, op: &str) -> Value {
    rpc.ok(
        "itsm.change.create",
        json!({
            "sessionId": op,
            "title": "W4 test change",
            "changeType": "normal",
            "noCi": true,
            "noCiReason": "W4 resume test needs a change row; no device is involved",
        }),
    )
}

/// A definition whose then-branch runs a local check step and then
/// waits: the check leaf completes, the wait keeps the instance
/// non-terminal, so a restart can prove the completed leaf is never
/// re-executed. (Same shape as the W3 retry definition.)
fn check_then_wait_def(change_id: &str) -> Value {
    json!([
        {"key": "gate", "type": "control.condition",
         "condition": {"field": "inputs.ok", "op": "==", "value": true},
         "then": [
            {"key": "check", "type": "itsm.change.checkConflicts",
             "params": {"changeId": change_id, "scheduledStart": "2027-06-01T00:00:00Z", "scheduledEnd": "2027-06-01T02:00:00Z"},
             "maxAttempts": 3},
            {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
         ],
         "else": []},
    ])
}

#[test]
fn w4_resume_never_reexecutes_completed_nodes() {
    let mut rpc = Rpc::new();
    let (admin, op) = rpc.users();
    let ch = make_change(&mut rpc, &op);
    let change_id = ch["id"].as_str().unwrap().to_string();
    create_def(
        &mut rpc,
        &admin,
        "wf-w4-resume",
        check_then_wait_def(&change_id),
    );
    let started = start(&mut rpc, &admin, "wf-w4-resume", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let leaf_path = "steps.gate.then.steps.check";
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::node(&desc, leaf_path).unwrap();
    assert_eq!(leaf["status"], "completed");
    assert_eq!(leaf["attempt"], 1);
    let logical_id = leaf["logicalOperationId"].as_str().unwrap().to_string();
    assert!(!logical_id.is_empty(), "the first dispatch mints the id");
    let started_count: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.workflow.step_started' AND entity_id = ?1 AND payload_json LIKE '%\"stepKey\":\"check\"%'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(started_count, 1);
    // Crash + restart: the completed leaf must not re-execute.
    rpc.stop();
    expire_instance_lease(&rpc.db(), &instance_id);
    rpc.restart();
    let admin = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    )["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "waiting");
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::node(&desc, leaf_path).unwrap();
    assert_eq!(leaf["status"], "completed");
    assert_eq!(leaf["attempt"], 1, "the completed leaf must not re-execute");
    assert_eq!(
        leaf["logicalOperationId"].as_str().unwrap(),
        logical_id,
        "the logical operation id must survive the restart"
    );
    let started_count: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.workflow.step_started' AND entity_id = ?1 AND payload_json LIKE '%\"stepKey\":\"check\"%'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        started_count, 1,
        "no second dispatch of the completed leaf after resume"
    );
    // The wait still resolves and the instance completes.
    let done = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
    );
    assert_eq!(done["status"], "completed");
}

/// Seed a crashed `running` exec-node row (test setup, as in the W3
/// tests): the leaf was locked by the dead engine and its lease
/// expired. `job` decides whether a relay_jobs row exists for the
/// node's logical operation id.
#[allow(clippy::too_many_arguments)]
fn seed_crashed_node(
    db: &Connection,
    instance_id: &str,
    node_path: &str,
    step_key: &str,
    action_type: &str,
    logical_id: &str,
    locked_by: &str,
    job: bool,
) {
    db.execute(
        "INSERT INTO workflow_exec_nodes(id, instance_id, node_path, parent_path, kind, action_type, step_key, status, attempt, max_attempts, logical_operation_id, locked_by, fence_generation, lease_expires_at, state_version, created_at, updated_at) VALUES (?1, ?2, ?3, 'steps.gate', 'leaf', ?4, ?5, 'running', 1, 1, ?6, ?7, 0, '2020-01-01T00:00:00Z', 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        params![format!("wf-node-{logical_id}"), instance_id, node_path, action_type, step_key, logical_id, locked_by],
    )
    .unwrap();
    if job {
        db.execute(
            "INSERT INTO relay_jobs(id, idempotency_key, capability, ci_id, group_id, nonce, expires_at, authorized_by, created_by, status, logical_operation_id, created_at, updated_at) VALUES (?1, ?2, 'inventory.collect', 'ci-w4', 'grp-w4', 'nonce-w4', '2030-01-01T00:00:00Z', 'admin', 'admin', 'dispatched', ?3, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            params![format!("job-{logical_id}"), format!("idem-{logical_id}"), logical_id],
        )
        .unwrap();
    }
}

fn snapshot_key(db: &Connection, instance_id: &str, key: &str) -> Vec<String> {
    let state: String = db
        .query_row(
            "SELECT state_json FROM workflow_instances WHERE id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    let v: Value = serde_json::from_str(&state).unwrap();
    v[key]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn w4_recovery_marks_relay_node_uncertain_when_job_exists() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // The then-branch waits first, so the instance is non-terminal
    // and the relay leaf is never reached — its row is seeded below
    // as the crashed `running` leaf.
    create_def(
        &mut rpc,
        &admin,
        "wf-w4-uncertain",
        json!([
            {"key": "gate", "type": "control.condition",
             "condition": {"field": "inputs.ok", "op": "==", "value": true},
             "then": [
                {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
                {"key": "r", "type": "relay.job.submit", "params": {"capability": "inventory.collect"}, "maxAttempts": 1},
             ],
             "else": []},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w4-uncertain", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let relay_path = "steps.gate.then.steps.r";
    let logical_id = "wf-node-w4-uncertain-1";
    rpc.stop();
    {
        let db = rpc.db();
        let token = owner_token(&db, &instance_id);
        seed_crashed_node(
            &db,
            &instance_id,
            relay_path,
            "r",
            "relay.job.submit",
            logical_id,
            &token,
            true,
        );
        expire_instance_lease(&db, &instance_id);
    }
    rpc.restart();
    let admin = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    )["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let desc = rpc.describe(&admin, &instance_id);
    let relay = Rpc::node(&desc, relay_path).unwrap();
    assert_eq!(
        relay["status"], "uncertain",
        "a relay node with a job row is uncertain, not state-check"
    );
    // The stale lock is cleared on quarantine (DB read — describe
    // does not surface locked_by).
    let (locked_by, lease): (Option<String>, Option<String>) = rpc
        .db()
        .query_row(
            "SELECT locked_by, lease_expires_at FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path = ?2",
            params![instance_id, relay_path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        locked_by, None,
        "the stale lock must be cleared on quarantine"
    );
    assert_eq!(lease, None);
    // The wait leaf is untouched.
    let wait = Rpc::node(&desc, "steps.gate.then.steps.wait-go").unwrap();
    assert_eq!(wait["status"], "waiting");
    // The snapshot records the uncertain node; the event was emitted.
    assert_eq!(
        snapshot_key(&rpc.db(), &instance_id, "uncertainNodes"),
        vec![relay_path.to_string()]
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.resumed_after_restart"
        ),
        1
    );
    // Advance refuses while a node is uncertain — but only once
    // the interpreter actually reaches it: the wait ahead of it
    // resolves first. The signal call itself returns the refusal
    // (the wait's completion is already durable in its own tx).
    let (code, msg) = rpc.err(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("uncertain"),
        "refusal must name the state: {msg}"
    );
    let desc = rpc.describe(&admin, &instance_id);
    let wait = Rpc::node(&desc, "steps.gate.then.steps.wait-go").unwrap();
    assert_eq!(wait["status"], "completed", "the signal was consumed");
    let (code, msg) = rpc.err(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("uncertain"),
        "refusal must name the state: {msg}"
    );
}

#[test]
fn w4_recovery_marks_stale_nodes_state_check_when_no_job() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w4-statecheck",
        json!([
            {"key": "gate", "type": "control.condition",
             "condition": {"field": "inputs.ok", "op": "==", "value": true},
             "then": [
                {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
                {"key": "r", "type": "relay.job.submit", "params": {"capability": "inventory.collect"}, "maxAttempts": 1},
                {"key": "n", "type": "notification.send", "params": {"to": ["admin"], "title": "w4", "body": "w4"}, "maxAttempts": 1},
             ],
             "else": []},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w4-statecheck", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let relay_path = "steps.gate.then.steps.r";
    let notify_path = "steps.gate.then.steps.n";
    rpc.stop();
    {
        let db = rpc.db();
        let token = owner_token(&db, &instance_id);
        // Relay node with NO job row: dispatch never reached the
        // adapter, so it is state-check, not uncertain.
        seed_crashed_node(
            &db,
            &instance_id,
            relay_path,
            "r",
            "relay.job.submit",
            "wf-node-w4-nostate-1",
            &token,
            false,
        );
        // Local node: also state-check.
        seed_crashed_node(
            &db,
            &instance_id,
            notify_path,
            "n",
            "notification.send",
            "wf-node-w4-nostate-2",
            &token,
            false,
        );
        expire_instance_lease(&db, &instance_id);
    }
    rpc.restart();
    let admin = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    )["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let desc = rpc.describe(&admin, &instance_id);
    for path in [relay_path, notify_path] {
        let node = Rpc::node(&desc, path).unwrap();
        assert_eq!(
            node["status"], "state-check",
            "a stale node with no job row must be state-check: {path}"
        );
    }
    assert_eq!(
        snapshot_key(&rpc.db(), &instance_id, "uncertainNodes"),
        Vec::<String>::new(),
        "no node is uncertain when no job row exists"
    );
    let mut state_check = snapshot_key(&rpc.db(), &instance_id, "stateCheckNodes");
    state_check.sort();
    assert_eq!(
        state_check,
        vec![notify_path.to_string(), relay_path.to_string()]
    );
    // The condition container is never quarantined — it holds no
    // lease and is re-derived from its children on resume.
    let container_status: String = rpc
        .db()
        .query_row(
            "SELECT status FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path = 'steps.gate'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        !matches!(container_status.as_str(), "state-check" | "uncertain"),
        "a container must never be quarantined, got {container_status}"
    );
    // Advance refuses while a node is state-check — but only once
    // the interpreter actually reaches it: the wait ahead of it
    // resolves first. The signal call itself returns the refusal
    // (the wait's completion is already durable in its own tx).
    let (code, msg) = rpc.err(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("state-check"),
        "refusal must name the state: {msg}"
    );
    let (code, msg) = rpc.err(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("state-check"),
        "refusal must name the state: {msg}"
    );
}

#[test]
fn w4_limbo_completion() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // `bad` fails terminally (unsupported action); `n2` never runs.
    create_def(
        &mut rpc,
        &admin,
        "wf-w4-limbo",
        json!([
            {"key": "bad", "type": "automation.render", "params": {}, "maxAttempts": 1},
            {"key": "n2", "type": "notification.send", "params": {"to": ["admin"], "title": "w4", "body": "w4"}},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w4-limbo", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    // Simulate the crash window: the failed-step write committed,
    // but `fail_instance` never ran — the instance is still
    // `running` and the second step never started. The seed removes
    // the `failed` event + audit row `fail_instance` wrote during
    // the (synchronous) start, so the durable state is exactly what
    // a crash between the failed-step write and `fail_instance`
    // would have left.
    rpc.stop();
    {
        let db = rpc.db();
        db.execute(
            "UPDATE workflow_instances SET status = 'running' WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
        db.execute(
            "DELETE FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'molecule.workflow.failed'",
            params![instance_id],
        )
        .unwrap();
        db.execute(
            "DELETE FROM audit WHERE resource = ?1 AND action = 'workflow.instance.failed'",
            params![instance_id],
        )
        .unwrap();
        expire_instance_lease(&db, &instance_id);
    }
    rpc.restart();
    // Synchronize with the restarted engine (the login proves it is
    // up and startup recovery has completed) before reading the DB.
    let _ = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    );
    let status: String = rpc
        .db()
        .query_row(
            "SELECT status FROM workflow_instances WHERE id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "failed", "limbo must be completed by recovery");
    let phase: String = rpc
        .db()
        .query_row(
            "SELECT compensation_phase FROM workflow_instances WHERE id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        phase, "pending",
        "limbo completion leaves compensation pending (W7 resumes it)"
    );
    // The limbo `failed` event carries the marker, and exactly one
    // exists — a second recovery is a no-op.
    let payload: String = rpc
        .db()
        .query_row(
            "SELECT payload_json FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'molecule.workflow.failed' ORDER BY rowid DESC LIMIT 1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    let payload_v: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(payload_v["limboCompleted"], true);
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.failed"),
        1
    );
    // The second restart is only to prove idempotency (no second
    // failed event). The lease is expired first so the new engine
    // can own the (terminal) instance for the advance below.
    rpc.stop();
    expire_instance_lease(&rpc.db(), &instance_id);
    rpc.restart();
    let admin = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    )["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.failed"),
        1,
        "a second recovery must not re-complete the instance"
    );
    // The instance is terminal now: advance returns it as-is.
    let out = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(out["status"], "failed");
}

#[test]
fn w4_live_lease_skips_recovery_until_it_lapses() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w4-livelease",
        json!([{"key": "w", "type": "wait.signal", "params": {"signalName": "go"}}]),
    );
    let started = start(&mut rpc, &admin, "wf-w4-livelease", json!({}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    // Simulate a crash mid-step, but leave the INSTANCE lease live:
    // the dead engine's lease has not lapsed yet, so the restarted
    // engine must not touch the instance (another process might
    // still be alive).
    rpc.stop();
    {
        let db = rpc.db();
        let token = owner_token(&db, &instance_id);
        db.execute(
            "UPDATE workflow_steps SET status = 'running', attempt = 1, locked_by = ?1, lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?2 AND step_key = 'w'",
            params![token, instance_id],
        )
        .unwrap();
        db.execute(
            "UPDATE workflow_instances SET status = 'running' WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
    }
    rpc.restart();
    // Synchronize with the restarted engine (login proves it is up
    // and startup recovery has completed) before reading the DB —
    // the spawn returns as soon as the child exists, not when it
    // has finished starting.
    let _admin = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    )["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let step_status: String = rpc
        .db()
        .query_row(
            "SELECT status FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'w'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        step_status, "running",
        "a live instance lease must skip recovery (another process might own it)"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.resumed_after_restart"
        ),
        0,
        "no recovery event while the lease is live"
    );
    // Once the lease lapses, the next restart claims and recovers it.
    rpc.stop();
    expire_instance_lease(&rpc.db(), &instance_id);
    rpc.restart();
    let _admin = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    )["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let step_status: String = rpc
        .db()
        .query_row(
            "SELECT status FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'w'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(step_status, "state-check");
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.resumed_after_restart"
        ),
        1
    );
}
