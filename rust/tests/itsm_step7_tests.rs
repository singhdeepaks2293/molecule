//! Integration tests for ITSM Step 7 (adapter framework) over the real
//! stdio NDJSON JSON-RPC transport, against a loopback stub HTTP server
//! running in the test process. Nothing here connects to a real tenant
//! and no real credentials exist.
//!
//! Covered end to end:
//! - adapter registry (10 platforms; generic-rest implemented, the 7
//!   Step 8 platform adapters implemented at their S-08 floors, SMAX
//!   gated not-implemented, custom SDK post-v1)
//! - instance CRUD + guards (non-loopback refused, https refused,
//!   below-floor API version refused, unimplemented adapter refused)
//! - connection test: success / auth failure / version refusal /
//!   plaintext-non-loopback refusal, recorded never faked
//! - mapping validation: write-into-unowned-field refused,
//!   approval-state inbound refused, un-namespaced extension refused
//! - generic OpenAPI adapter: paste-only import, 3.x only, remote
//!   $ref refused, explicit endpoint selection, dry-run preview,
//!   URL fetch refused
//! - sync poller: untrusted import held for review; trusted
//!   auto-import creates external-owned read-only mirrors; mirror
//!   edits refused with the owner named; unknown fields quarantined;
//!   unchanged re-poll skipped (echo/loop prevention); external
//!   refresh updates the mirror; contested same-field change goes to
//!   manual review and resolves; 1:1 correlation enforced
//! - error taxonomy + rate-limit backoff (429 + Retry-After, then the
//!   backoff gate refuses the next run)
//! - capabilities discovery (probed read = supported_verified)
//! - per-adapter health; snapshot reads Admin-only; permission gates
//!   (Operator runs sync but cannot administer instances; Read-Only
//!   cannot administer or sync)

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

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
            std::env::temp_dir().join(format!("molecule-step7-test-{}-{n}", std::process::id()));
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
        let session = login["sessionId"].as_str().unwrap().to_string();
        // Vault Phase 1: tests run degraded (file-backed KEK);
        // production integration resolution requires the recorded
        // operator acknowledgement (plan §3.11 class 2).
        self.ok("vault.degraded.acknowledge", json!({"sessionId": session}));
        session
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

    fn users(&mut self) -> (String, String, String) {
        let admin = self.first_admin();
        self.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
        self.create_user(&admin, "ro1", json!(["Read-Only"]));
        let op = self.login_as("op1");
        let ro = self.login_as("ro1");
        (admin, op, ro)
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
// Loopback stub HTTP server (test process only, 127.0.0.1)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct StubState {
    health_status: u16,
    health_version: String,
    list_status: u16,
    retry_after: Option<u64>,
    paged: bool,
    incidents: Vec<Value>,
}

impl Default for StubState {
    fn default() -> Self {
        StubState {
            health_status: 200,
            health_version: "3.2".to_string(),
            list_status: 200,
            retry_after: None,
            paged: false,
            incidents: vec![
                json!({"id": "EXT-1", "short_description": "Core switch down", "description": "The core switch stopped responding.", "priority_label": "Critical", "category": "network.device-down", "state": "New", "updatedAt": "2026-12-01T00:00:00Z", "mystery_field": "should-be-quarantined"}),
                json!({"id": "EXT-2", "short_description": "VPN tunnel flapping", "description": "Tunnel drops every hour.", "priority_label": "High", "category": "network.vpn", "state": "In Progress", "updatedAt": "2026-12-01T01:00:00Z"}),
            ],
        }
    }
}

struct Stub {
    state: Arc<Mutex<StubState>>,
    port: u16,
}

impl Stub {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(StubState::default()));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let text = String::from_utf8_lossy(&buf).into_owned();
                let mut lines = text.lines();
                let request_line = lines.next().unwrap_or("").to_string();
                let parts: Vec<&str> = request_line.split_whitespace().collect();
                let path = parts.get(1).copied().unwrap_or("/");
                let st = shared.lock().unwrap().clone();
                let (status, reason, extra_header, body) = if path.starts_with("/health") {
                    let body = if st.health_status == 200 {
                        json!({"version": st.health_version, "status": "ok"}).to_string()
                    } else {
                        json!({"error": "unauthorized"}).to_string()
                    };
                    (st.health_status, "status", String::new(), body)
                } else if path.starts_with("/incidents") {
                    if st.list_status == 429 {
                        let ra = st.retry_after.unwrap_or(5);
                        (
                            429,
                            "Too Many Requests",
                            format!("Retry-After: {ra}\r\n"),
                            json!({"error": "rate limited"}).to_string(),
                        )
                    } else if st.paged && !path.contains("page=2") {
                        (
                            200,
                            "OK",
                            String::new(),
                            json!({"records": [st.incidents[0].clone()], "next": "/incidents?page=2"}).to_string(),
                        )
                    } else if st.paged {
                        (
                            200,
                            "OK",
                            String::new(),
                            json!({"records": st.incidents[1..].to_vec()}).to_string(),
                        )
                    } else {
                        (
                            200,
                            "OK",
                            String::new(),
                            json!({"records": st.incidents}).to_string(),
                        )
                    }
                } else {
                    (
                        404,
                        "Not Found",
                        String::new(),
                        json!({"error": "not found"}).to_string(),
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_header}Connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        Stub { state, port }
    }

    fn set(&self, f: impl FnOnce(&mut StubState)) {
        f(&mut self.state.lock().unwrap());
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn incident_mapping() -> Value {
    json!({
        "aggregate": "incident",
        "requiredCanonical": ["title"],
        "fields": [
            {"source": "short_description", "canonical": "title", "transform": "copy", "direction": "inbound", "owner": "external"},
            {"source": "description", "canonical": "description", "transform": "copy", "direction": "inbound", "owner": "external"},
            {"source": "priority_label", "canonical": "priority", "transform": "enum", "enumMap": {"Critical": "critical", "High": "high", "Medium": "medium", "Low": "low"}, "unmappedBehaviour": "flag", "direction": "inbound", "owner": "external"},
            {"source": "category", "canonical": "category", "transform": "copy", "direction": "inbound", "owner": "external"},
            {"source": "state", "canonical": "lifecycleState", "transform": "enum", "enumMap": {"New": "new", "In Progress": "in-progress", "Resolved": "resolved", "Closed": "closed"}, "unmappedBehaviour": "flag", "direction": "inbound", "owner": "external"}
        ]
    })
}

fn openapi_doc(port: u16) -> String {
    json!({
        "openapi": "3.0.3",
        "info": {"title": "Stub ITSM", "version": "1.0.0"},
        "servers": [{"url": format!("http://127.0.0.1:{port}")}],
        "paths": {
            "/health": {"get": {"operationId": "health", "responses": {"200": {"description": "ok"}}}},
            "/incidents": {"get": {"operationId": "listIncidents", "responses": {"200": {"description": "ok"}}}}
        }
    })
    .to_string()
}

/// A working instance: generic-rest + secret + active mapping + active
/// generic definition. Returns (instance_id, definition_id).
fn working_instance(rpc: &mut Rpc, stub: &Stub, admin: &str) -> (String, String) {
    let secret = rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "stub-api-key", "kind": "api-key", "reference": "stub/itsm", "value": "stub-key-123"}),
    );
    let secret_id = secret["id"].as_str().unwrap().to_string();
    let inst = rpc.ok(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "generic-rest", "displayName": "Stub ITSM", "baseUrl": stub.base_url(), "apiVersion": "3.2", "authMethod": "api-key", "authSecretId": secret_id, "allowPlaintextLoopback": true}),
    );
    let instance_id = inst["id"].as_str().unwrap().to_string();
    let mapping = rpc.ok(
        "integration.mapping.create",
        json!({"sessionId": admin, "instanceId": instance_id, "definition": incident_mapping()}),
    );
    rpc.ok(
        "integration.mapping.activate",
        json!({"sessionId": admin, "mappingId": mapping["id"], "reason": "test fixture mapping"}),
    );
    let def = rpc.ok(
        "integration.generic.importOpenApi",
        json!({"sessionId": admin, "instanceId": instance_id, "document": openapi_doc(stub.port), "selectedEndpoints": [{"method": "GET", "path": "/incidents", "operationId": "listIncidents", "capability": "incidents.read"}]}),
    );
    let def_id = def["id"].as_str().unwrap().to_string();
    rpc.ok(
        "integration.generic.testConnection",
        json!({"sessionId": admin, "definitionId": def_id, "operationId": "listIncidents", "activate": true}),
    );
    (instance_id, def_id)
}

fn list_incidents(rpc: &mut Rpc, session: &str) -> Vec<Value> {
    rpc.ok(
        "itsm.incident.list",
        json!({"sessionId": session, "limit": 100}),
    )["incidents"]
        .as_array()
        .unwrap()
        .clone()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn registry_lists_ten_adapters_with_step8_platforms_implemented() {
    let mut rpc = Rpc::new();
    let (admin, _, _) = rpc.users();
    let list = rpc.ok("integration.adapters.list", json!({"sessionId": admin}));
    let adapters = list["adapters"].as_array().unwrap();
    assert_eq!(adapters.len(), 10);
    let generic = adapters
        .iter()
        .find(|a| a["adapterKey"] == "generic-rest")
        .expect("generic-rest must be registered");
    assert_eq!(generic["implementation"], "implemented");
    assert_eq!(generic["minApiVersion"], "3.x");
    // Step 8 (D-12 order): the seven platform adapters are implemented
    // at their S-08 floors; SMAX stays gated and custom SDK post-v1.
    for (key, floor) in [
        ("servicenow", "v2"),
        ("helix", "26.2"),
        ("jira", "v3"),
        ("manageengine", "v3"),
        ("ivanti", "odatav2"),
        ("freshservice", "v2"),
        ("solarwinds", "v2.1"),
    ] {
        let a = adapters
            .iter()
            .find(|a| a["adapterKey"] == key)
            .unwrap_or_else(|| panic!("{key} must be registered"));
        assert_eq!(a["implementation"], "implemented", "{key}");
        assert_eq!(a["minApiVersion"], floor, "{key}");
    }
    for key in ["smax", "custom-sdk"] {
        let a = adapters
            .iter()
            .find(|a| a["adapterKey"] == key)
            .unwrap_or_else(|| panic!("{key} must be registered"));
        assert_eq!(a["implementation"], "not-implemented", "{key}");
    }
    let smax = adapters.iter().find(|a| a["adapterKey"] == "smax").unwrap();
    assert_eq!(
        smax["minApiVersion"], "",
        "SMAX has no version floor (S-08)"
    );
    assert!(
        smax["notes"].as_str().unwrap().contains("GATED"),
        "SMAX note names the gate"
    );
    // A read-only user may list the registry.
    let (_, _, ro) = (admin.clone(), String::new(), rpc.login_as("ro1"));
    let _ = rpc.ok("integration.adapters.list", json!({"sessionId": ro}));
}

#[test]
fn instance_create_guards() {
    let mut rpc = Rpc::new();
    let (admin, op, _) = rpc.users();
    let stub = Stub::new();
    let secret = rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "k", "kind": "api-key", "reference": "stub", "value": "v"}),
    );
    let secret_id = secret["id"].as_str().unwrap();
    // Operator cannot administer instances (integration:admin only).
    let (code, msg) = rpc.err(
        "integration.instance.create",
        json!({"sessionId": op, "adapterKey": "generic-rest", "displayName": "x", "baseUrl": stub.base_url(), "apiVersion": "3.2", "authSecretId": secret_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED", "{msg}");
    // Non-loopback plaintext refused (D-18 / SSRF).
    let (code, _) = rpc.err(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "generic-rest", "displayName": "x", "baseUrl": "http://192.0.2.10:8080", "apiVersion": "3.2", "authSecretId": secret_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // https refused: no TLS client crate in this build (OPEN-7-1).
    let (code, msg) = rpc.err(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "generic-rest", "displayName": "x", "baseUrl": "https://127.0.0.1:8443", "apiVersion": "3.2", "authSecretId": secret_id}),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY", "{msg}");
    // Below-floor API version refused at create time (S-08).
    let (code, _) = rpc.err(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "generic-rest", "displayName": "x", "baseUrl": stub.base_url(), "apiVersion": "2.0", "authSecretId": secret_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Step 8: ServiceNow is implemented at its v2 floor, so create
    // succeeds (basic auth is a supported method for it).
    let inst = rpc.ok(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "servicenow", "displayName": "x", "baseUrl": stub.base_url(), "apiVersion": "v2", "authMethod": "basic", "authSecretId": secret_id, "allowPlaintextLoopback": true}),
    );
    assert_eq!(inst["adapterKey"], "servicenow");
    // SMAX is still gated (S-08): every operation is refused.
    let (code, msg) = rpc.err(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "smax", "displayName": "x", "baseUrl": stub.base_url(), "apiVersion": "26.2", "authSecretId": secret_id}),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY", "{msg}");
    // Unknown auth secret reference refused.
    let (code, _) = rpc.err(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "generic-rest", "displayName": "x", "baseUrl": stub.base_url(), "apiVersion": "3.2", "authSecretId": "no-such-secret"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn connection_test_success_auth_failure_and_version_refusal() {
    let mut rpc = Rpc::new();
    let (admin, _, _) = rpc.users();
    let stub = Stub::new();
    let secret = rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "k", "kind": "api-key", "reference": "stub", "value": "v"}),
    );
    let secret_id = secret["id"].as_str().unwrap().to_string();
    let inst = rpc.ok(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "generic-rest", "displayName": "Stub", "baseUrl": stub.base_url(), "apiVersion": "3.2", "authSecretId": secret_id, "allowPlaintextLoopback": true}),
    );
    let id = inst["id"].as_str().unwrap().to_string();
    // Success: typed report, all three checks pass.
    let report = rpc.ok(
        "integration.instance.testConnection",
        json!({"sessionId": admin, "instanceId": id}),
    );
    assert_eq!(report["outcome"], "success");
    assert_eq!(report["reachable"], true);
    assert_eq!(report["authOk"], true);
    assert_eq!(report["versionOk"], true);
    assert_eq!(report["versionReported"], "3.2");
    // Auth failure: stub returns 401.
    stub.set(|s| s.health_status = 401);
    let report = rpc.ok(
        "integration.instance.testConnection",
        json!({"sessionId": admin, "instanceId": id}),
    );
    assert_eq!(report["outcome"], "failed");
    assert_eq!(report["reachable"], true);
    assert_eq!(report["authOk"], false);
    assert_eq!(report["errorCode"], "auth_failed");
    // Version refusal: stub reports 2.0, below the 3.x floor (S-08).
    stub.set(|s| {
        s.health_status = 200;
        s.health_version = "2.0".to_string();
    });
    let report = rpc.ok(
        "integration.instance.testConnection",
        json!({"sessionId": admin, "instanceId": id}),
    );
    assert_eq!(report["outcome"], "failed");
    assert_eq!(report["versionOk"], false);
    assert_eq!(report["errorCode"], "version_unsupported");
    // Plaintext without the D-18 setting is refused.
    stub.set(|s| s.health_version = "3.2".to_string());
    rpc.ok(
        "integration.instance.update",
        json!({"sessionId": admin, "instanceId": id, "allowPlaintextLoopback": false}),
    );
    let report = rpc.ok(
        "integration.instance.testConnection",
        json!({"sessionId": admin, "instanceId": id}),
    );
    assert_eq!(report["outcome"], "failed");
    assert_eq!(report["errorCode"], "connection_failed");
    assert!(report["errorMessage"]
        .as_str()
        .unwrap()
        .contains("allowPlaintextLoopback"));
}

#[test]
fn mapping_validation_refuses_ownership_and_s03_violations() {
    let mut rpc = Rpc::new();
    let (admin, _, _) = rpc.users();
    let stub = Stub::new();
    let (instance_id, _) = working_instance(&mut rpc, &stub, &admin);
    // Outbound write into an external-owned field (S-01).
    let mut bad = incident_mapping();
    bad["fields"][0]["direction"] = json!("outbound");
    let (code, msg) = rpc.err(
        "integration.mapping.create",
        json!({"sessionId": admin, "instanceId": instance_id, "definition": bad}),
    );
    assert_eq!(code, "VALIDATION_FAILED", "{msg}");
    assert!(
        msg.contains("does not own") || msg.contains("S-01"),
        "{msg}"
    );
    // Inbound write into approvalState (S-03).
    let mut bad2 = incident_mapping();
    bad2["fields"].as_array_mut().unwrap().push(json!({
        "source": "approval", "canonical": "approvalState",
        "transform": "copy", "direction": "inbound", "owner": "external"
    }));
    let (code, msg) = rpc.err(
        "integration.mapping.create",
        json!({"sessionId": admin, "instanceId": instance_id, "definition": bad2}),
    );
    assert_eq!(code, "VALIDATION_FAILED", "{msg}");
    assert!(
        msg.contains("S-03") || msg.contains("never inbound"),
        "{msg}"
    );
    // Un-namespaced extension key refused.
    let mut bad3 = incident_mapping();
    bad3["fields"].as_array_mut().unwrap().push(json!({
        "source": "custom_thing", "canonical": "extensions", "extensionKey": "thing",
        "transform": "copy", "direction": "inbound", "owner": "external"
    }));
    let (code, _) = rpc.err(
        "integration.mapping.create",
        json!({"sessionId": admin, "instanceId": instance_id, "definition": bad3}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // The validate endpoint reports invalid without storing.
    let v = rpc.ok(
        "integration.mapping.validate",
        json!({"sessionId": admin, "instanceId": instance_id, "definition": bad}),
    );
    assert_eq!(v["valid"], false);
    assert!(!v["errors"].as_array().unwrap().is_empty());
    let v = rpc.ok(
        "integration.mapping.validate",
        json!({"sessionId": admin, "instanceId": instance_id, "definition": incident_mapping()}),
    );
    assert_eq!(v["valid"], true);
    // A second version supersedes the first (versioned, never silent).
    let m2 = rpc.ok(
        "integration.mapping.create",
        json!({"sessionId": admin, "instanceId": instance_id, "definition": incident_mapping()}),
    );
    assert_eq!(m2["version"], 2);
    assert_eq!(m2["status"], "draft");
    let m2 = rpc.ok(
        "integration.mapping.activate",
        json!({"sessionId": admin, "mappingId": m2["id"], "reason": "v2 supersedes v1"}),
    );
    assert_eq!(m2["status"], "active");
    let list = rpc.ok(
        "integration.mapping.list",
        json!({"sessionId": admin, "instanceId": instance_id, "aggregate": "incident"}),
    );
    let mappings = list["mappings"].as_array().unwrap();
    assert_eq!(mappings.len(), 2);
    assert_eq!(mappings[0]["status"], "active");
    assert_eq!(mappings[1]["status"], "superseded");
}

#[test]
fn generic_openapi_import_rules() {
    let mut rpc = Rpc::new();
    let (admin, _, _) = rpc.users();
    let stub = Stub::new();
    let secret = rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "k", "kind": "api-key", "reference": "stub", "value": "v"}),
    );
    let secret_id = secret["id"].as_str().unwrap().to_string();
    let inst = rpc.ok(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "generic-rest", "displayName": "Stub", "baseUrl": stub.base_url(), "apiVersion": "3.2", "authSecretId": secret_id, "allowPlaintextLoopback": true}),
    );
    let id = inst["id"].as_str().unwrap().to_string();
    // URL fetch refused (paste-only in Step 7).
    let (code, _) = rpc.err(
        "integration.generic.importOpenApi",
        json!({"sessionId": admin, "instanceId": id, "url": "http://127.0.0.1:9/openapi.json"}),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY");
    // OpenAPI 2.0 refused.
    let (code, _) = rpc.err(
        "integration.generic.importOpenApi",
        json!({"sessionId": admin, "instanceId": id, "document": json!({"swagger": "2.0", "paths": {}}).to_string()}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Remote $ref refused.
    let (code, msg) = rpc.err(
        "integration.generic.importOpenApi",
        json!({"sessionId": admin, "instanceId": id, "document": json!({"openapi": "3.0.0", "paths": {"/x": {"get": {"responses": {"200": {"description": "ok", "content": {"application/json": {"schema": {"$ref": "https://evil.example/schema.json"}}}}}}}}}).to_string()}),
    );
    assert_eq!(code, "VALIDATION_FAILED", "{msg}");
    // Selecting an undeclared endpoint refused.
    let (code, _) = rpc.err(
        "integration.generic.importOpenApi",
        json!({"sessionId": admin, "instanceId": id, "document": openapi_doc(stub.port), "selectedEndpoints": [{"method": "GET", "path": "/nope", "operationId": "nope", "capability": "incidents.read"}]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Mutating endpoint without allowWrite refused.
    let doc_with_post = json!({
        "openapi": "3.0.3",
        "info": {"title": "Stub", "version": "1.0.0"},
        "servers": [{"url": stub.base_url()}],
        "paths": {"/incidents": {"post": {"operationId": "createIncident", "responses": {"201": {"description": "created"}}}}}
    })
    .to_string();
    let (code, _) = rpc.err(
        "integration.generic.importOpenApi",
        json!({"sessionId": admin, "instanceId": id, "document": doc_with_post, "selectedEndpoints": [{"method": "POST", "path": "/incidents", "operationId": "createIncident", "capability": "incidents.write"}]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    // Happy path: draft, no endpoints selected by default.
    let def = rpc.ok(
        "integration.generic.importOpenApi",
        json!({"sessionId": admin, "instanceId": id, "document": openapi_doc(stub.port)}),
    );
    assert_eq!(def["status"], "draft");
    assert_eq!(def["version"], 1);
    assert_eq!(def["selectedEndpoints"].as_array().unwrap().len(), 0);
    assert_eq!(def["allowlist"], json!(["127.0.0.1"]));
    // A definition that never passed a connection test cannot sync.
    let mapping = rpc.ok(
        "integration.mapping.create",
        json!({"sessionId": admin, "instanceId": id, "definition": incident_mapping()}),
    );
    rpc.ok(
        "integration.mapping.activate",
        json!({"sessionId": admin, "mappingId": mapping["id"], "reason": "fixture mapping"}),
    );
    let run = rpc.ok(
        "integration.sync.run",
        json!({"sessionId": admin, "instanceId": id}),
    );
    assert_eq!(run["status"], "failed");
    assert!(run["errorMessage"]
        .as_str()
        .unwrap()
        .contains("connector definition"));
}

#[test]
fn sync_untrusted_held_for_review_then_trusted_imports_mirror() {
    let mut rpc = Rpc::new();
    let (admin, op, _) = rpc.users();
    let stub = Stub::new();
    let (instance_id, def_id) = working_instance(&mut rpc, &stub, &admin);
    // Untrusted: fully normalized records are held for review (S-02).
    let run = rpc.ok(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    assert_eq!(run["status"], "completed");
    assert_eq!(run["counts"]["needsReview"], 2);
    assert_eq!(run["counts"]["imported"], 0);
    assert_eq!(list_incidents(&mut rpc, &admin).len(), 0);
    let reviews = rpc.ok(
        "integration.review.list",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    let items = reviews["reviews"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i["kind"] == "import"));
    assert!(items.iter().all(|i| i["status"] == "open"));
    // Unknown field quarantined (visible in health, never auto-imported).
    let health = rpc.ok("integration.health.list", json!({"sessionId": admin}));
    let entry = health["health"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["instanceId"] == instance_id)
        .expect("health entry for the instance");
    assert_eq!(entry["openQuarantine"], 1);
    assert_eq!(entry["openReviews"], 2);
    // Operator cannot opt into trusted auto-import (Admin opt-in, S-02).
    let (code, _) = rpc.err(
        "integration.instance.update",
        json!({"sessionId": op, "instanceId": instance_id, "trustedAutoImport": true}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Admin opts in (mapping active + test passed already).
    rpc.ok(
        "integration.instance.update",
        json!({"sessionId": admin, "instanceId": instance_id, "trustedAutoImport": true}),
    );
    // Re-run: the held records are new sightings again (no correlation
    // yet) and now auto-import as external-owned mirrors.
    let run = rpc.ok(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    assert_eq!(run["status"], "completed");
    assert_eq!(run["counts"]["imported"], 2);
    let incidents = list_incidents(&mut rpc, &admin);
    assert_eq!(incidents.len(), 2);
    let mirror = incidents
        .iter()
        .find(|i| i["externalId"] == "EXT-1")
        .expect("EXT-1 mirror");
    assert_eq!(mirror["ownership"], "external");
    assert_eq!(mirror["originSystem"], "generic-rest");
    assert_eq!(mirror["originInstance"], instance_id);
    assert_eq!(mirror["title"], "Core switch down");
    assert_eq!(mirror["priority"], "P1");
    assert_eq!(mirror["category"], "network.device-down");
    // 1:1 correlation per instance.
    let corrs = rpc.ok(
        "integration.correlation.list",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(corrs["correlations"].as_array().unwrap().len(), 2);
    // Mirror edits are refused with the owner named (S-01). The
    // Step 2 mirror guard refuses as PERMISSION_DENIED.
    let (code, msg) = rpc.err(
        "itsm.incident.update",
        json!({"sessionId": op, "id": mirror["id"], "version": mirror["version"], "title": "Edited locally"}),
    );
    assert_eq!(code, "PERMISSION_DENIED", "{msg}");
    assert!(msg.contains("generic-rest"), "{msg}");
    // Unchanged re-poll is skipped (echo/loop prevention).
    let run = rpc.ok(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    assert_eq!(run["counts"]["skipped"], 2);
    assert_eq!(run["counts"]["imported"], 0);
    // External refresh updates the mirror (external-wins for the mirror).
    stub.set(|s| {
        s.incidents[0]["short_description"] = json!("Core switch down — confirmed");
        s.incidents[0]["updatedAt"] = json!("2026-12-01T02:00:00Z");
    });
    let run = rpc.ok(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    assert_eq!(run["counts"]["updated"], 1);
    let incidents = list_incidents(&mut rpc, &admin);
    let mirror = incidents
        .iter()
        .find(|i| i["externalId"] == "EXT-1")
        .unwrap();
    assert_eq!(mirror["title"], "Core switch down — confirmed");
    // The definition id is still usable for dry-run previews.
    let dry = rpc.ok(
        "integration.generic.dryRun",
        json!({"sessionId": op, "definitionId": def_id, "operationId": "listIncidents", "sampleResponse": {"id": "EXT-9", "short_description": "Dry run incident", "description": "d", "priority_label": "Low", "category": "network.dns-dhcp", "state": "New", "updatedAt": "2026-12-01T03:00:00Z"}}),
    );
    assert_eq!(dry["wouldProduce"]["outcome"], "fully_normalized");
    assert_eq!(
        dry["wouldProduce"]["canonical"]["title"],
        "Dry run incident"
    );
    assert!(dry["request"]["headers"][0]["value"] == "<redacted>");
}

#[test]
fn sync_conflict_goes_to_manual_review_and_resolves() {
    let mut rpc = Rpc::new();
    let (admin, op, _) = rpc.users();
    let stub = Stub::new();
    let (instance_id, _) = working_instance(&mut rpc, &stub, &admin);
    // Molecule-owned incident, manually linked (never fuzzy-matched).
    let local = rpc.ok(
        "itsm.incident.create",
        json!({"sessionId": op, "title": "Local title", "description": "Local record.", "category": "network.vpn", "impact": 2, "urgency": 2, "assignmentGroup": "netops"}),
    );
    let local_id = local["id"].as_str().unwrap().to_string();
    rpc.ok(
        "integration.correlation.link",
        json!({"sessionId": op, "instanceId": instance_id, "recordType": "incident", "moleculeId": local_id, "externalId": "EXT-9"}),
    );
    // 1:1 enforced: the same external id cannot link twice.
    let (code, _) = rpc.err(
        "integration.correlation.link",
        json!({"sessionId": op, "instanceId": instance_id, "recordType": "incident", "moleculeId": local_id, "externalId": "EXT-9"}),
    );
    assert_eq!(code, "CONFLICT");
    // Both sides change the same field with no ownership rule.
    let local = rpc.ok(
        "itsm.incident.update",
        json!({"sessionId": op, "id": local_id, "version": local["version"], "title": "Locally edited title"}),
    );
    assert_eq!(local["title"], "Locally edited title");
    stub.set(|s| {
        s.incidents = vec![json!({"id": "EXT-9", "short_description": "External title", "description": "External record.", "priority_label": "High", "category": "network.vpn", "state": "New", "updatedAt": "2026-12-01T04:00:00Z"})];
    });
    // Trusted auto-import is on for this instance, but a contested
    // field still goes to manual review (S-04).
    rpc.ok(
        "integration.instance.update",
        json!({"sessionId": admin, "instanceId": instance_id, "trustedAutoImport": true}),
    );
    let run = rpc.ok(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    assert_eq!(run["counts"]["conflicts"], 1);
    assert_eq!(run["counts"]["imported"], 0);
    let reviews = rpc.ok(
        "integration.review.list",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    let items = reviews["reviews"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item["kind"], "conflict");
    assert_eq!(item["field"], "title");
    assert_eq!(item["incomingValue"], "External title");
    assert_eq!(item["currentValue"], "Locally edited title");
    assert_eq!(item["proposedResolution"], "manual");
    // Resolve keep-local: the record returns to in_sync and the next
    // poll does not re-trigger the same conflict.
    let resolved = rpc.ok(
        "integration.review.resolve",
        json!({"sessionId": op, "reviewId": item["id"], "resolution": "keep-local", "reason": "Local title is authoritative for this ticket"}),
    );
    assert_eq!(resolved["status"], "resolved");
    let corrs = rpc.ok(
        "integration.correlation.list",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    let corr = &corrs["correlations"].as_array().unwrap()[0];
    assert_eq!(corr["syncState"], "in_sync");
    let run = rpc.ok(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    assert_eq!(run["counts"]["conflicts"], 0);
    let incidents = list_incidents(&mut rpc, &admin);
    let kept = incidents.iter().find(|i| i["id"] == local_id).unwrap();
    assert_eq!(kept["title"], "Locally edited title");
}

#[test]
fn rate_limit_backoff_and_pagination() {
    let mut rpc = Rpc::new();
    let (admin, op, _) = rpc.users();
    let stub = Stub::new();
    stub.set(|s| s.paged = true);
    let (instance_id, _) = working_instance(&mut rpc, &stub, &admin);
    rpc.ok(
        "integration.instance.update",
        json!({"sessionId": admin, "instanceId": instance_id, "trustedAutoImport": true}),
    );
    // Paginated poll imports both records across two pages.
    let run = rpc.ok(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    assert_eq!(run["status"], "completed");
    assert_eq!(run["counts"]["imported"], 2);
    // 429 + Retry-After: the run is rate_limited and backs off.
    stub.set(|s| {
        s.list_status = 429;
        s.retry_after = Some(5);
    });
    stub.set(|s| {
        s.incidents[0]["updatedAt"] = json!("2026-12-01T05:00:00Z");
    });
    let run = rpc.ok(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    assert_eq!(run["status"], "rate_limited");
    assert_eq!(run["errorCode"], "rate_limited");
    // The backoff gate refuses the next run until the window passes.
    let run = rpc.ok(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    assert_eq!(run["status"], "failed");
    assert_eq!(run["errorCode"], "rate_limited");
    // Health shows the backoff.
    let health = rpc.ok("integration.health.list", json!({"sessionId": admin}));
    let entry = health["health"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["instanceId"] == instance_id)
        .unwrap();
    assert!(entry["rateLimitUntil"].as_str().is_some());
    // Both the rate-limited run and the backoff-gated run count as failed.
    assert_eq!(entry["failedRuns"], 2);
}

#[test]
fn capabilities_discover_and_snapshot_admin_only() {
    let mut rpc = Rpc::new();
    let (admin, op, ro) = rpc.users();
    let stub = Stub::new();
    let (instance_id, _) = working_instance(&mut rpc, &stub, &admin);
    // Before discovery every capability is unknown — never supported.
    let caps = rpc.ok(
        "integration.capabilities.list",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert!(caps["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["state"] == "unknown"));
    // Discovery probes the list operation: incidents.read verifies.
    let caps = rpc.ok(
        "integration.capabilities.discover",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    let read = caps["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["capability"] == "incidents.read")
        .expect("incidents.read capability");
    assert_eq!(read["state"], "supported_verified");
    assert!(read["verifiedAt"].as_str().is_some());
    // Read-only cannot discover or sync.
    let (code, _) = rpc.err(
        "integration.capabilities.discover",
        json!({"sessionId": ro, "instanceId": instance_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let (code, _) = rpc.err(
        "integration.sync.run",
        json!({"sessionId": ro, "instanceId": instance_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Snapshot reads are Admin-only (Layer 3 may contain secrets).
    rpc.ok(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    let reviews = rpc.ok(
        "integration.review.list",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    let snapshot_id = reviews["reviews"][0]["snapshotId"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, _) = rpc.err(
        "integration.snapshot.get",
        json!({"sessionId": op, "snapshotId": snapshot_id}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let snap = rpc.ok(
        "integration.snapshot.get",
        json!({"sessionId": admin, "snapshotId": snapshot_id}),
    );
    assert_eq!(snap["externalId"], "EXT-1");
    assert_eq!(snap["fetchMethod"], "poll");
    // Deleting the instance tombstones it and disables correlations.
    rpc.ok(
        "integration.instance.delete",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    let (code, msg) = rpc.err(
        "integration.sync.run",
        json!({"sessionId": op, "instanceId": instance_id}),
    );
    assert_eq!(code, "VALIDATION_FAILED", "{msg}");
}
