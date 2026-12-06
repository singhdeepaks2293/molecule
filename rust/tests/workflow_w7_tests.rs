//! Integration tests for Automation Studio Phase 2 W7
//! (reconciliation + compensation resume + Relay-slot release +
//! compensation abandon) over the real stdio NDJSON JSON-RPC
//! transport. Each test spawns a fresh engine binary with its own
//! temporary data directory. Covers the contract matrix §5 crash
//! contract R-3/R-5/R-6/R-7/R-8 (resolution, not crash, tests),
//! the B5 late-reconciliation lifecycle (§6), Gate 1 §8 rule 2b
//! (terminal instances), Gate 2 §3.4 (the six verdicts) and §4.2
//! (the checkStep exec-node path), and the W5 handoff escape hatch
//! (`workflow.abandon_compensation`).
//!
//! Seeding is used ONLY where real time cannot be waited out (a
//! crashed `running` relay leaf + a lapsed instance lease, the W4
//! pattern; a stale `next_reconcile_at` for R-7, since recovery
//! stamps `updated_at = now` on classification). DB writes while
//! the engine is running use a 5 s busy timeout; the engine is idle
//! between RPC calls, so they land immediately.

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
            std::env::temp_dir().join(format!("molecule-w7-test-{}-{}", std::process::id(), n));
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

    /// Direct access to the engine's SQLite file (assert node rows /
    /// outbox events / verdict rows; seed stale state). A 5 s busy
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
            "name": format!("W7 test definition {id}"),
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
    json!({"key": key, "type": "notification.send", "params": {"to": ["op1"], "title": "w7", "body": "w7"}})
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
            "INSERT INTO relay_jobs(id, idempotency_key, capability, ci_id, group_id, nonce, expires_at, authorized_by, created_by, status, logical_operation_id, created_at, updated_at) VALUES (?1, ?2, 'inventory.collect', 'ci-w7', 'grp-w7', 'nonce-w7', '2030-01-01T00:00:00Z', 'admin', 'admin', 'dispatched', ?3, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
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
    let logical_id = format!("wf-node-w7-{n}");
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

fn verdict_count(db: &Connection, instance_id: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM workflow_reconciliation_verdicts WHERE instance_id = ?1",
        params![instance_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn job_row(db: &Connection, logical_id: &str) -> (String, String, String) {
    db.query_row(
        "SELECT id, status, reconciliation_status FROM relay_jobs WHERE logical_operation_id = ?1",
        params![logical_id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        },
    )
    .unwrap()
}

fn job_count(db: &Connection, logical_id: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM relay_jobs WHERE logical_operation_id = ?1",
        params![logical_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn audit_count(db: &Connection, instance_id: &str, action: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM audit WHERE resource = ?1 AND action = ?2",
        params![instance_id, action],
        |r| r.get(0),
    )
    .unwrap()
}

/// Age an uncertain node so the R-7 derived flag fires: recovery
/// stamps `updated_at = now` on classification, so a stale node is
/// simulated by moving both the last-query time and the
/// classification time into the past (a fixed 2026-01-01 is safely
/// more than the 1 h backoff cap before any test run).
fn age_node_stale(db: &Connection, instance_id: &str, node_path: &str) {
    let n = db
        .execute(
            "UPDATE workflow_exec_nodes SET next_reconcile_at = '2026-01-01T00:00:00Z', updated_at = '2026-01-01T00:00:00Z' WHERE instance_id = ?1 AND node_path = ?2",
            params![instance_id, node_path],
        )
        .unwrap();
    assert_eq!(n, 1, "expected exactly one node to age");
}

#[test]
fn w7_r3_reconcile_external_succeeded_resolves_and_releases_slot() {
    // R-3: the adapter confirms the dispatched operation succeeded.
    // The node resolves to `completed`, the Relay slot releases in
    // the same tx, the verdict is recorded, the event fires, the
    // phase unblocks to `pending`, and compensation then resumes
    // without re-running anything (the job is never re-dispatched:
    // same logical operation id, same attempt, same job row).
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w7-r3");
    fail_it(&mut rpc, &admin, &instance_id);
    let res = rpc.ok(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "external_succeeded", "evidenceRef": "relay://job-r3/outcome/succeeded", "note": "adapter confirms the job landed"}),
    );
    assert_eq!(res["nodeStatus"], "completed");
    assert_eq!(res["verdict"], "external_succeeded");
    assert_eq!(res["evidenceSource"], "adapter");
    assert_eq!(
        res["compensationPhase"], "pending",
        "the last unresolved node resolving unblocks compensation (B5 §6 steps 4–5)"
    );
    assert_eq!(res["instanceStatus"], "failed");
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["status"], "completed");
    assert_eq!(node["outputRef"], "relay://job-r3/outcome/succeeded");
    assert_eq!(node["attempt"], 1, "the node was not re-executed");
    assert_eq!(
        node["logicalOperationId"], logical_id,
        "the same logical operation id — no duplicate dispatch"
    );
    assert_eq!(node["reconciliationVerdict"], "external_succeeded");
    assert_eq!(node["nextReconcileAt"], Value::Null);
    assert_eq!(node["reconciliationRequired"], false);
    assert_eq!(node["verdicts"].as_array().unwrap().len(), 1);
    assert_eq!(node["verdicts"][0]["source"], "workflow.reconcile");
    assert_eq!(node["verdicts"][0]["evidenceSource"], "adapter");
    assert_eq!(
        node["verdicts"][0]["evidenceRef"],
        "relay://job-r3/outcome/succeeded"
    );
    assert_eq!(verdict_count(&rpc.db(), &instance_id), 1);
    assert_eq!(job_count(&rpc.db(), &logical_id), 1, "no duplicate job row");
    let (_job_id, job_status, job_recon) = job_row(&rpc.db(), &logical_id);
    assert_eq!(
        job_status, "closed",
        "resolution releases the slot (contract matrix §8.4)"
    );
    assert_eq!(job_recon, "reconciled_succeeded");
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.node.reconciled"),
        1
    );
    assert_eq!(
        outbox_payload(&rpc.db(), &instance_id, "molecule.workflow.node.reconciled")["verdict"],
        "external_succeeded"
    );
    assert_eq!(
        audit_count(&rpc.db(), &instance_id, "workflow.reconcile"),
        1
    );
    assert_eq!(
        audit_count(&rpc.db(), &instance_id, "workflow.compensation.unblocked"),
        1,
        "the unblock is audited (the compensation.unblocked event has no v1 registration — see the W7 report)"
    );
    // The unblocked compensation now resumes and runs to completion.
    let resumed = rpc.ok(
        "workflow.resume_compensation",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(resumed["status"], "failed");
    assert_eq!(resumed["compensationPhase"], "completed");
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, "compensation.comp-1").unwrap()["status"],
        "completed"
    );
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "itsm.notification.sent"),
        1,
        "compensation ran exactly once"
    );
}

#[test]
fn w7_r5_reconcile_without_evidence_refused_then_checkstep_resolves() {
    // R-5: the adapter answers "unknown operation id" — no outcome
    // reference, so no verdict is recorded: "anything less is not
    // evidence". The node stays `uncertain` and only the operator
    // (checkStep) resolves it — the engine never assumes the effect
    // did not happen.
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, _logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w7-r5");
    fail_it(&mut rpc, &admin, &instance_id);
    let (code, msg) = rpc.err(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "external_succeeded"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("evidenceRef"),
        "the refusal must name the missing evidence: {msg}"
    );
    assert_eq!(
        verdict_count(&rpc.db(), &instance_id),
        0,
        "a refused verdict writes no verdict row"
    );
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["status"], "uncertain");
    // The seeded node's classification time is 2026-01-01 (the
    // seed) — but recovery re-stamped updated_at = now, so the
    // flag is false until the node is aged (see R-7).
    assert_eq!(node["reconciliationRequired"], false);
    // The operator checks the real world and resolves it.
    let checked = rpc.ok(
        "workflow.checkStep",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "r", "outcome": "completed", "note": "operator confirmed the relay job landed on the device"}),
    );
    assert_eq!(checked["status"], "failed");
    assert_eq!(
        checked["compensationPhase"], "pending",
        "resolution unblocks compensation"
    );
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["status"], "completed");
    assert_eq!(node["reconciliationVerdict"], "operator_completed");
    assert_eq!(node["verdicts"].as_array().unwrap().len(), 1);
    assert_eq!(node["verdicts"][0]["source"], "workflow.checkStep");
    assert_eq!(node["verdicts"][0]["evidenceSource"], "operator");
    assert_eq!(verdict_count(&rpc.db(), &instance_id), 1);
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.node.reconciled"),
        1
    );
    // And compensation now resumes.
    let resumed = rpc.ok(
        "workflow.resume_compensation",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(resumed["compensationPhase"], "completed");
}

#[test]
fn w7_r6_reconcile_external_in_progress_keeps_node_uncertain() {
    // R-6: the adapter says the operation is still running — on a
    // LIVE (non-terminal) instance, the recovery path: the engine
    // fences the previous owner, queries, receives
    // `external_in_progress`, extends the lease (Gate 2 §4.1), and
    // waits. The node stays `uncertain`, the verdict is recorded,
    // the next query is scheduled (5 min backoff step), nothing is
    // re-dispatched, and the slot stays held. (On a terminal
    // instance rule 2b refuses `external_in_progress` — only
    // completed/failed verdicts are permitted there; see
    // `w7_terminal_instance_retry_and_in_progress_refused`.)
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w7-r6");
    // NOTE: no fail_it — the instance stays waiting (non-terminal).
    let res = rpc.ok(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "external_in_progress", "evidenceRef": "relay://job-r6/status/running", "note": "adapter reports the job still running"}),
    );
    assert_eq!(res["nodeStatus"], "uncertain");
    assert_eq!(
        res["compensationPhase"], "not_started",
        "a live instance has no compensation running"
    );
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["status"], "uncertain");
    assert_eq!(node["reconciliationVerdict"], "external_in_progress");
    assert_eq!(node["attempt"], 1, "no duplicate dispatch");
    assert!(
        node["nextReconcileAt"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "the next reconciliation query is scheduled"
    );
    assert_eq!(
        node["reconciliationRequired"], false,
        "the next query is in the future, so nothing is overdue"
    );
    assert_eq!(node["verdicts"].as_array().unwrap().len(), 1);
    assert_eq!(job_count(&rpc.db(), &logical_id), 1);
    let (_job_id, job_status, _job_recon) = job_row(&rpc.db(), &logical_id);
    assert_eq!(
        job_status, "dispatched",
        "the slot stays held while the job is in progress"
    );
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.node.reconciled"),
        0,
        "an in-progress verdict is not a resolution — no reconciled event"
    );
    assert_eq!(verdict_count(&rpc.db(), &instance_id), 1);
    // A later query finds it finished: the second verdict appends
    // to the history (a wrong verdict is corrected by a new one,
    // never rewritten) and resolves the node. (A resolving verdict
    // on a live instance advances it — the return is the instance
    // JSON, so the resolution is asserted via describe.)
    let advanced = rpc.ok(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "external_succeeded", "evidenceRef": "relay://job-r6/outcome/succeeded"}),
    );
    assert_eq!(
        advanced["status"], "waiting",
        "the run is still at the wait — resolution advances nothing yet"
    );
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["status"], "completed");
    assert_eq!(
        node["verdicts"].as_array().unwrap().len(),
        2,
        "the history is append-only"
    );
    assert_eq!(node["verdicts"][0]["verdict"], "external_in_progress");
    assert_eq!(node["verdicts"][1]["verdict"], "external_succeeded");
    assert_eq!(
        node["nextReconcileAt"],
        Value::Null,
        "resolution clears the next query"
    );
}

#[test]
fn w7_r7_stale_uncertain_node_release_relay_slot() {
    // R-7: a node whose last reconciliation query is 2 h overdue is
    // flagged `reconciliationRequired` (derived, never stored). The
    // operator frees the held slot WITHOUT resolving the node: the
    // job leaves the active set, the node stays `uncertain` and
    // still flagged, the release is audited — and reconciliation
    // still works afterwards.
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w7-r7");
    fail_it(&mut rpc, &admin, &instance_id);
    age_node_stale(&rpc.db(), &instance_id, &relay_path);
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["status"], "uncertain");
    assert_eq!(
        node["reconciliationRequired"], true,
        "a query 2 h overdue (cap 1 h) flags the node"
    );
    let (_job_id, job_status, _job_recon) = job_row(&rpc.db(), &logical_id);
    assert_eq!(job_status, "dispatched", "the slot is still held");
    let released = rpc.ok(
        "workflow.releaseRelaySlot",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "r", "reason": "freeing the slot for another group job; the relay operation may still be running and the node still needs reconciliation"}),
    );
    assert_eq!(released["released"], true);
    assert_eq!(released["nodeStillUncertain"], true);
    assert_eq!(released["groupId"], "grp-w7");
    let (_job_id, job_status, job_recon) = job_row(&rpc.db(), &logical_id);
    assert_eq!(job_status, "released", "the job left the active set");
    assert_eq!(job_recon, "uncertain", "the outcome is still unknown");
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(
        node["status"], "uncertain",
        "releasing the slot never resolves the node"
    );
    assert_eq!(
        node["reconciliationRequired"], true,
        "the node still needs reconciliation"
    );
    assert_eq!(
        audit_count(&rpc.db(), &instance_id, "workflow.relay_slot.release"),
        1,
        "the release is audited with actor + job + reason"
    );
    // A second release is refused — the slot is already free.
    let (code, _) = rpc.err(
        "workflow.releaseRelaySlot",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "r", "reason": "second release"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Reconciliation still works after the release (the slot
    // release and the verdict are independent).
    let res = rpc.ok(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "external_failed", "evidenceRef": "RELAY_TIMEOUT"}),
    );
    assert_eq!(res["nodeStatus"], "failed");
    let (_job_id, job_status, job_recon) = job_row(&rpc.db(), &logical_id);
    assert_eq!(
        job_status, "released",
        "a released job is not re-closed by resolution"
    );
    assert_eq!(
        job_recon, "reconciled_failed",
        "the outcome is now recorded on the job row"
    );
}

#[test]
fn w7_r8_partial_effect_retry_refused_both_paths() {
    // R-8: the operator has evidence the effect partially landed.
    // A retry without attestation is refused on BOTH verdict paths
    // (never auto-retried — a retry of a non-idempotent relay
    // action may repeat an effect that already landed). Resolution
    // proceeds only via a completed/failed verdict. (The refusal
    // under test is the 4C attestation rule, so the instance is
    // live — on a terminal instance rule 2b would refuse the retry
    // first; see `w7_terminal_instance_retry_and_in_progress_refused`.)
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, _logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w7-r8");
    // NOTE: no fail_it — the instance stays waiting (non-terminal).
    let (code, msg) = rpc.err(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "operator_retry"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("attestation"),
        "the refusal must name the missing attestation: {msg}"
    );
    let (code, msg) = rpc.err(
        "workflow.checkStep",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "r", "outcome": "retry"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("attestation"),
        "the refusal must name the missing attestation: {msg}"
    );
    assert_eq!(
        verdict_count(&rpc.db(), &instance_id),
        0,
        "no verdict was recorded by a refused retry"
    );
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, &relay_path).unwrap()["status"],
        "uncertain"
    );
    // Operator-directed remediation: a completed verdict resolves it.
    let advanced = rpc.ok(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "operator_completed", "note": "operator remediated the partial effect by hand and confirmed the outcome"}),
    );
    assert_eq!(
        advanced["status"], "waiting",
        "the run is still at the wait — resolution advances nothing yet"
    );
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["status"], "completed");
    assert_eq!(node["reconciliationVerdict"], "operator_completed");
}

#[test]
fn w7_terminal_instance_retry_and_in_progress_refused() {
    // Gate 1 §8 rule 2b: on a terminal instance only
    // completed/failed verdicts are permitted — a retry would
    // re-execute a step on a failed instance, and an in-progress
    // verdict would schedule work on one. The instance is never
    // reopened.
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, _logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w7-2b");
    fail_it(&mut rpc, &admin, &instance_id);
    let (code, msg) = rpc.err(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "operator_retry", "note": "attested"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("terminal"),
        "the refusal must name the terminal instance: {msg}"
    );
    let (code, _) = rpc.err(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "external_in_progress", "evidenceRef": "relay://job/status/running"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let (code, msg) = rpc.err(
        "workflow.checkStep",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "r", "outcome": "retry", "note": "attested"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("terminal"),
        "the refusal must name the terminal instance: {msg}"
    );
    // A completed verdict is still permitted (and unblocks).
    let res = rpc.ok(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "operator_failed", "note": "operator confirmed the relay job never landed"}),
    );
    assert_eq!(res["nodeStatus"], "failed");
    assert_eq!(
        res["instanceStatus"], "failed",
        "the instance is not reopened"
    );
    assert_eq!(res["compensationPhase"], "pending");
}

#[test]
fn w7_late_reconciliation_refused_terminal() {
    // Contract matrix §6 step 7: a verdict for a node on an
    // instance whose compensation phase is already terminal is a
    // late reconciliation — refused, audited, never changing the
    // terminal outcome. (The phase reaches `abandoned` here via
    // the operator escape hatch; the same refusal applies to
    // `completed` / `partial` / `failed`.)
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, _logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w7-late");
    fail_it(&mut rpc, &admin, &instance_id);
    let abandoned = rpc.ok(
        "workflow.abandon_compensation",
        json!({"sessionId": admin, "instanceId": instance_id, "reason": "operator chose not to resume"}),
    );
    assert_eq!(abandoned["compensationPhase"], "abandoned");
    let (code, msg) = rpc.err(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "external_succeeded", "evidenceRef": "relay://job/outcome/succeeded"}),
    );
    assert_eq!(code, "LATE_RECONCILIATION_REFUSED_TERMINAL");
    assert!(
        msg.contains("abandoned"),
        "the refusal must name the terminal phase: {msg}"
    );
    assert_eq!(
        verdict_count(&rpc.db(), &instance_id),
        0,
        "a refused verdict writes no verdict row"
    );
    assert_eq!(
        audit_count(&rpc.db(), &instance_id, "workflow.reconcile"),
        1,
        "the refusal itself is audited (actor + node + verdict + reason)"
    );
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, &relay_path).unwrap()["status"],
        "uncertain",
        "the terminal outcome is never changed"
    );
    assert_eq!(desc["compensationPhase"], "abandoned");
    // The same refusal on the checkStep path.
    let (code, _) = rpc.err(
        "workflow.checkStep",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "r", "outcome": "completed", "note": "too late"}),
    );
    assert_eq!(code, "LATE_RECONCILIATION_REFUSED_TERMINAL");
}

#[test]
fn w7_checkstep_exec_path_on_live_instance() {
    // Gate 2 §4.2 on a NON-terminal instance: resolving the
    // uncertain relay node before the failure lets the run continue
    // and compensation proceed when `bad` fails — the failure no
    // longer finds an unresolved forward node.
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, _logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w7-live");
    // The instance is still waiting (non-terminal) with the node uncertain.
    let desc = rpc.describe(&admin, &instance_id);
    assert!(!["failed", "cancelled", "completed"].contains(&desc["status"].as_str().unwrap()));
    // Retry without attestation is refused (4C).
    let (code, _) = rpc.err(
        "workflow.checkStep",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "r", "outcome": "retry"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let checked = rpc.ok(
        "workflow.checkStep",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "r", "outcome": "completed", "note": "operator confirmed the relay job landed"}),
    );
    assert_eq!(
        checked["status"], "waiting",
        "the run is still at the wait — resolution advances nothing yet"
    );
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["status"], "completed");
    assert_eq!(node["reconciliationVerdict"], "operator_completed");
    assert_eq!(node["verdicts"].as_array().unwrap().len(), 1);
    assert_eq!(node["verdicts"][0]["source"], "workflow.checkStep");
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.node.reconciled"),
        1
    );
    // Now the failure: no unresolved forward node, so compensation
    // runs straight through.
    let signalled = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {}}),
    );
    assert_eq!(signalled["status"], "failed");
    assert_eq!(signalled["compensationPhase"], "completed");
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, "compensation.comp-1").unwrap()["status"],
        "completed"
    );
}

#[test]
fn w7_describe_verdicts_and_reconciliation_required() {
    // The W7 describe extension: verdict history, latest verdict,
    // next query time, and the derived `reconciliationRequired`
    // flag (false while a query is scheduled in the future, true
    // once it is overdue past the 1 h cap).
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, relay_path, _logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w7-desc");
    // NOTE: no fail_it — the `external_in_progress` verdict is a
    // live-instance (R-6) verdict; on a terminal instance rule 2b
    // refuses it (see `w7_terminal_instance_retry_and_in_progress_refused`).
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["reconciliationVerdict"], Value::Null);
    assert_eq!(node["nextReconcileAt"], Value::Null);
    assert_eq!(
        node["reconciliationRequired"], false,
        "classified just now — nothing overdue"
    );
    assert_eq!(node["verdicts"].as_array().unwrap().len(), 0);
    rpc.ok(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": relay_path, "verdict": "external_in_progress", "evidenceRef": "relay://job/status/running"}),
    );
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["reconciliationVerdict"], "external_in_progress");
    assert!(
        node["nextReconcileAt"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "the next query is scheduled"
    );
    assert_eq!(node["reconciliationRequired"], false);
    assert_eq!(node["verdicts"].as_array().unwrap().len(), 1);
    assert_eq!(node["verdicts"][0]["evidenceSource"], "adapter");
    // Age the next query past the cap: the flag fires.
    age_node_stale(&rpc.db(), &instance_id, &relay_path);
    let desc = rpc.describe(&admin, &instance_id);
    let node = Rpc::node(&desc, &relay_path).expect("relay node");
    assert_eq!(node["reconciliationRequired"], true);
    assert_eq!(
        node["verdicts"].as_array().unwrap().len(),
        1,
        "ageing the node writes no verdict"
    );
}

#[test]
fn w7_resume_compensation_pending_running_and_refusals() {
    // OD-12: `pending` → `running` then the driver runs;
    // `running` re-invokes the driver (re-entrant); completed
    // compensation steps are never re-run (node rows authoritative,
    // position a hint); terminal phases and non-failed instances are
    // refused.
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w7-resume",
        json!({
            "steps": [bad_step()],
            "compensation": [notify("comp-1"), notify("comp-2")],
        }),
    );
    let started = start(&mut rpc, &admin, "wf-w7-resume", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(desc["compensationPhase"], "completed");
    assert_eq!(desc["compensationPosition"], 2);
    // A terminal phase never re-runs.
    let (code, _) = rpc.err(
        "workflow.resume_compensation",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "COMPENSATION_NOT_RESUMABLE");
    // Stall compensation mid-run: comp-1 done, comp-2 pending (its
    // node row removed), phase `running`. Resume re-runs ONLY comp-2.
    {
        let db = rpc.db();
        db.execute(
            "UPDATE workflow_instances SET compensation_phase = 'running', compensation_position = 1 WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
        db.execute(
            "DELETE FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path = 'compensation.comp-2'",
            params![instance_id],
        )
        .unwrap();
    }
    let resumed = rpc.ok(
        "workflow.resume_compensation",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(resumed["compensationPhase"], "completed");
    assert_eq!(resumed["compensationPosition"], 2);
    let desc = rpc.describe(&admin, &instance_id);
    let comp1 = Rpc::node(&desc, "compensation.comp-1").expect("comp-1 row");
    assert_eq!(comp1["status"], "completed");
    assert_eq!(comp1["attempt"], 1, "comp-1 was not re-executed");
    let comp2 = Rpc::node(&desc, "compensation.comp-2").expect("comp-2 row");
    assert_eq!(comp2["status"], "completed");
    assert_eq!(comp2["attempt"], 1);
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "itsm.notification.sent"),
        3,
        "comp-2 ran once more; comp-1 never re-ran"
    );
    // The same stall with phase `pending` (limbo completion left it
    // for W7): resume moves it to `running` first, then runs.
    {
        let db = rpc.db();
        db.execute(
            "UPDATE workflow_instances SET compensation_phase = 'pending', compensation_position = 1 WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
        db.execute(
            "DELETE FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path = 'compensation.comp-2'",
            params![instance_id],
        )
        .unwrap();
    }
    let resumed = rpc.ok(
        "workflow.resume_compensation",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(resumed["compensationPhase"], "completed");
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "itsm.notification.sent"),
        4
    );
    // A non-failed instance has no compensation to resume.
    create_def(&mut rpc, &admin, "wf-w7-resume-live", json!([wait_step()]));
    let live = start(&mut rpc, &admin, "wf-w7-resume-live", json!({}));
    assert_eq!(live["status"], "waiting");
    let live_id = live["id"].as_str().unwrap().to_string();
    let (code, _) = rpc.err(
        "workflow.resume_compensation",
        json!({"sessionId": admin, "instanceId": live_id}),
    );
    assert_eq!(code, "COMPENSATION_NOT_RESUMABLE");
    // A `needs_intervention` phase is blocked until the uncertain
    // nodes resolve (the resolve path moves it to `pending`).
    let (admin2, ni_id, _path, _logical) =
        setup_uncertain_relay(&mut rpc, &admin, "wf-w7-resume-ni");
    fail_it(&mut rpc, &admin2, &ni_id);
    let (code, msg) = rpc.err(
        "workflow.resume_compensation",
        json!({"sessionId": admin2, "instanceId": ni_id}),
    );
    assert_eq!(code, "COMPENSATION_BLOCKED_NEEDS_INTERVENTION");
    assert!(
        msg.contains("resolve"),
        "the refusal must point at resolution: {msg}"
    );
}

#[test]
fn w7_abandon_compensation() {
    // The W5 handoff escape hatch: a compensation run stalled with
    // no progress (phase `running`) can be abandoned by the
    // operator. The phase becomes terminal (`abandoned`) and never
    // runs again; completed steps stay completed, unrun steps stay
    // unrun — abandoning claims no rollback.
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w7-abandon",
        json!({
            "steps": [bad_step()],
            "compensation": [notify("comp-1"), notify("comp-2")],
        }),
    );
    let started = start(&mut rpc, &admin, "wf-w7-abandon", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    // Stall it: comp-1 done, comp-2 unrun, phase `running`.
    {
        let db = rpc.db();
        db.execute(
            "UPDATE workflow_instances SET compensation_phase = 'running', compensation_position = 1 WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
        db.execute(
            "DELETE FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path = 'compensation.comp-2'",
            params![instance_id],
        )
        .unwrap();
    }
    let abandoned = rpc.ok(
        "workflow.abandon_compensation",
        json!({"sessionId": admin, "instanceId": instance_id, "reason": "comp-2's target is decommissioned; no rollback is possible"}),
    );
    assert_eq!(abandoned["compensationPhase"], "abandoned");
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        Rpc::node(&desc, "compensation.comp-1").unwrap()["status"],
        "completed"
    );
    assert!(
        Rpc::node(&desc, "compensation.comp-2").is_none(),
        "comp-2 stays unrun — abandoning claims no rollback"
    );
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "itsm.notification.sent"),
        2,
        "no further compensation ran"
    );
    assert_eq!(
        audit_count(&rpc.db(), &instance_id, "workflow.compensation.abandon"),
        1
    );
    // Terminal: a second abandon, and a resume, are both refused.
    let (code, _) = rpc.err(
        "workflow.abandon_compensation",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "COMPENSATION_NOT_RESUMABLE");
    let (code, _) = rpc.err(
        "workflow.resume_compensation",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "COMPENSATION_NOT_RESUMABLE");
    // `needs_intervention` can also be abandoned (the B5 step-4
    // alternative to resolving and resuming).
    let (admin2, ni_id, _path, _logical) =
        setup_uncertain_relay(&mut rpc, &admin, "wf-w7-abandon-ni");
    fail_it(&mut rpc, &admin2, &ni_id);
    let abandoned = rpc.ok(
        "workflow.abandon_compensation",
        json!({"sessionId": admin2, "instanceId": ni_id, "reason": "operator chose to abandon rather than resolve"}),
    );
    assert_eq!(abandoned["compensationPhase"], "abandoned");
}

#[test]
fn w7_release_relay_slot_refusals() {
    // G2-OD-4 guards: a reason is required (the release
    // acknowledges the operation may still be running); a step with
    // no uncertain relay node holds no slot; an ambiguous step key
    // (several uncertain relay nodes) is refused — resolve by node
    // path via `workflow.reconcile` instead.
    let mut rpc = Rpc::new();
    let admin0 = rpc.first_admin();
    let (admin, instance_id, _relay_path, _logical_id) =
        setup_uncertain_relay(&mut rpc, &admin0, "wf-w7-slot");
    fail_it(&mut rpc, &admin, &instance_id);
    // No reason → refused.
    let (code, _) = rpc.err(
        "workflow.releaseRelaySlot",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "r", "reason": ""}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // No uncertain relay node for this step key → refused.
    let (code, msg) = rpc.err(
        "workflow.releaseRelaySlot",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "bad", "reason": "no relay node here"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("no uncertain relay"),
        "the refusal must name the missing node: {msg}"
    );
    // Ambiguous: a second uncertain relay node sharing the step key
    // (a loop iteration / parallel branch) makes the key unusable.
    {
        let db = rpc.db();
        let token = owner_token(&db, &instance_id);
        seed_crashed_node(
            &db,
            &instance_id,
            "steps.gate.then.steps.r2",
            "steps.gate.then",
            "r",
            "relay.job.submit",
            "wf-node-w7-slot-2",
            &token,
            true,
        );
        // The seed is a crashed `running` row; recovery is not
        // re-run here, so classify it directly (as recovery would).
        db.execute(
            "UPDATE workflow_exec_nodes SET status = 'uncertain', locked_by = NULL, lease_expires_at = NULL WHERE instance_id = ?1 AND node_path = 'steps.gate.then.steps.r2'",
            params![instance_id],
        )
        .unwrap();
    }
    let (code, msg) = rpc.err(
        "workflow.releaseRelaySlot",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "r", "reason": "ambiguous key"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("2 uncertain"),
        "the refusal must name the ambiguity: {msg}"
    );
    // ...but reconciling by node path still works for either node.
    let res = rpc.ok(
        "workflow.reconcile",
        json!({"sessionId": admin, "instanceId": instance_id, "nodePath": "steps.gate.then.steps.r", "verdict": "operator_completed", "note": "resolved by path"}),
    );
    assert_eq!(res["nodeStatus"], "completed");
}
