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
    /// Extra env vars set on the engine spawn only (per-engine,
    /// never process-global) — e.g. the fake worker's
    /// FAKE_WORKER_FACTS_SHAPE test mode.
    extra_env: Vec<(String, String)>,
}

impl Rpc {
    fn new() -> Self {
        Self::new_with_extra_env(vec![])
    }

    fn new_with_extra_env(extra_env: Vec<(String, String)>) -> Self {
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
            extra_env,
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
            .envs(self.extra_env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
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
        self.stdin = None;
        self.reader = None;
    }

    /// Restart the engine on the same data directory (restart
    /// recovery runs on startup; the fake worker env is re-applied
    /// by spawn()).
    fn restart(&mut self) {
        self.stop();
        self.spawn();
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
        json!({"expectedVersion": 1, "sessionId": appr, "id": ch["id"], "decision": "approve", "reason": "Reviewed, risk acceptable."}),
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

// ---------------------------------------------------------------------------
// Step 17 release (migration v20): explicit credential rotation.
// The bug: setCredential INSERTed a new 'active' row while job
// resolution picked the OLDEST active credential, so a rotation
// silently never took effect. The fix: rotateCredential (explicit,
// atomic), supersedeExisting on setCredential, newest-active-wins
// resolution, and the resolved credential pinned on the job row.
// ---------------------------------------------------------------------------

/// Submit inventory.collect against a lab target; the job runs
/// synchronously to closed via the fake worker.
fn submit_inventory(rpc: &mut Rpc, admin: &str, lab: &LabTarget, key: &str) -> Value {
    rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": lab.ci_id, "groupId": lab.group_id, "idempotencyKey": key}),
    )
}

/// (state, revoked_at, superseded_at, superseded_by) for one credential row.
fn cred_row(db: &Connection, id: &str) -> (String, Option<String>, Option<String>, Option<String>) {
    db.query_row(
        "SELECT state, revoked_at, superseded_at, superseded_by FROM device_credentials WHERE id = ?1",
        params![id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .unwrap()
}

fn active_cred_count(db: &Connection, ci_id: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM device_credentials WHERE ci_id = ?1 AND state = 'active'",
        params![ci_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn creds_for_ci(rpc: &mut Rpc, admin: &str, ci_id: &str) -> Vec<Value> {
    rpc.ok(
        "relay.device.listCredentials",
        json!({"sessionId": admin, "ciId": ci_id}),
    )
    .as_array()
    .unwrap()
    .clone()
}

#[test]
fn credential_rotation_initial_creation_resolves() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rot-01", "10.0.99.11");

    // One active credential, as created by lab_target.
    let creds = creds_for_ci(&mut rpc, &admin, &lab.ci_id);
    assert_eq!(creds.len(), 1);
    assert_eq!(creds[0]["id"], lab.credential_id);
    assert_eq!(creds[0]["state"], "active");
    assert!(creds[0]["revokedAt"].is_null());
    assert!(creds[0]["supersededAt"].is_null());
    assert!(creds[0]["supersededBy"].is_null());

    // Resolution returns it: the submitted job pins it.
    let job = submit_inventory(&mut rpc, &admin, &lab, "rot-1-a");
    assert_eq!(job["state"], "closed");
    assert_eq!(job["credentialId"], lab.credential_id);
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job["jobId"]}),
    );
    assert_eq!(detail["job"]["credentialId"], lab.credential_id);
}

#[test]
fn credential_rotation_old_to_new() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rot-02", "10.0.99.12");
    let old_id = lab.credential_id.clone();
    let new_password = "rotated-secret-password-2";

    let rotated = rpc.ok(
        "relay.device.rotateCredential",
        json!({"sessionId": admin, "credentialId": old_id, "value": new_password}),
    );
    let new_id = rotated["id"].as_str().unwrap().to_string();
    assert_ne!(new_id, old_id);
    assert_eq!(rotated["state"], "active");
    // Defaults inherit from the old credential.
    assert_eq!(rotated["endpointId"], lab.endpoint_id);
    assert_eq!(rotated["kind"], "password");
    assert_eq!(rotated["privilege"], "read-only");

    // Old row: superseded, lineage stamped; new row: the only active one.
    let db = rpc.db();
    let (old_state, _rev, old_sup_at, old_sup_by) = cred_row(&db, &old_id);
    assert_eq!(old_state, "superseded");
    assert!(old_sup_at.is_some(), "supersededAt must be stamped");
    assert_eq!(old_sup_by.as_deref(), Some(new_id.as_str()));
    assert_eq!(active_cred_count(&db, &lab.ci_id), 1);
    let (new_state, _, _, _) = cred_row(&db, &new_id);
    assert_eq!(new_state, "active");

    // Resolution returns the NEW credential.
    let job = submit_inventory(&mut rpc, &admin, &lab, "rot-2-a");
    assert_eq!(job["state"], "closed");
    assert_eq!(job["credentialId"], new_id);

    // Rotation event + audit row exist, naming both refs and the
    // CI — and neither carries the new secret value.
    let payload: String = db
        .query_row(
            "SELECT payload_json FROM itsm_outbox WHERE event_type = 'molecule.relay.credential_rotated' ORDER BY aggregate_sequence DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let payload: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(payload["oldCredentialId"], old_id);
    assert_eq!(payload["newCredentialId"], new_id);
    assert_eq!(payload["credentialId"], new_id);
    assert_eq!(payload["ciId"], lab.ci_id);
    assert!(
        !payload.to_string().contains(new_password),
        "rotation event must never carry secret material"
    );
    let reason: String = db
        .query_row(
            "SELECT reason FROM audit WHERE action = 'relay.device.rotateCredential' ORDER BY rowid DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(reason.contains(&old_id) && reason.contains(&new_id));
    assert!(reason.contains(&lab.ci_id));
    assert!(
        !reason.contains(new_password),
        "rotation audit row must never carry secret material"
    );
}

#[test]
fn credential_rotation_multiple_active_newest_wins() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rot-03", "10.0.99.13");
    let first_id = lab.credential_id.clone();

    // A second setCredential WITHOUT supersedeExisting: two actives.
    let second = rpc.ok(
        "relay.device.setCredential",
        json!({"sessionId": admin, "ciId": lab.ci_id, "endpointId": lab.endpoint_id, "kind": "password", "privilege": "read-only", "username": "labuser", "value": "second-secret-password"}),
    );
    let second_id = second["id"].as_str().unwrap().to_string();
    assert_ne!(second_id, first_id);
    assert_eq!(active_cred_count(&rpc.db(), &lab.ci_id), 2);

    // Resolution returns the NEWEST deterministically.
    let job = submit_inventory(&mut rpc, &admin, &lab, "rot-3-a");
    assert_eq!(job["credentialId"], second_id);

    // Rotate the newest (the one resolution returns): it is
    // superseded and the new credential resolves. NOTE on the
    // spec's "exactly one active remains": rotateCredential
    // supersedes ONLY the named credential (required behaviour
    // (a)), so the older, still-active first credential
    // legitimately remains active after this rotation — two
    // actives, not one. Exactly one active is reached by
    // revoking the leftover, which is what an operator does
    // after rotating away from it; that is asserted below
    // rather than pretending one rotation clears both.
    let rotated = rpc.ok(
        "relay.device.rotateCredential",
        json!({"sessionId": admin, "credentialId": second_id, "value": "third-secret-password"}),
    );
    let third_id = rotated["id"].as_str().unwrap().to_string();
    let db = rpc.db();
    assert_eq!(cred_row(&db, &second_id).0, "superseded");
    assert_eq!(cred_row(&db, &third_id).0, "active");
    assert_eq!(cred_row(&db, &first_id).0, "active");
    assert_eq!(active_cred_count(&db, &lab.ci_id), 2);
    let job = submit_inventory(&mut rpc, &admin, &lab, "rot-3-b");
    assert_eq!(job["credentialId"], third_id);

    // Revoking the leftover leaves exactly one active credential.
    rpc.ok(
        "relay.device.revokeCredential",
        json!({"sessionId": admin, "credentialId": first_id}),
    );
    assert_eq!(active_cred_count(&rpc.db(), &lab.ci_id), 1);
    let job = submit_inventory(&mut rpc, &admin, &lab, "rot-3-c");
    assert_eq!(job["credentialId"], third_id);
}

#[test]
fn credential_rotation_revoked_credential_refusal() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rot-04", "10.0.99.14");
    let only_id = lab.credential_id.clone();

    // Revoke the only credential: revokedAt is now a real timestamp.
    let revoked = rpc.ok(
        "relay.device.revokeCredential",
        json!({"sessionId": admin, "credentialId": only_id}),
    );
    assert_eq!(revoked["state"], "revoked");
    assert!(
        revoked["revokedAt"].is_string(),
        "revokedAt must be a real timestamp after v20, got {}",
        revoked["revokedAt"]
    );
    assert_eq!(active_cred_count(&rpc.db(), &lab.ci_id), 0);

    // Resolution refuses: no active credential.
    let (code, msg) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": lab.ci_id, "groupId": lab.group_id, "idempotencyKey": "rot-4-a"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("NO_CREDENTIAL"), "unexpected message: {msg}");

    // Second half: rotate, then revoke the OLD (superseded)
    // credential — resolution still returns the new one.
    let lab2 = lab_target(&mut rpc, &admin, &op, "sw-rot-04b", "10.0.99.15");
    let old_id = lab2.credential_id.clone();
    let rotated = rpc.ok(
        "relay.device.rotateCredential",
        json!({"sessionId": admin, "credentialId": old_id, "value": "rotated-secret-password-4b"}),
    );
    let new_id = rotated["id"].as_str().unwrap().to_string();
    let revoked_old = rpc.ok(
        "relay.device.revokeCredential",
        json!({"sessionId": admin, "credentialId": old_id}),
    );
    assert_eq!(revoked_old["state"], "revoked");
    assert!(revoked_old["revokedAt"].is_string());
    let job = submit_inventory(&mut rpc, &admin, &lab2, "rot-4-b");
    assert_eq!(job["credentialId"], new_id);
}

#[test]
fn credential_rotation_interleaved_submit_rotate_submit_pins_each_job() {
    // Honest form of "concurrent resolution during rotation" in
    // the single-threaded stdio harness: sequential interleaving
    // (submit -> rotate -> submit). The pin is per job at submit
    // time, so the two jobs must carry different credential ids
    // even though the rotation happened between them.
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rot-05", "10.0.99.16");
    let old_id = lab.credential_id.clone();

    let job1 = submit_inventory(&mut rpc, &admin, &lab, "rot-5-a");
    assert_eq!(job1["credentialId"], old_id);
    let job1_id = job1["jobId"].as_str().unwrap().to_string();

    let rotated = rpc.ok(
        "relay.device.rotateCredential",
        json!({"sessionId": admin, "credentialId": old_id, "value": "rotated-secret-password-5"}),
    );
    let new_id = rotated["id"].as_str().unwrap().to_string();

    let job2 = submit_inventory(&mut rpc, &admin, &lab, "rot-5-b");
    assert_eq!(job2["credentialId"], new_id);
    let job2_id = job2["jobId"].as_str().unwrap().to_string();

    // The stored rows are unchanged by the rotation: job 1 keeps
    // the OLD credential id, job 2 carries the NEW one — read
    // back from the table, not just the submit responses.
    let db = rpc.db();
    let pinned1: Option<String> = db
        .query_row(
            "SELECT credential_id FROM relay_jobs WHERE id = ?1",
            params![job1_id],
            |r| r.get(0),
        )
        .unwrap();
    let pinned2: Option<String> = db
        .query_row(
            "SELECT credential_id FROM relay_jobs WHERE id = ?1",
            params![job2_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pinned1.as_deref(), Some(old_id.as_str()));
    assert_eq!(pinned2.as_deref(), Some(new_id.as_str()));
}

#[test]
fn credential_rotation_failed_rotation_rolls_back() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rot-06", "10.0.99.17");
    let old_id = lab.credential_id.clone();
    let db = rpc.db();
    let creds_before: i64 = db
        .query_row("SELECT COUNT(*) FROM device_credentials", [], |r| r.get(0))
        .unwrap();
    let secrets_before: i64 = db
        .query_row("SELECT COUNT(*) FROM secrets", [], |r| r.get(0))
        .unwrap();
    drop(db);

    // Nonexistent secretRef: VALIDATION_FAILED, nothing changes.
    let (code, msg) = rpc.err(
        "relay.device.rotateCredential",
        json!({"sessionId": admin, "credentialId": old_id, "secretRef": "secret-does-not-exist"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("Secret not found"),
        "unexpected message: {msg}"
    );

    let db = rpc.db();
    assert_eq!(cred_row(&db, &old_id).0, "active");
    let creds_after: i64 = db
        .query_row("SELECT COUNT(*) FROM device_credentials", [], |r| r.get(0))
        .unwrap();
    let secrets_after: i64 = db
        .query_row("SELECT COUNT(*) FROM secrets", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        creds_after, creds_before,
        "failed rotation must not add a credential row"
    );
    assert_eq!(
        secrets_after, secrets_before,
        "failed rotation must not add a secret row"
    );
    let rotations: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.relay.credential_rotated'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        rotations, 0,
        "failed rotation must not emit a rotation event"
    );
}

#[test]
fn credential_rotation_survives_restart() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rot-07", "10.0.99.18");
    let old_id = lab.credential_id.clone();
    let rotated = rpc.ok(
        "relay.device.rotateCredential",
        json!({"sessionId": admin, "credentialId": old_id, "value": "rotated-secret-password-7"}),
    );
    let new_id = rotated["id"].as_str().unwrap().to_string();

    // Drop the engine and reopen it on the SAME data dir (the
    // restart pattern from the workflow tests).
    rpc.restart();
    let admin = rpc.login_as("admin");

    // The rotation survived: old still superseded with lineage,
    // new still the only active credential, resolution returns it.
    let db = rpc.db();
    let (old_state, _, old_sup_at, old_sup_by) = cred_row(&db, &old_id);
    assert_eq!(old_state, "superseded");
    assert!(old_sup_at.is_some());
    assert_eq!(old_sup_by.as_deref(), Some(new_id.as_str()));
    assert_eq!(cred_row(&db, &new_id).0, "active");
    assert_eq!(active_cred_count(&db, &lab.ci_id), 1);
    drop(db);
    let job = submit_inventory(&mut rpc, &admin, &lab, "rot-7-a");
    assert_eq!(job["state"], "closed");
    assert_eq!(job["credentialId"], new_id);
}

#[test]
fn credential_rotation_revoke_policy_and_supersede_existing() {
    // Policy "revoke": the old row ends revoked (with revokedAt),
    // not superseded.
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rot-08", "10.0.99.19");
    let old_id = lab.credential_id.clone();
    let rotated = rpc.ok(
        "relay.device.rotateCredential",
        json!({"sessionId": admin, "credentialId": old_id, "value": "rotated-secret-password-8", "policy": "revoke"}),
    );
    let new_id = rotated["id"].as_str().unwrap().to_string();
    let db = rpc.db();
    let (old_state, old_rev_at, old_sup_at, old_sup_by) = cred_row(&db, &old_id);
    assert_eq!(old_state, "revoked");
    assert!(old_rev_at.is_some(), "revoke policy must stamp revokedAt");
    assert!(old_sup_at.is_none());
    assert!(old_sup_by.is_none());
    assert_eq!(active_cred_count(&db, &lab.ci_id), 1);
    drop(db);

    // Rotating a revoked credential is refused.
    let (code, msg) = rpc.err(
        "relay.device.rotateCredential",
        json!({"sessionId": admin, "credentialId": old_id, "value": "another-secret-password"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("revoked"), "unexpected message: {msg}");

    // supersedeExisting on setCredential: the new credential
    // supersedes the same-scope active one in the same call.
    let lab2 = lab_target(&mut rpc, &admin, &op, "sw-rot-08b", "10.0.99.20");
    let first_id = lab2.credential_id.clone();
    let second = rpc.ok(
        "relay.device.setCredential",
        json!({"sessionId": admin, "ciId": lab2.ci_id, "endpointId": lab2.endpoint_id, "kind": "password", "privilege": "read-only", "username": "labuser", "value": "second-secret-8b", "supersedeExisting": true}),
    );
    let second_id = second["id"].as_str().unwrap().to_string();
    let db = rpc.db();
    assert_eq!(active_cred_count(&db, &lab2.ci_id), 1);
    let (first_state, _, _, first_sup_by) = cred_row(&db, &first_id);
    assert_eq!(first_state, "superseded");
    assert_eq!(first_sup_by.as_deref(), Some(second_id.as_str()));
    drop(db);
    let job = submit_inventory(&mut rpc, &admin, &lab2, "rot-8-b");
    assert_eq!(job["credentialId"], second_id);
    // The earlier rotation's job still resolves to the new one.
    let job = submit_inventory(&mut rpc, &admin, &lab, "rot-8-a");
    assert_eq!(job["credentialId"], new_id);
}

// ---------------------------------------------------------------------------
// Step 17 release FIX 2: unique evidence references per target.
// The bug (since Step 16, commit 8477b5f): the worker emits the same
// ref at BOTH levels — result-level `evidenceRefs` AND per-target
// `capabilityResults[].evidenceRefs` (the fake worker does this
// exactly like the real worker) — and evaluate_result concatenated
// both lists, so each evidence id landed TWICE in the stored
// per-target `evidenceIds` and TWICE in the job-level
// `evidence_ids_json`. The fix is engine-side only (evaluate_result
// dedupes refs by (filename, sha256) before storing, plus defensive
// uniqueness on both lists); the worker protocol is unchanged.
// ---------------------------------------------------------------------------

/// Per-target evidence ids from a `relay.job.get` detail, for one CI.
fn target_evidence(detail: &Value, ci_id: &str) -> Vec<String> {
    let targets = detail["targets"].as_array().unwrap();
    let t = targets
        .iter()
        .find(|t| t["ciId"].as_str() == Some(ci_id))
        .unwrap_or_else(|| panic!("job detail has no target {ci_id}: {detail}"));
    t["evidenceRefs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

/// The stored job-level evidence list (`relay_jobs.evidence_ids_json`).
fn stored_job_evidence_ids(db: &Connection, job_id: &str) -> Vec<String> {
    let raw: String = db
        .query_row(
            "SELECT evidence_ids_json FROM relay_jobs WHERE id = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&raw).unwrap()
}

/// Assert a list holds each id at most once (and, when `exact` is
/// given, exactly that many entries).
fn assert_unique(ids: &[String], exact: Option<usize>, what: &str) {
    let mut seen: Vec<&String> = Vec::new();
    for id in ids {
        assert!(
            !seen.contains(&id),
            "{what} lists evidence id {id} more than once: {ids:?}"
        );
        seen.push(id);
    }
    if let Some(n) = exact {
        assert_eq!(
            ids.len(),
            n,
            "{what} must hold exactly {n} evidence id(s), got {ids:?}"
        );
    }
}

/// One lab target inside an EXISTING group (shared-group variant
/// of `lab_target`, for multi-target jobs: all targets must share
/// one Relay Group).
fn lab_target_in_group(
    rpc: &mut Rpc,
    admin: &str,
    op: &str,
    group_id: &str,
    name: &str,
    address: &str,
) -> LabTarget {
    let ci = make_ci(rpc, op, "switch", name, json!({"managementIp": address}));
    let ci_id = ci["id"].as_str().unwrap().to_string();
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
        group_id: group_id.to_string(),
        endpoint_id,
        credential_id,
    }
}

/// Two lab targets sharing ONE Relay Group, for a two-target job.
fn lab_target_pair(
    rpc: &mut Rpc,
    admin: &str,
    op: &str,
    name_a: &str,
    addr_a: &str,
    name_b: &str,
    addr_b: &str,
) -> (LabTarget, LabTarget) {
    let group = rpc.ok(
        "relay.group.create",
        json!({"sessionId": admin, "name": format!("lab-{name_a}-{name_b}"), "rolloutStage": "canary", "labOnly": true}),
    );
    let group_id = group["id"].as_str().unwrap().to_string();
    let a = lab_target_in_group(rpc, admin, op, &group_id, name_a, addr_a);
    let b = lab_target_in_group(rpc, admin, op, &group_id, name_b, addr_b);
    (a, b)
}

#[test]
fn evidence_fix2_single_target_unique() {
    // (a) Same evidence attached twice to one target: the fake
    // worker emits the ref at both levels, as the real worker
    // does. The stored target list and the stored job-level list
    // must each hold the id EXACTLY once.
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-fix2-a", "10.0.99.21");

    let job = submit_inventory(&mut rpc, &admin, &lab, "fix2-a");
    assert_eq!(job["state"], "closed");
    let job_id = job["jobId"].as_str().unwrap().to_string();

    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let refs = target_evidence(&detail, &lab.ci_id);
    assert_unique(&refs, Some(1), "single-target job target list");
    let evidence_id = refs[0].clone();

    // The stored job-level list is the same single id, once.
    let db = rpc.db();
    assert_unique(
        &stored_job_evidence_ids(&db, &job_id),
        Some(1),
        "single-target job-level list",
    );
    assert_eq!(stored_job_evidence_ids(&db, &job_id)[0], evidence_id);

    // Exactly one evidence row for the job, and it resolves.
    let rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM device_evidence WHERE job_id = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1, "one evidence row expected for the job");
    drop(db);

    let ev = rpc.ok(
        "relay.evidence.get",
        json!({"sessionId": admin, "evidenceId": evidence_id}),
    );
    assert!(ev["content"]
        .as_str()
        .unwrap()
        .contains("inventory.collect"));
}

#[test]
fn evidence_fix2_two_target_job_unique() {
    // (b) Two-target job: the fake worker's content embeds the CI
    // id, so the two targets produce DIFFERENT artifacts (two
    // files, two shas) — the "same content -> one row" property
    // is covered by evidence_fix2_same_content_repeat_is_one_row.
    // What this job pins: result-level refs are job-level, so
    // each target's stored list holds both artifacts — but each
    // id EXACTLY once per target, and the job-level list holds
    // each id EXACTLY once. (Per-target attribution of the
    // other target's artifact is the pre-existing combined_refs
    // design, out of scope for Fix 2; only uniqueness is
    // asserted here.)
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let (a, b) = lab_target_pair(
        &mut rpc,
        &admin,
        &op,
        "sw-fix2-b1",
        "10.0.99.22",
        "sw-fix2-b2",
        "10.0.99.23",
    );

    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiIds": [a.ci_id, b.ci_id], "groupId": a.group_id, "idempotencyKey": "fix2-b1"}),
    );
    assert_eq!(job["state"], "closed");
    let job_id = job["jobId"].as_str().unwrap().to_string();

    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    assert_eq!(detail["targets"].as_array().unwrap().len(), 2);
    assert_eq!(detail["targets"][0]["status"], "completed");
    assert_eq!(detail["targets"][1]["status"], "completed");
    let refs_a = target_evidence(&detail, &a.ci_id);
    let refs_b = target_evidence(&detail, &b.ci_id);
    assert!(!refs_a.is_empty() && !refs_b.is_empty());
    assert_unique(&refs_a, None, "two-target job target A list");
    assert_unique(&refs_b, None, "two-target job target B list");

    // Two files (two shas) x two records = 4 rows, one per
    // (sha256, kind, record_id); the union across targets is
    // those 4 ids, each once.
    let mut union: Vec<String> = refs_a.clone();
    union.extend(refs_b.iter().cloned());
    union.sort();
    union.dedup();
    assert_eq!(
        union.len(),
        4,
        "two files x two records = 4 ids, got {union:?}"
    );
    assert_eq!(
        refs_a.len(),
        2,
        "target A list holds both artifacts once: {refs_a:?}"
    );
    assert_eq!(
        refs_b.len(),
        2,
        "target B list holds both artifacts once: {refs_b:?}"
    );

    let db = rpc.db();
    let job_ids = stored_job_evidence_ids(&db, &job_id);
    assert_unique(&job_ids, Some(4), "two-target job-level list");
    let mut sorted_job = job_ids.clone();
    sorted_job.sort();
    assert_eq!(
        sorted_job, union,
        "job-level list must be the union of the target lists"
    );
    let rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM device_evidence WHERE job_id = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 4, "one row per (sha256, kind, record_id)");
    let shas: i64 = db
        .query_row(
            "SELECT COUNT(DISTINCT sha256) FROM device_evidence WHERE job_id = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(shas, 2, "two distinct files on disk for the two targets");
}

#[test]
fn evidence_fix2_same_content_repeat_is_one_row() {
    // (b, continued) Same content, same record, two separate jobs:
    // inventory.collect is deterministic per CI, so the second job
    // re-stores byte-identical evidence. store_evidence's
    // UNIQUE(sha256, kind, record_id) makes it ONE row, and each
    // job's lists hold that one id exactly once.
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-fix2-b3", "10.0.99.24");

    let job1 = submit_inventory(&mut rpc, &admin, &lab, "fix2-b2-a");
    let job2 = submit_inventory(&mut rpc, &admin, &lab, "fix2-b2-b");
    assert_eq!(job1["state"], "closed");
    assert_eq!(job2["state"], "closed");
    let job1_id = job1["jobId"].as_str().unwrap().to_string();
    let job2_id = job2["jobId"].as_str().unwrap().to_string();
    assert_ne!(job1_id, job2_id, "different keys must be different jobs");

    let detail1 = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job1_id}),
    );
    let detail2 = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job2_id}),
    );
    let refs1 = target_evidence(&detail1, &lab.ci_id);
    let refs2 = target_evidence(&detail2, &lab.ci_id);
    assert_unique(&refs1, Some(1), "first repeat job target list");
    assert_unique(&refs2, Some(1), "second repeat job target list");
    assert_eq!(
        refs1, refs2,
        "identical content for the same record must resolve to the same evidence row"
    );
    let evidence_id = refs1[0].clone();

    let db = rpc.db();
    assert_unique(
        &stored_job_evidence_ids(&db, &job1_id),
        Some(1),
        "first repeat job-level list",
    );
    assert_unique(
        &stored_job_evidence_ids(&db, &job2_id),
        Some(1),
        "second repeat job-level list",
    );
    let rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM device_evidence WHERE record_type = 'ci' AND record_id = ?1",
            params![lab.ci_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1, "one device_evidence row for the repeated content");
    drop(db);

    // The single row's bytes are the inventory output, once.
    let ev = rpc.ok(
        "relay.evidence.get",
        json!({"sessionId": admin, "evidenceId": evidence_id}),
    );
    assert!(ev["content"]
        .as_str()
        .unwrap()
        .contains("inventory.collect"));
}

#[test]
fn evidence_fix2_idempotent_resubmit_stays_unique() {
    // (c) Same idempotency key twice: the second submit returns
    // the EXISTING job (no second row, no re-run), and the stored
    // evidence lists stay unique — no accumulation across the
    // repeat.
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-fix2-c", "10.0.99.25");

    let job1 = submit_inventory(&mut rpc, &admin, &lab, "fix2-c");
    assert_eq!(job1["state"], "closed");
    let job_id = job1["jobId"].as_str().unwrap().to_string();
    let job2 = submit_inventory(&mut rpc, &admin, &lab, "fix2-c");
    assert_eq!(
        job2["jobId"].as_str().unwrap(),
        job_id,
        "idempotent resubmit must return the existing job"
    );
    assert_eq!(job2["state"], "closed");

    let db = rpc.db();
    let jobs: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM relay_jobs WHERE idempotency_key = 'fix2-c'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(jobs, 1, "one job row for the idempotency key");
    assert_unique(
        &stored_job_evidence_ids(&db, &job_id),
        Some(1),
        "resubmitted job-level list",
    );
    drop(db);

    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    assert_unique(
        &target_evidence(&detail, &lab.ci_id),
        Some(1),
        "resubmitted job target list",
    );
}

#[test]
fn evidence_fix2_delete_removes_bytes_not_history() {
    // (d) relay.evidence.delete is a SOFT delete (rust/src/relay.rs
    // doc comment): the row is marked deleted_at/deleted_by and
    // audited; the content-addressed file is removed only when no
    // other live row references the same hash. load_evidence
    // filters deleted rows, so relay.evidence.get must fail
    // afterwards — while the stored job result (job history) still
    // lists the id: deletion never rewrites history.
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-fix2-d", "10.0.99.26");

    let job = submit_inventory(&mut rpc, &admin, &lab, "fix2-d");
    assert_eq!(job["state"], "closed");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let refs = target_evidence(&detail, &lab.ci_id);
    assert_unique(&refs, Some(1), "job target list before delete");
    let evidence_id = refs[0].clone();

    let ev = rpc.ok(
        "relay.evidence.get",
        json!({"sessionId": admin, "evidenceId": evidence_id}),
    );
    let sha = ev["sha256"].as_str().unwrap().to_string();
    let path = rpc.dir.join("evidence").join(&sha[..2]).join(&sha);
    assert!(path.exists(), "evidence file must exist before delete");

    let deleted = rpc.ok(
        "relay.evidence.delete",
        json!({"sessionId": admin, "evidenceId": evidence_id}),
    );
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["id"], evidence_id);

    // get fails (not found): load_evidence filters deleted rows.
    let (code, msg) = rpc.err(
        "relay.evidence.get",
        json!({"sessionId": admin, "evidenceId": evidence_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("Evidence not found"),
        "unexpected message: {msg}"
    );

    // Artifact bytes are gone (single live row for this hash).
    assert!(!path.exists(), "evidence file must be removed after delete");

    // The row survives as a soft-deleted record, stamped.
    let db = rpc.db();
    let deleted_at: Option<String> = db
        .query_row(
            "SELECT deleted_at FROM device_evidence WHERE id = ?1",
            params![evidence_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(deleted_at.is_some(), "deleted_at must be stamped");
    // Job history is immutable: the stored lists still name the id.
    assert_unique(
        &stored_job_evidence_ids(&db, &job_id),
        Some(1),
        "job-level list after delete",
    );
    assert_eq!(stored_job_evidence_ids(&db, &job_id)[0], evidence_id);
    drop(db);
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    assert_eq!(
        target_evidence(&detail, &lab.ci_id),
        vec![evidence_id],
        "job history must still list the deleted evidence id"
    );
}

// ---------------------------------------------------------------------------
// Step 17 release FIX 3 — compareBaseline eligibility. A failed or
// incomplete inventory job must NEVER qualify as a baseline; the
// default lookup takes the newest ELIGIBLE closed inventory.collect
// job, and an explicit baselineId naming an ineligible job is
// refused. `platformVersion` is deliberately NOT a required field
// (a device may legitimately lack a version); platform/model/serial
// are the identity fields and ARE required.
// ---------------------------------------------------------------------------

/// Timestamp `minutes` in the future, RFC 3339 seconds — used to
/// make a seeded job sort newer than the real job that just ran.
fn ts_plus(minutes: i64) -> String {
    (Utc::now() + Duration::minutes(minutes)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Seed a closed `inventory.collect` job row straight into the DB.
///
/// The fake worker has NO failure-injection hook — it always returns
/// a completed inventory.collect with the same canned facts — so a
/// failed, malformed, or different-facts inventory can only be
/// produced by seeding the row the engine would have written
/// (status `closed`, the stored `result_json` shape from
/// `evaluate_result`, job-level failure kind/code for a failed
/// target). This is honest about what it exercises: the eligibility
/// + lookup logic in `compareBaseline`, not the worker path.
///
/// The first (good) inventory in each test below goes through the
/// real fake worker, so its evidence rows and platform-facts update
/// are real engine behaviour.
#[allow(clippy::too_many_arguments)]
fn seed_closed_inventory_job(
    db: &Connection,
    job_id: &str,
    ci_id: &str,
    group_id: &str,
    result: &Value,
    finished_at: &str,
    failure_kind: Option<&str>,
    failure_code: Option<&str>,
) {
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute(
        "INSERT INTO relay_jobs(id, idempotency_key, capability, ci_id, target_ci_ids_json, group_id, nonce, expires_at, failure_kind, failure_code, result_json, evidence_ids_json, authorized_by, created_by, created_at, updated_at, started_at, finished_at, status) VALUES (?1, ?2, 'inventory.collect', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, '[]', 'admin', 'admin', ?11, ?11, ?11, ?11, 'closed')",
        params![
            job_id,
            format!("seed-{job_id}"),
            ci_id,
            serde_json::to_string(&[ci_id]).unwrap(),
            group_id,
            format!("nonce-{job_id}"),
            "2999-01-01T00:00:00Z",
            failure_kind,
            failure_code,
            result.to_string(),
            finished_at,
        ],
    )
    .unwrap();
}

/// A failed inventory target entry, as `evaluate_result` would store
/// it: outcome `failed`, no facts, no evidence.
fn failed_target(ci_id: &str) -> Value {
    json!({
        "ciId": ci_id, "status": "failed",
        "failureKind": "connectivity", "failureCode": "NETMIKO_TIMEOUT",
        "summary": "seeded failed inventory", "evidenceIds": [], "facts": null,
    })
}

/// A completed inventory target entry with the given facts.
fn completed_target(ci_id: &str, facts: Value, evidence_ids: Value) -> Value {
    json!({
        "ciId": ci_id, "status": "completed",
        "failureKind": null, "failureCode": null,
        "summary": "seeded inventory", "evidenceIds": evidence_ids, "facts": facts,
    })
}

#[test]
fn compare_baseline_failed_inventory_keeps_previous_baseline() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-base-01", "10.0.99.21");

    // Real inventory via the fake worker: the eligible baseline.
    let job1 = submit_inventory(&mut rpc, &admin, &lab, "base-1-a");
    assert_eq!(job1["state"], "closed");
    let job1_id = job1["jobId"].as_str().unwrap().to_string();
    let first = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(first["baselineId"], job1_id);
    assert_eq!(first["eligible"], true);
    assert_eq!(first["matches"], true);

    // A NEWER failed inventory (seeded — the fake worker cannot fail
    // a job). Its target outcome is failed, so it must not qualify.
    let failed_id = "job-seed-base-1-failed";
    let db = rpc.db();
    seed_closed_inventory_job(
        &db,
        failed_id,
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [failed_target(&lab.ci_id)]}),
        &ts_plus(60),
        Some("connectivity"),
        Some("NETMIKO_TIMEOUT"),
    );
    drop(db);

    // The baseline is still the first job — the failed inventory did
    // not replace it, and the comparison still uses its facts.
    let again = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(again["baselineId"], job1_id);
    assert_ne!(again["baselineId"], failed_id);
    assert_eq!(again["eligible"], true);
    assert_eq!(again["matches"], true);
    assert_eq!(again["differences"].as_array().unwrap().len(), 0);
}

#[test]
fn compare_baseline_newest_successful_inventory_wins() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-base-02", "10.0.99.22");

    // Real inventory via the fake worker (facts A: DRN-9300 /
    // FAKE-SERIAL-001); the stored facts become A.
    let job1 = submit_inventory(&mut rpc, &admin, &lab, "base-2-a");
    assert_eq!(job1["state"], "closed");
    let job1_id = job1["jobId"].as_str().unwrap().to_string();

    // A NEWER successful inventory with DIFFERENT facts B (seeded —
    // the fake worker returns the same canned facts every run, so a
    // second distinct-facts inventory is a seeded closed row).
    let job2_id = "job-seed-base-2-newer";
    let db = rpc.db();
    seed_closed_inventory_job(
        &db,
        job2_id,
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [completed_target(&lab.ci_id, json!({
            "platform": "ios-xe", "platformVersion": "17.12.2",
            "model": "DRN-9400", "serial": "FAKE-SERIAL-002",
        }), json!([]))]}),
        &ts_plus(60),
        None,
        None,
    );
    drop(db);

    // The baseline is the NEWEST job, and the comparison reflects
    // its facts: expected = B (baseline), actual = A (stored).
    let baseline = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(baseline["baselineId"], job2_id);
    assert_ne!(baseline["baselineId"], job1_id);
    assert_eq!(baseline["eligible"], true);
    assert_eq!(baseline["matches"], false);
    let diffs = baseline["differences"].as_array().unwrap();
    assert!(
        diffs.iter().any(|d| d["field"] == "model"
            && d["expected"] == "DRN-9400"
            && d["actual"] == "DRN-9300"),
        "model drift missing in {diffs:?}"
    );
    assert!(
        diffs.iter().any(|d| d["field"] == "serial"
            && d["expected"] == "FAKE-SERIAL-002"
            && d["actual"] == "FAKE-SERIAL-001"),
        "serial drift missing in {diffs:?}"
    );
    assert!(
        diffs.iter().any(|d| d["field"] == "platformVersion"
            && d["expected"] == "17.12.2"
            && d["actual"] == "17.12.1"),
        "platformVersion drift missing in {diffs:?}"
    );
}

#[test]
fn compare_baseline_missing_required_field_not_eligible() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-base-03", "10.0.99.23");

    // Real inventory first: the eligible baseline.
    let job1 = submit_inventory(&mut rpc, &admin, &lab, "base-3-a");
    assert_eq!(job1["state"], "closed");
    let job1_id = job1["jobId"].as_str().unwrap().to_string();

    // A NEWER inventory whose facts lack the required `serial`
    // (seeded): completed outcome, but not eligible.
    let db = rpc.db();
    seed_closed_inventory_job(
        &db,
        "job-seed-base-3-no-serial",
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [completed_target(&lab.ci_id, json!({
            "platform": "ios-xe", "platformVersion": "17.12.1",
            "model": "DRN-9300", "serial": "",
        }), json!([]))]}),
        &ts_plus(60),
        None,
        None,
    );
    drop(db);

    // The previous eligible baseline is kept.
    let kept = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(kept["baselineId"], job1_id);
    assert_eq!(kept["eligible"], true);

    // And with NO eligible baseline at all (fresh CI, only the bad
    // job), the call fails naming the ineligibility reason.
    let lab2 = lab_target(&mut rpc, &admin, &op, "sw-base-03b", "10.0.99.24");
    let bad_id = "job-seed-base-3b-no-serial";
    let db = rpc.db();
    seed_closed_inventory_job(
        &db,
        bad_id,
        &lab2.ci_id,
        &lab2.group_id,
        &json!({"targets": [completed_target(&lab2.ci_id, json!({
            "platform": "ios-xe", "platformVersion": "17.12.1",
            "model": "DRN-9300", "serial": "",
        }), json!([]))]}),
        &ts_plus(60),
        None,
        None,
    );
    drop(db);
    let (code, msg) = rpc.err(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab2.ci_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("No eligible inventory baseline"),
        "unexpected message: {msg}"
    );
    assert!(
        msg.contains(bad_id),
        "message must name the latest job: {msg}"
    );
    assert!(
        msg.contains("missing required field 'serial'"),
        "message must name the reason: {msg}"
    );
}

#[test]
fn compare_baseline_explicit_ineligible_baseline_id_refused() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-base-04", "10.0.99.25");

    let job1 = submit_inventory(&mut rpc, &admin, &lab, "base-4-a");
    assert_eq!(job1["state"], "closed");
    let job1_id = job1["jobId"].as_str().unwrap().to_string();

    // A failed inventory (seeded) — eligible as neither default nor
    // explicit baseline.
    let failed_id = "job-seed-base-4-failed";
    let db = rpc.db();
    seed_closed_inventory_job(
        &db,
        failed_id,
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [failed_target(&lab.ci_id)]}),
        &ts_plus(60),
        Some("connectivity"),
        Some("NETMIKO_TIMEOUT"),
    );
    drop(db);

    let (code, msg) = rpc.err(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id, "baselineId": failed_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("not an eligible inventory baseline"),
        "unexpected message: {msg}"
    );
    assert!(
        msg.contains("NETMIKO_TIMEOUT"),
        "message must name the ineligibility reason: {msg}"
    );

    // The explicit GOOD job still works.
    let ok = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id, "baselineId": job1_id}),
    );
    assert_eq!(ok["baselineId"], job1_id);
    assert_eq!(ok["eligible"], true);
}

#[test]
fn compare_baseline_result_for_other_ci_not_eligible() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-base-05", "10.0.99.26");

    // A second CI, so the seeded job's result can target somebody
    // else: the job row names this CI, but its result entry names
    // the other CI — the entry find IS the identity check, so this
    // job must not qualify as this CI's baseline.
    let other = make_ci(
        &mut rpc,
        &op,
        "switch",
        "sw-base-05-other",
        json!({"managementIp": "10.0.99.27"}),
    );
    let other_id = other["id"].as_str().unwrap().to_string();
    let job_id = "job-seed-base-5-wrong-ci";
    let db = rpc.db();
    seed_closed_inventory_job(
        &db,
        job_id,
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [completed_target(&other_id, json!({
            "platform": "ios-xe", "platformVersion": "17.12.1",
            "model": "DRN-9300", "serial": "FAKE-SERIAL-001",
        }), json!([]))]}),
        &ts_plus(60),
        None,
        None,
    );
    drop(db);

    let (code, msg) = rpc.err(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("No eligible inventory baseline"),
        "unexpected message: {msg}"
    );
    assert!(
        msg.contains("result has no target entry for this CI"),
        "message must name the identity reason: {msg}"
    );
}

#[test]
fn compare_baseline_dangling_evidence_not_eligible() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-base-06", "10.0.99.28");

    // Real inventory first: the eligible baseline (its evidence row
    // + file are real, so the integrity check passes for it).
    let job1 = submit_inventory(&mut rpc, &admin, &lab, "base-6-a");
    assert_eq!(job1["state"], "closed");
    let job1_id = job1["jobId"].as_str().unwrap().to_string();

    // A NEWER inventory with complete facts but an evidenceIds entry
    // naming an evidence row that does not exist (seeded): the
    // integrity check fails, so it is not eligible.
    let db = rpc.db();
    seed_closed_inventory_job(
        &db,
        "job-seed-base-6-dangling-evidence",
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [completed_target(&lab.ci_id, json!({
            "platform": "ios-xe", "platformVersion": "17.12.1",
            "model": "DRN-9300", "serial": "FAKE-SERIAL-001",
        }), json!(["ev-does-not-exist"]))]}),
        &ts_plus(60),
        None,
        None,
    );
    drop(db);

    // The previous eligible baseline is kept.
    let kept = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(kept["baselineId"], job1_id);
    assert_eq!(kept["eligible"], true);
}

// ---------------------------------------------------------------------------
// Three-layer inventory facts (issue #13): the worker/engine facts
// contract. The bug (Drones live E2E 2026-12-03): the real worker
// put facts ONLY under details.facts, while the engine read
// top-level facts, so inventory.collect closed completed but stored
// `"facts": null`, device_platform_facts never updated, and
// compareBaseline refused every job with VALIDATION_FAILED.
// The contract (Relay Design §4.4): a versioned three-layer facts
// object — common normalized facts, vendor-specific facts namespaced
// by vendor + platform, original parser outputs under source. The
// worker builds it; the engine validates it, normalizes legacy flat
// facts into it, and fails a completed collection with no usable
// facts closed (never facts:null). compareBaseline never accepts
// null/missing facts, and an incomplete collection never replaces
// the last known-good baseline or facts.
// ---------------------------------------------------------------------------

/// A three-layer facts object for seeding, mirroring what the
/// worker builds (schema_version 1, vendor + platform, common
/// identity, namespaced vendor_specific, source provenance).
fn three_layer_facts(vendor: &str, platform: &str, model: &str, serial: &str) -> Value {
    let mut vs_inner = serde_json::Map::new();
    vs_inner.insert(platform.to_string(), json!({}));
    let mut vs_outer = serde_json::Map::new();
    vs_outer.insert(vendor.to_string(), Value::Object(vs_inner));
    json!({
        "schema_version": 1,
        "vendor": vendor,
        "platform": platform,
        "common": {
            "model": model,
            "serial_number": serial,
            "os_version": "17.12.1",
            "interfaces": [],
            "management_addresses": [],
        },
        "vendor_specific": Value::Object(vs_outer),
        "source": {
            "collection_method": "ssh",
            "commands": ["show version", "show inventory", "show ip interface brief"],
            "raw_inventory": {},
        },
    })
}

#[test]
fn inventory_collect_three_layer_facts_stored_and_baseline_eligible() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-facts-01", "10.0.99.41");

    // Successful IOS-XE collection via the fake worker (three-layer).
    let job = submit_inventory(&mut rpc, &admin, &lab, "facts-1-a");
    assert_eq!(job["state"], "closed");
    assert!(job["failureCode"].is_null());
    let job_id = job["jobId"].as_str().unwrap().to_string();

    // Persistence: the STORED target entry carries the populated
    // three-layer object (reload via relay.job.get).
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let targets = detail["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["status"], "completed");
    let stored = &targets[0]["facts"];
    assert_eq!(stored["schema_version"], 1);
    assert_eq!(stored["vendor"], "cisco");
    assert_eq!(stored["platform"], "ios-xe");
    assert_eq!(stored["common"]["model"], "DRN-9300");
    assert_eq!(stored["common"]["serial_number"], "FAKE-SERIAL-001");
    assert_eq!(stored["common"]["os_version"], "17.12.1");
    assert_eq!(stored["vendor_specific"]["cisco"]["ios-xe"], json!({}));
    assert_eq!(stored["source"]["collection_method"], "ssh");

    // device_platform_facts was written from the device (not the
    // pre-set placeholder), source inventory.collect.
    let facts = rpc.ok(
        "relay.device.getPlatformFacts",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(facts["platform"], "ios-xe");
    assert_eq!(facts["facts"]["platformVersion"], "17.12.1");
    assert_eq!(facts["facts"]["model"], "DRN-9300");
    assert_eq!(facts["facts"]["serial"], "FAKE-SERIAL-001");
    assert_eq!(facts["facts"]["source"], "inventory.collect");

    // Comparison against the valid baseline: eligible, matches.
    let compared = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(compared["baselineId"], job_id);
    assert_eq!(compared["eligible"], true);
    assert_eq!(compared["matches"], true);
    assert_eq!(compared["vendorSpecificCompared"], true);
    assert_eq!(compared["differences"].as_array().unwrap().len(), 0);
}

#[test]
fn inventory_collect_legacy_flat_details_facts_normalized() {
    // A legacy worker (pre-fix shape: flat facts under details.facts
    // only) — the engine normalizes them into the three-layer shape
    // and stores that, so old workers and v19/v20 stored rows keep
    // working without rewriting history.
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_FACTS_SHAPE".to_string(),
        "details-only".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-facts-02", "10.0.99.42");

    let job = submit_inventory(&mut rpc, &admin, &lab, "facts-2-a");
    assert_eq!(job["state"], "closed");
    assert!(job["failureCode"].is_null());
    let job_id = job["jobId"].as_str().unwrap().to_string();

    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let stored = &detail["targets"].as_array().unwrap()[0]["facts"];
    assert_eq!(stored["schema_version"], 1);
    assert_eq!(stored["vendor"], "cisco");
    assert_eq!(stored["platform"], "ios-xe");
    assert_eq!(stored["common"]["model"], "DRN-9300");
    assert_eq!(stored["common"]["serial_number"], "FAKE-SERIAL-001");
    assert_eq!(stored["common"]["os_version"], "17.12.1");
    // The original flat object is retained under source, so the
    // normalization is traceable, not silent.
    assert_eq!(
        stored["source"]["raw_inventory"]["legacy_flat"]["serial"],
        "FAKE-SERIAL-001"
    );

    let facts = rpc.ok(
        "relay.device.getPlatformFacts",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(facts["facts"]["model"], "DRN-9300");
    assert_eq!(facts["facts"]["serial"], "FAKE-SERIAL-001");

    let compared = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(compared["baselineId"], job_id);
    assert_eq!(compared["eligible"], true);
    assert_eq!(compared["matches"], true);
}

#[test]
fn inventory_collect_no_facts_fails_closed() {
    // The worker completed but carried no facts at all: the target
    // fails closed (FACTS_NOT_COLLECTED), no facts are written, and
    // compareBaseline refuses — there is no baseline to compare.
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_FACTS_SHAPE".to_string(),
        "none".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-facts-03", "10.0.99.43");

    let job = submit_inventory(&mut rpc, &admin, &lab, "facts-3-a");
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureCode"], "FACTS_NOT_COLLECTED");
    let job_id = job["jobId"].as_str().unwrap().to_string();

    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let target = &detail["targets"].as_array().unwrap()[0];
    assert_eq!(target["status"], "failed");
    assert_eq!(target["failureCode"], "FACTS_NOT_COLLECTED");
    assert!(target["facts"].is_null());

    // The failed collection did NOT overwrite the pre-set placeholder
    // facts (lab_target seeds them as manual PRE-SET-*): the last
    // known-good facts stand until a successful collection replaces
    // them.
    let facts = rpc.ok(
        "relay.device.getPlatformFacts",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(facts["facts"]["model"], "PRE-SET-MODEL");
    assert_eq!(facts["facts"]["serial"], "PRE-SET-SERIAL");
    assert_eq!(facts["facts"]["source"], "manual");

    let (_code, msg) = rpc.err(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert!(
        msg.contains("No eligible inventory baseline"),
        "unexpected message: {msg}"
    );
}

#[test]
fn inventory_collect_malformed_facts_fails_closed() {
    // A three-layer object with an unknown schema_version is not a
    // usable snapshot: same fail-closed path, distinct code.
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_FACTS_SHAPE".to_string(),
        "malformed".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-facts-04", "10.0.99.44");

    let job = submit_inventory(&mut rpc, &admin, &lab, "facts-4-a");
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureCode"], "FACTS_INVALID");
    let job_id = job["jobId"].as_str().unwrap().to_string();

    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let target = &detail["targets"].as_array().unwrap()[0];
    assert_eq!(target["status"], "failed");
    assert_eq!(target["failureCode"], "FACTS_INVALID");
    assert!(target["facts"].is_null());

    let (_code, msg) = rpc.err(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert!(
        msg.contains("No eligible inventory baseline"),
        "unexpected message: {msg}"
    );
}

#[test]
fn compare_baseline_malformed_and_null_stored_facts_do_not_displace_baseline() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-facts-05", "10.0.99.45");

    // Real inventory first: the eligible baseline.
    let job1 = submit_inventory(&mut rpc, &admin, &lab, "facts-5-a");
    assert_eq!(job1["state"], "closed");
    let job1_id = job1["jobId"].as_str().unwrap().to_string();

    // A NEWER inventory whose stored facts are malformed
    // (schema_version 99) — seeded, since the worker never emits
    // one. It must not qualify, and must not displace the baseline.
    let db = rpc.db();
    let mut bad = three_layer_facts("cisco", "ios-xe", "DRN-9300", "FAKE-SERIAL-001");
    bad["schema_version"] = json!(99);
    seed_closed_inventory_job(
        &db,
        "job-seed-facts-5-malformed",
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [completed_target(&lab.ci_id, bad, json!([]))]}),
        &ts_plus(60),
        None,
        None,
    );
    // An EVEN NEWER inventory with facts:null — the exact shape of
    // the original bug. Also ineligible, also not displacing.
    seed_closed_inventory_job(
        &db,
        "job-seed-facts-5-null",
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [completed_target(&lab.ci_id, Value::Null, json!([]))]}),
        &ts_plus(120),
        None,
        None,
    );
    drop(db);

    // The previous eligible baseline is kept, and the comparison
    // still matches the stored platform facts.
    let kept = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(kept["baselineId"], job1_id);
    assert_eq!(kept["eligible"], true);
    assert_eq!(kept["matches"], true);
}

#[test]
fn compare_baseline_vendor_incompatible_skips_vendor_specific() {
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-facts-06", "10.0.99.46");

    // Real IOS-XE inventory: baseline job A (cisco/ios-xe).
    let job_a = submit_inventory(&mut rpc, &admin, &lab, "facts-6-a");
    assert_eq!(job_a["state"], "closed");
    let job_a_id = job_a["jobId"].as_str().unwrap().to_string();

    // The device was replaced by an EOS box: a NEWER EOS inventory
    // (job B, seeded) and the stored platform facts now say EOS.
    let db = rpc.db();
    seed_closed_inventory_job(
        &db,
        "job-seed-facts-6-eos",
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [completed_target(&lab.ci_id, three_layer_facts("arista", "eos", "DRN-7050X", "DRN7050X000001"), json!([]))]}),
        &ts_plus(60),
        None,
        None,
    );
    db.execute(
        "UPDATE device_platform_facts SET platform = 'eos', platform_version = '17.12.1', model = 'DRN-7050X', serial_from_device = 'DRN7050X000001' WHERE ci_id = ?1",
        params![lab.ci_id],
    )
    .unwrap();
    drop(db);

    // Default: the newest eligible baseline is the EOS job, and the
    // comparison matches the (EOS) stored facts.
    let current = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(current["baselineId"], "job-seed-facts-6-eos");
    assert_eq!(current["eligible"], true);
    assert_eq!(current["matches"], true);
    assert_eq!(current["vendorSpecificCompared"], true);

    // Explicit older IOS-XE baseline against EOS current facts:
    // the snapshot itself is valid (eligible), the common fields
    // differ (drift), but vendor-specific facts are NOT compared
    // across vendors — no vendor difference is reported.
    let drifted = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id, "baselineId": job_a_id}),
    );
    assert_eq!(drifted["baselineId"], job_a_id);
    assert_eq!(drifted["eligible"], true);
    assert_eq!(drifted["matches"], false);
    assert_eq!(drifted["vendorSpecificCompared"], false);
    let fields: Vec<&str> = drifted["differences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["field"].as_str().unwrap())
        .collect();
    assert!(fields.contains(&"model"), "differences: {fields:?}");
    assert!(fields.contains(&"serial"), "differences: {fields:?}");
    assert!(
        fields.iter().all(|f| !f.starts_with("vendor_specific")),
        "vendor-specific must not be compared across vendors: {fields:?}"
    );
}

// ---------------------------------------------------------------------------
// FortiOS as a distinct Relay platform (issue #17, migration v21):
// capabilities, commands, templates, pack, parsing. The platform is
// EXPERIMENTAL until a physical FortiGate test passes against a
// recorded FortiOS version (plan §13); the fake worker emulates the
// Drones DRN-FGT v7.4.1 outputs here, and the live Drones test is
// the separate §14.3 evidence. Read-only only: no apply path exists
// in v0, and submit refuses it before any job row is created.
// ---------------------------------------------------------------------------

/// A fortios lab target, mirroring `lab_target` but with platform
/// facts fortios / 7.4.1 and a pre-set placeholder identity the job
/// must replace from the device.
fn fortios_lab_target(
    rpc: &mut Rpc,
    admin: &str,
    op: &str,
    name: &str,
    address: &str,
) -> LabTarget {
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
        json!({"sessionId": admin, "ciId": ci_id, "platform": "fortios", "platformVersion": "7.4.1", "model": "PRE-SET-MODEL", "serial": "PRE-SET-SERIAL", "source": "manual", "confidence": "unverified"}),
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

/// The fake worker in fortios mode (FAKE_WORKER_PLATFORM=fortios):
/// it emulates DRN-FGT v7.4.1 and advertises all three platforms.
fn fortios_rpc() -> Rpc {
    Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_PLATFORM".to_string(),
        "fortios".to_string(),
    )])
}

/// A three-layer fortios facts object for seeding, mirroring the
/// shape the worker builds (plan §3.2): common identity, Fortinet
/// vendor_specific with the configured `speed` on each interface
/// row, source.vdom_scope "global-only".
fn three_layer_facts_fortios() -> Value {
    json!({
        "schema_version": 1,
        "vendor": "fortinet",
        "platform": "fortios",
        "common": {
            "model": "DRN-FGT",
            "serial_number": "DRN-FGT-000001",
            "os_version": "v7.4.1,build2463,230830 (GA.F)",
            "hostname": "DRN-FGT",
            "interfaces": [
                {"name": "port1", "ip_address": "10.0.0.1", "status": "up", "protocol": ""},
                {"name": "port2", "ip_address": "10.0.1.1", "status": "up", "protocol": ""},
                {"name": "port3", "ip_address": "0.0.0.0", "status": "up", "protocol": ""},
            ],
            "management_addresses": ["10.0.0.1", "10.0.1.1"],
            "hardware_inventory": [{"model": "DRN-FGT", "serial_number": "DRN-FGT-000001"}],
            "software_inventory": [{"name": "fortios", "version": "v7.4.1,build2463,230830 (GA.F)"}],
        },
        "vendor_specific": {"fortinet": {"fortios": {
            "get_system_status": {
                "operation_mode": "NAT",
                "current_virtual_domain": "root",
                "max_virtual_domains": "10",
                "virtual_domains_status": "1 in NAT mode, 0 in TP mode",
                "virtual_domain_configuration": "disable",
                "fips_cc_mode": "disable",
                "ha_mode": "standalone",
                "branch_point": "2463",
                "release_version": "7.4.1",
                "bios_version": "05000000",
            },
            "get_system_interface": [
                {"name": "port1", "mode": "static", "type": "physical", "mtu": "1500", "speed": "auto", "role": "wan", "allowaccess": "ping https ssh"},
                {"name": "port2", "mode": "static", "type": "physical", "mtu": "1500", "speed": "auto", "role": "lan", "allowaccess": "ping https ssh"},
                {"name": "port3", "mode": "static", "type": "physical", "mtu": "1500", "speed": "auto", "role": "dmz", "allowaccess": ""},
            ],
        }}},
        "source": {
            "collection_method": "ssh",
            "commands": ["get system status", "get system interface"],
            "vdom_scope": "global-only",
            "raw_inventory": {},
        },
    })
}

fn job_count(db: &Connection) -> i64 {
    db.query_row("SELECT COUNT(*) FROM relay_jobs", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn fortios_inventory_collect_stores_three_layer_facts_and_baseline_eligible() {
    let mut rpc = fortios_rpc();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = fortios_lab_target(&mut rpc, &admin, &op, "fgt-lab-01", "10.0.99.61");

    // Health before any job: no advertisement yet (the worker has
    // not started), so capabilities are null, never invented.
    let health = rpc.ok("relay.health", json!({"sessionId": admin}));
    assert_eq!(health["worker"]["state"], "stopped");
    assert!(health["worker"]["capabilities"].is_null());
    assert!(health["worker"]["workerVersion"].is_null());

    let job = submit_inventory(&mut rpc, &admin, &lab, "fgt-1-a");
    assert_eq!(job["state"], "closed");
    assert!(job["failureCode"].is_null());
    let job_id = job["jobId"].as_str().unwrap().to_string();

    // Health after the job: the worker advertises, for this launch,
    // with its build version — fortios included.
    let health = rpc.ok("relay.health", json!({"sessionId": admin}));
    assert_eq!(health["worker"]["state"], "running");
    assert_eq!(health["worker"]["workerVersion"], "0.1.0-fake");
    let caps = &health["worker"]["capabilities"];
    // The advertised set is the same read-only lab set as ios-xe /
    // eos — including `config.diff`, which the worker can run but
    // the engine never dispatches in Step 17 (it needs a plan —
    // Step 18). That asymmetry is pre-existing, not a FortiOS
    // invention; submit still refuses config.diff at step 1.
    assert_eq!(
        caps["fortios"].as_array().unwrap(),
        &vec![
            json!("config.backup"),
            json!("config.diff"),
            json!("config.fetch"),
            json!("inventory.collect"),
            json!("precheck.run"),
        ]
    );
    assert!(health["worker"]["advertisementError"].is_null());

    // Stored facts: the §3.2 three-layer shape, Fortinet-specific
    // fields namespaced, source + vdom_scope retained.
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let targets = detail["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["status"], "completed");
    let stored = &targets[0]["facts"];
    assert_eq!(stored["schema_version"], 1);
    assert_eq!(stored["vendor"], "fortinet");
    assert_eq!(stored["platform"], "fortios");
    assert_eq!(stored["common"]["model"], "DRN-FGT");
    // The fake worker's serial is a fake value (FAKE-FGT-001, same
    // convention as ios-xe's FAKE-SERIAL-001) — the live test uses
    // the real DRN-FGT-000001.
    assert_eq!(stored["common"]["serial_number"], "FAKE-FGT-001");
    assert_eq!(
        stored["common"]["os_version"],
        "v7.4.1,build2463,230830 (GA.F)"
    );
    assert_eq!(stored["common"]["hostname"], "DRN-FGT");
    // management_addresses: every assigned L3 address except
    // "unassigned" and "0.0.0.0" — port3's 0.0.0.0 is excluded.
    assert_eq!(
        stored["common"]["management_addresses"],
        json!(["10.0.0.1", "10.0.1.1"])
    );
    assert_eq!(stored["common"]["interfaces"][2]["ip_address"], "0.0.0.0");
    let vs = &stored["vendor_specific"]["fortinet"]["fortios"];
    assert_eq!(vs["get_system_status"]["operation_mode"], "NAT");
    assert_eq!(vs["get_system_status"]["ha_mode"], "standalone");
    assert_eq!(vs["get_system_status"]["current_virtual_domain"], "root");
    assert_eq!(
        vs["get_system_status"]["virtual_domain_configuration"],
        "disable"
    );
    // Configured speed (finding 4): present in both the template
    // rows and the §3.2 example, so a link renegotiation on real
    // hardware cannot become false drift.
    assert_eq!(vs["get_system_interface"][0]["speed"], "auto");
    assert_eq!(vs["get_system_interface"][2]["allowaccess"], "");
    assert_eq!(stored["source"]["vdom_scope"], "global-only");
    assert_eq!(
        stored["source"]["commands"],
        json!(["get system status", "get system interface"])
    );

    // device_platform_facts was written from the device.
    let facts = rpc.ok(
        "relay.device.getPlatformFacts",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(facts["platform"], "fortios");
    assert_eq!(
        facts["facts"]["platformVersion"],
        "v7.4.1,build2463,230830 (GA.F)"
    );
    assert_eq!(facts["facts"]["model"], "DRN-FGT");
    assert_eq!(facts["facts"]["serial"], "FAKE-FGT-001");
    assert_eq!(facts["facts"]["source"], "inventory.collect");

    // Baseline: eligible, matches, vendor-specific compared.
    let compared = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(compared["baselineId"], job_id);
    assert_eq!(compared["eligible"], true);
    assert_eq!(compared["matches"], true);
    assert_eq!(compared["vendorSpecificCompared"], true);
    assert_eq!(compared["differences"].as_array().unwrap().len(), 0);
}

#[test]
fn fortios_compare_baseline_cross_platform_skips_vendor_specific() {
    // Seeded fortios baseline (job A) + a newer EOS inventory (job
    // B) with EOS stored facts: the explicit older fortios baseline
    // is eligible, the common fields differ (drift), but the
    // vendor-specific facts are NOT compared across platforms.
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-fgt-xplat", "10.0.99.62");
    let db = rpc.db();
    seed_closed_inventory_job(
        &db,
        "job-seed-facts-fgt-a",
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [completed_target(&lab.ci_id, three_layer_facts_fortios(), json!([]))]}),
        &ts_plus(0),
        None,
        None,
    );
    seed_closed_inventory_job(
        &db,
        "job-seed-facts-eos-b",
        &lab.ci_id,
        &lab.group_id,
        &json!({"targets": [completed_target(&lab.ci_id, three_layer_facts("arista", "eos", "DRN-7050X", "DRN7050X000001"), json!([]))]}),
        &ts_plus(60),
        None,
        None,
    );
    db.execute(
        "UPDATE device_platform_facts SET platform = 'eos', platform_version = '17.12.1', model = 'DRN-7050X', serial_from_device = 'DRN7050X000001' WHERE ci_id = ?1",
        params![lab.ci_id],
    )
    .unwrap();
    drop(db);

    // Default: newest eligible baseline is the EOS job, matching.
    let current = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(current["baselineId"], "job-seed-facts-eos-b");
    assert_eq!(current["eligible"], true);
    assert_eq!(current["matches"], true);
    assert_eq!(current["vendorSpecificCompared"], true);

    // Explicit fortios baseline against EOS current facts.
    let drifted = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id, "baselineId": "job-seed-facts-fgt-a"}),
    );
    assert_eq!(drifted["baselineId"], "job-seed-facts-fgt-a");
    assert_eq!(drifted["eligible"], true);
    assert_eq!(drifted["matches"], false);
    assert_eq!(drifted["vendorSpecificCompared"], false);
    let fields: Vec<&str> = drifted["differences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["field"].as_str().unwrap())
        .collect();
    assert!(fields.contains(&"model"), "differences: {fields:?}");
    assert!(fields.contains(&"serial"), "differences: {fields:?}");
    assert!(
        fields.iter().all(|f| !f.starts_with("vendor_specific")),
        "vendor-specific must not be compared across platforms: {fields:?}"
    );
}

#[test]
fn fortios_submit_validation_refuses_apply_and_unknown_platform() {
    let mut rpc = fortios_rpc();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = fortios_lab_target(&mut rpc, &admin, &op, "fgt-lab-02", "10.0.99.63");
    let before = job_count(&rpc.db());

    // config.apply is not dispatched at all (v0 has no apply path):
    // refused at step 1, before any job row is created.
    let (code, msg) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "config.apply", "targetCiId": lab.ci_id, "groupId": lab.group_id}),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY");
    assert!(msg.contains("not dispatched"), "unexpected message: {msg}");
    assert_eq!(
        job_count(&rpc.db()),
        before,
        "refused submit must not create a job row"
    );

    // An unknown platform is refused at the advertisement check
    // (step 9b), naming the platform — also with no job row.
    let junos = fortios_lab_target(&mut rpc, &admin, &op, "fgt-lab-03", "10.0.99.64");
    rpc.ok(
        "relay.device.setPlatformFacts",
        json!({"sessionId": admin, "ciId": junos.ci_id, "platform": "junos", "platformVersion": "23.4", "model": "SRX", "serial": "JNPR-1", "source": "manual", "confidence": "unverified"}),
    );
    let (code, msg) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": junos.ci_id, "groupId": junos.group_id}),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY");
    assert!(
        msg.contains("not supported on platform 'junos'"),
        "unexpected message: {msg}"
    );
    assert_eq!(
        job_count(&rpc.db()),
        before,
        "refused submit must not create a job row"
    );

    // And the fortios target itself still submits fine afterwards.
    let job = submit_inventory(&mut rpc, &admin, &lab, "fgt-3-a");
    assert_eq!(job["state"], "closed");
    assert!(job["failureCode"].is_null());
}

#[test]
fn fortios_node_capabilities_from_stored_advertisement() {
    // relay.node.get reports the enrolled node's stored
    // advertisement (v21 relays.capabilities_json), flattened to
    // the sorted unique list the RelayNode contract carries — and
    // empty, never invented, when nothing was ever advertised.
    let mut rpc = fortios_rpc();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = fortios_lab_target(&mut rpc, &admin, &op, "fgt-lab-04", "10.0.99.65");

    let node = rpc.ok(
        "relay.node.register",
        json!({"sessionId": admin, "groupId": lab.group_id, "displayName": "fgt-node-01", "version": "0.1.0-fake"}),
    );
    let node_id = node["id"].as_str().unwrap().to_string();
    let got = rpc.ok(
        "relay.node.get",
        json!({"sessionId": admin, "nodeId": node_id}),
    );
    assert_eq!(got["capabilities"], json!([]));

    // Nothing in v0 writes the column; a stored advertisement (as
    // a future remote node would carry) is flattened on read.
    let db = rpc.db();
    db.execute(
        "UPDATE relays SET capabilities_json = ?1 WHERE id = ?2",
        params![
            serde_json::to_string(&json!({
                "fortios": ["inventory.collect", "config.fetch"],
                "ios-xe": ["inventory.collect"],
            }))
            .unwrap(),
            node_id
        ],
    )
    .unwrap();
    drop(db);
    let got = rpc.ok(
        "relay.node.get",
        json!({"sessionId": admin, "nodeId": node_id}),
    );
    assert_eq!(
        got["capabilities"],
        json!(["config.fetch", "inventory.collect"])
    );

    // An unparseable stored value fails closed to empty, never to
    // an invented capability set.
    let db = rpc.db();
    db.execute(
        "UPDATE relays SET capabilities_json = 'not-json{' WHERE id = ?1",
        params![node_id],
    )
    .unwrap();
    drop(db);
    let got = rpc.ok(
        "relay.node.get",
        json!({"sessionId": admin, "nodeId": node_id}),
    );
    assert_eq!(got["capabilities"], json!([]));
}

#[test]
fn local_worker_node_row_lifecycle() {
    // Issue #21: the local worker's `relays` row is auto-created on
    // spawn (id "local"), replaced on restart (new launch nonce),
    // and never looks live once the worker is dead. The launch
    // nonce itself is not in the public RelayNode shape, so the
    // replacement is asserted via a direct DB read.
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();

    // No worker has spawned yet: no local row anywhere.
    let (code, msg) = rpc.err(
        "relay.node.get",
        json!({"sessionId": admin, "nodeId": "local"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(msg.contains("not found"), "unexpected message: {msg}");
    let list = rpc.ok("relay.node.list", json!({"sessionId": admin}));
    assert!(list.as_array().unwrap().iter().all(|n| n["id"] != "local"));

    // A job spawns the worker — the row appears with the CURRENT
    // launch's validated advertisement.
    let lab = lab_target(&mut rpc, &admin, &op, "sw-local-01", "10.0.99.71");
    let job = submit_inventory(&mut rpc, &admin, &lab, "local-1-a");
    assert_eq!(job["state"], "closed");
    assert!(job["failureCode"].is_null());

    let got = rpc.ok(
        "relay.node.get",
        json!({"sessionId": admin, "nodeId": "local"}),
    );
    assert_eq!(got["name"], "Local Relay Worker");
    assert_eq!(got["state"], "enrolled");
    assert_eq!(got["groupId"], "rg-lab");
    assert_eq!(got["version"], "0.1.0-fake");
    assert_eq!(
        got["capabilities"],
        json!([
            "config.backup",
            "config.diff",
            "config.fetch",
            "inventory.collect",
            "precheck.run"
        ])
    );
    assert!(got["lastHeartbeat"].is_string());
    let list = rpc.ok("relay.node.list", json!({"sessionId": admin}));
    assert!(list.as_array().unwrap().iter().any(|n| n["id"] == "local"));
    let db = rpc.db();
    let launch_a: String = db
        .query_row(
            "SELECT identity_ref FROM relays WHERE id = 'local'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!launch_a.is_empty());
    drop(db);

    // Kill the worker process (crash simulation): the row must stop
    // looking live WITHOUT any intervening submit.
    let health = rpc.ok("relay.health", json!({"sessionId": admin}));
    let pid = health["worker"]["pid"].as_i64().unwrap();
    assert!(pid > 0);
    let status = std::process::Command::new("kill")
        .arg("-9")
        .arg(pid.to_string())
        .status()
        .unwrap();
    assert!(status.success());
    // Poll node.get itself until the engine sees the death (bounded
    // — the read-path guard reaps the child via try_wait, so this is
    // the behaviour under test, not a timing assumption; api() is
    // used, not err(), because node.get legitimately succeeds until
    // the death lands). Note relay.health still reports the worker
    // "running" until the next submit notices the death —
    // pre-existing supervisor behaviour, out of scope for #21.
    let mut dead = false;
    for _ in 0..50 {
        if rpc
            .api(
                "relay.node.get",
                json!({"sessionId": admin, "nodeId": "local"}),
            )
            .is_err()
        {
            dead = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        dead,
        "local row still looks live after the worker was killed"
    );
    let list = rpc.ok("relay.node.list", json!({"sessionId": admin}));
    assert!(list.as_array().unwrap().iter().all(|n| n["id"] != "local"));

    // The next submit restarts the worker — the row is REPLACED
    // (new launch nonce), never inherited.
    let job = submit_inventory(&mut rpc, &admin, &lab, "local-1-b");
    assert_eq!(job["state"], "closed");
    assert!(job["failureCode"].is_null());
    let got = rpc.ok(
        "relay.node.get",
        json!({"sessionId": admin, "nodeId": "local"}),
    );
    assert_eq!(got["state"], "enrolled");
    assert_eq!(got["version"], "0.1.0-fake");
    assert_eq!(
        got["capabilities"],
        json!([
            "config.backup",
            "config.diff",
            "config.fetch",
            "inventory.collect",
            "precheck.run"
        ])
    );
    let db = rpc.db();
    let launch_b: String = db
        .query_row(
            "SELECT identity_ref FROM relays WHERE id = 'local'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(db);
    assert_ne!(
        launch_a, launch_b,
        "restart must replace the row, not inherit it"
    );

    // The local node is supervisor-managed: admin suspend/revoke
    // are refused, not silently undone at the next spawn.
    let (code, msg) = rpc.err(
        "relay.node.suspend",
        json!({"sessionId": admin, "nodeId": "local"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("managed by the supervisor"),
        "unexpected message: {msg}"
    );
    let (code, msg) = rpc.err(
        "relay.node.revoke",
        json!({"sessionId": admin, "nodeId": "local"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("managed by the supervisor"),
        "unexpected message: {msg}"
    );
    let got = rpc.ok(
        "relay.node.get",
        json!({"sessionId": admin, "nodeId": "local"}),
    );
    assert_eq!(got["state"], "enrolled");
}

#[test]
fn local_worker_node_row_pruned_on_engine_restart() {
    // Issue #21: a "local" row surviving an engine restart can only
    // describe a dead launch — startup prunes it before any spawn.
    let mut rpc = Rpc::new();
    let (_admin, _op, _appr, _ro) = rpc.users();

    // Plant a stale leftover row directly in the DB.
    let db = rpc.db();
    db.execute(
        "INSERT INTO relays(id, group_id, display_name, identity_ref, state, version, last_heartbeat_at, capabilities_json, created_by, created_at, updated_by, updated_at) VALUES ('local', 'rg-lab', 'Local Relay Worker', 'stale-launch', 'enrolled', '0.0.0-old', '2020-01-01T00:00:00Z', '{\"ios-xe\": [\"inventory.collect\"]}', 'system:relay', '2020-01-01T00:00:00Z', 'system:relay', '2020-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    drop(db);

    rpc.restart();
    let admin = rpc.login_as("admin");

    // Pruned at startup, before any worker spawn.
    let (code, _) = rpc.err(
        "relay.node.get",
        json!({"sessionId": admin, "nodeId": "local"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let db = rpc.db();
    let n: i64 = db
        .query_row("SELECT COUNT(*) FROM relays WHERE id = 'local'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn fortios_malformed_facts_fail_closed() {
    // A three-layer object with an unknown schema_version is not a
    // usable snapshot — same fail-closed path as ios-xe, distinct
    // code, and the pre-set placeholder facts stand.
    let mut rpc = Rpc::new_with_extra_env(vec![
        ("FAKE_WORKER_PLATFORM".to_string(), "fortios".to_string()),
        (
            "FAKE_WORKER_FACTS_SHAPE".to_string(),
            "malformed".to_string(),
        ),
    ]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = fortios_lab_target(&mut rpc, &admin, &op, "fgt-lab-05", "10.0.99.66");

    let job = submit_inventory(&mut rpc, &admin, &lab, "fgt-5-a");
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureCode"], "FACTS_INVALID");
    let job_id = job["jobId"].as_str().unwrap().to_string();

    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let target = &detail["targets"].as_array().unwrap()[0];
    assert_eq!(target["status"], "failed");
    assert_eq!(target["failureCode"], "FACTS_INVALID");
    assert!(target["facts"].is_null());

    let facts = rpc.ok(
        "relay.device.getPlatformFacts",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(facts["facts"]["model"], "PRE-SET-MODEL");
    assert_eq!(facts["facts"]["serial"], "PRE-SET-SERIAL");

    let (_code, msg) = rpc.err(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert!(
        msg.contains("No eligible inventory baseline"),
        "unexpected message: {msg}"
    );
}

#[test]
fn fortios_config_fetch_and_backup_complete() {
    // Read-only config jobs against the fortios target complete
    // with evidence; the backup is the review-approved flash-write
    // exception (execute backup config flash molecule-backup.conf),
    // exercised live against the Drones FortiGate in §14.3.
    let mut rpc = fortios_rpc();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = fortios_lab_target(&mut rpc, &admin, &op, "fgt-lab-06", "10.0.99.67");

    let fetch = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "config.fetch", "targetCiId": lab.ci_id, "groupId": lab.group_id, "idempotencyKey": "fgt-6-fetch"}),
    );
    assert_eq!(fetch["state"], "closed");
    assert!(fetch["failureCode"].is_null());
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": fetch["jobId"].as_str().unwrap()}),
    );
    // evidenceRefs are evidence ID strings; resolve one and check
    // the stored bytes hash == the reported sha256.
    let refs = detail["targets"][0]["evidenceRefs"].as_array().unwrap();
    assert_eq!(refs.len(), 1);
    let ev = rpc.ok(
        "relay.evidence.get",
        json!({"sessionId": admin, "evidenceId": refs[0].as_str().unwrap()}),
    );
    let content = ev["content"].as_str().unwrap();
    assert!(
        content.contains("config.fetch"),
        "unexpected content: {content}"
    );
    assert_eq!(
        sha256_hex(content.as_bytes()),
        ev["sha256"].as_str().unwrap(),
        "API content hash must match"
    );
    // The worker's config details pass through to the stored
    // outcome (hashes + flags — no raw config text, no secrets):
    // runningSha256 is the evidence sha, startup is null for
    // fortios (no startup-config), isBackup false.
    assert_eq!(
        detail["targets"][0]["details"]["runningSha256"],
        ev["sha256"]
    );
    assert_eq!(detail["targets"][0]["details"]["isBackup"], false);
    assert!(detail["targets"][0]["details"]["startupSha256"].is_null());

    let backup = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "config.backup", "targetCiId": lab.ci_id, "groupId": lab.group_id, "idempotencyKey": "fgt-6-backup"}),
    );
    assert_eq!(backup["state"], "closed");
    assert!(backup["failureCode"].is_null());
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": backup["jobId"].as_str().unwrap()}),
    );
    let refs = detail["targets"][0]["evidenceRefs"].as_array().unwrap();
    assert_eq!(refs.len(), 1);
    let ev = rpc.ok(
        "relay.evidence.get",
        json!({"sessionId": admin, "evidenceId": refs[0].as_str().unwrap()}),
    );
    let content = ev["content"].as_str().unwrap();
    assert!(
        content.contains("config.backup"),
        "unexpected content: {content}"
    );
    assert_eq!(
        sha256_hex(content.as_bytes()),
        ev["sha256"].as_str().unwrap(),
        "API content hash must match"
    );
    // Backup details: the fixed device filename + the device's
    // confirmation line, and backupSha256 == the evidence sha.
    assert_eq!(detail["targets"][0]["details"]["isBackup"], true);
    assert_eq!(
        detail["targets"][0]["details"]["backupSha256"],
        ev["sha256"]
    );
    assert_eq!(
        detail["targets"][0]["details"]["deviceBackupFile"],
        "molecule-backup.conf"
    );
    assert_eq!(
        detail["targets"][0]["details"]["deviceBackupConfirmation"],
        "Configuration saved to flash:molecule-backup.conf."
    );
}

// ---------------------------------------------------------------------------
// Issue #16 — worker envelope-rejection reason preserved end to end.
// The worker's rejected result is evaluated by `evaluate_result`'s
// rejected branch (before the capabilityResults lookup), mapped
// through the fixed §3.5 table, and surfaced as the job-level
// `rejection` object, the target's `rejected` outcome, and the
// audit reason — never as MISSING_TARGET_RESULT. `run_job`
// correlates results by dispatchId: a stale/duplicate/conflicting
// or late result is ignored + audited, never evaluated.
// ---------------------------------------------------------------------------

/// The §3.5 mapping table, as the engine implements it: (reason,
/// check id, failure code, safe message for an ios-xe target).
fn rejection_mapping_table() -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    vec![
        ("bad-signature", "envelope_check_1", "ENVELOPE_BAD_SIGNATURE",
         "The job was rejected because its authentication signature did not verify."),
        ("expired", "envelope_check_2", "ENVELOPE_EXPIRED",
         "The job was rejected because it arrived after its expiry time."),
        ("nonce-replay", "envelope_check_3", "ENVELOPE_NONCE_REPLAY",
         "The job was rejected because the worker had already accepted this job."),
        ("wrong-relay-group", "envelope_check_4", "ENVELOPE_WRONG_GROUP",
         "The job was rejected because it was addressed to a different relay group."),
        ("unsupported-capability", "envelope_check_5", "CAPABILITY_NOT_SUPPORTED",
         "The worker does not support this capability on IOS-XE."),
        ("plan-unexpected", "envelope_check_6", "ENVELOPE_PLAN_UNEXPECTED",
         "The job was rejected because it carried a check plan for a capability that takes none."),
        ("plan-required", "envelope_check_6", "ENVELOPE_PLAN_REQUIRED",
         "The job was rejected because it did not carry the check plan this capability requires."),
        ("malformed-envelope", "envelope_check_0", "ENVELOPE_MALFORMED",
         "The job was rejected because its envelope was malformed."),
    ]
}

/// The audit reason for one job's relay.job.failed transition.
fn audit_failed_reason(db: &Connection, job_id: &str) -> String {
    db.query_row(
        "SELECT reason FROM audit WHERE action = 'relay.job.failed' AND resource = ?1 ORDER BY rowid DESC LIMIT 1",
        params![job_id],
        |r| r.get(0),
    )
    .unwrap()
}

/// The RELAY_JOB_FAILED outbox payload for one job (the newest).
fn outbox_failed_payload(db: &Connection, job_id: &str) -> Value {
    let raw: String = db
        .query_row(
            "SELECT payload_json FROM itsm_outbox WHERE event_type = 'molecule.relay.job.failed' AND payload_json LIKE ?1 ORDER BY aggregate_sequence DESC LIMIT 1",
            params![format!("%{job_id}%")],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&raw).unwrap()
}

/// How many outbox events of one type name this job.
fn outbox_event_count(db: &Connection, job_id: &str, event_type: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM itsm_outbox WHERE entity_type = 'relay_job' AND entity_id = ?1 AND event_type = ?2",
        params![job_id, event_type],
        |r| r.get(0),
    )
    .unwrap()
}

/// The stored result document (`relay_jobs.result_json`) for one job.
fn stored_result_json(db: &Connection, job_id: &str) -> Value {
    let raw: String = db
        .query_row(
            "SELECT result_json FROM relay_jobs WHERE id = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&raw).unwrap()
}

/// How many RELAY_JOB_FAILED outbox events name this job.
fn outbox_failed_count(db: &Connection, job_id: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM itsm_outbox WHERE event_type = 'molecule.relay.job.failed' AND payload_json LIKE ?1",
        params![format!("%{job_id}%")],
        |r| r.get(0),
    )
    .unwrap()
}

/// How many stale-result audit rows name this job.
fn stale_audit_count(db: &Connection, job_id: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM audit WHERE action = 'relay.protocol.stale_result' AND resource = ?1",
        params![job_id],
        |r| r.get(0),
    )
    .unwrap()
}

/// `relay.health`'s staleResultsIgnored counter (issue #16 §6.3).
fn health_stale_ignored(rpc: &mut Rpc, admin: &str) -> i64 {
    let health = rpc.ok("relay.health", json!({"sessionId": admin}));
    health["staleResultsIgnored"].as_i64().unwrap()
}

/// A fresh temp path for the fake worker's FAKE_WORKER_DISPATCH_LOG.
fn dispatch_log_path() -> std::path::PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let p = std::env::temp_dir().join(format!("mol-f16-dispatch-{}-{n}.log", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

#[test]
fn rejection_mapping_table_all_eight_reasons() {
    // §9.2 item 1: every reason in the §3.5 table, one engine per
    // reason (the fake worker's reject mode is per-engine env).
    // The job closes failed with the mapped code, the job-level
    // rejection object, the target's rejected outcome, the audit
    // reason naming reason + check, the outbox payload carrying
    // IDs/status/kind/code only, and the audit chain verifies.
    for (reason, check_id, code, message) in rejection_mapping_table() {
        let mut rpc =
            Rpc::new_with_extra_env(vec![("FAKE_WORKER_REJECT".to_string(), reason.to_string())]);
        let (admin, op, _appr, _ro) = rpc.users();
        let lab = lab_target(
            &mut rpc,
            &admin,
            &op,
            &format!("sw-rej-{reason}"),
            "10.0.99.71",
        );
        let job = submit_inventory(&mut rpc, &admin, &lab, &format!("rej-{reason}"));
        assert_eq!(job["state"], "closed", "reason {reason}");
        assert_eq!(job["failureKind"], "protocol-response", "reason {reason}");
        assert_eq!(job["failureCode"], code, "reason {reason}");
        let job_id = job["jobId"].as_str().unwrap().to_string();
        let detail = rpc.ok(
            "relay.job.get",
            json!({"sessionId": admin, "jobId": job_id}),
        );
        // Job-level rejection object (§3.6).
        let rej = &detail["job"]["rejection"];
        assert_eq!(rej["reasonKey"], reason, "reason {reason}");
        assert_eq!(rej["checkId"], check_id, "reason {reason}");
        assert_eq!(rej["stage"], "envelope_validation", "reason {reason}");
        assert_eq!(rej["failureCode"], code, "reason {reason}");
        assert_eq!(rej["message"], message, "reason {reason}");
        assert!(rej.get("redispatched").is_none(), "reason {reason}");
        if reason == "malformed-envelope" {
            assert_eq!(rej["offendingField"], "nonce", "reason {reason}");
        } else if reason == "unsupported-capability" {
            // Plan §5.2: the offending field is the field NAME
            // ("platform" for check 5, the missingField value for
            // check 0) — never the worker's value.
            assert_eq!(rej["offendingField"], "platform", "reason {reason}");
        } else {
            assert!(rej["offendingField"].is_null(), "reason {reason}");
        }
        // Per-target rejected outcome (§5.2).
        let target = &detail["targets"][0];
        assert_eq!(target["ciId"], lab.ci_id, "reason {reason}");
        assert_eq!(target["status"], "rejected", "reason {reason}");
        assert_eq!(
            target["failureKind"], "protocol-response",
            "reason {reason}"
        );
        assert_eq!(target["failureCode"], code, "reason {reason}");
        assert_eq!(target["summary"], message, "reason {reason}");
        assert_eq!(
            target["details"]["stage"], "envelope_validation",
            "reason {reason}"
        );
        assert_eq!(target["details"]["checkId"], check_id, "reason {reason}");
        assert_eq!(target["details"]["reasonKey"], reason, "reason {reason}");
        assert_eq!(
            target["evidenceRefs"].as_array().unwrap().len(),
            0,
            "reason {reason}"
        );
        // No evidence, no facts: a rejection collects nothing.
        let db = rpc.db();
        let ev_rows: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM device_evidence WHERE job_id = ?1",
                params![job_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ev_rows, 0, "reason {reason}");
        // Audit reason names the rejection (§6.2).
        let audit = audit_failed_reason(&db, &job_id);
        assert!(
            audit.contains(&format!("(rejected: {reason} check: {check_id})")),
            "reason {reason}: audit {audit}"
        );
        // Outbox payload: IDs + status + kind/code only (§6.4) —
        // no reason text, no raw details.
        let payload = outbox_failed_payload(&db, &job_id);
        assert_eq!(payload["jobId"], job_id, "reason {reason}");
        assert_eq!(
            payload["capability"], "inventory.collect",
            "reason {reason}"
        );
        assert_eq!(payload["ciId"], lab.ci_id, "reason {reason}");
        assert_eq!(payload["groupId"], lab.group_id, "reason {reason}");
        assert_eq!(
            payload["failureKind"], "protocol-response",
            "reason {reason}"
        );
        assert_eq!(payload["failureCode"], code, "reason {reason}");
        assert_eq!(
            payload.as_object().unwrap().len(),
            6,
            "reason {reason}: outbox payload must carry exactly the six fields, got {payload}"
        );
        assert!(
            payload.to_string().len() < 256 * 1024,
            "reason {reason}: outbox payload must fit the 256 KiB cap"
        );
        // §9.4 item 3: exactly one failed + one evaluated + one
        // closed event — no duplicate transitions.
        assert_eq!(
            outbox_event_count(&db, &job_id, "molecule.relay.job.failed"),
            1,
            "reason {reason}"
        );
        assert_eq!(
            outbox_event_count(&db, &job_id, "molecule.relay.job.evaluated"),
            1,
            "reason {reason}"
        );
        assert_eq!(
            outbox_event_count(&db, &job_id, "molecule.relay.job.closed"),
            1,
            "reason {reason}"
        );
        // §9.4 item 6: the stored result doc carries no facts and
        // no evidence refs — a rejection collects nothing.
        let stored = stored_result_json(&db, &job_id);
        assert!(stored.get("facts").is_none(), "reason {reason}");
        assert!(stored.get("evidenceRefs").is_none(), "reason {reason}");
        assert!(
            stored["targets"][0].get("facts").is_none(),
            "reason {reason}"
        );
        drop(db);
        // The audit chain still verifies after the rejection.
        let v = rpc.ok("audit.verifyChain", json!({"sessionId": admin}));
        assert_eq!(v["valid"], true, "reason {reason}");
        assert!(v["checked"].as_i64().unwrap() > 0, "reason {reason}");
    }
}

#[test]
fn rejection_missing_dispatch_id_fails_malformed() {
    // §9.2 item 2: a result with no dispatchId is a protocol
    // violation — the job fails closed with MALFORMED_RESULT, and
    // carries no rejection object (nothing was validated).
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_NO_DISPATCH_ID".to_string(),
        "1".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rej-nodid", "10.0.99.72");
    let job = submit_inventory(&mut rpc, &admin, &lab, "rej-nodid");
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureKind"], "protocol-response");
    assert_eq!(job["failureCode"], "MALFORMED_RESULT");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    assert!(detail["job"]["rejection"].is_null());
}

#[test]
fn stale_wrong_dispatch_id_ignored_real_result_accepted() {
    // §9.2 item 3: a signed result naming an unknown dispatchId
    // is ignored + audited; the real result is then accepted and
    // the job completes.
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_STALE_RESULT".to_string(),
        "wrong-id".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-stale-id", "10.0.99.73");
    let before = health_stale_ignored(&mut rpc, &admin);
    let job = submit_inventory(&mut rpc, &admin, &lab, "stale-id");
    assert_eq!(job["state"], "closed");
    assert!(job["failureCode"].is_null(), "job must complete: {job}");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    assert!(health_stale_ignored(&mut rpc, &admin) > before);
    let db = rpc.db();
    assert_eq!(stale_audit_count(&db, &job_id), 1);
    let reason: String = db
        .query_row(
            "SELECT reason FROM audit WHERE action = 'relay.protocol.stale_result' AND resource = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(reason.contains(&job_id), "stale audit reason: {reason}");
}

#[test]
fn duplicate_rejection_emits_one_failed_event() {
    // §9.2 item 4: a two-target job whose rejected results are
    // each duplicated: the job fails once — exactly one
    // RELAY_JOB_FAILED event, and the duplicates are ignored.
    let mut rpc = Rpc::new_with_extra_env(vec![
        (
            "FAKE_WORKER_REJECT".to_string(),
            "unsupported-capability".to_string(),
        ),
        (
            "FAKE_WORKER_STALE_RESULT".to_string(),
            "duplicate".to_string(),
        ),
    ]);
    let (admin, op, _appr, _ro) = rpc.users();
    let (a, b) = lab_target_pair(
        &mut rpc,
        &admin,
        &op,
        "sw-dup-a",
        "10.0.99.74",
        "sw-dup-b",
        "10.0.99.75",
    );
    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiIds": [a.ci_id, b.ci_id], "groupId": a.group_id, "idempotencyKey": "dup-rej"}),
    );
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureCode"], "CAPABILITY_NOT_SUPPORTED");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let db = rpc.db();
    assert_eq!(outbox_failed_count(&db, &job_id), 1);
    // §9.4 item 5: the duplicate rejection created no second
    // failed transition either (one relay.job.failed audit row).
    let failed_audits: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM audit WHERE action = 'relay.job.failed' AND resource = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(failed_audits, 1);
    assert!(stale_audit_count(&db, &job_id) >= 1);
    drop(db);
    assert!(health_stale_ignored(&mut rpc, &admin) >= 1);
}

#[test]
fn conflicting_duplicate_keeps_rejection_code() {
    // §9.2 item 5: after a rejected result, a completed result
    // for the same dispatchId is stale — the job stays failed
    // with the rejection code, never completed. The stale line is
    // only observed on the NEXT dispatch (run_job returns on the
    // first result, leaving the duplicate in the pipe), so this
    // is a two-target job: the first target's conflict is
    // flushed — ignored + audited — during the second target's
    // dispatch, before its own rejected result is read.
    let mut rpc = Rpc::new_with_extra_env(vec![
        (
            "FAKE_WORKER_REJECT".to_string(),
            "unsupported-capability".to_string(),
        ),
        (
            "FAKE_WORKER_STALE_RESULT".to_string(),
            "conflict".to_string(),
        ),
    ]);
    let (admin, op, _appr, _ro) = rpc.users();
    let (a, b) = lab_target_pair(
        &mut rpc,
        &admin,
        &op,
        "sw-conflict-a",
        "10.0.99.76",
        "sw-conflict-b",
        "10.0.99.77",
    );
    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiIds": [a.ci_id, b.ci_id], "groupId": a.group_id, "idempotencyKey": "conflict-rej"}),
    );
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureKind"], "protocol-response");
    assert_eq!(job["failureCode"], "CAPABILITY_NOT_SUPPORTED");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    assert_eq!(
        detail["job"]["rejection"]["reasonKey"],
        "unsupported-capability"
    );
    let targets = detail["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().all(|t| t["status"] == "rejected"));
    // The first target's conflict was ignored, not evaluated.
    assert!(health_stale_ignored(&mut rpc, &admin) >= 1);
    let db = rpc.db();
    assert!(stale_audit_count(&db, &job_id) >= 1);
    assert_eq!(outbox_failed_count(&db, &job_id), 1);
}

#[test]
fn late_result_after_expiry_keeps_expired_job() {
    // §9.2 item 6 (~45 s): a worker silent past the ack window
    // expires the job ACK_TIMEOUT at 40 s; the late answer never
    // revives it — but the next job for the same target completes.
    let mut rpc = Rpc::new_with_extra_env(vec![
        (
            "FAKE_WORKER_SILENT_FIRST_DISPATCH".to_string(),
            "1".to_string(),
        ),
        ("FAKE_WORKER_SILENT_SECONDS".to_string(), "45".to_string()),
    ]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-late", "10.0.99.77");
    let job1 = submit_inventory(&mut rpc, &admin, &lab, "late-1");
    assert_eq!(job1["state"], "expired");
    assert_eq!(job1["failureKind"], "protocol-response");
    assert_eq!(job1["failureCode"], "ACK_TIMEOUT");
    let job2 = submit_inventory(&mut rpc, &admin, &lab, "late-2");
    assert_eq!(job2["state"], "closed");
    assert!(
        job2["failureCode"].is_null(),
        "second job must complete: {job2}"
    );
}

#[test]
fn rejection_malformed_variants_fail_closed() {
    // §9.2 item 7: a rejected result that violates the engine's
    // validation fails the job MALFORMED_RESULT — the worker's
    // raw details are never trusted.
    for variant in [
        "unknown-reason",
        "oversized-details",
        "prohibited-summary",
        "with-capability-results",
    ] {
        let mut rpc = Rpc::new_with_extra_env(vec![
            (
                "FAKE_WORKER_REJECT".to_string(),
                "unsupported-capability".to_string(),
            ),
            (
                "FAKE_WORKER_REJECT_MALFORMED".to_string(),
                variant.to_string(),
            ),
        ]);
        let (admin, op, _appr, _ro) = rpc.users();
        let lab = lab_target(
            &mut rpc,
            &admin,
            &op,
            &format!("sw-mal-{variant}"),
            "10.0.99.78",
        );
        let job = submit_inventory(&mut rpc, &admin, &lab, &format!("mal-{variant}"));
        assert_eq!(job["state"], "closed", "variant {variant}");
        assert_eq!(job["failureKind"], "protocol-response", "variant {variant}");
        assert_eq!(job["failureCode"], "MALFORMED_RESULT", "variant {variant}");
        let job_id = job["jobId"].as_str().unwrap().to_string();
        let detail = rpc.ok(
            "relay.job.get",
            json!({"sessionId": admin, "jobId": job_id}),
        );
        assert!(detail["job"]["rejection"].is_null(), "variant {variant}");
    }
}

#[test]
fn rejection_bad_signature_fails_malformed() {
    // §9.2 item 8: a rejected result signed with the wrong key
    // fails signature verification — MALFORMED_RESULT, no
    // rejection object.
    let mut rpc = Rpc::new_with_extra_env(vec![
        (
            "FAKE_WORKER_REJECT".to_string(),
            "unsupported-capability".to_string(),
        ),
        ("FAKE_WORKER_BAD_SIG".to_string(), "1".to_string()),
    ]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-badsig", "10.0.99.79");
    let job = submit_inventory(&mut rpc, &admin, &lab, "badsig-rej");
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureKind"], "protocol-response");
    assert_eq!(job["failureCode"], "MALFORMED_RESULT");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    assert!(detail["job"]["rejection"].is_null());
}

#[test]
fn stale_wrong_job_id_ignored() {
    // §9.2 item 9: a signed result naming another job is ignored
    // + audited; the real result is accepted and the job
    // completes — no job row is affected by the foreign result.
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_STALE_RESULT".to_string(),
        "wrong-job".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-wrongjob", "10.0.99.80");
    let before = health_stale_ignored(&mut rpc, &admin);
    let job = submit_inventory(&mut rpc, &admin, &lab, "wrong-job");
    assert_eq!(job["state"], "closed");
    assert!(job["failureCode"].is_null(), "job must complete: {job}");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    assert!(health_stale_ignored(&mut rpc, &admin) > before);
    let db = rpc.db();
    assert_eq!(stale_audit_count(&db, &job_id), 1);
    let reason: String = db
        .query_row(
            "SELECT reason FROM audit WHERE action = 'relay.protocol.stale_result' AND resource = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .unwrap();
    // The stale audit row names the job being read for (its
    // reason carries the got/expected dispatchIds); the foreign
    // jobId is proven by the job completing anyway.
    assert!(reason.contains(&job_id), "stale audit reason: {reason}");
}

#[test]
fn ack_timeout_redispatch_nonce_replay() {
    // §9.2 item 10 (~25 s): the first dispatch stays silent past
    // the 20 s ack timeout, so the engine re-dispatches with a
    // FRESH dispatchId; the worker — same process, so its
    // per-process seen-set still holds the nonce — rejects the
    // replay with nonce-replay, and the accepted rejection
    // carries redispatched: true.
    let log = dispatch_log_path();
    let mut rpc = Rpc::new_with_extra_env(vec![
        (
            "FAKE_WORKER_SILENT_FIRST_DISPATCH".to_string(),
            "1".to_string(),
        ),
        ("FAKE_WORKER_SILENT_SECONDS".to_string(), "25".to_string()),
        ("FAKE_WORKER_NONCE_REPLAY".to_string(), "1".to_string()),
        (
            "FAKE_WORKER_DISPATCH_LOG".to_string(),
            log.to_string_lossy().into_owned(),
        ),
    ]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-redispatch", "10.0.99.81");
    let job = submit_inventory(&mut rpc, &admin, &lab, "redispatch");
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureKind"], "protocol-response");
    assert_eq!(job["failureCode"], "ENVELOPE_NONCE_REPLAY");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let rej = &detail["job"]["rejection"];
    assert_eq!(rej["reasonKey"], "nonce-replay");
    assert_eq!(rej["checkId"], "envelope_check_3");
    assert_eq!(rej["redispatched"], true);
    let db = rpc.db();
    let audit = audit_failed_reason(&db, &job_id);
    assert!(
        audit.contains("(rejected: nonce-replay check: envelope_check_3 redispatched)"),
        "audit: {audit}"
    );
    drop(db);
    // The dispatch log proves the re-dispatch carried a fresh id.
    let lines = std::fs::read_to_string(&log).unwrap();
    let mut rows: Vec<(&str, &str)> = lines.lines().filter_map(|l| l.split_once(' ')).collect();
    rows.retain(|(j, _)| *j == job_id);
    assert_eq!(rows.len(), 2, "dispatch log: {lines}");
    assert_ne!(rows[0].1, rows[1].1, "the two dispatchIds must differ");
    let _ = std::fs::remove_file(&log);
}

#[test]
fn rejection_multi_target_nonce_replay_second_target() {
    // §9.3 item 5: with nonce tracking on, a two-target job
    // replays the SAME nonce on both dispatches (nonce is
    // per-job), so the second target is rejected nonce-replay
    // while the first completes — the job fails with the
    // rejection code. (The multi-target nonce scope itself is
    // issue #24/G14; this test pins the CURRENT behaviour.)
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_NONCE_REPLAY".to_string(),
        "1".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let (a, b) = lab_target_pair(
        &mut rpc,
        &admin,
        &op,
        "sw-nr-a",
        "10.0.99.82",
        "sw-nr-b",
        "10.0.99.83",
    );
    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiIds": [a.ci_id, b.ci_id], "groupId": a.group_id, "idempotencyKey": "nr-two"}),
    );
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureKind"], "protocol-response");
    assert_eq!(job["failureCode"], "ENVELOPE_NONCE_REPLAY");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let targets = detail["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0]["status"], "completed");
    assert_eq!(targets[1]["status"], "rejected");
    assert_eq!(targets[1]["failureCode"], "ENVELOPE_NONCE_REPLAY");
    assert_eq!(detail["job"]["rejection"]["reasonKey"], "nonce-replay");
}

#[test]
fn rejection_all_targets_same_reason() {
    // §9.3 item 6: every target rejects with the same reason —
    // the job fails once with that code, both targets rejected.
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_REJECT".to_string(),
        "unsupported-capability".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let (a, b) = lab_target_pair(
        &mut rpc,
        &admin,
        &op,
        "sw-all-a",
        "10.0.99.84",
        "sw-all-b",
        "10.0.99.85",
    );
    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiIds": [a.ci_id, b.ci_id], "groupId": a.group_id, "idempotencyKey": "all-rej"}),
    );
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureCode"], "CAPABILITY_NOT_SUPPORTED");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    let targets = detail["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().all(|t| t["status"] == "rejected"));
    assert_eq!(
        detail["job"]["rejection"]["reasonKey"],
        "unsupported-capability"
    );
    let db = rpc.db();
    assert_eq!(outbox_failed_count(&db, &job_id), 1);
}

#[test]
fn rejection_mixed_reasons_first_target_wins() {
    // §9.3 item 7: targets reject with different reasons — the
    // FIRST failing target's code is the job-level code, and the
    // job-level rejection object names the first reason.
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_REJECT_BY_TARGET_INDEX".to_string(),
        "0:unsupported-capability,1:expired".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let (a, b) = lab_target_pair(
        &mut rpc,
        &admin,
        &op,
        "sw-mix-a",
        "10.0.99.86",
        "sw-mix-b",
        "10.0.99.87",
    );
    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiIds": [a.ci_id, b.ci_id], "groupId": a.group_id, "idempotencyKey": "mix-rej"}),
    );
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureCode"], "CAPABILITY_NOT_SUPPORTED");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let detail = rpc.ok(
        "relay.job.get",
        json!({"sessionId": admin, "jobId": job_id}),
    );
    assert_eq!(
        detail["job"]["rejection"]["reasonKey"],
        "unsupported-capability"
    );
    assert_eq!(detail["job"]["rejection"]["checkId"], "envelope_check_5");
    let targets = detail["targets"].as_array().unwrap();
    assert_eq!(targets[0]["status"], "rejected");
    assert_eq!(targets[0]["failureCode"], "CAPABILITY_NOT_SUPPORTED");
    assert_eq!(targets[1]["status"], "rejected");
    assert_eq!(targets[1]["failureCode"], "ENVELOPE_EXPIRED");
}

#[test]
fn rejection_workflow_step_not_retried() {
    // §9.3 items 3–4: a workflow step whose job is rejected fails
    // the instance WITHOUT retry — CAPABILITY_NOT_SUPPORTED is
    // not in the workflow retryable set (NETMIKO_TIMEOUT /
    // WORKER_ERROR / ACK_TIMEOUT / WORKER_DIED only), so
    // next_attempt_at stays NULL and exactly one relay job exists
    // for the CI.
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_REJECT".to_string(),
        "unsupported-capability".to_string(),
    )]);
    // W3 (Gate 2 NB-1 Option B): a Relay step runs at most once
    // (maxAttempts 1) — a definition with maxAttempts 3 is refused
    // at validation, so the step here is maxAttempts 1. The
    // assertions below are unchanged: the rejected job fails the
    // instance WITHOUT retry.
    let (admin, op, appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-wf-rej", "10.0.99.88");
    let ch = rpc.ok("itsm.change.create", full_change_params(&op, &lab.ci_id));
    let ch = request_and_approve(&mut rpc, &op, &appr, &ch);
    let expires =
        (Utc::now() + Duration::hours(1)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    rpc.ok(
        "workflow.definition.create",
        json!({
            "sessionId": admin,
            "id": "wf-relay-reject",
            "name": "Relay step rejected (issue #16)",
            "trigger": {"eventType": "itsm.change.approved", "condition": null},
            "steps": [
                {"key": "submit-relay-job", "type": "relay.job.submit", "params": {"capability": "inventory.collect", "ciId": lab.ci_id}, "maxAttempts": 1}
            ]
        }),
    );
    let inst = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-relay-reject", "triggerEventId": "evt-relay-reject-1",
               "delegation": {"executor": "admin", "changeId": ch["id"], "expiresAt": expires}}),
    );
    assert_eq!(inst["status"], "failed");
    let inst_id = inst["id"].as_str().unwrap().to_string();
    let db = rpc.db();
    let (ec, next, attempt): (Option<String>, Option<String>, i64) = db
        .query_row(
            "SELECT error_code, next_attempt_at, attempt FROM workflow_steps WHERE instance_id = ?1",
            params![inst_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(ec.as_deref(), Some("CAPABILITY_NOT_SUPPORTED"));
    assert!(
        next.is_none(),
        "a non-retryable step must not schedule a retry, got {next:?}"
    );
    assert_eq!(attempt, 1, "the step ran exactly once");
    let jobs: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM relay_jobs WHERE ci_id = ?1",
            params![lab.ci_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(jobs, 1, "exactly one relay job for the CI");
}

#[test]
fn rejection_creates_no_facts_evidence_or_baseline() {
    // §9.5: a rejected inventory creates nothing — no facts
    // update, no evidence rows, and the earlier baseline still
    // stands (the rejected job is not baseline-eligible).
    let mut rpc = Rpc::new();
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rej-base", "10.0.99.89");
    // Real inventory via the fake worker: the eligible baseline.
    let job1 = submit_inventory(&mut rpc, &admin, &lab, "rej-base-1");
    assert_eq!(job1["state"], "closed");
    let job1_id = job1["jobId"].as_str().unwrap().to_string();
    let first = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(first["baselineId"], job1_id);
    assert_eq!(first["eligible"], true);
    // Restart with the rejecting worker: the second inventory is
    // rejected at the envelope, before any device contact.
    rpc.stop();
    let mut rpc = rpc;
    rpc.extra_env = vec![(
        "FAKE_WORKER_REJECT".to_string(),
        "unsupported-capability".to_string(),
    )];
    rpc.restart();
    let admin = rpc.login_as("admin");
    let job2 = submit_inventory(&mut rpc, &admin, &lab, "rej-base-2");
    assert_eq!(job2["state"], "closed");
    assert_eq!(job2["failureCode"], "CAPABILITY_NOT_SUPPORTED");
    let job2_id = job2["jobId"].as_str().unwrap().to_string();
    // The stored platform facts are still the first job's.
    let facts = rpc.ok(
        "relay.device.getPlatformFacts",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(facts["facts"]["model"], "DRN-9300");
    assert_eq!(facts["facts"]["source"], "inventory.collect");
    // No evidence rows for the rejected job.
    let db = rpc.db();
    let ev_rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM device_evidence WHERE job_id = ?1",
            params![job2_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ev_rows, 0);
    drop(db);
    // The baseline is still the first job, still eligible.
    let again = rpc.ok(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(again["baselineId"], job1_id);
    assert_ne!(again["baselineId"], job2_id);
    assert_eq!(again["eligible"], true);
    assert_eq!(again["matches"], true);
}

#[test]
fn rejection_only_job_has_no_baseline() {
    // §9.5 items 1 + 3: a rejected inventory.collect is the
    // CI's ONLY inventory job — there is no baseline at all
    // (compareBaseline refuses: no inventory baseline yet), and
    // naming the rejected job explicitly is refused as
    // ineligible (the rejected target's outcome is not
    // "completed"). The pre-set platform facts are untouched.
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_REJECT".to_string(),
        "unsupported-capability".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rej-nobase", "10.0.99.90");
    let job = submit_inventory(&mut rpc, &admin, &lab, "rej-nobase");
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureCode"], "CAPABILITY_NOT_SUPPORTED");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    // No baseline: the CI's only inventory job is the rejected
    // one, so there is no eligible baseline — and the refusal
    // names the rejected outcome.
    let (code, msg) = rpc.err(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("No eligible inventory baseline")
            && msg.contains("target outcome for this CI is 'rejected'"),
        "unexpected message: {msg}"
    );
    // Naming the rejected job explicitly is refused as ineligible.
    let (code, msg) = rpc.err(
        "relay.device.compareBaseline",
        json!({"sessionId": admin, "ciId": lab.ci_id, "baselineId": job_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        msg.contains("not an eligible inventory baseline"),
        "unexpected message: {msg}"
    );
    // The pre-set platform facts are untouched by the rejection.
    let facts = rpc.ok(
        "relay.device.getPlatformFacts",
        json!({"sessionId": admin, "ciId": lab.ci_id}),
    );
    assert_eq!(facts["facts"]["model"], "PRE-SET-MODEL");
    assert_eq!(facts["facts"]["serial"], "PRE-SET-SERIAL");
    // No evidence rows for the rejected job.
    let db = rpc.db();
    let ev_rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM device_evidence WHERE job_id = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ev_rows, 0);
}

#[test]
fn rejection_config_fetch_creates_no_evidence() {
    // §9.5 item 4: a rejected config.fetch creates no config
    // evidence — no evidence row, and no file on disk in the
    // engine's evidence store.
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "FAKE_WORKER_REJECT".to_string(),
        "unsupported-capability".to_string(),
    )]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-rej-cfg", "10.0.99.91");
    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "config.fetch", "targetCiId": lab.ci_id, "groupId": lab.group_id, "idempotencyKey": "rej-cfg"}),
    );
    assert_eq!(job["state"], "closed");
    assert_eq!(job["failureCode"], "CAPABILITY_NOT_SUPPORTED");
    let job_id = job["jobId"].as_str().unwrap().to_string();
    let db = rpc.db();
    let ev_rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM device_evidence WHERE job_id = ?1",
            params![job_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ev_rows, 0);
    drop(db);
    // No file on disk in the evidence store.
    let evidence_dir = rpc.dir.join("evidence");
    let mut files = 0;
    if evidence_dir.exists() {
        for entry in std::fs::read_dir(&evidence_dir).unwrap() {
            let entry = entry.unwrap();
            if entry.path().is_dir() {
                files += std::fs::read_dir(entry.path()).unwrap().count();
            } else {
                files += 1;
            }
        }
    }
    assert_eq!(files, 0, "no evidence files must exist on disk");
}

/// #98 regression: worker dies twice -> Down latch. (b) dispatch
/// stays refused fail-closed; (a) explicit operator
/// relay.worker.start clears the latch (audited) and a now-healthy
/// worker starts; dispatch then succeeds.
#[test]
fn relay_operator_start_clears_down_latch_dispatch_stays_fail_closed() {
    let counter = std::env::temp_dir().join(format!(
        "molecule-flaky-counter-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_file(&counter);
    let flaky = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("flaky_relay_worker.py");
    let mut rpc = Rpc::new_with_extra_env(vec![
        (
            "MOLECULE_RELAY_WORKER".to_string(),
            flaky.to_string_lossy().to_string(),
        ),
        (
            "RELAY_FLAKY_COUNTER".to_string(),
            counter.to_string_lossy().to_string(),
        ),
        ("RELAY_FLAKY_DIE_TIMES".to_string(), "2".to_string()),
    ]);
    let (admin, op, _appr, _ro) = rpc.users();
    let lab = lab_target(&mut rpc, &admin, &op, "sw-flaky-01", "10.0.99.2");

    // First dispatch: spawn + one auto-restart both die early.
    let (_code, msg) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": lab.ci_id, "groupId": lab.group_id, "idempotencyKey": "flaky-1"}),
    );
    assert!(msg.contains("relay-unavailable"), "first dispatch: {msg}");
    assert!(msg.contains("died during startup twice"), "{msg}");

    // (b) Dispatch still refused while latched — no silent respawn
    // even though the worker would now be healthy (spawn 3).
    let (_code, msg) = rpc.err(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": lab.ci_id, "groupId": lab.group_id, "idempotencyKey": "flaky-2"}),
    );
    assert!(msg.contains("relay-unavailable"), "latched dispatch: {msg}");
    let spawns: i64 = std::fs::read_to_string(&counter)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(spawns, 2, "latched dispatch must not respawn");

    // (a) Operator start clears the latch; healthy worker starts.
    let health = rpc.ok("relay.worker.start", json!({"sessionId": admin}));
    assert_eq!(health["worker"]["state"], "running", "{health}");
    // Audit row for the operator reset with previous reason.
    let db = rpc.db();
    let resets: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM audit WHERE action = 'relay.worker.operator_reset'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(resets, 1, "operator_reset audit row");
    drop(db);

    // Dispatch succeeds after operator recovery.
    let job = rpc.ok(
        "relay.job.submit",
        json!({"sessionId": admin, "capability": "inventory.collect", "targetCiId": lab.ci_id, "groupId": lab.group_id, "idempotencyKey": "flaky-3"}),
    );
    assert_eq!(job["state"], "closed", "{job}");
    let _ = std::fs::remove_file(&counter);
}

/// #98 (c): runtime-missing stays NotConfigured on operator start —
/// latch is not cleared into a spawn loop.
#[test]
fn relay_operator_start_runtime_missing_not_configured() {
    let mut rpc = Rpc::new_with_extra_env(vec![(
        "MOLECULE_RELAY_WORKER".to_string(),
        "/nonexistent/relay-worker.py".to_string(),
    )]);
    let admin = rpc.first_admin();
    for _ in 0..2 {
        let (code, msg) = rpc.err("relay.worker.start", json!({"sessionId": admin}));
        assert!(
            msg.contains("relay-runtime-not-installed"),
            "code={code} msg={msg}"
        );
    }
}
