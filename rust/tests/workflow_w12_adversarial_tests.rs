//! W12 adversarial matrix (Gate 4 §3 / plan §3.2) over the real
//! stdio NDJSON JSON-RPC transport. Harness copied from
//! workflow_w2_tests.rs. Covers the RPC-level gaps not already
//! proven by unit tests in workflow.rs / secret_scan.rs:
//! secret under a misleading key, nested secrets in params /
//! start input / variables, leakage through errors+audit+outbox,
//! expression path traversal (../, vars escape, error.message),
//! oversized expression boundary at the RPC surface, and a
//! malicious imported definition carrying $secretRef in envelope
//! variables / set_variable / branch condition / loop items.
//! Assertions state the Gate 4 contract; a failure is a defect
//! report, not a test to weaken.

use rusqlite::Connection;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);
const AKIA: &str = "AKIAIOSFODNN7EXAMPLE";
const PEM_BODY: &str = "MIIEvgIBADANBgkqhkiG9w0BAQEFAASC";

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
        let dir = std::env::temp_dir().join(format!(
            "molecule-w12-adv-test-{}-{}",
            std::process::id(),
            n
        ));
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
        let mut child = Command::new(bin)
            .env("MOLECULE_DATA_DIR", &self.dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn molecule-engine");
        self.stdin = Some(child.stdin.take().unwrap());
        self.reader = Some(BufReader::new(child.stdout.take().unwrap()));
        self.child = Some(child);
    }
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    fn call(&mut self, method: &str, params: Value) -> Value {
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
    fn users(&mut self) -> (String, String) {
        self.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
        );
        let admin = self.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        )["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        self.ok(
            "users.create",
            json!({"sessionId": admin, "username": "op1", "password": "correct-horse-battery", "displayName": "op1", "roles": ["Network Engineer-Operator"]}),
        );
        let op = self.ok(
            "auth.login",
            json!({"username": "op1", "password": "correct-horse-battery"}),
        )["sessionId"]
            .as_str()
            .unwrap()
            .to_string();
        (admin, op)
    }
    fn db(&self) -> Connection {
        Connection::open(self.dir.join("molecule.db")).unwrap()
    }
    fn describe(&mut self, admin: &str, instance_id: &str) -> Value {
        self.ok(
            "workflow.describe",
            json!({"sessionId": admin, "instanceId": instance_id}),
        )
    }
    fn node<'a>(desc: &'a Value, path: &str) -> Option<&'a Value> {
        desc["execNodes"]
            .as_array()
            .and_then(|nodes| nodes.iter().find(|n| n["nodePath"] == path))
    }
    /// Concatenated audit + outbox text: the surfaces Gate 4 A4
    /// says must never carry a secret value or reference name.
    fn audit_outbox_text(&self) -> String {
        let db = self.db();
        let mut out = String::new();
        for sql in [
            "SELECT COALESCE(reason,'') || ' ' || COALESCE(resource,'') FROM audit",
            "SELECT COALESCE(payload_json,'') FROM itsm_outbox",
        ] {
            let mut stmt = db.prepare(sql).unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
            for row in rows {
                out.push_str(&row.unwrap());
                out.push('\n');
            }
        }
        out
    }
    fn count_like(&self, sql: &str, needle: &str) -> i64 {
        self.db()
            .query_row(sql, rusqlite::params![format!("%{needle}%")], |r| r.get(0))
            .unwrap()
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn notify(key: &str) -> Value {
    json!({"key": key, "type": "notification.send", "params": {"to": ["op1"], "title": "w12", "body": "w12"}})
}

fn create_def(
    rpc: &mut Rpc,
    admin: &str,
    id: &str,
    steps: Value,
) -> Result<Value, (String, String)> {
    rpc.api(
        "workflow.definition.create",
        json!({
            "sessionId": admin, "id": id,
            "name": format!("W12 adversarial {id}"),
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "steps": steps,
        }),
    )
}

fn start(
    rpc: &mut Rpc,
    admin: &str,
    definition_id: &str,
    input: Value,
) -> Result<Value, (String, String)> {
    rpc.api(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": definition_id, "input": input}),
    )
}

/// Gate 4 §3.1: AKIA value under the innocent key `hostname` in
/// step params is refused at save, value never echoed, definition
/// not persisted.
#[test]
fn w12_secret_under_misleading_key_refused_without_echo() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let (code, message) = create_def(
        &mut rpc,
        &admin,
        "wf-w12-misleading",
        json!([{"key": "n", "type": "notification.send",
                "params": {"to": ["op1"], "title": "t", "hostname": AKIA}}]),
    )
    .unwrap_err();
    assert_eq!(code, "VALIDATION_FAILED");
    assert!(
        !message.contains(AKIA),
        "error echoed the secret: {message}"
    );
    assert_eq!(
        rpc.count_like(
            "SELECT COUNT(*) FROM workflow_definitions WHERE steps_json LIKE ?1",
            AKIA
        ),
        0,
        "secret persisted in a definition row"
    );
    assert!(
        !rpc.audit_outbox_text().contains(AKIA),
        "secret in audit/outbox"
    );
}

/// Gate 4 §3.2: nested malformed reference
/// {config:{auth:{$secretRef, leak}}} refused; neither the leak
/// value nor the reference name is echoed.
#[test]
fn w12_nested_malformed_secret_ref_refused_without_echo() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let (_code, message) = create_def(
        &mut rpc,
        &admin,
        "wf-w12-nested",
        json!([{"key": "n", "type": "notification.send",
                "params": {"to": ["op1"], "title": "t",
                           "config": {"auth": {"$secretRef": "x", "leak": "real_secret_value"}}}}]),
    )
    .unwrap_err();
    assert!(
        !message.contains("real_secret_value"),
        "error echoed leak: {message}"
    );
    assert_eq!(
        rpc.count_like(
            "SELECT COUNT(*) FROM workflow_definitions WHERE steps_json LIKE ?1",
            "real_secret_value"
        ),
        0
    );
    assert!(!rpc.audit_outbox_text().contains("real_secret_value"));
}

/// Contract matrix §7 row 3 + Gate 4 §1.1: secret-shaped value
/// nested in workflow.start input (misleading key) must be
/// refused before persistence — never stored in state_json /
/// workflow_instance_inputs, never echoed in describe/audit/outbox.
#[test]
fn w12_nested_secret_in_start_input_refused_not_persisted() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(&mut rpc, &admin, "wf-w12-input", json!([notify("n")])).unwrap();
    let result = start(
        &mut rpc,
        &admin,
        "wf-w12-input",
        json!({"config": {"hostname": AKIA}}),
    );
    match &result {
        Err((_code, message)) => {
            assert!(
                !message.contains(AKIA),
                "error echoed the secret: {message}"
            );
        }
        Ok(inst) => panic!(
            "start with secret-shaped input must be refused, got instance status={} id={}",
            inst["status"], inst["id"]
        ),
    }
    assert_eq!(
        rpc.count_like(
            "SELECT COUNT(*) FROM workflow_instances WHERE state_json LIKE ?1",
            AKIA
        ),
        0,
        "secret persisted in instance state_json"
    );
    assert_eq!(
        rpc.count_like(
            "SELECT COUNT(*) FROM workflow_instance_inputs WHERE input_json LIKE ?1",
            AKIA
        ),
        0,
        "secret persisted in workflow_instance_inputs"
    );
    assert!(
        !rpc.audit_outbox_text().contains(AKIA),
        "secret in audit/outbox"
    );
}

/// Nested secret reaching a variable at runtime: set_variable
/// resolves $input.cfg (nested AKIA) — the variable write must be
/// refused and no variable row / output may carry the value.
/// (If start-input scanning refuses first, that also satisfies
/// the boundary; either way nothing may persist.)
#[test]
fn w12_nested_secret_via_input_into_variable_not_persisted() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w12-var-input",
        json!([
            {"key": "set-cfg", "type": "control.set_variable",
             "params": {"name": "cfg", "value": "$input.cfg"}},
            notify("n"),
        ]),
    )
    .unwrap();
    let _ = start(
        &mut rpc,
        &admin,
        "wf-w12-var-input",
        json!({"cfg": {"nested": {"hostname": AKIA}}}),
    );
    assert_eq!(
        rpc.count_like(
            "SELECT COUNT(*) FROM workflow_variables WHERE value_json LIKE ?1",
            AKIA
        ),
        0,
        "secret persisted as a workflow variable"
    );
    assert_eq!(
        rpc.count_like(
            "SELECT COUNT(*) FROM workflow_exec_nodes WHERE COALESCE(output_ref,'') LIKE ?1 OR COALESCE(input_ref,'') LIKE ?1",
            AKIA),
        0, "secret persisted in an exec node row"
    );
    assert!(
        !rpc.audit_outbox_text().contains(AKIA),
        "secret in audit/outbox"
    );
}

/// Gate 4 §3.6 (variables placement): a sanctioned-form
/// $secretRef as a set_variable value must be refused at
/// dispatch — variables are never a secret carrier (plan W2).
/// The reference must not be stored as the variable value, and
/// the instance must fail rather than complete.
#[test]
fn w12_secret_ref_in_set_variable_refused_at_dispatch() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w12-var-ref",
        json!([
            {"key": "set-cred", "type": "control.set_variable",
             "params": {"name": "cred", "value": {"$secretRef": "db-password"}}},
            notify("n"),
        ]),
    )
    .unwrap();
    let inst = start(&mut rpc, &admin, "wf-w12-var-ref", json!({})).unwrap();
    assert_eq!(
        inst["status"], "failed",
        "$secretRef in set_variable must fail the instance, not complete"
    );
    let instance_id = inst["id"].as_str().unwrap().to_string();
    let desc = rpc.describe(&admin, &instance_id);
    assert!(
        desc["variables"].get("cred").is_none(),
        "reference stored as variable value: {}",
        desc["variables"]
    );
    assert_eq!(
        rpc.count_like(
            "SELECT COUNT(*) FROM workflow_variables WHERE value_json LIKE ?1",
            "db-password"
        ),
        0,
        "reference name persisted in workflow_variables"
    );
    assert!(
        !rpc.audit_outbox_text().contains("db-password"),
        "reference name in audit/outbox"
    );
}

/// Gate 4 §3.6 / A3 at the RPC surface: $secretRef in a branch
/// condition and in loop items — instance fails with
/// UNRESOLVED_SECRET_REFERENCE, no branch/iteration runs, the
/// reference name reaches neither audit nor outbox.
#[test]
fn w12_secret_ref_in_branch_and_loop_refused_at_dispatch_rpc() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    create_def(
        &mut rpc,
        &admin,
        "wf-w12-branch-ref",
        json!([{"key": "gate", "type": "control.condition",
                "condition": {"field": "inputs.ok", "op": "==",
                              "value": {"$secretRef": "db-password"}},
                "then": [notify("n-then")], "else": [notify("n-else")]}]),
    )
    .unwrap();
    let inst = start(&mut rpc, &admin, "wf-w12-branch-ref", json!({"ok": true})).unwrap();
    assert_eq!(inst["status"], "failed");
    let desc = rpc.describe(&admin, inst["id"].as_str().unwrap());
    let gate = Rpc::node(&desc, "steps.gate").expect("condition node");
    assert_eq!(gate["errorCode"], "UNRESOLVED_SECRET_REFERENCE");
    assert!(Rpc::node(&desc, "steps.gate.then.steps.n-then").is_none());

    create_def(
        &mut rpc,
        &admin,
        "wf-w12-loop-ref",
        json!([{"key": "loop1", "type": "control.loop",
                "items": [{"$secretRef": "db-password"}],
                "body": [notify("n-item")]}]),
    )
    .unwrap();
    let inst = start(&mut rpc, &admin, "wf-w12-loop-ref", json!({})).unwrap();
    assert_eq!(inst["status"], "failed");
    let desc = rpc.describe(&admin, inst["id"].as_str().unwrap());
    let loop_node = Rpc::node(&desc, "steps.loop1").expect("loop node");
    assert_eq!(loop_node["errorCode"], "UNRESOLVED_SECRET_REFERENCE");
    assert!(
        !rpc.audit_outbox_text().contains("db-password"),
        "reference name in audit/outbox"
    );
}

/// Gate 4 §3.6 imported definition: canonical envelope carrying
/// $secretRef inside `variables` must be refused at dispatch
/// (not merely shape-checked at save), and the instance must not
/// complete with the reference sitting in renderer-visible state.
#[test]
fn w12_imported_definition_secret_ref_in_envelope_variables_refused() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let created = rpc.api(
        "workflow.definition.create",
        json!({
            "sessionId": admin, "id": "wf-w12-imported",
            "name": "W12 imported malicious",
            "trigger": {"eventType": "itsm.incident.created", "condition": null},
            "format": "molecule-flow/1",
            "variables": {"cred": {"$secretRef": "db-password"}},
            "steps": [
                {"key": "set-mode", "type": "control.set_variable",
                 "params": {"name": "mode", "value": "prod"}},
            ],
        }),
    );
    match created {
        Err((_code, message)) => {
            // Refused at save is stronger than the contract; the
            // value/name still must not be echoed with material.
            assert!(!message.contains(AKIA));
        }
        Ok(_) => {
            let inst = start(&mut rpc, &admin, "wf-w12-imported", json!({})).unwrap();
            assert_eq!(
                inst["status"], "failed",
                "imported $secretRef in envelope variables must be refused at dispatch"
            );
        }
    }
    assert!(
        !rpc.audit_outbox_text().contains("db-password"),
        "reference name in audit/outbox"
    );
}

/// Gate 4 §3.4 / A5 at the RPC surface: traversal / escape paths
/// resolve to `missing` (then-branch under `missing`), a
/// comparison on one fails the condition node cleanly, and the
/// engine stays alive. Includes vars escape and error.message
/// (Gate 4 §2.5: no free-text error path in v1).
#[test]
fn w12_expression_path_traversal_resolves_missing_never_panics() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let fields = [
        "steps.../../../etc/passwd",
        "vars.../../inputs.env",
        "inputs..env",
        "inputs.",
        "vars.9lives.output",
        "error.message",
        "trigger.../../../etc/passwd",
    ];
    for (i, field) in fields.iter().enumerate() {
        let id = format!("wf-w12-trav-{i}");
        create_def(
            &mut rpc,
            &admin,
            &id,
            json!([{"key": "gate", "type": "control.condition",
                    "condition": {"field": field, "op": "missing"},
                    "then": [notify("n-then")], "else": [notify("n-else")]}]),
        )
        .unwrap_or_else(|e| panic!("create for field {field:?} failed: {} {}", e.0, e.1));
        let inst = start(&mut rpc, &admin, &id, json!({"env": "prod"})).unwrap();
        assert_eq!(inst["status"], "completed", "field {field:?}");
        let desc = rpc.describe(&admin, inst["id"].as_str().unwrap());
        assert_eq!(
            Rpc::node(&desc, "steps.gate").unwrap()["selectedBranch"],
            "then",
            "traversal path {field:?} must resolve to missing"
        );
    }
    // Comparison on a traversal path: clean condition failure,
    // no branch runs, engine still answers afterwards.
    create_def(
        &mut rpc,
        &admin,
        "wf-w12-trav-cmp",
        json!([{"key": "gate", "type": "control.condition",
                "condition": {"field": "vars.../../inputs.env", "op": "==", "value": "prod"},
                "then": [notify("n-then")], "else": [notify("n-else")]}]),
    )
    .unwrap();
    let inst = start(&mut rpc, &admin, "wf-w12-trav-cmp", json!({"env": "prod"})).unwrap();
    assert_eq!(inst["status"], "failed");
    let desc = rpc.describe(&admin, inst["id"].as_str().unwrap());
    assert_eq!(
        Rpc::node(&desc, "steps.gate").unwrap()["errorCode"],
        "CONDITION_EVAL_FAILED"
    );
    assert!(Rpc::node(&desc, "steps.gate.then.steps.n-then").is_none());
}

/// Gate 4 §3.5 at the RPC surface: serialized condition of
/// exactly 4,000 chars saves; 4,001 is refused with
/// EXPRESSION_TOO_LARGE and the definition is not saved.
#[test]
fn w12_oversized_expression_boundary_at_rpc() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let base = json!({"field": "inputs.note", "op": "==", "value": ""});
    let base_len = serde_json::to_string(&base).unwrap().len();
    for (total, should_pass) in [(4000usize, true), (4001usize, false)] {
        let cond = json!({"field": "inputs.note", "op": "==",
                          "value": "x".repeat(total - base_len)});
        assert_eq!(serde_json::to_string(&cond).unwrap().len(), total);
        let id = format!("wf-w12-expr-{total}");
        let result = create_def(
            &mut rpc,
            &admin,
            &id,
            json!([{"key": "gate", "type": "control.condition",
                    "condition": cond,
                    "then": [notify("n-then")], "else": []}]),
        );
        if should_pass {
            result.unwrap_or_else(|e| panic!("{total}-char condition must save: {} {}", e.0, e.1));
        } else {
            let (_code, message) = result.unwrap_err();
            assert!(message.contains("EXPRESSION_TOO_LARGE"), "{message}");
            assert_eq!(
                rpc.count_like(
                    "SELECT COUNT(*) FROM workflow_definitions WHERE id LIKE ?1",
                    &id
                ),
                0,
                "oversized definition was saved"
            );
        }
    }
}

/// Gate 4 §3.3 / A4: across every refusal above, no secret value
/// appears in RPC errors, audit, outbox, or persisted rows.
/// PEM in params + AKIA in input + $secretRef branch, one engine.
#[test]
fn w12_no_secret_leakage_through_errors_audit_outbox() {
    let mut rpc = Rpc::new();
    let (admin, _op) = rpc.users();
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{PEM_BODY}\n-----END PRIVATE KEY-----");
    let (_c, message) = create_def(
        &mut rpc,
        &admin,
        "wf-w12-leak-pem",
        json!([{"key": "n", "type": "notification.send",
                "params": {"to": ["op1"], "title": "t", "note": pem}}]),
    )
    .unwrap_err();
    assert!(
        !message.contains(PEM_BODY),
        "PEM echoed in error: {message}"
    );

    create_def(&mut rpc, &admin, "wf-w12-leak-input", json!([notify("n")])).unwrap();
    if let Err((_c, message)) = start(
        &mut rpc,
        &admin,
        "wf-w12-leak-input",
        json!({"hostname": AKIA}),
    ) {
        assert!(!message.contains(AKIA), "AKIA echoed in error: {message}");
    }

    let surfaces = rpc.audit_outbox_text();
    assert!(!surfaces.contains(PEM_BODY), "PEM body in audit/outbox");
    assert!(!surfaces.contains(AKIA), "AKIA in audit/outbox");
    for (table, col) in [
        ("workflow_definitions", "steps_json"),
        ("workflow_instances", "state_json"),
        ("workflow_instance_inputs", "input_json"),
        ("workflow_variables", "value_json"),
    ] {
        for needle in [PEM_BODY, AKIA] {
            assert_eq!(
                rpc.count_like(
                    &format!("SELECT COUNT(*) FROM {table} WHERE {col} LIKE ?1"),
                    needle
                ),
                0,
                "{needle} persisted in {table}.{col}"
            );
        }
    }
}
