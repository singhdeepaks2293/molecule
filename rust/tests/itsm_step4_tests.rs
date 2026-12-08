//! Integration tests for ITSM Step 4 (problems, service requests,
//! CMDB, service catalog, SLA, knowledge) over the real stdio NDJSON
//! JSON-RPC transport. Each test spawns a fresh engine binary with its
//! own temporary data directory. Users: admin (Admin), op1 (Network
//! Engineer-Operator), appr1 (Approver), ro1 (Read-Only).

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
            std::env::temp_dir().join(format!("molecule-step4-test-{}-{}", std::process::id(), n));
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

    fn ver(&self, v: &Value) -> i64 {
        v["version"].as_i64().unwrap()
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

fn make_incident(rpc: &mut Rpc, op: &str, title: &str) -> Value {
    rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": title, "description": "Uplink drops every few minutes.", "category": "network.link-down", "impact": 2, "urgency": 2}),
    )
}

fn make_problem_from_incidents(rpc: &mut Rpc, op: &str, incidents: &[Value]) -> Value {
    let ids: Vec<Value> = incidents.iter().map(|i| i["id"].clone()).collect();
    rpc.ok(
        "itsm.problem.createFromIncidents",
        json!({"sessionId": op, "title": "Core link flapping recurs", "description": "Repeated uplink drops.", "ownerId": "op1", "incidentIds": ids}),
    )
}

/// Drive a problem to `known-error`: investigating -> root cause ->
/// known error. Returns the problem.
fn drive_problem_to_known_error(rpc: &mut Rpc, op: &str, prb: &Value) -> Value {
    let prb = rpc.ok(
        "itsm.problem.transition",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(prb), "toState": "investigating"}),
    );
    // recordRootCause moves the problem to root-cause-identified
    // itself; no separate transition is needed (or legal).
    let prb = rpc.ok(
        "itsm.problem.recordRootCause",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "causeCategory": "hardware", "rootCause": "Failing SFP on the core uplink."}),
    );
    assert_eq!(prb["lifecycleState"], "root-cause-identified");
    rpc.ok(
        "itsm.problem.markKnownError",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "workaround": "Move traffic to the redundant uplink until the SFP is replaced."}),
    )
}

// ---------------------------------------------------------------------------
// Problems
// ---------------------------------------------------------------------------

#[test]
fn problem_full_lifecycle() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    let inc = make_incident(&mut rpc, &op, "Core link flapping");
    let prb = make_problem_from_incidents(&mut rpc, &op, &[inc]);
    assert_eq!(prb["number"], "PRB-000001");
    assert_eq!(prb["lifecycleState"], "new");
    // Illegal jump: new -> resolved is refused.
    let (code, _) = rpc.err(
        "itsm.problem.transition",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "toState": "resolved"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let prb = drive_problem_to_known_error(&mut rpc, &op, &prb);
    assert_eq!(prb["lifecycleState"], "known-error");
    assert_eq!(prb["knownError"], true);
    // Resolve requires a code, notes, and a verifier who is not the
    // resolver (SoD: resolver is op1, verifier appr1).
    let (code, msg) = rpc.err(
        "itsm.problem.resolve",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "resolutionCode": "known-error", "resolutionNotes": "SFP replaced; link stable for 24h.", "verifiedBy": "op1"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("verifier"), "unexpected message: {msg}");
    let prb = rpc.ok(
        "itsm.problem.resolve",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "resolutionCode": "known-error", "resolutionNotes": "SFP replaced; link stable for 24h.", "verifiedBy": "appr1"}),
    );
    assert_eq!(prb["lifecycleState"], "resolved");
    assert_eq!(prb["resolutionCode"], "known-error");
    let _ = appr;
    let prb = rpc.ok(
        "itsm.problem.close",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "reason": "Verified stable; closing."}),
    );
    assert_eq!(prb["lifecycleState"], "closed");
    // Reopen returns to investigating and bumps the count.
    let prb = rpc.ok(
        "itsm.problem.reopen",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "reason": "Link flapped again."}),
    );
    assert_eq!(prb["lifecycleState"], "investigating");
    assert_eq!(prb["reopenCount"], 1);
    let acts = rpc.ok(
        "itsm.problem.listActivities",
        json!({"sessionId": op, "id": prb["id"]}),
    );
    assert!(acts.as_array().unwrap().len() >= 6);
}

#[test]
fn problem_investigation_gates() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    // Manual problem: no owner, no linked incident.
    let prb = rpc.ok(
        "itsm.problem.create",
        json!({"sessionId": op, "title": "Intermittent DNS failures", "description": "DNS lookups time out at random."}),
    );
    // No owner: investigation refused.
    let (code, msg) = rpc.err(
        "itsm.problem.transition",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "toState": "investigating"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("owner"), "unexpected message: {msg}");
    let prb = rpc.ok(
        "itsm.problem.assign",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "ownerId": "op1"}),
    );
    // Owner set but no linked incident and no proactive trigger:
    // still refused.
    let (code, msg) = rpc.err(
        "itsm.problem.transition",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "toState": "investigating"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("linked incident"), "unexpected message: {msg}");
    // A documented proactive trigger is the other legal gate.
    let prb = rpc.ok(
        "itsm.problem.transition",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "toState": "investigating", "proactiveTrigger": true}),
    );
    assert_eq!(prb["lifecycleState"], "investigating");
    // Root cause cannot be identified without a root-cause statement.
    let (code, _) = rpc.err(
        "itsm.problem.transition",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "toState": "root-cause-identified"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn problem_known_error_feeds_knowledge() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let inc = make_incident(&mut rpc, &op, "Core link flapping");
    let prb = make_problem_from_incidents(&mut rpc, &op, &[inc]);
    let prb = drive_problem_to_known_error(&mut rpc, &op, &prb);
    let kb = rpc.ok(
        "itsm.problem.createKnowledgeDraft",
        json!({"sessionId": op, "id": prb["id"]}),
    );
    assert_eq!(kb["state"], "draft");
    assert_eq!(kb["currentVersion"], 1);
    assert!(kb["number"].as_str().unwrap().starts_with("KB-"));
    // The draft is linked to the problem and pre-filled from the
    // root cause + workaround; nothing auto-publishes.
    let links = kb["links"].as_array().unwrap();
    assert!(
        links
            .iter()
            .any(|l| l["targetType"] == "problem" && l["targetId"] == prb["id"]),
        "draft is not linked to the problem: {links:?}"
    );
    assert!(
        kb["revision"]["body"]
            .as_str()
            .unwrap()
            .contains("Failing SFP"),
        "draft body is not pre-filled from the root cause"
    );
}

#[test]
fn problem_recurrence_counts_linked_incidents() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let inc1 = make_incident(&mut rpc, &op, "Core link flapping (1)");
    let inc2 = make_incident(&mut rpc, &op, "Core link flapping (2)");
    let prb = make_problem_from_incidents(&mut rpc, &op, &[inc1.clone(), inc2.clone()]);
    let rec = rpc.ok(
        "itsm.problem.recurrence",
        json!({"sessionId": op, "id": prb["id"]}),
    );
    assert_eq!(rec["incidentCount"], 2);
    let numbers: Vec<&str> = rec["incidents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["number"].as_str().unwrap())
        .collect();
    assert!(numbers.contains(&inc1["number"].as_str().unwrap()));
    assert!(numbers.contains(&inc2["number"].as_str().unwrap()));
    // Unlink one incident: the count drops.
    let prb = rpc.ok(
        "itsm.problem.unlinkIncident",
        json!({"sessionId": op, "id": prb["id"], "version": rpc.ver(&prb), "incidentId": inc2["id"]}),
    );
    let rec = rpc.ok(
        "itsm.problem.recurrence",
        json!({"sessionId": op, "id": prb["id"]}),
    );
    assert_eq!(rec["incidentCount"], 1);
    // The incident's own link is kept in sync.
    let inc2 = rpc.ok(
        "itsm.incident.get",
        json!({"sessionId": op, "id": inc2["id"]}),
    );
    assert_eq!(inc2["linkedProblemId"], Value::Null);
}

// ---------------------------------------------------------------------------
// Service requests + catalog
// ---------------------------------------------------------------------------

#[test]
fn catalog_seed_and_order_fulfilment() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    // The 10 seeded network catalog items (domain model §3.3).
    let items = rpc.ok("itsm.catalog.list", json!({"sessionId": op}));
    let items = items.as_array().unwrap();
    assert_eq!(items.len(), 10);
    assert!(items.iter().any(|i| i["id"] == "cat-vlan"));
    let cats = rpc.ok("itsm.catalog.listCategories", json!({"sessionId": op}));
    assert!(cats
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["category"] == "network"));
    // Order a VLAN: answers are validated against the item's form.
    let (code, msg) = rpc.err(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-vlan", "requestedFields": {"vlan_id": 5000, "vlan_name": "test", "sites": "sw-01"}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("vlan_id"), "unexpected message: {msg}");
    let req = rpc.ok(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-vlan", "requestedFields": {"vlan_id": 100, "vlan_name": "test-vlan", "sites": "sw-01"}}),
    );
    assert_eq!(req["number"], "REQ-000001");
    assert_eq!(req["lifecycleState"], "submitted");
    assert_eq!(req["catalogItemId"], "cat-vlan");
    // Fulfilment is refused while tasks are unfinished.
    let req = rpc.ok(
        "itsm.request.triage",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req)}),
    );
    assert_eq!(req["lifecycleState"], "triaged");
    let req = rpc.ok(
        "itsm.request.startFulfilment",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req)}),
    );
    assert_eq!(req["lifecycleState"], "in-fulfilment");
    let tasks = req["fulfilmentTasks"].as_array().unwrap().to_vec();
    assert_eq!(tasks.len(), 3);
    let (code, _) = rpc.err(
        "itsm.request.fulfil",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req), "fulfilmentEvidence": "done"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Complete the seeded tasks (in order), each with evidence.
    let mut req = req;
    for task in tasks {
        req = rpc.ok(
            "itsm.request.updateTask",
            json!({"sessionId": op, "id": req["id"], "taskId": task["id"], "state": "done", "evidence": "verified on sw-01"}),
        );
    }
    let req = rpc.ok(
        "itsm.request.fulfil",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req), "fulfilmentEvidence": "VLAN 100 created on sw-01 and verified present."}),
    );
    assert_eq!(req["lifecycleState"], "fulfilled");
    let req = rpc.ok(
        "itsm.request.close",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req), "reason": "Requester confirmed the VLAN works."}),
    );
    assert_eq!(req["lifecycleState"], "closed");
}

#[test]
fn request_approval_sod_delegation_and_quorum() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    rpc.create_user(&admin, "appr2", json!(["Approver"]));
    let appr2 = rpc.login_as("appr2");
    // The seeded firewall-rule item requires approval (single step,
    // deciders: role Approver).
    let req = rpc.ok(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-firewall-rule", "requestedFields": {"source": "10.0.0.0/24", "destination": "10.1.0.5", "service": "443", "action": "allow", "justification": "New service needs inbound 443."}}),
    );
    let req = rpc.ok(
        "itsm.request.triage",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req)}),
    );
    let req = rpc.ok(
        "itsm.request.requestApproval",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req)}),
    );
    assert_eq!(req["lifecycleState"], "awaiting-approval");
    let approval = rpc.ok(
        "itsm.approval.get",
        json!({"sessionId": appr, "id": req["approvalInstanceId"]}),
    );
    assert_eq!(approval["state"], "pending");
    // SoD: the requester can never approve their own record. The
    // built-in roles cannot express that (Approver cannot create
    // requests), so prove it with a custom role holding both
    // request-write and approval-decide.
    rpc.ok(
        "roles.create",
        json!({"sessionId": admin, "name": "RequesterApprover", "description": "Test role: requester who can also decide.", "permissions": ["itsm.request:read", "itsm.request:write", "itsm.approval:decide"]}),
    );
    rpc.create_user(&admin, "both1", json!(["RequesterApprover"]));
    let both1 = rpc.login_as("both1");
    rpc.ok(
        "itsm.catalog.create",
        json!({"sessionId": admin, "id": "cat-sod-test", "name": "SoD test item", "category": "network", "approvalRequired": true, "policy": {"type": "single", "steps": [{"deciders": {"users": ["both1"]}}]}, "visibleToRoles": ["RequesterApprover"]}),
    );
    let own = rpc.ok(
        "itsm.catalog.order",
        json!({"sessionId": both1, "catalogItemId": "cat-sod-test"}),
    );
    let own = rpc.ok(
        "itsm.request.triage",
        json!({"sessionId": both1, "id": own["id"], "version": rpc.ver(&own)}),
    );
    let own = rpc.ok(
        "itsm.request.requestApproval",
        json!({"sessionId": both1, "id": own["id"], "version": rpc.ver(&own)}),
    );
    let own_approval = own["approvalInstanceId"].clone();
    let (code, msg) = rpc.err(
        "itsm.request.decideApproval",
        json!({"expectedVersion": 1, "sessionId": both1, "approvalId": own_approval, "decision": "approve", "reason": "Looks fine."}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    assert!(msg.contains("requester"), "unexpected message: {msg}");
    // Delegation records the delegation and decides nothing.
    let delegated = rpc.ok(
        "itsm.approval.decide",
        json!({"expectedVersion": 1, "sessionId": appr, "approvalId": approval["id"], "delegateTo": "appr2"}),
    );
    assert_eq!(delegated["state"], "pending");
    let req = rpc.ok(
        "itsm.request.get",
        json!({"sessionId": op, "id": req["id"]}),
    );
    assert_eq!(req["lifecycleState"], "awaiting-approval");
    // The delegate approves; the request moves to approved.
    let decided = rpc.ok(
        "itsm.request.decideApproval",
        json!({"expectedVersion": 2, "sessionId": appr2, "approvalId": approval["id"], "decision": "approve", "reason": "Rule reviewed; scope is correct."}),
    );
    assert_eq!(decided["state"], "approved");
    let req = rpc.ok(
        "itsm.request.get",
        json!({"sessionId": op, "id": req["id"]}),
    );
    assert_eq!(req["lifecycleState"], "approved");
    // Quorum: 2 steps, threshold 1 — one approval is enough.
    let req2 = rpc.ok(
        "itsm.request.create",
        json!({"sessionId": op, "title": "Uncatalogued network change", "description": "One-off request with no catalog item."}),
    );
    let req2 = rpc.ok(
        "itsm.request.triage",
        json!({"sessionId": op, "id": req2["id"], "version": rpc.ver(&req2), "uncatalogued": "One-off request with no catalog item; triage accepts it explicitly."}),
    );
    let req2 = rpc.ok(
        "itsm.request.requestApproval",
        json!({"sessionId": op, "id": req2["id"], "version": rpc.ver(&req2), "policy": {"type": "quorum", "quorumThreshold": 1, "steps": [{"deciders": {"users": ["appr1"]}}, {"deciders": {"users": ["appr2"]}}]}}),
    );
    let approval2 = rpc.ok(
        "itsm.approval.get",
        json!({"sessionId": appr, "id": req2["approvalInstanceId"]}),
    );
    assert_eq!(approval2["state"], "pending");
    let decided2 = rpc.ok(
        "itsm.request.decideApproval",
        json!({"expectedVersion": 1, "sessionId": appr2, "approvalId": approval2["id"], "decision": "approve", "reason": "Quorum met by one of two.", "stepIndex": 1}),
    );
    assert_eq!(decided2["state"], "approved");
}

#[test]
fn generic_delegation_slot_revalidated_in_eligibility_and_decide() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    rpc.create_user(&admin, "appr2", json!(["Approver"]));
    rpc.create_user(&admin, "appr3", json!(["Approver"]));
    rpc.create_user(&admin, "appr4", json!(["Approver"]));
    let appr2 = rpc.login_as("appr2");
    let appr3 = rpc.login_as("appr3");
    let appr4 = rpc.login_as("appr4");

    let make_approval = |rpc: &mut Rpc, policy: Value| -> Value {
        let req = rpc.ok(
            "itsm.request.create",
            json!({"sessionId": op, "title": "Delegation slot check", "description": "Slot revalidation."}),
        );
        let req = rpc.ok(
            "itsm.request.triage",
            json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req), "uncatalogued": "Slot revalidation check."}),
        );
        let req = rpc.ok(
            "itsm.request.requestApproval",
            json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req), "policy": policy}),
        );
        req["approvalInstanceId"].clone()
    };

    // Quorum of 2: appr1 delegates step 0 to appr3; appr3's decision
    // consumes appr1's slot (delegatedFrom recorded), so appr1 can
    // no longer decide that slot — one decision per slot.
    let approval_id = make_approval(&mut rpc, json!({"type": "quorum", "quorumThreshold": 2, "steps": [{"deciders": {"users": ["appr1"]}}, {"deciders": {"users": ["appr2"]}}]}));
    rpc.ok(
        "itsm.approval.decide",
        json!({"expectedVersion": 1, "sessionId": appr, "approvalId": approval_id, "delegateTo": "appr3"}),
    );
    let seen = rpc.ok("itsm.approval.get", json!({"sessionId": appr3, "id": approval_id}));
    assert_eq!(seen["eligible"], true);
    assert_eq!(seen["eligibleStepIndex"], 0);
    let decided = rpc.ok(
        "itsm.approval.decide",
        json!({"expectedVersion": 2, "sessionId": appr3, "approvalId": approval_id, "decision": "approve", "reason": "Deciding the delegated slot.", "stepIndex": 0}),
    );
    assert_eq!(decided["state"], "pending");
    assert_eq!(decided["decisions"][0]["decider"], "appr3");
    assert_eq!(decided["decisions"][0]["delegatedFrom"], "appr1");
    let seen = rpc.ok("itsm.approval.get", json!({"sessionId": appr, "id": approval_id}));
    assert_eq!(seen["eligible"], false, "delegator slot already spent by delegate");
    let (code, msg) = rpc.err(
        "itsm.approval.decide",
        json!({"expectedVersion": 3, "sessionId": appr, "approvalId": approval_id, "decision": "approve", "reason": "Second decision on one slot.", "stepIndex": 0}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("slot"), "unexpected message: {msg}");
    let decided = rpc.ok(
        "itsm.approval.decide",
        json!({"expectedVersion": 3, "sessionId": appr2, "approvalId": approval_id, "decision": "approve", "reason": "Second slot.", "stepIndex": 1}),
    );
    assert_eq!(decided["state"], "approved");

    // Onward delegation preserves the original slot; when the
    // delegator then loses the decide permission, the slot no
    // longer validates — eligibility and decide both refuse.
    let approval_id = make_approval(&mut rpc, json!({"type": "single", "steps": [{"deciders": {"users": ["appr1"]}}]}));
    rpc.ok(
        "itsm.approval.decide",
        json!({"expectedVersion": 1, "sessionId": appr, "approvalId": approval_id, "delegateTo": "appr3"}),
    );
    let handed = rpc.ok(
        "itsm.approval.decide",
        json!({"expectedVersion": 2, "sessionId": appr3, "approvalId": approval_id, "delegateTo": "appr4"}),
    );
    let delegations = handed["delegations"].as_array().unwrap();
    assert_eq!(delegations[1]["from"], "appr1", "onward delegation keeps the original slot");
    assert_eq!(delegations[1]["delegatedBy"], "appr3");
    rpc.ok(
        "users.update",
        json!({"sessionId": admin, "username": "appr1", "roles": ["Read-Only"]}),
    );
    let seen = rpc.ok("itsm.approval.get", json!({"sessionId": appr4, "id": approval_id}));
    assert_eq!(seen["eligible"], false, "stale delegation confers no eligibility");
    let (code, msg) = rpc.err(
        "itsm.approval.decide",
        json!({"expectedVersion": 3, "sessionId": appr4, "approvalId": approval_id, "decision": "approve", "reason": "Stale slot must not decide."}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    assert!(msg.contains("not an eligible decider"), "unexpected message: {msg}");
}

#[test]
fn request_to_change_spawns_controlled_change() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    // A merely-submitted request cannot spawn a change.
    let req = rpc.ok(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-vlan", "requestedFields": {"vlan_id": 200, "vlan_name": "change-vlan", "sites": "sw-01"}}),
    );
    let (code, _) = rpc.err(
        "itsm.request.createChange",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req), "changeType": "normal", "riskLevel": "medium"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let req = rpc.ok(
        "itsm.request.triage",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req)}),
    );
    let req = rpc.ok(
        "itsm.request.startFulfilment",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req)}),
    );
    assert_eq!(req["lifecycleState"], "in-fulfilment");
    let ch = rpc.ok(
        "itsm.request.createChange",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req), "changeType": "normal", "riskLevel": "medium"}),
    );
    // The change came through the normal change-create path: origin
    // 'request', linked both ways, and NOT pre-approved.
    assert_eq!(ch["origin"], "request");
    assert_eq!(ch["linkedRequestIds"], json!([req["id"]]));
    assert_ne!(ch["approvalState"], "approved");
    let req = rpc.ok(
        "itsm.request.get",
        json!({"sessionId": op, "id": req["id"]}),
    );
    assert_eq!(req["linkedChangeId"], ch["id"]);
    // Change gate: a second spawn must not replace the linked
    // change, and the version is required/enforced.
    let (code, _) = rpc.err(
        "itsm.request.createChange",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req), "changeType": "normal", "riskLevel": "medium"}),
    );
    assert_eq!(code, "CONFLICT");
    let (code, _) = rpc.err(
        "itsm.request.createChange",
        json!({"sessionId": op, "id": req["id"], "changeType": "normal", "riskLevel": "medium"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn catalog_secret_reference_field_stores_name_only() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "device-admin-password", "kind": "generic", "reference": "catalog test", "value": "test-only-value"}),
    );
    rpc.ok(
        "itsm.catalog.create",
        json!({"sessionId": admin, "id": "cat-secret-ref", "name": "Secret ref item", "category": "access", "approvalRequired": false, "formFields": [{"key": "credential_ref", "label": "Credential reference", "type": "secret-reference", "required": true}]}),
    );
    let req = rpc.ok(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-secret-ref", "requestedFields": {"credential_ref": "device-admin-password"}}),
    );
    assert_eq!(req["requestedFields"]["credential_ref"], "device-admin-password");
    // A syntactically valid but non-existent reference is refused:
    // picker validation is engine-enforced, not name-shape only.
    let (code, msg) = rpc.err(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-secret-ref", "requestedFields": {"credential_ref": "invented-secret-name"}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("existing active secret"), "unexpected: {msg}");
    // A secret-looking value with spaces/punctuation is refused and
    // never echoed as a stored answer.
    let (code, msg) = rpc.err(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-secret-ref", "requestedFields": {"credential_ref": "not a reference!"}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("never a secret value"), "unexpected: {msg}");
}

#[test]
fn catalog_version_active_edit_fields_and_pinned_schema() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let item = rpc.ok(
        "itsm.catalog.create",
        json!({"sessionId": admin, "id": "cat-p0", "name": "P0 item", "description": "Before", "category": "network", "subcategory": "old-sub", "ownerGroup": "old-owner", "supportGroup": "old-support", "approvalRequired": false, "fulfilmentType": "manual", "expectedDurationMinutes": 10, "fulfilmentGroup": "old-fulfil", "cost": 1, "costCurrency": "EUR", "slaPolicyId": "sla-request-standard", "formFields": [{"key": "old_field", "label": "Old", "type": "text", "required": true}]}),
    );
    assert_eq!(item["version"], 1);
    assert_eq!(item["active"], true);
    // expectedVersion is mandatory and enforced.
    let (code, _) = rpc.err(
        "itsm.catalog.update",
        json!({"sessionId": admin, "id": "cat-p0", "name": "No version"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let (code, _) = rpc.err(
        "itsm.catalog.update",
        json!({"sessionId": admin, "id": "cat-p0", "expectedVersion": 99, "name": "Stale"}),
    );
    assert_eq!(code, "CONFLICT");
    // Every edit field applies to the new version, including clears.
    let item = rpc.ok(
        "itsm.catalog.update",
        json!({"sessionId": admin, "id": "cat-p0", "expectedVersion": 1, "name": "P0 item v2", "description": "After", "category": "access", "subcategory": null, "ownerGroup": "new-owner", "supportGroup": "new-support", "approvalRequired": true, "fulfilmentType": "automated", "expectedDurationMinutes": 45, "fulfilmentGroup": "new-fulfil", "cost": 12.5, "costCurrency": "USD", "slaPolicyId": null, "formFields": [{"key": "new_field", "label": "New", "type": "text", "required": true}]}),
    );
    assert_eq!(item["version"], 2);
    assert_eq!(item["name"], "P0 item v2");
    assert_eq!(item["category"], "access");
    assert_eq!(item["subcategory"], Value::Null);
    assert_eq!(item["ownerGroup"], "new-owner");
    assert_eq!(item["supportGroup"], "new-support");
    assert_eq!(item["approvalRequired"], true);
    assert_eq!(item["approvalPolicy"]["steps"][0]["deciders"]["roles"][0], "Approver");
    assert_eq!(item["fulfilmentType"], "automated");
    assert_eq!(item["expectedDurationMinutes"], 45);
    assert_eq!(item["fulfilmentGroup"], "new-fulfil");
    assert_eq!(item["cost"], 12.5);
    assert_eq!(item["costCurrency"], "USD");
    assert_eq!(item["slaPolicyId"], Value::Null);
    assert_eq!(item["formFields"][0]["key"], "new_field");
    // Pinned schema: v1 is still readable exactly, invalid versions
    // do not silently become latest, and ordering stale v1 conflicts.
    let pinned = rpc.ok(
        "itsm.catalog.get",
        json!({"sessionId": op, "id": "cat-p0", "version": 1}),
    );
    assert_eq!(pinned["category"], "network");
    assert_eq!(pinned["formFields"][0]["key"], "old_field");
    let (code, _) = rpc.err(
        "itsm.catalog.get",
        json!({"sessionId": op, "id": "cat-p0", "version": "1"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let (code, msg) = rpc.err(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-p0", "catalogItemVersion": 1, "requestedFields": {"old_field": "x"}}),
    );
    assert_eq!(code, "CONFLICT");
    assert!(msg.contains("superseded"), "unexpected: {msg}");
    let req = rpc.ok(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-p0", "catalogItemVersion": 2, "requestedFields": {"new_field": "x"}}),
    );
    assert_eq!(req["catalogItemVersion"], 2);
    // Deactivate latest: old active versions must not resurface.
    let item = rpc.ok(
        "itsm.catalog.deactivate",
        json!({"sessionId": admin, "id": "cat-p0", "expectedVersion": 2}),
    );
    assert_eq!(item["active"], false);
    let items = rpc.ok("itsm.catalog.list", json!({"sessionId": op}));
    assert!(!items.as_array().unwrap().iter().any(|i| i["id"] == "cat-p0"));
    let items = rpc.ok(
        "itsm.catalog.list",
        json!({"sessionId": op, "includeInactive": true}),
    );
    let listed = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == "cat-p0")
        .unwrap();
    assert_eq!(listed["version"], 2);
    assert_eq!(listed["active"], false);
    // Editing inactive stays inactive; explicit activate reverses it.
    let item = rpc.ok(
        "itsm.catalog.update",
        json!({"sessionId": admin, "id": "cat-p0", "expectedVersion": 2, "ownerGroup": null}),
    );
    assert_eq!(item["version"], 3);
    assert_eq!(item["active"], false);
    assert_eq!(item["ownerGroup"], Value::Null);
    let (code, _) = rpc.err(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-p0", "catalogItemVersion": 3, "requestedFields": {"new_field": "x"}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let item = rpc.ok(
        "itsm.catalog.activate",
        json!({"sessionId": admin, "id": "cat-p0", "expectedVersion": 3}),
    );
    assert_eq!(item["active"], true);
}

// ---------------------------------------------------------------------------
// CMDB
// ---------------------------------------------------------------------------

fn make_ci(rpc: &mut Rpc, op: &str, class: &str, name: &str, attrs: Value) -> Value {
    rpc.ok(
        "itsm.cmdb.createCi",
        json!({"sessionId": op, "ciClass": class, "name": name, "ownerId": "op1", "attributes": attrs}),
    )
}

#[test]
fn cmdb_ci_lifecycle_relationships_topology() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    // The seeded class tree (D-04 five roots + children).
    let classes = rpc.ok("itsm.cmdb.listClasses", json!({"sessionId": op}));
    let classes = classes.as_array().unwrap();
    assert!(classes.len() >= 24);
    assert!(classes.iter().any(|c| c["className"] == "switch"));
    // A custom class under device works; an abstract class cannot be
    // instantiated.
    let (code, _) = rpc.err(
        "itsm.cmdb.createCi",
        json!({"sessionId": op, "ciClass": "hardware", "name": "abstract hardware"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    rpc.ok(
        "itsm.cmdb.createClass",
        json!({"sessionId": _admin, "className": "load-balancer", "displayName": "Load balancer", "parentClass": "device", "description": "Load balancer.", "attributes": [{"key": "vip", "label": "VIP", "type": "ip-address", "required": false}]}),
    );
    let sw = make_ci(
        &mut rpc,
        &op,
        "switch",
        "sw-core-01",
        json!({"managementIp": "10.0.0.1", "portCount": 48}),
    );
    assert_eq!(sw["number"], "CI-000001");
    assert_eq!(sw["lifecycleState"], "proposed");
    assert_eq!(sw["status"], "unknown");
    let rt = make_ci(
        &mut rpc,
        &op,
        "router",
        "rt-core-01",
        json!({"managementIp": "10.0.0.2"}),
    );
    assert_eq!(rt["number"], "CI-000002");
    // Hard duplicates are refused at create: same serial + class.
    let _dup_seed = rpc.ok(
        "itsm.cmdb.createCi",
        json!({"sessionId": op, "ciClass": "switch", "name": "sw-dup-seed", "ownerId": "op1", "serialNumber": "SN-1", "attributes": {"managementIp": "10.0.0.9"}}),
    );
    let (code, msg) = rpc.err(
        "itsm.cmdb.createCi",
        json!({"sessionId": op, "ciClass": "switch", "name": "sw-core-02", "ownerId": "op1", "serialNumber": "SN-1", "attributes": {"managementIp": "10.0.0.3"}}),
    );
    assert_eq!(code, "CONFLICT");
    assert!(msg.contains("serial"), "unexpected message: {msg}");
    // Relationship: router depends-on switch. A cycle is refused.
    let rel = rpc.ok(
        "itsm.cmdb.addRelationship",
        json!({"sessionId": op, "fromCiId": rt["id"], "toCiId": sw["id"], "type": "depends-on"}),
    );
    assert_eq!(rel["type"], "depends-on");
    let (code, msg) = rpc.err(
        "itsm.cmdb.addRelationship",
        json!({"sessionId": op, "fromCiId": sw["id"], "toCiId": rt["id"], "type": "depends-on"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("cycle"), "unexpected message: {msg}");
    // Topology from the switch reaches the router; blast radius from
    // the switch lists the router as a downstream dependent.
    let topo = rpc.ok(
        "itsm.cmdb.topology",
        json!({"sessionId": op, "ciId": sw["id"], "direction": "both", "depth": 3}),
    );
    assert_eq!(topo["partial"], false);
    let nodes: Vec<&str> = topo["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["number"].as_str().unwrap())
        .collect();
    assert!(nodes.contains(&"CI-000002"));
    let blast = rpc.ok(
        "itsm.cmdb.blastRadius",
        json!({"sessionId": op, "ciId": sw["id"]}),
    );
    assert_eq!(blast["partial"], false);
    assert_eq!(blast["affectedCount"], 1);
    assert_eq!(blast["affected"][0]["number"], "CI-000002");
    // Lifecycle: proposed -> active (owner already set), active ->
    // maintenance (reason required), maintenance -> active (status
    // re-confirmed).
    let (code, _) = rpc.err(
        "itsm.cmdb.transitionCi",
        json!({"sessionId": op, "id": sw["id"], "version": rpc.ver(&sw), "toState": "maintenance"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let sw = rpc.ok(
        "itsm.cmdb.transitionCi",
        json!({"sessionId": op, "id": sw["id"], "version": rpc.ver(&sw), "toState": "active"}),
    );
    assert_eq!(sw["lifecycleState"], "active");
    let sw = rpc.ok(
        "itsm.cmdb.transitionCi",
        json!({"sessionId": op, "id": sw["id"], "version": rpc.ver(&sw), "toState": "maintenance", "reason": "Firmware upgrade window."}),
    );
    assert_eq!(sw["lifecycleState"], "maintenance");
    let sw = rpc.ok(
        "itsm.cmdb.transitionCi",
        json!({"sessionId": op, "id": sw["id"], "version": rpc.ver(&sw), "toState": "active", "status": "operational"}),
    );
    assert_eq!(sw["lifecycleState"], "active");
    assert_eq!(sw["status"], "operational");
}

#[test]
fn cmdb_reconciliation_never_overwrites() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let sw = make_ci(
        &mut rpc,
        &op,
        "switch",
        "sw-core-01",
        json!({"managementIp": "10.0.0.1", "portCount": 48}),
    );
    // Same serial, different management IP: a match, a conflict, and
    // the local value is NOT silently overwritten.
    let out = rpc.ok(
        "itsm.cmdb.reconcileCandidate",
        json!({"sessionId": op, "ciClass": "switch", "name": "sw-core-01", "source": "discovery-x", "serialNumber": "SN-9", "attributes": {"managementIp": "10.0.0.2", "portCount": 48}}),
    );
    // First set the serial on the existing CI so the serial rule can
    // match: update is not available for serial, so reconcile by
    // management IP + class instead — covered below. This call has no
    // matching identity, so it creates.
    assert_eq!(out["outcome"], "created");
    // Now reconcile the same switch by management IP + class with a
    // conflicting port count: match, conflict, local value kept.
    let out = rpc.ok(
        "itsm.cmdb.reconcileCandidate",
        json!({"sessionId": op, "ciClass": "switch", "name": "sw-core-01", "source": "discovery-x", "attributes": {"managementIp": "10.0.0.1", "portCount": 24}}),
    );
    assert_eq!(out["outcome"], "matched");
    assert_eq!(out["matchRule"], "management-ip+class");
    assert_eq!(out["conflictsCreated"], 1);
    let ci = rpc.ok("itsm.cmdb.getCi", json!({"sessionId": op, "id": sw["id"]}));
    assert_eq!(ci["attributes"]["portCount"], 48);
    assert_eq!(ci["confidence"], "single-source");
    let conflicts = rpc.ok(
        "itsm.cmdb.listReconConflicts",
        json!({"sessionId": op, "ciId": sw["id"], "state": "open"}),
    );
    let conflicts = conflicts.as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["attribute"], "portCount");
    // Resolve in favour of the incoming value: a human decision
    // applies it.
    let resolved = rpc.ok(
        "itsm.cmdb.resolveReconConflict",
        json!({"sessionId": op, "conflictId": conflicts[0]["id"], "chosenSource": "incoming", "reason": "Discovery count is authoritative for this site."}),
    );
    assert_eq!(resolved["state"], "resolved");
    let ci = rpc.ok("itsm.cmdb.getCi", json!({"sessionId": op, "id": sw["id"]}));
    assert_eq!(ci["attributes"]["portCount"], 24);
}

#[test]
fn cmdb_dependency_conflict_blocks_change() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let sw = make_ci(
        &mut rpc,
        &op,
        "switch",
        "sw-core-01",
        json!({"managementIp": "10.0.0.1"}),
    );
    let srv = make_ci(
        &mut rpc,
        &op,
        "physical-server",
        "srv-app-01",
        json!({"managementIp": "10.0.1.1"}),
    );
    rpc.ok(
        "itsm.cmdb.addRelationship",
        json!({"sessionId": op, "fromCiId": srv["id"], "toCiId": sw["id"], "type": "depends-on"}),
    );
    // Overlapping changes on the switch and on the server that
    // depends on it.
    let mut p1 = full_change_params(&op);
    p1["configurationItemIds"] = json!([sw["id"]]);
    let ch1 = rpc.ok("itsm.change.create", p1);
    let mut p2 = full_change_params(&op);
    p2["title"] = json!("Patch application server");
    p2["configurationItemIds"] = json!([srv["id"]]);
    let ch2 = rpc.ok("itsm.change.create", p2);
    let checked = rpc.ok(
        "itsm.change.checkConflicts",
        json!({"sessionId": op, "id": ch2["id"]}),
    );
    let conflicts = checked["conflicts"].as_array().unwrap();
    assert!(
        conflicts
            .iter()
            .any(|c| c["kind"] == "ci-dependency-overlap"),
        "expected a ci-dependency-overlap conflict, got: {conflicts:?}"
    );
    assert_eq!(checked["blocked"], true);
    // A change on an unrelated CI does not produce that conflict.
    let other = make_ci(
        &mut rpc,
        &op,
        "router",
        "rt-edge-01",
        json!({"managementIp": "10.0.2.1"}),
    );
    let mut p3 = full_change_params(&op);
    p3["title"] = json!("Patch edge router");
    p3["configurationItemIds"] = json!([other["id"]]);
    let ch3 = rpc.ok("itsm.change.create", p3);
    let checked3 = rpc.ok(
        "itsm.change.checkConflicts",
        json!({"sessionId": op, "id": ch3["id"]}),
    );
    let conflicts3 = checked3["conflicts"].as_array().unwrap();
    assert!(
        !conflicts3
            .iter()
            .any(|c| c["kind"] == "ci-dependency-overlap"),
        "unexpected ci-dependency-overlap for an unrelated CI: {conflicts3:?}"
    );
    let _ = ch1;
}

// ---------------------------------------------------------------------------
// SLA
// ---------------------------------------------------------------------------

#[test]
fn sla_evaluate_breach_and_warning() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, ro) = rpc.users();
    // Evaluate is a write (deadlines + warning/breach events), so
    // itsm.sla:read alone (Read-Only, Operator) must not evaluate;
    // a human caller needs itsm.sla:manage (Admin).
    let (code, _) = rpc.err(
        "itsm.sla.evaluate",
        json!({"sessionId": ro, "entityType": "incident", "entityId": "x"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Seeded policy: sla-incident-default, P1 response 15 min on the
    // 24x7 calendar, warning at 75%.
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "P1 outage", "description": "Core down.", "category": "network.link-down", "impact": 1, "urgency": 1}),
    );
    assert_eq!(inc["priority"], "P1");
    let created = inc["createdAt"].as_str().unwrap().to_string();
    let created_dt = chrono::DateTime::parse_from_rfc3339(&created)
        .unwrap()
        .with_timezone(&Utc);
    let at = |mins: i64| {
        (created_dt + Duration::minutes(mins)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    };
    // 12 minutes in: 80% of the 15-minute response target -> warning.
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "asOf": at(12)}),
    );
    let response = eval["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["target"] == "response")
        .unwrap();
    assert_eq!(response["state"], "warning");
    assert_eq!(response["targetMinutes"], 15);
    // 16 minutes in: past the target -> breached.
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "asOf": at(16)}),
    );
    let response = eval["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["target"] == "response")
        .unwrap();
    assert_eq!(response["state"], "breached");
    // The breach is stored on the incident and in evaluations.
    let inc = rpc.ok(
        "itsm.incident.get",
        json!({"sessionId": op, "id": inc["id"]}),
    );
    assert_eq!(inc["responseBreached"], true);
    assert!(inc["responseDueAt"].as_str().is_some());
    let evals = rpc.ok(
        "itsm.sla.listEvaluations",
        json!({"sessionId": op, "entityType": "incident", "entityId": inc["id"], "state": "breached"}),
    );
    assert_eq!(evals.as_array().unwrap().len(), 1);
}

#[test]
fn sla_no_policy_applies() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    // With the default incident policy deactivated, no policy applies
    // and evaluation says so honestly instead of inventing deadlines.
    rpc.ok(
        "itsm.sla.deactivatePolicy",
        json!({"sessionId": admin, "id": "sla-incident-default"}),
    );
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "No-policy incident", "description": "No SLA scope matches.", "category": "other", "impact": 4, "urgency": 4}),
    );
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert_eq!(eval["slaPolicyId"], Value::Null);
    assert_eq!(eval["targets"].as_array().unwrap().len(), 0);
    assert!(eval["note"].as_str().unwrap().contains("no SLA applies"));
}

#[test]
fn sla_pause_resume_stops_clock() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "P1 outage", "description": "Core down.", "category": "network.link-down", "impact": 1, "urgency": 1}),
    );
    rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    let paused = rpc.ok(
        "itsm.sla.pause",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "reason": "Waiting on the vendor."}),
    );
    assert_eq!(paused["slaPaused"], true);
    let evals = rpc.ok(
        "itsm.sla.listEvaluations",
        json!({"sessionId": op, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert!(
        evals
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["pauseStartedAt"].as_str().is_some()),
        "pause start was not recorded on the evaluations: {evals:?}"
    );
    let resumed = rpc.ok(
        "itsm.sla.resume",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert_eq!(resumed["slaPaused"], false);
    let inc = rpc.ok(
        "itsm.incident.get",
        json!({"sessionId": op, "id": inc["id"]}),
    );
    assert_eq!(inc["slaPaused"], false);
    // A second resume with no pause is refused, not silently ok.
    let (code, _) = rpc.err(
        "itsm.sla.resume",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}


#[test]
fn sla_matching_scoped_beats_catchall_and_explicit_inactive_is_no_policy() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    // Scoped policy whose name sorts AFTER the seeded catch-all:
    // specificity, not name order, must win.
    rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-zzz-network", "name": "ZZZ network", "recordType": "incident", "calendarId": "cal-24x7", "scope": {"categories": ["network.link-down"]}, "responseMinutes": {"P1": 5}, "resolutionMinutes": {"P1": 60}}),
    );
    // Malformed scope is refused at creation, never widened.
    let (code, _) = rpc.err(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-bad-scope", "name": "Bad", "recordType": "incident", "calendarId": "cal-24x7", "scope": {"priorities": ["P1"]}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let (code, _) = rpc.err(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-bad-scope2", "name": "Bad2", "recordType": "incident", "calendarId": "cal-24x7", "scope": {"categories": "network.link-down"}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // pauseOnPendingRequester for a request policy is refused:
    // requests have no pending-requester state.
    let (code, msg) = rpc.err(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-req-pause", "name": "ReqPause", "recordType": "request", "calendarId": "cal-24x7", "pauseOnPendingRequester": true}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("incidents only"), "{msg}");

    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Link down", "description": "x", "category": "network.link-down", "impact": 1, "urgency": 1}),
    );
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert_eq!(eval["slaPolicyId"], "sla-zzz-network", "{eval:?}");
    assert_eq!(eval["status"], "evaluated");
    // Scope-matched policy is recorded on the incident.
    let inc = rpc.ok(
        "itsm.incident.get",
        json!({"sessionId": op, "id": inc["id"]}),
    );
    assert_eq!(inc["slaPolicyId"], "sla-zzz-network");
    assert_eq!(inc["slaStatus"], "evaluated");

    let other = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Other", "description": "x", "category": "other", "impact": 1, "urgency": 1}),
    );
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": other["id"]}),
    );
    assert_eq!(eval["slaPolicyId"], "sla-incident-default");

    // Explicitly assigned then deactivated: no-policy, with NO
    // silent fallthrough to the catch-all, deadlines cleared and
    // the verdict persisted on the record.
    rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-explicit", "name": "Explicit", "recordType": "incident", "calendarId": "cal-24x7", "responseMinutes": {"P1": 5}}),
    );
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Explicit", "description": "x", "category": "other", "impact": 1, "urgency": 1, "slaPolicyId": "sla-explicit"}),
    );
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert_eq!(eval["slaPolicyId"], "sla-explicit");
    rpc.ok(
        "itsm.sla.deactivatePolicy",
        json!({"sessionId": admin, "id": "sla-explicit"}),
    );
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert_eq!(eval["status"], "no-policy", "{eval:?}");
    assert_eq!(eval["slaPolicyId"], Value::Null);
    assert!(eval["note"].as_str().unwrap().contains("inactive"));
    let inc = rpc.ok(
        "itsm.incident.get",
        json!({"sessionId": op, "id": inc["id"]}),
    );
    assert_eq!(inc["slaStatus"], "no-policy");
    assert_eq!(inc["responseDueAt"], Value::Null);
    assert_eq!(inc["responseBreached"], false);
}

#[test]
fn sla_version_pin_and_explicit_rebaseline() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    rpc.ok(
        "itsm.sla.createCalendar",
        json!({"sessionId": admin, "id": "cal-pin", "name": "Pin cal", "timezone": "UTC", "offsetMinutes": 0, "workingHours": {}, "holidays": []}),
    );
    let pol = rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-pin", "name": "Pin", "recordType": "incident", "calendarId": "cal-pin", "responseMinutes": {"P1": 15}, "resolutionMinutes": {"P1": 240}}),
    );
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Pin me", "description": "x", "category": "other", "impact": 1, "urgency": 1, "slaPolicyId": "sla-pin"}),
    );
    let created_dt = chrono::DateTime::parse_from_rfc3339(inc["createdAt"].as_str().unwrap())
        .unwrap()
        .with_timezone(&Utc);
    let at = |mins: i64| {
        (created_dt + Duration::minutes(mins)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    };
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "asOf": at(10)}),
    );
    let response = eval["targets"].as_array().unwrap()[0].clone();
    assert_eq!(response["targetMinutes"], 15);
    let due_before = response["dueAt"].as_str().unwrap().to_string();

    // Edit policy target AND calendar working hours afterwards.
    rpc.ok(
        "itsm.sla.updatePolicy",
        json!({"sessionId": admin, "id": "sla-pin", "version": rpc.ver(&pol), "responseMinutes": {"P1": 600}}),
    );
    let cal = rpc.ok(
        "itsm.sla.getCalendar",
        json!({"sessionId": admin, "id": "cal-pin"}),
    );
    rpc.ok(
        "itsm.sla.updateCalendar",
        json!({"sessionId": admin, "id": "cal-pin", "version": rpc.ver(&cal), "workingHours": {"1": [0, 1440]}}),
    );

    // Ordinary re-evaluation keeps the pinned baseline: same
    // target, same due, breach judged on the pinned target.
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "asOf": at(20)}),
    );
    assert_eq!(eval["pinned"], true, "{eval:?}");
    assert_eq!(eval["policyVersion"], 1);
    assert_eq!(eval["currentPolicyVersion"], 2);
    let response = eval["targets"].as_array().unwrap()[0].clone();
    assert_eq!(response["targetMinutes"], 15);
    assert_eq!(response["dueAt"], due_before);
    assert_eq!(response["state"], "breached");

    // Explicit rebaseline re-pins to current versions and resets
    // breach history.
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "asOf": at(20), "rebaseline": true}),
    );
    assert_eq!(eval["rebaselined"], true);
    assert_eq!(eval["policyVersion"], 2);
    let response = eval["targets"].as_array().unwrap()[0].clone();
    assert_eq!(response["targetMinutes"], 600);
    assert_eq!(response["state"], "active");
    assert_eq!(response["breachedAt"], Value::Null);
    assert_ne!(response["dueAt"].as_str().unwrap(), due_before);
    let evals = rpc.ok(
        "itsm.sla.listEvaluations",
        json!({"sessionId": op, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert!(evals.as_array().unwrap().iter().all(|e| e["policyVersion"] == 2));
}

#[test]
fn sla_pause_clock_freezes_elapsed_and_due() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    // Pause of a nonexistent record is refused, not silently ok.
    let (code, _) = rpc.err(
        "itsm.sla.pause",
        json!({"sessionId": admin, "entityType": "incident", "entityId": "no-such", "reason": "x"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");

    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Pause me", "description": "x", "category": "network.link-down", "impact": 1, "urgency": 1}),
    );
    let created_dt = chrono::DateTime::parse_from_rfc3339(inc["createdAt"].as_str().unwrap())
        .unwrap()
        .with_timezone(&Utc);
    let at = |mins: i64| {
        (created_dt + Duration::minutes(mins)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    };
    // Pause BEFORE the first evaluation still stops the clock.
    let paused = rpc.ok(
        "itsm.sla.pause",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "reason": "vendor"}),
    );
    assert_eq!(paused["alreadyPaused"], false);
    let again = rpc.ok(
        "itsm.sla.pause",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "reason": "vendor again"}),
    );
    assert_eq!(again["alreadyPaused"], true);
    // Far past the 15-minute target, but the clock is frozen at
    // the pause start: not breached, due unmoved.
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "asOf": at(1000)}),
    );
    assert_eq!(eval["slaPaused"], true);
    let response = eval["targets"].as_array().unwrap()[0].clone();
    assert_eq!(response["state"], "active", "{response:?}");
    assert!(response["elapsedMinutes"].as_i64().unwrap() <= 1);
    // Resume (paused interval at most a minute boundary) and the
    // clock runs again: at +17 the target breaches.
    let resumed = rpc.ok(
        "itsm.sla.resume",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert!(resumed["pausedMinutes"].as_i64().unwrap() <= 1);
    let inc = rpc.ok(
        "itsm.incident.get",
        json!({"sessionId": op, "id": inc["id"]}),
    );
    assert_eq!(inc["slaPaused"], false);
    assert!(inc["totalPausedMinutes"].as_i64().unwrap() <= 1);
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "asOf": at(17)}),
    );
    assert_eq!(eval["targets"].as_array().unwrap()[0]["state"], "breached");
}

#[test]
fn sla_pause_on_pending_requester_is_policy_driven() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-no-pause", "name": "No pause", "recordType": "incident", "calendarId": "cal-24x7", "pauseOnPendingRequester": false, "responseMinutes": {"P1": 15}}),
    );
    let to_pending = |rpc: &mut Rpc, inc: Value| -> Value {
        let inc = rpc.ok(
            "itsm.incident.assign",
            json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "assigneeId": "op1"}),
        );
        let inc = rpc.ok(
            "itsm.incident.transition",
            json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "toState": "triaged"}),
        );
        let inc = rpc.ok(
            "itsm.incident.transition",
            json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "toState": "in-progress"}),
        );
        rpc.ok(
            "itsm.incident.transition",
            json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "toState": "pending", "pendingReason": "awaiting-requester"}),
        )
    };
    // Policy says no pause: pending awaiting-requester keeps the
    // clock running.
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "No pause", "description": "x", "category": "other", "impact": 1, "urgency": 1, "slaPolicyId": "sla-no-pause"}),
    );
    let inc = to_pending(&mut rpc, inc);
    assert_eq!(inc["lifecycleState"], "pending");
    assert_eq!(inc["slaPaused"], false, "{inc:?}");
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert_eq!(eval["pauseOnPendingRequester"], false);
    assert_eq!(eval["slaPaused"], false);

    // Default policy pauses; leaving pending resumes.
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Pause pending", "description": "x", "category": "other", "impact": 1, "urgency": 1}),
    );
    let inc = to_pending(&mut rpc, inc);
    assert_eq!(inc["slaPaused"], true, "{inc:?}");
    assert!(inc["slaPauseStartedAt"].as_str().is_some());
    let inc = rpc.ok(
        "itsm.incident.transition",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc), "toState": "in-progress"}),
    );
    assert_eq!(inc["slaPaused"], false);
    assert_eq!(inc["slaPauseStartedAt"], Value::Null);
}

// ---------------------------------------------------------------------------
// Knowledge
// ---------------------------------------------------------------------------

#[test]
fn knowledge_publish_sod_and_revisions() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    let kb = rpc.ok(
        "itsm.knowledge.create",
        json!({"sessionId": op, "title": "How to replace a core SFP", "body": "1. Move traffic. 2. Replace. 3. Verify.", "category": "network"}),
    );
    assert_eq!(kb["state"], "draft");
    assert_eq!(kb["currentVersion"], 1);
    // Editing creates a new revision; v1 is retained.
    let kb = rpc.ok(
        "itsm.knowledge.update",
        json!({"sessionId": op, "id": kb["id"], "body": "1. Move traffic. 2. Replace. 3. Verify. 4. Monitor 24h."}),
    );
    assert_eq!(kb["currentVersion"], 2);
    assert_eq!(kb["state"], "draft");
    let revs = rpc.ok(
        "itsm.knowledge.listRevisions",
        json!({"sessionId": op, "id": kb["id"]}),
    );
    assert_eq!(revs.as_array().unwrap().len(), 2);
    // Publish requires review first.
    let (code, _) = rpc.err(
        "itsm.knowledge.publish",
        json!({"sessionId": op, "id": kb["id"], "reviewerId": "appr1"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let kb = rpc.ok(
        "itsm.knowledge.submitForReview",
        json!({"sessionId": op, "id": kb["id"]}),
    );
    assert_eq!(kb["state"], "review");
    // SoD: the author (op1) cannot be the reviewer.
    let (code, msg) = rpc.err(
        "itsm.knowledge.publish",
        json!({"sessionId": op, "id": kb["id"], "reviewerId": "op1"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    assert!(msg.contains("reviewer"), "unexpected message: {msg}");
    let kb = rpc.ok(
        "itsm.knowledge.publish",
        json!({"sessionId": op, "id": kb["id"], "reviewerId": "appr1"}),
    );
    assert_eq!(kb["state"], "published");
    let _ = appr;
    // Feedback counts only on published articles.
    let kb = rpc.ok(
        "itsm.knowledge.addFeedback",
        json!({"sessionId": op, "id": kb["id"], "helpful": true}),
    );
    assert_eq!(kb["helpfulVotes"], 1);
    assert_eq!(kb["notHelpfulVotes"], 0);
    let kb = rpc.ok(
        "itsm.knowledge.expire",
        json!({"sessionId": op, "id": kb["id"]}),
    );
    assert_eq!(kb["state"], "expired");
}

#[test]
fn knowledge_approval_gated_publish() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    let kb = rpc.ok(
        "itsm.knowledge.create",
        json!({"sessionId": op, "title": "Firewall change runbook", "body": "Steps.", "category": "network"}),
    );
    let kb = rpc.ok(
        "itsm.knowledge.submitForReview",
        json!({"sessionId": op, "id": kb["id"]}),
    );
    // Request an approval instance; publishing with a non-approved
    // instance is refused, and without one the publish is SoD-only.
    let approval = rpc.ok(
        "itsm.knowledge.requestApproval",
        json!({"sessionId": op, "id": kb["id"], "policy": {"type": "single", "steps": [{"deciders": {"roles": ["Approver"]}}]}}),
    );
    let (code, _) = rpc.err(
        "itsm.knowledge.publish",
        json!({"sessionId": op, "id": kb["id"], "reviewerId": "appr1", "approvalId": approval["id"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    rpc.ok(
        "itsm.approval.decide",
        json!({"expectedVersion": 1, "sessionId": appr, "approvalId": approval["id"], "decision": "approve", "reason": "Accurate runbook."}),
    );
    let kb = rpc.ok(
        "itsm.knowledge.publish",
        json!({"sessionId": op, "id": kb["id"], "reviewerId": "appr1", "approvalId": approval["id"]}),
    );
    assert_eq!(kb["state"], "published");
}

// ---------------------------------------------------------------------------
// Custom fields (D-06 network types)
// ---------------------------------------------------------------------------

#[test]
fn custom_field_network_types() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let inc = make_incident(&mut rpc, &op, "Core link flapping");
    let prb = make_problem_from_incidents(&mut rpc, &op, &[inc]);
    for (key, field_type) in [
        ("mgmt_ip", "ip-address"),
        ("subnet", "subnet"),
        ("mac", "mac-address"),
        ("host", "hostname"),
        ("peer_ci", "ci-reference"),
    ] {
        rpc.ok(
            "itsm.customField.createDefinition",
            json!({"sessionId": admin, "recordType": "problem", "key": key, "label": key, "fieldType": field_type}),
        );
    }
    // setCustomFieldValue returns the normalised value and bumps the
    // record version (optimistic concurrency: pass the fresh version).
    let set = |rpc: &mut Rpc, key: &str, value: Value| {
        let prb = rpc.ok(
            "itsm.problem.get",
            json!({"sessionId": op, "id": prb["id"]}),
        );
        rpc.ok(
            "itsm.cmdb.setCustomFieldValue",
            json!({"sessionId": op, "recordType": "problem", "recordId": prb["id"], "key": key, "value": value, "version": rpc.ver(&prb)}),
        )["value"]
        .clone()
    };
    // Valid values, with normalisation.
    assert_eq!(set(&mut rpc, "mgmt_ip", json!("10.0.0.1")), "10.0.0.1");
    assert_eq!(set(&mut rpc, "subnet", json!("10.0.0.5/24")), "10.0.0.0/24");
    assert_eq!(
        set(&mut rpc, "mac", json!("AA-BB-CC-DD-EE-FF")),
        "aa:bb:cc:dd:ee:ff"
    );
    assert_eq!(
        set(&mut rpc, "host", json!("sw-core-01.example.net.")),
        "sw-core-01.example.net"
    );
    // Invalid values are refused, never stored.
    for (key, bad) in [
        ("mgmt_ip", "999.1.1.1"),
        ("mgmt_ip", "010.0.0.1"),
        ("subnet", "10.0.0.0/33"),
        ("mac", "zz:bb:cc:dd:ee:ff"),
        ("host", "not a host!"),
    ] {
        let prb = rpc.ok(
            "itsm.problem.get",
            json!({"sessionId": op, "id": prb["id"]}),
        );
        let (code, _) = rpc.err(
            "itsm.cmdb.setCustomFieldValue",
            json!({"sessionId": op, "recordType": "problem", "recordId": prb["id"], "key": key, "value": bad, "version": rpc.ver(&prb)}),
        );
        assert_eq!(
            code, "VALIDATION_FAILED",
            "expected {key}={bad} to be refused"
        );
    }
    // A ci-reference must name a real CI.
    let prb = rpc.ok(
        "itsm.problem.get",
        json!({"sessionId": op, "id": prb["id"]}),
    );
    let (code, _) = rpc.err(
        "itsm.cmdb.setCustomFieldValue",
        json!({"sessionId": op, "recordType": "problem", "recordId": prb["id"], "key": "peer_ci", "value": "CI-999999", "version": rpc.ver(&prb)}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let ci = make_ci(
        &mut rpc,
        &op,
        "switch",
        "sw-core-01",
        json!({"managementIp": "10.0.0.1"}),
    );
    assert_eq!(set(&mut rpc, "peer_ci", json!(ci["id"])), ci["id"]);
}

// ---------------------------------------------------------------------------
// Permissions (D-01, Step 4)
// ---------------------------------------------------------------------------

#[test]
fn permissions_step4() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, ro) = rpc.users();
    // Read-Only and Approver cannot write problems; Operator can.
    for sess in [&ro, &appr] {
        let (code, _) = rpc.err(
            "itsm.problem.create",
            json!({"sessionId": sess, "title": "Nope", "description": "No write permission."}),
        );
        assert_eq!(code, "PERMISSION_DENIED");
    }
    let prb = rpc.ok(
        "itsm.problem.create",
        json!({"sessionId": op, "title": "Operator problem", "description": "Written by the operator."}),
    );
    // Read-Only can read problems, catalog, and SLA policies.
    let got = rpc.ok(
        "itsm.problem.get",
        json!({"sessionId": ro, "id": prb["id"]}),
    );
    assert_eq!(got["number"], prb["number"]);
    let items = rpc.ok("itsm.catalog.list", json!({"sessionId": ro}));
    assert_eq!(items.as_array().unwrap().len(), 10);
    let pols = rpc.ok("itsm.sla.listPolicies", json!({"sessionId": ro}));
    assert_eq!(pols.as_array().unwrap().len(), 2);
    // Operator cannot manage SLA policies or catalog items (Admin-only).
    let (code, _) = rpc.err(
        "itsm.sla.createPolicy",
        json!({"sessionId": op, "id": "sla-test", "name": "Test", "recordType": "incident", "calendarId": "cal-24x7"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let (code, _) = rpc.err(
        "itsm.catalog.create",
        json!({"sessionId": op, "id": "cat-test", "name": "Test", "category": "network"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Admin can.
    let pol = rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-test", "name": "Test", "recordType": "incident", "calendarId": "cal-24x7", "responseMinutes": {"P1": 30}}),
    );
    assert_eq!(pol["id"], "sla-test");
    // Approver holds itsm.approval:decide (OPEN-3) but no incident read
    // (OPEN-8, still open).
    let (code, _) = rpc.err(
        "itsm.incident.get",
        json!({"sessionId": appr, "id": "INC-000001"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
}

// ---------------------------------------------------------------------------
// Outbox: Step 4 events carry ids/states/codes only, no free text
// ---------------------------------------------------------------------------

#[test]
fn outbox_step4_events_no_free_text() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let inc = make_incident(&mut rpc, &op, "Core link flapping");
    let prb = make_problem_from_incidents(&mut rpc, &op, &[inc]);
    let req = rpc.ok(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-vlan", "requestedFields": {"vlan_id": 100, "vlan_name": "test-vlan", "sites": "sw-01"}}),
    );
    let outbox = rpc.ok("itsm.outbox.list", json!({"sessionId": op, "limit": 50}));
    let events = outbox.as_array().unwrap();
    let find = |name: &str| {
        events
            .iter()
            .find(|e| e["event_type"] == name)
            .unwrap_or_else(|| panic!("event {name} not on the outbox: {events:?}"))
            .clone()
    };
    let created = find("itsm.problem.created");
    assert_eq!(created["entity"]["id"], prb["id"]);
    let payload = created["payload"].clone();
    assert!(
        payload.get("title").is_none(),
        "problem payload carries free text: {payload}"
    );
    assert_eq!(payload["number"], prb["number"]);
    let req_created = find("itsm.request.created");
    assert_eq!(req_created["entity"]["id"], req["id"]);
    let payload = req_created["payload"].clone();
    assert!(
        payload.get("title").is_none(),
        "request payload carries free text: {payload}"
    );
    // No payload anywhere on the outbox carries a secret-shaped key.
    for e in events {
        let p = e["payload"].clone();
        for k in ["password", "token", "secret", "apiKey"] {
            assert!(p.get(k).is_none(), "payload carries {k}: {p}");
        }
    }
}

/// Regression test for the smoke-test finding (2026-12-01): the Step 2
/// guards in `create_incident` / `update_incident` refused ANY
/// `configurationItemId` / `slaPolicyId`, even after Step 4 shipped the
/// CMDB and SLA policies. Both now resolve against real records.
#[test]
fn incident_ci_and_sla_policy_assignment() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let ci = make_ci(
        &mut rpc,
        &op,
        "switch",
        "sw-core-01",
        json!({"managementIp": "10.0.0.1"}),
    );
    // Create with both references: the CI by number, the seeded policy by id.
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Core switch down", "description": "Down.",
               "category": "network.device-down", "impact": 4, "urgency": 4,
               "configurationItemId": ci["number"], "slaPolicyId": "sla-incident-default"}),
    );
    assert_eq!(
        inc["configurationItemId"], ci["id"],
        "CI number must resolve to the canonical id"
    );
    assert_eq!(inc["slaPolicyId"], "sla-incident-default");
    // Evaluate honours the explicitly assigned policy.
    let eval = rpc.ok(
        "itsm.sla.evaluate",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert_eq!(eval["slaPolicyId"], "sla-incident-default");
    let response_target = eval["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["target"] == "response")
        .expect("evaluate must return a response target");
    assert!(response_target["dueAt"].as_str().is_some());
    let inc = rpc.ok(
        "itsm.incident.get",
        json!({"sessionId": op, "id": inc["id"]}),
    );
    assert!(
        inc["responseDueAt"].as_str().is_some(),
        "due date must be stored on the incident"
    );
    // Dangling references are refused, never stored.
    for (key, bad) in [
        ("configurationItemId", "CI-999999"),
        ("slaPolicyId", "sla-no-such-policy"),
    ] {
        let (code, _) = rpc.err(
            "itsm.incident.create",
            json!({"sessionId": op, "title": "t", "description": "d",
                   "category": "other", "impact": 1, "urgency": 1, key: bad}),
        );
        assert_eq!(
            code, "VALIDATION_FAILED",
            "expected {key}={bad} to be refused"
        );
    }
    // A request-type policy cannot be assigned to an incident.
    rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-req-only", "name": "Request only",
               "recordType": "request", "calendarId": "cal-24x7",
               "responseMinutes": {"P3": 240}, "resolutionMinutes": {},
               "fulfilmentMinutes": {"P3": 1440}, "warningPercent": 75}),
    );
    let (code, _) = rpc.err(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "t", "description": "d",
               "category": "other", "impact": 1, "urgency": 1, "slaPolicyId": "sla-req-only"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // An inactive incident policy cannot be assigned either.
    rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-off", "name": "Off",
               "recordType": "incident", "calendarId": "cal-24x7",
               "responseMinutes": {"P3": 240}, "resolutionMinutes": {"P3": 1440},
               "fulfilmentMinutes": {}, "warningPercent": 75}),
    );
    rpc.ok(
        "itsm.sla.deactivatePolicy",
        json!({"sessionId": admin, "id": "sla-off"}),
    );
    let (code, _) = rpc.err(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "t", "description": "d",
               "category": "other", "impact": 1, "urgency": 1, "slaPolicyId": "sla-off"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Update: reassign the CI, then clear both fields with null.
    let inc = rpc.ok(
        "itsm.incident.update",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc),
               "configurationItemId": ci["id"]}),
    );
    assert_eq!(inc["configurationItemId"], ci["id"]);
    let inc = rpc.ok(
        "itsm.incident.update",
        json!({"sessionId": op, "id": inc["id"], "version": rpc.ver(&inc),
               "configurationItemId": Value::Null, "slaPolicyId": Value::Null}),
    );
    assert_eq!(inc["configurationItemId"], Value::Null);
    assert_eq!(inc["slaPolicyId"], Value::Null);
}

/// Regression test for the Track B live-probe finding (2026-12-01):
/// `itsm.sla.updatePolicy` / `itsm.sla.updateCalendar` returned
/// UNKNOWN "no such column: updated_by" on every call, because the v4
/// SLA tables were created without the column the UPDATEs write.
/// Migration v5 adds it; both updates must now succeed and stick.
#[test]
fn sla_update_policy_and_calendar() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();
    let pol = rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-upd", "name": "Before",
               "recordType": "incident", "calendarId": "cal-24x7",
               "responseMinutes": {"P3": 240}, "resolutionMinutes": {"P3": 1440},
               "fulfilmentMinutes": {}, "warningPercent": 75}),
    );
    let pol = rpc.ok(
        "itsm.sla.updatePolicy",
        json!({"sessionId": admin, "id": "sla-upd", "version": rpc.ver(&pol),
               "name": "After", "warningPercent": 80, "responseMinutes": {"P3": 120}}),
    );
    assert_eq!(pol["name"], "After");
    assert_eq!(pol["warningPercent"], 80);
    assert_eq!(pol["responseMinutes"]["P3"], 120);
    assert_eq!(pol["version"], 2);
    let cal = rpc.ok(
        "itsm.sla.createCalendar",
        json!({"sessionId": admin, "id": "cal-upd", "name": "Before",
               "timezone": "UTC", "offsetMinutes": 0,
               "workingHours": {}, "holidays": []}),
    );
    let cal = rpc.ok(
        "itsm.sla.updateCalendar",
        json!({"sessionId": admin, "id": "cal-upd", "version": rpc.ver(&cal),
               "workingHours": {"1": [540, 1020]},
               "holidays": [{"date": "2027-01-01", "name": "New Year"}]}),
    );
    assert_eq!(cal["version"], 2);
    assert_eq!(cal["workingHours"]["1"], json!([540, 1020]));
    assert_eq!(cal["holidays"].as_array().unwrap().len(), 1);
    // Stale version is still refused (optimistic concurrency intact).
    let (code, _) = rpc.err(
        "itsm.sla.updatePolicy",
        json!({"sessionId": admin, "id": "sla-upd", "version": 1, "name": "Stale"}),
    );
    assert_eq!(code, "CONFLICT");
}

#[test]
fn sla_update_refuses_immutable_fields() {
    // Verification fix (Step 4): updatePolicy/updateCalendar used to
    // accept creation-only fields, return ok, and silently drop them
    // (a calendar name update "succeeded" and reverted). They must
    // refuse loudly instead. Writable fields still update (covered by
    // sla_update_policy_and_calendar).
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();
    let pol = rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-imm", "name": "P",
               "recordType": "incident", "calendarId": "cal-24x7",
               "responseMinutes": {"P3": 240}, "resolutionMinutes": {"P3": 1440},
               "fulfilmentMinutes": {}, "warningPercent": 75}),
    );
    for key in [
        "calendarId",
        "pauseOnPendingRequester",
        "recordType",
        "scope",
    ] {
        let mut p = json!({"sessionId": admin, "id": "sla-imm", "version": rpc.ver(&pol)});
        p.as_object_mut()
            .unwrap()
            .insert(key.to_string(), json!("x"));
        let (code, msg) = rpc.err("itsm.sla.updatePolicy", p);
        assert_eq!(
            code, "VALIDATION_FAILED",
            "key {key} should be refused: {msg}"
        );
    }
    // The refused calls changed nothing (version still 1).
    let pol2 = rpc.ok(
        "itsm.sla.getPolicy",
        json!({"sessionId": admin, "id": "sla-imm"}),
    );
    assert_eq!(pol2["version"], 1);
    let cal = rpc.ok(
        "itsm.sla.createCalendar",
        json!({"sessionId": admin, "id": "cal-imm", "name": "C",
               "timezone": "UTC", "offsetMinutes": 0,
               "workingHours": {}, "holidays": []}),
    );
    for key in ["name", "timezone", "offsetMinutes"] {
        let mut p = json!({"sessionId": admin, "id": "cal-imm", "version": rpc.ver(&cal)});
        p.as_object_mut()
            .unwrap()
            .insert(key.to_string(), json!("x"));
        let (code, msg) = rpc.err("itsm.sla.updateCalendar", p);
        assert_eq!(
            code, "VALIDATION_FAILED",
            "key {key} should be refused: {msg}"
        );
    }
    let cal2 = rpc.ok(
        "itsm.sla.getCalendar",
        json!({"sessionId": admin, "id": "cal-imm"}),
    );
    assert_eq!(cal2["version"], 1);
    assert_eq!(cal2["name"], "C");
}

/// Regression test for the type-reconciliation finding (2026-12-01):
/// `itsm.request.updateTask` REQUIRED a reason when skipping, then
/// discarded it — the reason was validated and never stored. Migration
/// v6 adds `skipped_reason`; the serializer now returns it.
#[test]
fn fulfilment_task_skip_reason_is_retained() {
    let mut rpc = Rpc::new();
    let (_admin, op, _appr, _ro) = rpc.users();
    let req = rpc.ok(
        "itsm.catalog.order",
        json!({"sessionId": op, "catalogItemId": "cat-vlan",
               "requestedFields": {"vlan_id": 200, "vlan_name": "skip-vlan", "sites": "sw-01"}}),
    );
    let req = rpc.ok(
        "itsm.request.triage",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req)}),
    );
    let req = rpc.ok(
        "itsm.request.startFulfilment",
        json!({"sessionId": op, "id": req["id"], "version": rpc.ver(&req)}),
    );
    let task = req["fulfilmentTasks"][0].clone();
    // Skipping without a reason is refused.
    let (code, _) = rpc.err(
        "itsm.request.updateTask",
        json!({"sessionId": op, "id": req["id"], "taskId": task["id"], "state": "skipped"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Skipping with a reason stores it on the task.
    let req = rpc.ok(
        "itsm.request.updateTask",
        json!({"sessionId": op, "id": req["id"], "taskId": task["id"],
               "state": "skipped", "reason": "VLAN already exists on sw-01."}),
    );
    let task = req["fulfilmentTasks"][0].clone();
    assert_eq!(task["state"], "skipped");
    assert_eq!(task["skippedReason"], "VLAN already exists on sw-01.");
    // Moving the task back to pending clears the stored reason.
    let req = rpc.ok(
        "itsm.request.updateTask",
        json!({"sessionId": op, "id": req["id"], "taskId": task["id"], "state": "pending"}),
    );
    assert_eq!(req["fulfilmentTasks"][0]["skippedReason"], Value::Null);
}
