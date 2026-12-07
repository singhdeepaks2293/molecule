//! Integration tests for ITSM Step 8 (platform adapters) over the real
//! stdio NDJSON JSON-RPC transport, against one configurable loopback
//! stub HTTP server that mimics each platform's auth, list envelope,
//! and record shape from its dossier. Nothing here connects to a real
//! tenant and no real credentials exist.
//!
//! Covered end to end, per adapter (D-12 order; SMAX gated):
//! - profile + default incident mapping are readable and the default
//!   mapping validates (S-01/S-03) and is loadable as a draft mapping
//! - instance create guards: below-floor API version refused (S-08),
//!   auth method outside the adapter's supported set refused, SMAX
//!   create refused (gated)
//! - connection test: success against the stub; stub-forced 401 maps to
//!   auth_failed; stub-forced 406 (SolarWinds) maps to
//!   version_unsupported; capability discovery promotes incidents.read
//!   to supported_verified after a successful probe
//! - poller: untrusted import held for review (S-02); trusted
//!   auto-import creates an external-owned read-only mirror with the
//!   dossier-shaped record normalized (title / priority / category /
//!   lifecycleState); Molecule edit of a mirror refused with the owner
//!   named (S-01)
//!
//! The stub fixtures use managed incident categories
//! (network.device-down, network.vpn, network.firewall, other) so the
//! import path is exercised, not the needs-review path (Step 7 note).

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
            std::env::temp_dir().join(format!("molecule-step8-test-{}-{n}", std::process::id()));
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

    fn secret(&mut self, admin: &str, name: &str, value: &str) -> String {
        let secret = self.ok(
            "aaa.secrets.create",
            json!({"sessionId": admin, "name": name, "kind": "api-key", "reference": format!("stub/{name}"), "value": value}),
        );
        secret["id"].as_str().unwrap().to_string()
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
// Loopback stub HTTP server (test process only, 127.0.0.1). One server
// mimics all seven platforms: it dispatches on the request path and
// checks the auth header each platform expects.
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct StubState {
    force_401: bool,
    force_406_solarwinds: bool,
}

struct Stub {
    state: Arc<Mutex<StubState>>,
    port: u16,
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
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
                let path = parts.get(1).copied().unwrap_or("/").to_string();
                let headers: Vec<(String, String)> = lines
                    .take_while(|l| !l.is_empty())
                    .filter_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        Some((k.trim().to_string(), v.trim().to_string()))
                    })
                    .collect();
                let st = shared.lock().unwrap().clone();
                let (status, reason, extra_header, body) = route(&path, &headers, &st);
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

/// Route one stub request. Returns (status, reason, extra headers, body).
fn route(
    path: &str,
    headers: &[(String, String)],
    st: &StubState,
) -> (u16, &'static str, String, String) {
    let unauthorized = || {
        (
            401,
            "Unauthorized",
            String::new(),
            json!({"error": "unauthorized"}).to_string(),
        )
    };
    if st.force_401 {
        return unauthorized();
    }
    // Each platform's expected auth header (dossier shapes).
    let auth_ok = if path.starts_with("/api/now/v2/table/incident") {
        header(headers, "authorization")
            .map(|v| v.starts_with("Basic "))
            .unwrap_or(false)
    } else if path.starts_with("/api/arsys/v1/entry/") {
        header(headers, "authorization")
            .map(|v| v.starts_with("AR-JWT "))
            .unwrap_or(false)
    } else if path.starts_with("/rest/servicedeskapi/request") {
        header(headers, "authorization")
            .map(|v| v.starts_with("Basic "))
            .unwrap_or(false)
    } else if path.starts_with("/api/v3/requests") {
        header(headers, "authtoken")
            .map(|v| !v.is_empty())
            .unwrap_or(false)
    } else if path.starts_with("/api/odatav2/businessobject/incidents") {
        header(headers, "authorization")
            .map(|v| v.starts_with("rest_api_key="))
            .unwrap_or(false)
    } else if path.starts_with("/api/v2/tickets") {
        header(headers, "authorization")
            .map(|v| v.starts_with("Basic "))
            .unwrap_or(false)
    } else if path.starts_with("/incidents.json") {
        header(headers, "x-samanage-authorization")
            .map(|v| v.starts_with("Bearer "))
            .unwrap_or(false)
    } else {
        return (
            404,
            "Not Found",
            String::new(),
            json!({"error": "not found"}).to_string(),
        );
    };
    if !auth_ok {
        return unauthorized();
    }
    if path.starts_with("/incidents.json") && st.force_406_solarwinds {
        return (
            406,
            "Not Acceptable",
            String::new(),
            json!({"error": "unsupported API version"}).to_string(),
        );
    }
    let body = if path.starts_with("/api/now/v2/table/incident") {
        json!({"result": [servicenow_record()]}).to_string()
    } else if path.starts_with("/api/arsys/v1/entry/") {
        json!({"entries": [{"values": helix_values()}]}).to_string()
    } else if path.starts_with("/rest/servicedeskapi/request") {
        json!({"values": [jira_record()], "isLastPage": true}).to_string()
    } else if path.starts_with("/api/v3/requests") {
        json!({"requests": [manageengine_record()], "list_info": {"has_more_rows": false}})
            .to_string()
    } else if path.starts_with("/api/odatav2/businessobject/incidents") {
        json!({"value": [ivanti_record()]}).to_string()
    } else if path.starts_with("/api/v2/tickets") {
        json!({"tickets": [freshservice_record()]}).to_string()
    } else {
        json!({"incidents": [solarwinds_record()]}).to_string()
    };
    (200, "OK", String::new(), body)
}

// ---------------------------------------------------------------------------
// Per-adapter stub records (dossier shapes) + expectations
// ---------------------------------------------------------------------------

fn servicenow_record() -> Value {
    json!({
        "sys_id": "SN-1", "number": "INC0000001",
        "short_description": "Core switch down",
        "description": "The core switch stopped responding.",
        "priority": "1", "state": "1", "category": "network.device-down",
        "sys_created_on": "2026-12-01T00:00:00Z",
        "sys_updated_on": "2026-12-01T00:00:00Z"
    })
}

fn helix_values() -> Value {
    json!({
        "Request ID": "HELIX-1", "Incident Number": "INC1001",
        "Description": "Core switch down",
        "Impact": "1-Extensive/Widespread", "Status": "New",
        "Last Modified Date": "2026-12-01T00:00:00Z"
    })
}

fn jira_record() -> Value {
    json!({
        "issueKey": "HELPDESK-1", "summary": "VPN tunnel flapping",
        "currentStatus": {"status": "Open", "statusDate": "2026-12-01T01:00:00Z"},
        "reporter": {"displayName": "Ada"},
        "requestFieldValues": [{"fieldId": "description", "label": "Description", "value": "The tunnel drops every hour."}]
    })
}

fn manageengine_record() -> Value {
    json!({
        "id": "ME-1", "subject": "VPN tunnel flapping",
        "description": "The tunnel drops every hour.",
        "priority": "Critical", "status": "Open", "category": "network.vpn",
        "created_time": 1733011200000_i64, "modified_time": 1733014800000_i64
    })
}

fn ivanti_record() -> Value {
    json!({
        "RecID": "IV-1", "Subject": "Firewall rule change",
        "Description": "Add a rule for the new DMZ host.",
        "Priority": "High", "Status": "New", "Category": "network.firewall"
    })
}

fn freshservice_record() -> Value {
    json!({
        "id": 7, "subject": "Core switch down",
        "description": "The core switch stopped responding.",
        "priority": 4, "status": 2, "category": "network.device-down",
        "created_at": "2026-12-01T00:00:00Z", "updated_at": "2026-12-01T00:00:00Z"
    })
}

fn solarwinds_record() -> Value {
    json!({
        "id": "SW-1", "number": 42, "name": "Core switch down",
        "description": "The core switch stopped responding.",
        "priority": "Critical", "state": "New",
        "category": {"name": "network.device-down"},
        "updated_at": "2026-12-01T00:00:00Z"
    })
}

/// One adapter case for the stdio tests: (adapterKey, floor version,
/// below-floor version, auth method, secret value, external id,
/// expected title, expected priority P-code, expected category).
type AdapterCase = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// (adapterKey, floor version, below-floor version, auth method, secret
/// value, external id, expected title, expected priority P-code,
/// expected category)
fn adapters() -> Vec<AdapterCase> {
    vec![
        (
            "servicenow",
            "v2",
            "v1",
            "basic",
            "snow-user:snow-pass",
            "SN-1",
            "Core switch down",
            "P1",
            "network.device-down",
        ),
        (
            "helix",
            "26.2",
            "26.1",
            "ar-jwt",
            "helix-jwt-token",
            "HELIX-1",
            "Core switch down",
            "P1",
            "other",
        ),
        (
            "jira",
            "v3",
            "v2",
            "basic",
            "ada@example.com:jira-token",
            "HELPDESK-1",
            "VPN tunnel flapping",
            "P2",
            "other",
        ),
        (
            "manageengine",
            "v3",
            "v2",
            "api-key",
            "me-token",
            "ME-1",
            "VPN tunnel flapping",
            "P1",
            "network.vpn",
        ),
        (
            "ivanti",
            "odatav2",
            "v1",
            "rest-api-key",
            "ivanti-key-ref",
            "IV-1",
            "Firewall rule change",
            "P1",
            "network.firewall",
        ),
        (
            "freshservice",
            "v2",
            "v1",
            "basic",
            "fresh-api-key:X",
            "7",
            "Core switch down",
            "P1",
            "network.device-down",
        ),
        (
            "solarwinds",
            "v2.1",
            "v2.0",
            "samanage",
            "sw-token",
            "SW-1",
            "Core switch down",
            "P1",
            "network.device-down",
        ),
    ]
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
fn profiles_and_default_mappings_are_readable_per_adapter() {
    let mut rpc = Rpc::new();
    let (admin, _, ro) = rpc.users();
    for (key, floor, _, _, _, _, _, _, _) in adapters() {
        let profile = rpc.ok(
            "integration.adapter.profile",
            json!({"sessionId": admin, "adapterKey": key}),
        );
        assert_eq!(profile["adapterKey"], key);
        assert_eq!(profile["implementation"], "implemented", "{key}");
        assert_eq!(profile["minApiVersion"], floor, "{key}");
        assert_eq!(profile["gated"], false, "{key}");
        assert!(
            !profile["authMethods"].as_array().unwrap().is_empty(),
            "{key}"
        );
        assert!(!profile["listPath"].as_str().unwrap().is_empty(), "{key}");
        assert!(!profile["testPath"].as_str().unwrap().is_empty(), "{key}");
        assert!(
            !profile["capabilities"].as_array().unwrap().is_empty(),
            "{key}"
        );
        let def = rpc.ok(
            "integration.adapter.defaultMapping",
            json!({"sessionId": admin, "adapterKey": key, "aggregate": "incident"}),
        );
        assert_eq!(def["adapterKey"], key);
        assert_eq!(def["aggregate"], "incident");
        assert!(!def["definition"]["fields"].as_array().unwrap().is_empty());
        // A read-only user may read profiles and default mappings.
        let _ = rpc.ok(
            "integration.adapter.profile",
            json!({"sessionId": ro, "adapterKey": key}),
        );
    }
    // SMAX is gated: profile says so, default mapping is refused.
    let smax = rpc.ok(
        "integration.adapter.profile",
        json!({"sessionId": admin, "adapterKey": "smax"}),
    );
    assert_eq!(smax["implementation"], "not-implemented");
    assert_eq!(smax["gated"], true);
    assert!(smax["gateReason"].as_str().unwrap().contains("S-08"));
    assert!(!smax["dossierCapabilities"].as_array().unwrap().is_empty());
    let (code, msg) = rpc.err(
        "integration.adapter.defaultMapping",
        json!({"sessionId": admin, "adapterKey": "smax", "aggregate": "incident"}),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY", "{msg}");
    assert!(msg.contains("S-08"), "{msg}");
    // Unknown adapter: validation error (the handler reports it as an
    // unknown adapter, not a missing record).
    let (code, _) = rpc.err(
        "integration.adapter.profile",
        json!({"sessionId": admin, "adapterKey": "nope"}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let (code, _) = rpc.err(
        "integration.adapter.defaultMapping",
        json!({"sessionId": admin, "adapterKey": "servicenow", "aggregate": "change"}),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY");
}

#[test]
fn instance_create_guards_per_adapter() {
    let mut rpc = Rpc::new();
    let (admin, _, _) = rpc.users();
    let stub = Stub::new();
    let secret_id = rpc.secret(&admin, "k", "v");
    for (key, floor, below, method, _, _, _, _, _) in adapters() {
        // Below-floor API version refused at create time (S-08).
        let (code, msg) = rpc.err(
            "integration.instance.create",
            json!({"sessionId": admin, "adapterKey": key, "displayName": "x", "baseUrl": stub.base_url(), "apiVersion": below, "authMethod": method, "authSecretId": secret_id, "allowPlaintextLoopback": true}),
        );
        assert_eq!(code, "VALIDATION_FAILED", "{key}: {msg}");
        assert!(msg.contains("below the reviewed floor"), "{key}: {msg}");
        // An auth method the adapter does not support is refused.
        let wrong_method = if method == "basic" {
            "samanage"
        } else {
            "basic"
        };
        let (code, msg) = rpc.err(
            "integration.instance.create",
            json!({"sessionId": admin, "adapterKey": key, "displayName": "x", "baseUrl": stub.base_url(), "apiVersion": floor, "authMethod": wrong_method, "authSecretId": secret_id, "allowPlaintextLoopback": true}),
        );
        assert_eq!(code, "VALIDATION_FAILED", "{key}: {msg}");
        assert!(msg.contains("does not support auth method"), "{key}: {msg}");
        // The floor version + a supported method create fine.
        let inst = rpc.ok(
            "integration.instance.create",
            json!({"sessionId": admin, "adapterKey": key, "displayName": format!("{key} stub"), "baseUrl": stub.base_url(), "apiVersion": floor, "authMethod": method, "authSecretId": secret_id, "allowPlaintextLoopback": true}),
        );
        assert_eq!(inst["adapterKey"], key);
    }
    // SMAX stays gated (S-08).
    let (code, msg) = rpc.err(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "smax", "displayName": "x", "baseUrl": stub.base_url(), "apiVersion": "26.2", "authMethod": "api-key", "authSecretId": secret_id, "allowPlaintextLoopback": true}),
    );
    assert_eq!(code, "UNSUPPORTED_CAPABILITY", "{msg}");
}

#[test]
fn connection_test_success_auth_failure_and_discovery_per_adapter() {
    let stub = Stub::new();
    for (key, floor, _, method, secret_value, _, _, _, _) in adapters() {
        let mut rpc = Rpc::new();
        let (admin, op, _) = rpc.users();
        let secret_id = rpc.secret(&admin, &format!("{key}-cred"), secret_value);
        let inst = rpc.ok(
            "integration.instance.create",
            json!({"sessionId": admin, "adapterKey": key, "displayName": format!("{key} stub"), "baseUrl": stub.base_url(), "apiVersion": floor, "authMethod": method, "authSecretId": secret_id, "allowPlaintextLoopback": true}),
        );
        let instance_id = inst["id"].as_str().unwrap().to_string();
        // Success against the stub (reachable, authenticated, version
        // supported — recorded, never faked).
        let report = rpc.ok(
            "integration.instance.testConnection",
            json!({"sessionId": admin, "instanceId": instance_id}),
        );
        assert_eq!(report["outcome"], "success", "{key}");
        // Discovery promotes incidents.read to supported_verified
        // (Operator holds itsm.sync:manage; Admin holds it too).
        let caps = rpc.ok(
            "integration.capabilities.discover",
            json!({"sessionId": op, "instanceId": instance_id}),
        );
        let read = caps["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["capability"] == "incidents.read")
            .unwrap_or_else(|| panic!("{key}: incidents.read must be discovered"));
        assert_eq!(read["state"], "supported_verified", "{key}");
        assert!(read["verifiedAt"].as_str().is_some(), "{key}");
        // Stub-forced 401 maps to auth_failed (typed, recorded).
        stub.set(|s| s.force_401 = true);
        let report = rpc.ok(
            "integration.instance.testConnection",
            json!({"sessionId": admin, "instanceId": instance_id}),
        );
        assert_eq!(report["outcome"], "failed", "{key}");
        assert_eq!(report["errorCode"], "auth_failed", "{key}");
        stub.set(|s| s.force_401 = false);
        // Back to success once the stub stops failing.
        let report = rpc.ok(
            "integration.instance.testConnection",
            json!({"sessionId": admin, "instanceId": instance_id}),
        );
        assert_eq!(report["outcome"], "success", "{key}");
    }
}

#[test]
fn solarwinds_406_maps_to_version_unsupported() {
    let mut rpc = Rpc::new();
    let (admin, _, _) = rpc.users();
    let stub = Stub::new();
    let secret_id = rpc.secret(&admin, "sw-cred", "sw-token");
    let inst = rpc.ok(
        "integration.instance.create",
        json!({"sessionId": admin, "adapterKey": "solarwinds", "displayName": "sw stub", "baseUrl": stub.base_url(), "apiVersion": "v2.1", "authMethod": "samanage", "authSecretId": secret_id, "allowPlaintextLoopback": true}),
    );
    let instance_id = inst["id"].as_str().unwrap().to_string();
    stub.set(|s| s.force_406_solarwinds = true);
    let report = rpc.ok(
        "integration.instance.testConnection",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(report["outcome"], "failed");
    assert_eq!(report["errorCode"], "version_unsupported");
    stub.set(|s| s.force_406_solarwinds = false);
    let report = rpc.ok(
        "integration.instance.testConnection",
        json!({"sessionId": admin, "instanceId": instance_id}),
    );
    assert_eq!(report["outcome"], "success");
}

#[test]
fn poller_imports_stub_incident_per_adapter() {
    let stub = Stub::new();
    for (key, floor, _, method, secret_value, external_id, title, priority, category) in adapters()
    {
        let mut rpc = Rpc::new();
        let (admin, op, _) = rpc.users();
        let secret_id = rpc.secret(&admin, &format!("{key}-cred"), secret_value);
        let inst = rpc.ok(
            "integration.instance.create",
            json!({"sessionId": admin, "adapterKey": key, "displayName": format!("{key} stub"), "baseUrl": stub.base_url(), "apiVersion": floor, "authMethod": method, "authSecretId": secret_id, "allowPlaintextLoopback": true}),
        );
        let instance_id = inst["id"].as_str().unwrap().to_string();
        // Connection test must pass before trusted auto-import (S-02).
        let report = rpc.ok(
            "integration.instance.testConnection",
            json!({"sessionId": admin, "instanceId": instance_id}),
        );
        assert_eq!(report["outcome"], "success", "{key}");
        // The engine's default incident mapping validates (S-01/S-03)
        // and is the mapping the poller uses.
        let def = rpc.ok(
            "integration.adapter.defaultMapping",
            json!({"sessionId": admin, "adapterKey": key, "aggregate": "incident"}),
        );
        let v = rpc.ok(
            "integration.mapping.validate",
            json!({"sessionId": admin, "instanceId": instance_id, "definition": def["definition"]}),
        );
        assert_eq!(v["valid"], true, "{key}: {:?}", v["errors"]);
        let mapping = rpc.ok(
            "integration.mapping.create",
            json!({"sessionId": admin, "instanceId": instance_id, "definition": def["definition"]}),
        );
        rpc.ok(
            "integration.mapping.activate",
            json!({"sessionId": admin, "mappingId": mapping["id"], "reason": "step8 fixture mapping"}),
        );
        // Untrusted: the stub incident is held for review (S-02).
        let run = rpc.ok(
            "integration.sync.run",
            json!({"sessionId": op, "instanceId": instance_id}),
        );
        assert_eq!(run["status"], "completed", "{key}");
        assert_eq!(run["counts"]["needsReview"], 1, "{key}: {run}");
        assert_eq!(run["counts"]["imported"], 0, "{key}");
        assert_eq!(list_incidents(&mut rpc, &admin).len(), 0, "{key}");
        // Admin opts into trusted auto-import; re-run imports the
        // record as an external-owned read-only mirror.
        rpc.ok(
            "integration.instance.update",
            json!({"sessionId": admin, "instanceId": instance_id, "trustedAutoImport": true}),
        );
        let run = rpc.ok(
            "integration.sync.run",
            json!({"sessionId": op, "instanceId": instance_id}),
        );
        assert_eq!(run["status"], "completed", "{key}");
        assert_eq!(run["counts"]["imported"], 1, "{key}: {run}");
        let incidents = list_incidents(&mut rpc, &admin);
        assert_eq!(incidents.len(), 1, "{key}");
        let mirror = incidents
            .iter()
            .find(|i| i["externalId"] == external_id)
            .unwrap_or_else(|| panic!("{key}: mirror for {external_id}"));
        assert_eq!(mirror["ownership"], "external", "{key}");
        assert_eq!(mirror["originSystem"], key, "{key}");
        assert_eq!(mirror["originInstance"], instance_id, "{key}");
        assert_eq!(mirror["title"], title, "{key}");
        assert_eq!(mirror["priority"], priority, "{key}");
        assert_eq!(mirror["category"], category, "{key}");
        assert_eq!(mirror["lifecycleState"], "new", "{key}");
        // Molecule edit of a mirror is refused with the owner named.
        let (code, msg) = rpc.err(
            "itsm.incident.update",
            json!({"sessionId": op, "id": mirror["id"], "version": mirror["version"], "title": "Edited locally"}),
        );
        assert_eq!(code, "PERMISSION_DENIED", "{key}: {msg}");
        assert!(msg.contains(key), "{key}: {msg}");
    }
}
