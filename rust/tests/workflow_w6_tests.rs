//! Integration tests for Automation Studio Phase 2 W6 (maintenance
//! tick) over the real stdio NDJSON JSON-RPC transport. Each test
//! spawns a fresh engine binary with its own temporary data
//! directory. Covers: the maintenance tick's call path —
//! `workflow.recover` with the per-launch maintenance token (OD-18)
//! runs a recovery cycle (OD-11/OD-16); the tick never re-runs
//! compensation for a failed instance with phase `running` or
//! `pending` (W7's `resume_compensation` owns that); the tick skips
//! an instance owned by another live process (live lease) and
//! recovers it once the lease lapses, with no restart.
//!
//! The tick itself lives in the Electron main process
//! (`src/main/bridge.ts`); these tests exercise the exact call it
//! makes — method `workflow.recover`, params
//! `{maintenanceToken: <64-hex-chars>}`, no session — including the
//! fd-3 token transport (the test harness spawns the engine with
//! the token on fd 3, exactly as the main process does). Seeding is
//! used ONLY where real time cannot be waited out (the 300 s
//! instance lease, and a crashed `running` step — the same pattern
//! as the W4/W5 tests). DB writes while the engine is running use a
//! 5 s busy timeout; the engine is idle between RPC calls, so they
//! land immediately.

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A fresh per-launch token (W6/OD-18: one token per engine
/// lifetime). Deterministic per test run (counter-derived) so the
/// test always knows the current token; the transport and the
/// constant-time verification are what is under test, not the
/// minting randomness.
fn fresh_token() -> [u8; 32] {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let mut t = [0xA5u8; 32];
    t[0..8].copy_from_slice(&n.to_le_bytes());
    t
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

struct Rpc {
    child: Option<Child>,
    stdin: Option<std::process::ChildStdin>,
    reader: Option<BufReader<std::process::ChildStdout>>,
    next_id: u64,
    dir: std::path::PathBuf,
    /// The per-launch maintenance token currently held by the
    /// running engine (None when spawned without fd 3).
    token: Option<[u8; 32]>,
}

impl Rpc {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-w6-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut rpc = Rpc {
            child: None,
            stdin: None,
            reader: None,
            next_id: 1,
            dir,
            token: None,
        };
        rpc.spawn();
        rpc
    }

    /// Spawn with the maintenance token on fd 3, exactly as the
    /// Electron main process does (W6/OD-18): a fresh token per
    /// launch, written to a pipe whose read end is dup'd onto fd 3.
    fn new_with_token() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-w6-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut rpc = Rpc {
            child: None,
            stdin: None,
            reader: None,
            next_id: 1,
            dir,
            token: None,
        };
        rpc.spawn_with_token();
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
        self.token = None;
    }

    fn spawn_with_token(&mut self) {
        let token = fresh_token();
        // Pipe for the token: the parent writes the 32 bytes and
        // closes the write end (the child sees EOF after them);
        // the read end is dup'd onto fd 3 in the child (pre_exec
        // runs after fork, before exec; dup2/close are
        // async-signal-safe). The pipe is created O_CLOEXEC so the
        // token cannot leak into a sibling engine spawned
        // concurrently by another test: without it, a sibling
        // inherits fd 3 (the lowest free fd in the parent) and its
        // unconditional `read_maintenance_token` consumes these 32
        // bytes, leaving the intended engine with no token
        // (PERMISSION_DENIED on the first tick call). dup2 onto fd 3
        // clears CLOEXEC on the new fd 3, so the token still
        // survives exec in the intended child. This mirrors the
        // Electron main, whose Node pipes are CLOEXEC.
        let mut fds = [0i32; 2];
        let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
        assert_eq!(rc, 0, "pipe2() for the maintenance token failed");
        let (read_fd, write_fd) = (fds[0], fds[1]);
        let mut written = 0usize;
        while written < 32 {
            let n = unsafe {
                libc::write(
                    write_fd,
                    token[written..].as_ptr() as *const libc::c_void,
                    (32 - written) as libc::size_t,
                )
            };
            assert!(n > 0, "writing the maintenance token to the pipe failed");
            written += n as usize;
        }
        unsafe { libc::close(write_fd) };
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut cmd = Command::new(bin);
        cmd.env("MOLECULE_DATA_DIR", &self.dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(read_fd, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if read_fd != 3 {
                    libc::close(read_fd);
                }
                // dup2(oldfd, 3) is a no-op when oldfd == 3 and does
                // NOT clear CLOEXEC, so clear it explicitly: fd 3
                // must survive exec, or the token never reaches the
                // engine (it then reads whatever fd 3 becomes — e.g.
                // the SQLite file Engine::open puts there).
                if libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().expect("spawn molecule-engine");
        // The parent no longer needs the read end (the child has it
        // as fd 3 now).
        unsafe { libc::close(read_fd) };
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        self.stdin = Some(stdin);
        self.reader = Some(BufReader::new(stdout));
        self.child = Some(child);
        self.token = Some(token);
    }

    /// SIGKILL the engine without deleting the data directory.
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stdin = None;
        self.reader = None;
        // The token dies with the engine lifetime (OD-18: rotation
        // = revocation).
        self.token = None;
    }

    /// Restart the engine on the same data directory (restart
    /// recovery runs on startup) with a fresh owner token.
    fn restart(&mut self) {
        self.stop();
        self.spawn();
    }

    /// Restart with a fresh per-launch maintenance token on fd 3.
    fn restart_with_token(&mut self) {
        self.stop();
        self.spawn_with_token();
    }

    /// The current per-launch token as the hex string the tick
    /// presents (panics when spawned without fd 3).
    fn token_hex(&self) -> String {
        hex_lower(self.token.as_ref().expect("spawned without fd 3"))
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
    /// outbox events; seed stale state). A 5 s busy timeout lets
    /// writes land while the engine is running — the engine is idle
    /// between RPC calls, so they land immediately in practice.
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

    /// The tick's call, exactly as the Electron main process sends
    /// it: `workflow.recover` with the per-launch token, no session.
    fn tick_recover(&mut self) -> Value {
        let token_hex = self.token_hex();
        self.ok("workflow.recover", json!({"maintenanceToken": token_hex}))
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
            "name": format!("W6 test definition {id}"),
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": steps,
        }),
    );
}

fn create_def_with_compensation(rpc: &mut Rpc, admin: &str, id: &str, steps: Value, comp: Value) {
    // As in the W5 tests: the definition's `steps` param is an
    // object carrying both the steps and the compensation list.
    create_def(
        rpc,
        admin,
        id,
        json!({"steps": steps, "compensation": comp}),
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

/// The payload of the first outbox row for an event type (W8: used
/// to assert the recovery event's trigger + recovery_run_id).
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
    json!({"key": key, "type": "notification.send", "params": {"to": ["op1"], "title": "w6", "body": "w6"}})
}

fn bad_step() -> Value {
    json!({"key": "bad", "type": "automation.render", "params": {}, "maxAttempts": 1})
}

fn wait_step() -> Value {
    json!({"key": "w", "type": "wait.signal", "params": {"signalName": "go"}})
}

/// Crash a flat `wait.signal` step mid-execution while the engine
/// is running: the step becomes `running` with an expired lease and
/// the instance becomes `running` with an expired lease, standing
/// in for a crashed engine whose leases have lapsed. The engine is
/// idle between RPC calls, so the direct writes land immediately.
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

#[test]
fn w6_maintenance_tick_recovers_via_token() {
    // The tick's path end to end: the engine is spawned with the
    // per-launch token on fd 3 (as the Electron main does), a stale
    // instance appears while the engine runs, and the tick's call —
    // `workflow.recover` with the token and no session — runs a
    // recovery cycle.
    let mut rpc = Rpc::new_with_token();
    let admin = rpc.first_admin();
    create_def(&mut rpc, &admin, "wf-w6-tick", json!([wait_step()]));
    let started = start(&mut rpc, &admin, "wf-w6-tick", json!({}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    // A crash mid-step, with the leases lapsed, while the engine
    // keeps running — the exact situation the tick exists for.
    crash_wait_step_live(&rpc, &instance_id);
    let res = rpc.tick_recover();
    assert_eq!(
        res["actor"], "system:maintenance",
        "the tick authenticates as system:maintenance, with no Admin logged in"
    );
    assert_eq!(res["recoveredCount"], 1, "one recovery cycle completes");
    assert_eq!(res["recovered"][0], instance_id);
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
    // W8: the tick is a maintenance pass, so its per-instance
    // recovery event is `molecule.workflow.recovered` (Gate 1 doc D
    // §7), not `resumed_after_restart` — the W6 naming note. The
    // payload carries the pass's recovery_run_id + trigger.
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.recovered"),
        1,
        "one recovery event for the instance"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.resumed_after_restart"
        ),
        0,
        "a maintenance pass never emits the startup event (W8)"
    );
    assert_eq!(
        outbox_payload(&rpc.db(), &instance_id, "molecule.workflow.recovered")["trigger"],
        "maintenance",
        "the recovered event names the pass kind"
    );
    assert!(
        !outbox_payload(&rpc.db(), &instance_id, "molecule.workflow.recovered")["recoveryRunId"]
            .as_str()
            .unwrap_or("")
            .is_empty(),
        "the recovered event carries the pass recovery_run_id"
    );
    // A wrong token is denied (PERMISSION_DENIED) and never falls
    // through to a session.
    let (code, _) = rpc.err(
        "workflow.recover",
        json!({"maintenanceToken": hex_lower(&[0u8; 32])}),
    );
    assert_eq!(code, "PERMISSION_DENIED", "a wrong token is denied");
    // No token and no session is refused (no anonymous recovery).
    let (code, _) = rpc.err("workflow.recover", json!({}));
    assert_eq!(
        code, "SESSION_EXPIRED",
        "no token and no session is refused"
    );
    // The Admin on-demand path (OD-17): a logged-in Admin session
    // with `workflow:recover` runs the same pass — a second pass is
    // a no-op.
    let res = rpc.ok("workflow.recover", json!({"sessionId": admin}));
    assert_eq!(
        res["actor"], "admin",
        "the Admin path records the Admin user"
    );
    assert_eq!(res["recoveredCount"], 0, "a second pass is a no-op");
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.recovered"),
        1,
        "the second pass emits no further recovery event"
    );
    // Rotation = revocation (OD-18): after a restart the engine
    // holds a fresh per-launch token, so the old token is denied.
    let old_token_hex = rpc.token_hex();
    rpc.restart_with_token();
    let _admin = rpc.login_admin();
    let (code, _) = rpc.err(
        "workflow.recover",
        json!({"maintenanceToken": old_token_hex}),
    );
    assert_eq!(
        code, "PERMISSION_DENIED",
        "the old token dies with the old engine lifetime"
    );
    // The new token works.
    let res = rpc.tick_recover();
    assert_eq!(res["actor"], "system:maintenance");
    assert_eq!(
        res["recoveredCount"], 0,
        "nothing left to recover after the restart"
    );
}

#[test]
fn w6_recover_does_not_rerun_compensation() {
    // The tick must never re-run compensation: a failed instance
    // with phase `running` or `pending` is W7's
    // `resume_compensation`, not recovery's.
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def_with_compensation(
        &mut rpc,
        &admin,
        "wf-w6-nocomp",
        json!([bad_step()]),
        json!([notify("comp-1"), notify("comp-2")]),
    );
    let started = start(&mut rpc, &admin, "wf-w6-nocomp", json!({}));
    assert_eq!(started["status"], "failed");
    let instance_id = started["id"].as_str().unwrap().to_string();
    // Compensation ran to completion in the failure itself.
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(desc["compensationPhase"], "completed");
    assert_eq!(desc["compensationPosition"], 2);
    let sent_before = outbox_count(&rpc.db(), &instance_id, "itsm.notification.sent");
    assert_eq!(sent_before, 2, "both compensation steps ran");
    // Recovery on a failed/completed instance is a no-op.
    let res = rpc.ok("workflow.recover", json!({"sessionId": admin}));
    assert_eq!(
        res["recoveredCount"], 0,
        "a failed instance is not in the recovery pass"
    );
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(desc["compensationPhase"], "completed");
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "itsm.notification.sent"),
        2
    );
    // Stall compensation mid-run: comp-1 done, comp-2 pending
    // (its node row removed), phase `running`. If recovery touched
    // compensation, comp-2 would execute and a notification would
    // be sent.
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
    let res = rpc.ok("workflow.recover", json!({"sessionId": admin}));
    assert_eq!(res["recoveredCount"], 0);
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        desc["compensationPhase"], "running",
        "the phase is untouched"
    );
    assert_eq!(
        desc["compensationPosition"], 1,
        "the resume cursor is untouched"
    );
    assert!(
        Rpc::node(&desc, "compensation.comp-2").is_none(),
        "comp-2 was not re-run by recovery"
    );
    let comp1 = Rpc::node(&desc, "compensation.comp-1").expect("comp-1 row");
    assert_eq!(comp1["status"], "completed");
    assert_eq!(comp1["attempt"], 1, "comp-1 was not re-executed");
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "itsm.notification.sent"),
        2,
        "no further compensation notification was sent"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.step_compensated"
        ),
        2,
        "no further step_compensated event"
    );
    // The same stall with phase `pending` (limbo completion left it
    // for W7): recovery still does not touch it.
    {
        let db = rpc.db();
        db.execute(
            "UPDATE workflow_instances SET compensation_phase = 'pending', compensation_position = 1 WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
    }
    let res = rpc.ok("workflow.recover", json!({"sessionId": admin}));
    assert_eq!(res["recoveredCount"], 0);
    let desc = rpc.describe(&admin, &instance_id);
    assert_eq!(
        desc["compensationPhase"], "pending",
        "the phase is untouched"
    );
    assert!(
        Rpc::node(&desc, "compensation.comp-2").is_none(),
        "comp-2 was not re-run by recovery"
    );
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "itsm.notification.sent"),
        2,
        "no further compensation notification was sent"
    );
}

#[test]
fn w6_recover_skips_live_leased_instance() {
    // The tick must not touch an instance owned by another live
    // process: a live lease skips recovery, and the instance is
    // recovered only once the lease lapses — with no restart.
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    create_def(&mut rpc, &admin, "wf-w6-livelease", json!([wait_step()]));
    let started = start(&mut rpc, &admin, "wf-w6-livelease", json!({}));
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();
    // Simulate a crash mid-step, but leave the INSTANCE lease live:
    // the dead engine's lease has not lapsed yet, so recovery must
    // not touch the instance (another process might still be alive).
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
            "UPDATE workflow_instances SET status = 'running', instance_lease_expires_at = '2030-01-01T00:00:00Z' WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
    }
    rpc.restart();
    // Synchronize with the restarted engine (login proves it is up
    // and startup recovery has completed) before reading the DB.
    let _admin = rpc.login_admin();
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
        "startup recovery skips a live-leased instance (pre-condition)"
    );
    // The tick's call skips it too.
    let res = rpc.ok("workflow.recover", json!({"sessionId": admin}));
    assert_eq!(
        res["recoveredCount"], 0,
        "a live lease skips the recovery pass"
    );
    assert!(
        res["recovered"]
            .as_array()
            .map(|a| a.is_empty())
            .unwrap_or(false),
        "no instance is listed as recovered"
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
    // Once the lease lapses — while the engine keeps running, no
    // restart — the next tick recovers it.
    expire_instance_lease(&rpc.db(), &instance_id);
    let res = rpc.ok("workflow.recover", json!({"sessionId": admin}));
    assert_eq!(
        res["recoveredCount"], 1,
        "the lapsed lease is recovered by the tick"
    );
    assert_eq!(res["recovered"][0], instance_id);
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
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.recovered"),
        1,
        "the tick's recovery pass emits recovered (W8)"
    );
    assert_eq!(
        outbox_count(
            &rpc.db(),
            &instance_id,
            "molecule.workflow.resumed_after_restart"
        ),
        0,
        "the tick never emits the startup event (W8)"
    );
    // A further pass is a no-op.
    let res = rpc.ok("workflow.recover", json!({"sessionId": admin}));
    assert_eq!(res["recoveredCount"], 0, "a further pass is a no-op");
    assert_eq!(
        outbox_count(&rpc.db(), &instance_id, "molecule.workflow.recovered"),
        1,
        "the further pass emits no further recovery event"
    );
}
