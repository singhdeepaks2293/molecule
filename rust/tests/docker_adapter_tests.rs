//! Docker adapter #35 engine integration tests: durable gate +
//! attestation startup table (D9 item 1), strict write gate
//! (D6/D9 item 2), signed maintenance channel (D2), atomic
//! reconstruction (D9 item 7), CLI helper modes (D9 item 4), and
//! the internal/app RPC Unix sockets (D9 item 3a). Each test
//! spawns the real engine binary with its own data + control dirs.

use ring::signature::{Ed25519KeyPair, KeyPair};
use rusqlite::Connection;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex_encode(&h.finalize())
}

/// Canonical JSON per D6 (test-side signer; simple ASCII payloads).
fn canonical(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            assert!(n.is_i64() || n.is_u64(), "non-integer in test canonical");
            n.to_string()
        }
        Value::String(s) => serde_json::to_string(s).unwrap(),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            format!(
                "{{{}}}",
                keys.iter()
                    .map(|k| format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap(),
                        canonical(&map[*k])
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
    }
}

struct Fixture {
    root: std::path::PathBuf,
    data: std::path::PathBuf,
    control: std::path::PathBuf,
    pair: Ed25519KeyPair,
    public: [u8; 32],
    instance_id: String,
    session: String,
    seq: i64,
}

struct EngineProc {
    child: Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl EngineProc {
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let req = json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
        writeln!(self.stdin, "{req}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        assert!(!line.is_empty(), "engine closed stdout on {method}");
        serde_json::from_str(&line).unwrap()
    }
    fn ok(&mut self, method: &str, params: Value) -> Value {
        let resp = self.rpc(method, params);
        let result = &resp["result"];
        assert_eq!(result["ok"], json!(true), "{method} failed: {resp}");
        result["data"].clone()
    }
    fn err_code(&mut self, method: &str, params: Value) -> String {
        let resp = self.rpc(method, params);
        resp["result"]["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("{method} should error: {resp}"))
            .to_string()
    }
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for EngineProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Fixture {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "molecule-docker-adapter-test-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("data");
        let control = root.join("control");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&control).unwrap();
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let mut public = [0u8; 32];
        public.copy_from_slice(pair.public_key().as_ref());
        Self {
            root,
            data,
            control,
            pair,
            public,
            instance_id: String::new(),
            session: String::new(),
            seq: 0,
        }
    }

    fn spawn(&self) -> EngineProc {
        self.spawn_env(&[])
    }

    fn spawn_env(&self, extra: &[(&str, &str)]) -> EngineProc {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_molecule-engine"));
        cmd.env("MOLECULE_DATA_DIR", &self.data)
            .env("MOLECULE_DEPLOYMENT_MODE", "docker-web")
            .env("MOLECULE_CONTROL_DIR", &self.control)
            .env("MOLECULE_COMMIT", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            .env("MOLECULE_LOG", "error")
            .env_remove("MOLECULE_INTERNAL_RPC_SOCKET")
            .env_remove("MOLECULE_APP_RPC_SOCKET")
            .env_remove("MOLECULE_START_MAINTENANCE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        EngineProc {
            child,
            stdin,
            reader,
            next_id: 0,
        }
    }

    /// Fresh first-install: create admin + session, learn instance id.
    fn bootstrap(&mut self) {
        let mut engine = self.spawn();
        engine.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
        );
        let login = engine.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        );
        self.session = login["sessionId"].as_str().unwrap().to_string();
        let status = engine.ok("app.getStatus", json!({}));
        self.instance_id = status["instanceId"].as_str().unwrap().to_string();
        engine.kill();
    }

    fn fingerprint(&self) -> String {
        sha256_hex(&self.public)
    }

    fn write_adoption(&self) {
        std::fs::write(
            self.control.join("update-public-key.hex"),
            hex_encode(&self.public),
        )
        .unwrap();
        std::fs::write(
            self.control.join("adoption-marker.json"),
            json!({
                "format": "molecule-adoption-marker",
                "version": 1,
                "deploymentId": self.instance_id,
                "adoptionRecordHash": "a".repeat(64),
                "publicKeyFingerprint": self.fingerprint(),
                "controlVolumeId": "vol-1"
            })
            .to_string(),
        )
        .unwrap();
    }

    fn write_attestation(
        &self,
        gate_state: &str,
        operation_id: Option<&str>,
        operation_state: &str,
        terminal: bool,
    ) {
        let schema_version: i64 = self.db().query_row(
            "SELECT MAX(version) FROM schema_migrations", [], |r| r.get(0),
        ).unwrap();
        let mut obj = json!({
            "format": "molecule-startup-attestation",
            "version": 1,
            "attestationSeq": 5,
            "deploymentId": self.instance_id,
            "adoptionRecordHash": "a".repeat(64),
            "publicKeyFingerprint": self.fingerprint(),
            "controlVolumeId": "vol-1",
            "journalSeq": 9,
            "journalHeadHash": "b".repeat(64),
            "operationId": operation_id,
            "operationState": operation_state,
            "operationTerminal": terminal,
            "dbOperationEvidence": {
                "operationId": operation_id,
                "operationState": operation_state,
                "operationTerminal": terminal,
                "schemaVersion": schema_version,
                "instanceId": self.instance_id,
                "source": "signed-status",
                "observedAt": "2026-12-07T00:00:00Z"
            },
            "gateState": gate_state,
            "issuedAt": "2026-12-07T00:00:00Z"
        });
        let sig = self
            .pair
            .sign(format!("molecule-startup-attestation-v1\n{}", canonical(&obj)).as_bytes());
        obj["signature"] = json!(hex_encode(sig.as_ref()));
        std::fs::write(
            self.control.join("startup-attestation.json"),
            obj.to_string(),
        )
        .unwrap();
    }

    fn adopt_normal(&self) {
        self.write_adoption();
        self.write_attestation("absent", None, "none", true);
        let _ = std::fs::remove_file(self.control.join("update-gate.json"));
    }

    fn set_gate(&self, operation_id: Option<&str>) {
        std::fs::write(
            self.control.join("update-gate.json"),
            json!({"operationId": operation_id}).to_string(),
        )
        .unwrap();
    }

    fn signed(
        &mut self,
        method: &str,
        mut params: Value,
        operation_id: Option<&str>,
        expected_state: &str,
    ) -> Value {
        self.seq += 1;
        self.signed_with(
            method,
            &mut params,
            operation_id,
            expected_state,
            self.seq,
            60,
        )
    }

    fn signed_with(
        &self,
        method: &str,
        params: &mut Value,
        operation_id: Option<&str>,
        expected_state: &str,
        sequence: i64,
        expiry_secs: i64,
    ) -> Value {
        let payload_hash = sha256_hex(canonical(params).as_bytes());
        let expires = chrono::Utc::now() + chrono::Duration::seconds(expiry_secs);
        let expires_text = expires.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let signing = format!(
            "{method}\n{}\n{sequence}\n{expected_state}\n{expires_text}\n{payload_hash}",
            operation_id.unwrap_or("")
        );
        let sig = self.pair.sign(signing.as_bytes());
        params["maintenanceAuth"] = json!({
            "alg": "ed25519",
            "operationId": operation_id,
            "method": method,
            "sequence": sequence,
            "expectedState": expected_state,
            "expiresAt": expires_text,
            "payloadHash": payload_hash,
            "signature": hex_encode(sig.as_ref())
        });
        params.clone()
    }

    fn db(&self) -> Connection {
        Connection::open(self.data.join("molecule.db")).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn fresh_then_adopted_normal_startup() {
    let mut fx = Fixture::new();
    fx.bootstrap();
    // Data + admin exist, zero adoption evidence: unadopted manual
    // compose deployment, restart stays ungated (decision fresh).
    {
        let mut engine = fx.spawn();
        let login = engine.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        );
        let session = login["sessionId"].as_str().unwrap().to_string();
        let status = engine.ok("update.status", json!({"sessionId": session}));
        assert_eq!(status["deployment"]["gate"]["decision"], "fresh");
        engine.kill();
    }
    fx.adopt_normal();
    let mut engine = fx.spawn();
    let login = engine.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    );
    fx.session = login["sessionId"].as_str().unwrap().to_string();
    let status = engine.ok("update.status", json!({"sessionId": fx.session}));
    assert_eq!(status["deployment"]["gate"]["decision"], "normal");
    assert_eq!(
        status["deployment"]["publicKeyFingerprint"],
        fx.fingerprint()
    );
    assert_eq!(status["deployment"]["commit"], "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    engine.kill();
}

#[test]
fn startup_table_mismatch_rows_fail_closed_gated() {
    let mut fx = Fixture::new();
    fx.bootstrap();
    fx.write_adoption();

    // Gate absent + attestation gateState set (interrupted clear).
    fx.write_attestation("set", None, "none", true);
    {
        let mut e = fx.spawn();
        assert_eq!(
            e.err_code(
                "auth.login",
                json!({"username": "admin", "password": "correct-horse-battery"})
            ),
            "MAINTENANCE_MODE"
        );
        e.kill();
    }
    // Gate present + attestation gateState absent (interrupted set).
    fx.write_attestation("absent", None, "none", true);
    fx.set_gate(None);
    {
        let mut e = fx.spawn();
        assert_eq!(
            e.err_code(
                "auth.login",
                json!({"username": "admin", "password": "correct-horse-battery"})
            ),
            "MAINTENANCE_MODE"
        );
        e.kill();
    }
    // Tampered attestation.
    let _ = std::fs::remove_file(fx.control.join("update-gate.json"));
    let path = fx.control.join("startup-attestation.json");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("\"journalSeq\":9", "\"journalSeq\":10")).unwrap();
    {
        let mut e = fx.spawn();
        assert_eq!(
            e.err_code(
                "auth.login",
                json!({"username": "admin", "password": "correct-horse-battery"})
            ),
            "MAINTENANCE_MODE"
        );
        e.kill();
    }
    // Missing control dir configuration with existing data.
    fx.adopt_normal();
    {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_molecule-engine"));
        let mut child = cmd
            .env("MOLECULE_DATA_DIR", &fx.data)
            .env("MOLECULE_DEPLOYMENT_MODE", "docker-web")
            .env_remove("MOLECULE_CONTROL_DIR")
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":"auth.login","params":{"username":"admin","password":"correct-horse-battery"}})
        )
        .unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("MAINTENANCE_MODE"), "{line}");
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[test]
fn gated_write_gate_reads_and_signed_status() {
    let mut fx = Fixture::new();
    fx.bootstrap();
    fx.write_adoption();
    fx.set_gate(None);
    fx.write_attestation("set", None, "none", true);
    // Session last-activity before gated reads.
    let before: String = fx
        .db()
        .query_row("SELECT last_activity_at FROM sessions LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    let audit_before: i64 = fx
        .db()
        .query_row("SELECT COUNT(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    let mut engine = fx.spawn();
    engine.ok("app.ping", json!({}));
    let me = engine.ok("auth.me", json!({"sessionId": fx.session}));
    assert_eq!(me["username"], "admin");
    // Ordinary writes refused, counted, no DB audit row.
    assert_eq!(
        engine.err_code(
            "users.create",
            json!({"sessionId": fx.session, "username": "bob", "password": "correct-horse-battery", "roles": ["Read-Only"]})
        ),
        "MAINTENANCE_MODE"
    );
    assert_eq!(
        engine.err_code(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"})
        ),
        "MAINTENANCE_MODE"
    );
    let params = fx.signed("update.status", json!({}), None, "none");
    let status = engine.ok("update.status", params);
    assert_eq!(status["deployment"]["gate"]["decision"], "gated");
    assert!(
        status["deployment"]["gate"]["deniedWriteCount"]
            .as_u64()
            .unwrap()
            >= 2
    );
    engine.kill();
    let after: String = fx
        .db()
        .query_row("SELECT last_activity_at FROM sessions LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(before, after, "session touch suppressed while gated");
    let audit_after: i64 = fx
        .db()
        .query_row("SELECT COUNT(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        audit_before, audit_after,
        "denied writes create no DB audit row"
    );
}

#[test]
fn signed_envelope_replay_alter_expiry_state_refused() {
    let mut fx = Fixture::new();
    fx.bootstrap();
    fx.adopt_normal();
    let mut engine = fx.spawn();
    let good = fx.signed("update.status", json!({}), None, "none");
    engine.ok("update.status", good.clone());
    // Replay: same sequence refused.
    assert_eq!(
        engine.err_code("update.status", good.clone()),
        "PERMISSION_DENIED"
    );
    // Altered arguments under a captured envelope: payload hash.
    let mut altered = good.clone();
    altered["operationId"] = json!("op-x");
    assert_eq!(
        engine.err_code("update.status", altered),
        "PERMISSION_DENIED"
    );
    // Expired.
    let mut p = json!({});
    let expired = fx.signed_with("update.status", &mut p, None, "none", 99, -10);
    assert_eq!(
        engine.err_code("update.status", expired),
        "PERMISSION_DENIED"
    );
    // Expiry too far out (>120 s).
    let mut p = json!({});
    let far = fx.signed_with("update.status", &mut p, None, "none", 100, 3600);
    assert_eq!(engine.err_code("update.status", far), "PERMISSION_DENIED");
    // Wrong expected state.
    let wrong = fx.signed("update.status", json!({}), None, "promoted");
    assert_eq!(engine.err_code("update.status", wrong), "PERMISSION_DENIED");
    engine.kill();
}

#[test]
fn full_maintenance_cycle_ungates_only_on_attestation_b() {
    let mut fx = Fixture::new();
    fx.bootstrap();
    fx.adopt_normal();
    let internal = fx.root.join("internal.sock");
    let app = fx.root.join("app.sock");
    let mut engine = fx.spawn_env(&[
        ("MOLECULE_INTERNAL_RPC_SOCKET", internal.to_str().unwrap()),
        ("MOLECULE_APP_RPC_SOCKET", app.to_str().unwrap()),
    ]);
    // Operation in preflight (as update.prepare + stages left it).
    fx.db()
        .execute(
            "INSERT INTO update_operations(operation_id, state, requested_by, requested_at, remote_url, branch, created_at, updated_at) VALUES ('op-1','preflight','admin','2026-12-07T00:00:00Z','https://github.com/singhdeepaks2293/molecule.git','main','2026-12-07T00:00:00Z','2026-12-07T00:00:00Z')",
            [],
        )
        .unwrap();
    // begin_maintenance without the gate file: refused in Docker mode.
    let p = fx.signed(
        "update.begin_maintenance",
        json!({"operationId": "op-1"}),
        Some("op-1"),
        "preflight",
    );
    assert_eq!(
        engine.err_code("update.begin_maintenance", p),
        "PERMISSION_DENIED"
    );
    // Sidecar sets the gate; signed begin_maintenance acks.
    fx.set_gate(Some("op-1"));
    fx.write_attestation("set", Some("op-1"), "preflight", false);
    let p = fx.signed(
        "update.begin_maintenance",
        json!({"operationId": "op-1"}),
        Some("op-1"),
        "preflight",
    );
    engine.ok("update.begin_maintenance", p);
    // Idempotent replay under a fresh sequence.
    let p = fx.signed(
        "update.begin_maintenance",
        json!({"operationId": "op-1"}),
        Some("op-1"),
        "maintenance",
    );
    engine.ok("update.begin_maintenance", p);
    assert_eq!(
        engine.err_code(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"})
        ),
        "MAINTENANCE_MODE"
    );
    let p = fx.signed(
        "update.set_stage",
        json!({"operationId": "op-1", "stage": "migrating"}),
        Some("op-1"),
        "maintenance",
    );
    engine.ok("update.set_stage", p);
    // set_stage to current stage: no-op success.
    let p = fx.signed(
        "update.set_stage",
        json!({"operationId": "op-1", "stage": "migrating"}),
        Some("op-1"),
        "migrating",
    );
    engine.ok("update.set_stage", p);
    let p = fx.signed(
        "update.health",
        json!({"operationId": "op-1", "expectedCommit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "expectedSchema": 30}),
        Some("op-1"),
        "migrating",
    );
    let health = engine.ok("update.health", p);
    assert_eq!(health["passed"], json!(true), "health: {health}");
    let p = fx.signed(
        "update.record_outcome",
        json!({"operationId": "op-1", "outcome": "promoted"}),
        Some("op-1"),
        "validating",
    );
    engine.ok("update.record_outcome", p);
    // record_outcome does NOT ungate in Docker mode.
    assert_eq!(
        engine.err_code(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"})
        ),
        "MAINTENANCE_MODE"
    );
    // Two-phase clear completes: gate removed + attestation B.
    fx.write_attestation("absent", Some("op-1"), "promoted", true);
    std::fs::remove_file(fx.control.join("update-gate.json")).unwrap();
    let login = engine.ok(
        "auth.login",
        json!({"username": "admin", "password": "correct-horse-battery"}),
    );
    assert!(login["sessionId"].is_string());
    engine.kill();
}

#[test]
fn reconstruction_exactly_once_and_corrupt_head_refused() {
    let mut fx = Fixture::new();
    fx.bootstrap();
    fx.write_adoption();
    fx.set_gate(Some("op-9"));
    fx.write_attestation("set", None, "none", true);
    let mut engine = fx.spawn();
    let params = fx.signed(
        "update.reconstruct",
        json!({
            "operationId": "op-9",
            "journalHash": "c".repeat(64),
            "finalState": "rolled_back",
            "backupHash": "d".repeat(64),
            "auditEntries": [
                {"actor": "system:update", "action": "update.set_stage", "resource": "op-9", "result": "success", "reason": "stage -> migrating", "timestamp": "2026-12-07T01:00:00Z"},
                {"actor": "system:update", "action": "update.record_outcome", "resource": "op-9", "result": "success", "reason": "outcome rolled_back", "timestamp": "2026-12-07T01:05:00Z"}
            ]
        }),
        Some("op-9"),
        "none",
    );
    let out = engine.ok("update.reconstruct", params);
    assert_eq!(out["reconstructed"], json!(true));
    assert_eq!(out["auditRowsAppended"], json!(2));
    // Exactly once: same journal hash under a fresh sequence.
    let params = fx.signed(
        "update.reconstruct",
        json!({
            "operationId": "op-9",
            "journalHash": "c".repeat(64),
            "finalState": "rolled_back",
            "auditEntries": []
        }),
        Some("op-9"),
        "rolled_back",
    );
    let out = engine.ok("update.reconstruct", params);
    assert_eq!(out["alreadyApplied"], json!(true));
    engine.kill();
    let recon_rows: i64 = fx
        .db()
        .query_row(
            "SELECT COUNT(*) FROM audit WHERE reason LIKE '%reconstructed-from-journal%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(recon_rows, 2);
    // Corrupt the chain head: reconstruction must refuse.
    fx.db()
        .execute(
            "UPDATE audit SET hash = 'deadbeef' WHERE rowid = (SELECT MAX(rowid) FROM audit)",
            [],
        )
        .unwrap();
    let mut engine = fx.spawn();
    let params = fx.signed(
        "update.reconstruct",
        json!({
            "operationId": "op-10",
            "journalHash": "e".repeat(64),
            "finalState": "rolled_back",
            "auditEntries": []
        }),
        Some("op-10"),
        "none",
    );
    assert_eq!(
        engine.err_code("update.reconstruct", params),
        "PERMISSION_DENIED"
    );
    engine.kill();
}

#[test]
fn cli_modes_backup_schema_evidence_rollback() {
    let mut fx = Fixture::new();
    fx.bootstrap();
    let bin = env!("CARGO_BIN_EXE_molecule-engine");
    let backup = fx.root.join("backup.db");
    let out = Command::new(bin)
        .args([
            "--backup-db",
            fx.data.join("molecule.db").to_str().unwrap(),
            backup.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schemaVersion"], json!(30));
    assert_eq!(v["sha256"].as_str().unwrap().len(), 64);
    assert!(v["sizeBytes"].as_u64().unwrap() > 0);
    assert_eq!(v["mode"], json!(0o640));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640, "backup artifact must be group-readable 0640");
    }
    // Broken symlink at destination is refused, never followed.
    #[cfg(unix)]
    {
        let link = fx.root.join("backup-link.db");
        std::os::unix::fs::symlink(fx.root.join("nonexistent-target.db"), &link).unwrap();
        let out = Command::new(bin)
            .args([
                "--backup-db",
                fx.data.join("molecule.db").to_str().unwrap(),
                link.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(!out.status.success(), "symlink destination must be refused");
        assert!(!fx.root.join("nonexistent-target.db").exists());
    }
    // Refuses overwrite.
    let out = Command::new(bin)
        .args([
            "--backup-db",
            fx.data.join("molecule.db").to_str().unwrap(),
            backup.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());

    let out = Command::new(bin)
        .args(["--db-schema-version", backup.to_str().unwrap()])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schemaVersion"], json!(30));

    let out = Command::new(bin)
        .args(["--db-operation-evidence", backup.to_str().unwrap()])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["instanceId"], fx.instance_id);
    assert_eq!(v["operationState"], "none");
    assert_eq!(v["source"], "helper-readonly");

    let out = Command::new(bin)
        .args([
            "--rollback-decision",
            "--candidate-schema",
            "29",
            "--max-rollback-schema",
            "28",
            "--candidate-accepted-writes",
            "false",
            "--migration-failed",
            "false",
            "--verified-backup-available",
            "true",
        ])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["decision"], "restore_backup_then_restart_previous");
    assert_eq!(v["ruleVersion"], json!(1));

    let out = Command::new(bin)
        .args(["--verify-db", backup.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
}

#[test]
fn internal_and_app_sockets_allowlist_nonce_mode() {
    let mut fx = Fixture::new();
    fx.bootstrap();
    fx.adopt_normal();
    let internal = fx.root.join("internal.sock");
    let app = fx.root.join("app.sock");
    let mut engine = fx.spawn_env(&[
        ("MOLECULE_INTERNAL_RPC_SOCKET", internal.to_str().unwrap()),
        ("MOLECULE_APP_RPC_SOCKET", app.to_str().unwrap()),
    ]);
    engine.ok("app.ping", json!({}));
    use std::os::unix::fs::PermissionsExt;
    for path in [&internal, &app] {
        let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o660, "{}", path.display());
    }
    let call = |path: &std::path::Path, method: &str, params: Value| -> Value {
        let mut stream = UnixStream::connect(path).unwrap();
        writeln!(
            stream,
            "{}",
            json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
        )
        .unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    // Internal allowlist: auth.me + nonce echo; users.list refused.
    let me = call(
        &internal,
        "auth.me",
        json!({"sessionId": fx.session, "_approvalNonce": "nonce-42"}),
    );
    assert_eq!(me["result"]["data"]["approvalNonce"], "nonce-42");
    assert_eq!(me["result"]["data"]["username"], "admin");
    let refused = call(&internal, "users.list", json!({"sessionId": fx.session}));
    assert!(refused.get("error").is_some(), "{refused}");
    // App socket serves ordinary RPC.
    let users = call(&app, "users.list", json!({"sessionId": fx.session}));
    assert_eq!(users["result"]["ok"], json!(true));
    // Clean shutdown removes socket files.
    let pid = engine.child.id();
    Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .output()
        .unwrap();
    let _ = engine.child.wait();
    assert!(!internal.exists());
    assert!(!app.exists());
}

#[test]
fn unclean_shutdown_self_heals_and_dek_not_created_while_gated() {
    // Qwen observation 2: ordinary serving, unclean shutdown,
    // restart triple-consistent ungated; recovery runs then. A
    // crash never invents a gate.
    let mut fx = Fixture::new();
    fx.bootstrap();
    fx.adopt_normal();
    {
        let mut engine = fx.spawn();
        engine.ok("app.ping", json!({}));
        engine.kill(); // SIGKILL: unclean
    }
    {
        let mut engine = fx.spawn();
        let login = engine.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        );
        assert!(login["sessionId"].is_string());
        engine.kill();
    }
    // Gated with no DEK material: no dek.key is created.
    let fx2 = Fixture::new();
    fx2.set_gate(None);
    {
        let mut engine = fx2.spawn();
        engine.ok("app.ping", json!({}));
        assert_eq!(
            engine.err_code("auth.login", json!({"username": "admin", "password": "x"})),
            "MAINTENANCE_MODE"
        );
        engine.kill();
    }
    assert!(!fx2.data.join("dek.key").exists());
    let _ = std::fs::File::open(fx2.data.join("molecule.db")).map(|mut f| {
        let mut buf = [0u8; 4];
        let _ = f.read(&mut buf);
    });
}
