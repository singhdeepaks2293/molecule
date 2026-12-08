//! Kill tests for the workflow engine (P-D / NB-3, Automation
//! Studio prerequisite). Each test spawns a fresh engine binary with
//! its own temporary data directory, arms a test-only crash point
//! (or a fake-worker silent window), kills the engine with SIGKILL
//! mid-step, restarts on the same data dir, and asserts the durable
//! state — proving atomicity, not just classification: a seeded
//! post-crash row can only prove the classifier, never that a
//! half-committed transition rolls back as a unit.
//!
//! The crash-point hook lives in `rust/src/workflow.rs`
//! (`MOLECULE_TEST_CRASH_POINT`, read once at engine startup; unset
//! = entirely inert). An armed point writes a marker file
//! `<data_dir>/crash-point-<name>` and a `CRASH_POINT_REACHED`
//! stderr line, then PAUSES in a sleep loop — it never self-kills
//! and never writes engine state, so the test's SIGKILL is what
//! proves WAL durability. Linux-only scope (SIGKILL is POSIX).
//! `cargo test --release --test workflow_kill_tests` (Phase 2 §18
//! mandates `--release`; the debug per-test cost makes a debug kill
//! suite impractical).
//!
//! Hook points implemented in this round (Gate 2 §5.2 / Gate 1 D §9
//! rows in brackets):
//!   K1 "before-lock-tx"                 [C1 / D3]
//!   K2 "after-lock-before-dispatch"     [C2 / D4, R-1 shape]
//!   K3 (no engine hook)                [C3 / D5, R-2/R-6 shape —
//!     fake-worker silent window: FAKE_WORKER_SILENT_FIRST_DISPATCH=1
//!     + FAKE_WORKER_SILENT_SECONDS past ACK_TIMEOUT_SECS=20]
//!   K4 "after-effect-before-outcome-tx" [C4 / D6, R-3 shape]
//!   K5 "mid-outcome-tx"                 [R-4 — inside the outcome tx,
//!     after the node-row UPDATE, before the outbox-event insert]
//!   K6 "after-outcome-tx"               [C5 / D7]
//!   K7 "mid-compensation" / "mid-cancel" [D12 / D18 — hook placed;
//!     "mid-compensation" has a green test in W4
//!     (`kill_mid_compensation_never_reruns`); "mid-cancel" still
//!     needs a D18 test once `cancel_instance` covers non-terminal
//!     nodes in one tx]
//!   K8 "mid-recovery"                   [D17 — hook placed; green
//!     test in W4 (`kill_mid_recovery_leaves_no_half_recovered_instance`)]
//!
//! Seeding is used ONLY where real time cannot be waited out: the
//! step lease is 300 s (`STEP_LEASE_SECS`), so after a kill the
//! lease is seeded into the past (engine stopped) before the
//! restart that must classify the step — labelled as such in each
//! test. Seeding never substitutes for the kill itself.
//!
//! W4 DONE (Automation Studio Phase 2 W4, issue #26) — the
//! follow-ups above are closed here, not just recorded:
//! * K5 audit half (OD-19): audit moved inside the outcome tx, so
//!   `kill_mid_outcome_tx_rolls_back_node_row_and_outbox` now also
//!   asserts no `workflow.step.completed` audit row survives the
//!   kill. D §9 rows 25/28 ("audit-write failure rolls the
//!   transition back", "crash between state commit and audit is
//!   impossible") are addressed by the same construction: the audit
//!   is inside the tx, so there is no between.
//! * `uncertain` classification: recovery marks an interpreter
//!   relay node `uncertain` when a `relay_jobs` row exists for its
//!   logical operation id, `state-check` otherwise (flat steps keep
//!   `state-check` — they have no `uncertain`). Proven by
//!   `kill_during_relay_dispatch_marks_uncertain` (live dispatch,
//!   interpreter definition); the flat K3 test keeps its
//!   `state-check` assertion.
//! * K7/K8 green tests: `kill_mid_compensation_never_reruns` (D12)
//!   and `kill_mid_recovery_leaves_no_half_recovered_instance`
//!   (D17) are written and green.
//! * K10 "mid-lease-renewal": closed by construction — a renewal
//!   is a single UPDATE (either extended or not), so there is no
//!   multi-statement window to hook; timing/seed fallback stands.
//! * "mid-limbo": no hook placed — the limbo completion is a single
//!   in_tx (the same mechanism the K5 test proves for the outcome
//!   tx); a dedicated hook would prove nothing new.
//!
//! W7 FOLLOW-UPS (recorded, not written red — the full suite must
//! stay green; these land when the named work item lands):
//! * R-3/R-5/R-6/R-7/R-8 resolution: all need
//!   `workflow.reconcile` + the v25 schema (`workflow_exec_nodes`,
//!   `logical_operation_id`, verdict history) and/or new fake-worker
//!   modes ("apply effect then lose the record", "partial result").
//!   Tests to add: `kill_after_effect_reconciles_to_completed`
//!   (K4 + reconcile, R-3), `kill_worker_mid_job_reports_unknown_id`
//!   (R-5), `kill_engine_while_adapter_in_progress_waits` (K3
//!   variant, R-6), `stale_in_progress_escalates_after_backoff_cap`
//!   (seeded `next_reconcile_at`, R-7), `partial_effect_never_retried`
//!   (R-8). The reconcilable-adapter fake-worker query mode is a
//!   W7 dependency of the same tests.
//! * K9 "mid-maintenance-tick" (W7): no tick pass exists yet (the
//!   60 s tick calling `workflow.recover` is not in the engine);
//!   the hook point cannot be placed until it does. D19 + R-7's
//!   tick-driven escalation follow it.
//! * Gate 3 §5.4 parallel rows P-1–P-7 (W2/W12): `control.parallel`
//!   does not exist yet; the harness must include them once it does.
//! * Phase 7 §14 mid-publish / mid-tick kill-tests: out of P-D
//!   scope, noted so they are not smuggled in.
//! * D §9 rows 8/9/10/11/16/19/22/26/29/30/31 (branch, loop,
//!   nested container, legacy conversion, maintenance tick,
//!   snapshot-hash mismatch, repeated-recovery idempotence,
//!   `needs_intervention` no-op, terminal compensation refusal,
//!   waiting-compensation refusal): same file, same pattern, but
//!   Phase 2 / Gate 3 follow-on — not required to close NB-3.
//! * D §9 rows 24/27/32/33 are authorization tests, excluded from
//!   the kill harness by design.
//!
//! VireoNet patterns adapted as assertions here (no VireoNet code
//! copied): leased locks stolen only after expiry, live locks
//! refused (`safety.py` DeviceLockService); stop dispatching on
//! failure rather than retrying into an unknown state
//! (`safety.py:150` run_waves abort threshold); reconciliation
//! verdicts require evidence — silence is never evidence of success
//! or of no-effect (`prepost/engine.py` run_compare).

use chrono::{Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration as StdDuration, Instant};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Absolute path to a python3 the engine may spawn as the Relay
/// runtime (MOLECULE_RELAY_PYTHON must name an existing file).
fn python3_path() -> String {
    if let Ok(out) = Command::new("which").arg("python3").output() {
        let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !p.is_empty() && std::path::Path::new(&p).exists() {
            return p;
        }
    }
    let fallback = "/usr/bin/python3";
    assert!(
        std::path::Path::new(fallback).exists(),
        "no python3 found (which python3 empty and {fallback} missing); the fake worker cannot run"
    );
    fallback.to_string()
}

struct Rpc {
    child: Option<Child>,
    stdin: Option<std::process::ChildStdin>,
    reader: Option<BufReader<std::process::ChildStdout>>,
    next_id: u64,
    dir: std::path::PathBuf,
    /// Extra env vars set on the engine spawn only (per-engine,
    /// never process-global) — crash points, fake-worker modes.
    extra_env: Vec<(String, String)>,
    /// Whether the fake Relay worker is wired (MOLECULE_RELAY_WORKER
    /// + MOLECULE_RELAY_PYTHON). Only the K3 test needs it.
    relay: bool,
}

impl Rpc {
    #[allow(dead_code)]
    fn new() -> Self {
        Self::new_with_extra_env(vec![], false)
    }

    fn new_with_extra_env(extra_env: Vec<(String, String)>, relay: bool) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-kill-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut rpc = Rpc {
            child: None,
            stdin: None,
            reader: None,
            next_id: 1,
            dir,
            extra_env,
            relay,
        };
        rpc.spawn();
        rpc
    }

    /// Arm (or disarm with `None`) the crash points for the NEXT
    /// spawn. The env var is read once at engine startup, so a
    /// change only takes effect after a restart.
    fn set_crash_points(&mut self, points: Option<&str>) {
        self.extra_env
            .retain(|(k, _)| k != "MOLECULE_TEST_CRASH_POINT");
        if let Some(p) = points {
            self.extra_env
                .push(("MOLECULE_TEST_CRASH_POINT".to_string(), p.to_string()));
        }
    }

    fn spawn(&mut self) {
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut cmd = Command::new(bin);
        cmd.env("MOLECULE_DATA_DIR", &self.dir)
            .env("MOLECULE_LOG", "error")
            .envs(self.extra_env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        if self.relay {
            let worker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fake_relay_worker.py");
            assert!(worker.exists(), "fake worker missing: {}", worker.display());
            cmd.env("MOLECULE_RELAY_WORKER", &worker)
                .env("MOLECULE_RELAY_PYTHON", python3_path());
        }
        let mut child = cmd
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

    /// SIGKILL the engine (`Child::kill` sends SIGKILL on Unix)
    /// without deleting the data directory. The engine is dead on
    /// return; the test then asserts on the durable state.
    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stdin = None;
        self.reader = None;
    }

    /// Restart the engine on the same data directory (restart
    /// recovery runs on startup) with the current env.
    fn restart(&mut self) {
        self.kill();
        self.spawn();
    }

    /// Write one JSON-RPC request line without waiting for the
    /// reply — the call under test is expected to pause at a crash
    /// point (or in the silent-worker window) and never answer
    /// until killed. Reading the reply would block forever.
    fn send(&mut self, method: &str, params: Value) {
        let id = self.next_id;
        self.next_id += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        let stdin = self.stdin.as_mut().expect("engine stdin");
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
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

    fn login_as(&mut self, username: &str) -> String {
        let login = self.ok(
            "auth.login",
            json!({"username": username, "password": "correct-horse-battery"}),
        );
        login["sessionId"].as_str().unwrap().to_string()
    }

    fn create_user(&mut self, admin: &str, username: &str, roles: Value) {
        self.ok(
            "users.create",
            json!({"sessionId": admin, "username": username, "password": "correct-horse-battery", "displayName": username, "roles": roles}),
        );
    }

    /// admin + op1 (Operator) + appr1 (Approver) + ro1 (Read-Only).
    fn users(&mut self) -> (String, String, String, String) {
        let admin = self.first_admin();
        self.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
        self.create_user(&admin, "appr1", json!(["Approver"]));
        self.create_user(&admin, "ro1", json!(["Read-Only"]));
        let op = self.login_as("op1");
        let appr = self.login_as("appr1");
        let ro = self.login_as("ro1");
        (admin, op, appr, ro)
    }

    fn events(&mut self, admin: &str, filter: Value) -> Vec<Value> {
        let mut params = json!({"sessionId": admin, "limit": 200});
        if let Some(obj) = filter.as_object() {
            for (k, v) in obj {
                params[k] = v.clone();
            }
        }
        let res = self.ok("events.list", params);
        res["events"].as_array().unwrap().clone()
    }

    /// Direct SQLite access to the engine's database. Writes only
    /// while the engine is stopped (lease seeding); reads while
    /// running are WAL-safe concurrent readers.
    fn db(&self) -> Connection {
        Connection::open(self.dir.join("molecule.db")).unwrap()
    }

    /// Wait (bounded) for a crash-point marker file to appear —
    /// proof the engine reached the armed point and is paused there.
    fn wait_marker(&self, name: &str) {
        let path = self.dir.join(format!("crash-point-{name}"));
        let start = Instant::now();
        while start.elapsed() < StdDuration::from_secs(30) {
            if path.exists() {
                return;
            }
            std::thread::sleep(StdDuration::from_millis(200));
        }
        panic!(
            "crash point {name} marker never appeared in 30 s (dir {})",
            self.dir.display()
        );
    }

    /// Wait (bounded) for a relay job to reach an in-flight state —
    /// proof the engine is inside the external request (K3 window).
    /// Returns the job id.
    fn wait_relay_in_flight(&self) -> String {
        let start = Instant::now();
        while start.elapsed() < StdDuration::from_secs(30) {
            {
                let db = self.db();
                let row: Option<(String, String)> = db
                    .query_row(
                        "SELECT id, status FROM relay_jobs WHERE status IN ('dispatched', 'acknowledged', 'running') ORDER BY rowid ASC LIMIT 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .ok();
                if let Some((id, _)) = row {
                    return id;
                }
            }
            std::thread::sleep(StdDuration::from_millis(200));
        }
        panic!("no relay job reached an in-flight state in 30 s");
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        self.kill();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Open window: started an hour ago, ends in three hours.
fn open_window() -> (String, String) {
    let now = Utc::now();
    let fmt = |t: chrono::DateTime<Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    (fmt(now - Duration::hours(1)), fmt(now + Duration::hours(3)))
}

/// A definition of `n` plain `notification.send` steps (each to the
/// admin user, which always exists). Local, fast, no devices — the
/// step completes inside one RPC call unless a crash point pauses
/// it, which is exactly what the K1/K2/K4/K5/K6 tests need.
fn notify_definition(admin: &str, id: &str, n: usize) -> Value {
    let steps: Vec<Value> = (1..=n)
        .map(|i| {
            json!({"key": format!("notify-{i}"), "type": "notification.send", "params": {"to": ["admin"], "title": format!("Kill test step {i}"), "body": "Crash-point harness probe."}})
        })
        .collect();
    json!({
        "sessionId": admin,
        "id": id,
        "name": format!("Kill test definition {id}"),
        "trigger": {"eventType": "itsm.incident.created", "condition": null},
        "steps": steps
    })
}

/// (status, locked_by, lease_expires_at, attempt) for one step row.
fn step_row(
    db: &Connection,
    instance_id: &str,
    key: &str,
) -> (String, Option<String>, Option<String>, i64) {
    db.query_row(
        "SELECT status, locked_by, lease_expires_at, attempt FROM workflow_steps WHERE instance_id = ?1 AND step_key = ?2",
        params![instance_id, key],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .unwrap_or_else(|e| panic!("no workflow_steps row for {instance_id}/{key}: {e}"))
}

/// How many workflow_steps rows exist for an instance/step key.
fn step_row_count(db: &Connection, instance_id: &str, key: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM workflow_steps WHERE instance_id = ?1 AND step_key = ?2",
        params![instance_id, key],
        |r| r.get(0),
    )
    .unwrap()
}

/// How many outbox events of one type the instance produced.
fn instance_outbox_count(db: &Connection, instance_id: &str, event_type: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = ?2",
        params![instance_id, event_type],
        |r| r.get(0),
    )
    .unwrap()
}

/// Seed helper — ONLY where real time cannot be waited out: the
/// step lease is 300 s, so a killed step's lease is moved into the
/// past (engine stopped) to stand in for 300 s passing, letting
/// restart recovery classify it. Never a substitute for the kill.
fn expire_step_lease(db: &Connection, instance_id: &str) {
    let n = db
        .execute(
            "UPDATE workflow_steps SET lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?1 AND status = 'running'",
            params![instance_id],
        )
        .unwrap();
    assert_eq!(n, 1, "expected exactly one running step to expire");
}

/// Seed helper — the instance-lease half of the same 300 s stand-in
/// (W4 / OD-14): a restarted engine refuses an instance whose lease
/// is still live and held by another token (INSTANCE_LEASED), so
/// every test that restarts and then advances or recovers must
/// expire the instance lease too. K1/K6 have no running step, so
/// they call only this one.
fn expire_instance_lease(db: &Connection, instance_id: &str) {
    let n = db
        .execute(
            "UPDATE workflow_instances SET instance_lease_expires_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
    assert_eq!(n, 1, "expected exactly one instance lease to expire");
}

/// The engine process that currently owns an instance (its fencing
/// token). A step locked by that engine carries the same value in
/// `locked_by` — W4 stamps the engine's owner token there instead
/// of the old `system:workflow` constant.
fn instance_owner_token(db: &Connection, instance_id: &str) -> Option<String> {
    db.query_row(
        "SELECT owner_token FROM workflow_instances WHERE id = ?1",
        params![instance_id],
        |r| r.get(0),
    )
    .unwrap()
}

/// (status, locked_by, lease_expires_at, logical_operation_id) for
/// one exec node row.
fn node_row(
    db: &Connection,
    instance_id: &str,
    node_path: &str,
) -> (String, Option<String>, Option<String>, Option<String>) {
    db.query_row(
        "SELECT status, locked_by, lease_expires_at, logical_operation_id FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path = ?2",
        params![instance_id, node_path],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .unwrap_or_else(|e| panic!("no workflow_exec_nodes row for {instance_id}/{node_path}: {e}"))
}

/// Seed helper — expire a running exec node's lease (the 300 s
/// stand-in for nodes, mirroring expire_step_lease for flat steps).
fn expire_node_lease(db: &Connection, instance_id: &str, node_path: &str) {
    let n = db
        .execute(
            "UPDATE workflow_exec_nodes SET lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?1 AND node_path = ?2 AND status = 'running'",
            params![instance_id, node_path],
        )
        .unwrap();
    assert_eq!(n, 1, "expected exactly one running node to expire");
}

fn instance_count(db: &Connection) -> i64 {
    db.query_row("SELECT COUNT(*) FROM workflow_instances", [], |r| r.get(0))
        .unwrap()
}

fn instance_status(db: &Connection, instance_id: &str) -> String {
    db.query_row(
        "SELECT status FROM workflow_instances WHERE id = ?1",
        params![instance_id],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn kill_before_lock_leaves_pending_and_relocks() {
    // K1 / Gate 2 C1 / D3: kill before the lock tx commits.
    let mut rpc = Rpc::new_with_extra_env(
        vec![(
            "MOLECULE_TEST_CRASH_POINT".to_string(),
            "before-lock-tx".to_string(),
        )],
        false,
    );
    let admin = rpc.first_admin();
    rpc.ok(
        "workflow.definition.create",
        notify_definition(&admin, "wf-kill-k1", 1),
    );
    rpc.send(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-kill-k1", "triggerEventId": "evt-kill-k1-1"}),
    );
    rpc.wait_marker("before-lock-tx");
    rpc.kill();
    // The step row was inserted (pending) before the lock tx; the
    // lock itself never committed.
    let instance_id = {
        let db = rpc.db();
        let id: String = db
            .query_row(
                "SELECT id FROM workflow_instances WHERE definition_id = 'wf-kill-k1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(instance_count(&db), 1, "exactly one instance must exist");
        let (status, locked_by, lease, attempt) = step_row(&db, &id, "notify-1");
        assert_eq!(status, "pending", "unlocked step must stay pending");
        assert_eq!(locked_by, None, "no owner may hold the lock");
        assert_eq!(lease, None, "no lease may be held");
        assert_eq!(attempt, 0, "no attempt may have started");
        // W4: the restarted engine must be able to own the instance
        // (its lease is expired, standing in for 300 s passing).
        expire_instance_lease(&db, &id);
        id
    };
    // Restart disarmed: re-advance must lock normally and complete
    // the instance, with no duplicate instance.
    rpc.set_crash_points(None);
    rpc.restart();
    let admin = rpc.login_as("admin");
    let out = rpc.ok(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(
        out["status"], "completed",
        "instance must complete on re-advance"
    );
    let db = rpc.db();
    assert_eq!(
        instance_count(&db),
        1,
        "no duplicate instance on re-advance"
    );
    let (status, _, _, attempt) = step_row(&db, &instance_id, "notify-1");
    assert_eq!(status, "completed");
    assert_eq!(attempt, 1, "exactly one attempt may have run");
}

#[test]
fn kill_after_lock_before_dispatch_marks_state_check_not_blind_retry() {
    // K2 / Gate 2 C2 / D4 (R-1 shape): kill after the lock tx
    // commits, before the external request is sent. Recovery marks
    // the step `state-check` — never a blind re-execute. The
    // `uncertain` branch is interpreter-only (a relay node with a
    // job row; see `kill_during_relay_dispatch_marks_uncertain`):
    // this flat local step stays `state-check`.
    let mut rpc = Rpc::new_with_extra_env(
        vec![(
            "MOLECULE_TEST_CRASH_POINT".to_string(),
            "after-lock-before-dispatch".to_string(),
        )],
        false,
    );
    let admin = rpc.first_admin();
    rpc.ok(
        "workflow.definition.create",
        notify_definition(&admin, "wf-kill-k2", 1),
    );
    rpc.send(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-kill-k2", "triggerEventId": "evt-kill-k2-1"}),
    );
    rpc.wait_marker("after-lock-before-dispatch");
    rpc.kill();
    // Durable state at the kill: the lock tx committed — step
    // running, owned, leased — but no outcome exists yet.
    let instance_id = {
        let db = rpc.db();
        let id: String = db
            .query_row(
                "SELECT id FROM workflow_instances WHERE definition_id = 'wf-kill-k2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let (status, locked_by, lease, attempt) = step_row(&db, &id, "notify-1");
        assert_eq!(
            status, "running",
            "lock tx must have committed before the kill"
        );
        assert_eq!(
            locked_by,
            instance_owner_token(&db, &id),
            "the lock holder must be the engine that owns the instance (W4 owner token)"
        );
        assert!(lease.is_some(), "the lock must hold a lease");
        assert_eq!(attempt, 1);
        assert_eq!(
            instance_outbox_count(&db, &id, "molecule.workflow.step_completed"),
            0,
            "no outcome event may exist yet"
        );
        // Stand in for 300 s passing (lease seeding, engine stopped).
        expire_step_lease(&db, &id);
        expire_instance_lease(&db, &id);
        id
    };
    // Restart: recovery expires the stale lease and marks the step
    // state-check — never a blind re-execute.
    rpc.set_crash_points(None);
    rpc.restart();
    let admin = rpc.login_as("admin");
    assert!(
        rpc.events(
            &admin,
            json!({"eventType": "molecule.workflow.resumed_after_restart"}),
        )
        .iter()
        .any(|e| e["event_type"] == "molecule.workflow.resumed_after_restart"),
        "recovery must emit resumed_after_restart"
    );
    let db = rpc.db();
    let (status, locked_by, lease, attempt) = step_row(&db, &instance_id, "notify-1");
    assert_eq!(
        status, "state-check",
        "the crashed step must be state-checked, never blindly retried"
    );
    assert_eq!(locked_by, None, "the stale lock must be cleared on reclaim");
    assert_eq!(lease, None);
    assert_eq!(attempt, 1, "the crashed attempt must not be re-counted");
    drop(db);
    // advance refuses while a step is in state-check.
    let (code, msg) = rpc.err(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("state-check"),
        "refusal must name the step state: {msg}"
    );
    // Recovery is idempotent: a second restart emits no new
    // resumed_after_restart event.
    rpc.restart();
    let admin = rpc.login_as("admin");
    let events = rpc.events(
        &admin,
        json!({"eventType": "molecule.workflow.resumed_after_restart"}),
    );
    assert_eq!(events.len(), 1, "restart recovery must be idempotent");
}

#[test]
fn kill_after_effect_before_outcome_tx_marks_state_check() {
    // K4 / Gate 2 C4 / D6 (R-3 shape): kill after the action
    // returned Completed, before the outcome tx opens. The effect
    // (notification events) is durable, the step outcome is not —
    // the case reconciliation exists for. Recovery marks the step
    // `state-check` (flat local step; `uncertain` is interpreter
    // relay-node only — see `kill_during_relay_dispatch_marks_uncertain`).
    let mut rpc = Rpc::new_with_extra_env(
        vec![(
            "MOLECULE_TEST_CRASH_POINT".to_string(),
            "after-effect-before-outcome-tx".to_string(),
        )],
        false,
    );
    let admin = rpc.first_admin();
    rpc.ok(
        "workflow.definition.create",
        notify_definition(&admin, "wf-kill-k4", 1),
    );
    rpc.send(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-kill-k4", "triggerEventId": "evt-kill-k4-1"}),
    );
    rpc.wait_marker("after-effect-before-outcome-tx");
    rpc.kill();
    let instance_id = {
        let db = rpc.db();
        let id: String = db
            .query_row(
                "SELECT id FROM workflow_instances WHERE definition_id = 'wf-kill-k4'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let (status, locked_by, lease, attempt) = step_row(&db, &id, "notify-1");
        assert_eq!(
            status, "running",
            "no outcome tx may have committed before the kill"
        );
        assert_eq!(
            locked_by,
            instance_owner_token(&db, &id),
            "the lock holder must be the engine that owns the instance (W4 owner token)"
        );
        assert!(lease.is_some());
        assert_eq!(attempt, 1);
        assert_eq!(
            instance_outbox_count(&db, &id, "molecule.workflow.step_completed"),
            0,
            "no outcome event may exist yet"
        );
        // The action's own effect IS durable (its own tx committed
        // before the hook): the notification event was enqueued.
        assert_eq!(
            instance_outbox_count(&db, &id, "itsm.notification.sent"),
            1,
            "the completed action's effect must survive the kill"
        );
        // Stand in for 300 s passing (lease seeding, engine stopped).
        expire_step_lease(&db, &id);
        expire_instance_lease(&db, &id);
        id
    };
    rpc.set_crash_points(None);
    rpc.restart();
    let admin = rpc.login_as("admin");
    let db = rpc.db();
    let (status, locked_by, _, _) = step_row(&db, &instance_id, "notify-1");
    assert_eq!(
        status, "state-check",
        "the crashed step must be state-checked, never blindly retried"
    );
    assert_eq!(locked_by, None);
    drop(db);
    let (code, _) = rpc.err(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn kill_mid_outcome_tx_rolls_back_node_row_and_outbox() {
    // K5 / R-4 shape (node-row + outbox + audit): kill INSIDE the
    // outcome tx, after the node-row UPDATE, before the outbox-event
    // insert. The tx must roll back as a unit — the step must NOT be
    // completed, no outcome event may exist, and (W4 / OD-19) no
    // `workflow.step.completed` audit row may exist either: the
    // audit row is inside the outcome tx, so a kill at K5 rolls it
    // back with the transition.
    let mut rpc = Rpc::new_with_extra_env(
        vec![(
            "MOLECULE_TEST_CRASH_POINT".to_string(),
            "mid-outcome-tx".to_string(),
        )],
        false,
    );
    let admin = rpc.first_admin();
    rpc.ok(
        "workflow.definition.create",
        notify_definition(&admin, "wf-kill-k5", 1),
    );
    rpc.send(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-kill-k5", "triggerEventId": "evt-kill-k5-1"}),
    );
    rpc.wait_marker("mid-outcome-tx");
    rpc.kill();
    // Durable state at the kill: the outcome tx rolled back — the
    // step is still running (lock tx committed), the lock event
    // exists, the outcome event does not.
    let instance_id = {
        let db = rpc.db();
        let id: String = db
            .query_row(
                "SELECT id FROM workflow_instances WHERE definition_id = 'wf-kill-k5'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let (status, _, _, _) = step_row(&db, &id, "notify-1");
        assert_eq!(
            status, "running",
            "killing inside the outcome tx must roll the node row back to running, not completed"
        );
        assert_eq!(
            instance_outbox_count(&db, &id, "molecule.workflow.step_completed"),
            0,
            "no outcome event may exist: the tx rolled back as a unit"
        );
        assert_eq!(
            instance_outbox_count(&db, &id, "molecule.workflow.step_started"),
            1,
            "the lock tx (committed before the kill) must still have its event"
        );
        // Stand in for 300 s passing (lease seeding, engine stopped).
        expire_step_lease(&db, &id);
        expire_instance_lease(&db, &id);
        id
    };
    // Restart: recovery classifies the rolled-back step state-check
    // (R-4: same as R-3 from durable state alone).
    rpc.set_crash_points(None);
    rpc.restart();
    let admin = rpc.login_as("admin");
    let db = rpc.db();
    let (status, locked_by, _, _) = step_row(&db, &instance_id, "notify-1");
    assert_eq!(status, "state-check");
    assert_eq!(locked_by, None);
    // W4 (OD-19): the outcome audit row is inside the outcome tx,
    // so the kill must have rolled it back too.
    let audit_n: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM audit WHERE resource = ?1 AND action = 'workflow.step.completed'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        audit_n, 0,
        "no workflow.step.completed audit row may survive a kill inside the outcome tx"
    );
    drop(db);
    let (code, _) = rpc.err(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn kill_after_outcome_commit_advances_without_reexecution() {
    // K6 / Gate 2 C5 / D7: kill after the outcome tx commits,
    // before the next loop iteration. The completed step must stay
    // completed (attempt unchanged) and the next step must run on
    // resume — never re-executed.
    let mut rpc = Rpc::new_with_extra_env(
        vec![(
            "MOLECULE_TEST_CRASH_POINT".to_string(),
            "after-outcome-tx".to_string(),
        )],
        false,
    );
    let admin = rpc.first_admin();
    rpc.ok(
        "workflow.definition.create",
        notify_definition(&admin, "wf-kill-k6", 2),
    );
    rpc.send(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-kill-k6", "triggerEventId": "evt-kill-k6-1"}),
    );
    rpc.wait_marker("after-outcome-tx");
    rpc.kill();
    // Durable state at the kill: step 1 completed, step 2 never
    // started (no row yet — it is created by the next loop pass).
    let instance_id = {
        let db = rpc.db();
        let id: String = db
            .query_row(
                "SELECT id FROM workflow_instances WHERE definition_id = 'wf-kill-k6'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let (status, _, _, attempt) = step_row(&db, &id, "notify-1");
        assert_eq!(
            status, "completed",
            "the committed outcome must survive the kill"
        );
        assert_eq!(attempt, 1);
        assert_eq!(
            instance_outbox_count(&db, &id, "molecule.workflow.step_completed"),
            1,
            "exactly one outcome event (step 1) may exist"
        );
        assert_eq!(
            step_row_count(&db, &id, "notify-2"),
            0,
            "step 2 must not have started"
        );
        // W4: the restarted engine must be able to own the instance
        // for the resume advance (its lease is expired, standing in
        // for 300 s passing).
        expire_instance_lease(&db, &id);
        id
    };
    // Restart disarmed: resume must run step 2 and complete the
    // instance without re-executing step 1.
    rpc.set_crash_points(None);
    rpc.restart();
    let admin = rpc.login_as("admin");
    let out = rpc.ok(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(
        out["status"], "completed",
        "instance must complete on resume"
    );
    let db = rpc.db();
    assert_eq!(instance_status(&db, &instance_id), "completed");
    let (s1, _, _, a1) = step_row(&db, &instance_id, "notify-1");
    let (s2, _, _, a2) = step_row(&db, &instance_id, "notify-2");
    assert_eq!(
        (s1.as_str(), a1),
        ("completed", 1),
        "step 1 must not be re-executed"
    );
    assert_eq!(
        (s2.as_str(), a2),
        ("completed", 1),
        "step 2 must run exactly once on resume"
    );
    assert_eq!(
        instance_outbox_count(&db, &instance_id, "molecule.workflow.step_completed"),
        2,
        "exactly one outcome event per step"
    );
}

// ---------------------------------------------------------------------------
// K3 — kill during the external request (fake-worker silent window)
// ---------------------------------------------------------------------------

/// One lab target, fully wired: CI in a lab-only group, primary ssh
/// endpoint, ios-xe platform facts, a password credential, and a
/// trusted host key. (Same shape as relay_step16_tests.rs.)
struct LabTarget {
    ci_id: String,
    #[allow(dead_code)]
    group_id: String,
}

fn make_ci(rpc: &mut Rpc, op: &str, class: &str, name: &str, attrs: Value) -> Value {
    rpc.ok(
        "itsm.cmdb.createCi",
        json!({"sessionId": op, "ciClass": class, "name": name, "ownerId": "op1", "attributes": attrs}),
    )
}

fn lab_target(rpc: &mut Rpc, admin: &str, op: &str, name: &str, address: &str) -> LabTarget {
    let ci = make_ci(rpc, op, "switch", name, json!({"managementIp": address}));
    let ci_id = ci["id"].as_str().unwrap().to_string();
    let group = rpc.ok(
        "relay.group.create",
        json!({"sessionId": admin, "name": format!("lab-{name}"), "rolloutStage": "canary", "labOnly": true}),
    );
    let group_id = group["id"].as_str().unwrap().to_string();
    rpc.ok(
        "relay.group.addMember",
        json!({"sessionId": admin, "groupId": group_id, "ciId": ci_id}),
    );
    let endpoint = rpc.ok(
        "relay.endpoint.create",
        json!({"sessionId": admin, "ciId": ci_id, "kind": "ssh", "address": address, "port": 22, "transport": "ssh", "isPrimary": true}),
    );
    let endpoint_id = endpoint["id"].as_str().unwrap().to_string();
    rpc.ok(
        "relay.device.setPlatformFacts",
        json!({"sessionId": admin, "ciId": ci_id, "platform": "ios-xe", "platformVersion": "17.9.1", "model": "PRE-SET-MODEL", "serial": "PRE-SET-SERIAL", "source": "manual", "confidence": "unverified"}),
    );
    let cred = rpc.ok(
        "relay.device.setCredential",
        json!({"sessionId": admin, "ciId": ci_id, "endpointId": endpoint_id, "kind": "password", "privilege": "read-only", "username": "labuser", "value": "lab-secret-password"}),
    );
    let _ = cred;
    rpc.ok(
        "relay.hostkey.trust",
        json!({"sessionId": admin, "host": address, "fingerprint": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", "endpointId": endpoint_id}),
    );
    LabTarget { ci_id, group_id }
}

fn full_change_params(op: &str, ci_id: &str) -> Value {
    let (start, end) = open_window();
    json!({
        "sessionId": op,
        "title": "Replace core firewall rule set",
        "description": "Tighten ingress rules on the core firewall.",
        "changeType": "normal",
        "riskLevel": "medium",
        "riskAssessment": "Blast radius: core firewall; rollback via saved config.",
        "impactAssessment": "Brief traffic interruption possible during apply.",
        "implementationPlan": "1. Backup config. 2. Apply rules. 3. Verify traffic.",
        "verificationPlan": "Check rule hit counts and test traffic.",
        "backoutPlan": "Restore the saved config and verify.",
        "configurationItemIds": [ci_id],
        "scheduledStart": start,
        "scheduledEnd": end,
        "windowTimezone": "UTC",
        "steps": [
            {"title": "Back up firewall config", "ciId": ci_id, "action": "backup", "expectedOutcome": "backup stored"},
            {"title": "Apply new rule set", "ciId": ci_id, "action": "apply rules", "expectedOutcome": "rules active"}
        ],
    })
}

fn request_and_approve(rpc: &mut Rpc, op: &str, appr: &str, ch: &Value) -> Value {
    let ch = rpc.ok(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": ch["version"], "policy": {"type": "single", "deciders": ["appr1"], "expiryMinutes": 1440}}),
    );
    assert_eq!(ch["lifecycleState"], "pending-approval");
    let decided = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "decision": "approve", "reason": "Reviewed, risk acceptable."}),
    );
    assert_eq!(decided["lifecycleState"], "approved");
    decided
}

#[test]
fn kill_during_relay_dispatch_marks_state_check() {
    // K3 / Gate 2 C3 / D5 (R-2 shape): kill during the external
    // request. The fake worker accepts the first dispatch then stays
    // silent past the 20 s ack timeout, giving a long in-flight
    // window with no engine hook needed. Recovery marks the step
    // `state-check` — this is a FLAT step, so it stays `state-check`
    // even in W4 (`uncertain` is interpreter relay-node only; see
    // `kill_during_relay_dispatch_marks_uncertain`). The job must
    // never be re-dispatched.
    let log = std::env::temp_dir().join(format!(
        "molecule-kill-dispatch-log-{}-flat",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&log);
    let mut rpc = Rpc::new_with_extra_env(
        vec![
            (
                "FAKE_WORKER_SILENT_FIRST_DISPATCH".to_string(),
                "1".to_string(),
            ),
            ("FAKE_WORKER_SILENT_SECONDS".to_string(), "25".to_string()),
            (
                "FAKE_WORKER_DISPATCH_LOG".to_string(),
                log.to_string_lossy().into_owned(),
            ),
        ],
        true,
    );
    let (admin, op, appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-kill-k3", "10.0.99.90");
    let ch = rpc.ok("itsm.change.create", full_change_params(&op, &lab.ci_id));
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    let expires =
        (Utc::now() + Duration::hours(1)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-kill-k3",
            "name": "Relay step kill test",
            "trigger": {"eventType": "itsm.change.approved", "condition": null},
            "steps": [
                {"key": "submit-relay-job", "type": "relay.job.submit", "params": {"capability": "inventory.collect", "ciId": lab.ci_id}, "maxAttempts": 1}
            ]
        }),
    );
    rpc.send(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-kill-k3", "triggerEventId": "evt-kill-k3-1",
               "delegation": {"executor": "admin", "changeId": ch["id"], "expiresAt": expires}}),
    );
    let job_id = rpc.wait_relay_in_flight();
    rpc.kill();
    // Durable state at the kill: the step is running (lock
    // committed) and the relay job is non-terminal — the effect was
    // dispatched exactly once and its outcome is unknown.
    let instance_id = {
        let db = rpc.db();
        let id: String = db
            .query_row(
                "SELECT id FROM workflow_instances WHERE definition_id = 'wf-kill-k3'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let (status, _, _, attempt) = step_row(&db, &id, "submit-relay-job");
        assert_eq!(status, "running");
        assert_eq!(attempt, 1);
        let job_status: String = db
            .query_row(
                "SELECT status FROM relay_jobs WHERE id = ?1",
                params![job_id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            ["dispatched", "acknowledged", "running"].contains(&job_status.as_str()),
            "relay job must be non-terminal at the kill, got {job_status}"
        );
        assert_eq!(
            instance_outbox_count(&db, &id, "molecule.workflow.step_completed"),
            0,
            "no outcome event may exist yet"
        );
        // Stand in for 300 s passing (lease seeding, engine stopped).
        expire_step_lease(&db, &id);
        expire_instance_lease(&db, &id);
        id
    };
    // Restart: recovery marks the step state-check; the job is
    // never re-dispatched (the dispatch log still shows exactly
    // one dispatch for the job id).
    rpc.restart();
    let admin = rpc.login_as("admin");
    let db = rpc.db();
    let (status, locked_by, _, _) = step_row(&db, &instance_id, "submit-relay-job");
    assert_eq!(
        status, "state-check",
        "a flat relay step stays state-check (uncertain is interpreter-only)"
    );
    assert_eq!(locked_by, None, "the stale lock must be cleared on reclaim");
    drop(db);
    let (code, _) = rpc.err(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let lines = std::fs::read_to_string(&log).unwrap();
    let dispatches: Vec<&str> = lines
        .lines()
        .filter(|l| l.split_once(' ').map(|(j, _)| j == job_id).unwrap_or(false))
        .collect();
    assert_eq!(
        dispatches.len(),
        1,
        "the relay job must have been dispatched exactly once, never re-dispatched: {lines}"
    );
    let _ = std::fs::remove_file(&log);
}

// ---------------------------------------------------------------------------
// W4 — `uncertain` classification (live dispatch, interpreter)
// ---------------------------------------------------------------------------

#[test]
fn kill_during_relay_dispatch_marks_uncertain() {
    // K3-interp / Gate 2 C3 / D5 (R-2 shape) in W4: kill during the
    // external request of an INTERPRETER relay leaf (a control
    // condition wrapping the relay step). The fake worker accepts
    // the first dispatch then stays silent past the 20 s ack
    // timeout. Recovery must mark the node `uncertain` — dispatch
    // reached the adapter (a relay_jobs row exists for the node's
    // logical operation id), so the effect is unknown and is never
    // blindly re-executed. The job's logical_operation_id is the
    // population proof for W4's relay threading.
    let log = std::env::temp_dir().join(format!(
        "molecule-kill-dispatch-log-{}-interp",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&log);
    let mut rpc = Rpc::new_with_extra_env(
        vec![
            (
                "FAKE_WORKER_SILENT_FIRST_DISPATCH".to_string(),
                "1".to_string(),
            ),
            ("FAKE_WORKER_SILENT_SECONDS".to_string(), "25".to_string()),
            (
                "FAKE_WORKER_DISPATCH_LOG".to_string(),
                log.to_string_lossy().into_owned(),
            ),
        ],
        true,
    );
    let (admin, op, appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-kill-k3i", "10.0.99.91");
    let ch = rpc.ok("itsm.change.create", full_change_params(&op, &lab.ci_id));
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    let expires =
        (Utc::now() + Duration::hours(1)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-kill-k3i",
            "name": "Relay step kill test (interpreter)",
            "trigger": {"eventType": "itsm.change.approved", "condition": null},
            "steps": [
                {"key": "gate", "type": "control.condition",
                 "condition": {"field": "inputs.ok", "op": "==", "value": true},
                 "then": [
                    {"key": "submit-relay-job", "type": "relay.job.submit", "params": {"capability": "inventory.collect", "ciId": lab.ci_id}, "maxAttempts": 1}
                 ],
                 "else": []}
            ]
        }),
    );
    let relay_path = "steps.gate.then.steps.submit-relay-job";
    rpc.send(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-kill-k3i", "triggerEventId": "evt-kill-k3i-1",
               "input": {"ok": true},
               "delegation": {"executor": "admin", "changeId": ch["id"], "expiresAt": expires}}),
    );
    let job_id = rpc.wait_relay_in_flight();
    rpc.kill();
    // Durable state at the kill: the node is running (lock
    // committed) and the relay job is non-terminal — the effect was
    // dispatched exactly once and its outcome is unknown.
    let instance_id = {
        let db = rpc.db();
        let id: String = db
            .query_row(
                "SELECT id FROM workflow_instances WHERE definition_id = 'wf-kill-k3i'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let (status, locked_by, lease, logical_id) = node_row(&db, &id, relay_path);
        assert_eq!(status, "running");
        assert_eq!(
            locked_by,
            instance_owner_token(&db, &id),
            "the lock holder must be the engine that owns the instance (W4 owner token)"
        );
        assert!(lease.is_some());
        let logical_id = logical_id.expect("the leaf lock must mint a logical operation id");
        // W4 population proof: the job row carries the node's id.
        let job_logical_id: Option<String> = db
            .query_row(
                "SELECT logical_operation_id FROM relay_jobs WHERE id = ?1",
                params![job_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            job_logical_id.as_deref(),
            Some(logical_id.as_str()),
            "relay_jobs.logical_operation_id must be the dispatching node's id"
        );
        let job_status: String = db
            .query_row(
                "SELECT status FROM relay_jobs WHERE id = ?1",
                params![job_id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            ["dispatched", "acknowledged", "running"].contains(&job_status.as_str()),
            "relay job must be non-terminal at the kill, got {job_status}"
        );
        assert_eq!(
            instance_outbox_count(&db, &id, "molecule.workflow.step_completed"),
            0,
            "no outcome event may exist yet"
        );
        // Stand in for 300 s passing (lease seeding, engine stopped).
        expire_node_lease(&db, &id, relay_path);
        expire_instance_lease(&db, &id);
        id
    };
    // Restart: recovery marks the node `uncertain`; the job is
    // never re-dispatched (the dispatch log still shows exactly
    // one dispatch for the job id).
    rpc.restart();
    let admin = rpc.login_as("admin");
    let db = rpc.db();
    let (status, locked_by, lease, _) = node_row(&db, &instance_id, relay_path);
    assert_eq!(
        status, "uncertain",
        "a relay node with a job row must be uncertain, not state-check"
    );
    assert_eq!(locked_by, None, "the stale lock must be cleared on reclaim");
    assert_eq!(lease, None);
    // The condition container is never quarantined — it holds no
    // lease and is re-derived from its children on resume.
    let (container_status, _, _, _) = node_row(&db, &instance_id, "steps.gate");
    assert!(
        !matches!(container_status.as_str(), "state-check" | "uncertain"),
        "a container must never be quarantined, got {container_status}"
    );
    // The snapshot records the uncertain node.
    let state: String = db
        .query_row(
            "SELECT state_json FROM workflow_instances WHERE id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    let state_v: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(
        state_v["uncertainNodes"],
        json!([relay_path]),
        "the snapshot must record the uncertain node"
    );
    drop(db);
    let (code, msg) = rpc.err(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("uncertain"),
        "refusal must name the node state: {msg}"
    );
    let lines = std::fs::read_to_string(&log).unwrap();
    let dispatches: Vec<&str> = lines
        .lines()
        .filter(|l| l.split_once(' ').map(|(j, _)| j == job_id).unwrap_or(false))
        .collect();
    assert_eq!(
        dispatches.len(),
        1,
        "the relay job must have been dispatched exactly once, never re-dispatched: {lines}"
    );
    let _ = std::fs::remove_file(&log);
}

// ---------------------------------------------------------------------------
// W4 — K7 mid-compensation, K8 mid-recovery
// ---------------------------------------------------------------------------

#[test]
fn kill_mid_compensation_never_reruns() {
    // K7 / Gate 1 D12: kill INSIDE compensation, after the first
    // compensation step. W5 (failed-first ordering, OD-12): the
    // instance is ALREADY failed with compensation_phase='running'
    // at the kill — fail_instance sets status=failed + phase +
    // the failed event in ONE tx BEFORE compensation runs — so
    // recovery is a no-op for it (it is terminal) and no second
    // compensation run ever starts. The second compensation step
    // must never have run. Per-step "completed compensation steps
    // never re-run" proof is the W5 unit test
    // `compensation_resume_skips_completed_steps` (it re-invokes
    // the compensation run with a completed comp-1 row seeded);
    // what is proven here is the whole-run shape: one
    // compensation.started, comp step 1's effect only, no
    // compensation.completed, and the instance failed + running
    // (not limbo-completed to pending, as in W4).
    let mut rpc = Rpc::new_with_extra_env(
        vec![(
            "MOLECULE_TEST_CRASH_POINT".to_string(),
            "mid-compensation".to_string(),
        )],
        false,
    );
    let admin = rpc.first_admin();
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-kill-k7",
            "name": "Mid-compensation kill test",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": {"steps": [
                {"key": "bad", "type": "automation.render", "params": {}, "maxAttempts": 1}
            ], "compensation": [
                {"key": "comp-1", "type": "notification.send", "params": {"to": ["admin"], "title": "Kill test comp 1", "body": "Compensation step 1."}},
                {"key": "comp-2", "type": "notification.send", "params": {"to": ["admin"], "title": "Kill test comp 2", "body": "Compensation step 2."}}
            ]}
        }),
    );
    rpc.send(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-kill-k7", "triggerEventId": "evt-kill-k7-1"}),
    );
    rpc.wait_marker("mid-compensation");
    rpc.kill();
    // Durable state at the kill (W5 failed-first ordering): the
    // main step failed, the instance is ALREADY `failed` with
    // compensation_phase='running' (the terminal transition ran
    // before compensation started), compensation started once, comp
    // step 1 ran (its node row is `completed` under
    // `compensation.comp-1`), and comp step 2 never started.
    let instance_id = {
        let db = rpc.db();
        let id: String = db
            .query_row(
                "SELECT id FROM workflow_instances WHERE definition_id = 'wf-kill-k7'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(instance_status(&db, &id), "failed");
        let phase: String = db
            .query_row(
                "SELECT compensation_phase FROM workflow_instances WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            phase, "running",
            "W5 failed-first: the instance is failed with compensation running at the kill (not still running, not limbo-pending)"
        );
        let (status, _, _, _) = step_row(&db, &id, "bad");
        assert_eq!(status, "failed");
        let comp1: Option<String> = db
            .query_row(
                "SELECT status FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path = 'compensation.comp-1'",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .unwrap();
        assert_eq!(
            comp1.as_deref(),
            Some("completed"),
            "comp step 1's durable node row must be completed at the kill"
        );
        let comp2: Option<String> = db
            .query_row(
                "SELECT status FROM workflow_exec_nodes WHERE instance_id = ?1 AND node_path = 'compensation.comp-2'",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .unwrap();
        assert_eq!(
            comp2, None,
            "comp step 2 must have no node row yet at the kill"
        );
        assert_eq!(
            instance_outbox_count(&db, &id, "molecule.workflow.compensation.started"),
            1,
            "compensation must have started exactly once"
        );
        assert_eq!(
            instance_outbox_count(&db, &id, "molecule.workflow.compensation.completed"),
            0,
            "compensation must not have completed before the kill"
        );
        let sent: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'itsm.notification.sent'",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sent, 1, "only the first compensation step may have run");
        let comp2: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'itsm.notification.sent' AND payload_json LIKE '%Kill test comp 2%'",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(comp2, 0, "the second compensation step must never have run");
        id
    };
    // Restart disarmed: recovery is a no-op for the instance — it
    // is already terminal (failed, compensation running) — and
    // does NOT re-run compensation (W7's resume_compensation is
    // the only path that resumes it).
    rpc.set_crash_points(None);
    rpc.restart();
    let _ = rpc.login_as("admin");
    let db = rpc.db();
    assert_eq!(
        instance_status(&db, &instance_id),
        "failed",
        "the instance stays failed across the restart"
    );
    let phase: String = db
        .query_row(
            "SELECT compensation_phase FROM workflow_instances WHERE id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        phase, "running",
        "recovery must not change the compensation phase (no limbo completion for an already-failed instance)"
    );
    assert_eq!(
        instance_outbox_count(&db, &instance_id, "molecule.workflow.compensation.started"),
        1,
        "recovery must not start compensation a second time"
    );
    let sent: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE entity_id = ?1 AND event_type = 'itsm.notification.sent'",
            params![instance_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        sent, 1,
        "no compensation step may run on recovery (comp step 2 still never ran)"
    );
    // A second restart is a no-op for the instance.
    drop(db);
    rpc.restart();
    let db = rpc.db();
    assert_eq!(
        instance_outbox_count(&db, &instance_id, "molecule.workflow.compensation.started"),
        1,
        "a second recovery must not re-run compensation either"
    );
    assert_eq!(instance_status(&db, &instance_id), "failed");
}

#[test]
fn kill_mid_recovery_leaves_no_half_recovered_instance() {
    // K8 / Gate 1 D17: kill DURING startup recovery, between
    // per-instance SAVEPOINTs. Each instance's recovery is one
    // savepoint, so the kill can only land between instances —
    // never inside one. Two stale instances: the first is fully
    // recovered before the hook fires, the second is untouched.
    // The next restart recovers the second and is a no-op for the
    // first (exactly one resumed_after_restart event per instance).
    let mut rpc = Rpc::new_with_extra_env(vec![], false);
    let admin = rpc.first_admin();
    for (def_id, trigger) in [
        ("wf-kill-k8a", "evt-kill-k8a-1"),
        ("wf-kill-k8b", "evt-kill-k8b-1"),
    ] {
        rpc.ok(
            "workflow.definition.create",
            notify_definition(&admin, def_id, 1),
        );
        rpc.ok(
            "workflow.start",
            json!({"sessionId": admin, "definitionId": def_id, "triggerEventId": trigger}),
        );
    }
    rpc.kill();
    // Seed the crash state (engine stopped): both steps back to
    // `running` with expired leases, both instances back to
    // `running` with expired instance leases.
    let (id_a, id_b) = {
        let db = rpc.db();
        let ids: Vec<String> = ["wf-kill-k8a", "wf-kill-k8b"]
            .iter()
            .map(|def_id| {
                db.query_row(
                    "SELECT id FROM workflow_instances WHERE definition_id = ?1",
                    params![def_id],
                    |r| r.get(0),
                )
                .unwrap()
            })
            .collect();
        for id in &ids {
            let token = instance_owner_token(&db, id).unwrap();
            db.execute(
                "UPDATE workflow_steps SET status = 'running', attempt = 1, locked_by = ?1, lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?2 AND step_key = 'notify-1'",
                params![token, id],
            )
            .unwrap();
            db.execute(
                "UPDATE workflow_instances SET status = 'running' WHERE id = ?1",
                params![id],
            )
            .unwrap();
            expire_instance_lease(&db, id);
        }
        (ids[0].clone(), ids[1].clone())
    };
    // Restart with mid-recovery armed: recovery commits instance
    // A's savepoint, then pauses at the hook. Kill it there.
    rpc.set_crash_points(Some("mid-recovery"));
    rpc.restart();
    rpc.wait_marker("mid-recovery");
    rpc.kill();
    // At the kill, exactly one instance is fully recovered (its
    // savepoint committed before the hook fired) and the other is
    // untouched. Which one is first is ORDER BY created_at — the
    // two share a second sometimes — so the assertion is
    // order-agnostic: one state-check, one still running, one
    // recovery event total.
    {
        let db = rpc.db();
        let mut recovered = 0;
        let mut untouched = 0;
        for id in [&id_a, &id_b] {
            let (status, _, _, _) = step_row(&db, id, "notify-1");
            match status.as_str() {
                "state-check" => recovered += 1,
                "running" => untouched += 1,
                other => panic!("unexpected step status after mid-recovery kill: {other}"),
            }
        }
        assert_eq!(
            (recovered, untouched),
            (1, 1),
            "exactly one instance must be recovered and one untouched at the kill"
        );
        let events: i64 = [&id_a, &id_b]
            .iter()
            .map(|id| instance_outbox_count(&db, id, "molecule.workflow.resumed_after_restart"))
            .sum();
        assert_eq!(
            events, 1,
            "exactly one recovery event total at the kill (the committed savepoint)"
        );
    }
    // Restart disarmed: recovery finishes B and is a no-op for A.
    rpc.set_crash_points(None);
    rpc.restart();
    let _ = rpc.login_as("admin");
    let db = rpc.db();
    for (id, label) in [(&id_a, "first"), (&id_b, "second")] {
        let (status, _, _, _) = step_row(&db, id, "notify-1");
        assert_eq!(
            status, "state-check",
            "the {label} instance must be state-check"
        );
        assert_eq!(
            instance_outbox_count(&db, id, "molecule.workflow.resumed_after_restart"),
            1,
            "exactly one recovery event for the {label} instance (no duplicates)"
        );
    }
    // A further restart is a no-op for both.
    drop(db);
    rpc.restart();
    let db = rpc.db();
    for id in [&id_a, &id_b] {
        assert_eq!(
            instance_outbox_count(&db, id, "molecule.workflow.resumed_after_restart"),
            1,
            "a second recovery must emit no new event"
        );
    }
}
