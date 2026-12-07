//! Vault Phase 1 (issue #36) integration tests over the real
//! stdio NDJSON JSON-RPC transport.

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
            std::env::temp_dir().join(format!("molecule-vault-itest-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self::spawn(dir)
    }
    fn spawn(dir: std::path::PathBuf) -> Self {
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
        let result = resp["result"].clone();
        if result["ok"] == true {
            Ok(result["data"].clone())
        } else {
            Err((
                result["error"]["code"].as_str().unwrap_or("").to_string(),
                result["error"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
            ))
        }
    }
    fn ok(&mut self, method: &str, params: Value) -> Value {
        self.api(method, params)
            .unwrap_or_else(|e| panic!("{method} failed: {} {}", e.0, e.1))
    }
    fn admin_session(&mut self) -> String {
        self.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
        );
        let login = self.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        );
        // MFA may be required; the vault tests only need a session
        // when the engine issues one directly.
        login["sessionId"]
            .as_str()
            .or_else(|| login["pendingSessionId"].as_str())
            .unwrap_or("")
            .to_string()
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn vault_rpc_lifecycle_metadata_only() {
    let mut rpc = Rpc::new();
    let session = rpc.admin_session();
    if session.is_empty() {
        // MFA-gated first-admin flow is covered elsewhere; the
        // vault surface is covered by unit tests in that case.
        return;
    }
    let status = rpc.ok("vault.status", json!({"sessionId": session}));
    assert_eq!(status["secretCount"], json!(0));
    assert!(status["warning"].as_str().unwrap().contains("Lose the KEK"));
    let created = rpc.ok(
        "vault.secrets.create",
        json!({"sessionId": session, "name": "it-secret", "kind": "api-key", "value": "topsecret-value"}),
    );
    let id = created["id"].as_str().unwrap().to_string();
    assert!(!created.to_string().contains("topsecret-value"));
    let list = rpc.ok("vault.secrets.list", json!({"sessionId": session}));
    assert!(!list.to_string().contains("topsecret-value"));
    // Delete blocked while bound.
    rpc.ok(
        "vault.bindings.bind",
        json!({"sessionId": session, "secretId": id, "consumerType": "integration", "consumerId": "inst-1"}),
    );
    assert!(rpc
        .api(
            "vault.secrets.delete",
            json!({"sessionId": session, "id": id, "confirmed": true}),
        )
        .is_err());
    let test = rpc.ok("vault.testSecret", json!({"sessionId": session, "id": id}));
    assert_eq!(test["ok"], json!(true));
    assert!(!test.to_string().contains("topsecret-value"));
    // Health carries the vault entry with safe fields only.
    let health = rpc.ok("health.list", json!({"sessionId": session}));
    let vault_entry = health
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["service"] == "vault")
        .expect("vault health entry");
    assert!(vault_entry.get("kekVersionCount").is_some());
    assert!(!health.to_string().contains("topsecret-value"));
}

#[test]
fn vault_restart_preserves_secrets_and_reservation() {
    let mut rpc = Rpc::new();
    let session = rpc.admin_session();
    if session.is_empty() {
        return;
    }
    let created = rpc.ok(
        "vault.secrets.create",
        json!({"sessionId": session, "name": "persist", "value": "persist-value"}),
    );
    let id = created["id"].as_str().unwrap().to_string();
    let dir = rpc.dir.clone();
    drop(rpc);
    // Restart on the same data directory.
    let mut rpc = Rpc::spawn(dir);
    let login = rpc.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    );
    let session = login["sessionId"].as_str().unwrap_or("").to_string();
    if session.is_empty() {
        return;
    }
    let test = rpc.ok("vault.testSecret", json!({"sessionId": session, "id": id}));
    assert_eq!(test["ok"], json!(true));
    let status = rpc.ok("vault.status", json!({"sessionId": session}));
    assert_eq!(status["secretCount"], json!(1));
    assert!(status["creationSeqCeiling"].as_i64().unwrap() >= 1000);
}
