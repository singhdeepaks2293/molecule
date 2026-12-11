//! #83 T4 config E2E: protected var precedence, AND selector
//! frozen, git-pinned strict sandboxed Jinja render, artifact
//! hashes, drift clean/drifted/unknown, changeset proposal,
//! REST config:read only.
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
        let base = std::env::temp_dir().join(format!("mol-config-{}", std::process::id()));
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

#[test]
fn config_t4_e2e() {
    let mut e = E::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
        ["sessionId"].as_str().unwrap().to_string();
    let operator = e.user(&admin, "op1", "Network Engineer-Operator");
    let readonly = e.user(&admin, "ro1", "Read-Only");

    // SoT: two sites/countries, three devices, tags.
    let pune = e.ok("sot.site.create", json!({"sessionId":operator,"slug":"pune-1","name":"Pune 1","country":"IN"}));
    let pune_id = pune["id"].as_str().unwrap().to_string();
    let london = e.ok("sot.site.create", json!({"sessionId":operator,"slug":"lon-1","name":"London 1","country":"GB"}));
    let lon_id = london["id"].as_str().unwrap().to_string();
    let mk = |e: &mut E, site: &str, name: &str, role: &str| -> String {
        e.ok("sot.device.create", json!({"sessionId":operator,"siteId":site,"name":name,"role":role}))
            ["id"].as_str().unwrap().to_string()
    };
    let sw1 = mk(&mut e, &pune_id, "sw1", "access");
    let sw2 = mk(&mut e, &pune_id, "sw2", "core");
    let _sw3 = mk(&mut e, &lon_id, "sw3", "access");
    e.ok("sot.tag.create", json!({"sessionId":operator,"slug":"core","name":"Core"}));
    e.ok("sot.tag.assign", json!({"sessionId":operator,"entityType":"device","entityId":sw1,"slug":"core"}));
    e.ok("sot.tag.assign", json!({"sessionId":operator,"entityType":"device","entityId":sw2,"slug":"core"}));

    // Var sets: global protects ntp; country/site/role/device try
    // to override it (blocked), normal keys follow precedence.
    e.err("config.varSet.create", json!({"sessionId":readonly,"name":"g","scopeType":"global","vars":{}}));
    e.ok("config.varSet.create", json!({"sessionId":operator,"name":"global","scopeType":"global",
        "vars":{"ntp":"10.0.0.1","dns":"8.8.8.8","banner":"global"},"protectedKeys":["ntp"]}));
    e.err("config.varSet.create", json!({"sessionId":operator,"name":"g2","scopeType":"global","vars":{}}));
    e.ok("config.varSet.create", json!({"sessionId":operator,"name":"in","scopeType":"country","scopeKey":"IN",
        "vars":{"ntp":"10.9.9.9","banner":"india"}}));
    e.ok("config.varSet.create", json!({"sessionId":operator,"name":"pune","scopeType":"site","scopeKey":"pune-1",
        "vars":{"banner":"pune","dns":"1.1.1.1"}}));
    e.ok("config.varSet.create", json!({"sessionId":operator,"name":"access","scopeType":"role","scopeKey":"access",
        "vars":{"banner":"access-role"}}));
    e.ok("config.varSet.create", json!({"sessionId":operator,"name":"sw1","scopeType":"device","scopeKey":"sw1",
        "vars":{"banner":"sw1-banner","ntp":"10.8.8.8"}}));
    // Reserved + secret-looking vars refused.
    e.err("config.varSet.create", json!({"sessionId":operator,"name":"x","scopeType":"role","scopeKey":"core",
        "vars":{"device":"spoof"}}));
    e.err("config.varSet.create", json!({"sessionId":operator,"name":"x","scopeType":"role","scopeKey":"core",
        "vars":{"api_token":"abc123abc123"}}));

    // Git-pinned template.
    e.ok("git.repo.create", json!({"sessionId":admin,"slug":"templates"}));
    let commit = e.ok("git.consumer.commit", json!({
        "sessionId":admin,"slug":"templates","branch":"main","message":"tpl v1",
        "files":[
            {"path":"base.j2","content":"hostname {{ device.name }}\nsite {{ site.slug }} {{ site.country }}\nntp {{ ntp }}\ndns {{ dns }}\nbanner {{ banner }}\n"},
            {"path":"bad.j2","content":"value {{ missing_var }}\n"},
            {"path":"evil.j2","content":"{% include '/etc/passwd' %}\n"}
        ]}));
    let sha = commit["commit"].as_str().unwrap().to_string();

    // Branch name is not a pin; empty selector refused.
    e.err("config.render.create", json!({"sessionId":operator,"name":"r","repo":"templates",
        "commit":"main","path":"base.j2","selector":{"countries":["IN"]}}));
    e.err("config.render.create", json!({"sessionId":operator,"name":"r","repo":"templates",
        "commit":sha,"path":"base.j2","selector":{}}));
    // Strict undefined + sandbox include fail whole render.
    let bad = e.err("config.render.create", json!({"sessionId":operator,"name":"r","repo":"templates",
        "commit":sha,"path":"bad.j2","selector":{"countries":["IN"]}}));
    assert!(bad.to_string().contains("missing_var"), "{bad}");
    e.err("config.render.create", json!({"sessionId":operator,"name":"r","repo":"templates",
        "commit":sha,"path":"evil.j2","selector":{"countries":["IN"]}}));
    assert_eq!(e.ok("config.render.list", json!({"sessionId":readonly}))["items"].as_array().unwrap().len(), 0);

    // AND selector: IN + access + tag core => only sw1.
    let render = e.ok("config.render.create", json!({"sessionId":operator,"name":"base-in-access",
        "repo":"templates","commit":sha,"path":"base.j2",
        "selector":{"countries":["IN"],"roles":["access"],"tagsAll":["core"]}}));
    assert_eq!(render["frozenDeviceIds"], json!([sw1]), "{render}");
    let art = &render["artifacts"][0];
    let content = art["content"].as_str().unwrap();
    assert!(content.contains("hostname sw1"), "{content}");
    assert!(content.contains("ntp 10.0.0.1"), "protected global ntp wins: {content}");
    assert!(content.contains("dns 1.1.1.1"), "site dns: {content}");
    assert!(content.contains("banner sw1-banner"), "device banner: {content}");
    assert_eq!(art["provenance"]["ntp"]["scope"], "global");
    assert_eq!(art["provenance"]["ntp"]["protected"], true);
    assert!(art["provenance"]["ntp"]["blockedOverrides"].as_array().unwrap().len() >= 2);
    assert_eq!(art["artifactHash"].as_str().unwrap().len(), 64);
    let render_id = render["id"].as_str().unwrap().to_string();

    // Frozen: changing vars/SoT does not mutate the artifact.
    let sets = e.ok("config.varSet.list", json!({"sessionId":operator}));
    let global_id = sets["items"].as_array().unwrap().iter()
        .find(|v| v["scopeType"] == "global").unwrap()["id"].as_str().unwrap().to_string();
    e.ok("config.varSet.update", json!({"sessionId":operator,"id":global_id,"name":"global",
        "scopeType":"global","vars":{"ntp":"10.0.0.2","dns":"8.8.8.8","banner":"global"},
        "protectedKeys":["ntp"],"expectedVersion":1}));
    let again = e.ok("config.render.get", json!({"sessionId":readonly,"id":render_id}));
    assert!(again["artifacts"][0]["content"].as_str().unwrap().contains("ntp 10.0.0.1"));

    // Drift: clean / drifted / unknown in one report (render both IN).
    let render2 = e.ok("config.render.create", json!({"sessionId":operator,"name":"base-in",
        "repo":"templates","commit":sha,"path":"base.j2","selector":{"countries":["IN"]}}));
    let render2_id = render2["id"].as_str().unwrap().to_string();
    let arts = render2["artifacts"].as_array().unwrap();
    assert_eq!(arts.len(), 2);
    let by_id = |id: &str| arts.iter().find(|a| a["deviceId"] == id).unwrap()["content"].as_str().unwrap().to_string();
    let drift = e.ok("config.drift.create", json!({"sessionId":operator,"renderId":render2_id,
        "observed":{sw1.clone(): by_id(&sw1),
                    sw2.clone(): by_id(&sw2).replace("banner pune", "banner hacked")}}));
    assert_eq!(drift["status"], "drifted", "{drift}");
    let items = drift["items"].as_array().unwrap();
    assert_eq!(items.iter().find(|i| i["deviceId"] == sw1).unwrap()["status"], "clean");
    let d2 = items.iter().find(|i| i["deviceId"] == sw2).unwrap();
    assert_eq!(d2["status"], "drifted");
    assert!(d2["diff"].as_str().unwrap().contains("- banner pune"), "{d2}");
    assert!(d2["diff"].as_str().unwrap().contains("+ banner hacked"), "{d2}");
    let drift_id = drift["id"].as_str().unwrap().to_string();

    // No observed input => unknown, never clean.
    let unknown = e.ok("config.drift.create", json!({"sessionId":operator,"renderId":render2_id,"observed":{}}));
    assert_eq!(unknown["status"], "unknown");

    // Proposal: governed spine changeset, once only.
    let proposed = e.ok("config.propose", json!({"sessionId":operator,"driftId":drift_id}));
    let cs_id = proposed["changesetId"].as_str().unwrap().to_string();
    let cs = e.ok("spine.changeset.get", json!({"sessionId":operator,"id":cs_id}));
    assert_eq!(cs["status"], "draft");
    assert_eq!(cs["targets"].as_array().unwrap().len(), 1, "only drifted sw2: {cs}");
    assert_eq!(cs["targets"][0]["deviceId"], sw2);
    e.err("config.propose", json!({"sessionId":operator,"driftId":drift_id}));

    // REST: config:read token lists renders; write scope ungrantable.
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"api","enabled":true}));
    let tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"cfg-read","scopes":["config:read"]}));
    let token = tok["token"].as_str().unwrap().to_string();
    let list = e.http("GET", "/api/v1/config/renders", &token);
    assert_eq!(list["status"], 200, "{list}");
    assert!(list["body"]["items"].as_array().unwrap().len() >= 2);
    e.err("api.token.create", json!({"sessionId":admin,"name":"cfg-write","scopes":["config:write"]}));
}
