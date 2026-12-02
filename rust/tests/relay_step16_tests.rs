//! Integration tests for ITSM Step 16 (local Relay) over the real
//! stdio NDJSON JSON-RPC transport. Each test spawns a fresh engine
//! binary with its own temporary data directory, with the fake
//! worker (rust/tests/fake_relay_worker.py, stdlib only) wired via
//! MOLECULE_RELAY_WORKER + MOLECULE_RELAY_PYTHON — the engine
//! spawns the fake worker, signs job envelopes with the fd-3 HMAC
//! key, and verifies the fake worker's signed results, exactly as
//! it would the real worker. No device is ever contacted: the fake
//! worker returns canned ios-xe facts and ASCII evidence.
//!
//! Users: admin (Admin), op1 (Network Engineer-Operator), appr1
//! (Approver), ro1 (Read-Only). No UI, no Kafka producer, no new
//! crates.

use chrono::{Duration, Utc};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::Digest;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Absolute path to a python3 the engine may spawn as the Relay
/// runtime (MOLECULE_RELAY_PYTHON must name an existing file —
/// a bare "python3" fails the engine's existence check).
fn python3_path() -> String {
    if let Ok(out) = Command::new("which").arg("python3").output() {
        let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !p.is_empty() && std::path::Path::new(&p).exists() {
            return p;
        }
    }
    let fallback = "/usr/bin/python3";
    assert!(
        std::path::Path::new(fallback).exists(),
        "no python3 found (which python3 empty and {fallback} missing); the fake worker cannot run"
    );
    fallback.to_string()
}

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
        let dir =
            std::env::temp_dir().join(format!("molecule-relay-test-{}-{}", std::process::id(), n));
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
        let worker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fake_relay_worker.py");
        assert!(worker.exists(), "fake worker missing: {}", worker.display());
        let mut child = Command::new(bin)
            .env("MOLECULE_DATA_DIR", &self.dir)
            .env("MOLECULE_LOG", "error")
            .env("MOLECULE_RELAY_WORKER", &worker)
            .env("MOLECULE_RELAY_PYTHON", python3_path())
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

    fn call_raw(&mut self, method: &str, params: Value) -> Value {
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
        resp
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let resp = self.call_raw(method, params);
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

    fn ver(&self, ch: &Value) -> i64 {
        ch["version"].as_i64().unwrap()
    }

    /// Direct read-only access to the engine's SQLite file (reads
    /// only; the engine keeps running — WAL allows concurrent
    /// readers).
    fn db(&self) -> Connection {
        Connection::open(self.dir.join("molecule.db")).unwrap()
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

/// Open window: started an hour ago, ends in three hours.
fn open_window() -> (String, String) {
    let now = Utc::now();
    let fmt = |t: chrono::DateTime<Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    (fmt(now - Duration::hours(1)), fmt(now + Duration::hours(3)))
}

fn make_ci(rpc: &mut Rpc, op: &str, class: &str, name: &str, attrs: Value) -> Value {
    rpc.ok(
        "itsm.cmdb.createCi",
        json!({"sessionId": op, "ciClass": class, "name": name, "ownerId": "op1", "attributes": attrs}),
    )
}

fn full_change_params(op: &str, ci_id: &str) -> Value {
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
        "configurationItemIds": [ci_id],
        "scheduledStart": start,
        "scheduledEnd": end,
        "windowTimezone": "UTC",
        "steps": [
            {"title": "Back up firewall config", "ciId": ci_id, "action": "backup", "expectedOutcome": "backup stored"},
            {"title": "Apply new rule set", "ciId": ci_id, "action": "apply rules", "expectedOutcome": "rules active"}
        ],
    })
}

fn request_and_approve(rpc: &mut Rpc, op: &str, appr: &str, ch: &Value) -> Value {
    let ch = rpc.ok(
        "itsm.change.requestApproval",
        json!({"sessionId": op, "id": ch["id"], "version": rpc.ver(ch), "policy": {"type": "single", "deciders": ["appr1"], "expiryMinutes": 1440}}),
    );
    assert_eq!(ch["lifecycleState"], "pending-approval");
    assert_eq!(ch["approvalState"], "pending");
    let decided = rpc.ok(
        "itsm.change.decideApproval",
        json!({"sessionId": appr, "id": ch["id"], "decision": "approve", "reason": "Reviewed, risk acceptable."}),
    );
    assert_eq!(decided["lifecycleState"], "approved");
    assert_eq!(decided["approvalState"], "approved");
    decided
}

/// One lab target, fully wired: CI in a lab-only group, primary
/// ssh endpoint, ios-xe platform facts (deliberately different
/// from the fake worker's facts, so the test proves the job
/// updated them), a password credential, and a trusted host key.
struct LabTarget {
    ci_id: String,
    group_id: String,
    endpoint_id: String,
    #[allow(dead_code)]
    credential_id: String,
}

fn lab_target(rpc: &mut Rpc, admin: &str, op: &str, name: &str, address: &str) -> LabTarget {
    let ci = make_ci(rpc, op, "switch", name, json!({"managementIp": address}));
    let ci_id = ci["id"].as_str().unwrap().to_string();
    let group = rpc.ok(
        "relay.group.create",
        json!({"sessionId": admin, "name": format!("lab-{name}"), "rolloutStage": "canary", "labOnly": true}),
    );
    let group_id = group["id"].as_str().unwrap().to_string();
    rpc.ok(
        "relay.group.addMember",
        json!({"sessionId": admin, "groupId": group_id, "ciId": ci_id}),
    );
    let endpoint = rpc.ok(
        "relay.endpoint.create",
        json!({"sessionId": admin, "ciId": ci_id, "kind": "ssh", "address": address, "port": 22, "transport": "ssh", "isPrimary": true}),
    );
    let endpoint_id = endpoint["id"].as_str().unwrap().to_string();
    rpc.ok(
        "relay.device.setPlatformFacts",
        json!({"sessionId": admin, "ciId": ci_id, "platform": "ios-xe", "platformVersion": "17.9.1", "model": "PRE-SET-MODEL", "serial": "PRE-SET-SERIAL", "source": "manual", "confidence": "unverified"}),
    );
    let cred = rpc.ok(
        "relay.device.setCredential",
        json!({"sessionId": admin, "ciId": ci_id, "endpointId": endpoint_id, "kind": "password", "privilege": "read-only", "username": "labuser", "value": "lab-secret-password"}),
    );
    let credential_id = cred["id"].as_str().unwrap().to_string();
    rpc.ok(
        "relay.hostkey.trust",
        json!({"sessionId": admin, "host": address, "fingerprint": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", "endpointId": endpoint_id}),
    );
    LabTarget {
        ci_id,
        group_id,
        endpoint_id,
        credential_id,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn relay_job_inventory_collect_end_to_end() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-lab-01", "10.0.99.1");

    // Health before any job: the worker is installed (fake worker)
    // but not started yet — honest "stopped", runtime "bundled".
    let health = rpc.ok("relay.health", json!({"sessionId": admin}));
    assert_eq!(health["worker"]["state"], "stopped");
    assert_eq!(health["runtime"]["state"], "bundled");

    // Submit inventory.collect against the lab target.
    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": lab.ci_id, "groupId": lab.group_id, "idempotencyKey": "step16-test-1"}),
    );
    assert_eq!(job["capability"], "inventory.collect");
    assert_eq!(job["targetCiId"], lab.ci_id);
    // The submit is synchronous: the job ran to completion.
    assert_eq!(job["state"], "closed");
    let job_id = job["jobId"].as_str().unwrap().to_string();

    // Health after the job: the worker is running, jobs counted.
    let health = rpc.ok("relay.health", json!({"sessionId": admin}));
    assert_eq!(health["worker"]["state"], "running");
    assert!(health["jobs"]["total"].as_i64().unwrap() >= 1);

    // Job detail: one completed target, lifecycle events in order.
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let targets = detail["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["ciId"], lab.ci_id);
    assert_eq!(targets[0]["status"], "completed");
    let events = detail["events"].as_array().unwrap();
    let kinds: Vec<&str> = events
        .iter()
        .map(|e| e["eventType"].as_str().unwrap())
        .collect();
    for want in [
        "molecule.relay.job.created",
        "molecule.relay.job.validated",
        "molecule.relay.job.dispatched",
        "molecule.relay.job.acknowledged",
        "molecule.relay.job.started",
        "molecule.relay.job.completed",
        "molecule.relay.job.evaluated",
        "molecule.relay.job.closed",
    ] {
        assert!(
            kinds.contains(&want),
            "missing job event {want} in {kinds:?}"
        );
    }

    // Platform facts were updated FROM the fake worker's facts
    // (not the pre-set values), source inventory.collect.
    let facts = rpc.ok(
        "relay.device.getPlatformFacts",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(facts["platform"], "ios-xe");
    assert_eq!(facts["facts"]["platformVersion"], "17.12.1");
    assert_eq!(facts["facts"]["model"], "DRN-9300");
    assert_eq!(facts["facts"]["serial"], "FAKE-SERIAL-001");
    assert_eq!(facts["facts"]["source"], "inventory.collect");
    assert_eq!(facts["facts"]["confidence"], "single-source");

    // Evidence: the target's evidence ref resolves, and the stored
    // bytes hash == the reported sha256 — via the API content and
    // via the content-addressed file on disk.
    let refs = targets[0]["evidenceRefs"].as_array().unwrap();
    assert!(!refs.is_empty(), "completed job must carry evidence");
    let evidence_id = refs[0].as_str().unwrap().to_string();
    let ev = rpc.ok(
        "relay.evidence.get",
        json!({"sessionId": admin, "evidenceId": evidence_id}),
    );
    let sha = ev["sha256"].as_str().unwrap().to_string();
    assert!(!ev["redacted"].as_bool().unwrap());
    assert!(!ev["requiresChunked"].as_bool().unwrap());
    let content = ev["content"].as_str().unwrap();
    assert!(
        content.contains("inventory.collect"),
        "unexpected content: {content}"
    );
    assert_eq!(
        sha256_hex(content.as_bytes()),
        sha,
        "API content hash must match"
    );
    let stored = rpc.dir.join("evidence").join(&sha[..2]).join(&sha);
    let bytes = std::fs::read(&stored)
        .unwrap_or_else(|e| panic!("stored evidence file missing at {}: {e}", stored.display()));
    assert_eq!(sha256_hex(&bytes), sha, "stored file hash must match");
    assert_eq!(String::from_utf8_lossy(&bytes), content);

    // The job is listed.
    let listed = rpc.ok(
        "relay.job.list",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(listed["total"], 1);
}

#[test]
fn relay_permissions_enforced() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-lab-02", "10.0.99.2");

    // Operator may read (relay:read) but may not submit
    // (relay:submit is Admin-only in the v18 grants). No job has
    // run yet in this test, so the worker honestly reports
    // "stopped" — the read itself is what is asserted.
    let health = rpc.ok("relay.health", json!({"sessionId": op}));
    assert_eq!(health["worker"]["state"], "stopped");
    let (code, _) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": op, "capability": "inventory.collect", "targetCiId": lab.ci_id, "groupId": lab.group_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Read-Only may not trust host keys (relay:hostkey_trust).
    let (code, _) = rpc.err(
        "relay.hostkey.trust",
        json!({"sessionId": ro, "host": "10.0.99.2", "fingerprint": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", "endpointId": lab.endpoint_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Approver holds no relay permission at all.
    let (code, _) = rpc.err("relay.health", json!({"sessionId": appr}));
    assert_eq!(code, "PERMISSION_DENIED");
    // Read-Only may not read evidence (relay:evidence_read).
    let (code, _) = rpc.err("relay.evidence.list", json!({"sessionId": ro}));
    assert_eq!(code, "PERMISSION_DENIED");
}

#[test]
fn relay_lab_only_and_capability_refusals() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-lab-03", "10.0.99.3");

    // A CI in a non-lab group is refused (NOT_LAB_GROUP).
    let ci = make_ci(
        &mut rpc,
        &op,
        "switch",
        "sw-prod-01",
        json!({"managementIp": "10.0.99.9"}),
    );
    let prod_ci = ci["id"].as_str().unwrap().to_string();
    let group = rpc.ok(
        "relay.group.create",
        json!({"sessionId": admin, "name": "prod-group", "rolloutStage": "canary", "labOnly": false}),
    );
    rpc.ok(
        "relay.group.addMember",
        json!({"sessionId": admin, "groupId": group["id"], "ciId": prod_ci}),
    );
    let (code, msg) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": prod_ci, "groupId": group["id"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("NOT_LAB_GROUP"), "unexpected message: {msg}");

    // A CI in no group at all is refused (NO_RELAY_GROUP).
    let ci2 = make_ci(
        &mut rpc,
        &op,
        "switch",
        "sw-orphan-01",
        json!({"managementIp": "10.0.99.10"}),
    );
    let (code, msg) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": ci2["id"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("NO_RELAY_GROUP"), "unexpected message: {msg}");

    // An undispatched capability is refused (UNSUPPORTED_CAPABILITY).
    let (code, msg) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "config.apply", "targetCiId": lab.ci_id, "groupId": lab.group_id}),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY");
    assert!(msg.contains("not dispatched"), "unexpected message: {msg}");

    // No trusted host key for the endpoint is refused
    // (NO_TRUSTED_HOST_KEY) — a second lab CI with everything
    // except the host-key trust.
    let ci3 = make_ci(
        &mut rpc,
        &op,
        "switch",
        "sw-lab-03b",
        json!({"managementIp": "10.0.99.11"}),
    );
    let ci3_id = ci3["id"].as_str().unwrap().to_string();
    rpc.ok(
        "relay.group.addMember",
        json!({"sessionId": admin, "groupId": lab.group_id, "ciId": ci3_id}),
    );
    let ep3 = rpc.ok(
        "relay.endpoint.create",
        json!({"sessionId": admin, "ciId": ci3_id, "kind": "ssh", "address": "10.0.99.11", "port": 22, "transport": "ssh", "isPrimary": true}),
    );
    rpc.ok(
        "relay.device.setPlatformFacts",
        json!({"sessionId": admin, "ciId": ci3_id, "platform": "ios-xe", "platformVersion": "17.9.1", "model": "PRE-SET-MODEL", "serial": "PRE-SET-SERIAL", "source": "manual", "confidence": "unverified"}),
    );
    rpc.ok(
        "relay.device.setCredential",
        json!({"sessionId": admin, "ciId": ci3_id, "endpointId": ep3["id"], "kind": "password", "privilege": "read-only", "username": "labuser", "value": "lab-secret-password"}),
    );
    let (code, msg) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": ci3_id, "groupId": lab.group_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("NO_TRUSTED_HOST_KEY"),
        "unexpected message: {msg}"
    );

    // None of the refusals created a job row.
    let listed = rpc.ok("relay.job.list", json!({"sessionId": admin}));
    assert_eq!(listed["total"], 0);
}

#[test]
fn relay_job_cancel_noop_and_unknown_method_refused() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-lab-04", "10.0.99.4");
    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "config.fetch", "targetCiId": lab.ci_id, "groupId": lab.group_id, "idempotencyKey": "step16-test-4"}),
    );
    assert_eq!(job["state"], "closed");
    // Cancelling a terminal job is a no-op returning the job as-is.
    let cancelled = rpc.ok(
        "relay.job.cancel",
        json!({"sessionId": admin, "jobId": job["jobId"], "reason": "no longer needed"}),
    );
    assert_eq!(cancelled["jobId"], job["jobId"]);
    assert_eq!(cancelled["state"], "closed");
    // Cancelling without a reason is refused.
    let (code, _) = rpc.err(
        "relay.job.cancel",
        json!({"sessionId": admin, "jobId": job["jobId"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // An unknown relay method is refused with JSON-RPC -32601
    // (no "result" envelope at all).
    let resp = rpc.call_raw("relay.nope", json!({"sessionId": admin}));
    assert_eq!(resp["error"]["code"], -32601);
    assert!(resp["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Method not found"));
}

#[test]
fn relay_workflow_step_submits_real_job() {
    let mut rpc = Rpc::new();
    let (admin, op, appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-lab-05", "10.0.99.5");

    // An approved change naming the lab CI, with a delegation to
    // admin (who holds itsm.change:execute and is not an approver).
    let ch = rpc.ok("itsm.change.create", full_change_params(&op, &lab.ci_id));
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    let expires =
        (Utc::now() + Duration::hours(1)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-relay-step16",
            "name": "Relay step (Step 16)",
            "trigger": {"eventType": "itsm.change.approved", "condition": null},
            "steps": [
                {"key": "submit-relay-job", "type": "relay.job.submit", "params": {"capability": "inventory.collect", "ciId": lab.ci_id}, "maxAttempts": 1}
            ]
        }),
    );
    let inst = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-relay-step16", "triggerEventId": "evt-relay-step16-1",
               "delegation": {"executor": "admin", "changeId": ch["id"], "expiresAt": expires}}),
    );
    // Debug aid: if the step failed, surface its error code/output
    // instead of a bare status assertion.
    let inst_id = inst["id"].as_str().unwrap().to_string();
    if inst["status"] != "completed" {
        let db = rpc.db();
        let (ec, out): (Option<String>, Option<String>) = db
            .query_row(
                "SELECT error_code, output_ref FROM workflow_steps WHERE instance_id = ?1",
                params![inst_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((None, None));
        panic!(
            "workflow instance {} status {:?}, step error {:?} / {:?}",
            inst_id, inst["status"], ec, out
        );
    }
    assert_eq!(inst["status"], "completed");

    // The step ran a real job: one closed job for the CI, linked
    // to this instance, and the facts came from the worker.
    let listed = rpc.ok(
        "relay.job.list",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(listed["total"], 1);
    let job = &listed["jobs"][0];
    assert_eq!(job["state"], "closed");
    assert_eq!(job["capability"], "inventory.collect");
    let db = rpc.db();
    let linked: String = db
        .query_row(
            "SELECT workflow_instance_id FROM relay_jobs WHERE id = ?1",
            params![job["jobId"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked, inst_id);
    let facts = rpc.ok(
        "relay.device.getPlatformFacts",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(facts["facts"]["model"], "DRN-9300");
    assert_eq!(facts["facts"]["source"], "inventory.collect");
}

#[test]
fn relay_job_result_signals_waiting_workflow() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-lab-06", "10.0.99.6");

    // An instance waiting on the relay-job-result signal.
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-relay-wait",
            "name": "Wait for relay result",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": [
                {"key": "wait-result", "type": "wait.signal", "params": {"signalName": "relay-job-result"}, "maxAttempts": 1}
            ]
        }),
    );
    let inst = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-relay-wait", "triggerEventId": "evt-relay-wait-1"}),
    );
    assert_eq!(inst["status"], "waiting");
    let inst_id = inst["id"].as_str().unwrap().to_string();

    // Linking a job to a non-waiting instance is refused; linking
    // to a missing instance is refused.
    let (code, msg) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": lab.ci_id, "groupId": lab.group_id, "workflowInstanceId": "wf-missing"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("names no workflow instance"),
        "unexpected message: {msg}"
    );

    // Submit linked to the waiting instance: the job runs, and
    // its result is delivered as a signal row (consumed=0) — the
    // instance stays waiting until the signal is consumed via
    // workflow.signal (no trigger hops: no new instance starts).
    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": lab.ci_id, "groupId": lab.group_id, "workflowInstanceId": inst_id, "idempotencyKey": "step16-test-6"}),
    );
    assert_eq!(job["state"], "closed");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let db = rpc.db();
    let (name, payload, consumed): (String, String, i64) = db
        .query_row(
            "SELECT name, payload_json, consumed FROM workflow_signals WHERE instance_id = ?1",
            params![inst_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(name, "relay-job-result");
    assert_eq!(consumed, 0);
    let payload: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(payload["jobId"], job_id);
    assert_eq!(payload["status"], "closed");
    // No new instance was started by the job result.
    let instances: i64 = db
        .query_row("SELECT COUNT(*) FROM workflow_instances", [], |r| r.get(0))
        .unwrap();
    assert_eq!(instances, 1);
    // Consuming the signal via workflow.signal completes the wait.
    let done = rpc.ok(
        "workflow.signal",
        json!({"sessionId": admin, "instanceId": inst_id, "name": "relay-job-result", "payload": {}}),
    );
    assert_eq!(done["status"], "completed");
}
