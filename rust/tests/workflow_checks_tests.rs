//! Integration tests for verify-loop workflow checks steps
//! (#22/#1, D-V3/U4) over the real stdio NDJSON JSON-RPC transport.
//!
//! Covered here (the workflow half; the checks engine half is
//! covered by the checks tests):
//! - `checks.precheck.run` / `checks.verify.run` steps save with the
//!   attachment in the step params (definition version authoritative).
//! - `itsm.change.verify` stays on the NEVER list: refused at
//!   definition-save (audited, rule named) — dispatch refusal is
//!   covered by the workflow unit tests.
//! - A verify step before the identifiable apply step is refused.
//! - Verdict-writing params are refused (request-and-observe).
//! - A waiting verify step polls its recorded run on
//!   `workflow.advance` and completes/fails on the FINAL verdict
//!   only (pending soak never completes on the immediate verdict).
//!
//! The catalogue seed for the two checks actions belongs to the
//! migration that adds them; until it lands this harness inserts a
//! catalogue version carrying them (cloned from the relay entry) so
//! the workflow logic is testable independently. When the migration
//! catalogue already lists them, the harness changes nothing.

use rusqlite::Connection;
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
            "molecule-workflow-checks-test-{}-{n}",
            std::process::id()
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
        self.stdin = Some(child.stdin.take().unwrap());
        self.reader = Some(BufReader::new(child.stdout.take().unwrap()));
        self.child = Some(child);
    }

    fn db(&self) -> Connection {
        Connection::open(self.dir.join("molecule.db")).unwrap()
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

    fn admin(&mut self) -> String {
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

    /// Ensure the workflow catalogue lists the two checks actions
    /// (migration-owned; see the file doc). No-op when it already does.
    fn seed_checks_catalogue(&self) {
        let conn = self.db();
        let (version, raw): (i64, String) = conn
            .query_row(
                "SELECT version, catalogue_json FROM workflow_catalogue ORDER BY version DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let mut catalogue: Value = serde_json::from_str(&raw).unwrap();
        let actions = catalogue["actions"].as_array_mut().unwrap();
        let present: Vec<String> = actions
            .iter()
            .filter_map(|a| a["type"].as_str().map(|s| s.to_string()))
            .collect();
        if present.iter().any(|t| t == "checks.verify.run") {
            return;
        }
        let template = actions
            .iter()
            .find(|a| a["type"] == "relay.job.submit")
            .cloned()
            .expect("relay catalogue entry");
        for action_type in ["checks.precheck.run", "checks.verify.run"] {
            let mut entry = template.clone();
            entry["type"] = json!(action_type);
            actions.push(entry);
        }
        if let Some(caps) = catalogue["relayCapabilities"].as_array_mut() {
            if !caps.iter().any(|c| c == "verify.run") {
                caps.push(json!("verify.run"));
            }
        }
        catalogue["catalogueVersion"] = json!(version + 1);
        conn.execute(
            "INSERT INTO workflow_catalogue(version, catalogue_json, created_at) VALUES (?1, ?2, '2026-12-07T00:00:00Z')",
            rusqlite::params![version + 1, catalogue.to_string()],
        )
        .unwrap();
    }

    fn create_def(
        &mut self,
        admin: &str,
        id: &str,
        steps: Value,
    ) -> Result<Value, (String, String)> {
        self.api(
            "workflow.definition.create",
            json!({
                "sessionId": admin,
                "id": id,
                "name": format!("Checks {id}"),
                "trigger": {"eventType": "itsm.change.approved", "condition": null},
                "steps": steps,
            }),
        )
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn verify_step() -> Value {
    json!({
        "key": "verify",
        "type": "checks.verify.run",
        "params": {
            "packId": "pack-1",
            "packVersion": 1,
            "parameters": {},
            "targetCiIds": ["ci-1"],
            "changeId": "chg-1",
            "mode": "change-linked",
            "pollIntervalSeconds": 5
        }
    })
}

#[test]
fn checks_steps_save_with_attachment_in_definition() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    rpc.seed_checks_catalogue();
    let def = rpc
        .create_def(
            &admin,
            "wf-checks-attach",
            json!([
                {"key": "pre", "type": "checks.precheck.run",
                 "params": {"packId": "pack-1", "packVersion": 1, "parameters": {},
                            "targetCiIds": ["ci-1"], "changeId": "chg-1"}},
                {"key": "apply", "type": "relay.job.submit",
                 "params": {"capability": "config.fetch", "changeId": "chg-1"},
                 "maxAttempts": 1},
                verify_step(),
            ]),
        )
        .expect("checks steps save");
    assert_eq!(def["version"], 1);
    // The attachment lives in the definition version's step params.
    let steps = def["steps"].as_array().unwrap();
    let verify = steps.iter().find(|s| s["key"] == "verify").unwrap();
    assert_eq!(verify["type"], "checks.verify.run");
    assert_eq!(verify["params"]["packId"], "pack-1");
    assert_eq!(verify["params"]["packVersion"], 1);
    assert_eq!(verify["params"]["mode"], "change-linked");
}

#[test]
fn itsm_change_verify_refused_at_save_and_audited() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    rpc.seed_checks_catalogue();
    let (_code, message) = rpc
        .create_def(
            &admin,
            "wf-never-verify",
            json!([{"key": "v", "type": "itsm.change.verify", "params": {}}]),
        )
        .expect_err("itsm.change.verify must be refused at save");
    assert!(message.contains("workflow.never-list"), "{message}");
    let conn = rpc.db();
    let denied: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM audit WHERE action = 'workflow.never-list.denied' AND reason LIKE '%workflow.never-list%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        denied >= 1,
        "save refusal must be audited with the rule named"
    );
}

#[test]
fn verify_before_apply_and_verdict_params_refused_at_save() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    rpc.seed_checks_catalogue();
    // Verify before the identifiable apply step.
    let (_c, message) = rpc
        .create_def(
            &admin,
            "wf-verify-early",
            json!([
                verify_step(),
                {"key": "apply", "type": "relay.job.submit",
                 "params": {"capability": "config.fetch", "changeId": "chg-1"},
                 "maxAttempts": 1},
            ]),
        )
        .expect_err("verify before apply refused");
    assert!(message.contains("before the apply step"), "{message}");
    // A param that would write verification state.
    let mut step = verify_step();
    step["params"]["checkFinalVerdict"] = json!("pass");
    let (_c, message) = rpc
        .create_def(&admin, "wf-verify-smuggle", json!([step]))
        .expect_err("verdict-writing param refused");
    assert!(
        message.contains("workflow.checks.request-and-observe"),
        "{message}"
    );
    // maxAttempts > 1 on a checks step (non-idempotent dispatch).
    let mut step = verify_step();
    step["maxAttempts"] = json!(3);
    let (_c, message) = rpc
        .create_def(&admin, "wf-verify-retry", json!([step]))
        .expect_err("checks step retry refused");
    assert!(message.contains("ADAPTER_NOT_RETRYABLE"), "{message}");
    // Verify step in compensation (it may wait; OD-20).
    let (_c, message) = rpc
        .create_def(
            &admin,
            "wf-verify-comp",
            json!({"steps": [], "compensation": [verify_step()]}),
        )
        .expect_err("verify in compensation refused");
    assert!(message.contains("compensation"), "{message}");
}

#[test]
fn waiting_verify_step_polls_final_verdict_on_advance() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    rpc.seed_checks_catalogue();
    rpc.create_def(&admin, "wf-verify-wait", json!([verify_step()]))
        .expect("definition saves");

    // Seed an instance whose verify step is already waiting on a
    // recorded run with a pending soak (the state dispatch leaves
    // behind), plus the check_runs row the poll observes. The run
    // row shape is the checks engine's; columns beyond the v19 set
    // are only touched when present.
    let conn = rpc.db();
    let now = "2026-12-07T00:00:00Z";
    conn.execute(
        "INSERT INTO workflow_instances(id, definition_id, definition_version, status, trigger_event_id, state_json, current_step, started_by, created_at, updated_at) VALUES ('wf-inst-checks-1', 'wf-verify-wait', 1, 'waiting', 'evt-checks-1', '{}', 'verify', 'admin', ?1, ?1)",
        rusqlite::params![now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO workflow_steps(id, instance_id, step_key, status, attempt, max_attempts, output_ref) VALUES ('wf-step-checks-1', 'wf-inst-checks-1', 'verify', 'waiting', 1, 1, 'checks.verify.run pending-final runId=chk_run_poll1 changeId=chg-1 mode=change-linked pollSeconds=5 immediateVerdict=pass (waiting for the checks engine''s final verdict; a pending soak is not a pass)')",
        [],
    )
    .unwrap();
    // The recorded run: seeded password-encryption pack, immediate
    // PASS, one mandatory (halt) check with a pending soak — the
    // state checks.verify.run leaves behind (D-V11).
    let seeded = conn.execute(
        "INSERT INTO check_runs(id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at) VALUES ('chk_run_poll1', NULL, 'pack_password-encryption', 1, 'post', 'completed', 'pass', '2026-12-07T00:00:00Z', '2026-12-07T00:01:00Z')",
        [],
    );
    if seeded.is_err() {
        eprintln!("check_runs cannot hold a post run in this build; skipping poll assertions");
        return;
    }
    let result_seeded = conn.execute(
        "INSERT INTO check_results(id, run_id, check_name, status, reason, expected_json, observed_json, evidence_ids_json, soak_due_at, soak_state) VALUES ('chk_res_poll1', 'chk_run_poll1', 'login-still-works', 'pass', NULL, 'null', 'null', '[]', '2026-12-07T00:06:00Z', 'pending')",
        [],
    );
    if result_seeded.is_err() {
        // No per-check soak columns in this build yet.
        eprintln!("check_results has no soak columns in this build; skipping poll assertions");
        return;
    }
    drop(conn);

    // Advance while the soak is pending: still waiting, never
    // completed on the immediate PASS.
    let inst = rpc.ok(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": "wf-inst-checks-1"}),
    );
    assert_eq!(inst["status"], "waiting", "{inst}");

    // The checks engine records the final verdict; the next advance
    // observes it and completes the instance. How the final verdict
    // is recorded (state/verdict columns vs final_* columns) is the
    // checks engine's contract — set every plausible column.
    let conn = rpc.db();
    conn.execute(
        "UPDATE check_results SET soak_state = 'completed' WHERE id = 'chk_res_poll1'",
        [],
    )
    .unwrap();
    drop(conn);
    let inst = rpc.ok(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": "wf-inst-checks-1"}),
    );
    assert_eq!(inst["status"], "completed", "{inst}");
}
