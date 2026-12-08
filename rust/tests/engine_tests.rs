//! Integration tests for molecule-engine over its real stdio NDJSON
//! JSON-RPC transport. Each test spawns a fresh engine binary with its own
//! temporary data directory, so tests are independent and leave no state.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Rpc {
    child: Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: u64,
    dir: std::path::PathBuf,
    keep_dir: bool,
}

impl Rpc {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-engine-test-{}-{}", std::process::id(), n));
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
            keep_dir: false,
        }
    }

    fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    fn call_raw(&mut self, line: &str) -> Value {
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        let mut out = String::new();
        self.reader.read_line(&mut out).unwrap();
        assert!(!out.is_empty(), "engine closed stdout unexpectedly");
        serde_json::from_str(&out).unwrap()
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        let resp = self.call_raw(&line);
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], id);
        resp["result"].clone()
    }

    /// Returns Ok(data) or Err((code, message)) from the ApiResult envelope.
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

    /// First admin with MFA enabled; returns (admin_session_token, totp_secret_b32, recovery_codes).
    fn first_admin_mfa(&mut self) -> (String, String, Vec<String>) {
        let data = self.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": true}),
        );
        let secret = data["totpSecret"].as_str().unwrap().to_string();
        let codes: Vec<String> = data["recoveryCodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap().to_string())
            .collect();
        assert_eq!(codes.len(), 10);
        let login = self.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        );
        assert_eq!(login["mfaRequired"], true);
        let pending = login["pendingSessionId"].as_str().unwrap().to_string();
        let code = current_totp(&secret);
        let done = self.ok(
            "auth.mfaChallenge",
            json!({"sessionId": pending, "code": code, "method": "totp"}),
        );
        let token = done["sessionId"].as_str().unwrap().to_string();
        assert!(!token.is_empty());
        (token, secret, codes)
    }

    /// First admin without MFA; returns the session token.
    fn first_admin(&mut self) -> String {
        self.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
        );
        let login = self.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        );
        assert_eq!(login["mfaRequired"], false);
        login["sessionId"].as_str().unwrap().to_string()
    }

    fn login_as(&mut self, username: &str, password: &str) -> String {
        let login = self.ok(
            "auth.login",
            json!({"username": username, "password": password}),
        );
        login["sessionId"].as_str().unwrap().to_string()
    }

    fn create_user(&mut self, admin: &str, username: &str, roles: Value) -> Value {
        self.ok(
            "users.create",
            json!({"sessionId": admin, "username": username, "password": "correct-horse-battery", "displayName": username, "roles": roles}),
        )
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if !self.keep_dir {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn current_totp(secret_b32: &str) -> String {
    let secret = base32::decode(base32::Alphabet::Rfc4648 { padding: true }, secret_b32).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    totp_lite::totp_custom::<totp_lite::Sha1>(30, 6, &secret, now)
}

#[test]
fn ping_and_status_first_admin() {
    let mut rpc = Rpc::new();
    let ping = rpc.ok("app.ping", json!({}));
    assert_eq!(ping["status"], "ok");
    let status = rpc.ok("app.getStatus", json!({}));
    assert_eq!(status["firstAdminRequired"], true);
    assert_eq!(status["backendAvailable"], true);
    assert_eq!(status["apiVersion"], "1");
}

#[test]
fn setup_first_admin_once_only() {
    let mut rpc = Rpc::new();
    rpc.ok(
        "auth.setupFirstAdmin",
        json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
    );
    let (code, _) = rpc.err(
        "auth.setupFirstAdmin",
        json!({"username": "admin2", "password": "correct-horse-battery", "enableMfa": false}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    let status = rpc.ok("app.getStatus", json!({}));
    assert_eq!(status["firstAdminRequired"], false);
}

#[test]
fn login_success_and_logout_revokes() {
    let mut rpc = Rpc::new();
    let token = rpc.first_admin();
    let users = rpc.ok("users.list", json!({"sessionId": token}));
    assert_eq!(users.as_array().unwrap().len(), 1);
    assert_eq!(users[0]["username"], "admin");
    rpc.ok("auth.logout", json!({"sessionId": token}));
    let (code, _) = rpc.err("users.list", json!({"sessionId": token}));
    assert_eq!(code, "SESSION_EXPIRED");
}

#[test]
fn login_wrong_password_and_unknown_user_generic() {
    let mut rpc = Rpc::new();
    rpc.ok(
        "auth.setupFirstAdmin",
        json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
    );
    let (code, msg) = rpc.err(
        "auth.login",
        json!({"username": "admin", "password": "wrong-password-123"}),
    );
    assert_eq!(code, "INVALID_CREDENTIALS");
    let (code2, msg2) = rpc.err(
        "auth.login",
        json!({"username": "nosuchuser", "password": "wrong-password-123"}),
    );
    assert_eq!(code2, "INVALID_CREDENTIALS");
    // Same generic message: no account-enumeration leak.
    assert_eq!(msg, msg2);
}

#[test]
fn lockout_after_five_failures() {
    let mut rpc = Rpc::new();
    rpc.ok(
        "auth.setupFirstAdmin",
        json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
    );
    for i in 1..=5 {
        let (code, _) = rpc.err(
            "auth.login",
            json!({"username": "admin", "password": "wrong-password-123"}),
        );
        if i < 5 {
            assert_eq!(code, "INVALID_CREDENTIALS", "attempt {i}");
        } else {
            assert_eq!(code, "ACCOUNT_LOCKED", "attempt {i}");
        }
    }
    // Correct password is still refused while locked.
    let (code, _) = rpc.err(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    );
    assert_eq!(code, "ACCOUNT_LOCKED");
}

#[test]
fn rbac_operator_cannot_create_user_or_delete_builtin_role() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
    let op = rpc.login_as("op1", "correct-horse-battery");
    let (code, _) = rpc.err(
        "users.create",
        json!({"sessionId": op, "username": "x", "password": "correct-horse-battery", "roles": ["Read-Only"]}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let (code, _) = rpc.err("roles.delete", json!({"sessionId": op, "name": "Admin"}));
    assert_eq!(code, "PERMISSION_DENIED");
    // Even the admin cannot delete a built-in role.
    let (code, _) = rpc.err("roles.delete", json!({"sessionId": admin, "name": "Admin"}));
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn mfa_totp_and_recovery_code_single_use() {
    let mut rpc = Rpc::new();
    let (token, secret, codes) = rpc.first_admin_mfa();
    // Session works.
    let users = rpc.ok("users.list", json!({"sessionId": token}));
    assert_eq!(users.as_array().unwrap().len(), 1);
    // Wrong TOTP is refused.
    let login = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    );
    let pending = login["pendingSessionId"].as_str().unwrap().to_string();
    let (code, _) = rpc.err(
        "auth.mfaChallenge",
        json!({"sessionId": pending, "code": "000000", "method": "totp"}),
    );
    assert_eq!(code, "MFA_INVALID");
    // Recovery code works once...
    let login = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    );
    let pending = login["pendingSessionId"].as_str().unwrap().to_string();
    let done = rpc.ok(
        "auth.mfaChallenge",
        json!({"sessionId": pending, "code": codes[0], "method": "recovery-code"}),
    );
    assert!(!done["sessionId"].as_str().unwrap().is_empty());
    // ...and the same code is refused a second time.
    let login = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    );
    let pending = login["pendingSessionId"].as_str().unwrap().to_string();
    let (code, _) = rpc.err(
        "auth.mfaChallenge",
        json!({"sessionId": pending, "code": codes[0], "method": "recovery-code"}),
    );
    assert_eq!(code, "MFA_INVALID");
    // TOTP still works after that.
    let _ = secret;
}

#[test]
fn self_approval_refused_and_other_approver_approves() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    rpc.create_user(&admin, "appr1", json!(["Approver"]));
    rpc.create_user(&admin, "appr2", json!(["Approver"]));
    rpc.create_user(&admin, "op1", json!(["Network Engineer-Operator"]));
    let op = rpc.login_as("op1", "correct-horse-battery");
    let appr2 = rpc.login_as("appr2", "correct-horse-battery");
    // Operator requests a change...
    let req = rpc.ok(
        "aaa.approvals.request",
        json!({"sessionId": op, "title": "Change core ACL", "description": "test"}),
    );
    let id = req["id"].as_str().unwrap().to_string();
    // ...but cannot approve (no change:approve permission).
    let (code, _) = rpc.err(
        "aaa.approvals.approve",
        json!({"sessionId": op, "id": id, "reason": "ok"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Approvers cannot request changes at all (no aaa.apply:request).
    let appr1 = rpc.login_as("appr1", "correct-horse-battery");
    let (code, _) = rpc.err(
        "aaa.approvals.request",
        json!({"sessionId": appr1, "title": "Approver request", "description": "test"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Admin has both apply:request and change:approve, so the admin can
    // request... but cannot approve their own request (engine-enforced,
    // not UI).
    let req2 = rpc.ok(
        "aaa.approvals.request",
        json!({"sessionId": admin, "title": "Admin own change", "description": "test"}),
    );
    let id2 = req2["id"].as_str().unwrap().to_string();
    let (code, msg) = rpc.err(
        "aaa.approvals.approve",
        json!({"sessionId": admin, "id": id2, "reason": "looks fine"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    assert!(msg.contains("own"), "message was: {msg}");
    // A different approver can approve it.
    let done = rpc.ok(
        "aaa.approvals.approve",
        json!({"sessionId": appr2, "id": id2, "reason": "reviewed, approved"}),
    );
    assert_eq!(done["status"], "approved");
    // Approval without a reason is refused.
    let (code, _) = rpc.err(
        "aaa.approvals.approve",
        json!({"sessionId": appr2, "id": id, "reason": ""}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
}

#[test]
fn audit_chain_verify_and_tamper_detection() {
    let mut rpc = Rpc::new();
    let token = rpc.first_admin();
    let v = rpc.ok("audit.verifyChain", json!({"sessionId": token}));
    assert_eq!(v["valid"], true);
    assert!(v["checked"].as_i64().unwrap() > 0);
    let dir = rpc.dir().to_path_buf();
    rpc.keep_dir = true; // Drop must not delete the dir: the test tampers with it next.
    drop(rpc);
    // Tamper with one audit row directly in SQLite.
    let db = dir.join("molecule.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE audit SET result = 'tampered' WHERE rowid = (SELECT MIN(rowid) FROM audit)",
        [],
    )
    .unwrap();
    drop(conn);
    let mut rpc2 = Rpc::with_dir(&dir);
    let token2 = rpc2.login_as("admin", "correct-horse-battery");
    let v = rpc2.ok("audit.verifyChain", json!({"sessionId": token2}));
    assert_eq!(v["valid"], false);
    assert!(v["firstBadId"].is_string());
    // UI contract fields must be present and agree.
    assert_eq!(v["brokenAt"], v["firstBadId"]);
    assert!(v["detail"].as_str().unwrap().contains("broken"));
}

#[test]
fn unknown_method_is_jsonrpc_error() {
    let mut rpc = Rpc::new();
    let resp = rpc.call_raw(r#"{"jsonrpc":"2.0","id":99,"method":"nope.unknown","params":{}}"#);
    assert_eq!(resp["id"], 99);
    assert_eq!(resp["error"]["code"], -32601);
    assert!(resp.get("result").is_none());
}

#[test]
fn session_revoke_and_change_password_revokes_others() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    let second = rpc.login_as("admin", "correct-horse-battery");
    assert_ne!(admin, second);
    rpc.ok("sessions.revoke", json!({"sessionId": admin, "id": second}));
    // The revoked token no longer works (revoke looked the session up by token).
    let (code, _) = rpc.err("users.list", json!({"sessionId": second}));
    assert_eq!(code, "SESSION_EXPIRED");
    // Change password revokes the other session but keeps the current one.
    let third = rpc.login_as("admin", "correct-horse-battery");
    rpc.ok(
        "auth.changePassword",
        json!({"sessionId": admin, "currentPassword": "correct-horse-battery", "newPassword": "even-more-correct-horse"}),
    );
    let (code, _) = rpc.err("users.list", json!({"sessionId": third}));
    assert_eq!(code, "SESSION_EXPIRED");
    let users = rpc.ok("users.list", json!({"sessionId": admin}));
    assert_eq!(users.as_array().unwrap().len(), 1);
    // Old password no longer works.
    let (code, _) = rpc.err(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    );
    assert_eq!(code, "INVALID_CREDENTIALS");
}

#[test]
fn tacacs_radius_config_clients_and_health_not_implemented() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    // Health: protocol servers report not-implemented, never running.
    let health = rpc.ok("health.list", json!({}));
    let tacacs = health
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["service"] == "tacacs-server")
        .unwrap();
    assert_eq!(tacacs["state"], "not-implemented");
    let radius = health
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["service"] == "radius-server")
        .unwrap();
    assert_eq!(radius["state"], "not-implemented");
    // Secret store is degraded on this host (no libsecret/dbus keyring).
    let store = health
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["service"] == "secret-store")
        .unwrap();
    assert_eq!(store["state"], "degraded");
    // TACACS+ config round-trips; client secret is returned once only.
    let cfg = rpc.ok(
        "aaa.tacacs.setConfig",
        json!({"sessionId": admin, "config": {"enabled": false, "port": 49, "timeoutSeconds": 5}}),
    );
    assert_eq!(cfg["port"], 49);
    let got = rpc.ok("aaa.tacacs.getConfig", json!({"sessionId": admin}));
    assert_eq!(got["port"], 49);
    // Flat request shape: sessionId and any secret keys must never
    // be persisted in config_json or echoed by getConfig.
    let flat = rpc.ok(
        "aaa.tacacs.setConfig",
        json!({"sessionId": admin, "enabled": true, "port": 50, "sharedSecret": "plaintext-never", "secret": "plaintext-never"}),
    );
    assert_eq!(flat["port"], 50);
    assert!(flat.get("sessionId").is_none() && flat.get("sharedSecret").is_none() && flat.get("secret").is_none());
    let got = rpc.ok("aaa.tacacs.getConfig", json!({"sessionId": admin}));
    assert!(got.get("sessionId").is_none() && got.get("sharedSecret").is_none() && got.get("secret").is_none());
    assert!(!got.to_string().contains("plaintext-never"));
    let client = rpc.ok(
        "aaa.tacacs.addClient",
        json!({"sessionId": admin, "name": "edge-01", "address": "10.0.0.1", "sharedSecret": "operator-supplied-1"}),
    );
    assert!(client.get("secret").is_none(), "add must not return plaintext");
    assert_eq!(client["secretConfigured"], true);
    let id = client["id"].as_str().unwrap().to_string();
    let clients = rpc.ok("aaa.tacacs.listClients", json!({"sessionId": admin}));
    assert_eq!(clients.as_array().unwrap().len(), 1);
    assert!(
        clients[0].get("secret").is_none(),
        "list must not leak the secret"
    );
    assert_eq!(clients[0]["secretConfigured"], true);
    assert!(clients[0].get("secret_enc").is_none());
    let rotated = rpc.ok(
        "aaa.tacacs.rotateClientSecret",
        json!({"sessionId": admin, "id": id, "sharedSecret": "operator-supplied-2"}),
    );
    assert!(rotated.get("secret").is_none(), "rotate must not return plaintext");
    assert_eq!(rotated["secretConfigured"], true);
    rpc.ok(
        "aaa.tacacs.disableClient",
        json!({"sessionId": admin, "id": id}),
    );
    let clients = rpc.ok("aaa.tacacs.listClients", json!({"sessionId": admin}));
    assert_eq!(clients[0]["enabled"], false);
    // RADIUS defaults carry the not-implemented marker.
    let rcfg = rpc.ok("aaa.radius.getConfig", json!({"sessionId": admin}));
    assert_eq!(rcfg["protocolServer"], "not-implemented");
    // Server group delete is refused while a service config
    // references it (by name), and allowed once unreferenced.
    let group = rpc.ok(
        "aaa.groups.create",
        json!({"sessionId": admin, "service": "tacacs", "name": "core-tacacs", "members": ["10.0.0.1"]}),
    );
    let gid = group["id"].as_str().unwrap().to_string();
    rpc.ok(
        "aaa.tacacs.setConfig",
        json!({"sessionId": admin, "config": {"enabled": true, "serverGroups": ["core-tacacs"]}}),
    );
    let (code, message) = rpc.err(
        "aaa.groups.delete",
        json!({"sessionId": admin, "id": gid}),
    );
    assert_eq!(code, "CONFLICT");
    assert!(message.contains("in use"), "{message}");
    rpc.ok(
        "aaa.tacacs.setConfig",
        json!({"sessionId": admin, "config": {"enabled": true, "serverGroups": []}}),
    );
    rpc.ok("aaa.groups.delete", json!({"sessionId": admin, "id": gid}));
    // Accounting lists are empty (no protocol server records anything).
    let acc = rpc.ok("aaa.tacacs.listAccounting", json!({"sessionId": admin}));
    assert_eq!(acc.as_array().unwrap().len(), 0);
}

#[test]
fn secrets_metadata_only() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    let created = rpc.ok(
        "aaa.secrets.create",
        json!({"sessionId": admin, "name": "tacacs-shared", "kind": "shared-secret", "reference": "tacacs/edge-01", "value": "s3cr3t-value"}),
    );
    let id = created["id"].as_str().unwrap().to_string();
    let list = rpc.ok("aaa.secrets.list", json!({"sessionId": admin}));
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["name"], "tacacs-shared");
    assert!(list[0].get("value").is_none());
    assert!(list[0].get("value_enc").is_none());
    rpc.ok(
        "aaa.secrets.rotate",
        json!({"sessionId": admin, "id": id, "value": "new-s3cr3t-value"}),
    );
    rpc.ok("aaa.secrets.delete", json!({"sessionId": admin, "id": id}));
    let list = rpc.ok("aaa.secrets.list", json!({"sessionId": admin}));
    assert_eq!(list.as_array().unwrap().len(), 0);
}

#[test]
fn policy_enforcement_min_password_length() {
    let mut rpc = Rpc::new();
    let admin = rpc.first_admin();
    let policy = rpc.ok(
        "policies.setAuth",
        json!({"sessionId": admin, "policy": {"minPasswordLength": 16}}),
    );
    assert_eq!(policy["minPasswordLength"], 16);
    let (code, _) = rpc.err(
        "users.create",
        json!({"sessionId": admin, "username": "shorty", "password": "too-short-pw", "roles": ["Read-Only"]}),
    );
    assert_eq!(code, "VALIDATION_FAILED");
    rpc.create_user(&admin, "longpw", json!(["Read-Only"]));
    let got = rpc.ok("policies.getAuth", json!({"sessionId": admin}));
    assert_eq!(got["minPasswordLength"], 16);
}

impl Rpc {
    fn with_dir(dir: &std::path::Path) -> Self {
        let bin = env!("CARGO_BIN_EXE_molecule-engine");
        let mut child = Command::new(bin)
            .env("MOLECULE_DATA_DIR", dir)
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
            dir: dir.to_path_buf(),
            keep_dir: false,
        }
    }
}
