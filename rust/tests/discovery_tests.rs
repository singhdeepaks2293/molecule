//! #83 T8 discovery E2E: scope refusals, sign SoD, lab-simulated
//! facts, unknown/breaker, draft promotion SoD, REST.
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
        let base = std::env::temp_dir().join(format!("mol-wb-{}", std::process::id()));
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
fn discovery_t8_e2e() {
    let mut e = E::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
        ["sessionId"].as_str().unwrap().to_string();
    let operator = e.user(&admin, "op1", "Network Engineer-Operator");
    let operator2 = e.user(&admin, "op2", "Network Engineer-Operator");
    let readonly = e.user(&admin, "ro1", "Read-Only");
    let site = e.ok("sot.site.create", json!({"sessionId":operator,"slug":"lab-1","name":"Lab 1","country":"IN"}));
    let site_id = site["id"].as_str().unwrap().to_string();
    let secret = e.ok("aaa.secrets.create", json!({"sessionId":admin,"name":"disc-ssh",
        "kind":"password","reference":"discovery/ssh","value":"fixture-pass"}));
    let secret_id = secret["id"].as_str().unwrap().to_string();
    let st = e.ok("discovery.status", json!({"sessionId":readonly}));
    assert_eq!(st["maxAddresses"], 256);
    assert_eq!(st["maxAuthAttempts"], 2);
    assert_eq!(st["draftTtlDays"], 7);
    let pin = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let ssh = |ips: &[&str]| {
        let pins: serde_json::Map<String, Value> = ips.iter()
            .map(|ip| (ip.to_string(), json!(pin))).collect();
        json!([{"kind":"ssh","port":22,"hostKeyPins":pins}])
    };
    e.err("discovery.scope.create", json!({"sessionId":operator,"name":"x","siteId":site_id,
        "targets":["8.8.8.8"],"collectors":ssh(&["8.8.8.8"]),"credentialRefs":[secret_id]}));
    e.err("discovery.scope.create", json!({"sessionId":operator,"name":"x","siteId":site_id,
        "targets":["switch1.lab"],"collectors":ssh(&[]),"credentialRefs":[secret_id]}));
    e.err("discovery.scope.create", json!({"sessionId":operator,"name":"x","siteId":site_id,
        "targets":["10.0.0.0/23"],"collectors":ssh(&[]),"credentialRefs":[secret_id]}));
    e.err("discovery.scope.create", json!({"sessionId":operator,"name":"x","siteId":site_id,
        "targets":["10.0.0.5"],"collectors":json!([{"kind":"ssh","port":22,"hostKeyPins":{}}]),
        "credentialRefs":[secret_id]}));
    e.err("discovery.scope.create", json!({"sessionId":operator,"name":"x","siteId":site_id,
        "targets":["10.0.0.5"],"collectors":json!([{"kind":"snmpv3","port":161,
            "securityLevel":"authNoPriv","authProtocol":"sha256","privProtocol":"aes128","username":"u"}]),
        "credentialRefs":[secret_id]}));
    e.err("discovery.scope.create", json!({"sessionId":operator,"name":"x","siteId":site_id,
        "targets":["10.0.0.5"],"collectors":ssh(&["10.0.0.5"]),
        "credentialRefs":[secret_id,secret_id,secret_id]}));
    e.err("discovery.scope.create", json!({"sessionId":operator,"name":"x","siteId":site_id,
        "targets":["10.0.0.5"],"collectors":ssh(&["10.0.0.5"]),"credentialRefs":["hunter2"]}));
    e.err("discovery.scope.create", json!({"sessionId":readonly,"name":"x","siteId":site_id,
        "targets":["10.0.0.5"],"collectors":ssh(&["10.0.0.5"]),"credentialRefs":[secret_id]}));
    e.err("discovery.labTarget.upsert", json!({"sessionId":operator,"address":"10.0.0.5",
        "facts":{"hostname":"sw1"}}));
    e.ok("discovery.labTarget.upsert", json!({"sessionId":admin,"address":"10.0.0.5",
        "facts":{"hostname":"sw1","vendor":"Acme","model":"S1","serial":"SN1",
                 "osVersion":"1.2.3","interfaces":[
                    {"name":"eth0","mac":"aa:bb:cc:dd:ee:ff","mtu":1500,"enabled":true}]}}));
    e.err("discovery.labTarget.upsert", json!({"sessionId":admin,"address":"10.0.0.6",
        "facts":{"runningConfig":"hostname sw2"}}));
    e.ok("discovery.labTarget.upsert", json!({"sessionId":admin,"address":"10.0.0.6",
        "facts":{"hostname":"sw2"},"fault":"auth-failed"}));
    let scope = e.ok("discovery.scope.create", json!({"sessionId":operator,"name":"lab sweep",
        "siteId":site_id,"targets":["10.0.0.5","10.0.0.6","10.0.0.7"],
        "collectors":ssh(&["10.0.0.5","10.0.0.6","10.0.0.7"]),"credentialRefs":[secret_id]}));
    assert_eq!(scope["status"], "draft");
    assert_eq!(scope["scopeHash"].as_str().unwrap().len(), 64);
    e.err("discovery.run.create", json!({"sessionId":operator,"scopeId":scope["id"]}));
    e.err("discovery.scope.sign", json!({"sessionId":operator,"id":scope["id"],
        "scopeHash":scope["scopeHash"],"confirm":true}));
    e.err("discovery.scope.sign", json!({"sessionId":admin,"id":scope["id"],
        "scopeHash":"0".repeat(64),"confirm":true}));
    let signed = e.ok("discovery.scope.sign", json!({"sessionId":admin,"id":scope["id"],
        "scopeHash":scope["scopeHash"],"confirm":true}));
    assert_eq!(signed["status"], "signed");
    e.err("discovery.scope.sign", json!({"sessionId":admin,"id":scope["id"],
        "scopeHash":scope["scopeHash"],"confirm":true}));
    let run = e.ok("discovery.run.create", json!({"sessionId":operator,"scopeId":scope["id"]}));
    assert_eq!(run["status"], "partial", "{run}");
    assert_eq!(run["discovered"], 1);
    assert_eq!(run["failed"], 1);
    assert_eq!(run["unknown"], 1);
    assert_eq!(run["simulated"], true);
    let by_addr = |a: &str| run["targets"].as_array().unwrap().iter()
        .find(|t| t["address"] == a).unwrap().clone();
    assert_eq!(by_addr("10.0.0.5")["state"], "discovered");
    assert_eq!(by_addr("10.0.0.6")["authAttempts"], 2);
    assert_eq!(by_addr("10.0.0.7")["state"], "unknown");
    let drafts = e.ok("discovery.draft.list", json!({"sessionId":readonly,"status":"draft"}));
    assert_eq!(drafts["items"].as_array().unwrap().len(), 1);
    let draft = drafts["items"][0].clone();
    assert_eq!(draft["simulated"], true);
    assert_eq!(draft["facts"]["hostname"], "sw1");
    e.err("discovery.draft.promote", json!({"sessionId":operator,"id":draft["id"],"confirm":true}));
    let promoted = e.ok("discovery.draft.promote",
        json!({"sessionId":operator2,"id":draft["id"],"confirm":true}));
    assert_eq!(promoted["status"], "promoted");
    assert_eq!(promoted["device"]["status"], "draft");
    assert_eq!(promoted["device"]["name"], "sw1");
    assert_eq!(promoted["interfaces"].as_array().unwrap().len(), 1);
    e.err("discovery.draft.promote", json!({"sessionId":operator2,"id":draft["id"],"confirm":true}));
    let ips: Vec<String> = (10..16).map(|i| format!("10.0.1.{i}")).collect();
    let ip_refs: Vec<&str> = ips.iter().map(|x| x.as_str()).collect();
    let scope2 = e.ok("discovery.scope.create", json!({"sessionId":operator,"name":"breaker",
        "siteId":site_id,"targets":ips,"collectors":ssh(&ip_refs),"credentialRefs":[secret_id]}));
    e.ok("discovery.scope.sign", json!({"sessionId":admin,"id":scope2["id"],
        "scopeHash":scope2["scopeHash"],"confirm":true}));
    let run2 = e.ok("discovery.run.create", json!({"sessionId":operator,"scopeId":scope2["id"]}));
    assert_eq!(run2["breakerOpen"], true, "{run2}");
    assert_eq!(run2["unknown"], 6);
    assert!(run2["targets"].as_array().unwrap().iter()
        .any(|t| t["message"].as_str().unwrap().contains("circuit breaker")));
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"api","enabled":true}));
    let tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"disc-read","scopes":["discovery:read"]}));
    let token = tok["token"].as_str().unwrap().to_string();
    for path in ["/api/v1/discovery/scopes", "/api/v1/discovery/runs",
                 "/api/v1/discovery/drafts", "/api/v1/discovery/status"] {
        let list = e.http("GET", path, &token);
        assert_eq!(list["status"], 200, "{path}: {list}");
    }
    e.err("api.token.create", json!({"sessionId":admin,"name":"disc-write","scopes":["discovery:write"]}));
    e.err("api.token.create", json!({"sessionId":admin,"name":"disc-admin","scopes":["discovery:admin"]}));
}

#[test]
fn subnet_bulk_discovery_e2e() {
    let mut e = E::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
        ["sessionId"].as_str().unwrap().to_string();
    let viewer = e.user(&admin, "viewer1", "Approver");
    // Auth: viewer cannot scan/import; confirm required; public refused.
    e.err("discovery.subnet.scan", json!({"sessionId":viewer,"cidrs":["10.20.4.0/24"],"confirm":true}));
    e.err("discovery.subnet.scan", json!({"sessionId":admin,"cidrs":["10.20.4.0/24"]}));
    e.err("discovery.subnet.scan", json!({"sessionId":admin,"cidrs":["8.8.8.0/24"],"confirm":true}));
    e.err("discovery.subnet.scan", json!({"sessionId":admin,"cidrs":["169.254.169.0/24"],"confirm":true,"confirmPublic":true}));
    e.err("discovery.subnet.scan", json!({"sessionId":admin,"cidrs":["10.20.0.0/21"],"confirm":true}));
    // Scan localhost fixture port.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let scan = e.ok("discovery.subnet.scan", json!({"sessionId":admin,
        "cidrs":["127.0.0.1/32"],"ports":[port],"confirm":true}));
    assert_eq!(scan["found"], 1, "{scan}");
    assert_eq!(scan["results"][0]["openPorts"][0], port);
    // Bulk import 100 devices + shared credential profile, dedupe on re-import.
    let secret = e.ok("aaa.secrets.create", json!({"sessionId":admin,"name":"shared-device-cred",
        "kind":"device-credential","value":"fixture-only-value"}));
    let secret_id = secret["id"].as_str().unwrap().to_string();
    let site = e.ok("sot.site.create", json!({"sessionId":admin,"name":"HQ","slug":"hq"}));
    let site_id = site["id"].as_str().unwrap().to_string();
    let devices: Vec<Value> = (1..=100).map(|i| json!({"ip":format!("10.20.4.{i}"),
        "hostname":format!("sw{i}"),"vendor":"Cisco","openPorts":[22,443]})).collect();
    let imp = e.ok("discovery.subnet.import", json!({"sessionId":admin,"devices":devices,
        "siteId":site_id,"credentialSecretRef":secret_id,"credentialUsername":"netops","confirm":true}));
    assert_eq!(imp["ciCreated"], 100, "{imp}");
    assert_eq!(imp["endpointCreated"], 100);
    assert_eq!(imp["credentialCreated"], 100);
    assert_eq!(imp["sotCreated"], 100);
    let devices2: Vec<Value> = (1..=100).map(|i| json!({"ip":format!("10.20.4.{i}"),
        "hostname":format!("sw{i}"),"vendor":"Cisco","openPorts":[22]})).collect();
    let imp2 = e.ok("discovery.subnet.import", json!({"sessionId":admin,"devices":devices2,
        "siteId":site_id,"credentialSecretRef":secret_id,"credentialUsername":"netops","confirm":true}));
    assert_eq!(imp2["ciCreated"], 0, "{imp2}");
    assert_eq!(imp2["ciReused"], 100);
    assert_eq!(imp2["endpointCreated"], 0);
    assert_eq!(imp2["credentialCreated"], 0);
    assert_eq!(imp2["sotCreated"], 0);
    // CSV import.
    let csv = e.ok("discovery.csv.import", json!({"sessionId":admin,"confirm":true,
        "csv":"ip,hostname,vendor\n10.20.5.1,rtr1,Arista\n10.20.5.2,rtr2,Juniper\n"}));
    assert_eq!(csv["ciCreated"], 2, "{csv}");
    e.err("discovery.csv.import", json!({"sessionId":viewer,"confirm":true,"csv":"ip\n10.20.5.3\n"}));
}
