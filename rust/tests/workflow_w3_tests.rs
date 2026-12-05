//! Integration tests for Automation Studio Phase 2 W3 (retries +
//! idempotency) over the real stdio NDJSON JSON-RPC transport. Each
//! test spawns a fresh engine binary with its own temporary data
//! directory. Covers: Gate 2 §2.4 validation refusals (Relay
//! maxAttempts, non-idempotent actions in loop/parallel),
//! retry-keeps-same-logical-operation-id, request-hash mismatch
//! refusal (OPERATION_REQUEST_MISMATCH), in-progress nodes never
//! starting a duplicate execution, completed leaves never
//! re-executing, and the checkStep 4C attestation rule.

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
            std::env::temp_dir().join(format!("molecule-w3-test-{}-{}", std::process::id(), n));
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

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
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
    /// node rows / outbox events).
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

fn notify(key: &str) -> Value {
    json!({"key": key, "type": "notification.send", "params": {"to": ["op1"], "title": "w3", "body": "w3"}})
}

fn relay(key: &str, max_attempts: i64) -> Value {
    json!({"key": key, "type": "relay.job.submit", "params": {"capability": "inventory.collect"}, "maxAttempts": max_attempts})
}

fn create_def(rpc: &mut Rpc, admin: &str, id: &str, steps: Value) {
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": id,
            "name": format!("W3 test definition {id}"),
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

/// A definition whose then-branch runs a local check step and then
/// waits: the wait keeps the branch (and its condition) incomplete,
/// so the check leaf stays reachable for the retry tests below,
/// which inject a retryable failure into the completed leaf's node
/// row (test setup, like the kill tests inject crashes) and assert
/// the retry mechanics — the failure classification itself is not
/// under test here. `checkConflicts` is a local-only action (Gate 2
/// §2.2), so its retry is allowed; the window is supplied in the
/// step params.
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

fn make_change(rpc: &mut Rpc, op: &str) -> Value {
    rpc.ok(
        "itsm.change.create",
        json!({
            "sessionId": op,
            "title": "W3 test change",
            "changeType": "normal",
            "noCi": true,
            "noCiReason": "W3 retry test needs a change row; no device is involved",
        }),
    )
}

#[test]
fn w3_validation_refusals_end_to_end() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // NB-1: Relay maxAttempts > 1 refused.
    let (code, message) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin, "id": "wf-w3-relay-retry",
            "name": "W3 relay retry", "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [relay("r", 3)],
        }),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(message.contains("ADAPTER_NOT_RETRYABLE"), "{message}");
    // Gate 2 §2.4: Relay inside a loop refused.
    let (code, message) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin, "id": "wf-w3-relay-loop",
            "name": "W3 relay loop", "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [{"key": "loop1", "type": "control.loop", "items": ["a"], "body": [relay("r", 1)]}],
        }),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        message.contains("ADAPTER_NOT_RETRYABLE_IN_LOOP"),
        "{message}"
    );
    // NB-1 refuses only Relay in re-execution scopes:
    // notification.send inside a parallel branch SAVES — one effect
    // per branch is the intended effect; re-execution of the same
    // node is stopped by the dispatch refusal (attempt > 1).
    create_def(
        &mut rpc,
        &admin,
        "wf-w3-notify-par-ok",
        json!([{"key": "par1", "type": "control.parallel", "branches": [{"key": "a", "steps": [notify("n")]}]}]),
    );
    // Positive controls: Relay maxAttempts 1 at top level and inside
    // a condition saves fine; a local action inside a loop saves fine.
    create_def(
        &mut rpc,
        &admin,
        "wf-w3-ok",
        json!([
            relay("r", 1),
            {"key": "gate", "type": "control.condition",
             "condition": {"field": "inputs.ok", "op": "==", "value": true},
             "then": [notify("n")], "else": []},
            {"key": "loop1", "type": "control.loop", "items": ["a"],
             "body": [{"key": "c", "type": "itsm.change.checkConflicts", "params": {"changeId": "chg-x"}, "maxAttempts": 3}]},
        ]),
    );
}

#[test]
fn w3_retry_keeps_same_logical_operation_id() {
    let mut rpc = Rpc::new();
    let (admin, op) = rpc.users();
    let ch = make_change(&mut rpc, &op);
    let change_id = ch["id"].as_str().unwrap().to_string();
    create_def(
        &mut rpc,
        &admin,
        "wf-w3-retry-id",
        check_then_wait_def(&change_id),
    );
    let started = start(&mut rpc, &admin, "wf-w3-retry-id", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let leaf_path = "steps.gate.then.steps.check";
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::node(&desc, leaf_path).unwrap();
    assert_eq!(leaf["status"], "completed");
    assert_eq!(leaf["attempt"], 1);
    let logical_id = leaf["logicalOperationId"].as_str().unwrap().to_string();
    assert!(!logical_id.is_empty(), "the first dispatch mints the id");
    // Inject a retryable failure into the leaf's node row (test
    // setup): failed, one attempt used, backoff already elapsed.
    // The stored input_ref and logical_operation_id are untouched.
    rpc.db()
        .execute(
            "UPDATE workflow_exec_nodes SET status = 'failed', attempt = 1, next_attempt_at = '2020-01-01T00:00:00Z', error_code = 'WORKER_ERROR' WHERE instance_id = ?1 AND node_path = ?2",
            params![instance_id, leaf_path],
        )
        .unwrap();
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "waiting");
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::node(&desc, leaf_path).unwrap();
    assert_eq!(leaf["status"], "completed");
    assert_eq!(leaf["attempt"], 2, "the step retried");
    assert_eq!(
        leaf["logicalOperationId"].as_str().unwrap(),
        logical_id,
        "a retry keeps the same logical_operation_id"
    );
    // The retry really re-executed the check leaf (a second
    // step_started event for that step key).
    let started_count: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.workflow.step_started' AND entity_id = ?1 AND payload_json LIKE '%\"stepKey\":\"check\"%'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(started_count, 2);
}

#[test]
fn w3_request_hash_mismatch_refused() {
    let mut rpc = Rpc::new();
    let (admin, op) = rpc.users();
    let ch = make_change(&mut rpc, &op);
    let change_id = ch["id"].as_str().unwrap().to_string();
    create_def(
        &mut rpc,
        &admin,
        "wf-w3-hash",
        check_then_wait_def(&change_id),
    );
    let started = start(&mut rpc, &admin, "wf-w3-hash", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let leaf_path = "steps.gate.then.steps.check";
    // Inject a retryable failure AND tamper with the stored request:
    // the next retry would present a different request under the
    // same logical operation id.
    rpc.db()
        .execute(
            "UPDATE workflow_exec_nodes SET status = 'failed', attempt = 1, input_ref = '{\"changeId\":\"chg-other\",\"scheduledEnd\":\"2027-06-01T02:00:00Z\",\"scheduledStart\":\"2027-06-01T00:00:00Z\"}', next_attempt_at = '2020-01-01T00:00:00Z', error_code = 'WORKER_ERROR' WHERE instance_id = ?1 AND node_path = ?2",
            params![instance_id, leaf_path],
        )
        .unwrap();
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "failed");
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::node(&desc, leaf_path).unwrap();
    assert_eq!(leaf["status"], "failed");
    assert_eq!(leaf["attempt"], 1, "the mismatched request never executed");
    assert_eq!(
        leaf["errorCode"].as_str().unwrap(),
        "OPERATION_REQUEST_MISMATCH"
    );
}

#[test]
fn w3_running_leaf_not_duplicated() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w3-running",
        json!([
            {"key": "gate", "type": "control.condition",
             "condition": {"field": "inputs.ok", "op": "==", "value": true},
             "then": [{"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}}],
             "else": []},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w3-running", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let wait_path = "steps.gate.then.steps.wait-go";
    // Simulate a concurrent executor holding the wait leaf: the row
    // is 'running' with a live lease.
    rpc.db()
        .execute(
            "UPDATE workflow_exec_nodes SET status = 'running', lease_expires_at = '2999-01-01T00:00:00Z' WHERE instance_id = ?1 AND node_path = ?2",
            params![instance_id, wait_path],
        )
        .unwrap();
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "waiting");
    let desc = rpc.describe(&admin, &instance_id);
    let wait = Rpc::node(&desc, wait_path).unwrap();
    assert_eq!(wait["status"], "running");
    assert_eq!(
        wait["attempt"], 1,
        "the in-progress leaf must not start again"
    );
    let started_count: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.workflow.step_started' AND entity_id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(started_count, 1, "no duplicate execution started");
    // An expired lease is fail-closed, never a blind re-execute.
    rpc.db()
        .execute(
            "UPDATE workflow_exec_nodes SET lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?1 AND node_path = ?2",
            params![instance_id, wait_path],
        )
        .unwrap();
    let (code, message) = rpc.err(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(message.contains("expired lease"), "{message}");
}

#[test]
fn w3_completed_leaf_not_reexecuted() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w3-done",
        json!([
            {"key": "gate", "type": "control.condition",
             "condition": {"field": "inputs.ok", "op": "==", "value": true},
             "then": [notify("notify-item")],
             "else": []},
            {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w3-done", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let sent_before: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'itsm.notification.sent' AND entity_id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sent_before, 1);
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "waiting");
    let sent_after: i64 = rpc
        .db()
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'itsm.notification.sent' AND entity_id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sent_after, 1, "the completed leaf must not send again");
    let desc = rpc.describe(&admin, &instance_id);
    let done = Rpc::node(&desc, "steps.gate.then.steps.notify-item").unwrap();
    assert_eq!(done["status"], "completed");
    assert_eq!(done["attempt"], 1);
}

#[test]
fn w3_checkstep_retry_needs_attestation() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w3-attest",
        json!([notify("n"), {"key": "w", "type": "wait.signal", "params": {"signalName": "go"}}]),
    );
    let started = start(&mut rpc, &admin, "wf-w3-attest", json!({}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    // Quarantine the notification step as state-check.
    rpc.db()
        .execute(
            "UPDATE workflow_steps SET status = 'state-check' WHERE instance_id = ?1 AND step_key = 'n'",
            params![instance_id],
        )
        .unwrap();
    // Retry with no note: refused — the step declares
    // idempotencySupport "none", so a manual retry needs the
    // operator's attestation (4C).
    let (code, message) = rpc.err(
        "workflow.checkStep",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "n", "outcome": "retry", "note": ""}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(message.contains("attestation"), "{message}");
    // Retry with the attestation: accepted.
    let checked = rpc.ok(
        "workflow.checkStep",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "n", "outcome": "retry", "note": "verified the notification was not delivered; safe to retry"}),
    );
    assert_eq!(checked["status"], "running");
    let (status, attempt): (String, i64) = rpc
        .db()
        .query_row(
            "SELECT status, attempt FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'n'",
            params![instance_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(status, "completed");
    assert_eq!(attempt, 1);
}
