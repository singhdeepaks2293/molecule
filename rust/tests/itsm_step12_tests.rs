//! Integration tests for ITSM Step 12 (advanced intelligence) over
//! the real stdio NDJSON JSON-RPC transport, against a fresh
//! throwaway data dir per test. No stub server, no network, no real
//! models, no ONNX Runtime: the only provider that answers is the
//! deterministic rules provider; Laya/ONNX comparisons and
//! calibrations are verified as honestly `blocked`, never faked as
//! evaluated.
//!
//! Covered end to end:
//! - per-use-case thresholds: get defaults, set round-trip with
//!   previous values, validation (unknown key, out-of-range,
//!   wrong-use-case key, empty), intel:admin gating
//! - triage classification end to end: request → suggestion →
//!   feedback (never auto-applies: the source record is unchanged)
//!   → evaluation → feedback summary (new-since-evaluation counts
//!   and the re-evaluation recommendation)
//! - event consumer: a new incident gets BOTH a duplicate and a
//!   classification suggestion, idempotent per (event, use case);
//!   a dissimilar incident gets none
//! - model comparison: rules baseline vs blocked providers on the
//!   same held-out data, margins honest (rules 0, blocked NULL),
//!   change.risk and train-split refusals, intel:admin gating
//! - calibration fitting: duplicate fit on calibration-split data
//!   (temperature in the grid, ECE never worsens), classification
//!   not-applicable, laya-onnx blocked, held-out refused
//! - change-risk gate: verdict refused with per-condition evidence
//!   on a fresh database; gate reads need only a valid session,
//!   running the gate needs intel:admin
//! - threshold changes are real: minKeywordHits 2 makes a
//!   single-stem classification abstain; back to 1 it decides
//! - model rollback: register → evaluate → approve (SoD) →
//!   activate → rollback re-activates the previous version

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
            std::env::temp_dir().join(format!("molecule-step12-test-{}-{n}", std::process::id()));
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

fn dataset_with_rows(
    rpc: &mut Rpc,
    admin: &str,
    use_case: &str,
    split: &str,
    rows: &[(String, Value)],
) -> String {
    let ds = rpc.ok(
        "intel.dataset.create",
        json!({"sessionId": admin, "useCase": use_case, "split": split, "provenance": {"source": "step12 test fixture"}}),
    );
    let ds_id = ds["datasetId"].as_str().unwrap().to_string();
    for (record_id, label) in rows {
        rpc.ok(
            "intel.dataset.addRow",
            json!({"sessionId": admin, "datasetId": ds_id, "recordType": "incident", "recordId": record_id, "label": label}),
        );
    }
    ds_id
}

// ---------------------------------------------------------------------------
// Per-use-case thresholds
// ---------------------------------------------------------------------------

#[test]
fn thresholds_get_set_round_trip_and_validation() {
    let mut rpc = Rpc::new();
    let (admin, op, ro, _admin2) = rpc.users();
    // Seeded defaults (Step 9 constants; change.risk gate defaults
    // from migration v14).
    let dup = rpc.ok(
        "intel.usecase.thresholds.get",
        json!({"sessionId": admin, "useCase": "incident.duplicate_detection"}),
    );
    assert_eq!(dup["thresholds"]["minSimilarity"], 0.35);
    assert_eq!(dup["thresholds"]["maxCandidates"], 5);
    let cls = rpc.ok(
        "intel.usecase.thresholds.get",
        json!({"sessionId": admin, "useCase": "incident.classification"}),
    );
    assert_eq!(cls["thresholds"]["minKeywordHits"], 1);
    let risk = rpc.ok(
        "intel.usecase.thresholds.get",
        json!({"sessionId": admin, "useCase": "change.risk"}),
    );
    assert_eq!(risk["status"], "gated");
    assert_eq!(risk["thresholds"]["minHistoryPerClass"], 30);
    // A read-only user may read thresholds (no record text).
    let ro_dup = rpc.ok(
        "intel.usecase.thresholds.get",
        json!({"sessionId": ro, "useCase": "incident.duplicate_detection"}),
    );
    assert_eq!(ro_dup["thresholds"]["minSimilarity"], 0.35);
    // Round-trip with previous values reported.
    let set = rpc.ok(
        "intel.usecase.thresholds.set",
        json!({"sessionId": admin, "useCase": "incident.duplicate_detection", "thresholds": {"minSimilarity": 0.5}}),
    );
    assert_eq!(set["thresholds"]["minSimilarity"], 0.5);
    assert_eq!(set["previousThresholds"]["minSimilarity"], 0.35);
    assert_eq!(set["thresholds"]["maxCandidates"], 5, "unset keys survive");
    let again = rpc.ok(
        "intel.usecase.thresholds.get",
        json!({"sessionId": admin, "useCase": "incident.duplicate_detection"}),
    );
    assert_eq!(again["thresholds"]["minSimilarity"], 0.5);
    // Validation: out of range, unknown key, wrong-use-case key, empty.
    for (use_case, thresholds) in [
        (
            "incident.duplicate_detection",
            json!({"minSimilarity": 0.0}),
        ),
        (
            "incident.duplicate_detection",
            json!({"minSimilarity": 1.5}),
        ),
        ("incident.duplicate_detection", json!({"maxCandidates": 21})),
        ("incident.classification", json!({"minSimilarity": 0.5})),
        ("incident.classification", json!({"minKeywordHits": 6})),
        ("incident.duplicate_detection", json!({"bogus": 1})),
        ("incident.duplicate_detection", json!({})),
    ] {
        let (code, _) = rpc.err(
            "intel.usecase.thresholds.set",
            json!({"sessionId": admin, "useCase": use_case, "thresholds": thresholds}),
        );
        assert_eq!(code, "VALIDATION_FAILED", "{use_case} {thresholds}");
    }
    // Unknown use case; non-admin cannot set.
    let (code, _) = rpc.err(
        "intel.usecase.thresholds.get",
        json!({"sessionId": admin, "useCase": "nope.nope"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let (code, _) = rpc.err(
        "intel.usecase.thresholds.set",
        json!({"sessionId": op, "useCase": "incident.duplicate_detection", "thresholds": {"minSimilarity": 0.4}}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
}

// ---------------------------------------------------------------------------
// Triage classification end to end
// ---------------------------------------------------------------------------

#[test]
fn classification_end_to_end_request_feedback_evaluation() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    // Request: the rules provider suggests the category the title
    // points at, even though the record was filed as "other".
    let inc = rpc.incident(
        &op,
        "BGP flapping on edge-01",
        "BGP sessions flap every few minutes, routes drop.",
        "other",
    );
    let inc_id = inc["id"].as_str().unwrap().to_string();
    let dec = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "recordType": "incident", "recordId": inc_id, "recordVersion": 1, "useCase": "incident.classification"}),
    );
    assert_eq!(dec["state"], "proposed");
    assert_eq!(dec["result"]["choice"], "network.routing-switching");
    // Feedback: accepted. The source record is NOT changed by
    // feedback — applying a suggestion stays a separate, human,
    // permission-checked ITSM action.
    let dec_id = dec["decisionId"].as_str().unwrap().to_string();
    let fb = rpc.ok(
        "intel.feedback.record",
        json!({"sessionId": op, "decisionId": dec_id, "finalDecision": "accepted"}),
    );
    assert_eq!(fb["humanDecision"], "accepted");
    let got = rpc.ok(
        "itsm.incident.get",
        json!({"sessionId": op, "number": inc["number"]}),
    );
    assert_eq!(got["category"], "other", "feedback must never auto-apply");
    // Evaluation on the held-out fixture reproduces the Step 9
    // baseline (macroF1 0.857, abstention 1/7).
    let fixture = classification_fixture(&mut rpc, &op);
    let rows: Vec<(String, Value)> = fixture
        .iter()
        .map(|(id, c)| (id.clone(), json!({"category": c})))
        .collect();
    let held_id = dataset_with_rows(
        &mut rpc,
        &admin,
        "incident.classification",
        "held-out",
        &rows,
    );
    let ev = rpc.ok(
        "intel.evaluation.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "modelId": "rules-classification", "version": "1.0.0", "datasetId": held_id}),
    );
    assert_eq!(ev["passed"], true);
    assert!((ev["metrics"]["macroF1"].as_f64().unwrap() - 0.857).abs() < 0.01);
    // Feedback summary: the accepted feedback predates the
    // evaluation, so nothing is new since it.
    let sum = rpc.ok("intel.feedback.summary", json!({"sessionId": admin}));
    let cls = sum["perUseCase"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["useCase"] == "incident.classification")
        .expect("classification summary");
    assert_eq!(cls["feedback"], 1);
    assert_eq!(cls["accepted"], 1);
    assert_eq!(cls["newFeedbackSinceLastEvaluation"], 0);
    assert!(cls["recommendation"]
        .as_str()
        .unwrap()
        .contains("No new feedback"));
    // The summary compares second-precision timestamps, so wait
    // past a second boundary: feedback recorded in the same second
    // as the evaluation is not "new since" it.
    std::thread::sleep(std::time::Duration::from_millis(1200));
    let model = sum["perModel"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["modelId"] == "rules-classification")
        .expect("rules-classification model summary");
    assert_eq!(model["feedback"], 1);
    // A second feedback recorded AFTER the evaluation is new since it.
    let inc2 = rpc.incident(
        &op,
        "VPN tunnel drops every hour",
        "The tunnel drops and re-establishes hourly.",
        "other",
    );
    let dec2 = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "recordType": "incident", "recordId": inc2["id"], "recordVersion": 1, "useCase": "incident.classification"}),
    );
    rpc.ok(
        "intel.feedback.record",
        json!({"sessionId": op, "decisionId": dec2["decisionId"], "finalDecision": "rejected", "correctionReason": "wrong_category"}),
    );
    let sum2 = rpc.ok("intel.feedback.summary", json!({"sessionId": admin}));
    let cls2 = sum2["perUseCase"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["useCase"] == "incident.classification")
        .unwrap();
    assert_eq!(cls2["feedback"], 2);
    assert_eq!(cls2["rejected"], 1);
    assert_eq!(cls2["newFeedbackSinceLastEvaluation"], 1);
    assert!(cls2["recommendation"]
        .as_str()
        .unwrap()
        .contains("re-run intel.evaluation.run"));
    assert!(sum2["note"]
        .as_str()
        .unwrap()
        .contains("never auto-applies"));
    // Non-admin cannot read the summary.
    let (code, _) = rpc.err("intel.feedback.summary", json!({"sessionId": op}));
    assert_eq!(code, "PERMISSION_DENIED");
}

// ---------------------------------------------------------------------------
// Event consumer: both use cases
// ---------------------------------------------------------------------------

#[test]
fn event_consumer_generates_both_use_cases_idempotently() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    let a = rpc.incident(
        &op,
        "BGP flapping on edge-01",
        "BGP sessions on edge-01 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let a_id = a["id"].as_str().unwrap().to_string();
    rpc.ok(
        "itsm.outbox.dispatch",
        json!({"sessionId": admin, "limit": 100}),
    );
    // No twin yet: classification proposes, duplicate stores nothing.
    let list_a = rpc.ok(
        "intel.decision.list",
        json!({"sessionId": admin, "sourceRecordId": a_id}),
    );
    assert_eq!(list_a["total"], 1, "{list_a}");
    assert_eq!(list_a["decisions"][0]["useCase"], "incident.classification");
    assert_eq!(list_a["decisions"][0]["requestedBy"], "system:event");
    // The twin arrives: its created-event finds the first incident
    // as a duplicate AND classifies itself.
    let b = rpc.incident(
        &op,
        "BGP flapping on edge-02",
        "BGP sessions on edge-02 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let b_id = b["id"].as_str().unwrap().to_string();
    rpc.ok(
        "itsm.outbox.dispatch",
        json!({"sessionId": admin, "limit": 100}),
    );
    let list_b = rpc.ok(
        "intel.decision.list",
        json!({"sessionId": admin, "sourceRecordId": b_id}),
    );
    assert_eq!(list_b["total"], 2, "{list_b}");
    // The first incident is NOT revisited: its event was already
    // dispatched before the twin existed.
    let list_a2 = rpc.ok(
        "intel.decision.list",
        json!({"sessionId": admin, "sourceRecordId": a_id}),
    );
    assert_eq!(list_a2["total"], 1);
    // Re-dispatch: idempotent per (event, use case).
    rpc.ok(
        "itsm.outbox.dispatch",
        json!({"sessionId": admin, "limit": 100}),
    );
    let list_b2 = rpc.ok(
        "intel.decision.list",
        json!({"sessionId": admin, "sourceRecordId": b_id}),
    );
    assert_eq!(list_b2["total"], 2);
    // A dissimilar incident generates nothing: no duplicate
    // candidates, and the classifier abstains instead of guessing.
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
    let list_c = rpc.ok(
        "intel.decision.list",
        json!({"sessionId": admin, "sourceRecordId": c["id"]}),
    );
    assert_eq!(list_c["total"], 0);
}

// ---------------------------------------------------------------------------
// Model comparison
// ---------------------------------------------------------------------------

#[test]
fn compare_rules_vs_blocked_providers_on_held_out_data() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    let fixture = classification_fixture(&mut rpc, &op);
    let rows: Vec<(String, Value)> = fixture
        .iter()
        .map(|(id, c)| (id.clone(), json!({"category": c})))
        .collect();
    let held_id = dataset_with_rows(
        &mut rpc,
        &admin,
        "incident.classification",
        "held-out",
        &rows,
    );
    let cmp = rpc.ok(
        "intel.compare.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "datasetId": held_id}),
    );
    assert_eq!(cmp["comparisonId"], "CM-000001");
    assert_eq!(cmp["baselineProvider"], "rules");
    let providers = cmp["results"]["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 3);
    let rules = providers
        .iter()
        .find(|p| p["providerId"] == "rules")
        .unwrap();
    assert_eq!(rules["status"], "completed");
    assert!((rules["headlineF1"].as_f64().unwrap() - 0.857).abs() < 0.01);
    assert_eq!(rules["marginVsBaseline"], 0.0);
    assert_eq!(rules["passed"], true);
    assert_eq!(rules["rowsEvaluated"], 7);
    for stub in ["laya-onnx", "onnx-local"] {
        let p = providers.iter().find(|p| p["providerId"] == stub).unwrap();
        assert_eq!(p["status"], "blocked", "{stub}");
        assert_eq!(p["metrics"], Value::Null, "{stub} must have no metrics");
        assert_eq!(p["headlineF1"], Value::Null);
        assert_eq!(p["marginVsBaseline"], Value::Null);
        assert!(
            p["blockedReason"]
                .as_str()
                .unwrap()
                .contains("Not configured"),
            "{stub}"
        );
    }
    assert!(cmp["notes"]
        .as_str()
        .unwrap()
        .contains("Baseline is the rules provider"));
    // List/get round-trip; intel.status carries the Step 12 counts.
    let list = rpc.ok("intel.compare.list", json!({"sessionId": admin}));
    assert_eq!(list["total"], 1);
    let got = rpc.ok(
        "intel.compare.get",
        json!({"sessionId": admin, "comparisonId": "CM-000001"}),
    );
    assert_eq!(got["comparisonId"], "CM-000001");
    let full = rpc.ok("intel.status", json!({"sessionId": admin}));
    assert_eq!(full["counts"]["comparisons"], 1);
    // Rules-only comparison still reports the baseline margin.
    let cmp2 = rpc.ok(
        "intel.compare.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "datasetId": held_id, "providers": ["rules"]}),
    );
    assert_eq!(cmp2["comparisonId"], "CM-000002");
    // Refusals: gated use case, train split, unknown provider, non-admin.
    let (code, _) = rpc.err(
        "intel.compare.run",
        json!({"sessionId": admin, "useCase": "change.risk", "datasetId": held_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let fresh = rpc.incident(
        &op,
        "VPN tunnel drops every hour",
        "The tunnel drops and re-establishes hourly.",
        "network.vpn",
    );
    let train_id = dataset_with_rows(
        &mut rpc,
        &admin,
        "incident.classification",
        "train",
        &[(
            fresh["id"].as_str().unwrap().to_string(),
            json!({"category": "network.vpn"}),
        )],
    );
    let (code, _) = rpc.err(
        "intel.compare.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "datasetId": train_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let (code, _) = rpc.err(
        "intel.compare.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "datasetId": held_id, "providers": ["nope"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let (code, _) = rpc.err(
        "intel.compare.run",
        json!({"sessionId": op, "useCase": "incident.classification", "datasetId": held_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
}

// ---------------------------------------------------------------------------
// Calibration fitting
// ---------------------------------------------------------------------------

#[test]
fn calibration_fit_duplicate_and_classification_not_applicable() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    // Duplicate calibration fixture: two twin pairs + two singles
    // (6 scored rows — above the 5-row minimum).
    let t1 = rpc.incident(
        &op,
        "BGP flapping on edge-01",
        "BGP sessions on edge-01 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let t2 = rpc.incident(
        &op,
        "BGP flapping on edge-02",
        "BGP sessions on edge-02 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let t3 = rpc.incident(
        &op,
        "VPN tunnel drops every hour",
        "The tunnel drops and re-establishes hourly.",
        "network.vpn",
    );
    let t4 = rpc.incident(
        &op,
        "VPN tunnel keeps dropping",
        "The tunnel drops and reconnects every hour.",
        "network.vpn",
    );
    let t5 = rpc.incident(
        &op,
        "Printer jam on floor 3",
        "The office printer keeps jamming when printing large jobs.",
        "other",
    );
    let t6 = rpc.incident(
        &op,
        "Office plants need watering",
        "The ferns on the third floor look thirsty.",
        "other",
    );
    let cal_rows = vec![
        (
            t1["id"].as_str().unwrap().to_string(),
            json!({"duplicateOf": t2["id"]}),
        ),
        (
            t2["id"].as_str().unwrap().to_string(),
            json!({"duplicateOf": t1["id"]}),
        ),
        (
            t3["id"].as_str().unwrap().to_string(),
            json!({"duplicateOf": t4["id"]}),
        ),
        (
            t4["id"].as_str().unwrap().to_string(),
            json!({"duplicateOf": t3["id"]}),
        ),
        (
            t5["id"].as_str().unwrap().to_string(),
            json!({"duplicateOf": null}),
        ),
        (
            t6["id"].as_str().unwrap().to_string(),
            json!({"duplicateOf": null}),
        ),
    ];
    let cal_id = dataset_with_rows(
        &mut rpc,
        &admin,
        "incident.duplicate_detection",
        "calibration",
        &cal_rows,
    );
    let fit = rpc.ok(
        "intel.calibration.fit",
        json!({"sessionId": admin, "useCase": "incident.duplicate_detection", "datasetId": cal_id}),
    );
    assert_eq!(fit["calibrationId"], "CAL-000001");
    assert_eq!(fit["status"], "fitted");
    assert_eq!(fit["method"], "temperature-scaling-grid-v1");
    assert!(
        [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0].contains(&fit["temperature"].as_f64().unwrap())
    );
    assert!(fit["eceAfter"].as_f64().unwrap() <= fit["eceBefore"].as_f64().unwrap());
    assert_eq!(fit["rowsEvaluated"], 6);
    assert_eq!(fit["bins"].as_array().unwrap().len(), 5);
    assert!(fit["notes"]
        .as_str()
        .unwrap()
        .contains("NOT applied to live decisions"));
    // Classification carries no confidence: not-applicable, honestly.
    let fixture = classification_fixture(&mut rpc, &op);
    let cls_rows: Vec<(String, Value)> = fixture
        .iter()
        .map(|(id, c)| (id.clone(), json!({"category": c})))
        .collect();
    let cls_cal_id = dataset_with_rows(
        &mut rpc,
        &admin,
        "incident.classification",
        "calibration",
        &cls_rows,
    );
    let na = rpc.ok(
        "intel.calibration.fit",
        json!({"sessionId": admin, "useCase": "incident.classification", "datasetId": cls_cal_id}),
    );
    assert_eq!(na["status"], "not-applicable");
    assert_eq!(na["temperature"], Value::Null);
    assert_eq!(na["eceBefore"], Value::Null);
    // A not-configured provider fits nothing: recorded blocked.
    let blocked = rpc.ok(
        "intel.calibration.fit",
        json!({"sessionId": admin, "useCase": "incident.duplicate_detection", "datasetId": cal_id, "providerId": "laya-onnx"}),
    );
    assert_eq!(blocked["status"], "blocked");
    assert!(blocked["blockedReason"]
        .as_str()
        .unwrap()
        .contains("OPEN-9-1"));
    assert_eq!(blocked["temperature"], Value::Null);
    // A held-out dataset is refused for fitting (S-20).
    let fresh_dup = rpc.incident(
        &op,
        "BGP flapping on edge-03",
        "BGP sessions on edge-03 flap every few minutes, routes drop.",
        "network.routing-switching",
    );
    let held_id = dataset_with_rows(
        &mut rpc,
        &admin,
        "incident.duplicate_detection",
        "held-out",
        &[(
            fresh_dup["id"].as_str().unwrap().to_string(),
            json!({"duplicateOf": null}),
        )],
    );
    let (code, _) = rpc.err(
        "intel.calibration.fit",
        json!({"sessionId": admin, "useCase": "incident.duplicate_detection", "datasetId": held_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // List/get round-trip; non-admin cannot fit.
    let list = rpc.ok("intel.calibration.list", json!({"sessionId": admin}));
    assert_eq!(list["total"], 3);
    let got = rpc.ok(
        "intel.calibration.get",
        json!({"sessionId": admin, "calibrationId": "CAL-000001"}),
    );
    assert_eq!(got["status"], "fitted");
    let (code, _) = rpc.err(
        "intel.calibration.fit",
        json!({"sessionId": op, "useCase": "incident.duplicate_detection", "datasetId": cal_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
}

// ---------------------------------------------------------------------------
// Change-risk gate verdict
// ---------------------------------------------------------------------------

#[test]
fn changerisk_gate_refused_with_evidence_on_fresh_db() {
    let mut rpc = Rpc::new();
    let (admin, op, ro, _admin2) = rpc.users();
    let verdict = rpc.ok("intel.changerisk.gate", json!({"sessionId": admin}));
    assert_eq!(verdict["verdictId"], "GV-000001");
    assert_eq!(verdict["useCase"], "change.risk");
    assert_eq!(verdict["verdict"], "refused");
    let conditions = verdict["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 3);
    for c in conditions {
        assert_eq!(c["met"], false, "condition {} must be unmet", c["id"]);
    }
    assert_eq!(verdict["evidence"]["closedTotal"], 0);
    assert_eq!(verdict["evidence"]["requiredMinHistory"], 30);
    assert_eq!(verdict["evidence"]["passedEvaluations"], 0);
    assert_eq!(verdict["evidence"]["fittedCalibrations"], 0);
    assert_eq!(verdict["evidence"]["abstainedDecisions"], 0);
    assert!(verdict["notes"]
        .as_str()
        .unwrap()
        .contains("does not un-gate"));
    // Reads need only a valid session; running the gate needs admin.
    let list = rpc.ok("intel.changerisk.gate.list", json!({"sessionId": ro}));
    assert_eq!(list["total"], 1);
    let got = rpc.ok(
        "intel.changerisk.gate.get",
        json!({"sessionId": ro, "verdictId": "GV-000001"}),
    );
    assert_eq!(got["verdict"], "refused");
    let (code, _) = rpc.err("intel.changerisk.gate", json!({"sessionId": op}));
    assert_eq!(code, "PERMISSION_DENIED");
    let full = rpc.ok("intel.status", json!({"sessionId": admin}));
    assert_eq!(full["counts"]["gateVerdicts"], 1);
}

// ---------------------------------------------------------------------------
// Threshold changes are real behaviour
// ---------------------------------------------------------------------------

#[test]
fn threshold_change_makes_single_stem_classification_abstain() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    // "WiFi is down in the lobby": wifi (wireless, 1 hit) ties with
    // down (device-down, 1 hit); rule priority picks wireless.
    let inc = rpc.incident(
        &op,
        "WiFi is down in the lobby",
        "Guests cannot connect.",
        "other",
    );
    let inc_id = inc["id"].as_str().unwrap().to_string();
    let dec = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "recordType": "incident", "recordId": inc_id, "recordVersion": 1, "useCase": "incident.classification"}),
    );
    assert_eq!(dec["state"], "proposed");
    assert_eq!(dec["result"]["choice"], "network.wireless");
    // Raise the bar: one stem is no longer enough.
    rpc.ok(
        "intel.usecase.thresholds.set",
        json!({"sessionId": admin, "useCase": "incident.classification", "thresholds": {"minKeywordHits": 2}}),
    );
    let dec2 = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "recordType": "incident", "recordId": inc_id, "recordVersion": 1, "useCase": "incident.classification"}),
    );
    assert_eq!(dec2["state"], "abstained");
    assert!(dec2["result"]["abstention"]["detail"]
        .as_str()
        .unwrap()
        .contains("minKeywordHits"));
    // Lower it again: the suggestion returns.
    rpc.ok(
        "intel.usecase.thresholds.set",
        json!({"sessionId": admin, "useCase": "incident.classification", "thresholds": {"minKeywordHits": 1}}),
    );
    let dec3 = rpc.ok(
        "intel.decision.request",
        json!({"sessionId": op, "recordType": "incident", "recordId": inc_id, "recordVersion": 1, "useCase": "incident.classification"}),
    );
    assert_eq!(dec3["state"], "proposed");
    assert_eq!(dec3["result"]["choice"], "network.wireless");
}

// ---------------------------------------------------------------------------
// Model rollback (roadmap Step 12 exit criterion)
// ---------------------------------------------------------------------------

#[test]
fn model_rollback_restores_previous_rule_pack_version() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, admin2) = rpc.users();
    let fixture = classification_fixture(&mut rpc, &op);
    let rows: Vec<(String, Value)> = fixture
        .iter()
        .map(|(id, c)| (id.clone(), json!({"category": c})))
        .collect();
    let held_id = dataset_with_rows(
        &mut rpc,
        &admin,
        "incident.classification",
        "held-out",
        &rows,
    );
    // A second rule-pack version for the same use case.
    let model = rpc.ok(
        "intel.model.register",
        json!({"sessionId": admin, "modelId": "rules-classification", "version": "1.1.0", "useCase": "incident.classification", "kind": "rule_based", "runtime": "rules", "owner": "admin", "trainingProvenance": {"source": "in-tree rules"}, "limitations": "step12 rollback test version"}),
    );
    assert_eq!(model["status"], "proposed");
    let ev = rpc.ok(
        "intel.evaluation.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "modelId": "rules-classification", "version": "1.1.0", "datasetId": held_id}),
    );
    assert_eq!(ev["passed"], true);
    let ev_id = ev["evaluationId"].as_str().unwrap().to_string();
    // Owner cannot approve their own model (separation of duties).
    let (code, _) = rpc.err(
        "intel.model.approve",
        json!({"sessionId": admin, "modelId": "rules-classification", "version": "1.1.0", "evaluationId": ev_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let approved = rpc.ok(
        "intel.model.approve",
        json!({"sessionId": admin2, "modelId": "rules-classification", "version": "1.1.0", "evaluationId": ev_id}),
    );
    assert_eq!(approved["status"], "approved");
    // Activation supersedes the seeded v1.0.0 card.
    let active = rpc.ok(
        "intel.model.activate",
        json!({"sessionId": admin2, "modelId": "rules-classification", "version": "1.1.0"}),
    );
    assert_eq!(active["status"], "active");
    let seeded = rpc.ok(
        "intel.model.get",
        json!({"sessionId": admin, "modelId": "rules-classification", "version": "1.0.0"}),
    );
    assert_eq!(seeded["status"], "deprecated");
    // Rollback re-activates v1.0.0 and deprecates v1.1.0.
    let rolled = rpc.ok(
        "intel.model.rollback",
        json!({"sessionId": admin2, "modelId": "rules-classification", "version": "1.0.0", "reason": "Step 12 rollback test: v1.1.0 underperforms in review."}),
    );
    assert_eq!(rolled["status"], "active");
    let old = rpc.ok(
        "intel.model.get",
        json!({"sessionId": admin, "modelId": "rules-classification", "version": "1.1.0"}),
    );
    assert_eq!(old["status"], "deprecated");
}
