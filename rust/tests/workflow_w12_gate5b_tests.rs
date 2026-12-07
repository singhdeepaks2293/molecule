//! W12 Gate 5B: bounded execution stress + kill/resume, over the
//! real stdio NDJSON JSON-RPC transport (Rpc harness copied from
//! workflow_w2/w4/kill tests). Each test spawns a fresh engine with
//! its own temporary data directory; kill tests SIGKILL the engine
//! and restart it on the same data dir.
//!
//! Covers: nested containers (condition > parallel > loop/condition,
//! loop-in-loop, 8-branch parallel, 1,000-iteration loop), loop
//! checkpoint recovery after a kill mid-loop (guard-bounded start
//! and wait-parked iterations; completed iterations are never
//! re-executed — side effects counted in the itsm_outbox
//! `itsm.notification.sent` rows and in exec-node attempt rows),
//! parallel branch failure under failFast true (partial side
//! effects, other branches cancelled, output discarded) and
//! failFast false (all branches run, partial results retained),
//! instance-lease expiry + resume (live lease refuses with
//! INSTANCE_LEASED, lapsed lease is claimed after restart), retry
//! limits (maxAttempts exhausted, backoff honoured, no attempt
//! past the limit), the 5,000 executed-step cap breach (durable
//! failed / EXECUTED_STEP_LIMIT_EXCEEDED, compensation exempt),
//! maximum nesting depth at runtime (12 executes, 13 refused),
//! and side-effect idempotency (a retry under the same
//! logical_operation_id never duplicates a notification).
//!
//! Seeding is used ONLY where real time / volume cannot be waited
//! out, labelled in each test: instance leases are 300 s, so a
//! lease is moved into the past (engine stopped) to stand in for
//! it lapsing (W4 pattern); retry backoff timestamps are moved
//! into the past and a retryable failure is injected into a
//! completed leaf's node row (W3 pattern — no local action fails
//! retryably on demand); the executed-steps counter is seeded to
//! 4,999 (W10 unit-test pattern) instead of executing 5,000 leaves.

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
        let dir = std::env::temp_dir().join(format!(
            "molecule-w12-gate5b-test-{}-{}",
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

    fn login(&mut self, username: &str) -> String {
        self.ok(
            "auth.login",
            json!({"username": username, "password": "correct-horse-battery"}),
        )["sessionId"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn users(&mut self) -> (String, String) {
        self.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
        );
        let admin = self.login("admin");
        self.ok(
            "users.create",
            json!({"sessionId": admin, "username": "op1", "password": "correct-horse-battery", "displayName": "op1", "roles": ["Network Engineer-Operator"]}),
        );
        let op = self.login("op1");
        (admin, op)
    }

    /// Direct access to the engine's SQLite file. Writes only
    /// while the engine is stopped (lease seeding) or for the
    /// labelled W3/W10-style injections.
    fn db(&self) -> Connection {
        Connection::open(self.dir.join("molecule.db")).unwrap()
    }

    fn describe(&mut self, admin: &str, instance_id: &str) -> Value {
        self.ok(
            "workflow.describe",
            json!({"sessionId": admin, "instanceId": instance_id}),
        )
    }

    fn node<'a>(desc: &'a Value, path: &str) -> Option<&'a Value> {
        desc["execNodes"]
            .as_array()
            .and_then(|nodes| nodes.iter().find(|n| n["nodePath"] == path))
    }

    fn expect_node<'a>(desc: &'a Value, path: &str) -> &'a Value {
        Self::node(desc, path).unwrap_or_else(|| {
            let paths: Vec<&str> = desc["execNodes"]
                .as_array()
                .map(|ns| ns.iter().filter_map(|n| n["nodePath"].as_str()).collect())
                .unwrap_or_default();
            panic!("exec node {path} missing; have {paths:?}")
        })
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn notify(key: &str) -> Value {
    json!({"key": key, "type": "notification.send", "params": {"to": ["op1"], "title": "gate5b", "body": "gate5b"}})
}

fn set_var(key: &str, name: &str, value: Value) -> Value {
    json!({"key": key, "type": "control.set_variable", "params": {"name": name, "value": value}})
}

fn create_def(rpc: &mut Rpc, admin: &str, id: &str, steps: Value) {
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": id,
            "name": format!("Gate 5B test definition {id}"),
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

/// Advance until the instance is terminal. One advance executes at
/// most 100 leaves (the advance guard), so bounded-stress loops
/// need several advances; the bound here keeps a stuck instance
/// from hanging the suite.
fn advance_until_terminal(rpc: &mut Rpc, admin: &str, instance_id: &str) -> Value {
    let mut last = advance(rpc, admin, instance_id);
    for _ in 0..40 {
        if matches!(last["status"].as_str(), Some("completed" | "failed")) {
            return last;
        }
        last = advance(rpc, admin, instance_id);
    }
    panic!("instance {instance_id} not terminal after 41 advances: {last}");
}

/// Seed helper (W4 pattern): the instance lease is 300 s, so it is
/// moved into the past (engine stopped) to stand in for it lapsing.
fn expire_instance_lease(db: &Connection, instance_id: &str) {
    let n = db
        .execute(
            "UPDATE workflow_instances SET instance_lease_expires_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
    assert_eq!(n, 1, "expected exactly one instance lease to expire");
}

/// Side effects actually delivered for this instance.
fn notification_count(db: &Connection, instance_id: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'itsm.notification.sent' AND entity_id = ?1",
        params![instance_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn outbox_count(db: &Connection, instance_id: &str, event_type: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = ?2",
        params![instance_id, event_type],
        |r| r.get(0),
    )
    .unwrap()
}

fn executed_steps(db: &Connection, instance_id: &str) -> i64 {
    db.query_row(
        "SELECT executed_steps FROM workflow_instances WHERE id = ?1",
        params![instance_id],
        |r| r.get(0),
    )
    .unwrap()
}

/// (completed leaf rows, max attempt) for exec nodes under a path
/// prefix whose step key matches.
fn leaf_stats(db: &Connection, instance_id: &str, step_key: &str) -> (i64, i64) {
    db.query_row(
        "SELECT COUNT(*), COALESCE(MAX(attempt), 0) FROM workflow_exec_nodes WHERE instance_id = ?1 AND step_key = ?2 AND status = 'completed'",
        params![instance_id, step_key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}

#[test]
fn gate5b_nested_containers_condition_parallel_loop_condition() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-nested",
        json!([
            {"key": "gate", "type": "control.condition",
             "condition": {"field": "inputs.ok", "op": "==", "value": true},
             "then": [
                {"key": "par", "type": "control.parallel",
                 "branches": [
                    {"key": "a", "steps": [
                        {"key": "loop-a", "type": "control.loop", "count": 3,
                         "body": [notify("notify-a")]},
                    ]},
                    {"key": "b", "steps": [
                        {"key": "check-b", "type": "control.condition",
                         "condition": {"field": "inputs.ok", "op": "==", "value": true},
                         "then": [notify("notify-b")],
                         "else": [notify("notify-b-else")]},
                    ]},
                 ]},
                notify("notify-after"),
             ],
             "else": [notify("notify-else")]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-nested", json!({"ok": true}));
    assert_eq!(started["status"], "completed", "{started}");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::expect_node(&desc, "steps.gate")["selectedBranch"],
        "then"
    );
    assert_eq!(
        Rpc::expect_node(&desc, "steps.gate.then.steps.par")["status"],
        "completed"
    );
    let loop_a = Rpc::expect_node(&desc, "steps.gate.then.steps.par.branches.a.steps.loop-a");
    assert_eq!(loop_a["status"], "completed");
    assert_eq!(loop_a["completedIterations"], 3);
    for i in 0..3 {
        let leaf = Rpc::expect_node(
            &desc,
            &format!(
                "steps.gate.then.steps.par.branches.a.steps.loop-a.iterations[{i}].steps.notify-a"
            ),
        );
        assert_eq!(leaf["status"], "completed");
        assert_eq!(leaf["attempt"], 1);
    }
    assert_eq!(
        Rpc::expect_node(&desc, "steps.gate.then.steps.par.branches.b.steps.check-b")
            ["selectedBranch"],
        "then"
    );
    assert_eq!(
        Rpc::expect_node(
            &desc,
            "steps.gate.then.steps.par.branches.b.steps.check-b.then.steps.notify-b"
        )["status"],
        "completed"
    );
    assert_eq!(
        Rpc::expect_node(
            &desc,
            "steps.gate.then.steps.par.branches.b.steps.check-b.else.steps.notify-b-else"
        )["status"],
        "skipped"
    );
    assert_eq!(
        Rpc::expect_node(&desc, "steps.gate.else.steps.notify-else")["status"],
        "skipped"
    );
    assert_eq!(
        Rpc::expect_node(&desc, "steps.gate.then.steps.notify-after")["status"],
        "completed"
    );
    // Side effects: 3 loop notifications + branch b + after = 5.
    assert_eq!(notification_count(&rpc.db(), &instance_id), 5);
}

#[test]
fn gate5b_loop_in_loop_bounded_stress() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // 12 x 12 = 144 leaves: past one advance's 100-leaf guard, so
    // completion needs a second advance.
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-loop-loop",
        json!([
            {"key": "outer", "type": "control.loop", "count": 12,
             "body": [
                {"key": "inner", "type": "control.loop", "count": 12,
                 "body": [notify("notify-inner")]},
             ]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-loop-loop", json!({}));
    assert_eq!(
        started["status"], "running",
        "start advance is guard-bounded: {started}"
    );
    let instance_id = started["id"].as_str().unwrap().to_string();
    let done = advance_until_terminal(&mut rpc, &admin, &instance_id);
    assert_eq!(done["status"], "completed", "{done}");
    let desc = rpc.describe(&admin, &instance_id);
    let outer = Rpc::expect_node(&desc, "steps.outer");
    assert_eq!(outer["status"], "completed");
    assert_eq!(outer["completedIterations"], 12);
    let db = rpc.db();
    assert_eq!(notification_count(&db, &instance_id), 144);
    // Every inner leaf ran exactly once.
    assert_eq!(leaf_stats(&db, &instance_id, "notify-inner"), (144, 1));
    assert_eq!(executed_steps(&db, &instance_id), 144);
}

#[test]
fn gate5b_parallel_eight_branches_max_runtime() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // The branch cap is 8 per parallel node; run all 8, each with
    // a 10-iteration loop (80 leaves, interleaved one per branch).
    let branches: Vec<Value> = (0..8)
        .map(|i| {
            json!({"key": format!("b{i}"), "steps": [
                {"key": format!("loop-b{i}"), "type": "control.loop", "count": 10,
                 "body": [notify(&format!("notify-b{i}"))]},
            ]})
        })
        .collect();
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-par8",
        json!([{"key": "par", "type": "control.parallel", "branches": branches}]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-par8", json!({}));
    let instance_id = started["id"].as_str().unwrap().to_string();
    let done = if started["status"] == "completed" {
        started
    } else {
        advance_until_terminal(&mut rpc, &admin, &instance_id)
    };
    assert_eq!(done["status"], "completed", "{done}");
    let desc = rpc.describe(&admin, &instance_id);
    let par = Rpc::expect_node(&desc, "steps.par");
    assert_eq!(par["status"], "completed");
    let output: Value = serde_json::from_str(par["outputRef"].as_str().unwrap()).unwrap();
    for i in 0..8 {
        assert_eq!(output["branches"][format!("b{i}")]["status"], "completed");
        assert_eq!(
            Rpc::expect_node(&desc, &format!("steps.par.branches.b{i}"))["status"],
            "completed"
        );
    }
    let db = rpc.db();
    assert_eq!(notification_count(&db, &instance_id), 80);
    for i in 0..8 {
        assert_eq!(
            leaf_stats(&db, &instance_id, &format!("notify-b{i}")),
            (10, 1)
        );
    }
}

#[test]
fn gate5b_loop_max_iterations_1000_runtime() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // 1,001 is refused at validation (also covered in W2); 1,000
    // runs to completion across guard-bounded advances.
    let (code, message) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin, "id": "wf-g5b-loop-1001",
            "name": "Gate 5B loop 1001",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [{"key": "loop1", "type": "control.loop", "count": 1001,
                       "body": [set_var("n", "n", json!(1))]}],
        }),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(message.contains("1000"), "{message}");
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-loop-1000",
        json!([
            {"key": "loop1", "type": "control.loop", "count": 1000,
             "body": [set_var("n", "n", json!(1))]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-loop-1000", json!({}));
    assert_eq!(started["status"], "running", "{started}");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let done = advance_until_terminal(&mut rpc, &admin, &instance_id);
    assert_eq!(done["status"], "completed", "{done}");
    let desc = rpc.describe(&admin, &instance_id);
    let loop_node = Rpc::expect_node(&desc, "steps.loop1");
    assert_eq!(loop_node["completedIterations"], 1000);
    let db = rpc.db();
    assert_eq!(leaf_stats(&db, &instance_id, "n"), (1000, 1));
    assert_eq!(executed_steps(&db, &instance_id), 1000);
}

#[test]
fn gate5b_kill_mid_loop_checkpoint_resume_no_reexecution() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // 250 iterations: the start advance stops at the 100-leaf
    // guard with the loop checkpointed mid-run.
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-kill-loop",
        json!([
            {"key": "loop1", "type": "control.loop", "count": 250,
             "body": [notify("notify-item")]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-kill-loop", json!({}));
    assert_eq!(started["status"], "running", "{started}");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let before = notification_count(&rpc.db(), &instance_id);
    assert_eq!(before, 100, "one guard-bounded advance = 100 leaves");
    assert_eq!(leaf_stats(&rpc.db(), &instance_id, "notify-item"), (100, 1));
    // Kill mid-loop, let the instance lease lapse (seeded, W4
    // pattern), restart: recovery + resume must continue from the
    // checkpoint, never re-executing the 100 completed iterations.
    rpc.stop();
    expire_instance_lease(&rpc.db(), &instance_id);
    rpc.restart();
    let admin = rpc.login("admin");
    let done = advance_until_terminal(&mut rpc, &admin, &instance_id);
    assert_eq!(done["status"], "completed", "{done}");
    let desc = rpc.describe(&admin, &instance_id);
    let loop_node = Rpc::expect_node(&desc, "steps.loop1");
    assert_eq!(loop_node["status"], "completed");
    assert_eq!(loop_node["completedIterations"], 250);
    let db = rpc.db();
    assert_eq!(
        notification_count(&db, &instance_id),
        250,
        "exactly one notification per iteration across the kill"
    );
    assert_eq!(
        leaf_stats(&db, &instance_id, "notify-item"),
        (250, 1),
        "no completed iteration re-executed after resume"
    );
    assert_eq!(executed_steps(&db, &instance_id), 250);
    // The kill landed between leaves (guard checkpoint), so no
    // node was stale: recovery quarantines nothing and emits no
    // resumed_after_restart event; resume happens by the advance
    // claiming the lapsed lease.
    assert_eq!(
        outbox_count(&db, &instance_id, "molecule.workflow.resumed_after_restart"),
        0
    );
}

#[test]
fn gate5b_kill_between_loop_iterations_wait_checkpoint() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // Each iteration notifies, then parks on a signal: the kill
    // lands with iteration 1 parked and iteration 0 checkpointed.
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-kill-wait-loop",
        json!([
            {"key": "loop1", "type": "control.loop", "count": 4,
             "body": [
                notify("notify-item"),
                {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
             ]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-kill-wait-loop", json!({}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    // Signal 1: iteration 0 completes, iteration 1 notifies + parks.
    let sig = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
    );
    assert_eq!(sig["status"], "waiting");
    assert_eq!(notification_count(&rpc.db(), &instance_id), 2);
    rpc.stop();
    expire_instance_lease(&rpc.db(), &instance_id);
    rpc.restart();
    let admin = rpc.login("admin");
    // The checkpoint survived: still parked in iteration 1, and
    // the two delivered notifications were not re-sent by recovery.
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::expect_node(&desc, "steps.loop1.iterations[0].steps.notify-item")["attempt"],
        1
    );
    assert_eq!(
        Rpc::expect_node(&desc, "steps.loop1.iterations[1].steps.wait-go")["status"],
        "waiting"
    );
    assert_eq!(notification_count(&rpc.db(), &instance_id), 2);
    // Drive the remaining iterations to completion.
    for expected in ["waiting", "waiting", "completed"] {
        let sig = rpc.ok(
            "workflow.signal",
            json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
        );
        assert_eq!(sig["status"], expected, "{sig}");
    }
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::expect_node(&desc, "steps.loop1")["completedIterations"],
        4
    );
    let db = rpc.db();
    assert_eq!(notification_count(&db, &instance_id), 4);
    assert_eq!(leaf_stats(&db, &instance_id, "notify-item"), (4, 1));
}

#[test]
fn gate5b_parallel_failfast_true_partial_side_effects() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // failFast (default): branch a delivers one notification, then
    // branch b fails in the same interleaved pass — a is cancelled
    // mid-branch (its second step never runs, its partial output
    // is discarded from the join map) and c never starts.
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-par-ff",
        json!([
            {"key": "par", "type": "control.parallel",
             "branches": [
                {"key": "a", "steps": [notify("notify-a1"), notify("notify-a2")]},
                {"key": "b", "steps": [{"key": "doomed", "type": "human.task", "params": {}}]},
                {"key": "c", "steps": [notify("notify-c")]},
             ]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-par-ff", json!({}));
    assert_eq!(started["status"], "failed", "{started}");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    let par = Rpc::expect_node(&desc, "steps.par");
    assert_eq!(par["status"], "failed");
    assert_eq!(par["errorCode"], "PARALLEL_BRANCH_FAILED");
    assert_eq!(
        Rpc::expect_node(&desc, "steps.par.branches.a")["status"],
        "cancelled"
    );
    assert_eq!(
        Rpc::expect_node(&desc, "steps.par.branches.a.steps.notify-a1")["status"],
        "completed",
        "the partial side effect is durably recorded"
    );
    assert!(
        Rpc::node(&desc, "steps.par.branches.a.steps.notify-a2").is_none(),
        "cancelled branch's remaining steps never executed"
    );
    assert_eq!(
        Rpc::expect_node(&desc, "steps.par.branches.b")["status"],
        "failed"
    );
    assert_eq!(
        Rpc::expect_node(&desc, "steps.par.branches.c")["status"],
        "cancelled"
    );
    assert!(Rpc::node(&desc, "steps.par.branches.c.steps.notify-c").is_none());
    let output: Value = serde_json::from_str(par["outputRef"].as_str().unwrap()).unwrap();
    assert_eq!(output["branches"]["a"]["status"], "cancelled");
    assert!(
        output["branches"]["a"]["output_ref"].is_null(),
        "partial output of a cancelled branch is discarded: {output}"
    );
    assert_eq!(output["branches"]["b"]["status"], "failed");
    assert_eq!(output["branches"]["c"]["status"], "cancelled");
    assert_eq!(notification_count(&rpc.db(), &instance_id), 1);
}

#[test]
fn gate5b_parallel_failfast_false_partial_results_retained() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // failFast false: every branch runs to a terminal state; the
    // parent fails but completed branches' outputs are retained.
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-par-noff",
        json!([
            {"key": "par", "type": "control.parallel", "failFast": false,
             "branches": [
                {"key": "a", "steps": [notify("notify-a")]},
                {"key": "b", "steps": [{"key": "doomed", "type": "human.task", "params": {}}]},
                {"key": "c", "steps": [
                    {"key": "loop-c", "type": "control.loop", "count": 3,
                     "body": [notify("notify-c")]},
                ]},
                {"key": "d", "steps": [notify("notify-d")]},
             ]},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-par-noff", json!({}));
    assert_eq!(started["status"], "failed", "{started}");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    let par = Rpc::expect_node(&desc, "steps.par");
    assert_eq!(par["status"], "failed");
    assert_eq!(par["errorCode"], "PARALLEL_BRANCH_FAILED");
    for (branch, status) in [
        ("a", "completed"),
        ("b", "failed"),
        ("c", "completed"),
        ("d", "completed"),
    ] {
        assert_eq!(
            Rpc::expect_node(&desc, &format!("steps.par.branches.{branch}"))["status"],
            status,
            "branch {branch}"
        );
    }
    let output: Value = serde_json::from_str(par["outputRef"].as_str().unwrap()).unwrap();
    for branch in ["a", "c", "d"] {
        assert_eq!(output["branches"][branch]["status"], "completed");
        assert!(
            output["branches"][branch]["output_ref"]
                .as_str()
                .unwrap()
                .starts_with("sha256:"),
            "branch {branch} output retained: {output}"
        );
    }
    assert_eq!(output["branches"]["b"]["status"], "failed");
    assert_eq!(
        output["branches"]["b"]["error_code"],
        "UNSUPPORTED_CAPABILITY"
    );
    // 1 (a) + 3 (c loop) + 1 (d) notifications despite the failure.
    assert_eq!(notification_count(&rpc.db(), &instance_id), 5);
}

#[test]
fn gate5b_lease_expiry_and_resume() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-lease",
        json!([
            {"key": "gate", "type": "control.condition",
             "condition": {"field": "inputs.ok", "op": "==", "value": true},
             "then": [
                notify("notify-before"),
                {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
                notify("notify-after"),
             ],
             "else": []},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-lease", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    assert_eq!(notification_count(&rpc.db(), &instance_id), 1);
    // Kill and restart WITHOUT expiring the lease: the dead
    // engine's lease is still live (300 s), so the new engine must
    // refuse to advance the instance it does not own.
    rpc.restart();
    let admin = rpc.login("admin");
    let (code, message) = rpc.err(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "CONFLICT");
    assert!(message.contains("INSTANCE_LEASED"), "{message}");
    assert_eq!(
        notification_count(&rpc.db(), &instance_id),
        1,
        "a leased instance is not touched"
    );
    // Once the lease lapses (seeded into the past, W4 pattern),
    // the next restart claims the instance and resume proceeds;
    // the completed leaf is not re-executed.
    rpc.stop();
    expire_instance_lease(&rpc.db(), &instance_id);
    rpc.restart();
    let admin = rpc.login("admin");
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "waiting", "{advanced}");
    let done = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
    );
    assert_eq!(done["status"], "completed", "{done}");
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::expect_node(&desc, "steps.gate.then.steps.notify-before")["attempt"],
        1
    );
    assert_eq!(
        Rpc::expect_node(&desc, "steps.gate.then.steps.notify-after")["status"],
        "completed"
    );
    assert_eq!(notification_count(&rpc.db(), &instance_id), 2);
}

#[test]
fn gate5b_retry_limits_max_attempts_exhausted() {
    let mut rpc = Rpc::new();
    let (admin, op) = rpc.users();
    // A real change so the check leaf itself succeeds; the
    // retryable failures are injected into its node row between
    // attempts (W3 pattern — no local action fails retryably on
    // demand, and the failure classification is not under test).
    let ch = rpc.ok(
        "itsm.change.create",
        json!({
            "sessionId": op,
            "title": "Gate 5B retry change",
            "changeType": "normal",
            "noCi": true,
            "noCiReason": "Gate 5B retry test needs a change row; no device is involved",
        }),
    );
    let change_id = ch["id"].as_str().unwrap().to_string();
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-retry",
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
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-retry", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let leaf_path = "steps.gate.then.steps.check";
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::expect_node(&desc, leaf_path);
    assert_eq!(leaf["attempt"], 1);
    let logical_id = leaf["logicalOperationId"].as_str().unwrap().to_string();
    let inject_failure = |rpc: &Rpc, attempt: i64, next_attempt_at: &str| {
        rpc.db()
            .execute(
                "UPDATE workflow_exec_nodes SET status = 'failed', attempt = ?1, next_attempt_at = ?2, error_code = 'WORKER_ERROR' WHERE instance_id = ?3 AND node_path = ?4",
                params![attempt, next_attempt_at, instance_id, leaf_path],
            )
            .unwrap();
    };
    let started_count = |rpc: &Rpc| -> i64 {
        rpc.db()
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.workflow.step_started' AND entity_id = ?1 AND payload_json LIKE '%\"stepKey\":\"check\"%'",
                params![instance_id],
                |r| r.get(0),
            )
            .unwrap()
    };
    // Attempt 1 failed retryably, backoff elapsed: attempt 2 runs
    // under the same logical operation id.
    inject_failure(&rpc, 1, "2020-01-01T00:00:00Z");
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "waiting", "{advanced}");
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::expect_node(&desc, leaf_path);
    assert_eq!(leaf["status"], "completed");
    assert_eq!(leaf["attempt"], 2);
    assert_eq!(leaf["logicalOperationId"].as_str().unwrap(), logical_id);
    assert_eq!(started_count(&rpc), 2);
    // Attempt 2 failed but the backoff has NOT elapsed: advance
    // must not retry early.
    inject_failure(&rpc, 2, "2999-01-01T00:00:00Z");
    let advanced = advance(&mut rpc, &admin, &instance_id);
    // Non-terminal and paused on the backoff. (Observed status is
    // the prior "waiting" — the paused retry does not move the
    // instance back to "running".)
    assert_eq!(advanced["status"], "waiting", "{advanced}");
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(Rpc::expect_node(&desc, leaf_path)["attempt"], 2);
    assert_eq!(started_count(&rpc), 2, "no retry before backoff elapses");
    // Backoff elapsed (seeded): attempt 3 — the last allowed — runs.
    inject_failure(&rpc, 2, "2020-01-01T00:00:00Z");
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "waiting", "{advanced}");
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::expect_node(&desc, leaf_path);
    assert_eq!(leaf["attempt"], 3);
    assert_eq!(leaf["logicalOperationId"].as_str().unwrap(), logical_id);
    assert_eq!(started_count(&rpc), 3);
    // Attempt 3 failed: maxAttempts is exhausted. The instance
    // fails durably and no fourth attempt is ever dispatched.
    inject_failure(&rpc, 3, "2020-01-01T00:00:00Z");
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "failed", "{advanced}");
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::expect_node(&desc, leaf_path);
    assert_eq!(leaf["status"], "failed");
    assert_eq!(leaf["attempt"], 3, "no attempt past maxAttempts");
    assert_eq!(started_count(&rpc), 3);
    let status: String = rpc
        .db()
        .query_row(
            "SELECT status FROM workflow_instances WHERE id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "failed");
    // Terminal: further advances dispatch nothing.
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "failed");
    assert_eq!(started_count(&rpc), 3);
}

#[test]
fn gate5b_executed_step_cap_breach_durable_failed() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // Loop of set_variable leaves plus a compensation leaf. The
    // persisted counter is seeded to 4,999 (W10 pattern) instead
    // of executing 5,000 leaves: one more leaf completes (the
    // 5,000th), the next is refused, the instance fails durably
    // with EXECUTED_STEP_LIMIT_EXCEEDED, and compensation still
    // runs (exempt from the cap, still counted).
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-cap",
        json!({
            "steps": [
                {"key": "loop1", "type": "control.loop", "count": 1000,
                 "body": [set_var("n", "n", json!(1))]},
            ],
            "compensation": [set_var("undo", "undone", json!(true))],
        }),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-cap", json!({}));
    assert_eq!(started["status"], "running", "{started}");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let completed_before = leaf_stats(&rpc.db(), &instance_id, "n").0;
    assert!(completed_before > 0);
    assert_eq!(executed_steps(&rpc.db(), &instance_id), completed_before);
    rpc.db()
        .execute(
            "UPDATE workflow_instances SET executed_steps = 4999 WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
    let out = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(out["status"], "failed", "{out}");
    let db = rpc.db();
    assert_eq!(
        leaf_stats(&db, &instance_id, "n").0,
        completed_before + 1,
        "exactly one more leaf executed before the cap refused the next"
    );
    // The durable failure records the limit error code.
    let failed_payload: String = db
        .query_row(
            "SELECT payload_json FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'molecule.workflow.failed' ORDER BY rowid DESC LIMIT 1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        failed_payload.contains("EXECUTED_STEP_LIMIT_EXCEEDED"),
        "{failed_payload}"
    );
    let status: String = db
        .query_row(
            "SELECT status FROM workflow_instances WHERE id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "failed");
    // Compensation ran despite the cap; its completion is counted
    // past it (4999 + 1 forward + 1 compensation = 5001).
    let undone: Option<String> = db
        .query_row(
            "SELECT value_json FROM workflow_variables WHERE instance_id = ?1 AND name = 'undone'",
            params![instance_id],
            |r| r.get(0),
        )
        .ok();
    assert_eq!(undone.as_deref(), Some("true"), "compensation still ran");
    assert_eq!(executed_steps(&db, &instance_id), 5001);
    // Terminal and durable across a restart: no further leaves.
    rpc.stop();
    expire_instance_lease(&rpc.db(), &instance_id);
    rpc.restart();
    let admin = rpc.login("admin");
    let out = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(out["status"], "failed", "{out}");
    assert_eq!(
        leaf_stats(&rpc.db(), &instance_id, "n").0,
        completed_before + 1
    );
    assert_eq!(executed_steps(&rpc.db(), &instance_id), 5001);
}

#[test]
fn gate5b_max_nesting_depth_runtime() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // 12 nested control containers (the cap) execute; the 13th
    // level is refused at validation.
    fn nested_conditions(depth: usize) -> Value {
        let mut step = notify("notify-deep");
        for i in (0..depth).rev() {
            step = json!({
                "key": format!("cond-{i}"), "type": "control.condition",
                "condition": {"field": "inputs.ok", "op": "==", "value": true},
                "then": [step],
                "else": [],
            });
        }
        json!([step])
    }
    create_def(&mut rpc, &admin, "wf-g5b-nest12", nested_conditions(12));
    let started = start(&mut rpc, &admin, "wf-g5b-nest12", json!({"ok": true}));
    assert_eq!(started["status"], "completed", "{started}");
    let instance_id = started["id"].as_str().unwrap().to_string();
    assert_eq!(notification_count(&rpc.db(), &instance_id), 1);
    let desc = rpc.describe(&admin, &instance_id);
    let mut path = String::from("steps.cond-0");
    for i in 1..12 {
        path.push_str(&format!(".then.steps.cond-{i}"));
    }
    assert_eq!(Rpc::expect_node(&desc, &path)["status"], "completed");
    assert_eq!(
        Rpc::expect_node(&desc, &format!("{path}.then.steps.notify-deep"))["status"],
        "completed"
    );
    // One level deeper is refused, naming the cap.
    let (code, message) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin, "id": "wf-g5b-nest13",
            "name": "Gate 5B nest 13",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": nested_conditions(13),
        }),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(message.contains("12"), "{message}");
}

#[test]
fn gate5b_side_effect_idempotency_same_logical_id_no_duplicate() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    // notification.send is a non-idempotent external effect: once
    // delivered under a logical_operation_id, a retry of the same
    // node must never deliver a second copy.
    create_def(
        &mut rpc,
        &admin,
        "wf-g5b-idem",
        json!([
            {"key": "gate", "type": "control.condition",
             "condition": {"field": "inputs.ok", "op": "==", "value": true},
             "then": [
                {"key": "notify-once", "type": "notification.send",
                 "params": {"to": ["op1"], "title": "gate5b", "body": "gate5b"},
                 "maxAttempts": 3},
                {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
             ],
             "else": []},
        ]),
    );
    let started = start(&mut rpc, &admin, "wf-g5b-idem", json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let leaf_path = "steps.gate.then.steps.notify-once";
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::expect_node(&desc, leaf_path);
    assert_eq!(leaf["status"], "completed");
    assert_eq!(leaf["attempt"], 1);
    let logical_id = leaf["logicalOperationId"].as_str().unwrap().to_string();
    assert!(!logical_id.is_empty());
    assert_eq!(notification_count(&rpc.db(), &instance_id), 1);
    // Re-advancing a completed leaf sends nothing again.
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "waiting");
    assert_eq!(notification_count(&rpc.db(), &instance_id), 1);
    // Inject a retryable failure into the completed leaf (W3
    // pattern): the retry presents the same logical_operation_id
    // and is refused at dispatch — no duplicate side effect.
    rpc.db()
        .execute(
            "UPDATE workflow_exec_nodes SET status = 'failed', attempt = 1, next_attempt_at = '2020-01-01T00:00:00Z', error_code = 'WORKER_ERROR' WHERE instance_id = ?1 AND node_path = ?2",
            params![instance_id, leaf_path],
        )
        .unwrap();
    let advanced = advance(&mut rpc, &admin, &instance_id);
    assert_eq!(advanced["status"], "failed", "{advanced}");
    let desc = rpc.describe(&admin, &instance_id);
    let leaf = Rpc::expect_node(&desc, leaf_path);
    assert_eq!(leaf["status"], "failed");
    assert_eq!(leaf["errorCode"], "ADAPTER_NOT_RETRYABLE");
    assert_eq!(
        leaf["logicalOperationId"].as_str().unwrap(),
        logical_id,
        "the refused retry kept the same logical_operation_id"
    );
    assert_eq!(
        notification_count(&rpc.db(), &instance_id),
        1,
        "same logical operation id must never duplicate the side effect"
    );
}
