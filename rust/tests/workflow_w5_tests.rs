//! Integration tests for Automation Studio Phase 2 W5
//! (compensation) over the real stdio NDJSON JSON-RPC transport.
//! Each test spawns a fresh engine binary with its own temporary
//! data directory. Covers: compensation runs after failure with
//! failed-first ordering (OD-12); partial outcome when a
//! compensation step fails; empty compensation list leaves the
//! phase `not_started`; uncertain/state-check at failure sets
//! `needs_intervention` and compensation waits; waiting
//! compensation refused at validation (OD-20,
//! WAITING_COMPENSATION_PROHIBITED); control-aware compensation
//! (condition + loop in the compensation list); and the Gate 3
//! §3.1 parallel rule (an uncertain branch does not block the
//! parent's failFast failure, and is never cancelled).
//!
//! Deterministic failure: `automation.render` with `{}` params and
//! maxAttempts 1 fails with UNSUPPORTED_CAPABILITY at dispatch
//! (as in K7). Compensation steps are `notification.send`, which
//! succeeds in the test engine and emits `itsm.notification.sent`
//! (countable via the outbox). Seeding is used ONLY where real time
//! cannot be waited out (the 300 s instance lease, and a crashed
//! `running` relay node row — the same pattern as the W4 tests).

use rusqlite::{params, Connection, OptionalExtension};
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
            std::env::temp_dir().join(format!("molecule-w5-test-{}-{}", std::process::id(), n));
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

    fn login_admin(&mut self) -> String {
        self.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        )["sessionId"]
            .as_str()
            .unwrap()
            .to_string()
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
/// engine claim the instance.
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
            "name": format!("W5 test definition {id}"),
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

fn outbox_count(db: &Connection, instance_id: &str, event_type: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = ?2",
        params![instance_id, event_type],
        |r| r.get(0),
    )
    .unwrap()
}

fn outbox_rowid(db: &Connection, instance_id: &str, event_type: &str) -> Option<i64> {
    db.query_row(
        "SELECT rowid FROM itsm_outbox WHERE entity_id = ?1 AND event_type = ?2 ORDER BY rowid ASC LIMIT 1",
        params![instance_id, event_type],
        |r| r.get(0),
    )
    .optional()
    .unwrap()
}

fn outbox_payload(db: &Connection, instance_id: &str, event_type: &str) -> Value {
    let s: String = db
        .query_row(
            "SELECT payload_json FROM itsm_outbox WHERE entity_id = ?1 AND event_type = ?2 ORDER BY rowid ASC LIMIT 1",
            params![instance_id, event_type],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&s).unwrap()
}

fn notify(key: &str) -> Value {
    json!({"key": key, "type": "notification.send", "params": {"to": ["op1"], "title": "w5", "body": "w5"}})
}

fn bad_step() -> Value {
    json!({"key": "bad", "type": "automation.render", "params": {}, "maxAttempts": 1})
}

/// Seed a crashed `running` exec-node row (test setup, as in the W4
/// tests): the leaf was locked by the dead engine and its lease
/// expired. `job` decides whether a relay_jobs row exists for the
/// node's logical operation id (a relay node with a job row is
/// classified `uncertain` by restart recovery).
#[allow(clippy::too_many_arguments)]
fn seed_crashed_node(
    db: &Connection,
    instance_id: &str,
    node_path: &str,
    parent_path: &str,
    step_key: &str,
    action_type: &str,
    logical_id: &str,
    locked_by: &str,
    job: bool,
) {
    db.execute(
        "INSERT INTO workflow_exec_nodes(id, instance_id, node_path, parent_path, kind, action_type, step_key, status, attempt, max_attempts, logical_operation_id, locked_by, fence_generation, lease_expires_at, state_version, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 'leaf', ?5, ?6, 'running', 1, 1, ?7, ?8, 0, '2020-01-01T00:00:00Z', 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        params![format!("wf-node-{logical_id}"), instance_id, node_path, parent_path, action_type, step_key, logical_id, locked_by],
    )
    .unwrap();
    if job {
        db.execute(
            "INSERT INTO relay_jobs(id, idempotency_key, capability, ci_id, group_id, nonce, expires_at, authorized_by, created_by, status, logical_operation_id, created_at, updated_at) VALUES (?1, ?2, 'inventory.collect', 'ci-w5', 'grp-w5', 'nonce-w5', '2030-01-01T00:00:00Z', 'admin', 'admin', 'dispatched', ?3, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            params![format!("job-{logical_id}"), format!("idem-{logical_id}"), logical_id],
        )
        .unwrap();
    }
}

#[test]
fn w5_compensation_runs_after_failure_failed_first() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w5-basic",
        json!({
            "steps": [bad_step()],
            "compensation": [notify("comp-1"), notify("comp-2")],
        }),
    );
    let started = start(&mut rpc, &admin, "wf-w5-basic", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    // Failed-first ordering: the failed event precedes
    // compensation.completed in the outbox (one tx marks the
    // instance failed, THEN compensation runs).
    let failed_row = outbox_rowid(&rpc.db(), &instance_id, "molecule.workflow.failed").unwrap();
    let comp_done_row = outbox_rowid(
        &rpc.db(),
        &instance_id,
        "molecule.workflow.compensation.completed",
    )
    .unwrap();
    assert!(
        failed_row < comp_done_row,
        "the failed event must precede compensation.completed (failed-first, OD-12): {failed_row} vs {comp_done_row}"
    );
    // The failed event carries the phase AT EMISSION TIME —
    // `running` (compensation has not run yet when the failed event
    // is emitted; that is the failed-first ordering). The describe
    // below shows the final phase `completed`.
    assert_eq!(
        outbox_payload(&rpc.db(), &instance_id, "molecule.workflow.failed")["compensationPhase"],
        "running",
        "the failed event is emitted with phase running, before compensation runs"
    );
    // Phase transitions not_started -> running -> completed, and the
    // resume cursor is past the end.
    assert_eq!(desc["compensationPhase"], "completed");
    assert_eq!(desc["compensationPosition"], 2);
    // Durable compensation node rows under compensation.<key>.
    for key in ["comp-1", "comp-2"] {
        let node = Rpc::node(&desc, &format!("compensation.{key}"))
            .unwrap_or_else(|| panic!("compensation node {key} missing"));
        assert_eq!(node["status"], "completed");
        assert_eq!(node["attempt"], 1);
        assert_eq!(node["kind"], "leaf");
    }
    // One step_compensated per compensation leaf, one
    // compensation.started, one compensation.completed, and both
    // notifications sent.
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.step_compensated"
        ),
        2,
        "one step_compensated per compensation leaf"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.started"
        ),
        1
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.completed"
        ),
        1
    );
    // W8: the Step 14 underscore names are retired from emission —
    // the dotted names above are the only compensation bracketing
    // events (the W1 near-collision, resolved: one occurrence, one
    // name). The underscore types stay registered for historical
    // outbox rows but must never appear for a new run.
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation_started"
        ),
        0,
        "no underscore compensation_started for a new run (W8)"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation_completed"
        ),
        0,
        "no underscore compensation_completed for a new run (W8)"
    );
    assert_eq!(
        outbox_payload(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.completed"
        )["outcome"],
        "completed"
    );
    assert_eq!(
        outbox_payload(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.completed"
        )["failedSteps"],
        0
    );
    let sent: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'itsm.notification.sent'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sent, 2, "both compensation steps ran");
}

#[test]
fn w5_compensation_partial_when_step_fails() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w5-partial",
        json!({
            "steps": [bad_step()],
            "compensation": [
                {"key": "comp-1", "type": "human.task", "params": {}, "maxAttempts": 1},
                notify("comp-2"),
            ],
        }),
    );
    let started = start(&mut rpc, &admin, "wf-w5-partial", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(desc["compensationPhase"], "partial");
    assert_eq!(desc["compensationPosition"], 2);
    // The failing step is recorded failed; the run continued past
    // it (record-and-continue) and the remaining step completed.
    let comp1 = Rpc::node(&desc, "compensation.comp-1").expect("comp-1 node");
    assert_eq!(comp1["status"], "failed");
    assert_eq!(comp1["errorCode"], "UNSUPPORTED_CAPABILITY");
    let comp2 = Rpc::node(&desc, "compensation.comp-2").expect("comp-2 node");
    assert_eq!(comp2["status"], "completed");
    assert_eq!(
        outbox_payload(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.completed"
        )["outcome"],
        "partial"
    );
    assert_eq!(
        outbox_payload(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.completed"
        )["failedSteps"],
        1,
        "failedSteps counts failed compensation node rows"
    );
    // Both leaves still emit step_compensated (one failed, one completed).
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.step_compensated"
        ),
        2
    );
    let sent: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'itsm.notification.sent'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sent, 1, "the remaining compensation step still ran");
}

#[test]
fn w5_compensation_empty_list_phase_not_started() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(&mut rpc, &admin, "wf-w5-empty", json!([bad_step()]));
    let started = start(&mut rpc, &admin, "wf-w5-empty", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        desc["compensationPhase"], "not_started",
        "a failed instance with an empty compensation list stays not_started"
    );
    assert_eq!(desc["compensationPosition"], 0);
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.started"
        ),
        0
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.completed"
        ),
        0
    );
    assert_eq!(
        outbox_payload(&rpc.db(), &instance_id, "molecule.workflow.failed")["compensationPhase"],
        "not_started"
    );
}

#[test]
fn w5_uncertain_at_failure_needs_intervention() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // The then-branch waits first, so the instance is non-terminal
    // and the relay leaf is never reached — its row is seeded below
    // as the crashed `running` leaf (W4 pattern).
    create_def(
        &mut rpc,
        &admin,
        "wf-w5-ni",
        json!({
            "steps": [
                {"key": "gate", "type": "control.condition",
                 "condition": {"field": "inputs.ok", "op": "==", "value": true},
                 "then": [
                    {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
                    bad_step(),
                    {"key": "r", "type": "relay.job.submit", "params": {"capability": "inventory.collect"}, "maxAttempts": 1},
                 ],
                 "else": []},
            ],
            "compensation": [notify("comp-1")],
        }),
    );
    let started = start(&mut rpc, &admin, "wf-w5-ni", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let relay_path = "steps.gate.then.steps.r";
    let logical_id = "wf-node-w5-ni-1";
    rpc.stop();
    {
        let db = rpc.db();
        let token = owner_token(&db, &instance_id);
        seed_crashed_node(
            &db,
            &instance_id,
            relay_path,
            "steps.gate.then",
            "r",
            "relay.job.submit",
            logical_id,
            &token,
            true,
        );
        expire_instance_lease(&db, &instance_id);
    }
    rpc.restart();
    let admin = rpc.login_admin();
    // Recovery classified the relay node uncertain on restart.
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, relay_path).unwrap()["status"],
        "uncertain",
        "restart recovery must classify the relay node uncertain (job row exists)"
    );
    // Signal the wait: `bad` fails, and fail_instance finds the
    // uncertain forward node — needs_intervention, compensation waits.
    let signalled = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
    );
    assert_eq!(signalled["status"], "failed");
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        desc["compensationPhase"], "needs_intervention",
        "an uncertain forward node at failure means compensation waits"
    );
    // No compensation ran: no compensation node rows, no
    // compensation.started, no notification sent.
    let comp_rows: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path LIKE 'compensation.%'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(comp_rows, 0, "compensation must wait for resolution (W7)");
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.started"
        ),
        0
    );
    let sent: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'itsm.notification.sent'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sent, 0);
    assert_eq!(
        outbox_payload(&rpc.db(), &instance_id, "molecule.workflow.failed")["compensationPhase"],
        "needs_intervention"
    );
    // The uncertain node is untouched by the failure.
    assert_eq!(Rpc::node(&desc, relay_path).unwrap()["status"], "uncertain");
}

#[test]
fn w5_waiting_compensation_refused_at_validation() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // A wait directly in the compensation list.
    let (code, msg) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-w5-wait-direct",
            "name": "W5 wait direct",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": {"steps": [notify("n")], "compensation": [
                {"key": "w", "type": "wait.signal", "params": {"signalName": "go"}},
            ]},
        }),
    );
    assert_eq!(code, "WAITING_COMPENSATION_PROHIBITED");
    assert!(
        msg.contains("'w'"),
        "the refusal must name the step key: {msg}"
    );
    // A wait nested inside a control node in compensation.
    let (code, msg) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-w5-wait-nested",
            "name": "W5 wait nested",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": {"steps": [notify("n")], "compensation": [
                {"key": "c", "type": "control.condition",
                 "condition": {"field": "inputs.ok", "op": "==", "value": true},
                 "then": [{"key": "w2", "type": "wait.timer", "params": {"seconds": 60}}],
                 "else": []},
            ]},
        }),
    );
    assert_eq!(code, "WAITING_COMPENSATION_PROHIBITED");
    assert!(
        msg.contains("'w2'"),
        "the refusal must name the nested step key: {msg}"
    );
    // wait.window is refused too.
    let (code, _) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-w5-wait-window",
            "name": "W5 wait window",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": {"steps": [notify("n")], "compensation": [
                {"key": "w3", "type": "wait.window", "params": {"opensAt": "2027-01-01T00:00:00Z", "closesAt": "2027-01-01T01:00:00Z"}},
            ]},
        }),
    );
    assert_eq!(code, "WAITING_COMPENSATION_PROHIBITED");
    // A wait in the FORWARD steps is still accepted (the refusal is
    // compensation-specific).
    create_def(
        &mut rpc,
        &admin,
        "wf-w5-wait-forward-ok",
        json!([
            {"key": "w", "type": "wait.signal", "params": {"signalName": "go"}},
        ]),
    );
}

#[test]
fn w5_control_aware_compensation_condition() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w5-comp-cond",
        json!({
            "steps": [bad_step()],
            "compensation": [
                {"key": "check", "type": "control.condition",
                 "condition": {"field": "inputs.env", "op": "==", "value": "prod"},
                 "then": [notify("notify-prod")],
                 "else": [notify("notify-dev")]},
            ],
        }),
    );
    let started = start(&mut rpc, &admin, "wf-w5-comp-cond", json!({"env": "prod"}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(desc["compensationPhase"], "completed");
    let cond = Rpc::node(&desc, "compensation.check").expect("compensation condition node");
    assert_eq!(cond["status"], "completed");
    assert_eq!(cond["selectedBranch"], "then");
    assert_eq!(
        Rpc::node(&desc, "compensation.check.then.steps.notify-prod").unwrap()["status"],
        "completed"
    );
    assert_eq!(
        Rpc::node(&desc, "compensation.check.else.steps.notify-dev").unwrap()["status"],
        "skipped",
        "the untaken branch is recorded skipped, never executed"
    );
    // Control containers get no step_compensated — only the leaf
    // that ran does.
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.step_compensated"
        ),
        1,
        "only the compensation leaf emits step_compensated, not the condition container"
    );
    let sent: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'itsm.notification.sent'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sent, 1, "only the taken branch's step ran");
}

#[test]
fn w5_control_aware_compensation_loop() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w5-comp-loop",
        json!({
            "steps": [bad_step()],
            "compensation": [
                {"key": "loop1", "type": "control.loop",
                 "items": ["a", "b"],
                 "body": [notify("notify-item")]},
            ],
        }),
    );
    let started = start(&mut rpc, &admin, "wf-w5-comp-loop", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(desc["compensationPhase"], "completed");
    let loop_node = Rpc::node(&desc, "compensation.loop1").expect("compensation loop node");
    assert_eq!(loop_node["status"], "completed");
    assert_eq!(loop_node["itemCount"], 2);
    assert_eq!(loop_node["completedIterations"], 2);
    for i in 0..2 {
        let leaf = Rpc::node(
            &desc,
            &format!("compensation.loop1.iterations[{i}].steps.notify-item"),
        )
        .unwrap_or_else(|| panic!("iteration {i} leaf missing"));
        assert_eq!(leaf["status"], "completed");
        assert_eq!(leaf["attempt"], 1);
    }
    let sent: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'itsm.notification.sent'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sent, 2, "one notification per loop iteration");
}

#[test]
fn w5_parallel_uncertain_branch_needs_intervention() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // Both branches wait first, so the instance is non-terminal
    // and the leaf in branch b is never reached — its row is seeded
    // below as the crashed `running` leaf (W4 pattern). Branch b's
    // leaf is a notification.send (NOT a relay step — W3 NB-1
    // refuses relay.job.submit inside control.parallel); restart
    // recovery classifies a stale non-relay node `state-check`,
    // which the needs_intervention rule and Gate 3 §3.1 both cover
    // alongside `uncertain`.
    create_def(
        &mut rpc,
        &admin,
        "wf-w5-par-ni",
        json!({
            "steps": [
                {"key": "par1", "type": "control.parallel",
                 "branches": [
                    {"key": "a", "steps": [
                        {"key": "wait-a", "type": "wait.signal", "params": {"signalName": "go-a"}},
                        bad_step(),
                    ]},
                    {"key": "b", "steps": [
                        {"key": "wait-b", "type": "wait.signal", "params": {"signalName": "go-b"}},
                        notify("n-b"),
                    ]},
                 ]},
            ],
            "compensation": [notify("comp-1")],
        }),
    );
    let started = start(&mut rpc, &admin, "wf-w5-par-ni", json!({}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let leaf_path = "steps.par1.branches.b.steps.n-b";
    let logical_id = "wf-node-w5-par-ni-1";
    rpc.stop();
    {
        let db = rpc.db();
        let token = owner_token(&db, &instance_id);
        seed_crashed_node(
            &db,
            &instance_id,
            leaf_path,
            "steps.par1.branches.b",
            "n-b",
            "notification.send",
            logical_id,
            &token,
            false,
        );
        expire_instance_lease(&db, &instance_id);
    }
    rpc.restart();
    let admin = rpc.login_admin();
    // Recovery classified the leaf node state-check on restart
    // (no relay job row — a non-relay stale node is state-check).
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, leaf_path).unwrap()["status"],
        "state-check",
        "restart recovery must classify the stale non-relay node state-check"
    );
    // Signal branch a's wait: `bad` fails, and under Gate 3 §3.1
    // the failFast join fails the parent even though branch b is
    // suspended (state-check) — branch b is NOT cancelled.
    let signalled = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go-a", "payload": {}}),
    );
    assert_eq!(signalled["status"], "failed");
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        desc["compensationPhase"], "needs_intervention",
        "the state-check branch at failure means compensation waits"
    );
    let par = Rpc::node(&desc, "steps.par1").expect("parallel node");
    assert_eq!(par["status"], "failed");
    assert_eq!(par["errorCode"], "PARALLEL_BRANCH_FAILED");
    assert_eq!(
        Rpc::node(&desc, "steps.par1.branches.a").unwrap()["status"],
        "failed"
    );
    assert_ne!(
        Rpc::node(&desc, "steps.par1.branches.b").unwrap()["status"],
        "cancelled",
        "Gate 3 §3.1: a suspended (state-check) branch is never cancelled by failFast"
    );
    assert_eq!(
        Rpc::node(&desc, leaf_path).unwrap()["status"],
        "state-check",
        "the state-check node is untouched by the failure"
    );
    // No compensation ran.
    let comp_rows: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path LIKE 'compensation.%'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(comp_rows, 0, "compensation must wait for resolution (W7)");
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.started"
        ),
        0
    );
}
