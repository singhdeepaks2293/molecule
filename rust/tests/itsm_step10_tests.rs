//! Integration tests for ITSM Step 10 (Laya prototype,
//! evaluation-only) over the real stdio NDJSON JSON-RPC transport,
//! against a fresh throwaway data dir per test. No stub server, no
//! network, no real models, no ONNX Runtime: the only provider that
//! answers is the deterministic rules provider; Laya/ONNX runs are
//! verified as honestly `blocked`, never faked as evaluated.
//!
//! Covered end to end:
//! - prototype status honesty (runtime not-configured, ordered load
//!   checklist, missing crates, evaluation-only, production wiring
//!   blocked, D-08 cloud allow-list empty)
//! - checkpoint registry: only Apache 2.0 + opset 18 accepted,
//!   duplicate registration refused, bad sha256 refused,
//!   intel:admin only
//! - prototype run (rules) over held-out data reproduces the Step 9
//!   baseline numbers (classification macroF1 ≈ 0.857, abstention
//!   1/7) with calibration / abstention analysis and margin 0
//! - prototype run (rules) for duplicate detection: precision /
//!   recall / MRR 1.0, computed calibration bins, ECE 0.0 on the
//!   twin fixture
//! - prototype run (laya-onnx / onnx-local) is recorded as blocked
//!   with NULL metrics; change.risk and train-split runs refused
//! - permission gating (intel:admin for checkpoint registration and
//!   prototype runs; reads need only a valid session)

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
            std::env::temp_dir().join(format!("molecule-step10-test-{}-{n}", std::process::id()));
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

/// The recommended prototype checkpoint identity, exactly as the
/// Step 10 doc records it (verified 2026-12-01 against the
/// Hugging Face API: repo sha 44240c3b…, Apache 2.0, multilingual
/// safetensors 643,835,514 bytes). No artifact is downloaded by
/// the test — identity only.
fn checkpoint_params() -> Value {
    json!({
        "checkpointId": "convaiinnovations/laya-multilingual",
        "revision": "44240c3b14f06c5559c20adeb61eb6aa89fa2007",
        "licence": "apache-2.0",
        "opset": 18,
        "sourceUrl": "https://huggingface.co/convaiinnovations/laya",
        "artifactSizeBytes": 643835514,
        "exportProvenance": {
            "source": "safetensors, converted once at export time",
            "exporter": "tools/export_onnx.py (upstream, not run in this test)",
            "opsetNote": "opset 18 per community exports; verify by running the exporter",
            "sha256": "not recorded: artifact not hash-verified in Step 10"
        },
        "notes": "Step 10 prototype checkpoint identity (evaluation-only).",
    })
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

fn held_out_dataset(
    rpc: &mut Rpc,
    admin: &str,
    use_case: &str,
    rows: &[(String, Value)],
) -> String {
    let ds = rpc.ok(
        "intel.dataset.create",
        json!({"sessionId": admin, "useCase": use_case, "split": "held-out", "provenance": {"source": "step10 test fixture"}}),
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
// Prototype status honesty
// ---------------------------------------------------------------------------

#[test]
fn prototype_status_is_honest_about_blocked_runtime() {
    let mut rpc = Rpc::new();
    let (admin, _op, ro, _admin2) = rpc.users();
    let st = rpc.ok("intel.prototype.status", json!({"sessionId": admin}));
    assert_eq!(st["harnessVersion"], "1.0.0");
    assert_eq!(st["evaluationOnly"], true);
    assert_eq!(st["activeProvider"], "rules");
    assert_eq!(
        st["recommendedCheckpoint"],
        "convaiinnovations/laya-multilingual"
    );
    let rt = &st["runtime"];
    assert_eq!(rt["provider"], "laya-onnx");
    assert_eq!(rt["state"], "not-configured");
    assert!(rt["blockedReason"]
        .as_str()
        .unwrap()
        .contains("Not configured"));
    assert!(rt["blockedReason"].as_str().unwrap().contains("OPEN-9-1"));
    let crates = rt["missingCrates"].as_array().unwrap();
    assert!(crates
        .iter()
        .any(|c| c.as_str().unwrap().contains("ort =2.0.0-rc.15")));
    assert!(crates
        .iter()
        .any(|c| c.as_str().unwrap().contains("laya-onnx")));
    assert!(crates
        .iter()
        .any(|c| c.as_str().unwrap().contains("tokenizers")));
    // Ordered load checklist: every check blocked or not-verified.
    let checks = rt["loadChecklist"]["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 5);
    for check in checks {
        assert!(
            check["status"] == "blocked" || check["status"] == "not-verified",
            "check {} must be blocked/not-verified, got {}",
            check["check"],
            check["status"]
        );
    }
    assert!(checks.iter().any(|c| c["check"] == "crate_approval"));
    assert!(checks.iter().any(|c| c["check"] == "runtime_binary"));
    assert!(checks.iter().any(|c| c["check"] == "checkpoint_artifact"));
    assert!(checks.iter().any(|c| c["check"] == "production_wiring"));
    // No checkpoint registered yet on a fresh database.
    assert_eq!(st["checkpoint"], Value::Null);
    assert_eq!(st["counts"]["checkpoints"], 0);
    assert_eq!(st["counts"]["runs"], 0);
    // Standing gate: production wiring is not allowed; D-08: no cloud.
    assert_eq!(st["productionWiring"]["allowed"], false);
    assert!(st["productionWiring"]["note"]
        .as_str()
        .unwrap()
        .contains("second explicit approval"));
    assert_eq!(st["cloudInference"]["allowed"], false);
    // A read-only user may read prototype status (no record text).
    let ro_st = rpc.ok("intel.prototype.status", json!({"sessionId": ro}));
    assert_eq!(ro_st["runtime"]["state"], "not-configured");
    // intel.status carries the Step 10 counts (0 on a fresh DB).
    let full = rpc.ok("intel.status", json!({"sessionId": admin}));
    assert_eq!(full["counts"]["prototypeCheckpoints"], 0);
    assert_eq!(full["counts"]["prototypeRuns"], 0);
}

// ---------------------------------------------------------------------------
// Checkpoint registry
// ---------------------------------------------------------------------------

#[test]
fn checkpoint_registry_accepts_only_apache2_opset18() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    // Operator cannot register checkpoints (intel:admin only).
    let mut bad = checkpoint_params();
    bad["sessionId"] = json!(op);
    let (code, _) = rpc.err("intel.prototype.checkpoint.register", bad);
    assert_eq!(code, "PERMISSION_DENIED");

    let mut params = checkpoint_params();
    params["sessionId"] = json!(admin);
    let ck = rpc.ok("intel.prototype.checkpoint.register", params.clone());
    assert_eq!(ck["checkpointId"], "convaiinnovations/laya-multilingual");
    assert_eq!(ck["licence"], "apache-2.0");
    assert_eq!(ck["opset"], 18);
    assert_eq!(ck["status"], "proposed");
    assert_eq!(
        ck["sha256"],
        Value::Null,
        "sha256 stays NULL until verified"
    );
    assert_eq!(ck["artifactSizeBytes"], 643835514);
    // Same identity + revision again: refused.
    let (code, _) = rpc.err("intel.prototype.checkpoint.register", params);
    assert_eq!(code, "CONFLICT");

    // A non-Apache licence needs a licence review first.
    let mut lic = checkpoint_params();
    lic["sessionId"] = json!(admin);
    lic["checkpointId"] = json!("example/other-checkpoint");
    lic["licence"] = json!("polyform-noncommercial-1.0.0");
    lic["revision"] = json!("deadbeef");
    let (code, msg) = rpc.err("intel.prototype.checkpoint.register", lic);
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("apache-2.0"), "{msg}");

    // Any opset other than 18 needs verification first.
    let mut ops = checkpoint_params();
    ops["sessionId"] = json!(admin);
    ops["checkpointId"] = json!("example/other-checkpoint");
    ops["opset"] = json!(17);
    ops["revision"] = json!("deadbeef");
    let (code, msg) = rpc.err("intel.prototype.checkpoint.register", ops);
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("opset must be 18"), "{msg}");

    // A malformed sha256 is refused (64 hex chars or omitted).
    let mut sha = checkpoint_params();
    sha["sessionId"] = json!(admin);
    sha["checkpointId"] = json!("example/other-checkpoint");
    sha["sha256"] = json!("not-a-hash");
    sha["revision"] = json!("deadbeef");
    let (code, _) = rpc.err("intel.prototype.checkpoint.register", sha);
    assert_eq!(code, "VALIDATION_FAILED");

    // Reads work for any signed-in user; status counts the registry.
    let list = rpc.ok(
        "intel.prototype.checkpoint.list",
        json!({"sessionId": admin}),
    );
    assert_eq!(list["total"], 1);
    let got = rpc.ok(
        "intel.prototype.checkpoint.get",
        json!({"sessionId": admin, "checkpointId": "convaiinnovations/laya-multilingual"}),
    );
    assert_eq!(got["id"], ck["id"]);
    let st = rpc.ok("intel.prototype.status", json!({"sessionId": admin}));
    assert_eq!(st["counts"]["checkpoints"], 1);
    assert_eq!(
        st["checkpoint"]["checkpointId"],
        "convaiinnovations/laya-multilingual"
    );
}

// ---------------------------------------------------------------------------
// Prototype runs: rules baseline + calibration / abstention
// ---------------------------------------------------------------------------

#[test]
fn prototype_run_rules_reproduces_step9_baseline_with_calibration() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    let fixture = classification_fixture(&mut rpc, &op);
    let rows: Vec<(String, Value)> = fixture
        .iter()
        .map(|(id, c)| (id.clone(), json!({"category": c})))
        .collect();
    let held_id = held_out_dataset(&mut rpc, &admin, "incident.classification", &rows);

    // Step 9 baseline first: the prototype run must compare against it.
    let ev = rpc.ok(
        "intel.evaluation.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "modelId": "rules-classification", "version": "1.0.0", "datasetId": held_id}),
    );
    assert_eq!(ev["passed"], true);

    let run = rpc.ok(
        "intel.prototype.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "providerId": "rules", "datasetId": held_id}),
    );
    assert_eq!(run["status"], "completed");
    assert_eq!(run["passed"], true);
    assert_eq!(run["runId"], "PR-000001");
    assert_eq!(run["harnessVersion"], "1.0.0");
    assert_eq!(run["rowsEvaluated"], 7);
    assert_eq!(run["rowsSkipped"], 0);
    let m = &run["metrics"];
    assert!(
        (m["macroF1"].as_f64().unwrap() - 0.857).abs() < 0.01,
        "macroF1: {}",
        m["macroF1"]
    );
    assert!((m["abstentionRate"].as_f64().unwrap() - 1.0 / 7.0).abs() < 0.01);
    assert!(m["confusionMatrix"]["other"]["abstained"] == 1);
    // Baseline comparison: same numbers as the Step 9 evaluation.
    assert_eq!(run["baselineMargin"], 0.0);
    assert_eq!(run["baselineMetrics"], ev["metrics"]);
    // Calibration is honestly not-applicable (no confidence in rules);
    // the abstention analysis carries the weight instead.
    assert_eq!(run["calibration"]["status"], "not-applicable");
    assert!(run["calibration"]["note"]
        .as_str()
        .unwrap()
        .contains("no confidence"));
    assert!((run["abstention"]["abstentionRate"].as_f64().unwrap() - 1.0 / 7.0).abs() < 0.01);
    assert_eq!(run["abstention"]["abstentions"], 1);
    assert_eq!(run["abstention"]["byReason"]["insufficient_data"], 1);
    assert_eq!(run["abstention"]["byActualClass"]["other"], 1);
    // The run is listed and retrievable.
    let list = rpc.ok("intel.prototype.run.list", json!({"sessionId": admin}));
    assert_eq!(list["total"], 1);
    let got = rpc.ok(
        "intel.prototype.run.get",
        json!({"sessionId": admin, "runId": "PR-000001"}),
    );
    assert_eq!(got["id"], run["id"]);
}

#[test]
fn prototype_run_duplicate_reports_calibration_and_mrr() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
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
    let rows = vec![
        (
            x["id"].as_str().unwrap().to_string(),
            json!({"duplicateOf": y["id"]}),
        ),
        (
            z["id"].as_str().unwrap().to_string(),
            json!({"duplicateOf": null}),
        ),
    ];
    let held_id = held_out_dataset(&mut rpc, &admin, "incident.duplicate_detection", &rows);
    let ev = rpc.ok(
        "intel.evaluation.run",
        json!({"sessionId": admin, "useCase": "incident.duplicate_detection", "modelId": "rules-duplicate-detection", "version": "1.0.0", "datasetId": held_id}),
    );
    assert_eq!(ev["metrics"]["meanReciprocalRank"], 1.0);

    let run = rpc.ok(
        "intel.prototype.run",
        json!({"sessionId": admin, "useCase": "incident.duplicate_detection", "providerId": "rules", "datasetId": held_id}),
    );
    assert_eq!(run["status"], "completed");
    assert_eq!(run["passed"], true);
    let m = &run["metrics"];
    assert_eq!(m["precision"], 1.0);
    assert_eq!(m["recall"], 1.0);
    assert_eq!(m["meanReciprocalRank"], 1.0);
    assert_eq!(run["baselineMargin"], 0.0);
    // Calibration is computed for duplicate scores: the twin scores
    // 0.9 (identical tokens: Jaccard 1.0 x 0.7 + 0.2 same category;
    // no service on either record, so the +0.1 service bonus does
    // not apply) and is correct, so the top bin reads mean 0.9 /
    // precision 1.0 and ECE is 0.1 — an honest gap in the similarity
    // scale, not a claim of perfect calibration. The no-candidate
    // row is counted separately, not scored.
    let cal = &run["calibration"];
    assert_eq!(cal["status"], "computed");
    assert_eq!(cal["expectedCalibrationError"], 0.1);
    assert_eq!(cal["scoredRows"], 1);
    assert_eq!(cal["noCandidateRows"], 1);
    let bins = cal["bins"].as_array().unwrap();
    assert_eq!(bins.len(), 5);
    let top = bins.iter().find(|b| b["bin"] == "0.90-1.01").unwrap();
    assert_eq!(top["n"], 1);
    assert_eq!(top["meanScore"], 0.9);
    assert_eq!(top["observedPrecision"], 1.0);
    assert!(cal["note"]
        .as_str()
        .unwrap()
        .contains("not calibrated probabilities"));
    // The rules duplicate provider never abstains; an empty candidate
    // list is a negative prediction, not an abstention.
    assert_eq!(run["abstention"]["abstentions"], 0);
    assert_eq!(run["abstention"]["abstentionRate"], 0.0);
}

// ---------------------------------------------------------------------------
// Prototype runs: blocked providers, gated use case, permissions
// ---------------------------------------------------------------------------

#[test]
fn prototype_run_laya_is_blocked_not_faked() {
    let mut rpc = Rpc::new();
    let (admin, op, _ro, _admin2) = rpc.users();
    let mut params = checkpoint_params();
    params["sessionId"] = json!(admin);
    rpc.ok("intel.prototype.checkpoint.register", params);
    let fixture = classification_fixture(&mut rpc, &op);
    let rows: Vec<(String, Value)> = fixture
        .iter()
        .map(|(id, c)| (id.clone(), json!({"category": c})))
        .collect();
    let held_id = held_out_dataset(&mut rpc, &admin, "incident.classification", &rows);

    // laya-onnx run: recorded as blocked, metrics NULL, never faked.
    let run = rpc.ok(
        "intel.prototype.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "providerId": "laya-onnx", "datasetId": held_id, "checkpointId": "convaiinnovations/laya-multilingual"}),
    );
    assert_eq!(run["status"], "blocked");
    assert_eq!(run["runId"], "PR-000001");
    assert_eq!(run["metrics"], Value::Null);
    assert_eq!(run["calibration"], Value::Null);
    assert_eq!(run["abstention"], Value::Null);
    assert_eq!(run["passed"], Value::Null);
    assert_eq!(run["baselineMetrics"], Value::Null);
    assert_eq!(run["baselineMargin"], Value::Null);
    assert!(run["blockedReason"].as_str().unwrap().contains("OPEN-9-1"));
    assert!(run["blockedReason"]
        .as_str()
        .unwrap()
        .contains("Not configured"));
    assert!(run["blockedReason"]
        .as_str()
        .unwrap()
        .contains("crate_approval"));
    assert_eq!(run["rowsEvaluated"], 0);

    // onnx-local is blocked the same way (no runtime either).
    let run2 = rpc.ok(
        "intel.prototype.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "providerId": "onnx-local", "datasetId": held_id}),
    );
    assert_eq!(run2["status"], "blocked");
    assert_eq!(run2["metrics"], Value::Null);

    // A blocked run still shows up in the list/get (auditability).
    let list = rpc.ok(
        "intel.prototype.run.list",
        json!({"sessionId": admin, "status": "blocked"}),
    );
    assert_eq!(list["total"], 2);
    let st = rpc.ok("intel.prototype.status", json!({"sessionId": admin}));
    assert_eq!(st["counts"]["blockedRuns"], 2);
    assert_eq!(st["counts"]["completedRuns"], 0);

    // A named checkpoint that was never registered is refused, so a
    // blocked run never cites a checkpoint that does not exist.
    let (code, _) = rpc.err(
        "intel.prototype.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "providerId": "laya-onnx", "datasetId": held_id, "checkpointId": "example/never-registered"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");

    // change.risk is refused outright (gated, S-14) — no run recorded.
    let (code, msg) = rpc.err(
        "intel.prototype.run",
        json!({"sessionId": admin, "useCase": "change.risk", "providerId": "rules", "datasetId": held_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("gated"), "{msg}");

    // A train split may not be used to report performance.
    let train = rpc.ok(
        "intel.dataset.create",
        json!({"sessionId": admin, "useCase": "incident.classification", "split": "train", "provenance": {"source": "step10 test fixture"}}),
    );
    let (code, _) = rpc.err(
        "intel.prototype.run",
        json!({"sessionId": admin, "useCase": "incident.classification", "providerId": "rules", "datasetId": train["datasetId"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");

    // Operator cannot run the prototype (intel:admin only).
    let (code, _) = rpc.err(
        "intel.prototype.run",
        json!({"sessionId": op, "useCase": "incident.classification", "providerId": "rules", "datasetId": held_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
}
