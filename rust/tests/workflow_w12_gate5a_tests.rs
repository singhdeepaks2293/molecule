//! W12 Gate 5A structural stress tests over the real stdio NDJSON
//! JSON-RPC transport (Rpc harness copied from workflow_w2_tests.rs).
//! Each test spawns a fresh engine binary with its own temporary
//! data directory; tests are serialised inside this binary so the
//! heavy cases (500 steps, 1,000 loop iterations) do not contend
//! with each other for CPU.
//!
//! Boundaries under test (workflow.rs constants):
//!   * MAX_NESTING_DEPTH = 12 control containers (13 refused)
//!   * MAX_DEFINITION_STEPS = 500 nodes, steps + compensation,
//!     containers included (501 refused)
//!   * MAX_LOOP_ITERATIONS = 1,000 (1,001 refused)
//!   * MAX_PARALLEL_BRANCHES = 8 per parallel node (9 refused)
//!   * MAX_DEFINITION_BYTES = 256 KiB serialized steps value
//!     (at-limit accepted, limit + 1 refused)
//!   * advance guard = 100 units per advance call: the tree
//!     interpreter pauses gracefully (instance stays `running`) and
//!     `workflow.advance` resumes it, so a 500-step definition and a
//!     1,000-iteration loop complete over several calls. One
//!     parallel pass (one leaf per branch) counts as ONE guard unit.
//!
//! Two tests are characterisations of known defects, asserting the
//! current behaviour so the suite stays green; flip their
//! assertions when the defects are fixed:
//!   * gate5a_depth_cap_counts_containers_not_leaves
//!   * gate5a_flat_path_guard_pauses_gracefully

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

static COUNTER: AtomicU64 = AtomicU64::new(0);
static SERIAL: Mutex<()> = Mutex::new(());

/// Serialise the stress tests within this binary (heavy cases).
fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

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
        let dir = std::env::temp_dir().join(format!(
            "molecule-w12-gate5a-test-{}-{}",
            std::process::id(),
            n
        ));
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

    /// Direct read-only access to the engine's SQLite file.
    fn db(&self) -> Connection {
        Connection::open(self.dir.join("molecule.db")).unwrap()
    }

    fn db_i64(&self, sql: &str, instance_id: &str) -> i64 {
        self.db()
            .query_row(sql, params![instance_id], |r| r.get(0))
            .unwrap()
    }

    fn executed_steps(&self, instance_id: &str) -> i64 {
        self.db_i64(
            "SELECT executed_steps FROM workflow_instances WHERE id = ?1",
            instance_id,
        )
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Cheap action leaf (recipient is the admin user created above).
fn notify(key: &str) -> Value {
    json!({"key": key, "type": "notification.send",
           "params": {"to": ["admin"], "title": "gate5a", "body": "gate5a"}})
}

/// Cheap control leaf.
fn set_var(key: &str, name: &str, value: Value) -> Value {
    json!({"key": key, "type": "control.set_variable",
           "params": {"name": name, "value": value}})
}

fn def_params(admin: &str, id: &str, steps: Value) -> Value {
    json!({
        "sessionId": admin,
        "id": id,
        "name": format!("Gate 5A test definition {id}"),
        "trigger": {"eventType": "itsm.incident.created", "condition": null},
        "steps": steps,
    })
}

fn create_def(rpc: &mut Rpc, admin: &str, id: &str, steps: Value) {
    rpc.ok("workflow.definition.create", def_params(admin, id, steps));
}

fn create_def_err(rpc: &mut Rpc, admin: &str, id: &str, steps: Value) -> (String, String) {
    rpc.err("workflow.definition.create", def_params(admin, id, steps))
}

fn start(rpc: &mut Rpc, admin: &str, definition_id: &str, input: Value) -> Value {
    rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": definition_id, "input": input}),
    )
}

/// Drive an instance that paused on the advance guard to completion
/// with repeated `workflow.advance` calls. Returns the final
/// instance JSON and how many advance calls were needed.
fn advance_to_completion(
    rpc: &mut Rpc,
    admin: &str,
    started: &Value,
    max_advances: usize,
) -> (Value, usize) {
    let instance_id = started["id"].as_str().unwrap().to_string();
    let mut current = started.clone();
    let mut advances = 0;
    while current["status"] == "running" {
        assert!(
            advances < max_advances,
            "instance {instance_id} still running after {max_advances} advances"
        );
        current = rpc.ok(
            "workflow.advance",
            json!({"sessionId": admin, "instanceId": instance_id}),
        );
        advances += 1;
    }
    (current, advances)
}

/// `levels` nested control.condition containers around `leaf`.
fn nest_conditions(levels: usize, leaf: Value) -> Value {
    if levels == 0 {
        return leaf;
    }
    json!({"key": format!("c{levels}"), "type": "control.condition",
           "condition": {"field": "inputs.ok", "op": "==", "value": true},
           "then": [nest_conditions(levels - 1, leaf)],
           "else": []})
}

/// `levels` nested containers, cycling condition / loop(count 1) /
/// parallel(1 branch), around `leaf`.
fn nest_mixed(levels: usize, leaf: Value) -> Value {
    if levels == 0 {
        return leaf;
    }
    let inner = nest_mixed(levels - 1, leaf);
    match levels % 3 {
        0 => json!({"key": format!("m{levels}"), "type": "control.condition",
                    "condition": {"field": "inputs.ok", "op": "==", "value": true},
                    "then": [inner], "else": []}),
        1 => json!({"key": format!("m{levels}"), "type": "control.loop",
                    "count": 1, "body": [inner]}),
        _ => json!({"key": format!("m{levels}"), "type": "control.parallel",
                    "branches": [{"key": "only", "steps": [inner]}]}),
    }
}

/// A control.parallel with `branches` branches of `steps_per_branch`
/// set_variable leaves each (globally unique step keys).
fn parallel_of(branches: usize, steps_per_branch: usize) -> Value {
    let branches: Vec<Value> = (0..branches)
        .map(|b| {
            let steps: Vec<Value> = (0..steps_per_branch)
                .map(|i| set_var(&format!("s{b}_{i}"), &format!("v{b}"), json!(i)))
                .collect();
            json!({"key": format!("b{b}"), "steps": steps})
        })
        .collect();
    json!({"key": "par1", "type": "control.parallel", "branches": branches})
}

#[test]
fn gate5a_twelve_nesting_levels_execute_thirteen_refused() {
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    // 12 nested condition containers around a leaf: executes.
    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-nest12",
        json!([nest_conditions(12, notify("leaf"))]),
    );
    let started = start(&mut rpc, &admin, "wf-gate5a-nest12", json!({"ok": true}));
    assert_eq!(started["status"], "completed", "{started}");
    let instance_id = started["id"].as_str().unwrap();
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND kind = 'condition' AND status = 'completed'",
            instance_id,
        ),
        12
    );
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND step_key = 'leaf' AND status = 'completed'",
            instance_id,
        ),
        1
    );

    // 12 nested MIXED containers (condition/loop/parallel): executes.
    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-nest12-mixed",
        json!([nest_mixed(12, notify("leaf"))]),
    );
    let started = start(
        &mut rpc,
        &admin,
        "wf-gate5a-nest12-mixed",
        json!({"ok": true}),
    );
    assert_eq!(started["status"], "completed", "{started}");
    let instance_id = started["id"].as_str().unwrap();
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND step_key = 'leaf' AND status = 'completed'",
            instance_id,
        ),
        1
    );

    // 13 nested containers: refused at validation, either shape.
    for (id, steps) in [
        (
            "wf-gate5a-nest13",
            json!([nest_conditions(13, notify("leaf"))]),
        ),
        (
            "wf-gate5a-nest13-mixed",
            json!([nest_mixed(13, notify("leaf"))]),
        ),
    ] {
        let (code, message) = create_def_err(&mut rpc, &admin, id, steps);
        assert_eq!(code, "VALIDATION_FAILED", "{id}: {message}");
        assert!(message.contains("nesting depth of 12"), "{id}: {message}");
    }
}

#[test]
fn gate5a_depth_cap_counts_containers_not_leaves() {
    // KNOWN DEFECT (characterisation — flip when fixed):
    // MAX_NESTING_DEPTH is documented as "max nesting depth of
    // control containers" (12), but validate_control_step applies
    // the depth check to control.set_variable too, even though it
    // is a leaf. So 12 containers around a notification.send leaf
    // validate and execute (previous test), while the same 12
    // containers around a set_variable leaf are refused; only 11
    // containers fit around set_variable. The w10 unit test
    // w10_definition_nesting_depth_cap encodes the set_variable
    // behaviour as "cap counts step levels".
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    // W12 fix: 12 containers around a set_variable leaf validate
    // and execute, same as around any other leaf.
    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-nest12-setvar",
        json!([nest_conditions(12, set_var("leaf", "n", json!(1)))]),
    );
    let started = start(
        &mut rpc,
        &admin,
        "wf-gate5a-nest12-setvar",
        json!({"ok": true}),
    );
    assert_eq!(started["status"], "completed", "{started}");
}

#[test]
fn gate5a_500_step_definition_executes_501_refused() {
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    let steps = |n: usize| -> Value {
        json!((0..n)
            .map(|i| set_var(&format!("s{i}"), "n", json!(1)))
            .collect::<Vec<_>>())
    };

    // 501 nodes: refused at validation.
    let (code, message) = create_def_err(&mut rpc, &admin, "wf-gate5a-steps501", steps(501));
    assert_eq!(code, "VALIDATION_FAILED", "{message}");
    assert!(message.contains("500-step limit"), "{message}");

    // The cap counts steps + compensation combined (containers
    // included): 499 + 1 compensation validates, 500 + 1 refuses.
    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-steps499-comp1",
        json!({"steps": steps(499),
               "compensation": [set_var("undo", "undone", json!(true))]}),
    );
    let (code, message) = create_def_err(
        &mut rpc,
        &admin,
        "wf-gate5a-steps500-comp1",
        json!({"steps": steps(500),
               "compensation": [set_var("undo", "undone", json!(true))]}),
    );
    assert_eq!(code, "VALIDATION_FAILED", "{message}");
    assert!(message.contains("500-step limit"), "{message}");

    // 500 steps execute: the start advance pauses on the 100-unit
    // guard (instance stays running), repeated workflow.advance
    // resumes until completion.
    create_def(&mut rpc, &admin, "wf-gate5a-steps500", steps(500));
    let started = start(&mut rpc, &admin, "wf-gate5a-steps500", json!({}));
    assert_eq!(
        started["status"], "running",
        "start advance is guard-bounded: {started}"
    );
    let instance_id = started["id"].as_str().unwrap().to_string();
    let (done, advances) = advance_to_completion(&mut rpc, &admin, &started, 10);
    assert_eq!(done["status"], "completed", "{done}");
    assert!(advances >= 4, "500 leaves cannot fit one guard: {advances}");
    assert_eq!(rpc.executed_steps(&instance_id), 500);
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND kind = 'set_variable' AND status = 'completed'",
            &instance_id,
        ),
        500
    );
}

#[test]
fn gate5a_1000_iteration_loop_completes_1001_refused() {
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    let (code, message) = create_def_err(
        &mut rpc,
        &admin,
        "wf-gate5a-loop1001",
        json!([{"key": "loop1", "type": "control.loop", "count": 1001,
                "body": [set_var("n", "n", json!(1))]}]),
    );
    assert_eq!(code, "VALIDATION_FAILED", "{message}");
    assert!(message.contains("1000"), "{message}");

    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-loop1000",
        json!([{"key": "loop1", "type": "control.loop", "count": 1000,
                "body": [set_var("n", "n", json!(1))]}]),
    );
    let started = start(&mut rpc, &admin, "wf-gate5a-loop1000", json!({}));
    assert_eq!(
        started["status"], "running",
        "start advance is guard-bounded: {started}"
    );
    let instance_id = started["id"].as_str().unwrap().to_string();
    let (done, advances) = advance_to_completion(&mut rpc, &admin, &started, 20);
    assert_eq!(done["status"], "completed", "{done}");
    assert!(
        advances >= 9,
        "1000 leaves cannot fit one guard: {advances}"
    );
    assert_eq!(rpc.executed_steps(&instance_id), 1000);
    assert_eq!(
        rpc.db_i64(
            "SELECT completed_iterations FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND step_key = 'loop1'",
            &instance_id,
        ),
        1000
    );
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_loop_items \
             WHERE instance_id = ?1 AND loop_path = 'steps.loop1' AND status = 'completed'",
            &instance_id,
        ),
        1000
    );
    // Every iteration's leaf ran exactly once.
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND kind = 'set_variable' \
               AND status = 'completed' AND attempt = 1",
            &instance_id,
        ),
        1000
    );
}

#[test]
fn gate5a_8_parallel_branches_complete_9_refused() {
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    // 9 branches: refused at validation.
    let (code, message) = create_def_err(
        &mut rpc,
        &admin,
        "wf-gate5a-par9",
        json!([parallel_of(9, 1)]),
    );
    assert_eq!(code, "VALIDATION_FAILED", "{message}");
    assert!(message.contains("8-branch cap"), "{message}");

    // 8 branches x 3 leaves: completes in the start advance.
    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-par8",
        json!([parallel_of(8, 3)]),
    );
    let started = start(&mut rpc, &admin, "wf-gate5a-par8", json!({}));
    assert_eq!(started["status"], "completed", "{started}");
    let instance_id = started["id"].as_str().unwrap();
    assert_eq!(rpc.executed_steps(instance_id), 24);
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND kind = 'branch' AND status = 'completed'",
            instance_id,
        ),
        8
    );

    // 8 branches x 25 leaves = 200 leaves also complete in ONE
    // advance: a parallel pass (one leaf per branch) counts as a
    // single unit of the 100-unit advance guard, so the guard
    // bounds passes, not leaves, inside control.parallel.
    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-par8x25",
        json!([parallel_of(8, 25)]),
    );
    let started = start(&mut rpc, &admin, "wf-gate5a-par8x25", json!({}));
    assert_eq!(started["status"], "completed", "{started}");
    assert_eq!(rpc.executed_steps(started["id"].as_str().unwrap()), 200);
}

#[test]
fn gate5a_max_definition_size_at_limit_ok_over_refused() {
    // MAX_DEFINITION_BYTES = 256 KiB, measured in validate_steps on
    // the serialized steps value (legacy array here; the canonical
    // molecule-flow/1 envelope is measured whole). Pad a
    // set_variable string value so the serialized steps array is
    // exactly at the limit, then one byte over. Definitions are
    // only created (validated), never started: the padded value
    // would breach the 4 KiB variable cap at execution.
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    const MAX_DEFINITION_BYTES: usize = 256 * 1024;
    let sized = |total: usize| -> Value {
        let probe = json!([set_var("s", "big", json!(""))]);
        let base = probe.to_string().len();
        json!([set_var("s", "big", json!("x".repeat(total - base)))])
    };
    let at_limit = sized(MAX_DEFINITION_BYTES);
    assert_eq!(at_limit.to_string().len(), MAX_DEFINITION_BYTES);
    create_def(&mut rpc, &admin, "wf-gate5a-size-at-limit", at_limit);

    let over = sized(MAX_DEFINITION_BYTES + 1);
    assert_eq!(over.to_string().len(), MAX_DEFINITION_BYTES + 1);
    let (code, message) = create_def_err(&mut rpc, &admin, "wf-gate5a-size-over", over);
    assert_eq!(code, "VALIDATION_FAILED", "{message}");
    assert!(message.contains("262144-byte size limit"), "{message}");
}

#[test]
fn gate5a_parallel_in_loop_in_condition() {
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    // condition -> loop(count 3) -> parallel(8 branches), with an
    // else leaf. Then path: 3 iterations x 8 branch leaves = 24.
    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-par-in-loop-in-cond",
        json!([
            {"key": "check", "type": "control.condition",
             "condition": {"field": "inputs.ok", "op": "==", "value": true},
             "then": [
                {"key": "loop1", "type": "control.loop", "count": 3,
                 "body": [parallel_of(8, 1)]}
             ],
             "else": [notify("notify-else")]}
        ]),
    );
    let started = start(
        &mut rpc,
        &admin,
        "wf-gate5a-par-in-loop-in-cond",
        json!({"ok": true}),
    );
    assert_eq!(started["status"], "completed", "{started}");
    let instance_id = started["id"].as_str().unwrap();
    assert_eq!(rpc.executed_steps(instance_id), 24);
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND kind = 'branch' AND status = 'completed'",
            instance_id,
        ),
        24
    );
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND step_key = 'notify-else' AND status = 'skipped'",
            instance_id,
        ),
        1
    );

    // Else path: only the else leaf executes; the loop subtree is
    // recorded skipped and never runs.
    let started = start(
        &mut rpc,
        &admin,
        "wf-gate5a-par-in-loop-in-cond",
        json!({"ok": false}),
    );
    assert_eq!(started["status"], "completed", "{started}");
    let instance_id = started["id"].as_str().unwrap();
    assert_eq!(rpc.executed_steps(instance_id), 1);
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND step_key = 'notify-else' AND status = 'completed'",
            instance_id,
        ),
        1
    );
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_loop_items WHERE instance_id = ?1",
            instance_id,
        ),
        0
    );
}

#[test]
fn gate5a_condition_in_loop_in_parallel() {
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    // parallel(4 branches) -> loop(count 5) -> condition.
    // 4 x 5 = 20 leaves on the then path.
    let branches: Vec<Value> = (0..4)
        .map(|b| {
            json!({"key": format!("b{b}"), "steps": [
                {"key": format!("loop{b}"), "type": "control.loop", "count": 5,
                 "body": [
                    {"key": format!("cond{b}"), "type": "control.condition",
                     "condition": {"field": "inputs.ok", "op": "==", "value": true},
                     "then": [set_var(&format!("leaf{b}"), &format!("v{b}"), json!(1))],
                     "else": [notify(&format!("alt{b}"))]}
                 ]}
            ]})
        })
        .collect();
    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-cond-in-loop-in-par",
        json!([{"key": "par1", "type": "control.parallel", "branches": branches}]),
    );
    let started = start(
        &mut rpc,
        &admin,
        "wf-gate5a-cond-in-loop-in-par",
        json!({"ok": true}),
    );
    assert_eq!(started["status"], "completed", "{started}");
    let instance_id = started["id"].as_str().unwrap();
    assert_eq!(rpc.executed_steps(instance_id), 20);
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND kind = 'loop' AND status = 'completed' \
               AND completed_iterations = 5",
            instance_id,
        ),
        4
    );
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND kind = 'leaf' AND status = 'completed'",
            instance_id,
        ),
        0,
        "else notify leaves never ran"
    );
}

#[test]
fn gate5a_loop_in_loop_at_guard_boundary() {
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    // 10 x 10 = 100 leaves: exactly one advance guard. The start
    // advance executes all 100 leaves but still pauses (guard
    // exhausted) with the instance running; one more advance walks
    // the completed tree and completes the containers/instance.
    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-loop-in-loop",
        json!([
            {"key": "outer", "type": "control.loop", "count": 10,
             "body": [
                {"key": "inner", "type": "control.loop", "count": 10,
                 "body": [set_var("n", "n", json!(1))]}
             ]}
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-gate5a-loop-in-loop", json!({}));
    assert_eq!(started["status"], "running", "{started}");
    let instance_id = started["id"].as_str().unwrap().to_string();
    assert_eq!(rpc.executed_steps(&instance_id), 100);
    let (done, advances) = advance_to_completion(&mut rpc, &admin, &started, 5);
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(advances, 1);
    assert_eq!(rpc.executed_steps(&instance_id), 100);
    assert_eq!(
        rpc.db_i64(
            "SELECT completed_iterations FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND step_key = 'outer'",
            &instance_id,
        ),
        10
    );
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_exec_nodes \
             WHERE instance_id = ?1 AND step_key = 'inner' \
               AND status = 'completed' AND completed_iterations = 10",
            &instance_id,
        ),
        10
    );
}

#[test]
fn gate5a_wide_and_deep_combination() {
    // A definition near several caps at once, still inside all of
    // them: parallel(8) -> loop(10) -> condition -> set_variable
    // (80 leaves), plus a 9-deep condition chain beside it.
    // Node count: 1 + 8*(loop+condition+leaf+else leaf) + 9 + 1
    // = 43, well under the 500-step cap; depth 4 and 10.
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    let branches: Vec<Value> = (0..8)
        .map(|b| {
            json!({"key": format!("b{b}"), "steps": [
                {"key": format!("loop{b}"), "type": "control.loop", "count": 10,
                 "body": [
                    {"key": format!("cond{b}"), "type": "control.condition",
                     "condition": {"field": "inputs.ok", "op": "==", "value": true},
                     "then": [set_var(&format!("leaf{b}"), &format!("v{b}"), json!(1))],
                     "else": [notify(&format!("alt{b}"))]}
                 ]}
            ]})
        })
        .collect();
    create_def(
        &mut rpc,
        &admin,
        "wf-gate5a-wide-deep",
        json!([
            {"key": "par1", "type": "control.parallel", "branches": branches},
            nest_conditions(9, notify("deep-leaf")),
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-gate5a-wide-deep", json!({"ok": true}));
    let (done, _advances) = advance_to_completion(&mut rpc, &admin, &started, 5);
    assert_eq!(done["status"], "completed", "{done}");
    let instance_id = started["id"].as_str().unwrap();
    // 80 branch leaves + 1 deep notify leaf.
    assert_eq!(rpc.executed_steps(instance_id), 81);
}

#[test]
fn gate5a_flat_path_guard_pauses_gracefully() {
    // KNOWN DEFECT (characterisation — flip when fixed): a flat
    // definition (no control steps, legacy path) longer than the
    // 100-step advance guard makes workflow.start itself ERROR
    // (UNKNOWN, "advance loop exceeded 100 steps") after executing
    // 100 steps, instead of pausing gracefully like the tree
    // interpreter. The instance is left running and the caller
    // never receives its id from the start response — it must be
    // recovered via workflow.listInstances — after which
    // workflow.advance completes it. A valid 101..500-step flat
    // definition therefore cannot be started cleanly.
    let _serial = serial();
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();

    let steps: Vec<Value> = (0..101).map(|i| notify(&format!("n{i}"))).collect();
    create_def(&mut rpc, &admin, "wf-gate5a-flat101", json!(steps));

    // W12 fix: start pauses gracefully (running, id returned).
    let started = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-gate5a-flat101", "input": {}}),
    );
    assert_eq!(started["status"], "running", "{started}");
    let instance_id = started["id"].as_str().unwrap().to_string();
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_steps \
             WHERE instance_id = ?1 AND status = 'completed'",
            &instance_id,
        ),
        100
    );

    // One advance finishes the remaining step and completes.
    let done = rpc.ok(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(
        rpc.db_i64(
            "SELECT COUNT(*) FROM workflow_steps \
             WHERE instance_id = ?1 AND status = 'completed'",
            &instance_id,
        ),
        101
    );
}
