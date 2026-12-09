//! Integration tests for the Kafka event catalogue expansion
//! (2026-12-02): migration v17 registry (349 types at the time;
//! 430 now with the 58 v18 Relay additions, the 16 v19 Checks additions, the 1 v20
//! rotation addition, the 5 v25 Phase 2 additions and the 1 v26 unblock registration), schema
//! compatibility (unknown type / unsupported version refused),
//! the 9 wired emissions, the new envelope columns, and idempotent
//! outbox replay. Each test spawns a fresh engine binary with its own
//! temporary data directory. Users: admin (Admin), op1 (Network
//! Engineer-Operator), appr1 (Approver), ro1 (Read-Only).
//!
//! Topic mapping itself is covered by the Rust unit test in
//! rust/src/kafka.rs (`catalogue_matches_registry_and_topics`,
//! which calls topic_for() directly); there is no IPC method that
//! exposes a topic, so these stdio tests assert the emission side
//! and the registry side.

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
        let dir = std::env::temp_dir().join(format!(
            "molecule-kafka-exp-test-{}-{n}",
            std::process::id()
        ));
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

    fn events_of(&mut self, admin: &str, event_type: &str) -> Vec<Value> {
        let res = self.ok(
            "events.list",
            json!({"sessionId": admin, "eventType": event_type, "limit": 200}),
        );
        res["events"].as_array().unwrap().clone()
    }

    fn has_event(&mut self, admin: &str, event_type: &str) -> bool {
        !self.events_of(admin, event_type).is_empty()
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn registry_counts_440_and_v17_drops_absent() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();
    let schemas = rpc.ok("events.schema.list", json!({"sessionId": admin}));
    let schemas = schemas.as_array().unwrap();
    assert_eq!(
        schemas.len(),
        440,
        "registry must seed 440 event types at v1 (430 + 6 vault v29 + 3 qapp v34)"
    );
    // New §4 registrations are present at v1.
    for event_type in [
        "itsm.sla.paused",
        "itsm.sla.resumed",
        "itsm.knowledge.submitted_for_review",
        "molecule.security.session_created",
        "itsm.approval.delegated",
        "itsm.integration.instance_updated",
        "molecule.workflow.step_skipped",
        "itsm.notification.delivery.cancelled",
        "itsm.sync.batch_started",
        "itsm.catalog.item.published",
    ] {
        assert!(
            schemas.iter().any(|s| s["eventType"] == event_type
                && s["schemaId"] == format!("{event_type}/v1")
                && s["version"] == 1),
            "{event_type} must be registered at v1"
        );
    }
    // The 4 audit drops are in neither the registry nor the catalogue.
    for dropped in [
        "itsm.cmdb.ci.discovered",
        "itsm.cmdb.ci.reconciliation_conflict",
        "itsm.sync.record_quarantined",
        "itsm.customfield.definition_deprecated",
    ] {
        assert!(
            !schemas.iter().any(|s| s["eventType"] == dropped),
            "dropped event {dropped} must not be registered"
        );
        let (code, _) = rpc.err(
            "events.schema.get",
            json!({"sessionId": admin, "eventType": dropped}),
        );
        assert_eq!(
            code, "VALIDATION_FAILED",
            "{dropped} schema.get must be refused"
        );
    }
    // §5 proposed names are catalogue-only: not registered.
    // (molecule.relay.job.created was §5 proposed at v17 time but
    // is registered by v18 now, so it is not listed here.)
    for proposed in [
        "molecule.relay.job.progressed",
        "molecule.discovery.run.started",
        "molecule.monitoring.alert.created",
        "itsm.asset.created",
        "molecule.securityops.finding.created",
        "molecule.automation.diff_computed",
    ] {
        assert!(
            !schemas.iter().any(|s| s["eventType"] == proposed),
            "proposed §5 event {proposed} must not be registered"
        );
    }
}

#[test]
fn schema_compat_unknown_type_and_version_refused() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();
    // Unknown event type: refused, never silently accepted.
    let (code, _) = rpc.err(
        "events.schema.get",
        json!({"sessionId": admin, "eventType": "itsm.incident.nope"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Unsupported version: a registered type at v2 does not exist.
    let (code, _) = rpc.err(
        "events.schema.get",
        json!({"sessionId": admin, "eventType": "itsm.sla.paused", "version": 2}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Additive optional change: a registered v1 schema still resolves.
    let schema = rpc.ok(
        "events.schema.get",
        json!({"sessionId": admin, "eventType": "itsm.sla.paused"}),
    );
    assert_eq!(schema["schemaId"], "itsm.sla.paused/v1");
    assert_eq!(schema["version"], 1);
}

#[test]
fn wired_session_created_on_login_and_envelope_fields_present() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();
    // Four logins in users() (admin + op1 + appr1 + ro1) each issued a
    // session row, so four session_created events exist.
    let events = rpc.events_of(&admin, "molecule.security.session_created");
    assert_eq!(
        events.len(),
        4,
        "one session_created per login, got {events:?}"
    );
    for e in &events {
        assert!(e["payload"]["sessionId"].as_str().is_some());
        assert!(e["payload"]["username"].as_str().is_some());
        // New v17 envelope fields are present in the read model and
        // null for emitters that do not set them.
        assert!(e.get("trace_id").is_some(), "envelope must carry trace_id");
        assert!(e.get("idempotency_key").is_some());
        assert!(e.get("data_classification").is_some());
        assert_eq!(e["trace_id"], Value::Null);
        assert_eq!(e["idempotency_key"], Value::Null);
        assert_eq!(e["data_classification"], Value::Null);
    }
}

#[test]
fn wired_sla_pause_resume_replace_updated() {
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
    rpc.ok(
        "itsm.sla.pause",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"], "reason": "Waiting on the vendor."}),
    );
    assert!(rpc.has_event(&admin, "itsm.sla.paused"));
    let paused = rpc.events_of(&admin, "itsm.sla.paused");
    assert_eq!(paused[0]["payload"]["slaPaused"], true);
    rpc.ok(
        "itsm.sla.resume",
        json!({"sessionId": admin, "entityType": "incident", "entityId": inc["id"]}),
    );
    assert!(rpc.has_event(&admin, "itsm.sla.resumed"));
    let resumed = rpc.events_of(&admin, "itsm.sla.resumed");
    assert_eq!(resumed[0]["payload"]["slaPaused"], false);
    // The broad .updated is no longer emitted for pause/resume: no
    // itsm.sla.updated event exists for this incident at all (policy
    // / calendar updates were not performed here).
    let updated = rpc.ok(
        "events.list",
        json!({"sessionId": admin, "eventType": "itsm.sla.updated", "aggregateId": inc["id"], "limit": 200}),
    );
    assert_eq!(updated["events"].as_array().unwrap().len(), 0);
}

#[test]
fn wired_knowledge_lifecycle_events() {
    let mut rpc = Rpc::new();
    let (_admin, op, appr, _ro) = rpc.users();
    let admin = _admin.clone();
    let kb = rpc.ok(
        "itsm.knowledge.create",
        json!({"sessionId": op, "title": "How to replace a core SFP", "body": "1. Move traffic. 2. Replace. 3. Verify.", "category": "network"}),
    );
    rpc.ok(
        "itsm.knowledge.submitForReview",
        json!({"sessionId": op, "id": kb["id"]}),
    );
    assert!(rpc.has_event(&admin, "itsm.knowledge.submitted_for_review"));
    rpc.ok(
        "itsm.knowledge.publish",
        json!({"sessionId": op, "id": kb["id"], "reviewerId": "appr1"}),
    );
    // review_approved is NOT wired: publish is its own transition
    // (itsm.knowledge.published), not a review approve/reject step.
    assert!(!rpc.has_event(&admin, "itsm.knowledge.review_approved"));
    rpc.ok(
        "itsm.knowledge.addFeedback",
        json!({"sessionId": op, "id": kb["id"], "helpful": true}),
    );
    assert!(rpc.has_event(&admin, "itsm.knowledge.feedback_recorded"));
    rpc.ok(
        "itsm.knowledge.expire",
        json!({"sessionId": op, "id": kb["id"]}),
    );
    assert!(rpc.has_event(&admin, "itsm.knowledge.expired"));
    let _ = appr;
    // Archive path on a second article.
    let kb2 = rpc.ok(
        "itsm.knowledge.create",
        json!({"sessionId": op, "title": "Old runbook", "body": "Steps.", "category": "network"}),
    );
    rpc.ok(
        "itsm.knowledge.archive",
        json!({"sessionId": op, "id": kb2["id"]}),
    );
    assert!(rpc.has_event(&admin, "itsm.knowledge.archived"));
    // No broad .updated was emitted for any of these transitions.
    let updated = rpc.ok(
        "events.list",
        json!({"sessionId": admin, "eventType": "itsm.knowledge.updated", "aggregateId": kb["id"], "limit": 200}),
    );
    assert_eq!(updated["events"].as_array().unwrap().len(), 0);
}

#[test]
fn wired_approval_delegated() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    let kb = rpc.ok(
        "itsm.knowledge.create",
        json!({"sessionId": op, "title": "Firewall change runbook", "body": "Steps.", "category": "network"}),
    );
    rpc.ok(
        "itsm.knowledge.submitForReview",
        json!({"sessionId": op, "id": kb["id"]}),
    );
    let approval = rpc.ok(
        "itsm.knowledge.requestApproval",
        json!({"sessionId": op, "id": kb["id"], "policy": {"type": "single", "steps": [{"deciders": {"roles": ["Approver"]}}]}}),
    );
    rpc.ok(
        "itsm.approval.decide",
        json!({"expectedVersion": 1, "sessionId": admin, "approvalId": approval["id"], "delegateTo": "appr1"}),
    );
    let events = rpc.events_of(&admin, "itsm.approval.delegated");
    assert_eq!(events.len(), 1, "one delegation event, got {events:?}");
    assert_eq!(events[0]["payload"]["approvalId"], approval["id"]);
    assert_eq!(events[0]["payload"]["to"], "appr1");
    let _ = appr;
}

#[test]
fn wired_instance_updated_same_transaction() {
    let mut rpc = Rpc::new();
    let (admin, _op, _appr, _ro) = rpc.users();
    let inst = rpc.ok(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "generic-rest", "displayName": "Stub ITSM", "baseUrl": "http://127.0.0.1:9", "apiVersion": "3.2", "authMethod": "api-key", "allowPlaintextLoopback": true}),
    );
    let id = inst["id"].as_str().unwrap().to_string();
    // instance_created is NOT wired: creation is already recorded by
    // itsm.integration.connected (no double-emission).
    assert!(!rpc.has_event(&admin, "itsm.integration.instance_created"));
    assert!(rpc.has_event(&admin, "itsm.integration.connected"));
    rpc.ok(
        "integration.instance.update",
        json!({"sessionId": admin, "instanceId": id, "displayName": "Renamed stub"}),
    );
    let events = rpc.events_of(&admin, "itsm.integration.instance_updated");
    assert_eq!(
        events.len(),
        1,
        "one instance_updated event, got {events:?}"
    );
    assert_eq!(events[0]["payload"]["instanceId"], id);
    assert!(events[0]["payload"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "displayName"));
    // A no-op update is refused and emits nothing new.
    let (code, _) = rpc.err(
        "integration.instance.update",
        json!({"sessionId": admin, "instanceId": id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert_eq!(
        rpc.events_of(&admin, "itsm.integration.instance_updated")
            .len(),
        1
    );
}

#[test]
fn outbox_replay_is_idempotent() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let inc = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Replay me", "description": "Idempotence check.", "category": "other", "impact": 4, "urgency": 4}),
    );
    // Replay only requeues dispatched/failed/dead_letter rows (pending
    // rows are already queued), so dispatch first: the kafka deliveries
    // fail retryably (no client) and the rows land in 'failed'.
    rpc.ok("itsm.outbox.dispatch", json!({"sessionId": admin}));
    let before = rpc.ok(
        "events.list",
        json!({"sessionId": admin, "aggregateId": inc["id"], "limit": 200}),
    );
    let before_ids: Vec<String> = before["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event_id"].as_str().unwrap().to_string())
        .collect();
    assert!(!before_ids.is_empty(), "incident creation must emit events");
    let replayed = rpc.ok(
        "itsm.outbox.replay",
        json!({"sessionId": admin, "aggregateId": inc["id"], "reason": "replay after outage (idempotence check)"}),
    );
    let mut replayed_ids: Vec<String> = replayed["replayed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap().to_string())
        .collect();
    replayed_ids.sort();
    let mut expected = before_ids.clone();
    expected.sort();
    assert_eq!(
        replayed_ids, expected,
        "replay must requeue the SAME event_ids, never mint new ones"
    );
    // A second replay requeues the same ids again — still no new rows.
    // (Replay #1 left the rows 'pending', so dispatch again first to
    // return them to a replayable state.)
    rpc.ok("itsm.outbox.dispatch", json!({"sessionId": admin}));
    let replayed2 = rpc.ok(
        "itsm.outbox.replay",
        json!({"sessionId": admin, "aggregateId": inc["id"], "reason": "second replay (idempotence check)"}),
    );
    let mut replayed2_ids: Vec<String> = replayed2["replayed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap().to_string())
        .collect();
    replayed2_ids.sort();
    assert_eq!(replayed2_ids, expected);
    let after = rpc.ok(
        "events.list",
        json!({"sessionId": admin, "aggregateId": inc["id"], "limit": 200}),
    );
    assert_eq!(
        after["events"].as_array().unwrap().len(),
        before_ids.len(),
        "replay must not duplicate outbox rows"
    );
}
