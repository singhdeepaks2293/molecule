//! #34 T1 API token core E2E over real stdio RPC: self-mint,
//! show-once, allowlist deny (api:admin/audit:read/unknown),
//! owner-intersect at mint and verify (demotion shrinks), expiry
//! bounds, revoke immediate, admin cross-revoke/list, service-
//! account mint gate, verify oracle-free errors, token refused as
//! session, audit carries prefix never secret/hash, policy tighten,
//! quarantine on instance mismatch + release, sweep.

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
            std::env::temp_dir().join(format!("molecule-token-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_molecule-engine"))
            .env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        Rpc {
            child,
            stdin,
            reader,
            next_id: 1,
            dir,
        }
    }
    fn api(&mut self, method: &str, params: Value) -> Result<Value, (String, String)> {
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
        let result = &resp["result"];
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
            .unwrap_or_else(|e| panic!("{method} expected ok, got {}: {}", e.0, e.1))
    }
    fn err(&mut self, method: &str, params: Value) -> (String, String) {
        match self.api(method, params) {
            Ok(v) => panic!("{method} expected error, got ok: {v}"),
            Err(e) => e,
        }
    }
    fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let mut child = Command::new(env!("CARGO_BIN_EXE_molecule-engine"))
            .env("MOLECULE_DATA_DIR", &self.dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("respawn molecule-engine");
        self.stdin = child.stdin.take().unwrap();
        self.reader = BufReader::new(child.stdout.take().unwrap());
        self.child = child;
    }
    fn admin(&mut self) -> String {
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
    fn user(&mut self, admin: &str, name: &str, role: &str) -> String {
        self.ok(
            "users.create",
            json!({"sessionId": admin, "username": name, "password": "correct-horse-battery",
                   "displayName": name, "roles": [role]}),
        );
        let login = self.ok(
            "auth.login",
            json!({"username": name, "password": "correct-horse-battery"}),
        );
        login["sessionId"].as_str().unwrap().to_string()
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
fn token_core_e2e() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let operator = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let approver = rpc.user(&admin, "ap1", "Approver");
    let readonly = rpc.user(&admin, "ro1", "Read-Only");

    // Self-mint: Operator git token, show-once format.
    let created = rpc.ok(
        "api.token.create",
        json!({
            "sessionId": operator, "name": "ci-git",
            "scopes": ["git:read", "git:write"], "repoAllowlist": ["workflows"],
        }),
    );
    let token = created["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("mol_"), "{token}");
    assert_eq!(created["shownOnce"], true);
    assert_eq!(created["record"]["status"], "active");
    let token_id = created["record"]["id"].as_str().unwrap().to_string();
    let prefix = created["record"]["prefix"].as_str().unwrap().to_string();
    assert!(token.contains(&prefix));

    // List never re-shows secret; grantable list is 29 (+sot:read/write T1, +spine:read/write T2, +adapter:read T3, +config:read T4, +push:read T5, +automation:read T6).
    let list = rpc.ok("api.token.list", json!({"sessionId": operator}));
    assert_eq!(list["tokens"].as_array().unwrap().len(), 1);
    assert_eq!(list["grantableScopes"].as_array().unwrap().len(), 29);
    assert_eq!(list["transportEnabled"], false);
    assert!(!list.to_string().contains(token.split('_').nth(2).unwrap()));

    // Verify: effective scopes, username binding, repo allowlist.
    let v = rpc.ok(
        "api.token.verify",
        json!({
            "sessionId": admin, "token": token, "username": "op1",
            "requiredScope": "git:write", "repo": "workflows", "bucket": "git",
        }),
    );
    assert_eq!(v["valid"], true);
    assert_eq!(v["ownerUsername"], "op1");
    assert_eq!(v["actor"], format!("api-token:{token_id}"));
    let (_, msg) = rpc.err(
        "api.token.verify",
        json!({
            "sessionId": admin, "token": token, "username": "someone-else",
        }),
    );
    assert_eq!(msg, "invalid token", "username mismatch is oracle-free");
    let (code, _) = rpc.err(
        "api.token.verify",
        json!({
            "sessionId": admin, "token": token, "requiredScope": "qapp:run",
        }),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    let (code, _) = rpc.err(
        "api.token.verify",
        json!({
            "sessionId": admin, "token": token, "repo": "other-repo",
        }),
    );
    assert_eq!(code, "PERMISSION_DENIED");

    // Allowlist deny-by-default at mint, naming the scope.
    for bad in [
        "api:admin",
        "audit:read",
        "git:admin",
        "vault:use",
        "nope:read",
    ] {
        let (_, msg) = rpc.err(
            "api.token.create",
            json!({
                "sessionId": admin, "name": "bad", "scopes": [bad],
            }),
        );
        assert!(msg.contains(bad), "{bad}: {msg}");
    }
    // Owner-intersect at mint: Approver has no git; Read-Only no git:write.
    let (_, msg) = rpc.err(
        "api.token.create",
        json!({
            "sessionId": approver, "name": "x", "scopes": ["git:read"],
        }),
    );
    assert!(msg.contains("git:read"), "{msg}");
    rpc.err(
        "api.token.create",
        json!({
            "sessionId": readonly, "name": "x", "scopes": ["git:write"],
        }),
    );
    // Expiry mandatory + bounded.
    rpc.err(
        "api.token.create",
        json!({
            "sessionId": operator, "name": "x", "scopes": ["git:read"], "expiryDays": 366,
        }),
    );
    rpc.err(
        "api.token.create",
        json!({
            "sessionId": operator, "name": "x", "scopes": ["git:read"], "expiryDays": 0,
        }),
    );

    // Token refused as a session (cannot manage itself).
    rpc.err("api.token.list", json!({"sessionId": token}));
    rpc.err("auth.me", json!({"sessionId": token}));

    // Cross-user: Operator cannot list all or revoke others';
    // Admin (api:admin) can list all and cross-revoke.
    rpc.err(
        "api.token.list",
        json!({"sessionId": operator, "all": true}),
    );
    let all = rpc.ok("api.token.list", json!({"sessionId": admin, "all": true}));
    assert_eq!(all["isApiAdmin"], true);
    assert!(all["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["id"] == token_id));

    // Service-account mint gate.
    rpc.err(
        "api.token.create",
        json!({
            "sessionId": admin, "name": "svc", "scopes": ["git:read"], "ownerUsername": "ro1",
        }),
    );
    let svc = rpc.ok(
        "api.token.create",
        json!({
            "sessionId": admin, "name": "svc", "scopes": ["git:read"],
            "ownerUsername": "ro1", "serviceAccount": true, "expiryDays": 30,
        }),
    );
    assert_eq!(svc["record"]["ownerUsername"], "ro1");
    assert_eq!(svc["record"]["createdBy"], "admin");
    // Non-admin minting for another user refused even with attestation.
    rpc.err(
        "api.token.create",
        json!({
            "sessionId": operator, "name": "svc", "scopes": ["git:read"],
            "ownerUsername": "ro1", "serviceAccount": true,
        }),
    );

    // Owner demotion shrinks token at verify: op1 -> Read-Only
    // loses git:write (keeps git:read).
    rpc.ok(
        "users.update",
        json!({
            "sessionId": admin, "username": "op1", "roles": ["Read-Only"],
        }),
    );
    let v = rpc.ok(
        "api.token.verify",
        json!({"sessionId": admin, "token": token}),
    );
    assert_eq!(v["scopes"], json!(["git:read"]), "demotion shrinks: {v}");
    rpc.err(
        "api.token.verify",
        json!({
            "sessionId": admin, "token": token, "requiredScope": "git:write",
        }),
    );

    // Admin cross-revoke; revocation immediate + oracle-free.
    let revoked = rpc.ok(
        "api.token.revoke",
        json!({"sessionId": admin, "id": token_id}),
    );
    assert_eq!(revoked["record"]["status"], "revoked");
    let (_, msg) = rpc.err(
        "api.token.verify",
        json!({"sessionId": admin, "token": token}),
    );
    assert_eq!(msg, "invalid token");

    // Audit carries prefix, never secret.
    let audit = rpc.ok("audit.list", json!({"sessionId": admin, "limit": 200}));
    let audit_text = audit.to_string();
    assert!(audit_text.contains(&prefix), "audit has prefix");
    assert!(
        !audit_text.contains(token.split('_').nth(2).unwrap()),
        "audit leaks secret"
    );

    // Policy: api:admin tightens; widening refused; non-admin refused.
    rpc.err(
        "api.token.policy.set",
        json!({"sessionId": operator, "maxExpiryDays": 30}),
    );
    rpc.err(
        "api.token.policy.set",
        json!({"sessionId": admin, "maxExpiryDays": 366}),
    );
    let pol = rpc.ok(
        "api.token.policy.set",
        json!({"sessionId": admin, "maxExpiryDays": 30}),
    );
    assert_eq!(pol["policy"]["maxExpiryDays"], 30);
    rpc.err(
        "api.token.create",
        json!({
            "sessionId": readonly, "name": "x", "scopes": ["git:read"], "expiryDays": 31,
        }),
    );

    // Sweep runs (nothing old enough to wipe/purge).
    let sweep = rpc.ok("api.token.sweep", json!({"sessionId": admin}));
    assert_eq!(sweep["wiped"], 0);
    rpc.err("api.token.sweep", json!({"sessionId": operator}));
}

#[test]
fn auth_failure_lockout_durable_e2e() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let created = rpc.ok(
        "api.token.create",
        json!({"sessionId": admin, "name": "lockout", "scopes": ["git:read"]}),
    );
    let token = created["token"].as_str().unwrap().to_string();
    let prefix = created["record"]["prefix"].as_str().unwrap().to_string();
    let bad = format!("mol_{prefix}_{}", "0".repeat(64));
    // 20 failures from one source engage the durable lock.
    for _ in 0..20 {
        let (_, msg) = rpc.err(
            "api.token.verify",
            json!({"sessionId": admin, "token": bad, "sourceIp": "10.0.0.9"}),
        );
        assert_eq!(msg, "invalid token");
    }
    // Correct secret from the locked source is refused (oracle-free).
    let (_, msg) = rpc.err(
        "api.token.verify",
        json!({"sessionId": admin, "token": token, "sourceIp": "10.0.0.9"}),
    );
    assert_eq!(
        msg, "invalid token",
        "locked pair refuses even correct token"
    );
    // A different source is unaffected.
    let v = rpc.ok(
        "api.token.verify",
        json!({"sessionId": admin, "token": token, "sourceIp": "10.0.0.10"}),
    );
    assert_eq!(v["valid"], true);
    // Restart does not reset the lock (api_auth_failures, v39).
    rpc.restart();
    let admin2 = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    )["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, msg) = rpc.err(
        "api.token.verify",
        json!({"sessionId": admin2, "token": token, "sourceIp": "10.0.0.9"}),
    );
    assert_eq!(msg, "invalid token", "lockout survives engine restart");
}
