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
//!   K7 "mid-compensation" / "mid-cancel" [D12 / D18 — hook placed,
//!     no green test yet; see follow-ups]
//!   K8 "mid-recovery"                   [D17 — hook placed, no green
//!     test yet; see follow-ups]
//!
//! Seeding is used ONLY where real time cannot be waited out: the
//! step lease is 300 s (`STEP_LEASE_SECS`), so after a kill the
//! lease is seeded into the past (engine stopped) before the
//! restart that must classify the step — labelled as such in each
//! test. Seeding never substitutes for the kill itself.
//!
//! W4 / W7 FOLLOW-UPS (recorded, not written red — the full suite
//! must stay green; these land when the named work item lands):
//! * K5 audit half (W4 / OD-19): the outcome audit is written
//!   AFTER the outcome tx commits today (`workflow.rs`
//!   outcome-`Completed` arm), so a kill at K5 cannot yet prove
//!   "audit rolls back with the transition". Test to add at W4:
//!   `kill_mid_outcome_tx_rolls_back_audit_row` — arm K5, kill,
//!   restart, assert no `audit` row for `workflow.step.completed`
//!   for the instance. Unblocked when audit moves inside the tx.
//! * `uncertain` classification (W4 / v25 schema): today recovery
//!   marks external-effect steps `state-check` only; the `uncertain`
//!   branch lands with the v25 schema. Tests to extend at W4:
//!   `kill_after_lock_before_dispatch_marks_state_check_not_blind_retry`
//!   and `kill_during_relay_dispatch_marks_state_check` — assert
//!   `uncertain` for the external-effect (relay) step once the
//!   status exists, with `state-check` kept for local steps.
//! * R-3/R-5/R-6/R-7/R-8 resolution (W4/W7): all need
//!   `workflow.reconcile` + the v25 schema (`workflow_exec_nodes`,
//!   `logical_operation_id`, verdict history) and/or new fake-worker
//!   modes ("apply effect then lose the record", "partial result").
//!   Tests to add: `kill_after_effect_reconciles_to_completed`
//!   (K4 + reconcile, R-3), `kill_worker_mid_job_reports_unknown_id`
//!   (R-5), `kill_engine_while_adapter_in_progress_waits` (K3
//!   variant, R-6), `stale_in_progress_escalates_after_backoff_cap`
//!   (seeded `next_reconcile_at`, R-7), `partial_effect_never_retried`
//!   (R-8). The reconcilable-adapter fake-worker query mode is a
//!   W4 dependency of the same tests.
//! * D §9 rows 25/28 impossibility proofs (W4 / OD-19): "audit-write
//!   failure rolls the transition back" and "crash between state
//!   commit and audit persistence is impossible" need audit inside
//!   the tx — "cannot occur" test shape, not a classification
//!   assertion. Unblocked by OD-19.
//! * K7/K8 green tests (W4): `kill_mid_compensation_never_reruns`
//!   (D12 — completed compensation steps never re-run,
//!   `compensation_phase` needs the v25 schema) and
//!   `kill_mid_recovery_leaves_no_half_recovered_instance` (D17 —
//!   arm K8, kill during startup recovery, restart disarmed, assert
//!   no half-recovered instance and a second recovery is a no-op).
//!   The K7 "mid-cancel" hook also needs a D18 test once
//!   `cancel_instance` covers non-terminal nodes in one tx.
//! * K9 "mid-maintenance-tick" (W7): no tick pass exists yet (the
//!   60 s tick calling `workflow.recover` is not in the engine);
//!   the hook point cannot be placed until it does. D19 + R-7's
//!   tick-driven escalation follow it.
//! * K10 "mid-lease-renewal" (W4 or later): no lease-renewal UPDATE
//!   exists in the engine today, so there is nothing to hook;
//!   timing/seed fallback is acceptable (a renewal is a single
//!   UPDATE — either extended or not).
//! * "mid-limbo" (W4 or later): no limbo-completion code exists
//!   today (D20); the hook point is recorded here, not placed.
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
use rusqlite::{params, Connection};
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
    // commits, before the external request is sent. Today recovery
    // marks the step `state-check`; the `uncertain` branch for
    // external-effect actions lands with the v25 schema in W4.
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
        assert_eq!(locked_by.as_deref(), Some("system:workflow"));
        assert!(lease.is_some(), "the lock must hold a lease");
        assert_eq!(attempt, 1);
        assert_eq!(
            instance_outbox_count(&db, &id, "molecule.workflow.step_completed"),
            0,
            "no outcome event may exist yet"
        );
        // Stand in for 300 s passing (lease seeding, engine stopped).
        expire_step_lease(&db, &id);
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
        "uncertain step must be state-checked (uncertain lands in W4)"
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
    // the case reconciliation exists for. Today recovery marks the
    // step `state-check`; the `uncertain` branch lands with the
    // v25 schema in W4.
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
        assert_eq!(locked_by.as_deref(), Some("system:workflow"));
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
        id
    };
    rpc.set_crash_points(None);
    rpc.restart();
    let admin = rpc.login_as("admin");
    let db = rpc.db();
    let (status, locked_by, _, _) = step_row(&db, &instance_id, "notify-1");
    assert_eq!(
        status, "state-check",
        "uncertain step must be state-checked (uncertain lands in W4)"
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
    // K5 / R-4 shape (node-row + outbox halves only): kill INSIDE
    // the outcome tx, after the node-row UPDATE, before the
    // outbox-event insert. The tx must roll back as a unit — the
    // step must NOT be completed and no outcome event may exist.
    // The audit half is a W4 follow-up (OD-19: audit still sits
    // outside the outcome tx today, so it cannot be asserted here).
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
        json!({"sessionId": appr, "id": ch["id"], "decision": "approve", "reason": "Reviewed, risk acceptable."}),
    );
    assert_eq!(decided["lifecycleState"], "approved");
    decided
}

#[test]
fn kill_during_relay_dispatch_marks_state_check() {
    // K3 / Gate 2 C3 / D5 (R-2 shape): kill during the external
    // request. The fake worker accepts the first dispatch then stays
    // silent past the 20 s ack timeout, giving a long in-flight
    // window with no engine hook needed. Today recovery marks the
    // step `state-check`; the `uncertain` branch lands with the
    // v25 schema in W4. The job must never be re-dispatched.
    let log =
        std::env::temp_dir().join(format!("molecule-kill-dispatch-log-{}", std::process::id()));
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
        "uncertain step must be state-checked (uncertain lands in W4)"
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
