//! Integration tests for ITSM Step 3 (change management) over the real
//! stdio NDJSON JSON-RPC transport. Each test spawns a fresh engine
//! binary with its own temporary data directory. Users: admin (Admin),
//! op1 (Network Engineer-Operator), appr1 (Approver), ro1 (Read-Only).

use chrono::{Duration, Utc};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Rpc {
    child: Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: u64,
    dir: std::path::PathBuf,
}

impl Rpc {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-change-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut child = Command::new(bin)
            .env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        Rpc {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
            dir,
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        let mut out = String::new();
        self.reader.read_line(&mut out).unwrap();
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

    fn get_change(&mut self, token: &str, id: &str) -> Value {
        self.ok("itsm.change.get", json!({"sessionId": token, "id": id}))
    }

    fn ver(&self, ch: &Value) -> i64 {
        ch["version"].as_i64().unwrap()
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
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

fn request_and_approve(rpc: &mut Rpc, op: &str, appr: &str, ch: &Value) -> Value {
    let ch = rpc.ok(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(ch), "policy": single_policy()}),
    );
    assert_eq!(ch["lifecycleState"], "pending-approval");
    assert_eq!(ch["approvalState"], "pending");
    let decided = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "decision": "approve", "reason": "Reviewed, risk acceptable."}),
    );
    assert_eq!(decided["lifecycleState"], "approved");
    assert_eq!(decided["approvalState"], "approved");
    decided
}

#[test]
fn full_lifecycle_normal_single_approver() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    assert_eq!(ch["number"], "CHG-000001");
    assert_eq!(ch["lifecycleState"], "draft");
    assert_eq!(ch["origin"], "standalone");
    assert_eq!(ch["executionState"], "not-executed");
    assert_eq!(ch["verificationState"], "not-verified");
    assert_eq!(ch["rollbackState"], "not-required");
    assert_eq!(ch["version"], 1);
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    // Schedule (no conflicts).
    let ch = rpc.ok(
        "itsm.change.schedule",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch)}),
    );
    assert_eq!(ch["lifecycleState"], "scheduled");
    assert!(ch["conflictCheckedAt"].is_string());
    // Precheck.
    let ch = rpc.ok(
        "itsm.change.startPrecheck",
        json!({"sessionId": op, "id": ch["id"], "checks": [{"name": "target reachable", "required": true}]}),
    );
    assert_eq!(ch["executionState"], "precheck-in-progress");
    let ch = rpc.ok(
        "itsm.change.completePrecheck",
        json!({"sessionId": op, "id": ch["id"], "results": [{"name": "target reachable", "result": "passed", "evidence": "ping ok"}]}),
    );
    assert_eq!(ch["executionState"], "precheck-passed");
    // Backup + dry-run.
    let ch = rpc.ok(
        "itsm.change.recordBackup",
        json!({"sessionId": op, "id": ch["id"], "backupRef": "backup://firewall-core-01/2026-12-01-001"}),
    );
    assert_eq!(ch["backupRef"], "backup://firewall-core-01/2026-12-01-001");
    let ch = rpc.ok(
        "itsm.change.dryRun",
        json!({"sessionId": op, "id": ch["id"], "passed": true, "diff": "2 rules added, 1 removed"}),
    );
    assert_eq!(ch["dryRunResult"]["passed"], true);
    // Execute (op1 is requester + executor; approver is appr1 — R2
    // does not bite for medium risk, and R1 does not bite execution).
    let ch = rpc.ok(
        "itsm.change.execute",
        json!({"sessionId": op, "id": ch["id"]}),
    );
    assert_eq!(ch["lifecycleState"], "in-execution");
    let ch = rpc.ok(
        "itsm.change.recordExecution",
        json!({"sessionId": op, "id": ch["id"], "steps": [
            {"position": 1, "outcome": "success", "detail": "backup stored"},
            {"position": 2, "outcome": "success", "detail": "rules applied"}
        ]}),
    );
    assert_eq!(ch["lifecycleState"], "executed");
    assert_eq!(ch["executionState"], "executed");
    assert_eq!(ch["executedBy"], "op1");
    assert_eq!(ch["executionLog"].as_array().unwrap().len(), 2);
    // Verify by admin (not the executor — R3).
    let ch = rpc.ok(
        "itsm.change.verify",
        json!({"sessionId": admin, "id": ch["id"], "checks": [{"name": "rule hit counts", "result": "passed", "evidence": "hits observed"}]}),
    );
    assert_eq!(ch["lifecycleState"], "verified");
    assert_eq!(ch["verificationState"], "verified");
    assert_eq!(ch["verifiedBy"], "admin");
    // Close.
    let ch = rpc.ok(
        "itsm.change.close",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "reason": "Verified working, no rollback needed.", "closureNotes": "Traffic normal for 30 minutes."}),
    );
    assert_eq!(ch["lifecycleState"], "closed");
    // Outbox: every transition emitted an event, gapless sequence.
    let outbox = rpc.ok("itsm.outbox.list", json!({"sessionId": op, "limit": 200}));
    let events: Vec<&Value> = outbox
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["entity"]["id"] == ch["id"])
        .collect();
    assert!(
        events.len() >= 10,
        "expected >=10 change events, got {}",
        events.len()
    );
    let types: Vec<&str> = events
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    for expected in [
        "itsm.change.created",
        "itsm.change.assessment_completed",
        "itsm.change.approval_requested",
        "itsm.change.approved",
        "itsm.change.scheduled",
        "itsm.change.precheck_started",
        "itsm.change.precheck_completed",
        "itsm.change.execution_started",
        "itsm.change.execution_completed",
        "itsm.change.verification_passed",
        "itsm.change.closed",
    ] {
        assert!(
            types.contains(&expected),
            "missing event {expected} in {types:?}"
        );
    }
    let mut seqs: Vec<i64> = events
        .iter()
        .map(|e| e["aggregate_sequence"].as_i64().unwrap())
        .collect();
    seqs.sort_unstable();
    for (i, s) in seqs.iter().enumerate() {
        assert_eq!(
            *s,
            (i + 1) as i64,
            "aggregate_sequence must be gapless from 1"
        );
    }
    // No free text in payloads: descriptions and reasons are absent.
    for e in &events {
        let payload = e["payload"].to_string();
        assert!(
            !payload.contains("Tighten ingress"),
            "payload leaked free text: {payload}"
        );
    }
}

#[test]
fn create_from_incident_prefills_and_links() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Core link flapping", "description": "Uplink drops every few minutes.", "category": "network.link-down", "impact": 2, "urgency": 2}),
    );
    let ch = rpc.ok(
        "itsm.change.createFromIncident",
        json!({"sessionId": op, "incidentId": inc["id"], "changeType": "normal", "riskLevel": "low"}),
    );
    assert_eq!(ch["origin"], "incident");
    assert_eq!(ch["linkedIncidentIds"], json!([inc["id"]]));
    assert!(ch["title"].as_str().unwrap().contains("INC-000001"));
    assert_eq!(ch["description"], "Uplink drops every few minutes.");
    // The creation-path link is provenance and cannot be removed.
    let links = ch["links"].as_array().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["linkType"], "fixed-by-change");
    let (code, _) = rpc.err(
        "itsm.change.removeLink",
        json!({"sessionId": op, "id": ch["id"], "linkId": links[0]["id"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Unknown incident refused.
    let (code, _) = rpc.err(
        "itsm.change.createFromIncident",
        json!({"sessionId": op, "incidentId": "INC-999999", "changeType": "normal"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn problem_reference_resolves_to_real_problem() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    // Step 4: a problem reference must resolve to a real problem.
    let prb = rpc.ok(
        "itsm.problem.create",
        json!({"sessionId": op, "title": "Core link flapping recurs", "description": "Uplink drops every few minutes."}),
    );
    let mut params = full_change_params(&op);
    params["problemId"] = json!(prb["number"]);
    let ch = rpc.ok("itsm.change.create", params);
    assert_eq!(ch["origin"], "problem");
    assert_eq!(ch["linkedProblemIds"], json!([prb["id"]]));
    // A reference to a nonexistent problem is refused, never stored.
    let mut dangling = full_change_params(&op);
    dangling["problemId"] = json!("PRB-000042");
    let (code, msg) = rpc.err("itsm.change.create", dangling);
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("PRB-000042"), "unexpected message: {msg}");
    // A problem reference that is not PRB-###### or a UUID is refused.
    let mut bad = full_change_params(&op);
    bad["problemId"] = json!("not-a-problem");
    let (code, msg) = rpc.err("itsm.change.create", bad);
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("PRB-"), "unexpected message: {msg}");
}

#[test]
fn standard_template_preapproval_and_deviation_routes_normal() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    let (start, end) = open_window();
    let tpl = rpc.ok(
        "itsm.change.createTemplate",
        json!({"sessionId": op, "name": "Standard VLAN provisioning", "description": "Provision a VLAN from the tested template.", "riskLevel": "medium",
            "steps": [{"title": "Create VLAN"}, {"title": "Verify VLAN present"}],
            "verificationPlan": "VLAN present on the named devices.",
            "backoutPlan": "Remove the VLAN.",
            "allowedCiScope": ["ci-switch-01"],
            "allowedWindows": [{"start": "2020-01-01T00:00:00Z", "end": "2030-01-01T00:00:00Z"}]}),
    );
    assert_eq!(tpl["version"], 1);
    assert_eq!(tpl["active"], true);
    // Conforming instance: pre-approved, no per-instance approval.
    let mut params = full_change_params(&op);
    params["changeType"] = json!("standard");
    params["templateId"] = json!(tpl["id"]);
    params["templateVersion"] = json!(1);
    params["configurationItemIds"] = json!(["ci-switch-01"]);
    params["scheduledStart"] = json!(start);
    params["scheduledEnd"] = json!(end);
    params["steps"] = json!([{"title": "Create VLAN"}, {"title": "Verify VLAN present"}]);
    let ch = rpc.ok("itsm.change.create", params.clone());
    assert_eq!(ch["changeType"], "standard");
    assert_eq!(ch["approvalState"], "approved");
    assert_eq!(ch["approval"]["preApprovedTemplate"], true);
    assert_eq!(ch["approval"]["state"], "approved");
    assert_eq!(ch["origin"], "standard-template");
    // Deviating instance (CI outside the template scope): routes as
    // Normal, pre-approval voided.
    params["configurationItemIds"] = json!(["ci-switch-99"]);
    let ch2 = rpc.ok("itsm.change.create", params);
    assert_eq!(ch2["changeType"], "normal");
    assert_eq!(ch2["approvalState"], "not-required");
    assert!(ch2["deviationFromTemplate"].is_string());
    assert!(ch2["deviationFromTemplate"]
        .as_str()
        .unwrap()
        .contains("outside the template's allowed CI scope"));
    // Deactivated template cannot be instantiated.
    rpc.ok(
        "itsm.change.deactivateTemplate",
        json!({"sessionId": op, "id": tpl["id"]}),
    );
    let mut params3 = full_change_params(&op);
    params3["changeType"] = json!("standard");
    params3["templateId"] = json!(tpl["id"]);
    let (code, _) = rpc.err("itsm.change.create", params3);
    assert_eq!(code, "VALIDATION_FAILED");
    // Standard without a template is refused.
    let mut params4 = full_change_params(&op);
    params4["changeType"] = json!("standard");
    let (code, _) = rpc.err("itsm.change.create", params4);
    assert_eq!(code, "VALIDATION_FAILED");
    let _ = appr;
}

#[test]
fn emergency_retrospective_allowed_then_rejected_marks_verification_failed() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    let (start, end) = open_window();
    let ch = rpc.ok(
        "itsm.change.create",
        json!({"sessionId": op, "title": "Block active attack", "changeType": "emergency",
            "riskLevel": "critical",
            "configurationItemIds": ["ci-firewall-core-01"],
            "scheduledStart": start, "scheduledEnd": end, "windowTimezone": "UTC",
            "steps": [{"title": "Block attacker IP", "dryRunSupported": false, "backupSupported": false}],
            "policy": {"type": "single", "deciders": ["appr1"], "expiryMinutes": 1440, "allowsRetrospective": true}}),
    );
    assert_eq!(ch["lifecycleState"], "draft");
    // Execute before approval: allowed only because the policy names
    // retrospective approval.
    let ch = rpc.ok(
        "itsm.change.execute",
        json!({"sessionId": op, "id": ch["id"], "retrospectiveReason": "Active attack in progress; waiting would cause greater harm."}),
    );
    assert_eq!(ch["lifecycleState"], "in-execution");
    assert_eq!(ch["approvalState"], "retrospective-pending");
    assert!(ch["policyViolation"].is_null());
    let ch = rpc.ok(
        "itsm.change.recordExecution",
        json!({"sessionId": op, "id": ch["id"], "steps": [{"position": 1, "outcome": "success", "detail": "IP blocked"}]}),
    );
    assert_eq!(ch["lifecycleState"], "executed");
    // ECAB rejects retrospectively: verification-failed, NOT terminal
    // rejected — a follow-up change or rollback is raised instead.
    let ch = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "decision": "reject", "reason": "Block was too broad; follow-up change required."}),
    );
    assert_eq!(ch["lifecycleState"], "executed");
    assert_eq!(ch["verificationState"], "verification-failed");
    assert_eq!(ch["approvalState"], "rejected");
}

#[test]
fn emergency_without_policy_is_recorded_violation() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let (start, end) = open_window();
    let ch = rpc.ok(
        "itsm.change.create",
        json!({"sessionId": op, "title": "Restore down core link", "changeType": "emergency",
            "riskLevel": "critical",
            "configurationItemIds": ["ci-core-01"],
            "scheduledStart": start, "scheduledEnd": end, "windowTimezone": "UTC",
            "steps": [{"title": "Reseat link", "dryRunSupported": false, "backupSupported": false}]}),
    );
    let ch = rpc.ok(
        "itsm.change.execute",
        json!({"sessionId": op, "id": ch["id"]}),
    );
    assert_eq!(ch["lifecycleState"], "in-execution");
    assert_eq!(ch["policyViolation"]["kind"], "executed-without-approval");
    assert_eq!(ch["approvalState"], "not-required");
    // The execution stands, flagged — it is never pretended approved.
    let ch = rpc.ok(
        "itsm.change.recordExecution",
        json!({"sessionId": op, "id": ch["id"], "steps": [{"position": 1, "outcome": "success", "detail": "link restored"}]}),
    );
    assert_eq!(ch["lifecycleState"], "executed");
    assert_eq!(ch["approvalState"], "not-required");
    // And it cannot be verified into closure as if approved: close
    // from executed is refused; verification can still proceed.
    let (code, _) = rpc.err(
        "itsm.change.close",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "reason": "done"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn sod_r1_requester_cannot_approve_own_change() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    // Admin requests a change; deciders name admin + appr1. Admin is
    // the requester, so R1 excludes admin from eligibility but appr1
    // remains — the request succeeds.
    let ch = rpc.ok("itsm.change.create", full_change_params(&admin));
    let ch = rpc.ok(
        "itsm.change.requestApproval",
        json!({"sessionId": admin, "id": ch["id"], "version": rpc.ver(&ch),
            "policy": {"type": "parallel", "deciders": ["admin", "appr1"], "expiryMinutes": 1440}}),
    );
    assert_eq!(ch["lifecycleState"], "pending-approval");
    // Admin (requester) deciding is refused with R1 named.
    let (code, msg) = rpc.err(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": admin, "id": ch["id"], "decision": "approve", "reason": "I approve my own work."}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    assert!(msg.contains("R1"), "unexpected message: {msg}");
    // The independent approver can still decide.
    let ch = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "decision": "approve", "reason": "Reviewed."}),
    );
    assert_eq!(ch["approvalState"], "pending"); // parallel: admin slot still open
    let _ = op;
}

#[test]
fn sod_r2_approver_cannot_execute_high_risk_change() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    // High-risk change, requested by op1, approved by admin.
    let mut params = full_change_params(&op);
    params["riskLevel"] = json!("high");
    let ch = rpc.ok("itsm.change.create", params);
    let ch = rpc.ok(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch),
            "policy": {"type": "single", "deciders": ["admin"], "expiryMinutes": 1440}}),
    );
    let ch = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": admin, "id": ch["id"], "decision": "approve", "reason": "Approved."}),
    );
    let ch = rpc.ok(
        "itsm.change.schedule",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch)}),
    );
    rpc.ok(
        "itsm.change.dryRun",
        json!({"sessionId": op, "id": ch["id"], "passed": true, "diff": "ok"}),
    );
    rpc.ok(
        "itsm.change.recordBackup",
        json!({"sessionId": op, "id": ch["id"], "backupRef": "backup://x/1"}),
    );
    // Admin approved it, so admin (an approver) cannot execute it.
    let (code, msg) = rpc.err(
        "itsm.change.execute",
        json!({"sessionId": admin, "id": ch["id"]}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    assert!(msg.contains("R2"), "unexpected message: {msg}");
    // op1 (not an approver) can execute.
    let ch = rpc.ok(
        "itsm.change.execute",
        json!({"sessionId": op, "id": ch["id"]}),
    );
    assert_eq!(ch["lifecycleState"], "in-execution");
    let _ = appr;
}

#[test]
fn sod_r3_executor_cannot_verify_own_execution() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    let ch = rpc.ok(
        "itsm.change.schedule",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch)}),
    );
    rpc.ok(
        "itsm.change.dryRun",
        json!({"sessionId": op, "id": ch["id"], "passed": true}),
    );
    rpc.ok(
        "itsm.change.recordBackup",
        json!({"sessionId": op, "id": ch["id"], "backupRef": "backup://x/1"}),
    );
    rpc.ok(
        "itsm.change.execute",
        json!({"sessionId": op, "id": ch["id"]}),
    );
    let ch = rpc.ok(
        "itsm.change.recordExecution",
        json!({"sessionId": op, "id": ch["id"], "steps": [
            {"position": 1, "outcome": "success"}, {"position": 2, "outcome": "success"}]}),
    );
    assert_eq!(ch["lifecycleState"], "executed");
    let (code, msg) = rpc.err(
        "itsm.change.verify",
        json!({"sessionId": op, "id": ch["id"], "checks": [{"name": "traffic", "result": "passed"}]}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    assert!(msg.contains("R3"), "unexpected message: {msg}");
    // The change is honestly executed-but-unverified until someone
    // else verifies it.
    let ch = rpc.get_change(&admin, ch["id"].as_str().unwrap());
    assert_eq!(ch["verificationState"], "not-verified");
    let ch = rpc.ok(
        "itsm.change.verify",
        json!({"sessionId": admin, "id": ch["id"], "checks": [{"name": "traffic", "result": "passed"}]}),
    );
    assert_eq!(ch["verificationState"], "verified");
}

#[test]
fn zero_eligible_approver_refused_and_stays_draft() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    // Decider holds no approve permission.
    let (code, msg) = rpc.err(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch),
            "policy": {"type": "single", "deciders": ["op1"], "expiryMinutes": 1440}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("No eligible approver"),
        "unexpected message: {msg}"
    );
    let ch = rpc.get_change(&op, ch["id"].as_str().unwrap());
    assert_eq!(ch["lifecycleState"], "draft");
    assert_eq!(ch["approvalState"], "not-required");
    // Decider is only the requester: same refusal.
    let (code, _) = rpc.err(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch),
            "policy": {"type": "single", "deciders": ["ro1"], "expiryMinutes": 1440}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn quorum_policy_not_creatable() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let (code, msg) = rpc.err(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch),
            "policy": {"type": "quorum", "deciders": ["appr1"], "expiryMinutes": 1440}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("Quorum"), "unexpected message: {msg}");
}

#[test]
fn conflict_detection_blocks_schedule_freeze_is_hard_refusal() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    // Change A scheduled on ci-firewall-core-01.
    let ch_a = rpc.ok("itsm.change.create", full_change_params(&op));
    let ch_a = request_and_approve(&mut rpc, &op, &appr, &ch_a);
    let ch_a = rpc.ok(
        "itsm.change.schedule",
        json!({"sessionId": op, "id": ch_a["id"], "version": rpc.ver(&ch_a)}),
    );
    assert_eq!(ch_a["lifecycleState"], "scheduled");
    // Change B: same CI, overlapping window.
    let ch_b = rpc.ok("itsm.change.create", full_change_params(&op));
    let check = rpc.ok(
        "itsm.change.checkConflicts",
        json!({"sessionId": op, "id": ch_b["id"]}),
    );
    assert_eq!(check["blocked"], true);
    assert_eq!(check["conflicts"].as_array().unwrap().len(), 1);
    assert_eq!(check["conflicts"][0]["kind"], "ci-overlap");
    let ch_b = rpc.get_change(&op, ch_b["id"].as_str().unwrap());
    let ch_b = request_and_approve(&mut rpc, &op, &appr, &ch_b);
    let (code, msg) = rpc.err(
        "itsm.change.schedule",
        json!({"sessionId": op, "id": ch_b["id"], "version": rpc.ver(&ch_b)}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("conflict"), "unexpected message: {msg}");
    // Explicit override with a reason is audited and allowed.
    let ch_b = rpc.ok(
        "itsm.change.schedule",
        json!({"sessionId": op, "id": ch_b["id"], "version": rpc.ver(&ch_b), "overrideConflicts": true, "overrideReason": "Changes touch different rule subsets; reviewed together."}),
    );
    assert_eq!(ch_b["lifecycleState"], "scheduled");
    // Freeze: a change overlapping a freeze period is hard-refused.
    let (start, end) = open_window();
    rpc.ok(
        "itsm.change.addCalendarEntry",
        json!({"sessionId": op, "kind": "freeze", "name": "Quarter-end freeze", "start": start, "end": end, "timezone": "UTC", "ciScope": [], "reason": "Quarter-end close."}),
    );
    let mut params = full_change_params(&op);
    params["configurationItemIds"] = json!(["ci-other-01"]);
    let ch_c = rpc.ok("itsm.change.create", params);
    let ch_c = request_and_approve(&mut rpc, &op, &appr, &ch_c);
    let (code, msg) = rpc.err(
        "itsm.change.schedule",
        json!({"sessionId": op, "id": ch_c["id"], "version": rpc.ver(&ch_c)}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("freeze"), "unexpected message: {msg}");
    // Calendar lists the freeze period and the scheduled changes.
    let cal = rpc.ok(
        "itsm.change.listCalendar",
        json!({"sessionId": op, "from": start, "to": end}),
    );
    assert_eq!(cal["freezePeriods"].as_array().unwrap().len(), 1);
    assert!(cal["changes"].as_array().unwrap().len() >= 2);
}

#[test]
fn revalidation_on_material_edit_blocks_execution_until_reapproval() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    // Material edit after approval: implementation plan changes.
    let ch = rpc.ok(
        "itsm.change.update",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "implementationPlan": "1. Backup config. 2. Apply rules. 3. Verify traffic. 4. Extra step added."}),
    );
    assert_eq!(ch["approvalState"], "revalidation-required");
    assert_eq!(ch["approval"]["state"], "revalidation-required");
    // Execution gate refuses until re-approval.
    let (code, msg) = rpc.err(
        "itsm.change.execute",
        json!({"sessionId": op, "id": ch["id"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("revalidation"), "unexpected message: {msg}");
    // Fresh approval clears it.
    let ch = rpc.ok(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "policy": single_policy()}),
    );
    assert_eq!(ch["approvalState"], "pending");
    let ch = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "decision": "approve", "reason": "Re-reviewed."}),
    );
    assert_eq!(ch["approvalState"], "approved");
    // Non-material edit (description typo) does not void approval.
    let ch = rpc.ok(
        "itsm.change.update",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "description": "Tighten ingress rules on the core firewall (typo fixed)."}),
    );
    assert_eq!(ch["approvalState"], "approved");
}

#[test]
fn illegal_transitions_refused() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    // Draft cannot jump to approved.
    let (code, _) = rpc.err(
        "itsm.change.transition",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "toState": "approved"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Close from draft refused.
    let (code, _) = rpc.err(
        "itsm.change.close",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "reason": "done"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Verify from draft refused.
    let (code, _) = rpc.err(
        "itsm.change.verify",
        json!({"sessionId": op, "id": ch["id"], "checks": [{"name": "x", "result": "passed"}]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Execute without approval refused.
    let (code, _) = rpc.err(
        "itsm.change.execute",
        json!({"sessionId": op, "id": ch["id"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Cancel works from draft, then nothing leaves cancelled.
    let ch = rpc.ok(
        "itsm.change.cancel",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "reason": "No longer needed."}),
    );
    assert_eq!(ch["lifecycleState"], "cancelled");
    let (code, _) = rpc.err(
        "itsm.change.transition",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "toState": "draft"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Cancel requires a reason.
    let ch2 = rpc.ok("itsm.change.create", full_change_params(&op));
    let (code, _) = rpc.err(
        "itsm.change.cancel",
        json!({"sessionId": op, "id": ch2["id"], "version": rpc.ver(&ch2), "reason": ""}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let _ = appr;
}

#[test]
fn permission_matrix_per_role() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, ro) = rpc.users();
    // Read-Only can read but not create.
    let list = rpc.ok("itsm.change.list", json!({"sessionId": ro}));
    assert_eq!(list["total"], 0);
    let (code, _) = rpc.err("itsm.change.create", full_change_params(&ro));
    assert_eq!(code, "PERMISSION_DENIED");
    // Approver can read but not create.
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let got = rpc.ok(
        "itsm.change.get",
        json!({"sessionId": appr, "id": ch["id"]}),
    );
    assert_eq!(got["number"], "CHG-000001");
    let (code, _) = rpc.err("itsm.change.create", full_change_params(&appr));
    assert_eq!(code, "PERMISSION_DENIED");
    // Operator cannot approve (no itsm.change:approve).
    let ch = rpc.ok(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "policy": single_policy()}),
    );
    let (code, _) = rpc.err(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": op, "id": ch["id"], "decision": "approve", "reason": "self-approve"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Approver holds NO itsm.incident:read in Step 3 (open item).
    let (code, _) = rpc.err("itsm.incident.list", json!({"sessionId": appr}));
    assert_eq!(code, "PERMISSION_DENIED");
    // Admin can soft-delete; the change disappears from lists.
    let ch = rpc.ok(
        "itsm.change.delete",
        json!({"sessionId": admin, "id": ch["id"], "version": rpc.ver(&ch), "reason": "test cleanup"}),
    );
    assert_eq!(ch["deleted"], true);
    let list = rpc.ok("itsm.change.list", json!({"sessionId": op}));
    assert_eq!(list["total"], 0);
    let (code, _) = rpc.err("itsm.change.get", json!({"sessionId": op, "id": ch["id"]}));
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn sequential_approval_advances_steps_and_delegation_works() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let ch = rpc.ok(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch),
            "policy": {"type": "sequential", "steps": [["appr1"], ["admin"]], "expiryMinutes": 1440}}),
    );
    assert_eq!(ch["approval"]["currentStep"], 0);
    // Admin cannot decide step 0 (only appr1 is eligible there).
    let (code, _) = rpc.err(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": admin, "id": ch["id"], "decision": "approve", "reason": "early"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // appr1 delegates step 0 to admin (eligible, not the requester).
    let ch = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "delegateTo": "admin"}),
    );
    assert_eq!(ch["approval"]["delegations"].as_array().unwrap().len(), 1);
    // Admin decides as delegate; step advances to 1.
    let ch = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 2, "sessionId": admin, "id": ch["id"], "decision": "approve", "reason": "Delegated decision."}),
    );
    assert_eq!(ch["approvalState"], "pending");
    assert_eq!(ch["approval"]["currentStep"], 1);
    // Delegation to the requester is refused.
    let (code, msg) = rpc.err(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 3, "sessionId": admin, "id": ch["id"], "delegateTo": "op1"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("requester"), "unexpected message: {msg}");
    // Final step approves the change.
    let ch = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 3, "sessionId": admin, "id": ch["id"], "decision": "approve", "reason": "Final step."}),
    );
    assert_eq!(ch["lifecycleState"], "approved");
}

#[test]
fn cancel_revokes_approval_and_rollback_not_supported_is_honest() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    // Cancel revokes the approval automatically.
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    let ch = rpc.ok(
        "itsm.change.cancel",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "reason": "Business priority changed."}),
    );
    assert_eq!(ch["lifecycleState"], "cancelled");
    assert_eq!(ch["approval"]["state"], "revoked");
    // The change's own approvalState follows the instance: it must
    // read `revoked`, not still claim `approved` (verification gap).
    assert_eq!(ch["approvalState"], "revoked");
    // Cancelling a draft (no approval instance) leaves approvalState
    // `not-required`.
    let draft = rpc.ok("itsm.change.create", full_change_params(&op));
    let draft = rpc.ok(
        "itsm.change.cancel",
        json!({"sessionId": op, "id": draft["id"], "version": rpc.ver(&draft), "reason": "No longer needed."}),
    );
    assert_eq!(draft["lifecycleState"], "cancelled");
    assert_eq!(draft["approvalState"], "not-required");
    // Backout not applicable => rollbackState not-supported, and a
    // rollback attempt is refused honestly.
    let mut params = full_change_params(&op);
    params["backoutPlan"] = json!(null);
    params["backoutNotApplicable"] = json!(true);
    params["backoutNotApplicableReason"] = json!("One-way data migration with no inverse.");
    let ch2 = rpc.ok("itsm.change.create", params);
    assert_eq!(ch2["rollbackState"], "not-supported");
    let (code, msg) = rpc.err(
        "itsm.change.rollback",
        json!({"sessionId": op, "id": ch2["id"], "reason": "try", "outcome": "completed"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("not-supported"), "unexpected message: {msg}");
}

#[test]
fn execution_failure_kinds_and_rollback_flow() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    let ch = rpc.ok(
        "itsm.change.schedule",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch)}),
    );
    rpc.ok(
        "itsm.change.dryRun",
        json!({"sessionId": op, "id": ch["id"], "passed": true}),
    );
    rpc.ok(
        "itsm.change.recordBackup",
        json!({"sessionId": op, "id": ch["id"], "backupRef": "backup://x/1"}),
    );
    rpc.ok(
        "itsm.change.execute",
        json!({"sessionId": op, "id": ch["id"]}),
    );
    // A failed step without a failureKind is refused; with a typed
    // kind it lands the change in failed (never auto-closed/retried).
    let (code, _) = rpc.err(
        "itsm.change.recordExecution",
        json!({"sessionId": op, "id": ch["id"], "steps": [{"position": 2, "outcome": "failed", "detail": "device unreachable"}]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let ch = rpc.ok(
        "itsm.change.recordExecution",
        json!({"sessionId": op, "id": ch["id"], "steps": [
            {"position": 1, "outcome": "success"},
            {"position": 2, "outcome": "failed", "detail": "device unreachable", "failureKind": "connectivity"}]}),
    );
    assert_eq!(ch["lifecycleState"], "failed");
    assert_eq!(ch["executionState"], "failed");
    assert_eq!(ch["failureKind"], "connectivity");
    // Rollback runs the backout plan; outcome is recorded honestly.
    let ch = rpc.ok(
        "itsm.change.rollback",
        json!({"sessionId": op, "id": ch["id"], "reason": "Restore pre-change config.", "outcome": "completed"}),
    );
    assert_eq!(ch["rollbackState"], "completed");
    assert_eq!(ch["lifecycleState"], "failed");
    // Re-plan returns to draft with a fresh approval needed.
    let ch = rpc.ok(
        "itsm.change.transition",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch), "toState": "draft", "reason": "Re-plan with a reachable target."}),
    );
    assert_eq!(ch["lifecycleState"], "draft");
    assert_eq!(ch["approvalState"], "not-required");
    let _ = admin;
}

#[test]
fn custom_field_values_on_changes() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let admin = rpc.login_as("admin");
    rpc.ok(
        "itsm.customField.createDefinition",
        json!({"sessionId": admin, "recordType": "change", "key": "cab_ticket", "label": "CAB ticket", "fieldType": "text", "required": false}),
    );
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let ch = rpc.ok(
        "itsm.change.setCustomFieldValue",
        json!({"sessionId": op, "id": ch["id"], "key": "cab_ticket", "value": "CAB-2026-118"}),
    );
    assert_eq!(ch["customFields"]["cab_ticket"]["value"], "CAB-2026-118");
    // Unknown keys are refused.
    let (code, _) = rpc.err(
        "itsm.change.setCustomFieldValue",
        json!({"sessionId": op, "id": ch["id"], "key": "nope", "value": "x"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn comments_work_notes_and_links() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let comment = rpc.ok(
        "itsm.change.addComment",
        json!({"sessionId": op, "id": ch["id"], "body": "Waiting on CAB slot.", "visibility": "internal"}),
    );
    assert_eq!(comment["kind"], "comment");
    let note = rpc.ok(
        "itsm.change.addWorkNote",
        json!({"sessionId": op, "id": ch["id"], "body": "Internal note."}),
    );
    assert_eq!(note["visibility"], "internal");
    let acts = rpc.ok(
        "itsm.change.listActivities",
        json!({"sessionId": op, "id": ch["id"]}),
    );
    assert!(acts.as_array().unwrap().len() >= 3);
    // Add + remove a request link: the request must exist (Step 4
    // resolves the reference) and the stored link carries the
    // request's canonical id.
    let req = rpc.ok(
        "itsm.request.create",
        json!({"sessionId": op, "title": "Need a firewall rule", "description": "Allow the new service through."}),
    );
    let link = rpc.ok(
        "itsm.change.addLink",
        json!({"sessionId": op, "id": ch["id"], "targetType": "request", "targetId": req["number"], "linkType": "relates-to"}),
    );
    assert_eq!(link["targetId"], req["id"]);
    let ch = rpc.ok(
        "itsm.change.removeLink",
        json!({"sessionId": op, "id": ch["id"], "linkId": link["id"]}),
    );
    assert_eq!(ch["linkedRequestIds"], json!([]));
}

/// Drive a normal change to `executed` (approve, schedule, precheck,
/// backup, dry-run, execute, record execution). Returns the change.
fn run_change_to_executed(rpc: &mut Rpc, op: &str, appr: &str) -> Value {
    let ch = rpc.ok("itsm.change.create", full_change_params(op));
    let ch = request_and_approve(rpc, op, appr, &ch);
    let ch = rpc.ok(
        "itsm.change.schedule",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(&ch)}),
    );
    let ch = rpc.ok(
        "itsm.change.startPrecheck",
        json!({"sessionId": op, "id": ch["id"], "checks": [{"name": "target reachable", "required": true}]}),
    );
    let ch = rpc.ok(
        "itsm.change.completePrecheck",
        json!({"sessionId": op, "id": ch["id"], "results": [{"name": "target reachable", "result": "passed", "evidence": "ping ok"}]}),
    );
    let ch = rpc.ok(
        "itsm.change.recordBackup",
        json!({"sessionId": op, "id": ch["id"], "backupRef": "backup://firewall-core-01/2026-12-01-001"}),
    );
    let ch = rpc.ok(
        "itsm.change.dryRun",
        json!({"sessionId": op, "id": ch["id"], "passed": true, "diff": "2 rules added, 1 removed"}),
    );
    let ch = rpc.ok(
        "itsm.change.execute",
        json!({"sessionId": op, "id": ch["id"]}),
    );
    let ch = rpc.ok(
        "itsm.change.recordExecution",
        json!({"sessionId": op, "id": ch["id"], "steps": [
            {"position": 1, "outcome": "success", "detail": "backup stored"},
            {"position": 2, "outcome": "success", "detail": "rules applied"}
        ]}),
    );
    assert_eq!(ch["lifecycleState"], "executed");
    ch
}

/// Create an incident and move it to `in-progress` (the state from
/// which pending and resolve are legal).
fn incident_in_progress(rpc: &mut Rpc, op: &str) -> Value {
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Core link flapping", "description": "Uplink drops every few minutes.", "category": "network.link-down", "impact": 2, "urgency": 2}),
    );
    let inc = rpc.ok(
        "itsm.incident.transition",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "toState": "triaged", "assigneeId": "op1"}),
    );
    let inc = rpc.ok(
        "itsm.incident.transition",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "toState": "in-progress"}),
    );
    assert_eq!(inc["lifecycleState"], "in-progress");
    inc
}

#[test]
fn change_attachments_listed() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, ro) = rpc.users();
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    // Empty before any attachment.
    let list = rpc.ok(
        "itsm.change.listAttachments",
        json!({"sessionId": op, "number": ch["number"]}),
    );
    assert_eq!(list.as_array().unwrap().len(), 0);
    let att = rpc.ok(
        "itsm.change.addAttachment",
        json!({"sessionId": op, "id": ch["id"],
            "fileName": "firewall-before.txt", "sizeBytes": 1234,
            "contentHash": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "externalRef": "s3://ops-backups/firewall-before.txt"}),
    );
    assert_eq!(att["fileName"], "firewall-before.txt");
    let list = rpc.ok(
        "itsm.change.listAttachments",
        json!({"sessionId": op, "id": ch["id"]}),
    );
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["fileName"], "firewall-before.txt");
    assert_eq!(list[0]["changeNumber"], "CHG-000001");
    assert_eq!(
        list[0]["externalRef"],
        "s3://ops-backups/firewall-before.txt"
    );
    // Read-Only holds itsm.change:read, so listing is allowed.
    let list = rpc.ok(
        "itsm.change.listAttachments",
        json!({"sessionId": ro, "id": ch["id"]}),
    );
    assert_eq!(list.as_array().unwrap().len(), 1);
    // Unknown change is refused.
    let (code, _) = rpc.err(
        "itsm.change.listAttachments",
        json!({"sessionId": op, "number": "CHG-999999"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn incident_resolve_fixed_by_change_links_change() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    let inc = incident_in_progress(&mut rpc, &op);
    // No change linked: refused, naming the requirement.
    let (code, msg) = rpc.err(
        "itsm.incident.resolve",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "resolutionCode": "fixed-by-change", "resolutionNotes": "Fixed by the firewall change."}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("requires a linked change record"),
        "unexpected message: {msg}"
    );
    // Unknown change: refused.
    let (code, _) = rpc.err(
        "itsm.incident.resolve",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "resolutionCode": "fixed-by-change", "resolutionNotes": "Fixed.", "changeNumber": "CHG-999999"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // A draft change has not run yet: it cannot have fixed anything.
    let draft = rpc.ok("itsm.change.create", full_change_params(&op));
    let (code, msg) = rpc.err(
        "itsm.incident.resolve",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "resolutionCode": "fixed-by-change", "resolutionNotes": "Fixed.", "changeNumber": draft["number"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("only an executed, verified or closed change"),
        "unexpected message: {msg}"
    );
    // Cancel the draft so its window/CI no longer conflicts with the
    // real fixing change below.
    let draft = rpc.ok(
        "itsm.change.cancel",
        json!({"sessionId": op, "id": draft["id"], "version": rpc.ver(&draft), "reason": "Not the fixing change."}),
    );
    assert_eq!(draft["lifecycleState"], "cancelled");
    // An executed change resolves the incident and records the link.
    let ch = run_change_to_executed(&mut rpc, &op, &appr);
    let inc = rpc.ok(
        "itsm.incident.resolve",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "resolutionCode": "fixed-by-change", "resolutionNotes": "Fixed by the firewall change.", "changeNumber": ch["number"]}),
    );
    assert_eq!(inc["lifecycleState"], "resolved");
    assert_eq!(inc["resolutionCode"], "fixed-by-change");
    // The change now links back to the incident (fixed-by-change).
    let ch = rpc.get_change(&op, ch["id"].as_str().unwrap());
    let links = ch["links"].as_array().unwrap();
    assert!(
        links
            .iter()
            .any(|l| l["linkType"] == "fixed-by-change" && l["targetId"] == inc["id"]),
        "links: {links:?}"
    );
    assert!(ch["linkedIncidentIds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| *i == inc["id"]));
}

#[test]
fn incident_pending_awaiting_change_links_change() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let inc = incident_in_progress(&mut rpc, &op);
    // No change linked: refused.
    let (code, msg) = rpc.err(
        "itsm.incident.transition",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "toState": "pending", "pendingReason": "awaiting-change"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("requires a linked change record"),
        "unexpected message: {msg}"
    );
    // Unknown change: refused.
    let (code, _) = rpc.err(
        "itsm.incident.transition",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "toState": "pending", "pendingReason": "awaiting-change", "changeNumber": "CHG-999999"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // A live change can be awaited; the link is recorded on the change.
    let ch = rpc.ok("itsm.change.create", full_change_params(&op));
    let inc = rpc.ok(
        "itsm.incident.transition",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "toState": "pending", "pendingReason": "awaiting-change", "changeNumber": ch["number"]}),
    );
    assert_eq!(inc["lifecycleState"], "pending");
    assert_eq!(inc["pendingReason"], "awaiting-change");
    let ch = rpc.get_change(&op, ch["id"].as_str().unwrap());
    let links = ch["links"].as_array().unwrap();
    assert!(
        links
            .iter()
            .any(|l| l["linkType"] == "relates-to" && l["targetId"] == inc["id"]),
        "links: {links:?}"
    );
    // A terminal change cannot be awaited.
    let inc2 = incident_in_progress(&mut rpc, &op);
    let dead = rpc.ok("itsm.change.create", full_change_params(&op));
    let dead = rpc.ok(
        "itsm.change.cancel",
        json!({"sessionId": op, "id": dead["id"], "version": rpc.ver(&dead), "reason": "Superseded."}),
    );
    assert_eq!(dead["lifecycleState"], "cancelled");
    let (code, msg) = rpc.err(
        "itsm.incident.transition",
        json!({"sessionId": op, "id": inc2["id"], "version": rpc.ver(&inc2), "toState": "pending", "pendingReason": "awaiting-change", "changeNumber": dead["number"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("terminal"), "unexpected message: {msg}");
}
