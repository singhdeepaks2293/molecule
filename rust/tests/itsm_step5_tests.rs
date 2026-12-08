//! Integration tests for ITSM Step 5 (shared events: envelope +
//! schema registry, dispatcher + DLQ + replay, ECA rules, Kafka
//! honesty, AAA emission) over the real stdio NDJSON JSON-RPC
//! transport. Each test spawns a fresh engine binary with its own
//! temporary data directory. Users: admin (Admin), op1 (Network
//! Engineer-Operator), appr1 (Approver), ro1 (Read-Only).
//!
//! Honesty notes:
//! - The chain-depth guard (max 5) is enforced in `run_eca_rules`
//!   but is NOT reachable with the two Step 5 action types (each rule
//!   fires at most once per causation chain, so chains stay short);
//!   the already-in-chain loop guard IS exercised here
//!   (`eca_loop_guard_same_rule_fires_once_per_chain`).
//! - The Kafka 10-attempt retry exhaustion path is not wall-clock
//!   driven here (backoff would take ~4 minutes); the DLQ is reached
//!   via a terminal delivery failure (notification events have no
//!   Kafka topic), and the backoff schedule is unit-tested in
//!   `rust/src/events.rs` (`backoff_delay_secs` caps at 60 s).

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
            std::env::temp_dir().join(format!("molecule-step5-test-{}-{}", std::process::id(), n));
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

    /// All events matching the filter (events.list, limit 200).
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

    fn event_types(&mut self, admin: &str, filter: Value) -> Vec<String> {
        self.events(admin, filter)
            .iter()
            .map(|e| e["event_type"].as_str().unwrap().to_string())
            .collect()
    }

    fn has_event(&mut self, admin: &str, event_type: &str) -> bool {
        self.event_types(admin, json!({"eventType": event_type}))
            .contains(&event_type.to_string())
    }

    fn find_event(&mut self, admin: &str, event_type: &str) -> Option<Value> {
        self.events(admin, json!({"eventType": event_type}))
            .into_iter()
            .find(|e| e["event_type"] == event_type)
    }

    fn outbox_status(&mut self, admin: &str) -> Value {
        self.ok("itsm.outbox.status", json!({"sessionId": admin}))
    }

    fn dispatch(&mut self, admin: &str) -> Value {
        self.ok("itsm.outbox.dispatch", json!({"sessionId": admin}))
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
            {"title": "Back up firewall config", "action": "backup", "expectedOutcome": "backup stored"},
            {"title": "Apply new rule set", "action": "apply rules", "expectedOutcome": "rules active"}
        ],
    })
}

fn make_incident(rpc: &mut Rpc, op: &str, title: &str) -> Value {
    rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": title, "description": "Uplink drops every few minutes.", "category": "network.link-down", "impact": 2, "urgency": 2, "assignmentGroup": "netops"}),
    )
}

fn request_and_approve(rpc: &mut Rpc, op: &str, appr: &str, ch: &Value) -> Value {
    let ch = rpc.ok(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(ch), "policy": {"type": "single", "deciders": ["appr1"], "expiryMinutes": 1440}}),
    );
    assert_eq!(ch["lifecycleState"], "pending-approval");
    let decided = rpc.ok(
        "itsm.change.decideApproval",
        json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "decision": "approve", "reason": "Reviewed, risk acceptable."}),
    );
    assert_eq!(decided["lifecycleState"], "approved");
    assert_eq!(decided["approvalState"], "approved");
    decided
}

// ---------------------------------------------------------------------------
// Envelope + schema registry
// ---------------------------------------------------------------------------

#[test]
fn envelope_and_schema_registry() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let inc = make_incident(&mut rpc, &op, "Envelope probe");
    let id = inc["id"].as_str().unwrap().to_string();

    let ev = rpc
        .find_event(&admin, "itsm.incident.created")
        .expect("itsm.incident.created must exist");
    // Architecture doc §4 envelope shape.
    assert_eq!(ev["event_type"], "itsm.incident.created");
    assert_eq!(ev["event_version"], 1);
    assert_eq!(ev["source"], "molecule");
    assert_eq!(ev["workspace"], "default");
    assert_eq!(ev["producer"], "molecule-engine");
    assert_eq!(ev["entity"]["type"], "incident");
    assert_eq!(ev["entity"]["id"], id);
    assert_eq!(ev["entity"]["aggregate_id"], id);
    assert_eq!(ev["aggregate_sequence"], 1);
    assert_eq!(ev["actor"]["id"], "op1");
    assert_eq!(ev["actor"]["type"], "user");
    // The emitter mints a fresh corr_<uuid> when none is supplied.
    assert!(ev["correlation_id"].as_str().unwrap().starts_with("corr_"));
    assert!(ev["causation_id"].is_null());
    assert_eq!(ev["metadata"]["schema_id"], "itsm.incident.created/v1");
    assert_eq!(ev["metadata"]["api_version"], "1");
    assert!(ev["metadata"]["instance_id"].as_str().is_some());
    assert_eq!(ev["payload"]["number"], inc["number"]);
    // Payloads carry ids/states/codes only: no free-text description.
    assert!(ev["payload"].get("description").is_none());
    assert!(ev["payload"].get("body").is_none());

    // events.get returns the same envelope.
    let got = rpc.ok(
        "events.get",
        json!({"sessionId": admin, "eventId": ev["event_id"]}),
    );
    assert_eq!(got["event_id"], ev["event_id"]);
    assert_eq!(got["metadata"]["schema_id"], "itsm.incident.created/v1");

    // Registry: every seeded type at v1 (141 per the v7 migration,
    // plus 3 Step 7 additions in migration v9:
    // itsm.integration.connection_tested / mapping_changed /
    // review_required, plus 4 Step 13 additions in migration v15:
    // molecule.security.user_deleted / password_reset / mfa_reset /
    // security_event_acknowledged, plus 20 Step 14 additions in
    // migration v16: molecule.workflow.*, plus 181 Kafka-expansion
    // additions in migration v17, plus 58 Relay additions in
    // migration v18: molecule.relay.* / itsm.cmdb.*), plus 16 Checks
    // additions in migration v19: molecule.checks.* / molecule.textfsm.*),
    // plus 1 rotation addition in migration v20:
    // molecule.relay.credential_rotated).
    let schemas = rpc.ok("events.schema.list", json!({"sessionId": admin}));
    let schemas = schemas.as_array().unwrap();
    assert_eq!(
        schemas.len(),
        439,
        "registry must seed all 439 event types at v1 (430 + 6 vault v29 + 3 qapp v34)"
    );
    assert!(schemas
        .iter()
        .any(|s| s["eventType"] == "itsm.incident.created"
            && s["schemaId"] == "itsm.incident.created/v1"
            && s["version"] == 1));
    assert!(schemas
        .iter()
        .any(|s| s["eventType"] == "molecule.security.login_succeeded"));
    assert!(schemas
        .iter()
        .any(|s| s["eventType"] == "itsm.notification.sent"));
    assert!(schemas
        .iter()
        .any(|s| s["eventType"] == "molecule.security.user_deleted"));
    assert!(schemas
        .iter()
        .any(|s| s["eventType"] == "molecule.security.password_reset"));
    // Reserved names are never seeded (device execution does not exist).
    assert!(!schemas
        .iter()
        .any(|s| s["eventType"] == "molecule.network.device_backup_completed"));

    // Unknown type / future version: refused, never silently accepted.
    let (code, _) = rpc.err(
        "events.schema.get",
        json!({"sessionId": admin, "eventType": "itsm.incident.nope"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let (code, _) = rpc.err(
        "events.schema.get",
        json!({"sessionId": admin, "eventType": "itsm.incident.created", "version": 2}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // schema.get declares the payload fields.
    let schema = rpc.ok(
        "events.schema.get",
        json!({"sessionId": admin, "eventType": "itsm.incident.created"}),
    );
    let fields = schema["fields"].as_array().unwrap();
    assert!(fields.iter().any(|f| f == "number"));
    assert!(!fields.iter().any(|f| f == "description"));
}

#[test]
fn per_aggregate_ordering_gapless() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let inc = make_incident(&mut rpc, &op, "Ordering probe");
    let id = inc["id"].as_str().unwrap().to_string();
    rpc.ok(
        "itsm.incident.addComment",
        json!({"sessionId": op, "id": id, "body": "Still flapping."}),
    );
    rpc.ok(
        "itsm.incident.addWorkNote",
        json!({"sessionId": op, "id": id, "body": "Escalated to netops."}),
    );
    let inc = rpc.ok("itsm.incident.get", json!({"sessionId": op, "id": id}));
    let inc = rpc.ok(
        "itsm.incident.transition",
        json!({"sessionId": op, "id": id, "version": rpc.ver(&inc), "toState": "triaged"}),
    );
    assert_eq!(inc["lifecycleState"], "triaged");

    let mut events = rpc.events(&admin, json!({"aggregateId": id}));
    events.sort_by_key(|e| e["aggregate_sequence"].as_i64().unwrap());
    let seqs: Vec<i64> = events
        .iter()
        .map(|e| e["aggregate_sequence"].as_i64().unwrap())
        .collect();
    assert_eq!(
        seqs,
        vec![1, 2, 3, 4],
        "aggregate_sequence must be gapless 1..n, got {seqs:?}"
    );
    assert_eq!(events[0]["event_type"], "itsm.incident.created");
    assert_eq!(events[1]["event_type"], "itsm.incident.comment_added");
    assert_eq!(events[2]["event_type"], "itsm.incident.updated");
    assert_eq!(events[3]["event_type"], "itsm.incident.status_changed");
    // Every event on the aggregate shares its id.
    assert!(events.iter().all(|e| e["entity"]["aggregate_id"] == id));
}

#[test]
fn atomicity_failed_mutation_emits_no_event() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let before = rpc.outbox_status(&admin);
    // Duplicate username: validation fails before any write.
    let (code, _) = rpc.err(
        "users.create",
        json!({"sessionId": admin, "username": "op1", "password": "correct-horse-battery", "roles": ["Read-Only"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Bad incident category: domain validation fails, no event.
    let (code, _) = rpc.err(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "bad", "category": "nope", "impact": 1, "urgency": 1}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let after = rpc.outbox_status(&admin);
    assert_eq!(
        before["total"], after["total"],
        "failed mutations must leave no event behind"
    );
}

// ---------------------------------------------------------------------------
// AAA emission checklist (one assertion per mutation class)
// ---------------------------------------------------------------------------

#[test]
fn aaa_emission_checklist() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    // users() already logged in 4 users and created 3 users + admin.
    assert!(rpc.has_event(&admin, "molecule.security.login_succeeded"));
    assert!(rpc.has_event(&admin, "molecule.security.user_created"));

    // Login failure (wrong password) — best-effort event, audit is authoritative.
    let (code, _) = rpc.err(
        "auth.login",
        json!({"username": "op1", "password": "wrong-password-123"}),
    );
    assert_eq!(code, "INVALID_CREDENTIALS");
    let failed = rpc
        .find_event(&admin, "molecule.security.login_failed")
        .expect("login_failed must exist after a bad password");
    assert_eq!(failed["payload"]["reasonCode"], "invalid-credentials");
    assert_eq!(failed["actor"]["id"], "op1");

    // Logout revokes the session and emits session_revoked.
    let op2 = rpc.login_as("op1");
    rpc.ok("auth.logout", json!({"sessionId": op2}));
    let revoked: Vec<Value> = rpc
        .events(
            &admin,
            json!({"eventType": "molecule.security.session_revoked"}),
        )
        .into_iter()
        .filter(|e| e["payload"]["username"] == "op1")
        .collect();
    assert!(!revoked.is_empty(), "logout must emit session_revoked");

    // User create / suspend / role change.
    rpc.create_user(&admin, "user1", json!(["Read-Only"]));
    assert!(rpc
        .events(
            &admin,
            json!({"eventType": "molecule.security.user_created"})
        )
        .iter()
        .any(|e| e["payload"]["username"] == "user1"));
    rpc.ok(
        "users.suspend",
        json!({"sessionId": admin, "username": "user1"}),
    );
    let updated = rpc
        .find_event(&admin, "molecule.security.user_updated")
        .expect("user_updated must exist after suspend");
    assert_eq!(updated["payload"]["status"], "suspended");
    rpc.ok(
        "users.update",
        json!({"sessionId": admin, "username": "user1", "roles": ["Network Engineer-Operator"]}),
    );
    assert!(rpc
        .events(
            &admin,
            json!({"eventType": "molecule.security.user_updated"})
        )
        .iter()
        .any(|e| e["payload"].get("roles").is_some()));

    // Roles create / update.
    rpc.ok(
        "roles.create",
        json!({"sessionId": admin, "name": "NetOps-Lead", "permissions": ["itsm.incident:read"]}),
    );
    assert!(rpc.has_event(&admin, "molecule.security.role_created"));
    rpc.ok(
        "roles.update",
        json!({"sessionId": admin, "name": "NetOps-Lead", "permissions": ["itsm.incident:read", "itsm.incident:write"]}),
    );
    assert!(rpc.has_event(&admin, "molecule.security.role_updated"));

    // Auth policy + AAA policy mutations.
    rpc.ok(
        "policies.setAuth",
        json!({"sessionId": admin, "policy": {"minPasswordLength": 16}}),
    );
    assert!(rpc
        .events(
            &admin,
            json!({"eventType": "molecule.security.policy_changed"})
        )
        .iter()
        .any(|e| e["payload"]["policyKind"] == "auth"));
    rpc.ok(
        "aaa.policies.create",
        json!({"sessionId": admin, "name": "tacacs-baseline", "rules": {}}),
    );
    assert!(rpc
        .events(
            &admin,
            json!({"eventType": "molecule.security.policy_changed"})
        )
        .iter()
        .any(|e| e["payload"]["policyKind"] == "aaa"));

    // Secrets: create + rotate, metadata only — the value never appears.
    let created = rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "tacacs-shared", "kind": "shared-secret", "reference": "tacacs/edge-01", "value": "s3cr3t-value"}),
    );
    let secret_id = created["id"].as_str().unwrap().to_string();
    assert!(rpc.has_event(&admin, "molecule.security.secret_created"));
    rpc.ok(
        "aaa.secrets.rotate",
        json!({"sessionId": admin, "id": secret_id, "value": "new-s3cr3t-value"}),
    );
    let rotated = rpc
        .find_event(&admin, "molecule.security.secret_rotated")
        .expect("secret_rotated must exist after rotate");
    assert_eq!(rotated["payload"]["id"], secret_id);
    assert!(!rotated.to_string().contains("s3cr3t-value"));

    // TACACS+ config + client registry.
    rpc.ok(
        "aaa.tacacs.setConfig",
        json!({"sessionId": admin, "config": {"timeoutSeconds": 5}}),
    );
    assert!(rpc.has_event(&admin, "molecule.network.aaa_config_changed"));
    rpc.ok(
        "aaa.tacacs.addClient",
        json!({"sessionId": admin, "name": "edge-01", "address": "10.0.0.1", "sharedSecret": "operator-supplied"}),
    );
    assert!(rpc.has_event(&admin, "molecule.network.aaa_client_changed"));

    // Server group.
    rpc.ok(
        "aaa.groups.create",
        json!({"sessionId": admin, "service": "tacacs", "name": "sg-core", "members": ["edge-01"]}),
    );
    assert!(rpc.has_event(&admin, "molecule.network.server_group_changed"));

    // AAA approval request + decision.
    let approval = rpc.ok(
        "aaa.approvals.request",
        json!({"sessionId": op, "title": "Rotate TACACS secret", "description": "Quarterly rotation."}),
    );
    assert!(rpc.has_event(&admin, "molecule.security.approval_requested"));
    rpc.ok(
        "aaa.approvals.approve",
        json!({"sessionId": appr, "id": approval["id"], "reason": "Approved."}),
    );
    assert!(rpc.has_event(&admin, "molecule.security.approval_approved"));

    // Module filter: security events only.
    let security = rpc.events(&admin, json!({"module": "molecule.security"}));
    assert!(!security.is_empty());
    assert!(security.iter().all(|e| e["event_type"]
        .as_str()
        .unwrap()
        .starts_with("molecule.security.")));
    // Reserved device-execution names are never emitted.
    assert!(!rpc.has_event(&admin, "molecule.network.device_backup_completed"));
    assert!(!rpc.has_event(&admin, "molecule.network.device_backup_failed"));
    let _ = admin;
}

#[test]
fn lockout_emits_account_locked() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    for _ in 0..4 {
        let (code, _) = rpc.err(
            "auth.login",
            json!({"username": "admin", "password": "wrong-password-123"}),
        );
        assert_eq!(code, "INVALID_CREDENTIALS");
    }
    // The 5th failed attempt trips the lockout threshold itself.
    let (code, _) = rpc.err(
        "auth.login",
        json!({"username": "admin", "password": "wrong-password-123"}),
    );
    assert_eq!(code, "ACCOUNT_LOCKED");
    let failed = rpc.event_types(
        &admin,
        json!({"eventType": "molecule.security.login_failed"}),
    );
    assert_eq!(
        failed.len(),
        5,
        "five failed attempts, one login_failed each"
    );
    let locked = rpc
        .find_event(&admin, "molecule.security.account_locked")
        .expect("account_locked must exist after the lockout threshold");
    // A further attempt while locked stays locked — and still emits
    // a login_failed of its own (reasonCode account-locked).
    let (code, _) = rpc.err(
        "auth.login",
        json!({"username": "admin", "password": "wrong-password-123"}),
    );
    assert_eq!(code, "ACCOUNT_LOCKED");
    let failed = rpc.event_types(
        &admin,
        json!({"eventType": "molecule.security.login_failed"}),
    );
    assert_eq!(failed.len(), 6, "locked attempt emits a login_failed too");
    assert_eq!(locked["payload"]["reasonCode"], "lockout-threshold");
}

// ---------------------------------------------------------------------------
// ECA seed rules
// ---------------------------------------------------------------------------

/// SLA policy whose targets are already breached at record creation
/// (0-minute response/resolution), so rule 1 (sla.evaluate on
/// incident.created) produces a breach transition immediately.
fn breaching_policy(rpc: &mut Rpc, admin: &str) {
    rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-breach-0", "name": "Zero-minute", "recordType": "incident", "calendarId": "cal-24x7", "responseMinutes": {"default": 0}, "resolutionMinutes": {"default": 0}}),
    );
}

#[test]
fn eca_seed_rule_1_evaluates_sla_and_rule_2_notifies_breach() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    breaching_policy(&mut rpc, &admin);
    // Incident with an assignment group so the breach payload carries
    // a recipient for rule 2.
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Breach probe", "description": "Link down.", "category": "network.link-down", "impact": 1, "urgency": 1, "assignmentGroup": "netops", "slaPolicyId": "sla-breach-0"}),
    );
    let inc_id = inc["id"].as_str().unwrap().to_string();
    let created = rpc
        .find_event(&admin, "itsm.incident.created")
        .expect("incident.created must exist");

    // Dispatch 1: rule 1 fires sla.evaluate -> breach transition event.
    let d1 = rpc.dispatch(&admin);
    assert!(d1["dispatchedCount"].as_i64().unwrap() > 0);
    let breach = rpc
        .events(&admin, json!({"eventType": "itsm.sla.breached"}))
        .into_iter()
        .find(|e| e["entity"]["id"] == inc_id)
        .expect("rule 1 must produce an itsm.sla.breached event for the 0-minute policy");
    assert_eq!(breach["payload"]["assignmentGroup"], "netops");
    assert_eq!(breach["causation_id"], created["event_id"]);

    // Dispatch 2: rule 2 fires notification.send to the assignment group.
    rpc.dispatch(&admin);
    let notifs = rpc.events(&admin, json!({"eventType": "itsm.notification.sent"}));
    // Scope to the ECA actor: the seeded wf-sla-breach-followup
    // workflow (Step 14) legitimately emits a second notification
    // for the same breach event as system:workflow.
    let note = notifs
        .iter()
        .find(|e| e["causation_id"] == breach["event_id"] && e["actor"]["id"] == "system:eca")
        .expect("rule 2 must notify on the breach event, with causation_id = breach");
    assert_eq!(note["payload"]["recipientType"], "assignment-group");
    assert_eq!(note["payload"]["recipientId"], "netops");
    assert_eq!(note["payload"]["subjectRef"], "sla-breach");
    assert_eq!(note["actor"]["id"], "system:eca");
    assert_eq!(note["correlation_id"], breach["correlation_id"]);

    // Idempotence: re-evaluating does not re-spam. Dispatch again and
    // confirm no second notification for the same breach event.
    rpc.dispatch(&admin);
    let notifs2 = rpc.events(&admin, json!({"eventType": "itsm.notification.sent"}));
    assert_eq!(
        notifs2
            .iter()
            .filter(|e| e["causation_id"] == breach["event_id"] && e["actor"]["id"] == "system:eca")
            .count(),
        1,
        "one breach-transition event fires exactly one notification"
    );
}

#[test]
fn eca_seed_rule_3_change_approved_reminder() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    // Change with NO scheduled window.
    let mut p = full_change_params(&op);
    p.as_object_mut().unwrap().remove("scheduledStart");
    p.as_object_mut().unwrap().remove("scheduledEnd");
    let ch = rpc.ok("itsm.change.create", p);
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    let approved = rpc
        .events(&admin, json!({"eventType": "itsm.change.approved"}))
        .into_iter()
        .find(|e| e["entity"]["id"] == ch["id"])
        .expect("itsm.change.approved must exist");
    assert!(approved["payload"]["scheduledStart"].is_null());
    assert_eq!(approved["payload"]["requesterId"], "op1");

    rpc.dispatch(&admin);
    let note = rpc
        .events(&admin, json!({"eventType": "itsm.notification.sent"}))
        .into_iter()
        .find(|e| e["causation_id"] == approved["event_id"])
        .expect("rule 3 must notify the requester when no window is scheduled");
    assert_eq!(note["payload"]["recipientType"], "user");
    assert_eq!(note["payload"]["recipientId"], "op1");
    assert_eq!(note["payload"]["subjectRef"], "change-approved-no-window");

    // Negative: a change WITH a scheduled window gets no reminder.
    let ch2 = rpc.ok("itsm.change.create", full_change_params(&op));
    let ch2 = request_and_approve(&mut rpc, &op, &appr, &ch2);
    let approved2 = rpc
        .events(&admin, json!({"eventType": "itsm.change.approved"}))
        .into_iter()
        .find(|e| e["entity"]["id"] == ch2["id"])
        .expect("second approved event must exist");
    assert!(approved2["payload"]["scheduledStart"].is_string());
    rpc.dispatch(&admin);
    let notes2 = rpc.events(&admin, json!({"eventType": "itsm.notification.sent"}));
    assert!(
        !notes2
            .iter()
            .any(|e| e["causation_id"] == approved2["event_id"]),
        "rule 3 must NOT fire when a scheduled window exists"
    );
}

#[test]
fn eca_seed_rule_4_knowledge_published_notifies() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let kb = rpc.ok(
        "itsm.knowledge.create",
        json!({"sessionId": op, "title": "How to replace a core SFP", "body": "1. Move traffic. 2. Replace. 3. Verify.", "category": "network"}),
    );
    rpc.ok(
        "itsm.knowledge.submitForReview",
        json!({"sessionId": op, "id": kb["id"]}),
    );
    let kb = rpc.ok(
        "itsm.knowledge.publish",
        json!({"sessionId": op, "id": kb["id"], "reviewerId": "appr1"}),
    );
    assert_eq!(kb["state"], "published");
    let published = rpc
        .find_event(&admin, "itsm.knowledge.published")
        .expect("itsm.knowledge.published must exist");
    assert_eq!(published["payload"]["authorId"], "op1");

    rpc.dispatch(&admin);
    let note = rpc
        .events(&admin, json!({"eventType": "itsm.notification.sent"}))
        .into_iter()
        .find(|e| e["causation_id"] == published["event_id"])
        .expect("rule 4 must notify the author on publish");
    assert_eq!(note["payload"]["recipientId"], "op1");
    assert_eq!(note["payload"]["subjectRef"], "knowledge-published");
}

#[test]
fn eca_negative_unrelated_events_do_not_fire() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    // An SLA policy create emits itsm.sla.defined; no seed rule
    // triggers on it, so dispatch must produce no notification.
    rpc.ok(
        "itsm.sla.createPolicy",
        json!({"sessionId": admin, "id": "sla-quiet", "name": "Quiet", "recordType": "incident", "calendarId": "cal-24x7", "responseMinutes": {"P1": 30}}),
    );
    let defined = rpc
        .find_event(&admin, "itsm.sla.defined")
        .expect("itsm.sla.defined must exist");
    rpc.dispatch(&admin);
    let notes = rpc.events(&admin, json!({"eventType": "itsm.notification.sent"}));
    assert!(
        !notes
            .iter()
            .any(|e| e["causation_id"] == defined["event_id"]),
        "no rule fires on itsm.sla.defined"
    );
    // A plain incident create fires rule 1 (sla.evaluate), never a
    // notification: no notification may cite the created event.
    let inc = make_incident(&mut rpc, &op, "Quiet incident");
    let created = rpc
        .events(&admin, json!({"eventType": "itsm.incident.created"}))
        .into_iter()
        .find(|e| e["entity"]["id"] == inc["id"])
        .unwrap();
    rpc.dispatch(&admin);
    let notes = rpc.events(&admin, json!({"eventType": "itsm.notification.sent"}));
    assert!(
        !notes
            .iter()
            .any(|e| e["causation_id"] == created["event_id"]),
        "rule 1 emits sla.evaluate, not a notification"
    );
}

#[test]
fn eca_loop_guard_same_rule_fires_once_per_chain() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    // A rule that would loop forever without the guard: every
    // notification it sees, it sends another notification.
    let rule = rpc.ok(
        "events.rules.create",
        json!({"sessionId": admin, "id": "loop-test", "name": "Loop test", "triggerEventType": "itsm.notification.sent", "condition": {"all": []}, "actions": [{"type": "notification.send", "to": ["payload.recipientId"], "subjectRef": "loop-test"}]}),
    );
    assert_eq!(rule["version"], 1);

    // Drive seed rule 3 to produce the first notification.
    let mut p = full_change_params(&op);
    p.as_object_mut().unwrap().remove("scheduledStart");
    p.as_object_mut().unwrap().remove("scheduledEnd");
    let ch = rpc.ok("itsm.change.create", p);
    let _ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    rpc.dispatch(&admin); // approved -> notif1 (rule 3)
    rpc.dispatch(&admin); // notif1 -> notif2 (loop-test, first fire)
    rpc.dispatch(&admin); // notif2 -> loop-test already in chain, must NOT fire
    rpc.dispatch(&admin); // extra sweep: still nothing new

    let notes = rpc.events(&admin, json!({"eventType": "itsm.notification.sent"}));
    assert_eq!(
        notes.len(),
        2,
        "loop guard: exactly 2 notifications (rule 3 + one loop-test fire), got {}",
        notes.len()
    );
    let subjects: Vec<String> = notes
        .iter()
        .map(|e| e["payload"]["subjectRef"].as_str().unwrap().to_string())
        .collect();
    assert!(subjects.contains(&"change-approved-no-window".to_string()));
    assert!(subjects.contains(&"loop-test".to_string()));
    // notif2's causation chain contains the loop-test run, so the
    // rule never fires on it.
    let first = notes
        .iter()
        .find(|e| e["payload"]["subjectRef"] == "change-approved-no-window")
        .unwrap();
    let second = notes
        .iter()
        .find(|e| e["payload"]["subjectRef"] == "loop-test")
        .unwrap();
    assert_eq!(second["causation_id"], first["event_id"]);
    assert_eq!(second["payload"]["recipientId"], "op1");
}

#[test]
fn eca_rules_crud_validation_and_test_dry_run() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, ro) = rpc.users();
    // Time-window conditions parse but are explicitly refused.
    let (code, msg) = rpc.err(
        "events.rules.create",
        json!({"sessionId": admin, "name": "Windowed", "triggerEventType": "itsm.incident.created", "condition": {"field": "payload.countWithin", "op": "within", "value": "5m"}, "actions": [{"type": "sla.evaluate"}]}),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY");
    assert!(
        msg.contains("time-window") || msg.contains("Time-window"),
        "message must explain the refusal, got: {msg}"
    );
    // Unknown trigger type is refused.
    let (code, _) = rpc.err(
        "events.rules.create",
        json!({"sessionId": admin, "name": "Bad trigger", "triggerEventType": "itsm.nope.created", "condition": {"all": []}, "actions": [{"type": "sla.evaluate"}]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Unknown action type is refused.
    let (code, _) = rpc.err(
        "events.rules.create",
        json!({"sessionId": admin, "name": "Bad action", "triggerEventType": "itsm.incident.created", "condition": {"all": []}, "actions": [{"type": "pagerduty.page"}]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");

    // Valid rule: create, get, list, update (version bump), disable/enable.
    let rule = rpc.ok(
        "events.rules.create",
        json!({"sessionId": admin, "name": "High impact notify", "triggerEventType": "itsm.incident.created", "condition": {"field": "payload.impact", "op": "==", "value": 1}, "actions": [{"type": "notification.send", "to": ["payload.reporterId"], "subjectRef": "p1-created"}]}),
    );
    let rid = rule["id"].as_str().unwrap().to_string();
    assert_eq!(rule["version"], 1);
    assert_eq!(rule["enabled"], true);
    let got = rpc.ok(
        "events.rules.get",
        json!({"sessionId": admin, "ruleId": rid}),
    );
    assert_eq!(got["name"], "High impact notify");
    let list = rpc.ok("events.rules.list", json!({"sessionId": admin}));
    assert!(list.as_array().unwrap().iter().any(|r| r["id"] == rid));
    // Seed rules are present and enabled by default.
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .filter(|r| r["enabled"] == true)
            .count()
            >= 4
    );
    let updated = rpc.ok(
        "events.rules.update",
        json!({"sessionId": admin, "ruleId": rid, "condition": {"field": "payload.impact", "op": "<=", "value": 2}}),
    );
    assert_eq!(updated["version"], 2);
    let disabled = rpc.ok(
        "events.rules.disable",
        json!({"sessionId": admin, "ruleId": rid}),
    );
    assert_eq!(disabled["enabled"], false);
    let enabled = rpc.ok(
        "events.rules.enable",
        json!({"sessionId": admin, "ruleId": rid}),
    );
    assert_eq!(enabled["enabled"], true);

    // Dry-run test: matched + actions that WOULD fire, without executing.
    let inc = make_incident(&mut rpc, &op, "P1 probe");
    let _ = inc;
    let created = rpc
        .find_event(&admin, "itsm.incident.created")
        .expect("incident.created must exist");
    let before = rpc.events(&admin, json!({"eventType": "itsm.notification.sent"}));
    let test = rpc.ok(
        "events.rules.test",
        json!({"sessionId": admin, "eventId": created["event_id"], "ruleId": rid}),
    );
    assert_eq!(test["matched"], true);
    assert_eq!(test["actionsWouldFire"].as_array().unwrap().len(), 1);
    // Read-Only can test rules (events:read) but cannot create them.
    let test_ro = rpc.ok(
        "events.rules.test",
        json!({"sessionId": ro, "eventId": created["event_id"], "ruleId": rid}),
    );
    assert_eq!(test_ro["matched"], true);
    let (code, _) = rpc.err(
        "events.rules.create",
        json!({"sessionId": ro, "name": "Nope", "triggerEventType": "itsm.incident.created", "condition": {"all": []}, "actions": [{"type": "sla.evaluate"}]}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let after = rpc.events(&admin, json!({"eventType": "itsm.notification.sent"}));
    assert_eq!(
        before.len(),
        after.len(),
        "test is a dry run: no notification may be sent"
    );
}

// ---------------------------------------------------------------------------
// Dispatcher + DLQ + replay + Kafka honesty
// ---------------------------------------------------------------------------

#[test]
fn kafka_status_honesty_and_configure_validation() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();
    let status = rpc.ok("events.kafka.status", json!({"sessionId": admin}));
    assert_eq!(status["state"], "not-configured");
    assert_eq!(status["configured"], false);

    // Bad broker shape is refused.
    let (code, _) = rpc.err(
        "events.kafka.configure",
        json!({"sessionId": admin, "broker": "not-a-host"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // A password VALUE is refused; only a secret reference is stored.
    let (code, _) = rpc.err(
        "events.kafka.configure",
        json!({"sessionId": admin, "broker": "localhost:9092", "saslMechanism": "plain", "saslUsername": "kafka", "password": "hunter2"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");

    let status = rpc.ok(
        "events.kafka.configure",
        json!({"sessionId": admin, "broker": "localhost:9092", "saslMechanism": "none"}),
    );
    // Honest: no client crate is approved, so a configured broker is
    // NEVER reported as connected.
    assert_eq!(status["state"], "configured-no-client");
    assert_eq!(status["configured"], true);
    assert_eq!(status["broker"], "localhost:9092");
    assert!(status.get("password").is_none());
    let again = rpc.ok("events.kafka.status", json!({"sessionId": admin}));
    assert_eq!(again["state"], "configured-no-client");
}

#[test]
fn dlq_retry_discard_replay() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, ro) = rpc.users();
    rpc.ok(
        "events.kafka.configure",
        json!({"sessionId": admin, "broker": "localhost:9092", "saslMechanism": "none"}),
    );
    // Drive seed rule 3 to produce a notification event. Since the
    // Kafka expansion (2026-12-02) notification events HAVE a Kafka
    // topic (molecule.itsm.notifications.v1), so the kafka delivery
    // fails RETRYABLE (NoopProducer refuses: no client crate) rather
    // than terminally, and dead-letters only after MAX_DELIVERY_ATTEMPTS
    // (10). Drive it there with retry+dispatch cycles: retry resets
    // next_attempt_at, so no wall-clock backoff wait is needed.
    let mut p = full_change_params(&op);
    p.as_object_mut().unwrap().remove("scheduledStart");
    p.as_object_mut().unwrap().remove("scheduledEnd");
    let ch = rpc.ok("itsm.change.create", p);
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    rpc.dispatch(&admin);
    rpc.dispatch(&admin); // attempt 1: failed (retryable); 2nd dispatch skips it (backoff not due)
    let notes = rpc.events(&admin, json!({"eventType": "itsm.notification.sent"}));
    assert_eq!(notes.len(), 1);
    let notif_id = notes[0]["event_id"].as_str().unwrap().to_string();
    let ev = rpc.ok(
        "events.get",
        json!({"sessionId": admin, "eventId": notif_id}),
    );
    assert_eq!(
        ev["status"], "failed",
        "after 2 dispatches the notification kafka delivery must be failed (retryable), not dead_letter yet"
    );
    for _ in 0..9 {
        rpc.ok(
            "itsm.outbox.retry",
            json!({"sessionId": admin, "eventId": notif_id, "reason": "drive kafka delivery to exhaustion"}),
        );
        rpc.dispatch(&admin);
    }
    // attempts now 10: dead_letter.

    let dlq = rpc.ok(
        "events.dlq.list",
        json!({"sessionId": admin, "consumer": "kafka"}),
    );
    let dlq = dlq.as_array().unwrap();
    let entry = dlq
        .iter()
        .find(|e| e["eventId"] == notif_id)
        .expect("notification's kafka delivery must be in the DLQ");
    assert_eq!(entry["status"], "dead_letter");
    assert_eq!(entry["eventType"], "itsm.notification.sent");
    let status = rpc.outbox_status(&admin);
    assert!(status["deadLetterDeliveries"].as_i64().unwrap() >= 1);
    assert!(status["perConsumerPending"].is_object());

    // Retry requires a reason, and requeues the event.
    let (code, _) = rpc.err(
        "itsm.outbox.retry",
        json!({"sessionId": admin, "eventId": notif_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let retried = rpc.ok(
        "itsm.outbox.retry",
        json!({"sessionId": admin, "eventId": notif_id, "reason": "retest after DLQ inspection"}),
    );
    assert_eq!(retried["status"], "pending");
    // Dispatch again: kafka delivery fails terminally once more.
    rpc.dispatch(&admin);
    let dlq = rpc.ok(
        "events.dlq.list",
        json!({"sessionId": admin, "consumer": "kafka"}),
    );
    assert!(dlq
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["eventId"] == notif_id && e["status"] == "dead_letter"));

    // Discard is terminal and audited with the reason; the row is kept.
    rpc.ok(
        "itsm.outbox.retry",
        json!({"sessionId": admin, "eventId": notif_id, "reason": "requeue for discard test"}),
    );
    let discarded = rpc.ok(
        "itsm.outbox.discard",
        json!({"sessionId": admin, "eventId": notif_id, "reason": "poison event, will not deliver"}),
    );
    assert_eq!(discarded["status"], "dead_letter");
    let ev = rpc.ok(
        "events.get",
        json!({"sessionId": admin, "eventId": notif_id}),
    );
    assert_eq!(
        ev["event_id"], notif_id,
        "discard never deletes the event row"
    );

    // Replay by aggregate: same event_ids, reason required, scope required.
    let (code, _) = rpc.err(
        "itsm.outbox.replay",
        json!({"sessionId": admin, "reason": "no scope given"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let replayed = rpc.ok(
        "itsm.outbox.replay",
        json!({"sessionId": admin, "aggregateId": ch["id"], "reason": "replay change aggregate after outage"}),
    );
    let replayed_ids: Vec<String> = replayed["replayed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert!(
        !replayed_ids.is_empty(),
        "replay must requeue the change's events"
    );
    // Same event_ids: the approved event still exists under its old id.
    let approved = rpc
        .events(&admin, json!({"eventType": "itsm.change.approved"}))
        .into_iter()
        .find(|e| e["entity"]["id"] == ch["id"])
        .unwrap();
    assert!(replayed_ids.contains(&approved["event_id"].as_str().unwrap().to_string()));

    // Permissions: Read-Only reads, but retry/discard/replay are manage-only.
    let _ = rpc.ok("events.dlq.list", json!({"sessionId": ro}));
    let (code, _) = rpc.err(
        "itsm.outbox.retry",
        json!({"sessionId": ro, "eventId": notif_id, "reason": "no"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let (code, _) = rpc.err(
        "itsm.outbox.discard",
        json!({"sessionId": ro, "eventId": notif_id, "reason": "no"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Operator keeps the Step 2 dispatch ability (events:manage OR
    // itsm.incident:write); Read-Only cannot dispatch.
    let _ = rpc.dispatch(&op);
    let (code, _) = rpc.err("itsm.outbox.dispatch", json!({"sessionId": ro}));
    assert_eq!(code, "PERMISSION_DENIED");
}

// ---------------------------------------------------------------------------
// Verification reconciliation (2026-12-01): events.list total + module
// mapping, and rules.get recentRuns.
// ---------------------------------------------------------------------------

#[test]
fn events_list_total_and_module_mapping() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    // Seed one ITSM event so every module bucket is exercised.
    let _inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "List probe", "description": "x", "category": "network.link-down", "impact": 2, "urgency": 2}),
    );

    let all = rpc.ok("events.list", json!({"sessionId": admin, "limit": 200}));
    let total = all["total"].as_i64().expect("events.list returns total");
    let events = all["events"].as_array().unwrap();
    assert!(total as usize >= events.len(), "total >= page length");
    assert!(
        total >= 4,
        "setup + logins + incident produce several events, got {total}"
    );

    // Pagination keeps the same total.
    let page = rpc.ok(
        "events.list",
        json!({"sessionId": admin, "limit": 1, "offset": 0}),
    );
    assert_eq!(
        page["total"].as_i64().unwrap(),
        total,
        "total is filter-wide, not page-wide"
    );
    assert_eq!(page["events"].as_array().unwrap().len(), 1);

    // Module mapping: 'itsm' matches itsm.* only.
    let itsm = rpc.ok(
        "events.list",
        json!({"sessionId": admin, "module": "itsm", "limit": 200}),
    );
    assert!(itsm["events"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["event_type"].as_str().unwrap().starts_with("itsm.")));
    assert!(
        itsm["total"].as_i64().unwrap() >= 1,
        "incident event present under module=itsm"
    );

    // 'aaa' matches the AAA surface (molecule.security.* + molecule.network.*).
    let aaa = rpc.ok(
        "events.list",
        json!({"sessionId": admin, "module": "aaa", "limit": 200}),
    );
    let aaa_types: Vec<String> = aaa["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event_type"].as_str().unwrap().to_string())
        .collect();
    assert!(
        aaa_types.contains(&"molecule.security.login_succeeded".to_string()),
        "module=aaa finds the login event: {aaa_types:?}"
    );
    assert!(
        aaa_types
            .iter()
            .all(|t| t.starts_with("molecule.security.") || t.starts_with("molecule.network.")),
        "module=aaa only returns molecule.security/network: {aaa_types:?}"
    );

    // 'security' is the molecule.security.* slice; 'network' the molecule.network.* slice.
    let sec = rpc.ok(
        "events.list",
        json!({"sessionId": admin, "module": "security", "limit": 200}),
    );
    assert!(sec["events"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["event_type"]
            .as_str()
            .unwrap()
            .starts_with("molecule.security.")));
    let net = rpc.ok(
        "events.list",
        json!({"sessionId": admin, "module": "network", "limit": 200}),
    );
    assert!(net["events"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["event_type"]
            .as_str()
            .unwrap()
            .starts_with("molecule.network.")));

    // 'secrets' is the molecule.security.secret_* slice (empty here — no secret events yet).
    let secr = rpc.ok(
        "events.list",
        json!({"sessionId": admin, "module": "secrets", "limit": 200}),
    );
    assert_eq!(secr["total"].as_i64().unwrap(), 0, "no secret events yet");
}

#[test]
fn rules_get_returns_recent_runs() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    breaching_policy(&mut rpc, &admin);
    let _inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Runs probe", "description": "Link down.", "category": "network.link-down", "impact": 1, "urgency": 1, "assignmentGroup": "netops", "slaPolicyId": "sla-breach-0"}),
    );
    let created = rpc
        .find_event(&admin, "itsm.incident.created")
        .expect("incident.created must exist");
    rpc.dispatch(&admin);
    let rule = rpc.ok(
        "events.rules.get",
        json!({"sessionId": admin, "ruleId": "itsm.sla.evaluate-on-incident-created"}),
    );
    let runs = rule["recentRuns"]
        .as_array()
        .expect("rules.get returns recentRuns");
    assert!(!runs.is_empty(), "rule 1 ran on dispatch");
    let run = &runs[0];
    assert_eq!(
        run["triggeringEventId"], created["event_id"],
        "run names its triggering event"
    );
    assert_eq!(run["conditionResult"], true);
}

#[test]
fn dlq_discard_of_never_dispatched_event_is_visible() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let _inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "DLQ probe", "description": "x", "category": "network.link-down", "impact": 2, "urgency": 2}),
    );
    let created = rpc
        .find_event(&admin, "itsm.incident.created")
        .expect("incident.created must exist");
    let event_id = created["event_id"].as_str().unwrap();
    // Never dispatched: no delivery rows exist yet. Discard must
    // materialize them, or the event would be invisible in the DLQ
    // browser even though its outbox row is dead_letter
    // (verification fix, 2026-12-01).
    let _ = rpc.ok(
        "itsm.outbox.discard",
        json!({"sessionId": admin, "eventId": event_id, "reason": "verification probe"}),
    );
    let dlq = rpc.ok("events.dlq.list", json!({"sessionId": admin}));
    let rows = dlq.as_array().unwrap();
    assert!(
        !rows.is_empty(),
        "discarded pending event must appear in the DLQ"
    );
    assert!(
        rows.iter().any(|r| r["eventId"] == event_id),
        "DLQ names the discarded event"
    );
    let status = rpc.outbox_status(&admin);
    assert_eq!(
        status["deadLetter"].as_i64().unwrap(),
        1,
        "outbox counts the discarded event as dead-letter"
    );
}
