//! #83 T6 automation E2E: read-only scan deny shell/mutating,
//! typed vars, EE digest, frozen inventory, lab-simulated
//! ansible-local, AWX launch/poll fixture, unknown, REST.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};

struct E {
    child: Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    id: u64,
    dir: std::path::PathBuf,
    api: std::path::PathBuf,
}
impl E {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("mol-auto-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("data")).unwrap();
        let api = base.join("api.sock");
        let app = base.join("app.sock");
        let mut child = Command::new(env!("CARGO_BIN_EXE_molecule-engine"))
            .env("MOLECULE_DATA_DIR", base.join("data"))
            .env("MOLECULE_GIT_DIR", base.join("git"))
            .env("MOLECULE_API_HTTP_ENABLED", "1")
            .env("MOLECULE_API_RPC_SOCKET", &api)
            .env("MOLECULE_APP_RPC_SOCKET", &app)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        for _ in 0..100 {
            if api.exists() && app.exists() { break; }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        E { child, stdin, reader, id: 1, dir: base, api }
    }
    fn raw(&mut self, m: &str, p: Value) -> Value {
        self.id += 1;
        writeln!(self.stdin, "{}", json!({"jsonrpc":"2.0","id":self.id,"method":m,"params":p})).unwrap();
        self.stdin.flush().unwrap();
        let mut l = String::new();
        self.reader.read_line(&mut l).unwrap();
        serde_json::from_str(&l).unwrap()
    }
    fn ok(&mut self, m: &str, p: Value) -> Value {
        let r = self.raw(m, p);
        assert_eq!(r["result"]["ok"], true, "{m}: {r}");
        r["result"]["data"].clone()
    }
    fn err(&mut self, m: &str, p: Value) -> Value {
        let r = self.raw(m, p);
        assert_ne!(r["result"]["ok"], true, "{m} should fail: {r}");
        r
    }
    fn user(&mut self, admin: &str, name: &str, role: &str) -> String {
        self.ok("users.create", json!({"sessionId": admin, "username": name,
            "password": "correct-horse-battery", "displayName": name, "roles": [role]}));
        self.ok("auth.login", json!({"username": name, "password": "correct-horse-battery"}))
            ["sessionId"].as_str().unwrap().to_string()
    }
    fn http(&self, method: &str, path: &str, token: &str) -> Value {
        let mut s = UnixStream::connect(&self.api).unwrap();
        writeln!(s, "{}", json!({"jsonrpc":"2.0","id":1,"method":"api.http.request",
            "params":{"method":method,"path":path,"query":{},"body":{},"token":token,
                      "sourceIp":"127.0.0.1","requestId":"cfg-1"}})).unwrap();
        let mut r = BufReader::new(s);
        let mut l = String::new();
        r.read_line(&mut l).unwrap();
        serde_json::from_str::<Value>(&l).unwrap()["result"]["data"].clone()
    }
}
impl Drop for E {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}


// AWX-shaped fixture: launch -> job id, poll -> status sequence.
struct AwxFx { port: u16 }
impl AwxFx {
    fn new() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let polls = std::sync::Arc::new(std::sync::Mutex::new(
            std::collections::HashMap::<i64, i64>::new()));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut reader = BufReader::new(s.try_clone().unwrap());
                let mut req = String::new();
                let mut auth_ok = false;
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 { break; }
                    let low = line.to_lowercase();
                    if low.starts_with("authorization: bearer fixture-key") { auth_ok = true; }
                    if let Some(v) = low.strip_prefix("content-length:") {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                    req.push_str(&line);
                    if line == "\r\n" { break; }
                }
                if content_len > 0 {
                    let mut buf = vec![0u8; content_len];
                    use std::io::Read as _;
                    let _ = reader.read_exact(&mut buf);
                }
                let method = req.split_whitespace().next().unwrap_or("").to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let (code, body) = if !auth_ok {
                    (403, json!({"detail":"bad token"}))
                } else if path == "/api/v2/ping/" {
                    (200, json!({"version":"24.0"}))
                } else if method == "POST" && path == "/api/v2/job_templates/7/launch/" {
                    (201, json!({"id":42,"status":"pending"}))
                } else if method == "POST" && path == "/api/v2/job_templates/8/launch/" {
                    (201, json!({"id":43,"status":"pending"}))
                } else if method == "POST" && path == "/api/v2/job_templates/9/launch/" {
                    (201, json!({"id":44,"status":"pending"}))
                } else if method == "POST" && path.starts_with("/api/v2/job_templates/") {
                    (404, json!({"detail":"no template"}))
                } else if path == "/api/v2/jobs/42/" {
                    let mut m = polls.lock().unwrap();
                    let n = m.entry(42).or_insert(0); *n += 1;
                    (200, json!({"id":42,"status": if *n < 2 {"running"} else {"successful"}}))
                } else if path == "/api/v2/jobs/43/" {
                    (200, json!({"id":43,"status":"failed"}))
                } else if path == "/api/v2/jobs/44/" {
                    (200, json!({"id":44,"status":"running"}))
                } else {
                    (404, json!({"detail":"not found"}))
                };
                let text = body.to_string();
                let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                               text.len(), text);
            }
        });
        AwxFx { port }
    }
    fn base(&self) -> String { format!("http://127.0.0.1:{}", self.port) }
}

const GOOD: &str = "---\n- name: gather\n  hosts: all\n  gather_facts: false\n  vars:\n    local_note: hello\n  tasks:\n    - name: show ntp\n      ansible.builtin.debug:\n        msg: \"ntp {{ ntp_server }}\"\n    - name: facts\n      cisco.ios.ios_facts:\n        gather_subset: [default]\n    - name: check\n      ansible.builtin.assert:\n        that: [\"retries > 0\"]\n";
const BAD_SHELL: &str = "---\n- hosts: all\n  tasks:\n    - name: pwn\n      ansible.builtin.shell: echo hi\n";
const BAD_COPY: &str = "---\n- hosts: all\n  tasks:\n    - name: cfg\n      ansible.builtin.copy:\n        dest: /etc/x\n        content: y\n";
const BAD_LOOKUP: &str = "---\n- hosts: all\n  tasks:\n    - name: x\n      ansible.builtin.debug:\n        msg: \"{{ lookup('pipe', 'id') }}\"\n";

#[test]
fn automation_t6_e2e() {
    let fx = AwxFx::new();
    let mut e = E::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
        ["sessionId"].as_str().unwrap().to_string();
    let operator = e.user(&admin, "op1", "Network Engineer-Operator");
    let approver = e.user(&admin, "ap1", "Approver");
    let readonly = e.user(&admin, "ro1", "Read-Only");

    let site = e.ok("sot.site.create", json!({"sessionId":operator,"slug":"lab-1","name":"Lab 1","country":"IN"}));
    let site_id = site["id"].as_str().unwrap().to_string();
    let mk = |e: &mut E, name: &str| -> String {
        e.ok("sot.device.create", json!({"sessionId":operator,"siteId":site_id,"name":name,"role":"access"}))
            ["id"].as_str().unwrap().to_string()
    };
    let dev1 = mk(&mut e, "dev1");
    let dev2 = mk(&mut e, "dev2");

    e.ok("git.repo.create", json!({"sessionId":admin,"slug":"playbooks"}));
    let commit = e.ok("git.consumer.commit", json!({
        "sessionId":admin,"slug":"playbooks","branch":"main","message":"pb",
        "files":[{"path":"good.yml","content":GOOD},
                 {"path":"bad-shell.yml","content":BAD_SHELL},
                 {"path":"bad-copy.yml","content":BAD_COPY},
                 {"path":"bad-lookup.yml","content":BAD_LOOKUP}]}));
    let sha = commit["commit"].as_str().unwrap().to_string();
    let digest = format!("sha256:{}", "a".repeat(64));
    let schema = json!({"ntp_server":{"type":"string","required":true},
                        "retries":{"type":"integer"}});
    let vars = json!({"ntp_server":"10.9.8.7","retries":3});
    let plan_req = |path: &str, devices: Value| json!({
        "sessionId":operator,"name":format!("plan-{path}"),"driver":"ansible-local",
        "repo":"playbooks","commit":sha,"path":path,"eeDigest":digest,
        "varsSchema":schema,"vars":vars,"deviceIds":devices});

    // Status honest: read-only, simulated local, EE sandbox not wired.
    let st = e.ok("automation.status", json!({"sessionId":readonly}));
    assert_eq!(st["readOnly"], true);
    assert_eq!(st["eeSandboxWired"], false);
    assert_eq!(st["drivers"][0]["simulated"], true);
    assert_eq!(st["drivers"][1]["simulated"], false);
    assert_eq!(st["maxFailPercent"], 0);

    // Scan denials + EE digest + typed vars + readonly create.
    for bad in ["bad-shell.yml", "bad-copy.yml", "bad-lookup.yml"] {
        let r = e.err("automation.plan.create", plan_req(bad, json!([dev1])));
        assert!(r.to_string().contains("scan refused"), "{bad}: {r}");
    }
    let mut no_digest = plan_req("good.yml", json!([dev1]));
    no_digest.as_object_mut().unwrap().remove("eeDigest");
    e.err("automation.plan.create", no_digest);
    let mut bad_digest = plan_req("good.yml", json!([dev1]));
    bad_digest["eeDigest"] = json!("latest");
    e.err("automation.plan.create", bad_digest);
    let mut bad_type = plan_req("good.yml", json!([dev1]));
    bad_type["vars"] = json!({"ntp_server":"10.9.8.7","retries":"three"});
    e.err("automation.plan.create", bad_type);
    let mut missing = plan_req("good.yml", json!([dev1]));
    missing["vars"] = json!({"retries":3});
    e.err("automation.plan.create", missing);
    let mut unknown_var = plan_req("good.yml", json!([dev1]));
    unknown_var["vars"] = json!({"ntp_server":"10.9.8.7","surprise":1});
    e.err("automation.plan.create", unknown_var);
    let mut secret_var = plan_req("good.yml", json!([dev1]));
    secret_var["varsSchema"] = json!({"api_token":{"type":"string"}});
    secret_var["vars"] = json!({"api_token":"x"});
    e.err("automation.plan.create", secret_var);
    e.err("automation.plan.create", plan_req("good.yml", json!(["no-such-device"])));
    let mut ro_req = plan_req("good.yml", json!([dev1]));
    ro_req["sessionId"] = json!(readonly);
    e.err("automation.plan.create", ro_req);
    // branch instead of pinned commit refused
    let mut branch = plan_req("good.yml", json!([dev1]));
    branch["commit"] = json!("main");
    e.err("automation.plan.create", branch);

    // Good local plan (frozen inventory = dev1 only).
    let plan = e.ok("automation.plan.create", plan_req("good.yml", json!([dev1])));
    assert_eq!(plan["readOnly"], true);
    assert_eq!(plan["simulated"], true);
    assert_eq!(plan["modules"], json!(["assert","debug","ios_facts"]), "{plan}");
    assert_eq!(plan["sandboxPlan"]["wired"], false);
    let plan_id = plan["id"].as_str().unwrap().to_string();
    let plan_hash = plan["planHash"].as_str().unwrap().to_string();

    let run_cs = |e: &mut E, title: &str, driver: &str, targets: Value| -> Value {
        let cs = e.ok("spine.changeset.create", json!({"sessionId":operator,"title":title,
            "driver":driver,"maxFailPercent":0,"vars":{},"targets":targets}));
        let cs_id = cs["id"].as_str().unwrap().to_string();
        e.ok("spine.changeset.plan", json!({"sessionId":operator,"id":cs_id}));
        e.ok("spine.changeset.submit", json!({"sessionId":operator,"id":cs_id}));
        e.err("spine.changeset.approve", json!({"sessionId":operator,"id":cs_id}));
        e.ok("spine.changeset.approve", json!({"sessionId":approver,"id":cs_id}));
        e.ok("spine.run.start", json!({"sessionId":operator,"changesetId":cs_id,
            "idempotencyKey":format!("run-{title}")}))
    };
    let payload = |pid: &str, ph: &str| json!({"planId":pid,"planHash":ph});

    // max-fail > 0 refused at create.
    e.err("spine.changeset.create", json!({"sessionId":operator,"title":"bad-mf",
        "driver":"ansible-local","maxFailPercent":50,
        "targets":[{"deviceId":dev1,"payload":payload(&plan_id,&plan_hash)}]}));

    // Local run success: simulated, changed=0, artifact redacted.
    let run = run_cs(&mut e, "local-ok", "ansible-local",
        json!([{"deviceId":dev1,"payload":payload(&plan_id,&plan_hash)}]));
    assert_eq!(run["status"], "completed", "{run}");
    let ev = &run["targets"][0]["evidence"];
    assert_eq!(ev["simulated"], true);
    assert_eq!(ev["changed"], 0);
    assert_eq!(ev["readOnly"], true);
    assert!(ev["artifactRedacted"].as_str().unwrap().contains("ntp_server"), "{ev}");
    assert!(!ev.to_string().contains("10.9.8.7"), "var value leaked: {ev}");

    // Envelope tamper + non-frozen target refused.
    let run = run_cs(&mut e, "tamper", "ansible-local",
        json!([{"deviceId":dev1,"payload":payload(&plan_id,&"0".repeat(64))}]));
    assert_eq!(run["targets"][0]["errorCode"], "ENVELOPE_HASH_MISMATCH", "{run}");
    let run = run_cs(&mut e, "not-frozen", "ansible-local",
        json!([{"deviceId":dev2,"payload":payload(&plan_id,&plan_hash)}]));
    assert_eq!(run["targets"][0]["errorCode"], "INVENTORY_NOT_FROZEN", "{run}");

    // Unknown timeout + max-fail 0 abort + lease retained.
    let plan2 = e.ok("automation.plan.create", plan_req("good.yml", json!([dev1, dev2])));
    let (p2, h2) = (plan2["id"].as_str().unwrap().to_string(),
                    plan2["planHash"].as_str().unwrap().to_string());
    let mut unk = payload(&p2, &h2); unk["labFault"] = json!("timeout");
    let run = run_cs(&mut e, "unknown-abort", "ansible-local", json!([
        {"deviceId":dev1,"wave":1,"payload":unk},
        {"deviceId":dev2,"wave":1,"payload":payload(&p2,&h2)}]));
    assert_eq!(run["status"], "unknown", "{run}");
    let by_dev = |id: &str| run["targets"].as_array().unwrap().iter()
        .find(|x| x["deviceId"] == id).unwrap()["status"].clone();
    assert_eq!(by_dev(&dev1), "unknown");
    assert_eq!(by_dev(&dev2), "skipped", "maxfail0 abort: {run}");
    let leases = e.ok("spine.lease.list", json!({"sessionId":operator}));
    assert!(leases["items"].as_array().unwrap().iter().any(|l| l["deviceId"]==dev1),
        "unknown lease retained: {leases}");

    // Human reconcile releases the unknown lease.
    let unk_target = run["targets"].as_array().unwrap().iter()
        .find(|x| x["deviceId"] == dev1).unwrap()["targetId"].as_str().unwrap().to_string();
    e.ok("spine.run.reconcile", json!({"sessionId":operator,"runId":run["id"],
        "verdicts":{unk_target:"failed"}}));

    // AWX adapter + plans (launch/poll real HTTP to fixture).
    let secret = e.ok("aaa.secrets.create", json!({"sessionId":admin,"name":"awx-key",
        "kind":"api-key","reference":"adapters/awx","value":"fixture-key"}));
    let secret_id = secret["id"].as_str().unwrap().to_string();
    e.ok("adapter.create", json!({"sessionId":admin,"slug":"awx1","name":"AWX",
        "type":"awx","baseUrl":fx.base(),"vaultRef":secret_id,
        "authScheme":"bearer","allowPrivateNetwork":true}));
    let awx_plan = |e: &mut E, jt: i64, attempts: i64| -> (String, String) {
        let p = e.ok("automation.plan.create", json!({
            "sessionId":operator,"name":format!("awx-{jt}"),"driver":"awx-remote",
            "repo":"playbooks","commit":sha,"path":"good.yml","eeDigest":digest,
            "varsSchema":schema,"vars":vars,"deviceIds":[dev1],
            "adapterId":"awx1","jobTemplateId":jt,
            "pollAttempts":attempts,"pollIntervalMs":10}));
        assert_eq!(p["simulated"], false);
        (p["id"].as_str().unwrap().to_string(), p["planHash"].as_str().unwrap().to_string())
    };
    let (ap, ah) = awx_plan(&mut e, 7, 10);
    let run = run_cs(&mut e, "awx-ok", "awx-remote",
        json!([{"deviceId":dev1,"payload":payload(&ap,&ah)}]));
    assert_eq!(run["status"], "completed", "{run}");
    let ev = &run["targets"][0]["evidence"];
    assert_eq!(ev["simulated"], false);
    assert_eq!(ev["awxJobId"], 42);
    assert!(!ev.to_string().contains("10.9.8.7"), "var value leaked: {ev}");

    let (ap, ah) = awx_plan(&mut e, 8, 10);
    let run = run_cs(&mut e, "awx-failed", "awx-remote",
        json!([{"deviceId":dev1,"payload":payload(&ap,&ah)}]));
    assert_eq!(run["status"], "failed", "{run}");
    assert_eq!(run["targets"][0]["errorCode"], "AWX_JOB_FAILED");

    // Poll budget exhausted -> unknown, never success.
    let (ap, ah) = awx_plan(&mut e, 9, 2);
    let run = run_cs(&mut e, "awx-unknown", "awx-remote",
        json!([{"deviceId":dev2,"payload":payload(&ap,&ah)}]));
    // dev2 not in frozen inventory for this plan: use dev1 instead below
    assert_eq!(run["targets"][0]["errorCode"], "INVENTORY_NOT_FROZEN", "{run}");
    let run = run_cs(&mut e, "awx-unknown2", "awx-remote",
        json!([{"deviceId":dev1,"payload":payload(&ap,&ah)}]));
    assert_eq!(run["status"], "unknown", "{run}");
    assert_eq!(run["targets"][0]["errorCode"], "OUTCOME_UNKNOWN");
    assert_eq!(run["targets"][0]["evidence"]["awxJobId"], 44);

    let unk_target = run["targets"][0]["targetId"].as_str().unwrap().to_string();
    e.ok("spine.run.reconcile", json!({"sessionId":operator,"runId":run["id"],
        "verdicts":{unk_target:"failed"}}));

    // Launch refused (unknown template) -> failed, not unknown.
    let (ap, ah) = awx_plan(&mut e, 99, 5);
    let run = run_cs(&mut e, "awx-refused", "awx-remote",
        json!([{"deviceId":dev1,"payload":payload(&ap,&ah)}]));
    assert_eq!(run["targets"][0]["errorCode"], "AWX_LAUNCH_REFUSED", "{run}");

    // Records + driver list + REST automation:read.
    let recs = e.ok("automation.record.list", json!({"sessionId":readonly,"limit":50}));
    assert!(recs["items"].as_array().unwrap().len() >= 8, "{recs}");
    assert!(!recs.to_string().contains("10.9.8.7"), "records redacted");
    let drivers = e.ok("spine.driver.list", json!({"sessionId":readonly}));
    let names: Vec<&str> = drivers["items"].as_array().unwrap().iter()
        .map(|d| d["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"ansible-local") && names.contains(&"awx-remote"), "{drivers}");
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"api","enabled":true}));
    let tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"auto-read","scopes":["automation:read"]}));
    let token = tok["token"].as_str().unwrap().to_string();
    for path in ["/api/v1/automation/plans", "/api/v1/automation/records", "/api/v1/automation/status"] {
        let list = e.http("GET", path, &token);
        assert_eq!(list["status"], 200, "{path}: {list}");
    }
    e.err("api.token.create", json!({"sessionId":admin,"name":"auto-write","scopes":["automation:write"]}));
    e.err("api.token.create", json!({"sessionId":admin,"name":"auto-admin","scopes":["automation:admin"]}));
}
