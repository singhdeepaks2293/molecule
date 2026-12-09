//! Qapp #31 E2E over the real stdio RPC: versioned definitions,
//! publish immutability, frozen deny-by-default inventory
//! projection, sandboxed Python (incl. escape attempts: network,
//! host files, /proc, writes outside /tmp, env, fork/memory/CPU,
//! stdout flood), $secretRef refusal, propose-only validation,
//! permissions, and the workflow qapp.run action.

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
        Self::with_env(&[])
    }
    fn with_env(extra: &[(&str, &str)]) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("molecule-qapp-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_molecule-engine"));
        cmd.env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        Rpc { child, stdin, reader, next_id: 1, dir }
    }
    fn api(&mut self, method: &str, params: Value) -> Result<Value, (String, String)> {
        let id = self.next_id;
        self.next_id += 1;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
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
                result["error"]["message"].as_str().unwrap_or("?").to_string(),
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
            json!({"sessionId": admin, "username": name, "password": "correct-horse-battery", "displayName": name, "roles": [role]}),
        );
        let login = self.ok(
            "auth.login",
            json!({"username": name, "password": "correct-horse-battery"}),
        );
        login["sessionId"].as_str().unwrap().to_string()
    }
    fn create_qapp(&mut self, admin: &str, slug: &str, source: &str, extra: Value) -> Value {
        let mut params = json!({
            "sessionId": admin, "slug": slug, "name": slug, "source": source,
        });
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            params[k] = v;
        }
        self.ok("qapp.definition.create", params)
    }
    fn publish(&mut self, admin: &str, slug: &str) -> Value {
        self.ok("qapp.definition.publish", json!({"sessionId": admin, "id": slug}))
    }
    fn run(&mut self, session: &str, slug: &str, version: i64, input: Value) -> Value {
        self.ok(
            "qapp.run",
            json!({"sessionId": session, "id": slug, "version": version, "input": input}),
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

#[test]
fn qapp_crud_versioning_publish_immutability_and_run() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let def = rpc.create_qapp(
        &admin,
        "double-it",
        "def run(ctx, input):\n    return {'doubled': input['n'] * 2, 'asOf': ctx['asOf']}\n",
        json!({
            "inputSchema": {"type": "object", "required": ["n"], "properties": {"n": {"type": "integer"}}},
            "outputSchema": {"type": "object", "required": ["doubled"], "properties": {"doubled": {"type": "integer"}}},
        }),
    );
    assert_eq!(def["lifecycle"], "draft");
    assert_eq!(def["currentVersion"], 1);
    assert_eq!(def["versions"][0]["sourceSha256"].as_str().unwrap().len(), 64);

    // Draft test-run by owner works; input schema enforced.
    let run = rpc.run(&admin, "double-it", 1, json!({"n": 21}));
    assert_eq!(run["status"], "completed", "{run}");
    assert_eq!(run["output"]["doubled"], 42);
    assert_eq!(run["origin"], "rpc");
    let bad = rpc.run(&admin, "double-it", 1, json!({"n": "x"}));
    assert_eq!(bad["status"], "failed");
    assert_eq!(bad["errorCode"], "QAPP_INPUT_INVALID");

    // Duplicate slug conflicts.
    let (code, _) = rpc.err(
        "qapp.definition.create",
        json!({"sessionId": admin, "slug": "double-it", "name": "x", "source": "def run(ctx, input):\n    return {}\n"}),
    );
    assert_eq!(code, "CONFLICT");

    // Publish v1; republishing conflicts; editing mints draft v2
    // and leaves v1 byte-identical/runnable.
    let published = rpc.publish(&admin, "double-it");
    assert_eq!(published["lifecycle"], "published");
    assert!(published["versions"][0]["publishedAt"].is_string());
    let (code, _) = rpc.err(
        "qapp.definition.publish",
        json!({"sessionId": admin, "id": "double-it", "version": 1}),
    );
    assert_eq!(code, "CONFLICT");
    let edited = rpc.ok(
        "qapp.definition.update",
        json!({"sessionId": admin, "id": "double-it", "source": "def run(ctx, input):\n    return {'doubled': input['n'] * 3}\n"}),
    );
    assert_eq!(edited["lifecycle"], "draft");
    assert_eq!(edited["currentVersion"], 2);
    let v1 = rpc.run(&admin, "double-it", 1, json!({"n": 10}));
    assert_eq!(v1["output"]["doubled"], 20, "published v1 must be immutable");
    rpc.publish(&admin, "double-it");
    let v2 = rpc.run(&admin, "double-it", 2, json!({"n": 10}));
    assert_eq!(v2["output"]["doubled"], 30);

    // Deprecate (admin): lifecycle flips, pinned versions still run.
    let dep = rpc.ok("qapp.definition.deprecate", json!({"sessionId": admin, "id": "double-it"}));
    assert_eq!(dep["lifecycle"], "deprecated");
    let still = rpc.run(&admin, "double-it", 2, json!({"n": 1}));
    assert_eq!(still["status"], "completed");

    // Run history + audit-visible records.
    let runs = rpc.ok("qapp.run.list", json!({"sessionId": admin}));
    assert!(runs["total"].as_i64().unwrap() >= 5);
    let one = rpc.ok("qapp.run.get", json!({"sessionId": admin, "id": still["id"]}));
    assert_eq!(one["id"], still["id"]);
    let schema = rpc.ok("qapp.schema.describe", json!({"sessionId": admin}));
    assert!(schema["sandbox"].as_str().unwrap().contains("never runs unsandboxed"));
}

#[test]
fn qapp_permissions() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ro = rpc.user(&admin, "ro1", "Read-Only");
    rpc.create_qapp(&admin, "perm-check", "def run(ctx, input):\n    return {'ok': True}\n", json!({}));
    rpc.publish(&admin, "perm-check");
    // Operator: read + run, no author.
    assert_eq!(rpc.run(&op, "perm-check", 1, json!({}))["status"], "completed");
    let (code, _) = rpc.err(
        "qapp.definition.create",
        json!({"sessionId": op, "slug": "nope", "name": "x", "source": "def run(ctx, input):\n    return {}\n"}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Read-Only: read, no run.
    let list = rpc.ok("qapp.definition.list", json!({"sessionId": ro}));
    assert_eq!(list["total"], 1);
    let (code, _) = rpc.err(
        "qapp.run",
        json!({"sessionId": ro, "id": "perm-check", "version": 1, "input": {}}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Draft of another owner is not test-runnable by Operator.
    rpc.create_qapp(&admin, "draft-only", "def run(ctx, input):\n    return {'ok': True}\n", json!({}));
    let (code, _) = rpc.err(
        "qapp.run",
        json!({"sessionId": op, "id": "draft-only", "version": 1, "input": {}}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
}

#[test]
fn qapp_inventory_projection_deny_by_default() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let item = rpc.ok(
        "inventory.create",
        json!({"sessionId": admin, "kind": "device", "name": "leaf-01", "site": "pune-1",
               "declared": {"role": "leaf", "rack": "R7"}}),
    );
    let item_id = item["id"].as_str().unwrap().to_string();
    rpc.ok(
        "inventory.observe",
        json!({"sessionId": admin, "id": item_id, "observed": {"status": "up", "firmware": "17.9", "evil": "x"}}),
    );
    // Non-allowlisted fields refused at save.
    for field in ["declared_json", "observed.evil", "password", "observed", "declared."] {
        let (code, msg) = rpc.err(
            "qapp.definition.create",
            json!({"sessionId": admin, "slug": "bad-fields", "name": "x",
                   "source": "def run(ctx, input):\n    return {}\n",
                   "inventoryReads": [{"fields": [field]}]}),
        );
        assert_eq!(code, "VALIDATION_FAILED", "{field}: {msg}");
    }
    rpc.create_qapp(
        &admin,
        "inv-report",
        "def run(ctx, input):\n    return {'snapshot': input['inventory']}\n",
        json!({"inventoryReads": [{"kind": "device", "fields": ["id", "name", "site", "declared.role", "observed.status"], "limit": 10}]}),
    );
    rpc.publish(&admin, "inv-report");
    // Caller-supplied inventory is refused (engine builds it).
    let spoof = rpc.run(&admin, "inv-report", 1, json!({"inventory": {"reads": []}}));
    assert_eq!(spoof["errorCode"], "QAPP_INPUT_INVALID");
    let run = rpc.run(&admin, "inv-report", 1, json!({}));
    assert_eq!(run["status"], "completed", "{run}");
    let snap = &run["output"]["snapshot"];
    let items = snap["reads"][0]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let projected = &items[0];
    assert_eq!(projected["name"], "leaf-01");
    assert_eq!(projected["declared.role"], "leaf");
    assert_eq!(projected["observed.status"], "up");
    // Deny-by-default: nothing undeclared leaks.
    assert!(projected.get("declared.rack").is_none(), "{projected}");
    assert!(projected.get("observed.firmware").is_none(), "{projected}");
    assert!(projected.get("kind").is_none(), "{projected}");
    assert_eq!(snap["reads"][0]["truncated"], false);
    assert!(snap["asOf"].is_string());
    // Snapshot hash recorded on the run.
    assert_eq!(run["inventorySnapshotSha256"].as_str().unwrap().len(), 64);
}

#[test]
fn qapp_secret_ref_and_propose_only() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    rpc.create_qapp(&admin, "echo", "def run(ctx, input):\n    return {'seen': list(input.keys())}\n", json!({}));
    rpc.publish(&admin, "echo");
    let refused = rpc.run(&admin, "echo", 1, json!({"token": {"$secretRef": "prod-key"}}));
    assert_eq!(refused["status"], "failed");
    assert_eq!(refused["errorCode"], "QAPP_SECRET_REF_REFUSED");

    // Proposed change set: validated as data, nothing applied.
    rpc.create_qapp(
        &admin,
        "proposer",
        "def run(ctx, input):\n    return {'operations': input['ops']}\n",
        json!({"outputKind": "proposedChangeSet"}),
    );
    rpc.publish(&admin, "proposer");
    let good = rpc.run(
        &admin,
        "proposer",
        1,
        json!({"ops": [{"targetId": "abc", "field": "declared.role", "current": "leaf", "proposed": "spine", "reason": "topology change"}]}),
    );
    assert_eq!(good["status"], "completed", "{good}");
    for ops in [
        json!([{"field": "observed.status", "proposed": "down", "reason": "x"}]),
        json!([{"field": "declared.role", "proposed": "spine"}]),
        json!([{"field": "declared.role", "proposed": "spine", "reason": "x", "apply": true}]),
    ] {
        let bad = rpc.run(&admin, "proposer", 1, json!({"ops": ops}));
        assert_eq!(bad["errorCode"], "QAPP_OUTPUT_INVALID", "{bad}");
    }
    // Output schema violation + non-JSON output + runtime error.
    rpc.create_qapp(
        &admin,
        "bad-output",
        "def run(ctx, input):\n    return {'n': 'not-int'}\n",
        json!({"outputSchema": {"type": "object", "properties": {"n": {"type": "integer"}}}}),
    );
    rpc.publish(&admin, "bad-output");
    assert_eq!(rpc.run(&admin, "bad-output", 1, json!({}))["errorCode"], "QAPP_OUTPUT_INVALID");
    rpc.create_qapp(&admin, "boom", "def run(ctx, input):\n    raise RuntimeError('kaboom')\n", json!({}));
    rpc.publish(&admin, "boom");
    let boom = rpc.run(&admin, "boom", 1, json!({}));
    assert_eq!(boom["errorCode"], "QAPP_RUNTIME_ERROR");
    assert!(boom["errorMessage"].as_str().unwrap().contains("kaboom"));
}

#[test]
fn qapp_sandbox_escape_attempts() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    // Hostile probe: network, host files, /proc, writes, env.
    let probe = r#"
import os, socket
def run(ctx, input):
    out = {}
    try:
        s = socket.create_connection(("127.0.0.1", 7689), timeout=2)
        out["network"] = "CONNECTED"
        s.close()
    except Exception as e:
        out["network"] = type(e).__name__
    for path in ["/home", "/root", "/etc/passwd", "/proc/self/environ", "/proc/1/cmdline"]:
        try:
            with open(path, "rb") as f:
                data = f.read(64)
            out[path] = "read:" + data.decode("utf-8", "replace")[:40]
        except Exception as e:
            out[path] = type(e).__name__
    out["homeListing"] = os.listdir("/home")
    out["procListing"] = os.listdir("/proc")
    out["envKeys"] = sorted(os.environ.keys())
    out["cwd"] = os.getcwd()
    for path in ["/usr/qapp-escape", "/etc/qapp-escape", "/home/qapp-escape"]:
        try:
            with open(path, "w") as f:
                f.write("x")
            out["write:" + path] = "WROTE"
        except Exception as e:
            out["write:" + path] = type(e).__name__
    with open("/tmp/scratch.txt", "w") as f:
        f.write("ok")
    out["tmpWrite"] = open("/tmp/scratch.txt").read()
    return out
"#;
    rpc.create_qapp(&admin, "probe", probe, json!({}));
    rpc.publish(&admin, "probe");
    let run = rpc.run(&admin, "probe", 1, json!({}));
    assert_eq!(run["status"], "completed", "{run}");
    let out = &run["output"];
    assert_ne!(out["network"], "CONNECTED", "sandbox must have no network: {out}");
    assert_eq!(out["homeListing"], json!([]), "/home must be masked empty");
    assert_eq!(out["procListing"], json!([]), "/proc must be masked empty");
    assert!(!out["/etc/passwd"].as_str().unwrap().starts_with("read:root"), "{out}");
    assert!(!out["/proc/self/environ"].as_str().unwrap().starts_with("read:"), "{out}");
    let env_keys: Vec<&str> = out["envKeys"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    for k in &env_keys {
        assert!(
            matches!(*k, "PATH" | "HOME" | "TMPDIR" | "LANG" | "PYTHONNOUSERSITE" | "PYTHONDONTWRITEBYTECODE" | "LC_CTYPE"),
            "env not scrubbed: {k}"
        );
    }
    assert_eq!(out["cwd"], "/tmp");
    for path in ["/usr/qapp-escape", "/etc/qapp-escape", "/home/qapp-escape"] {
        assert_ne!(out[format!("write:{path}")], "WROTE", "{path} must not be writable");
    }
    assert_eq!(out["tmpWrite"], "ok");
}

#[test]
fn qapp_sandbox_resource_caps() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    // Timeout: busy loop killed at the version timeout.
    rpc.create_qapp(
        &admin,
        "spin",
        "def run(ctx, input):\n    while True:\n        pass\n",
        json!({"timeoutSeconds": 2}),
    );
    rpc.publish(&admin, "spin");
    let started = std::time::Instant::now();
    let run = rpc.run(&admin, "spin", 1, json!({}));
    assert_eq!(run["errorCode"], "QAPP_TIMEOUT", "{run}");
    assert!(started.elapsed().as_secs() < 20, "timeout kill took too long");
    // Stdout flood: output cap.
    rpc.create_qapp(
        &admin,
        "flood",
        "def run(ctx, input):\n    return {'blob': 'x' * (1024 * 1024)}\n",
        json!({}),
    );
    rpc.publish(&admin, "flood");
    assert_eq!(rpc.run(&admin, "flood", 1, json!({}))["errorCode"], "QAPP_OUTPUT_TOO_LARGE");
    // Memory blowup: rlimit AS contains it (runtime error, engine alive).
    rpc.create_qapp(
        &admin,
        "hog",
        "def run(ctx, input):\n    chunks = []\n    for i in range(200):\n        chunks.append(bytearray(16 * 1024 * 1024))\n    return {'chunks': len(chunks)}\n",
        json!({"timeoutSeconds": 20}),
    );
    rpc.publish(&admin, "hog");
    let hog = rpc.run(&admin, "hog", 1, json!({}));
    assert_eq!(hog["status"], "failed", "{hog}");
    // Engine still healthy afterwards.
    let ping = rpc.ok("app.ping", json!({}));
    assert_eq!(ping["status"], "ok");
}

#[test]
fn qapp_sandbox_unavailable_fails_closed() {
    // Interpreter outside /usr (would be masked) -> refuse, never
    // fall back to unsandboxed execution.
    let mut rpc = Rpc::with_env(&[("MOLECULE_QAPP_PYTHON", "/etc/hostname")]);
    let admin = rpc.admin();
    rpc.create_qapp(&admin, "never-runs", "def run(ctx, input):\n    return {'ran': True}\n", json!({}));
    rpc.publish(&admin, "never-runs");
    let run = rpc.run(&admin, "never-runs", 1, json!({}));
    assert_eq!(run["status"], "failed");
    assert_eq!(run["errorCode"], "QAPP_SANDBOX_UNAVAILABLE", "{run}");
}

#[test]
fn qapp_workflow_action() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    rpc.create_qapp(
        &admin,
        "wf-qapp",
        "def run(ctx, input):\n    return {'verdict': 'pass', 'n': input.get('n', 0)}\n",
        json!({}),
    );
    // Save-time: pinning an unpublished version is refused.
    let (code, msg) = rpc.err(
        "workflow.definition.create",
        json!({"sessionId": admin, "id": "wf-qapp-draft", "name": "draft pin",
               "trigger": {"eventType": "itsm.incident.created", "condition": null},
               "steps": [{"key": "q", "type": "qapp.run", "params": {"qappId": "wf-qapp", "version": 1, "input": {"n": 1}}}]}),
    );
    assert_eq!(code, "VALIDATION_FAILED", "{msg}");
    // $secretRef in qapp params refused at save.
    rpc.publish(&admin, "wf-qapp");
    let (code, _) = rpc.err(
        "workflow.definition.create",
        json!({"sessionId": admin, "id": "wf-qapp-secret", "name": "secret",
               "trigger": {"eventType": "itsm.incident.created", "condition": null},
               "steps": [{"key": "q", "type": "qapp.run", "params": {"qappId": "wf-qapp", "version": 1, "input": {"t": {"$secretRef": "k"}}}}]}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // NEVER actions refused.
    let (code, _) = rpc.err(
        "workflow.definition.create",
        json!({"sessionId": admin, "id": "wf-qapp-apply", "name": "apply",
               "trigger": {"eventType": "itsm.incident.created", "condition": null},
               "steps": [{"key": "q", "type": "qapp.apply", "params": {}}]}),
    );
    assert_eq!(code, "PERMISSION_DENIED");
    // Happy path: definition saves, manual start runs the Qapp.
    rpc.ok(
        "workflow.definition.create",
        json!({"sessionId": admin, "id": "wf-qapp-ok", "name": "qapp ok",
               "trigger": {"eventType": "itsm.incident.created", "condition": null},
               "steps": [{"key": "q", "type": "qapp.run", "params": {"qappId": "wf-qapp", "version": 1, "input": {"n": 7}}}]}),
    );
    let inst = rpc.ok(
        "workflow.start",
        json!({"sessionId": admin, "definitionId": "wf-qapp-ok", "input": {}}),
    );
    assert_eq!(inst["status"], "completed", "{inst}");
    // Run recorded with workflow origin.
    let runs = rpc.ok("qapp.run.list", json!({"sessionId": admin}));
    let wf_run = runs["items"].as_array().unwrap().iter()
        .find(|r| r["origin"] == "workflow")
        .expect("workflow-origin qapp run recorded");
    assert_eq!(wf_run["status"], "completed");
    assert_eq!(wf_run["output"]["n"], 7);
    assert_eq!(wf_run["workflowStepKey"], "q");
    // Catalogue v6: qapp.run present, simulation unsupported.
    let catalog = rpc.ok("workflow.catalog.get", json!({"sessionId": admin}));
    assert_eq!(catalog["catalogueVersion"], 7);
    let action = catalog["actions"].as_array().unwrap().iter()
        .find(|a| a["type"] == "qapp.run")
        .expect("qapp.run in catalogue");
    assert_eq!(action["simulation"]["supported"], false);
    assert!(action["simulation"]["note"].as_str().unwrap().contains("never executes"));
    assert!(catalog["neverList"].as_array().unwrap().iter().any(|n| n["type"] == "qapp.apply"));
}
