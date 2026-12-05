//! Integration tests for Automation Studio Phase 2 W2 (interpreter
//! core) over the real stdio NDJSON JSON-RPC transport. Each test
//! spawns a fresh engine binary with its own temporary data
//! directory. Covers: control.condition (then/else + recorded
//! decision + missing-field failure), control.loop (items, count,
//! empty input, resume never re-executes completed iterations),
//! control.parallel (interleaved, failFast true/false, discard),
//! control.set_variable (vars.* + condition reads it),
//! control.wait_approval refused at validation, D-14 inputs row
//! (manual start stores NULL trigger_event_id), caps (1,000
//! iterations, 8 branches), global key uniqueness, and
//! interpreter_version (OD-15).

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
            std::env::temp_dir().join(format!("molecule-w2-test-{}-{}", std::process::id(), n));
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
    /// node rows / decisions / loop items / inputs).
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
    json!({"key": key, "type": "notification.send", "params": {"to": ["op1"], "title": "w2", "body": "w2"}})
}

fn create_def(rpc: &mut Rpc, admin: &str, id: &str, steps: Value) {
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": id,
            "name": format!("W2 test definition {id}"),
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

#[test]
fn w2_condition_then_branch_records_decision() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-cond-then",
        json!([
            {"key": "check", "type": "control.condition",
             "condition": {"field": "inputs.env", "op": "==", "value": "prod"},
             "then": [notify("notify-prod")],
             "else": [notify("notify-dev")]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w2-cond-then", json!({"env": "prod"}));
    assert_eq!(started["status"], "completed");
    assert_eq!(started["interpreterVersion"], "1.0");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    // The condition node recorded the decision (then branch).
    let cond = Rpc::node(&desc, "steps.check").expect("condition node");
    assert_eq!(cond["status"], "completed");
    assert_eq!(cond["selectedBranch"], "then");
    assert!(cond["decisionId"].is_string());
    // The then leaf ran; the else leaf was recorded as skipped.
    assert_eq!(
        Rpc::node(&desc, "steps.check.then.steps.notify-prod").unwrap()["status"],
        "completed"
    );
    assert_eq!(
        Rpc::node(&desc, "steps.check.else.steps.notify-dev").unwrap()["status"],
        "skipped"
    );
    // The decision row itself (condition + hash, never the values).
    let db = rpc.db();
    let (selected, hash): (String, String) = db
        .query_row(
            "SELECT selected_branch, input_hash FROM workflow_branch_decisions WHERE instance_id = ?1 AND node_path = 'steps.check'",
            params![instance_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(selected, "then");
    assert_eq!(hash.len(), 64, "input_hash is a SHA-256 hex digest");
}

#[test]
fn w2_condition_else_branch() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-cond-else",
        json!([
            {"key": "check", "type": "control.condition",
             "condition": {"field": "inputs.env", "op": "==", "value": "prod"},
             "then": [notify("notify-prod")],
             "else": [notify("notify-dev")]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w2-cond-else", json!({"env": "dev"}));
    assert_eq!(started["status"], "completed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, "steps.check").unwrap()["selectedBranch"],
        "else"
    );
    assert_eq!(
        Rpc::node(&desc, "steps.check.else.steps.notify-dev").unwrap()["status"],
        "completed"
    );
    assert_eq!(
        Rpc::node(&desc, "steps.check.then.steps.notify-prod").unwrap()["status"],
        "skipped"
    );
}

#[test]
fn w2_condition_missing_field_fails_no_default_branch() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-cond-missing",
        json!([
            {"key": "check", "type": "control.condition",
             "condition": {"field": "inputs.nope", "op": "==", "value": "x"},
             "then": [notify("notify-then")],
             "else": [notify("notify-else")]},
        ]),
    );
    let started = start(
        &mut rpc,
        &admin,
        "wf-w2-cond-missing",
        json!({"env": "prod"}),
    );
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    let cond = Rpc::node(&desc, "steps.check").expect("condition node");
    assert_eq!(cond["status"], "failed");
    assert_eq!(cond["errorCode"], "CONDITION_EVAL_FAILED");
    // Neither branch ran (no default branch).
    assert!(Rpc::node(&desc, "steps.check.then.steps.notify-then").is_none());
    assert!(Rpc::node(&desc, "steps.check.else.steps.notify-else").is_none());
}

#[test]
fn w2_loop_runs_each_item_once_with_keyed_output() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-loop",
        json!([
            {"key": "loop1", "type": "control.loop",
             "items": ["a", "b", "c"],
             "body": [notify("notify-item")]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w2-loop", json!({}));
    assert_eq!(started["status"], "completed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    let loop_node = Rpc::node(&desc, "steps.loop1").expect("loop node");
    assert_eq!(loop_node["status"], "completed");
    assert_eq!(loop_node["itemCount"], 3);
    assert_eq!(loop_node["completedIterations"], 3);
    assert_eq!(loop_node["emptyInput"], false);
    // Per-iteration identity: each iteration's leaf completed once.
    for i in 0..3 {
        let leaf = Rpc::node(
            &desc,
            &format!("steps.loop1.iterations[{i}].steps.notify-item"),
        )
        .unwrap_or_else(|| panic!("iteration {i} leaf missing"));
        assert_eq!(leaf["status"], "completed");
        assert_eq!(leaf["attempt"], 1);
    }
    // Keyed output map (item_key -> iteration output).
    let output: Value = serde_json::from_str(loop_node["outputRef"].as_str().unwrap()).unwrap();
    assert!(output["a"]["notify-item"].is_string());
    assert!(output["b"]["notify-item"].is_string());
    assert!(output["c"]["notify-item"].is_string());
    // Loop item rows.
    let db = rpc.db();
    let n: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM workflow_loop_items WHERE instance_id = ?1 AND loop_path = 'steps.loop1' AND status = 'completed'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 3);
}

#[test]
fn w2_loop_empty_input_completes_immediately() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-loop-empty",
        json!([
            {"key": "loop1", "type": "control.loop", "items": [], "body": [notify("notify-item")]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w2-loop-empty", json!({}));
    assert_eq!(started["status"], "completed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    let loop_node = Rpc::node(&desc, "steps.loop1").expect("loop node");
    assert_eq!(loop_node["status"], "completed");
    assert_eq!(loop_node["itemCount"], 0);
    assert_eq!(loop_node["completedIterations"], 0);
    assert_eq!(loop_node["emptyInput"], true);
}

#[test]
fn w2_loop_count_form() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-loop-count",
        json!([
            {"key": "loop1", "type": "control.loop", "count": 2, "body": [notify("notify-item")]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w2-loop-count", json!({}));
    assert_eq!(started["status"], "completed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, "steps.loop1").unwrap()["completedIterations"],
        2
    );
}

#[test]
fn w2_loop_resume_never_reexecutes_completed_iterations() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-loop-resume",
        json!([
            {"key": "loop1", "type": "control.loop",
             "items": ["a", "b"],
             "body": [
                {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
                notify("notify-item"),
             ]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w2-loop-resume", json!({}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    // Iteration 0 waits for the signal.
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, "steps.loop1.iterations[0].steps.wait-go").unwrap()["status"],
        "waiting"
    );
    // First signal: iteration 0's notify runs, iteration 1 waits.
    let sig = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
    );
    assert_eq!(sig["status"], "waiting");
    let desc = rpc.describe(&admin, &instance_id);
    let it0_notify = Rpc::node(&desc, "steps.loop1.iterations[0].steps.notify-item").unwrap();
    assert_eq!(it0_notify["status"], "completed");
    assert_eq!(
        it0_notify["attempt"], 1,
        "iteration 0 leaf ran exactly once"
    );
    assert_eq!(
        Rpc::node(&desc, "steps.loop1.iterations[1].steps.wait-go").unwrap()["status"],
        "waiting"
    );
    // Second signal: iteration 1 completes, the loop completes.
    let sig = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
    );
    assert_eq!(sig["status"], "completed");
    let desc = rpc.describe(&admin, &instance_id);
    let it1_notify = Rpc::node(&desc, "steps.loop1.iterations[1].steps.notify-item").unwrap();
    assert_eq!(it1_notify["status"], "completed");
    assert_eq!(it1_notify["attempt"], 1);
    // Iteration 0 was NOT re-executed (still exactly one attempt).
    let it0_notify = Rpc::node(&desc, "steps.loop1.iterations[0].steps.notify-item").unwrap();
    assert_eq!(it0_notify["attempt"], 1);
    assert_eq!(
        Rpc::node(&desc, "steps.loop1").unwrap()["completedIterations"],
        2
    );
}

#[test]
fn w2_parallel_interleaved_both_complete_keyed_map() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-par",
        json!([
            {"key": "par1", "type": "control.parallel",
             "branches": [
                {"key": "a", "steps": [notify("notify-a")]},
                {"key": "b", "steps": [notify("notify-b")]},
             ]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w2-par", json!({}));
    assert_eq!(started["status"], "completed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    let par = Rpc::node(&desc, "steps.par1").expect("parallel node");
    assert_eq!(par["status"], "completed");
    let output: Value = serde_json::from_str(par["outputRef"].as_str().unwrap()).unwrap();
    assert_eq!(output["executionMode"], "interleaved-v1");
    assert_eq!(output["branches"]["a"]["status"], "completed");
    assert!(output["branches"]["a"]["output_ref"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
    assert_eq!(output["branches"]["b"]["status"], "completed");
    assert!(output["branches"]["b"]["output_ref"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
    // Branch node rows.
    assert_eq!(
        Rpc::node(&desc, "steps.par1.branches.a").unwrap()["status"],
        "completed"
    );
    assert_eq!(
        Rpc::node(&desc, "steps.par1.branches.b").unwrap()["status"],
        "completed"
    );
}

#[test]
fn w2_parallel_failfast_cancels_other_branch() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-par-ff",
        json!([
            {"key": "par1", "type": "control.parallel",
             "branches": [
                {"key": "a", "steps": [{"key": "doomed", "type": "human.task", "params": {}}]},
                {"key": "b", "steps": [notify("notify-b")]},
             ]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w2-par-ff", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    let par = Rpc::node(&desc, "steps.par1").expect("parallel node");
    assert_eq!(par["status"], "failed");
    assert_eq!(par["errorCode"], "PARALLEL_BRANCH_FAILED");
    // Branch a failed; branch b was cancelled before it ran.
    assert_eq!(
        Rpc::node(&desc, "steps.par1.branches.a").unwrap()["status"],
        "failed"
    );
    assert_eq!(
        Rpc::node(&desc, "steps.par1.branches.b").unwrap()["status"],
        "cancelled"
    );
    assert!(
        Rpc::node(&desc, "steps.par1.branches.b.steps.notify-b").is_none(),
        "cancelled branch never executed a step"
    );
}

#[test]
fn w2_parallel_failfast_false_runs_all_branches_retains_outputs() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-par-noff",
        json!([
            {"key": "par1", "type": "control.parallel", "failFast": false,
             "branches": [
                {"key": "a", "steps": [{"key": "doomed", "type": "human.task", "params": {}}]},
                {"key": "b", "steps": [notify("notify-b")]},
             ]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w2-par-noff", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    let par = Rpc::node(&desc, "steps.par1").expect("parallel node");
    assert_eq!(par["status"], "failed");
    assert_eq!(par["errorCode"], "PARALLEL_BRANCH_FAILED");
    // Branch b still ran to completion and its output is retained.
    assert_eq!(
        Rpc::node(&desc, "steps.par1.branches.b").unwrap()["status"],
        "completed"
    );
    let output: Value = serde_json::from_str(par["outputRef"].as_str().unwrap()).unwrap();
    assert_eq!(output["branches"]["a"]["status"], "failed");
    assert_eq!(
        output["branches"]["a"]["error_code"],
        "UNSUPPORTED_CAPABILITY"
    );
    assert_eq!(output["branches"]["b"]["status"], "completed");
    assert!(output["branches"]["b"]["output_ref"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
}

#[test]
fn w2_set_variable_stores_and_condition_reads_it() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w2-setvar",
        json!([
            {"key": "set-mode", "type": "control.set_variable",
             "params": {"name": "mode", "value": "prod"}},
            {"key": "check", "type": "control.condition",
             "condition": {"field": "vars.mode", "op": "==", "value": "prod"},
             "then": [notify("notify-prod")],
             "else": [notify("notify-dev")]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-w2-setvar", json!({}));
    assert_eq!(started["status"], "completed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(desc["variables"]["mode"], "prod");
    assert_eq!(
        Rpc::node(&desc, "steps.check").unwrap()["selectedBranch"],
        "then"
    );
    assert_eq!(
        Rpc::node(&desc, "steps.check.then.steps.notify-prod").unwrap()["status"],
        "completed"
    );
    // The variable row records its setter node.
    let db = rpc.db();
    let set_by: String = db
        .query_row(
            "SELECT set_by_node_path FROM workflow_variables WHERE instance_id = ?1 AND name = 'mode'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(set_by, "steps.set-mode");
}

#[test]
fn w2_wait_approval_refused_at_validation() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let (code, message) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-w2-wait-approval",
            "name": "W2 wait_approval refusal",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [
                {"key": "wait-approval", "type": "control.wait_approval", "params": {}},
            ],
        }),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(message.contains("control.wait_approval"), "{message}");
    assert!(message.contains("OD-10"), "{message}");
}

#[test]
fn w2_inputs_row_d14_manual_start_null_trigger() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(&mut rpc, &admin, "wf-w2-d14", json!([notify("notify-1")]));
    // Manual start with no triggerEventId: the instances row mints
    // `manual-<uuid>` (its own contract), but the immutable inputs
    // row stores NULL — no synthetic id is invented.
    let started = start(&mut rpc, &admin, "wf-w2-d14", json!({"env": "prod"}));
    let instance_id = started["id"].as_str().unwrap().to_string();
    assert!(started["triggerEventId"]
        .as_str()
        .unwrap()
        .starts_with("manual-"));
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(desc["inputs"]["triggerEventId"], Value::Null);
    assert_eq!(desc["inputs"]["input"]["env"], "prod");
    assert_eq!(desc["inputs"]["definitionId"], "wf-w2-d14");
    assert_eq!(desc["inputs"]["definitionVersion"], 1);
    // A caller-supplied triggerEventId IS recorded (it is real).
    let started2 = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-w2-d14", "triggerEventId": "evt-real-1", "input": {}}),
    );
    let instance_id2 = started2["id"].as_str().unwrap().to_string();
    let desc2 = rpc.describe(&admin, &instance_id2);
    assert_eq!(desc2["inputs"]["triggerEventId"], "evt-real-1");
}

#[test]
fn w2_loop_max_iterations_refused() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let (code, message) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-w2-loop-cap",
            "name": "W2 loop cap",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [
                {"key": "loop1", "type": "control.loop", "count": 1001, "body": [notify("n")]},
            ],
        }),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(message.contains("1000"), "{message}");
}

#[test]
fn w2_parallel_max_branches_refused() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let branches: Vec<Value> = (0..9)
        .map(|i| json!({"key": format!("b{i}"), "steps": [notify("n")]}))
        .collect();
    let (code, message) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-w2-par-cap",
            "name": "W2 parallel cap",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [
                {"key": "par1", "type": "control.parallel", "branches": branches},
            ],
        }),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(message.contains("8"), "{message}");
}

#[test]
fn w2_duplicate_nested_key_refused() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let (code, message) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-w2-dup-key",
            "name": "W2 duplicate nested key",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [
                notify("shared"),
                {"key": "loop1", "type": "control.loop", "count": 1,
                 "body": [notify("shared")]},
            ],
        }),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(message.contains("shared"), "{message}");
}

#[test]
fn w2_unknown_action_still_refused() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let (code, _) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-w2-unknown",
            "name": "W2 unknown action",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [
                {"key": "x", "type": "control.frobnicate", "params": {}},
            ],
        }),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY");
}
