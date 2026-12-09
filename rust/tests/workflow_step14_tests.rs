//! Integration tests for ITSM Step 14 (workflow engine foundation) over
//! the real stdio NDJSON JSON-RPC transport. Each test spawns a fresh
//! engine binary with its own temporary data directory. Users: admin
//! (Admin), op1 (Network Engineer-Operator), appr1 (Approver), ro1
//! (Read-Only). No UI, no Relay, no new crates: the relay step refuses
//! honestly in production and the simulated relay exists only in the
//! engine's own #[cfg(test)] unit tests.

use chrono::{Duration, Utc};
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
            "molecule-workflow-test-{}-{}",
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

    /// Stop the engine (simulates a crash/shutdown) without deleting
    /// the data directory.
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Restart the engine on the same data directory (restart recovery
    /// runs on startup).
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

    fn has_event(&mut self, admin: &str, event_type: &str) -> bool {
        self.events(admin, json!({"eventType": event_type}))
            .iter()
            .any(|e| e["event_type"] == event_type)
    }

    fn dispatch(&mut self, admin: &str) -> Value {
        self.ok("itsm.outbox.dispatch", json!({"sessionId": admin}))
    }

    fn make_incident(&mut self, op: &str, title: &str) -> Value {
        self.ok(
            "itsm.incident.create",
            json!({"sessionId": op, "title": title, "description": "Uplink drops every few minutes.", "category": "network.link-down", "impact": 2, "urgency": 2, "assignmentGroup": "netops"}),
        )
    }

    /// Direct read-only access to the engine's SQLite file (used only
    /// to simulate a crashed step lease and to assert no execution
    /// evidence was written; the engine is stopped when we write).
    fn db(&self) -> Connection {
        Connection::open(self.dir.join("molecule.db")).unwrap()
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Open window: started an hour ago, ends in three hours.
fn open_window() -> (String, String) {
    let now = Utc::now();
    let fmt = |t: chrono::DateTime<Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    (fmt(now - Duration::hours(1)), fmt(now + Duration::hours(3)))
}

fn full_change_params(op: &str) -> Value {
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
        "configurationItemIds": ["ci-firewall-core-01"],
        "scheduledStart": start,
        "scheduledEnd": end,
        "windowTimezone": "UTC",
        "steps": [
            {"title": "Back up firewall config", "ciId": "ci-firewall-core-01", "action": "backup", "expectedOutcome": "backup stored"},
            {"title": "Apply new rule set", "ciId": "ci-firewall-core-01", "action": "apply rules", "expectedOutcome": "rules active"}
        ],
    })
}

fn single_policy() -> Value {
    json!({"type": "single", "deciders": ["appr1"], "expiryMinutes": 1440})
}

/// A normal change, approved and scheduled, ready for execution.
/// Returns the change (lifecycleState "scheduled").
fn approved_scheduled_change(rpc: &mut Rpc, op: &str, appr: &str) -> Value {
    let ch = rpc.ok("itsm.change.create", full_change_params(op));
    let ch = rpc.ok(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": ch["version"], "policy": single_policy()}),
    );
    assert_eq!(ch["lifecycleState"], "pending-approval");
    let ch = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "decision": "approve", "reason": "Reviewed, risk acceptable."}),
    );
    assert_eq!(ch["lifecycleState"], "approved");
    let ch = rpc.ok(
        "itsm.change.schedule",
        json!({"sessionId": op, "id": ch["id"], "version": ch["version"]}),
    );
    assert_eq!(ch["lifecycleState"], "scheduled");
    ch
}

fn future_ts() -> String {
    (Utc::now() + Duration::hours(1)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn signal_definition(admin: &str, id: &str) -> Value {
    json!({
        "sessionId": admin,
        "id": id,
        "name": format!("Integration test definition {id}"),
        "trigger": {"eventType": "itsm.incident.created", "condition": null},
        "steps": [
            {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
            {"key": "notify", "type": "notification.send", "params": {"to": ["op1"], "title": "Workflow finished", "body": "Signal received."}}
        ]
    })
}

#[test]
fn workflow_seeds_permissions_and_registry() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, ro) = rpc.users();

    // Migration v16 seeds nine versioned, enabled definitions.
    let defs = rpc.ok("workflow.definition.list", json!({"sessionId": admin}));
    let defs = defs.as_array().unwrap();
    assert_eq!(defs.len(), 9, "v16 must seed nine workflow definitions");
    let ids: Vec<&str> = defs.iter().map(|d| d["id"].as_str().unwrap()).collect();
    for seed in [
        "wf-standard-change-execution",
        "wf-emergency-change",
        "wf-approval-escalation",
        "wf-scheduled-config-backup",
        "wf-discovery-run-per-relay-group",
        "wf-relay-enrollment-approval",
        "wf-failed-verification-recovery",
        "wf-sla-breach-followup",
        "wf-drift-remediation-proposal",
    ] {
        assert!(ids.contains(&seed), "seed definition {seed} missing");
    }
    // Issue #15: the two seeds whose relay step was fixed are version
    // 2 (capability config.backup, migration v22); the rest are v1.
    assert!(defs.iter().all(|d| {
        let want = if d["id"] == "wf-standard-change-execution" || d["id"] == "wf-emergency-change"
        {
            2
        } else {
            1
        };
        d["version"].as_i64() == Some(want) && d["enabled"] == true
    }));

    // The workflow event types are registered at v1.
    let schemas = rpc.ok("events.schema.list", json!({"sessionId": admin}));
    let schemas = schemas.as_array().unwrap();
    assert_eq!(
        schemas.len(),
        440,
        "registry must seed all 440 event types at v1 (430 + 6 vault v29 + 3 qapp v34)"
    );
    assert!(schemas
        .iter()
        .any(|s| s["eventType"] == "molecule.workflow.started"
            && s["schemaId"] == "molecule.workflow.started/v1"));
    assert!(schemas
        .iter()
        .any(|s| s["eventType"] == "molecule.workflow.resumed_after_restart"));

    // Permissions: Operator may read but not manage; Read-Only may
    // read but not signal; Approver may not read at all.
    let (code, _) = rpc.err(
        "workflow.definition.create",
        json!({"sessionId": op, "id": "wf-x", "name": "x", "trigger": {"eventType": "itsm.incident.created"}, "steps": []}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let ro_list = rpc.ok("workflow.definition.list", json!({"sessionId": ro}));
    assert_eq!(ro_list.as_array().unwrap().len(), 9);
    let (code, _) = rpc.err(
        "workflow.signal",
        json!({"sessionId": ro, "instanceId": "nope", "name": "go"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");

    // Health reports the workflow engine.
    let health = rpc.ok("health.list", json!({"sessionId": admin}));
    let entries = health.as_array().unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e["service"] == "workflow-engine" && e["state"] == "running"),
        "health.list must include a healthy workflow-engine entry: {health}"
    );
}

#[test]
fn workflow_idempotent_start_and_replay_safety() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();

    // A definition triggered by incident creation, with one honest
    // notification step.
    let def = rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-incident-notify",
            "name": "Notify on incident",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [
                {"key": "notify", "type": "notification.send", "params": {"to": ["op1"], "title": "Incident", "body": "A new incident was created."}}
            ]
        }),
    );
    assert_eq!(def["version"], 1);

    let inc = rpc.make_incident(&op, "Uplink flapping on leaf-02");
    let inc_id = inc["id"].as_str().unwrap().to_string();

    // Dispatch: the workflow consumer starts exactly one instance.
    rpc.dispatch(&admin);
    let insts = rpc.ok(
        "workflow.listInstances",
        json!({"sessionId": admin, "definitionId": "wf-incident-notify"}),
    );
    let insts = insts.as_array().unwrap();
    assert_eq!(insts.len(), 1, "one instance must start from the trigger");
    assert_eq!(insts[0]["status"], "completed");
    let instance_id = insts[0]["id"].as_str().unwrap().to_string();

    // Replay the same trigger event: redelivery must NOT create a
    // second instance (idempotency key definition_id+trigger_event_id).
    let replay = rpc.ok(
        "itsm.outbox.replay",
        json!({"sessionId": admin, "aggregateId": inc_id, "reason": "step14 replay-safety test"}),
    );
    assert!(replay["replayedCount"].as_i64().unwrap() >= 1);
    rpc.dispatch(&admin);
    let insts = rpc.ok(
        "workflow.listInstances",
        json!({"sessionId": admin, "definitionId": "wf-incident-notify"}),
    );
    assert_eq!(
        insts.as_array().unwrap().len(),
        1,
        "replay must not duplicate the instance"
    );
    assert_eq!(insts[0]["id"], instance_id);

    // The duplicate was recorded honestly, not silently dropped.
    assert!(rpc.has_event(&admin, "molecule.workflow.trigger_skipped_duplicate"));
}

#[test]
fn workflow_start_signal_cancel_happy_path() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();

    rpc.ok(
        "workflow.definition.create",
        signal_definition(&admin, "wf-signal-demo"),
    );
    let started = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-signal-demo", "triggerEventId": "evt-manual-1"}),
    );
    assert_eq!(started["status"], "waiting");
    let instance_id = started["id"].as_str().unwrap().to_string();

    // Idempotent re-start with the same trigger event id.
    let again = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-signal-demo", "triggerEventId": "evt-manual-1"}),
    );
    assert_eq!(again["duplicate"], true);
    assert_eq!(again["id"], instance_id);

    // Wrong signal name is refused, not consumed.
    let (code, _) = rpc.err(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "nope"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let desc = rpc.ok(
        "workflow.describe",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(desc["status"], "waiting");

    // The right signal completes the instance.
    let sig = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go", "payload": {"by": "admin"}}),
    );
    assert_eq!(sig["status"], "completed");
    assert!(rpc.has_event(&admin, "molecule.workflow.signal_received"));
    assert!(rpc.has_event(&admin, "molecule.workflow.completed"));

    // Cancel of a completed instance is refused; a fresh waiting
    // instance cancels cleanly.
    let (code, _) = rpc.err(
        "workflow.cancel",
        json!({"sessionId": admin, "instanceId": instance_id, "reason": "too late"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let started2 = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-signal-demo", "triggerEventId": "evt-manual-2"}),
    );
    let cancelled = rpc.ok(
        "workflow.cancel",
        json!({"sessionId": admin, "instanceId": started2["id"], "reason": "no longer needed"}),
    );
    assert_eq!(cancelled["status"], "cancelled");
    assert!(rpc.has_event(&admin, "molecule.workflow.cancelled"));
}

#[test]
fn workflow_timer_fires_via_process_timers() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();

    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-timer-demo",
            "name": "Timer demo",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [
                {"key": "wait", "type": "wait.timer", "params": {"durationSeconds": 0}},
                {"key": "notify", "type": "notification.send", "params": {"to": ["op1"], "title": "Timer fired", "body": "The timer fired."}}
            ]
        }),
    );
    let started = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-timer-demo", "triggerEventId": "evt-timer-1"}),
    );
    assert_eq!(started["status"], "waiting");

    let fired = rpc.ok("workflow.processTimers", json!({"sessionId": admin}));
    assert!(
        fired["firedCount"].as_i64().unwrap() >= 1,
        "processTimers must fire the due timer"
    );
    let desc = rpc.ok(
        "workflow.describe",
        json!({"sessionId": admin, "instanceId": started["id"]}),
    );
    assert_eq!(desc["status"], "completed");
    assert!(rpc.has_event(&admin, "molecule.workflow.timer_fired"));
}

#[test]
fn workflow_never_list_denied_at_definition_time() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();

    // system:workflow must never approve a change.
    let (code, msg) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-bad-approve",
            "name": "Bad approve",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [{"key": "a", "type": "itsm.change.approve", "params": {}}]
        }),
    );
    assert_eq!(
        code, "PERMISSION_DENIED",
        "approve is on the NEVER list: {msg}"
    );

    // …nor verify a change (R3: never verify its own execution).
    let (code, _) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-bad-verify",
            "name": "Bad verify",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [{"key": "a", "type": "itsm.change.verify", "params": {}}]
        }),
    );
    assert_eq!(code, "PERMISSION_DENIED");

    // …nor read secrets.
    let (code, _) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-bad-secret",
            "name": "Bad secret",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [{"key": "a", "type": "secrets.read", "params": {}}]
        }),
    );
    assert_eq!(code, "PERMISSION_DENIED");

    // A relay step without a delegation starts (the instance is
    // created) but the relay step itself fails closed at dispatch
    // with PERMISSION_DENIED — the delegation refusal is audited
    // and no execution evidence is written. A delegation that IS
    // supplied is validated at start time (fail fast) as well as at
    // every delegated dispatch.
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-relay-no-delegation",
            "name": "Relay without delegation",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [{"key": "relay", "type": "relay.job.submit", "params": {"changeId": "chg-nope", "capability": "inventory.collect"}}]
        }),
    );
    let started = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-relay-no-delegation", "triggerEventId": "evt-nd-1"}),
    );
    assert_eq!(started["status"], "failed");
    let desc = rpc.ok(
        "workflow.describe",
        json!({"sessionId": admin, "instanceId": started["id"]}),
    );
    let steps = desc["steps"].as_array().unwrap();
    assert_eq!(steps[0]["status"], "failed");
    assert_eq!(steps[0]["errorCode"], "PERMISSION_DENIED");
    let audit = rpc.ok(
        "audit.list",
        json!({"sessionId": admin, "action": "workflow.delegation.refused", "limit": 50}),
    );
    assert!(
        audit
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "workflow.delegation.refused" && e["result"] == "denied"),
        "missing delegation must be audited as a refusal: {audit}"
    );
}

#[test]
fn workflow_relay_attempts_real_submit_and_delegation_failure_closes_step() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();

    // --- (a) A relay step without a capability is refused at
    // authoring time now (issue #15: validate_step enforces the
    // same rule dispatch enforces — Step 16 superseded the Step 14
    // RELAY_NOT_IMPLEMENTED refusal, and #15 moved the refusal to
    // save time). No instance is created and no execution evidence
    // is written into the change record. With a capability the
    // definition saves, and the step carries it. A full successful
    // job via the fake worker is covered by relay_step16_tests
    // (relay_workflow_step_submits_real_job).
    let ch = approved_scheduled_change(&mut rpc, &op, &appr);
    let ch_id = ch["id"].as_str().unwrap().to_string();
    let (code, _) = rpc.err(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-relay-honest",
            "name": "Relay honest refusal",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [{"key": "relay", "type": "relay.job.submit", "params": {"changeId": ch_id}}]
        }),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let def = rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-relay-honest",
            "name": "Relay honest refusal",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [{"key": "relay", "type": "relay.job.submit", "params": {"changeId": ch_id, "capability": "inventory.collect"}}]
        }),
    );
    assert_eq!(def["steps"][0]["params"]["capability"], "inventory.collect");
    let ch_after = rpc.ok("itsm.change.get", json!({"sessionId": admin, "id": ch_id}));
    assert_eq!(ch_after["executionState"], "not-executed");
    assert_eq!(ch_after["lifecycleState"], "scheduled");
    assert!(
        !rpc.has_event(&admin, "itsm.change.execution_completed"),
        "a refused relay must never emit execution evidence"
    );

    // --- (b) Executor suspended between start and dispatch: the
    // delegation validation at dispatch time fails closed, the step
    // is refused, the refusal is audited, the instance fails.
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-relay-suspended",
            "name": "Relay suspended executor",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [
                {"key": "wait-go", "type": "wait.signal", "params": {"signalName": "go"}},
                {"key": "relay", "type": "relay.job.submit", "params": {"changeId": ch_id, "capability": "inventory.collect"}}
            ]
        }),
    );
    let started = rpc.ok(
        "workflow.start",
        json!({
            "sessionId": admin,
            "definitionId": "wf-relay-suspended",
            "triggerEventId": "evt-relay-2",
            "delegation": {"executor": "op1", "changeId": ch_id, "expiresAt": future_ts()}
        }),
    );
    assert_eq!(started["status"], "waiting");
    rpc.ok(
        "users.suspend",
        json!({"sessionId": admin, "username": "op1"}),
    );
    let sig = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": started["id"], "name": "go"}),
    );
    assert_eq!(sig["status"], "failed");
    let desc = rpc.ok(
        "workflow.describe",
        json!({"sessionId": admin, "instanceId": started["id"]}),
    );
    let steps = desc["steps"].as_array().unwrap();
    assert_eq!(steps[1]["status"], "failed");
    assert_eq!(steps[1]["errorCode"], "PERMISSION_DENIED");
    // The refusal is in the audit trail.
    let audit = rpc.ok(
        "audit.list",
        json!({"sessionId": admin, "action": "workflow.delegation.refused", "limit": 50}),
    );
    let rows = audit.as_array().unwrap();
    assert!(
        rows.iter()
            .any(|e| e["action"] == "workflow.delegation.refused" && e["result"] == "denied"),
        "delegation refusal must be audited: {audit}"
    );
}

#[test]
fn workflow_restart_recovery_marks_state_check_not_blind_retry() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();

    rpc.ok(
        "workflow.definition.create",
        signal_definition(&admin, "wf-crash-demo"),
    );
    let started = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-crash-demo", "triggerEventId": "evt-crash-1"}),
    );
    let instance_id = started["id"].as_str().unwrap().to_string();
    assert_eq!(started["status"], "waiting");

    // Simulate a crash mid-step: stop the engine, then mark the
    // waiting step as running with a long-expired lease, as if the
    // engine died while executing it.
    rpc.stop();
    {
        let conn = rpc.db();
        conn.execute(
            "UPDATE workflow_steps SET status = 'running', locked_by = 'crashed-engine', lease_expires_at = '2020-01-01T00:00:00Z' WHERE instance_id = ?1",
            params![instance_id],
        )
        .unwrap();
        // W4 (OD-14): the instance lease must also have lapsed —
        // a restarted engine skips an instance owned by another
        // live process — so the seed expires it too (standing in
        // for 300 s passing, as for the step lease above).
        conn.execute(
            "UPDATE workflow_instances SET instance_lease_expires_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
            params![instance_id],
        )
        .unwrap();
    }

    // Restart: recovery expires the stale lease, marks the step for
    // state-check, and emits resumed_after_restart.
    rpc.restart();
    let admin = rpc.login_as("admin");
    assert!(rpc.has_event(&admin, "molecule.workflow.resumed_after_restart"));
    let desc = rpc.ok(
        "workflow.describe",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(desc["status"], "waiting");
    let steps = desc["steps"].as_array().unwrap();
    assert_eq!(
        steps[0]["status"], "state-check",
        "uncertain step must be state-checked, never blindly re-executed"
    );

    // advance refuses while a step is in state-check.
    let (code, _) = rpc.err(
        "workflow.advance",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");

    // checkStep retry returns the step to waiting; the signal then
    // completes the instance.
    let checked = rpc.ok(
        "workflow.checkStep",
        json!({"sessionId": admin, "instanceId": instance_id, "stepKey": "wait-go", "outcome": "retry"}),
    );
    assert_eq!(checked["status"], "waiting");
    let sig = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": instance_id, "name": "go"}),
    );
    assert_eq!(sig["status"], "completed");

    // A second restart emits no further recovery event (idempotent).
    rpc.restart();
    let admin = rpc.login_as("admin");
    let events = rpc.events(
        &admin,
        json!({"eventType": "molecule.workflow.resumed_after_restart"}),
    );
    assert_eq!(events.len(), 1, "restart recovery must be idempotent");
}

#[test]
fn workflow_definition_immutability_and_versioning() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();

    rpc.ok(
        "workflow.definition.create",
        signal_definition(&admin, "wf-versioned"),
    );
    let started = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-versioned", "triggerEventId": "evt-v-1"}),
    );
    assert_eq!(started["definitionVersion"], 1);

    // Update after instances exist mints v2; v1 is byte-identical
    // and the running instance stays pinned to v1.
    let updated = rpc.ok(
        "workflow.definition.update",
        json!({
            "sessionId": admin,
            "id": "wf-versioned",
            "expectedVersion": 1,
            "name": "Versioned v2",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [{"key": "notify", "type": "notification.send", "params": {"to": ["op1"], "title": "v2", "body": "v2"}}]
        }),
    );
    assert_eq!(updated["version"], 2);
    let v1 = rpc.ok(
        "workflow.definition.get",
        json!({"sessionId": admin, "id": "wf-versioned", "version": 1}),
    );
    assert_eq!(v1["name"], "Integration test definition wf-versioned");
    let desc = rpc.ok(
        "workflow.describe",
        json!({"sessionId": admin, "instanceId": started["id"]}),
    );
    assert_eq!(desc["definitionVersion"], 1);
}
