//! #86 phase 1 transports E2E: defaults off, kill switch, frozen
//! mode, gated real/shadow, unavailable transports, REST.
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
        let base = std::env::temp_dir().join(format!("mol-tr-{}", std::process::id()));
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
fn transport_phase1_e2e() {
    let mut e = E::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
        ["sessionId"].as_str().unwrap().to_string();
    let operator = e.user(&admin, "op1", "Network Engineer-Operator");
    let readonly = e.user(&admin, "ro1", "Read-Only");
    let site = e.ok("sot.site.create", json!({"sessionId":operator,"slug":"lab-1","name":"Lab 1","country":"IN"}));
    let site_id = site["id"].as_str().unwrap().to_string();
    let secret = e.ok("aaa.secrets.create", json!({"sessionId":admin,"name":"disc-ssh",
        "kind":"password","reference":"discovery/ssh","value":"fixture-pass"}));
    let secret_id = secret["id"].as_str().unwrap().to_string();

    // Defaults: simulated, kill switch off, every flag off.
    let st = e.ok("transport.status", json!({"sessionId":readonly}));
    assert_eq!(st["settings"]["defaultMode"], "simulated", "{st}");
    assert_eq!(st["settings"]["killSwitch"], false);
    for k in ["sshDiscovery","snmpv3Discovery","relayConfigApply","netboxWriteback"] {
        assert_eq!(st["settings"]["enabled"][k], false, "{k} must default off");
    }
    let avail = |k: &str| st["transports"].as_array().unwrap().iter()
        .find(|t| t["key"] == k).unwrap()["available"].clone();
    assert_eq!(avail("sshDiscovery"), true);
    assert_eq!(avail("snmpv3Discovery"), true);
    assert_eq!(avail("relayConfigApply"), true);
    assert_eq!(avail("netboxWriteback"), true);

    // Settings are admin + confirm; unavailable transports refuse enable.
    e.err("transport.settings.set", json!({"sessionId":operator,"confirm":true,
        "enabled":{"sshDiscovery":true}}));
    e.err("transport.settings.set", json!({"sessionId":admin,
        "enabled":{"sshDiscovery":true}}));
    e.ok("transport.settings.set", json!({"sessionId":admin,"confirm":true,
        "enabled":{"snmpv3Discovery":true,"relayConfigApply":true,
                   "netboxWriteback":true}}));
    e.ok("transport.settings.set", json!({"sessionId":admin,"confirm":true,
        "enabled":{"snmpv3Discovery":false,"relayConfigApply":false,
                   "netboxWriteback":false}}));
    e.err("transport.settings.set", json!({"sessionId":admin,"confirm":true,
        "defaultMode":"yolo"}));

    let pin = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let ssh = json!([{"kind":"ssh","port":22,"username":"netops",
        "hostKeyPins":{"10.0.0.5":pin}}]);
    e.ok("discovery.labTarget.upsert", json!({"sessionId":admin,"address":"10.0.0.5",
        "facts":{"hostname":"sw1"}}));

    // Frozen mode: global default shadow at create, then global
    // back to simulated — signed scope/run stay shadow, and with
    // the ssh flag off the run makes no connection and does NOT
    // fall back to lab facts.
    e.ok("transport.settings.set", json!({"sessionId":admin,"confirm":true,
        "defaultMode":"shadow","reason":"phase1 test"}));
    let scope = e.ok("discovery.scope.create", json!({"sessionId":operator,"name":"shadow sweep",
        "siteId":site_id,"targets":["10.0.0.5"],"collectors":ssh,
        "credentialRefs":[secret_id]}));
    assert_eq!(scope["transportMode"], "shadow", "{scope}");
    e.ok("discovery.scope.sign", json!({"sessionId":admin,"id":scope["id"],
        "scopeHash":scope["scopeHash"],"confirm":true}));
    e.ok("transport.settings.set", json!({"sessionId":admin,"confirm":true,
        "defaultMode":"simulated"}));
    let run = e.ok("discovery.run.create", json!({"sessionId":operator,"scopeId":scope["id"]}));
    assert_eq!(run["transportMode"], "shadow", "{run}");
    assert_eq!(run["discovered"], 0);
    assert_eq!(run["unknown"], 1);
    assert_eq!(run["simulated"], false);
    assert!(run["targets"][0]["message"].as_str().unwrap().contains("disabled"),
        "{run}");

    // Enable ssh but engage kill switch: still gated, no connection.
    e.ok("transport.settings.set", json!({"sessionId":admin,"confirm":true,
        "enabled":{"sshDiscovery":true},"killSwitch":true}));
    let run = e.ok("discovery.run.create", json!({"sessionId":operator,"scopeId":scope["id"]}));
    assert!(run["targets"][0]["message"].as_str().unwrap().contains("kill switch"), "{run}");
    assert_eq!(run["discovered"], 0);

    // Kill switch released, flag on: scope_create auto-bound the
    // vault ref to discovery:<scopeId>, so credential resolves
    // and a real connection is attempted (unreachable target =
    // unknown, never vault-credential/no-packets).
    e.ok("transport.settings.set", json!({"sessionId":admin,"confirm":true,
        "killSwitch":false}));
    let run = e.ok("discovery.run.create", json!({"sessionId":operator,"scopeId":scope["id"]}));
    assert_eq!(run["unknown"], 1, "{run}");
    assert!(!run["targets"][0]["message"].as_str().unwrap().contains("vault credential"),
        "{run}");

    // SNMPv3-only real scope, flag on: real authPriv attempt to
    // unreachable target = unknown/timeout, never facts.
    let snmp_scope = e.ok("discovery.scope.create", json!({"sessionId":operator,
        "name":"snmp real","siteId":site_id,"targets":["10.0.0.5"],
        "transportMode":"real",
        "collectors":json!([{"kind":"snmpv3","port":161,"securityLevel":"authPriv",
            "authProtocol":"sha256","privProtocol":"aes128","username":"u"}]),
        "credentialRefs":[secret_id]}));
    assert_eq!(snmp_scope["transportMode"], "real");
    e.ok("discovery.scope.sign", json!({"sessionId":admin,"id":snmp_scope["id"],
        "scopeHash":snmp_scope["scopeHash"],"confirm":true}));
    e.ok("transport.settings.set", json!({"sessionId":admin,"confirm":true,
        "enabled":{"snmpv3Discovery":true}}));
    let run = e.ok("discovery.run.create", json!({"sessionId":operator,"scopeId":snmp_scope["id"]}));
    assert_eq!(run["transportMode"], "real");
    assert_eq!(run["unknown"], 1, "{run}");
    assert!(!run["targets"][0]["message"].as_str().unwrap().contains("vault credential"), "{run}");
    assert!(!run["targets"][0]["message"].as_str().unwrap().contains("disabled"), "{run}");

    // Bad mode refused at scope create.
    e.err("discovery.scope.create", json!({"sessionId":operator,"name":"x",
        "siteId":site_id,"targets":["10.0.0.5"],"transportMode":"yolo",
        "collectors":ssh,"credentialRefs":[secret_id]}));

    // Simulated default still lab-simulated (T8 unchanged).
    let sim_scope = e.ok("discovery.scope.create", json!({"sessionId":operator,
        "name":"sim","siteId":site_id,"targets":["10.0.0.5"],
        "collectors":ssh,"credentialRefs":[secret_id]}));
    assert_eq!(sim_scope["transportMode"], "simulated");
    e.ok("discovery.scope.sign", json!({"sessionId":admin,"id":sim_scope["id"],
        "scopeHash":sim_scope["scopeHash"],"confirm":true}));
    let run = e.ok("discovery.run.create", json!({"sessionId":operator,"scopeId":sim_scope["id"]}));
    assert_eq!(run["discovered"], 1, "{run}");
    assert_eq!(run["simulated"], true);

    // Changes ledger + REST read-only.
    let changes = e.ok("transport.changes.list", json!({"sessionId":readonly,"limit":50}));
    assert!(changes["items"].as_array().unwrap().len() >= 4, "{changes}");
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"api","enabled":true}));
    let tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"tr-read",
        "scopes":["transport:read"]}));
    let token = tok["token"].as_str().unwrap().to_string();
    for path in ["/api/v1/transport/status", "/api/v1/transport/changes"] {
        let list = e.http("GET", path, &token);
        assert_eq!(list["status"], 200, "{path}: {list}");
    }
    e.err("api.token.create", json!({"sessionId":admin,"name":"tr-admin",
        "scopes":["transport:admin"]}));
}
