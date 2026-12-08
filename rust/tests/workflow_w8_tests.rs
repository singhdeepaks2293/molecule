//! Integration tests for Automation Studio Phase 2 W8 (workflow
//! events) over the real stdio NDJSON JSON-RPC transport. Each test
//! spawns a fresh engine binary with its own temporary data
//! directory. Covers:
//!
//! * the dotted compensation events (`compensation.started` /
//!   `compensation.completed`) replacing the Step 14 underscore
//!   names on the compensation path (the W1 near-collision,
//!   resolved) + the failed-before-compensation.completed ordering
//!   (OD-12) + `nodePath` on `step_compensated`;
//! * `molecule.workflow.node.uncertain` emitted when restart
//!   recovery classifies a node uncertain (Gate 2 §3.2);
//! * `molecule.workflow.recovered` for maintenance / on-demand
//!   recovery passes (Gate 1 doc D §7; the W6 naming note) with
//!   `recovery_run_id` + `trigger` on the per-instance recovery
//!   event, while startup passes keep `resumed_after_restart`;
//! * `molecule.workflow.compensation.unblocked` (registered in v26,
//!   the W7 deviation) emitted on the B5 unblock transition;
//! * the event registry counts (430 types, 40 workflow types).
//!
//! Seeding is used ONLY where real time cannot be waited out (a
//! crashed `running` relay leaf + a lapsed instance lease, the W4
//! pattern). DB writes while the engine is running use a 5 s busy
//! timeout; the engine is idle between RPC calls, so they land
//! immediately.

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
            std::env::temp_dir().join(format!("molecule-w8-test-{}-{}", std::process::id(), n));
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

    /// Direct access to the engine's SQLite file (assert node rows /
    /// outbox events / registry rows; seed stale state). A 5 s busy
    /// timeout lets writes land while the engine is running — the
    /// engine is idle between RPC calls, so they land immediately
    /// in practice.
    fn db(&self) -> Connection {
        let db = Connection::open(self.dir.join("molecule.db")).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        db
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
/// stopped) to stand in for 300 s passing, letting the next recovery
/// claim the instance.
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
            "name": format!("W8 test definition {id}"),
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
    json!({"key": key, "type": "notification.send", "params": {"to": ["op1"], "title": "w8", "body": "w8"}})
}

fn bad_step() -> Value {
    json!({"key": "bad", "type": "automation.render", "params": {}, "maxAttempts": 1})
}

fn wait_step() -> Value {
    json!({"key": "w", "type": "wait.signal", "params": {"signalName": "go"}})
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
            "INSERT INTO relay_jobs(id, idempotency_key, capability, ci_id, group_id, nonce, expires_at, authorized_by, created_by, status, logical_operation_id, created_at, updated_at) VALUES (?1, ?2, 'inventory.collect', 'ci-w8', 'grp-w8', 'nonce-w8', '2030-01-01T00:00:00Z', 'admin', 'admin', 'dispatched', ?3, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            params![format!("job-{logical_id}"), format!("idem-{logical_id}"), logical_id],
        )
        .unwrap();
    }
}

/// The W7 shared fixture (the W5 `w5_uncertain_at_failure` shape):
/// a conditional gate whose then-branch waits, then fails, then
/// dispatches a relay job. The instance waits at the gate; the
/// engine is stopped; the relay leaf is seeded as the crashed
/// `running` leaf with a job row; the lease is expired; the engine
/// restarts and recovery classifies the relay node `uncertain`.
/// Returns (fresh admin session, instance id, relay node path,
/// logical operation id). `admin` is an existing admin session (used
/// for the definition + start); the restart inside invalidates it,
/// so the returned session is a fresh login. The instance is
/// non-terminal (`waiting`) on return — call `fail_it` to drive it
/// to `failed` / `needs_intervention`.
fn setup_uncertain_relay(
    rpc: &mut Rpc,
    admin: &str,
    def_id: &str,
) -> (String, String, String, String) {
    create_def(
        rpc,
        admin,
        def_id,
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
    let started = start(rpc, admin, def_id, json!({"ok": true}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let relay_path = "steps.gate.then.steps.r".to_string();
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let logical_id = format!("wf-node-w8-{n}");
    rpc.stop();
    {
        let db = rpc.db();
        let token = owner_token(&db, &instance_id);
        seed_crashed_node(
            &db,
            &instance_id,
            &relay_path,
            "steps.gate.then",
            "r",
            "relay.job.submit",
            &logical_id,
            &token,
            true,
        );
        expire_instance_lease(&db, &instance_id);
    }
    rpc.restart();
    let admin = rpc.login_admin();
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, &relay_path).unwrap()["status"],
        "uncertain",
        "restart recovery must classify the relay node uncertain (job row exists)"
    );
    (admin, instance_id, relay_path, logical_id)
}

/// Signal the gate's wait: `bad` fails, and `fail_instance` finds
/// the uncertain forward node — `needs_intervention`, compensation
/// waits. Returns the signalled instance JSON.
fn fail_it(rpc: &mut Rpc, admin: &str, instance_id: &str) -> Value {
    let signalled = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
    );
    assert_eq!(signalled["status"], "failed");
    let desc = rpc.describe(admin, instance_id);
    assert_eq!(
        desc["compensationPhase"], "needs_intervention",
        "an uncertain forward node at failure means compensation waits"
    );
    signalled
}

/// Crash a waiting step live (the W6 pattern): the flat step is
/// left `running` with a lapsed lease while the engine keeps
/// running, so the next `workflow.recover` pass must classify it.
fn crash_wait_step_live(rpc: &Rpc, instance_id: &str) {
    let db = rpc.db();
    let token = owner_token(&db, instance_id);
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
    expire_instance_lease(&db, instance_id);
}

fn audit_count(db: &Connection, instance_id: &str, action: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM audit WHERE resource = ?1 AND action = ?2",
        params![instance_id, action],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn w8_dotted_compensation_events_replace_underscore() {
    // W8: the compensation path emits the Phase 2 dotted names —
    // one occurrence, one name (the W1 near-collision, resolved).
    // The Step 14 underscore names must not appear for a new run,
    // and the failed-first ordering holds for the dotted
    // compensation.completed.
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w8-basic",
        json!({
            "steps": [bad_step()],
            "compensation": [notify("comp-1"), notify("comp-2")],
        }),
    );
    let started = start(&mut rpc, &admin, "wf-w8-basic", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.started"
        ),
        1,
        "one dotted compensation.started"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.completed"
        ),
        1,
        "one dotted compensation.completed"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation_started"
        ),
        0,
        "no underscore compensation_started for a new run"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation_completed"
        ),
        0,
        "no underscore compensation_completed for a new run"
    );
    // Failed-first ordering holds for the dotted event.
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
    // The dotted payloads carry the compensation phase.
    assert_eq!(
        outbox_payload(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.started"
        )["compensationPhase"],
        "running"
    );
    assert_eq!(
        outbox_payload(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.completed"
        )["compensationPhase"],
        "completed"
    );
    assert_eq!(
        outbox_payload(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.completed"
        )["outcome"],
        "completed"
    );
    // step_compensated carries the durable node path (W8).
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.step_compensated"
        ),
        2,
        "one step_compensated per compensation leaf"
    );
    let comp_payload = outbox_payload(
        &rpc.db(),
        &instance_id,
        "molecule.workflow.step_compensated",
    );
    assert_eq!(comp_payload["nodePath"], "compensation.comp-1");
    assert_eq!(comp_payload["stepKey"], "comp-1");
    assert_eq!(comp_payload["status"], "completed");
}

#[test]
fn w8_node_uncertain_emitted_on_classification() {
    // W8: restart recovery emits one node.uncertain per node it
    // classifies uncertain (Gate 2 §3.2), in the same pass as the
    // per-instance recovery event — and the startup pass still
    // emits resumed_after_restart, now carrying the pass's
    // recovery_run_id + trigger.
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, _logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w8-uncertain");
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.node.uncertain"),
        1,
        "one node.uncertain per classified node"
    );
    let payload = outbox_payload(&rpc.db(), &instance_id, "molecule.workflow.node.uncertain");
    assert_eq!(payload["nodePath"], relay_path);
    assert_eq!(payload["status"], "uncertain");
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.resumed_after_restart"
        ),
        1,
        "the startup pass still emits resumed_after_restart"
    );
    let recovery_payload = outbox_payload(
        &rpc.db(),
        &instance_id,
        "molecule.workflow.resumed_after_restart",
    );
    assert_eq!(recovery_payload["trigger"], "startup");
    assert!(
        !recovery_payload["recoveryRunId"]
            .as_str()
            .unwrap_or("")
            .is_empty(),
        "the recovery event carries the pass recovery_run_id (doc D §7)"
    );
    assert_eq!(
        recovery_payload["uncertainNodeCount"], 1,
        "the recovery event counts the uncertain node"
    );
    // The classification event precedes the pass summary event in
    // the same transaction.
    let uncertain_row =
        outbox_rowid(&rpc.db(), &instance_id, "molecule.workflow.node.uncertain").unwrap();
    let resumed_row = outbox_rowid(
        &rpc.db(),
        &instance_id,
        "molecule.workflow.resumed_after_restart",
    )
    .unwrap();
    assert!(
        uncertain_row < resumed_row,
        "node.uncertain precedes the per-instance recovery event: {uncertain_row} vs {resumed_row}"
    );
    // The node is still uncertain (the event does not resolve it).
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, &relay_path).unwrap()["status"],
        "uncertain"
    );
}

#[test]
fn w8_recovered_emitted_for_on_demand_pass() {
    // W8: a maintenance / on-demand recovery pass emits
    // `molecule.workflow.recovered`, never `resumed_after_restart`
    // (Gate 1 doc D §7; the W6 naming note). The Admin on-demand
    // path is exercised here; the tick path is covered by the
    // updated W6 test (trigger "maintenance").
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w8-recover",
        json!({"steps": [wait_step()]}),
    );
    let started = start(&mut rpc, &admin, "wf-w8-recover", json!({}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    crash_wait_step_live(&rpc, &instance_id);
    let res = rpc.ok("workflow.recover", json!({"sessionId": admin}));
    assert_eq!(res["recoveredCount"], 1, "one recovery cycle completes");
    assert_eq!(res["recovered"][0], instance_id);
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.recovered"),
        1,
        "one recovered event for the instance"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.resumed_after_restart"
        ),
        0,
        "an on-demand pass never emits the startup event (W8)"
    );
    let payload = outbox_payload(&rpc.db(), &instance_id, "molecule.workflow.recovered");
    assert_eq!(payload["trigger"], "on_demand");
    assert!(
        !payload["recoveryRunId"].as_str().unwrap_or("").is_empty(),
        "the recovered event carries the pass recovery_run_id"
    );
    let step_status: String = rpc
        .db()
        .query_row(
            "SELECT status FROM workflow_steps WHERE instance_id = ?1 AND step_key = 'w'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        step_status, "state-check",
        "the stale step is classified, not blindly re-executed"
    );
    // A second pass is a no-op: no further recovered event.
    let res2 = rpc.ok("workflow.recover", json!({"sessionId": admin}));
    assert_eq!(res2["recoveredCount"], 0, "a second pass is a no-op");
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.recovered"),
        1,
        "the second pass emits no further recovery event"
    );
}

#[test]
fn w8_compensation_unblocked_emitted_on_resolve() {
    // W8: resolving the last uncertain node on a
    // needs_intervention instance emits
    // `molecule.workflow.compensation.unblocked` (registered in
    // v26 — the W7 deviation) in the same tx as the verdict +
    // phase move + audit (OD-19).
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, _logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w8-unblocked");
    fail_it(&mut rpc, &admin, &instance_id);
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.unblocked"
        ),
        0,
        "no unblocked event before the resolution"
    );
    let res = rpc.ok(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "external_succeeded", "evidenceRef": "relay://job-w8/outcome/succeeded", "note": "adapter confirms the job landed"}),
    );
    assert_eq!(res["nodeStatus"], "completed");
    assert_eq!(
        res["compensationPhase"], "pending",
        "the last unresolved node resolving unblocks compensation (B5 §6 steps 4–5)"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.compensation.unblocked"
        ),
        1,
        "one unblocked event on the unblock transition"
    );
    let payload = outbox_payload(
        &rpc.db(),
        &instance_id,
        "molecule.workflow.compensation.unblocked",
    );
    assert_eq!(payload["nodePath"], relay_path);
    assert_eq!(payload["compensationPhase"], "pending");
    // The verdict event precedes the unblock event (same tx, the
    // unblock fires after the verdict is applied).
    let reconciled_row =
        outbox_rowid(&rpc.db(), &instance_id, "molecule.workflow.node.reconciled").unwrap();
    let unblocked_row = outbox_rowid(
        &rpc.db(),
        &instance_id,
        "molecule.workflow.compensation.unblocked",
    )
    .unwrap();
    assert!(
        reconciled_row < unblocked_row,
        "node.reconciled precedes compensation.unblocked: {reconciled_row} vs {unblocked_row}"
    );
    assert_eq!(
        audit_count(&rpc.db(), &instance_id, "workflow.compensation.unblocked"),
        1,
        "the unblock is audited in the same tx as the event"
    );
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(desc["compensationPhase"], "pending");
}

#[test]
fn w8_registry_registers_compensation_unblocked() {
    // W8: migration v26 registers the B5 unblock event type; the
    // registry holds 430 types (429 + 1) and 40 workflow types
    // (39 + 1). The emission is fail-closed on the registry, so
    // this row is what lets the unblock event exist at all.
    let mut rpc = Rpc::new();
    let _admin = rpc.first_admin();
    let db = rpc.db();
    let n: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM event_schemas WHERE event_type = 'molecule.workflow.compensation.unblocked' AND version = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1, "compensation.unblocked must be registered at v1");
    let total: i64 = db
        .query_row("SELECT COUNT(*) FROM event_schemas", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        total, 439,
        "registry must hold 439 types (430 + 6 vault + 3 qapp), got {total}"
    );
    let workflow: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM event_schemas WHERE event_type LIKE 'molecule.workflow.%' AND version = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        workflow, 40,
        "registry must hold 40 molecule.workflow.* types, got {workflow}"
    );
}
