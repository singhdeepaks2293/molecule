//! Integration tests for ITSM Step 9 (intelligence foundation) over
//! the real stdio NDJSON JSON-RPC transport, against a fresh
//! throwaway data dir per test. No stub server, no network, no real
//! models: the only provider that answers is the deterministic rules
//! provider; Laya/ONNX are verified as honest not-configured stubs.
//!
//! Covered end to end:
//! - status honesty (providers, use cases, change.risk gate, D-08
//!   cloud allow-list empty, auto-acceptance list empty)
//! - feature extraction: allow-list-only, redacted, fail-closed
//! - duplicate suggestions: proposed decision with provenance,
//!   review queue, feedback accept (never auto-applied), second
//!   feedback refused, read-only cannot give feedback
//! - classification rules + abstention; version-conflict refusal
//! - change.risk gated abstention (no score, ever)
//! - datasets: disjoint splits enforced, secret label quarantines
//!   the dataset (S-20 data incident)
//! - evaluation harness on a labelled fixture (metrics, confusion
//!   matrix, baseline margin 0) + model approval SoD + activate /
//!   rollback lifecycle
//! - event consumer: new-incident event generates a suggestion on
//!   dispatch, idempotently; unredactable record dead-letters the
//!   intel delivery instead of leaking

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Rpc {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: u64,
    dir: std::path::PathBuf,
}

impl Rpc {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-step9-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut child = std::process::Command::new(bin)
            .env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_LOG", "error")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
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

    /// (admin, operator, read-only, second admin)
    fn users(&mut self) -> (String, String, String, String) {
        let admin = self.first_admin();
        self.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
        self.create_user(&admin, "ro1", json!(["Read-Only"]));
        self.create_user(&admin, "admin2", json!(["Admin"]));
        let op = self.login_as("op1");
        let ro = self.login_as("ro1");
        let admin2 = self.login_as("admin2");
        (admin, op, ro, admin2)
    }

    fn incident(&mut self, op: &str, title: &str, description: &str, category: &str) -> Value {
        self.ok(
            "itsm.incident.create",
            json!({"sessionId": op, "title": title, "description": description, "category": category, "impact": 2, "urgency": 2, "assignmentGroup": "netops"}),
        )
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------
// Status honesty
// ---------------------------------------------------------------------------

#[test]
fn intel_status_is_honest_about_providers_use_cases_and_cloud() {
    let mut rpc = Rpc::new();
    let (admin, _op, _ro, _admin2) = rpc.users();
    let st = rpc.ok("intel.status", json!({"sessionId": admin}));
    assert_eq!(st["featureExtractorVersion"], 1);
    assert_eq!(st["harnessVersion"], "1.0.0");
    let providers = st["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 3);
    let rules = providers
        .iter()
        .find(|p| p["providerId"] == "rules")
        .unwrap();
    assert_eq!(rules["status"], "implemented");
    assert_eq!(rules["health"], "available");
    assert_eq!(rules["kind"], "rule_based");
    for stub in ["laya-onnx", "onnx-local"] {
        let p = providers.iter().find(|p| p["providerId"] == stub).unwrap();
        assert_eq!(p["status"], "not-configured", "{stub} must stay a stub");
        assert_eq!(p["health"], "unavailable");
        assert_eq!(p["enabled"], false);
    }
    let use_cases = st["useCases"].as_array().unwrap();
    assert_eq!(use_cases.len(), 3);
    let dup = use_cases
        .iter()
        .find(|u| u["useCase"] == "incident.duplicate_detection")
        .unwrap();
    assert_eq!(dup["status"], "active");
    assert_eq!(dup["providerId"], "rules");
    let risk = use_cases
        .iter()
        .find(|u| u["useCase"] == "change.risk")
        .unwrap();
    assert_eq!(risk["status"], "gated");
    assert!(risk["gateReason"].as_str().unwrap().contains("S-14"));
    // D-08: no cloud provider is approved; the allow-list starts empty.
    assert_eq!(st["cloudInference"]["allowed"], false);
    assert_eq!(
        st["cloudInference"]["activeProviders"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    // Contracts §5.2: the low-risk auto-acceptance list starts empty.
    assert_eq!(
        st["autoAcceptance"]["enabledUseCases"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    // Seeded rule-pack cards are active.
    let models = rpc.ok("intel.model.list", json!({"sessionId": admin}));
    assert_eq!(models["total"], 2);
    assert!(models["models"]
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m["status"] == "active" && m["runtime"] == "rules"));
}

// ---------------------------------------------------------------------------
// Feature extraction
// ---------------------------------------------------------------------------

#[test]
fn feature_extraction_is_allow_list_only_and_redacted() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    let inc = rpc.incident(
        &op,
        "Core switch down",
        "The core switch stopped responding. api_key = \"sk_live_abcdef0123456789\" — rotate it.",
        "network.device-down",
    );
    let id = inc["id"].as_str().unwrap();
    let feats = rpc.ok(
        "intel.features.extract",
        json!({"sessionId": admin, "recordType": "incident", "recordId": id}),
    );
    assert_eq!(feats["recordId"], id);
    assert_eq!(feats["recordVersion"], 1);
    assert_eq!(feats["extractorVersion"], 1);
    let text = feats.to_string();
    assert!(
        !text.contains("sk_live_abcdef0123456789"),
        "secret leaked into features"
    );
    assert!(text.contains("[REDACTED]"), "secret was not redacted");
    // The fields object holds exactly the allow-listed columns —
    // nothing else from the record (no resolution notes, no sync
    // state, no tags) can appear in features.
    let mut keys: Vec<String> = feats["fields"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "assigneeHash",
            "assignmentGroup",
            "category",
            "configurationItemId",
            "createdAt",
            "description",
            "impact",
            "lifecycleState",
            "priority",
            "reporterHash",
            "service",
            "subcategory",
            "title",
            "urgency",
        ]
    );
    // Reporter identity is hashed, never raw.
    assert_ne!(feats["fields"]["reporterHash"].as_str().unwrap(), "op1");
    assert_eq!(feats["fields"]["reporterHash"].as_str().unwrap().len(), 16);
    // Unknown record type is refused.
    let (code, _) = rpc.err(
        "intel.features.extract",
        json!({"sessionId": admin, "recordType": "router", "recordId": id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

// ---------------------------------------------------------------------------
// Duplicate suggestions + feedback
// ---------------------------------------------------------------------------

#[test]
fn duplicate_suggestion_review_feedback_never_auto_applies() {
    let mut rpc = Rpc::new();
    let (_admin, op, ro, _admin2) = rpc.users();
    let a = rpc.incident(
        &op,
        "BGP flapping on edge-01",
        "BGP sessions on edge-01 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let b = rpc.incident(
        &op,
        "BGP flapping on edge-02",
        "BGP sessions on edge-02 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    rpc.incident(
        &op,
        "Printer jam on floor 3",
        "The office printer keeps jamming when printing large jobs.",
        "other",
    );
    let a_id = a["id"].as_str().unwrap();
    let b_id = b["id"].as_str().unwrap();

    // On-demand suggestion: proposed decision with full provenance.
    let dec = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "useCase": "incident.duplicate_detection", "recordType": "incident", "recordId": a_id, "recordVersion": 1}),
    );
    assert_eq!(dec["state"], "proposed");
    assert_eq!(dec["kind"], "rule_based");
    assert_eq!(dec["providerId"], "rules");
    assert_eq!(dec["modelId"], "rules-duplicate-detection");
    assert_eq!(dec["modelVersion"], "1.0.0");
    assert_eq!(dec["featureExtractorVersion"], 1);
    assert_eq!(dec["sourceRecord"]["id"], a_id);
    assert_eq!(dec["sourceRecord"]["version"], 1);
    // Rule-based findings carry no confidence (architecture §3.4).
    assert!(
        dec.get("confidence").is_none(),
        "rules must not invent confidence"
    );
    let cands = dec["result"]["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 1, "only the similar incident qualifies");
    assert_eq!(cands[0]["recordId"], b_id);
    let score = cands[0]["score"].as_f64().unwrap();
    assert!((0.35..=1.0).contains(&score), "score {score} out of range");
    assert_eq!(dec["evidence"]["ruleId"], "duplicate-token-overlap-v1");
    assert!(
        dec["auditRecordId"].as_str().is_some(),
        "decision must link its audit row"
    );
    let dec_id = dec["decisionId"].as_str().unwrap().to_string();

    // The review queue surfaces it; read-only can read it.
    let queue = rpc.ok(
        "intel.decision.list",
        json!({"sessionId": ro, "reviewQueue": true}),
    );
    assert_eq!(queue["total"], 1);
    assert_eq!(queue["decisions"][0]["decisionId"], dec_id);
    let got = rpc.ok(
        "intel.decision.get",
        json!({"sessionId": ro, "decisionId": dec_id}),
    );
    assert_eq!(got["decisionId"], dec_id);

    // Read-only cannot give feedback (needs the record's write perm).
    let (code, _) = rpc.err(
        "intel.feedback.record",
        json!({"sessionId": ro, "decisionId": dec_id, "finalDecision": "accepted"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");

    // Operator accepts: the human decision is recorded, the original
    // recommendation is untouched, and the incident is NOT modified —
    // feedback never auto-applies.
    let after = rpc.ok(
        "intel.feedback.record",
        json!({"sessionId": op, "decisionId": dec_id, "finalDecision": "accepted", "correctionReason": ""}),
    );
    assert_eq!(after["humanDecision"], "accepted");
    assert_eq!(after["humanDecisionBy"], "op1");
    assert_eq!(after["feedback"]["finalDecision"], "accepted");
    assert_eq!(after["result"]["candidates"][0]["recordId"], b_id);
    let inc_after = rpc.ok("itsm.incident.get", json!({"sessionId": op, "id": a_id}));
    assert_eq!(inc_after["category"], "network.routing-switching");
    assert!(
        inc_after["duplicateOfId"].is_null(),
        "feedback must not link the duplicate"
    );

    // One feedback record per decision: a second is a conflict.
    let (code, _) = rpc.err(
        "intel.feedback.record",
        json!({"sessionId": op, "decisionId": dec_id, "finalDecision": "rejected", "correctionReason": "wrong_duplicate"}),
    );
    assert_eq!(code, "CONFLICT");

    // Edit/reject without a coded reason is refused (evaluation §6).
    let c = rpc.incident(
        &op,
        "BGP flapping on edge-03",
        "BGP sessions on edge-03 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let c_id = c["id"].as_str().unwrap();
    let dec2 = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "useCase": "incident.duplicate_detection", "recordType": "incident", "recordId": c_id, "recordVersion": 1}),
    );
    let dec2_id = dec2["decisionId"].as_str().unwrap();
    let (code, msg) = rpc.err(
        "intel.feedback.record",
        json!({"sessionId": op, "decisionId": dec2_id, "finalDecision": "rejected"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("correction reason"), "{msg}");
    let rejected = rpc.ok(
        "intel.feedback.record",
        json!({"sessionId": op, "decisionId": dec2_id, "finalDecision": "rejected", "correctionReason": "duplicate_not_actual", "note": "Different root cause confirmed on site."}),
    );
    assert_eq!(rejected["humanDecision"], "rejected");
    assert_eq!(
        rejected["feedback"]["correctionReason"],
        "duplicate_not_actual"
    );
}

// ---------------------------------------------------------------------------
// Classification + abstention + version conflicts
// ---------------------------------------------------------------------------

#[test]
fn classification_rules_abstention_and_version_conflict() {
    let mut rpc = Rpc::new();
    let (_admin, op, _ro, _admin2) = rpc.users();
    let inc = rpc.incident(
        &op,
        "BGP flapping on edge-01",
        "Routes drop when the session flaps.",
        "network.routing-switching",
    );
    let id = inc["id"].as_str().unwrap();
    let dec = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "useCase": "incident.classification", "recordType": "incident", "recordId": id, "recordVersion": 1}),
    );
    assert_eq!(dec["state"], "proposed");
    assert_eq!(dec["result"]["choice"], "network.routing-switching");
    assert!(dec.get("confidence").is_none());

    // No keyword matches: abstention, not a guess.
    let plain = rpc.incident(
        &op,
        "Office plants need watering",
        "The ferns on the third floor look thirsty.",
        "other",
    );
    let plain_id = plain["id"].as_str().unwrap();
    let abst = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "useCase": "incident.classification", "recordType": "incident", "recordId": plain_id, "recordVersion": 1}),
    );
    assert_eq!(abst["state"], "abstained");
    assert_eq!(abst["result"]["abstention"]["reason"], "insufficient_data");

    // Stale record version is a conflict, not a guess on old data.
    let (code, _) = rpc.err(
        "intel.decision.request",
        json!({"sessionId": op, "useCase": "incident.classification", "recordType": "incident", "recordId": id, "recordVersion": 99}),
    );
    assert_eq!(code, "CONFLICT");
    // Unknown use case is a validation error.
    let (code, _) = rpc.err(
        "intel.decision.request",
        json!({"sessionId": op, "useCase": "incident.telepathy", "recordType": "incident", "recordId": id, "recordVersion": 1}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Caller-supplied decisionId is honoured for idempotency.
    let once = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "decisionId": "dec_test_001", "useCase": "incident.classification", "recordType": "incident", "recordId": id, "recordVersion": 1}),
    );
    let twice = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "decisionId": "dec_test_001", "useCase": "incident.classification", "recordType": "incident", "recordId": id, "recordVersion": 1}),
    );
    assert_eq!(once["decisionId"], "dec_test_001");
    assert_eq!(twice["decisionId"], "dec_test_001");
    assert_eq!(once["requestedAt"], twice["requestedAt"]);
}

// ---------------------------------------------------------------------------
// Change risk gated
// ---------------------------------------------------------------------------

fn full_change_params(op: &str) -> Value {
    use chrono::{Duration, Utc};
    let now = Utc::now();
    let fmt = |t: chrono::DateTime<Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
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
        "scheduledStart": fmt(now - Duration::hours(1)),
        "scheduledEnd": fmt(now + Duration::hours(3)),
        "windowTimezone": "UTC",
        "steps": [
            {"title": "Back up firewall config", "action": "backup", "expectedOutcome": "backup stored"},
            {"title": "Apply new rule set", "action": "apply rules", "expectedOutcome": "rules active"}
        ],
    })
}

#[test]
fn change_risk_is_gated_and_produces_no_score() {
    let mut rpc = Rpc::new();
    let (_admin, op, _ro, _admin2) = rpc.users();
    let chg = rpc.ok("itsm.change.create", full_change_params(&op));
    let chg_id = chg["id"].as_str().unwrap();
    let dec = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "useCase": "change.risk", "recordType": "change", "recordId": chg_id, "recordVersion": 1}),
    );
    assert_eq!(dec["state"], "abstained");
    assert_eq!(dec["result"]["abstention"]["reason"], "insufficient_data");
    assert!(dec["result"]["abstention"]["detail"]
        .as_str()
        .unwrap()
        .contains("S-14"));
    assert!(
        dec["result"].get("score").is_none(),
        "no risk score may be produced"
    );
    assert!(dec.get("confidence").is_none());
}

// ---------------------------------------------------------------------------
// Datasets: disjointness + S-20 secret quarantine
// ---------------------------------------------------------------------------

#[test]
fn datasets_enforce_disjoint_splits_and_secret_quarantine() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    let inc = rpc.incident(
        &op,
        "VPN tunnel drops every hour",
        "The tunnel drops and re-establishes hourly.",
        "network.vpn",
    );
    let inc_id = inc["id"].as_str().unwrap().to_string();

    let train = rpc.ok(
        "intel.dataset.create",
        json!({"sessionId": admin, "useCase": "incident.classification", "split": "train", "provenance": {"source": "step9 test fixture", "timeRange": "2026-12-01", "criteria": "hand-labelled test incidents", "labellingMethod": "manual"}}),
    );
    let held = rpc.ok(
        "intel.dataset.create",
        json!({"sessionId": admin, "useCase": "incident.classification", "split": "held-out", "provenance": {"source": "step9 test fixture", "timeRange": "2026-12-01", "criteria": "hand-labelled test incidents", "labellingMethod": "manual"}}),
    );
    let train_id = train["datasetId"].as_str().unwrap().to_string();
    let held_id = held["datasetId"].as_str().unwrap().to_string();

    // Operator cannot administer datasets (intel:admin only).
    let (code, _) = rpc.err(
        "intel.dataset.create",
        json!({"sessionId": op, "useCase": "incident.classification", "split": "train", "provenance": {"source": "x"}}),
    );
    assert_eq!(code, "PERMISSION_DENIED");

    let added = rpc.ok(
        "intel.dataset.addRow",
        json!({"sessionId": admin, "datasetId": train_id, "recordType": "incident", "recordId": inc_id, "label": {"category": "network.vpn"}, "source": "manual"}),
    );
    assert_eq!(added["rowCount"], 1);
    // Same record in a different split: refused (disjointness, S-20).
    let (code, msg) = rpc.err(
        "intel.dataset.addRow",
        json!({"sessionId": admin, "datasetId": held_id, "recordType": "incident", "recordId": inc_id, "label": {"category": "network.vpn"}}),
    );
    assert_eq!(code, "CONFLICT");
    assert!(msg.contains("disjoint"), "{msg}");
    // Same record twice in the same dataset: refused.
    let (code, _) = rpc.err(
        "intel.dataset.addRow",
        json!({"sessionId": admin, "datasetId": train_id, "recordType": "incident", "recordId": inc_id, "label": {"category": "network.vpn"}}),
    );
    assert_eq!(code, "CONFLICT");

    // A secret-shaped label is a data incident: row refused, dataset
    // quarantined, and the dataset stops accepting rows. The flagged
    // row uses a fresh record so the disjointness check does not fire
    // first — the secret scan is what must refuse it.
    let fresh = rpc.incident(
        &op,
        "Unrelated printer queue jam",
        "The office printer queue is stuck.",
        "other",
    );
    let fresh_id = fresh["id"].as_str().unwrap();
    let (code, msg) = rpc.err(
        "intel.dataset.addRow",
        json!({"sessionId": admin, "datasetId": held_id, "recordType": "incident", "recordId": fresh_id, "label": {"category": "network.vpn", "note": "api_key = \"sk_live_0123456789abcdef\""}}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("quarantined"), "{msg}");
    let after = rpc.ok(
        "intel.dataset.get",
        json!({"sessionId": admin, "datasetId": held_id}),
    );
    assert_eq!(after["status"], "quarantined");
    assert_eq!(after["rowCount"], 0);
    let (code, _) = rpc.err(
        "intel.dataset.addRow",
        json!({"sessionId": admin, "datasetId": held_id, "recordType": "incident", "recordId": fresh_id, "label": {"category": "network.vpn"}}),
    );
    assert_eq!(code, "CONFLICT");
    // Admin review can unquarantine with a reason.
    let unq = rpc.ok(
        "intel.dataset.unquarantine",
        json!({"sessionId": admin, "datasetId": held_id, "reason": "Reviewed: the flagged label was a test fixture value, no real secret; dataset cleared for use."}),
    );
    assert_eq!(unq["status"], "active");
}

// ---------------------------------------------------------------------------
// Evaluation harness + model lifecycle
// ---------------------------------------------------------------------------

fn classification_fixture(rpc: &mut Rpc, op: &str) -> Vec<(String, &'static str)> {
    let rows = [
        (
            "VPN tunnel drops every hour",
            "The tunnel drops and re-establishes hourly.",
            "network.vpn",
        ),
        (
            "DNS resolution failing for branch users",
            "Branch users cannot resolve internal names.",
            "network.dns-dhcp",
        ),
        (
            "BGP session flapping on edge router",
            "Routes drop when the session flaps.",
            "network.routing-switching",
        ),
        (
            "Wireless clients cannot join SSID",
            "Laptops fail to associate with the office SSID.",
            "network.wireless",
        ),
        (
            "Firewall rule blocking legitimate traffic",
            "A new rule drops traffic it should allow.",
            "network.firewall",
        ),
        (
            "Disk full on backup server",
            "The backup volume reached 100 percent.",
            "network.capacity",
        ),
        (
            "Office plants need watering",
            "The ferns on the third floor look thirsty.",
            "other",
        ),
    ];
    rows.iter()
        .map(|(t, d, c)| {
            let inc = rpc.incident(op, t, d, c);
            (inc["id"].as_str().unwrap().to_string(), *c)
        })
        .collect()
}

#[test]
fn evaluation_harness_reports_metrics_and_governs_approval() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, admin2) = rpc.users();
    let fixture = classification_fixture(&mut rpc, &op);
    let held = rpc.ok(
        "intel.dataset.create",
        json!({"sessionId": admin, "useCase": "incident.classification", "split": "held-out", "provenance": {"source": "step9 test fixture", "timeRange": "2026-12-01", "criteria": "hand-labelled test incidents", "labellingMethod": "manual"}}),
    );
    let held_id = held["datasetId"].as_str().unwrap().to_string();
    for (id, category) in &fixture {
        rpc.ok(
            "intel.dataset.addRow",
            json!({"sessionId": admin, "datasetId": held_id, "recordType": "incident", "recordId": id, "label": {"category": category}}),
        );
    }
    // A train set may not be used to report performance.
    let train = rpc.ok(
        "intel.dataset.create",
        json!({"sessionId": admin, "useCase": "incident.classification", "split": "train", "provenance": {"source": "step9 test fixture"}}),
    );
    let (code, _) = rpc.err(
        "intel.evaluation.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "modelId": "rules-classification", "version": "1.0.0", "datasetId": train["datasetId"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");

    let ev = rpc.ok(
        "intel.evaluation.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "modelId": "rules-classification", "version": "1.0.0", "datasetId": held_id}),
    );
    assert_eq!(ev["passed"], true);
    assert_eq!(ev["rowsEvaluated"], 7);
    assert_eq!(ev["rowsSkipped"], 0);
    assert_eq!(ev["harnessVersion"], "1.0.0");
    assert_eq!(ev["datasetId"], held_id);
    let m = &ev["metrics"];
    // Six of seven classes right; the "other" row abstains.
    assert!(
        (m["macroF1"].as_f64().unwrap() - 0.857).abs() < 0.01,
        "macroF1: {}",
        m["macroF1"]
    );
    assert!((m["abstentionRate"].as_f64().unwrap() - 1.0 / 7.0).abs() < 0.01);
    assert!(m["confusionMatrix"]["other"]["abstained"] == 1);
    assert!(m["latencyMs"]["p50"].as_f64().unwrap() >= 0.0);
    // Baseline is the rules provider itself in Step 9: margin 0.
    assert_eq!(ev["baselineMargin"], 0.0);
    assert_eq!(ev["baselineMetrics"], ev["metrics"]);
    assert!(ev["notes"].as_str().unwrap().contains("baseline"));
    let ev_id = ev["evaluationId"].as_str().unwrap().to_string();

    // Duplicate-detection evaluation on a labelled pair.
    let x = rpc.incident(
        &op,
        "BGP flapping on edge-01",
        "BGP sessions on edge-01 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let y = rpc.incident(
        &op,
        "BGP flapping on edge-02",
        "BGP sessions on edge-02 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let z = rpc.incident(
        &op,
        "Printer jam on floor 3",
        "The office printer keeps jamming when printing large jobs.",
        "other",
    );
    let dup_held = rpc.ok(
        "intel.dataset.create",
        json!({"sessionId": admin, "useCase": "incident.duplicate_detection", "split": "held-out", "provenance": {"source": "step9 test fixture"}}),
    );
    let dup_held_id = dup_held["datasetId"].as_str().unwrap().to_string();
    rpc.ok(
        "intel.dataset.addRow",
        json!({"sessionId": admin, "datasetId": dup_held_id, "recordType": "incident", "recordId": x["id"], "label": {"duplicateOf": y["id"]}}),
    );
    rpc.ok(
        "intel.dataset.addRow",
        json!({"sessionId": admin, "datasetId": dup_held_id, "recordType": "incident", "recordId": z["id"], "label": {"duplicateOf": null}}),
    );
    let dup_ev = rpc.ok(
        "intel.evaluation.run",
        json!({"sessionId": admin, "useCase": "incident.duplicate_detection", "modelId": "rules-duplicate-detection", "version": "1.0.0", "datasetId": dup_held_id}),
    );
    assert_eq!(dup_ev["passed"], true);
    assert_eq!(dup_ev["metrics"]["precision"], 1.0);
    assert_eq!(dup_ev["metrics"]["recall"], 1.0);
    assert_eq!(dup_ev["metrics"]["meanReciprocalRank"], 1.0);

    // Model lifecycle: register -> approve needs a passed evaluation
    // for THIS version + separation of duties -> activate -> rollback.
    let model = rpc.ok(
        "intel.model.register",
        json!({"sessionId": admin, "modelId": "test-classifier", "version": "0.1.0", "useCase": "incident.classification", "kind": "rule_based", "runtime": "rules", "owner": "admin", "trainingProvenance": {"source": "in-tree rules"}, "limitations": "test model"}),
    );
    assert_eq!(model["status"], "proposed");
    // Approval with an evaluation for a different model version fails.
    let (code, _) = rpc.err(
        "intel.model.approve",
        json!({"sessionId": admin2, "modelId": "test-classifier", "version": "0.1.0", "evaluationId": ev_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Evaluate the new version, then approve — but not by its owner.
    let ev2 = rpc.ok(
        "intel.evaluation.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "modelId": "test-classifier", "version": "0.1.0", "datasetId": held_id}),
    );
    assert_eq!(ev2["passed"], true);
    let ev2_id = ev2["evaluationId"].as_str().unwrap().to_string();
    let (code, msg) = rpc.err(
        "intel.model.approve",
        json!({"sessionId": admin, "modelId": "test-classifier", "version": "0.1.0", "evaluationId": ev2_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    assert!(msg.contains("Separation of duties"), "{msg}");
    let approved = rpc.ok(
        "intel.model.approve",
        json!({"sessionId": admin2, "modelId": "test-classifier", "version": "0.1.0", "evaluationId": ev2_id, "conditions": "classification only"}),
    );
    assert_eq!(approved["status"], "approved");
    assert_eq!(approved["approvedBy"], "admin2");
    // Activation supersedes the seeded card (one active per use case).
    let active = rpc.ok(
        "intel.model.activate",
        json!({"sessionId": admin2, "modelId": "test-classifier", "version": "0.1.0"}),
    );
    assert_eq!(active["status"], "active");
    let seeded = rpc.ok(
        "intel.model.get",
        json!({"sessionId": admin, "modelId": "rules-classification", "version": "1.0.0"}),
    );
    assert_eq!(seeded["status"], "deprecated");
    // Rollback re-activates the seeded card.
    let rolled = rpc.ok(
        "intel.model.rollback",
        json!({"sessionId": admin2, "modelId": "rules-classification", "version": "1.0.0", "reason": "Test model underperforms in review."}),
    );
    assert_eq!(rolled["status"], "active");
    let old = rpc.ok(
        "intel.model.get",
        json!({"sessionId": admin, "modelId": "test-classifier", "version": "0.1.0"}),
    );
    assert_eq!(old["status"], "deprecated");
}

// ---------------------------------------------------------------------------
// Event consumer
// ---------------------------------------------------------------------------

#[test]
fn event_consumer_generates_suggestions_idempotently() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    let a = rpc.incident(
        &op,
        "BGP flapping on edge-01",
        "BGP sessions on edge-01 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let b = rpc.incident(
        &op,
        "BGP flapping on edge-02",
        "BGP sessions on edge-02 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let b_id = b["id"].as_str().unwrap().to_string();
    // Dispatch the outbox: the intel consumer runs duplicate
    // detection for the new-incident events.
    let dispatched = rpc.ok(
        "itsm.outbox.dispatch",
        json!({"sessionId": admin, "limit": 100}),
    );
    assert!(
        dispatched["dispatchedCount"].as_i64().unwrap() >= 2,
        "{dispatched}"
    );
    let list = rpc.ok(
        "intel.decision.list",
        json!({"sessionId": admin, "sourceRecordId": b_id}),
    );
    // Step 12: the consumer generates BOTH active use cases for the
    // new incident — duplicate detection AND triage classification —
    // one decision per (event, use case).
    assert_eq!(
        list["total"], 2,
        "two suggestions for the new incident (duplicate + classification): {list}"
    );
    let by_use_case = |uc: &str| {
        list["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["useCase"] == uc)
            .cloned()
    };
    let dup = by_use_case("incident.duplicate_detection").expect("duplicate decision");
    assert_eq!(dup["state"], "proposed");
    assert_eq!(dup["requestedBy"], "system:event");
    assert!(dup["triggerEventId"].as_str().is_some());
    assert_eq!(dup["result"]["candidates"][0]["recordId"], a["id"]);
    let cls = by_use_case("incident.classification").expect("classification decision");
    assert_eq!(cls["state"], "proposed");
    assert_eq!(cls["requestedBy"], "system:event");
    assert_eq!(cls["result"]["choice"], "network.routing-switching");
    // Second dispatch: idempotent — no duplicate decision per use case.
    rpc.ok(
        "itsm.outbox.dispatch",
        json!({"sessionId": admin, "limit": 100}),
    );
    let list2 = rpc.ok(
        "intel.decision.list",
        json!({"sessionId": admin, "sourceRecordId": b_id}),
    );
    assert_eq!(list2["total"], 2);
    // A dissimilar new incident generates no decision at all.
    let c = rpc.incident(
        &op,
        "Printer jam on floor 3",
        "The office printer keeps jamming when printing large jobs.",
        "other",
    );
    rpc.ok(
        "itsm.outbox.dispatch",
        json!({"sessionId": admin, "limit": 100}),
    );
    let list3 = rpc.ok(
        "intel.decision.list",
        json!({"sessionId": admin, "sourceRecordId": c["id"]}),
    );
    assert_eq!(list3["total"], 0);
}

#[test]
fn unredactable_record_fails_the_decision_not_the_engine() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    let inc = rpc.incident(
        &op,
        "Key pasted into ticket",
        "-----BEGIN PRIVATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASC\n(no END line)",
        "other",
    );
    let id = inc["id"].as_str().unwrap();
    // On-demand: a stored `failed` decision, not an engine error —
    // and no unredacted content anywhere in the response.
    let dec = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "useCase": "incident.classification", "recordType": "incident", "recordId": id, "recordVersion": 1}),
    );
    assert_eq!(dec["state"], "failed");
    assert_eq!(dec["validationStatus"], "failed");
    assert!(!dec.to_string().contains("MIIEvgIBADANBgkqhkiG9w0BAQEFAASC"));
    // The intel consumer dead-letters the event instead of leaking.
    let _ = rpc.ok(
        "itsm.outbox.dispatch",
        json!({"sessionId": admin, "limit": 100}),
    );
    let dlq = rpc.ok("events.dlq.list", json!({"sessionId": admin}));
    let intel_dead: Vec<&Value> = dlq
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["consumer"] == "intel")
        .collect();
    assert_eq!(intel_dead.len(), 1, "poison record must dead-letter: {dlq}");
    let list = rpc.ok(
        "intel.decision.list",
        json!({"sessionId": admin, "sourceRecordId": id}),
    );
    assert_eq!(
        list["total"], 1,
        "only the on-demand failed decision exists"
    );
}
