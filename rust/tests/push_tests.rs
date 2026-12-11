//! #83 T5 config-push E2E: EOS apply+dryrun, IOS degraded ack,
//! FortiOS refuse, envelope verify, backup hash, postcheck,
//! unknown lease, max-fail 0 abort, kill switch, REST push:read.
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
        let base = std::env::temp_dir().join(format!("mol-push-{}", std::process::id()));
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

fn sha256(s: &str) -> String {
    use std::fmt::Write as _;
    // tiny sha256 via engine-independent known vectors is overkill;
    // use external sha256sum
    let mut c = std::process::Command::new("sha256sum")
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped())
        .spawn().unwrap();
    c.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    let out = c.wait_with_output().unwrap();
    let _ = write!(&mut String::new(), "");
    String::from_utf8(out.stdout).unwrap().split_whitespace().next().unwrap().to_string()
}

#[test]
fn push_t5_e2e() {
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
    let eos1 = mk(&mut e, "eos1");
    let eos2 = mk(&mut e, "eos2");
    let ios1 = mk(&mut e, "ios1");
    let forti1 = mk(&mut e, "forti1");

    e.ok("config.varSet.create", json!({"sessionId":operator,"name":"global","scopeType":"global",
        "vars":{"ntp":"10.0.0.1"}}));
    e.ok("git.repo.create", json!({"sessionId":admin,"slug":"templates"}));
    let commit = e.ok("git.consumer.commit", json!({
        "sessionId":admin,"slug":"templates","branch":"main","message":"tpl",
        "files":[{"path":"base.j2","content":"hostname {{ device.name }}\nntp {{ ntp }}\n"}]}));
    let sha = commit["commit"].as_str().unwrap().to_string();
    let render = e.ok("config.render.create", json!({"sessionId":operator,"name":"lab",
        "repo":"templates","commit":sha,"path":"base.j2",
        "selector":{"countries":["IN"]}}));
    let render_id = render["id"].as_str().unwrap().to_string();
    let art_hash = |id: &str| render["artifacts"].as_array().unwrap().iter()
        .find(|a| a["deviceId"] == id).unwrap()["artifactHash"].as_str().unwrap().to_string();
    let art_content = |id: &str| render["artifacts"].as_array().unwrap().iter()
        .find(|a| a["deviceId"] == id).unwrap()["content"].as_str().unwrap().to_string();

    // Status honest: simulated only, relay apply unavailable.
    let st = e.ok("push.status", json!({"sessionId":readonly}));
    assert_eq!(st["killSwitchEngaged"], false);
    assert_eq!(st["simulated"], true);
    assert_eq!(st["relayApplyAvailable"], false);
    assert_eq!(st["maxFailPercent"], 0);

    // Seed lab devices (operator write; readonly refused).
    e.err("push.labDevice.upsert", json!({"sessionId":readonly,"deviceId":eos1,"platform":"eos","runningConfig":"hostname old\n"}));
    let seed = |e: &mut E, id: &str, platform: &str, running: &str| {
        e.ok("push.labDevice.upsert", json!({"sessionId":operator,"deviceId":id,
            "platform":platform,"runningConfig":running}))
    };
    seed(&mut e, &eos1, "eos", "hostname old\nntp 9.9.9.9\n");
    seed(&mut e, &eos2, "eos", "hostname old2\n");
    seed(&mut e, &ios1, "ios", "hostname oldios\n");
    seed(&mut e, &forti1, "fortios", "config system global\nend\n");
    let lab = e.ok("push.labDevice.list", json!({"sessionId":readonly}));
    assert_eq!(lab["items"].as_array().unwrap().len(), 4);
    assert!(lab.to_string().find("hostname old").is_none(), "raw running never listed: {lab}");

    let payload = |id: &str, platform: &str| json!({"platform":platform,
        "configRenderId":render_id,"artifactHash":art_hash(id),"transport":"lab-simulated"});
    let run_cs = |e: &mut E, title: &str, mode: &str, targets: Value| -> Value {
        let cs = e.ok("spine.changeset.create", json!({"sessionId":operator,"title":title,
            "driver":"config-push","maxFailPercent":0,"vars":{"mode":mode},"targets":targets}));
        let cs_id = cs["id"].as_str().unwrap().to_string();
        e.ok("spine.changeset.plan", json!({"sessionId":operator,"id":cs_id}));
        e.ok("spine.changeset.submit", json!({"sessionId":operator,"id":cs_id}));
        e.err("spine.changeset.approve", json!({"sessionId":operator,"id":cs_id}));
        e.ok("spine.changeset.approve", json!({"sessionId":approver,"id":cs_id}));
        e.ok("spine.run.start", json!({"sessionId":operator,"changesetId":cs_id,
            "idempotencyKey":format!("run-{title}")}))
    };

    // max-fail >0 refused at create; bad transport refused.
    e.err("spine.changeset.create", json!({"sessionId":operator,"title":"bad-mf",
        "driver":"config-push","maxFailPercent":50,
        "targets":[{"deviceId":eos1,"payload":payload(&eos1,"eos")}]}));
    let mut bad_t = payload(&eos1, "eos"); bad_t["transport"] = json!("ssh-real");
    e.err("spine.changeset.create", json!({"sessionId":operator,"title":"bad-t",
        "driver":"config-push","targets":[{"deviceId":eos1,"payload":bad_t}]}));

    // Dry-run EOS: succeeds, mutates nothing, backup hash recorded.
    let run = run_cs(&mut e, "eos-dryrun", "dryrun",
        json!([{"deviceId":eos1,"payload":payload(&eos1,"eos")}]));
    assert_eq!(run["status"], "completed", "{run}");
    let ev = &run["targets"][0]["evidence"];
    assert_eq!(ev["postcheck"], "not-run-dryrun");
    assert_eq!(ev["backupHash"], sha256("hostname old\nntp 9.9.9.9\n"));
    assert_eq!(ev["simulated"], true);
    let lab1 = e.ok("push.labDevice.list", json!({"sessionId":readonly}));
    let h1 = lab1["items"].as_array().unwrap().iter().find(|i| i["deviceId"]==eos1).unwrap();
    assert_eq!(h1["runningHash"], sha256("hostname old\nntp 9.9.9.9\n"), "dryrun mutated!");

    // Apply EOS: postcheck passed, running == artifact.
    let run = run_cs(&mut e, "eos-apply", "apply",
        json!([{"deviceId":eos1,"payload":payload(&eos1,"eos")}]));
    assert_eq!(run["status"], "completed", "{run}");
    assert_eq!(run["targets"][0]["evidence"]["postcheck"], "passed");
    let lab2 = e.ok("push.labDevice.list", json!({"sessionId":readonly}));
    let h1 = lab2["items"].as_array().unwrap().iter().find(|i| i["deviceId"]==eos1).unwrap();
    assert_eq!(h1["runningHash"], sha256(&art_content(&eos1)));

    // Envelope tamper: wrong hash fails, no mutation.
    let mut tampered = payload(&eos2, "eos");
    tampered["artifactHash"] = json!("0".repeat(64));
    let run = run_cs(&mut e, "tamper", "apply",
        json!([{"deviceId":eos2,"payload":tampered}]));
    assert_eq!(run["status"], "failed", "{run}");
    assert_eq!(run["targets"][0]["errorCode"], "ENVELOPE_HASH_MISMATCH");

    // IOS degraded: no ack refused; ack applies degraded explicit.
    let run = run_cs(&mut e, "ios-noack", "apply",
        json!([{"deviceId":ios1,"payload":payload(&ios1,"ios")}]));
    assert_eq!(run["targets"][0]["errorCode"], "DEGRADED_ACK_REQUIRED", "{run}");
    let mut ios_p = payload(&ios1, "ios"); ios_p["acknowledgeDegraded"] = json!(true);
    let run = run_cs(&mut e, "ios-ack", "apply",
        json!([{"deviceId":ios1,"payload":ios_p}]));
    assert_eq!(run["status"], "completed", "{run}");
    assert_eq!(run["targets"][0]["evidence"]["degraded"], true);
    assert!(run["targets"][0]["message"].as_str().unwrap().contains("degraded"));

    // FortiOS refused.
    let run = run_cs(&mut e, "forti", "apply",
        json!([{"deviceId":forti1,"payload":payload(&forti1,"fortios")}]));
    assert_eq!(run["status"], "failed");
    assert_eq!(run["targets"][0]["errorCode"], "PLATFORM_UNSUPPORTED");

    // Unknown timeout-after-apply + max-fail 0: second target skipped, lease retained.
    let mut unk = payload(&eos2, "eos"); unk["labFault"] = json!("timeout-after-apply");
    let run = run_cs(&mut e, "unknown-abort", "apply", json!([
        {"deviceId":eos2,"wave":1,"payload":unk},
        {"deviceId":eos1,"wave":1,"payload":payload(&eos1,"eos")}]));
    assert_eq!(run["status"], "unknown", "{run}");
    let by_dev = |id: &str| run["targets"].as_array().unwrap().iter()
        .find(|x| x["deviceId"] == id).unwrap()["status"].clone();
    assert_eq!(by_dev(&eos2), "unknown", "{run}");
    assert_eq!(by_dev(&eos1), "skipped", "maxfail0 abort: {run}");
    let leases = e.ok("spine.lease.list", json!({"sessionId":operator}));
    assert!(leases["items"].as_array().unwrap().iter().any(|l| l["deviceId"]==eos2),
        "unknown lease retained: {leases}");

    // Kill switch: admin only, blocks run start, changeset stays approved.
    e.err("push.killSwitch.set", json!({"sessionId":operator,"engaged":true}));
    e.ok("push.killSwitch.set", json!({"sessionId":admin,"engaged":true,"reason":"drill"}));
    assert_eq!(e.ok("push.status", json!({"sessionId":readonly}))["killSwitchEngaged"], true);
    let cs = e.ok("spine.changeset.create", json!({"sessionId":operator,"title":"ks",
        "driver":"config-push","vars":{"mode":"apply"},
        "targets":[{"deviceId":eos1,"payload":payload(&eos1,"eos")}]}));
    let cs_id = cs["id"].as_str().unwrap().to_string();
    e.ok("spine.changeset.plan", json!({"sessionId":operator,"id":cs_id}));
    e.ok("spine.changeset.submit", json!({"sessionId":operator,"id":cs_id}));
    e.ok("spine.changeset.approve", json!({"sessionId":approver,"id":cs_id}));
    let blocked = e.err("spine.run.start", json!({"sessionId":operator,"changesetId":cs_id,
        "idempotencyKey":"run-ks"}));
    assert!(blocked.to_string().contains("KILL_SWITCH"), "{blocked}");
    assert_eq!(e.ok("spine.changeset.get", json!({"sessionId":operator,"id":cs_id}))["status"], "approved");
    e.ok("push.killSwitch.set", json!({"sessionId":admin,"engaged":false}));

    // Records + REST push:read; write scope ungrantable.
    let recs = e.ok("push.record.list", json!({"sessionId":readonly,"limit":50}));
    assert!(recs["items"].as_array().unwrap().len() >= 7, "{recs}");
    assert!(recs.to_string().find("hostname old").is_none(), "records hash-only");
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"api","enabled":true}));
    let tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"push-read","scopes":["push:read"]}));
    let token = tok["token"].as_str().unwrap().to_string();
    let list = e.http("GET", "/api/v1/push/records", &token);
    assert_eq!(list["status"], 200, "{list}");
    assert!(list["body"]["items"].as_array().unwrap().len() >= 7);
    e.err("api.token.create", json!({"sessionId":admin,"name":"push-write","scopes":["push:write"]}));
    e.err("api.token.create", json!({"sessionId":admin,"name":"push-admin","scopes":["push:admin"]}));
}
