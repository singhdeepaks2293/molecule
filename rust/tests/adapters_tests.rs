//! #83 T2 spine E2E gates: manifest/approval binding, self-approval
//! refused, stale baseline, serial waves + max-fail, leases/fencing,
//! write-ahead journal, unknown + reconcile, idempotency, REST scopes.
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
        let base = std::env::temp_dir().join(format!("mol-adapters-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("data")).unwrap();
        let api = base.join("api.sock");
        let app = base.join("app.sock");
        let mut child = Command::new(env!("CARGO_BIN_EXE_molecule-engine"))
            .env("MOLECULE_DATA_DIR", base.join("data"))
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
    fn http(&self, method: &str, path: &str, token: &str, body: Value,
            query: Value, if_match: Option<&str>, idem: Option<&str>) -> Value {
        let mut s = UnixStream::connect(&self.api).unwrap();
        writeln!(s, "{}", json!({"jsonrpc":"2.0","id":1,"method":"api.http.request",
            "params":{"method":method,"path":path,"query":query,"body":body,"token":token,
                      "sourceIp":"127.0.0.1","requestId":"sot-1","ifMatch":if_match,
                      "idempotencyKey":idem}})).unwrap();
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



// Local NetBox-shaped fixture server (real HTTP on loopback).
struct Fixture { port: u16, version: std::sync::Arc<std::sync::Mutex<i64>>,
    posts: std::sync::Arc<std::sync::Mutex<Vec<String>>> }
impl Fixture {
    fn new() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let version = std::sync::Arc::new(std::sync::Mutex::new(1i64));
        let v = version.clone();
        let posts = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let posts2 = posts.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut reader = BufReader::new(s.try_clone().unwrap());
                let mut req = String::new();
                let mut auth_ok = false;
                let mut api_key_ok = false;
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 { break; }
                    if line.to_lowercase().starts_with("authorization: token fixture-key") {
                        auth_ok = true;
                    }
                    if line.to_lowercase().starts_with("x-api-key: fixture-key") {
                        api_key_ok = true;
                    }
                    if line.to_lowercase().starts_with("content-length:") {
                        content_len = line.split(':').nth(1)
                            .and_then(|x| x.trim().parse().ok()).unwrap_or(0);
                    }
                    req.push_str(&line);
                    if line == "\r\n" { break; }
                }
                let method = req.split_whitespace().next().unwrap_or("GET").to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let mut body_bytes = vec![0u8; content_len];
                if content_len > 0 {
                    use std::io::Read as _;
                    let _ = reader.read_exact(&mut body_bytes);
                }
                let req_body = String::from_utf8_lossy(&body_bytes).to_string();
                if method == "POST" {
                    posts2.lock().unwrap().push(format!("{path} {req_body}"));
                }
                let ver = *v.lock().unwrap();
                let (code, body) = if path == "/health" {
                    (200, json!({"status":"ok","adapter":{"registry_id":"nautobot","instance_id":"fx"},"model_version":"0.1.0"}))
                } else if path.starts_with("/entities/") {
                    // #99 netsot canonical fixture; ver==3 => partial
                    let comp = if ver == 3 { "partial" } else { "complete" };
                    let items = if path.starts_with("/entities/site") {
                        json!([{"external_id":"s1","name":"Mumbai","slug":"mumbai","status":"active"}])
                    } else if path.starts_with("/entities/vlan") {
                        json!([{"external_id":"v1","vid":20,"name":"voice","status":"active",
                            "site":{"entity_type":"site","external_id":"s1","natural_key":"mumbai"}}])
                    } else if path.starts_with("/entities/device") {
                        json!([{"external_id":"d1","name":"sw2","serial":"SN2","status":"active",
                            "site":{"entity_type":"site","external_id":"s1","natural_key":"mumbai"},
                            "role":{"entity_type":"role","natural_key":"core"},"custom_fields":{"owner":"netops"}}])
                    } else if path.starts_with("/entities/interface") {
                        json!([{"external_id":"i1","name":"Gi2","type":"1000base-t","enabled":true,"mtu":1500,
                            "device":{"entity_type":"device","external_id":"d1","natural_key":"sw2"},
                            "vlan":{"entity_type":"vlan","external_id":"v1","natural_key":"voice"}}])
                    } else if path.starts_with("/entities/prefix") {
                        json!([{"external_id":"p1","prefix":"10.20.0.0/24","status":"active",
                            "site":{"entity_type":"site","external_id":"s1","natural_key":"mumbai"}}])
                    } else if path.starts_with("/entities/ipaddress") {
                        json!([{"external_id":"ip1","address":"10.20.0.1/24","status":"active","dns_name":"sw2.example",
                            "assigned_interface":{"entity_type":"interface","external_id":"i1","natural_key":"Gi2"}}])
                    } else { json!([]) };
                    (200, json!({"items":items,"completeness":comp,"total_count":1}))
                } else if path == "/healthz" {
                    (200, json!({"status":"ok","version":"0.1.0"}))
                } else if path.starts_with("/v1/instances/pdi-servicenow/") {
                    if !api_key_ok {
                        (401, json!({"detail":"missing or invalid X-API-Key"}))
                    } else if method == "POST" {
                        (200, json!({"record":null,"records":[],"dry_run":false}))
                    } else if path.contains("/incident") {
                        (200, json!({"records":[
                            {"external_id":"inc1","number":"INC0010003","title":"Link down",
                             "status":"new","priority":2,"impact":2,"urgency":2,
                             "assignee":{"display":"netops"},"custom_fields":{"site":"pune"}}],
                            "meta":{"instance":"pdi-servicenow"}}))
                    } else if path.contains("/change") {
                        if ver == 4 {
                            // #101: implement-window changes + 203
                            // fillers so sync must paginate (205 > 200).
                            let offset: usize = path.split("offset=").nth(1)
                                .and_then(|x| x.split('&').next())
                                .and_then(|x| x.parse().ok()).unwrap_or(0);
                            let mut recs = vec![
                                json!({"external_id":"chg1","number":"CHG0030004","title":"VLAN add",
                                    "status":"implement","stage":"implement","change_type":"normal",
                                    "planned_start":"2020-01-01T00:00:00Z",
                                    "planned_end":"2999-01-01T00:00:00Z"}),
                                json!({"external_id":"chg2","number":"CHG0030005","title":"VLAN add 2",
                                    "status":"implement","stage":"implement","change_type":"normal",
                                    "planned_start":"2020-01-01T00:00:00Z",
                                    "planned_end":"2999-01-01T00:00:00Z"}),
                            ];
                            for i in 0..203 {
                                recs.push(json!({"external_id":format!("fill{i}"),
                                    "number":format!("CHG1{i:05}"),"title":"filler",
                                    "status":"new","change_type":"normal"}));
                            }
                            let page: Vec<Value> = recs.into_iter()
                                .skip(offset).take(200).collect();
                            (200, json!({"records": page}))
                        } else {
                            (200, json!({"records":[
                                {"external_id":"chg1","number":"CHG0030004","title":"VLAN add",
                                 "status":"new","change_type":"normal","risk":"low",
                                 "approval_state":"requested"}]}))
                        }
                    } else if path.contains("/approval") {
                        (200, json!({"records":[
                            {"external_id":"ap1","number":"APR1","title":"Approve CHG0030004",
                             "status":"requested","stage":"authorize",
                             "subject_external_id":"chg1","subject_entity":"change"}]}))
                    } else { (404, json!({"detail":"unknown entity"})) }
                } else if !auth_ok {
                    (403, json!({"detail": "bad token"}))
                } else if path.starts_with("/api/status/") {
                    (200, json!({"netbox-version": "4.0"}))
                } else if path.starts_with("/api/ipam/vrfs/") {
                    (200, json!({"count":1,"next":null,"results":[
                        {"id":1,"name":"prod","rd":"65000:1","description":""}]}))
                } else if path.starts_with("/api/dcim/sites/") {
                    (200, json!({"count":1,"next":null,"results":[
                        {"id":1,"name":if ver==1 {"Pune"} else {"Pune HQ"},"slug":"pune",
                         "status":{"value":"active"},"region":{"name":"MH"},"description":""}]}))
                } else if path.starts_with("/api/ipam/vlans/") {
                    (200, json!({"count":1,"next":null,"results":[
                        {"id":1,"vid":10,"name":"users","site":{"id":1},
                         "status":{"value":"active"},"description":""}]}))
                } else if path.starts_with("/api/dcim/devices/") {
                    if path.contains("offset=1") {
                        (200, json!({"count":1,"next":null,"results":[]}))
                    } else {
                        (200, json!({"count":1,
                            "next":format!("http://127.0.0.1:{port}/api/dcim/devices/?limit=200&offset=1"),
                            "results":[{"id":1,"name":"sw1","site":{"id":1},
                                "role":{"name":if ver==1 {"access"} else {"core"}},
                                "device_type":{"model":"C9300","manufacturer":{"name":"Cisco"}},
                                "serial":"SN1","status":{"value":"active"},
                                "primary_ip4":{"address":"10.0.0.1/24"},"description":""}]}))
                    }
                } else if path.starts_with("/api/dcim/interfaces/") {
                    (200, json!({"count":1,"next":null,"results":[
                        {"id":1,"name":"Gi1","device":{"id":1},"type":{"value":"1000base-t"},
                         "enabled":true,"mtu":1500,"mac_address":"aa:bb:cc:dd:ee:ff",
                         "untagged_vlan":{"id":1},"description":""}]}))
                } else if path.starts_with("/api/ipam/prefixes/") {
                    (200, json!({"count":1,"next":null,"results":[
                        {"id":1,"prefix":"10.0.0.0/24","vrf":{"id":1},"site":{"id":1},
                         "vlan":{"id":1},"role":{"name":"lan"},
                         "status":{"value":"active"},"description":""}]}))
                } else if path.starts_with("/api/ipam/ip-addresses/") {
                    if ver == 1 {
                        (200, json!({"count":1,"next":null,"results":[
                            {"id":1,"address":"10.0.0.1/24","vrf":{"id":1},
                             "assigned_object":{"id":1,"device":{"id":1}},
                             "dns_name":"sw1.example","status":{"value":"active"},"description":""}]}))
                    } else {
                        (200, json!({"count":0,"next":null,"results":[]}))
                    }
                } else {
                    (404, json!({"detail": "not found"}))
                };
                let text = body.to_string();
                let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                               text.len(), text);
            }
        });
        Fixture { port, version, posts }
    }
    fn base(&self) -> String { format!("http://127.0.0.1:{}", self.port) }
}

fn hmac_sha256_hex(key: &str, body: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key.as_bytes()));
    } else {
        block[..key.len()].copy_from_slice(key.as_bytes());
    }
    let ipad: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
    let opad: Vec<u8> = block.iter().map(|b| b ^ 0x5c).collect();
    let mut inner = Sha256::new();
    inner.update(&ipad);
    inner.update(body.as_bytes());
    let mut outer = Sha256::new();
    outer.update(&opad);
    outer.update(inner.finalize());
    outer.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

#[test]
fn adapters_t3_e2e() {
    let fx = Fixture::new();
    let mut e = E::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
        ["sessionId"].as_str().unwrap().to_string();
    let op = e.user(&admin, "op1", "Network Engineer-Operator");
    let ro = e.user(&admin, "ro1", "Read-Only");
    let secret = e.ok("aaa.secrets.create", json!({"sessionId":admin,"name":"netbox-key",
        "kind":"api-key","reference":"adapters/netbox","value":"fixture-key"}));
    let secret_id = secret["id"].as_str().unwrap().to_string();

    let types = e.ok("adapter.type.list", json!({"sessionId":ro}));
    assert_eq!(types["items"].as_array().unwrap().len(), 10);
    // SSRF + plaintext + admin-flag gates
    e.err("adapter.create", json!({"sessionId":admin,"slug":"nb","name":"NetBox","type":"netbox",
        "baseUrl":fx.base(),"vaultRef":secret_id}));
    e.err("adapter.create", json!({"sessionId":op,"slug":"nb","name":"NetBox","type":"netbox",
        "baseUrl":fx.base(),"vaultRef":secret_id,"allowPrivateNetwork":true}));
    e.err("adapter.create", json!({"sessionId":admin,"slug":"meta","name":"Meta","type":"custom",
        "baseUrl":"http://169.254.169.254","authScheme":"none",
        "allowPrivateNetwork":true,"allowInsecureHttp":true}));
    e.err("adapter.create", json!({"sessionId":admin,"slug":"plain","name":"Plain","type":"netbox",
        "baseUrl":"http://192.168.1.18:50034","vaultRef":secret_id,"allowPrivateNetwork":true}));
    // plaintext credential field + missing vault ref refused
    e.err("adapter.create", json!({"sessionId":admin,"slug":"nb","name":"NetBox","type":"netbox",
        "baseUrl":fx.base(),"password":"fixture-key","allowPrivateNetwork":true}));
    e.err("adapter.create", json!({"sessionId":admin,"slug":"nb","name":"NetBox","type":"netbox",
        "baseUrl":fx.base(),"vaultRef":"nope","allowPrivateNetwork":true}));
    let nb = e.ok("adapter.create", json!({"sessionId":admin,"slug":"nb","name":"NetBox",
        "type":"netbox","baseUrl":fx.base(),"vaultRef":secret_id,"allowPrivateNetwork":true}));
    assert_eq!(nb["healthStatus"], "unknown");
    assert_eq!(nb["vaultRef"], secret_id);
    let nb_id = nb["id"].as_str().unwrap().to_string();
    let health = e.ok("adapter.health.check", json!({"sessionId":op,"id":nb_id}));
    assert_eq!(health["healthStatus"], "healthy", "{health}");
    e.err("adapter.health.check", json!({"sessionId":ro,"id":nb_id}));

    // custom = health only
    e.err("adapter.create", json!({"sessionId":admin,"slug":"c1","name":"C","type":"custom",
        "baseUrl":fx.base(),"authScheme":"none","healthPath":"/health",
        "allowPrivateNetwork":true,"method":"POST"}));
    let custom = e.ok("adapter.create", json!({"sessionId":admin,"slug":"c1","name":"C",
        "type":"custom","baseUrl":fx.base(),"authScheme":"none","healthPath":"/health",
        "allowPrivateNetwork":true}));
    let ch = e.ok("adapter.health.check",
                  json!({"sessionId":op,"id":custom["id"]}));
    assert_eq!(ch["healthStatus"], "healthy");
    e.err("adapter.sync", json!({"sessionId":op,"id":custom["id"]}));

    // NetBox read sync v1: draft import + bindings + sidecar
    let run = e.ok("adapter.sync", json!({"sessionId":op,"id":nb_id}));
    assert_eq!(run["status"], "completed", "{run}");
    assert_eq!(run["counts"]["createdDraft"], 7, "{run}");
    assert_eq!(run["counts"]["missing"], 0);
    let devices = e.ok("sot.device.list", json!({"sessionId":op}));
    let dev = &devices["items"][0];
    assert_eq!(dev["name"], "sw1");
    assert_eq!(dev["status"], "draft");
    assert_eq!(dev["role"], "access");
    let dev_id = dev["id"].as_str().unwrap().to_string();
    let bindings = e.ok("adapter.binding.list", json!({"sessionId":ro,"adapterId":nb_id}));
    assert_eq!(bindings["items"].as_array().unwrap().len(), 7);
    assert!(bindings["items"].as_array().unwrap().iter().all(|b| b["state"] == "active"));
    let observed = e.ok("sot.observed.list",
                        json!({"sessionId":op,"entityType":"device","entityId":dev_id,"field":"role"}));
    assert!(observed["items"].as_array().unwrap().iter()
        .any(|o| o["source"] == "external" && o["value"] == "access"), "{observed}");

    // Activate site+device, then external drift + missing IP
    let sites = e.ok("sot.site.list", json!({"sessionId":op}));
    let site = &sites["items"][0];
    e.ok("sot.site.update", json!({"sessionId":op,"id":site["id"],
        "expectedVersion":site["version"],"status":"active"}));
    e.ok("sot.device.update", json!({"sessionId":op,"id":dev_id,
        "expectedVersion":dev["version"],"status":"active"}));
    *fx.version.lock().unwrap() = 2;
    let run2 = e.ok("adapter.sync", json!({"sessionId":op,"id":nb_id}));
    assert_eq!(run2["status"], "completed", "{run2}");
    assert_eq!(run2["counts"]["missing"], 1, "{run2}");
    assert!(run2["counts"]["conflicts"].as_i64().unwrap() >= 2, "{run2}");
    // desired NOT overwritten by sync
    let dev2 = e.ok("sot.device.get", json!({"sessionId":op,"id":dev_id}));
    assert_eq!(dev2["role"], "access");
    let conflicts = e.ok("adapter.conflict.list",
                         json!({"sessionId":op,"adapterId":nb_id,"status":"open"}));
    let items = conflicts["items"].as_array().unwrap();
    let role_c = items.iter().find(|c| c["field"] == "role").unwrap();
    assert_eq!(role_c["desired"], "access");
    assert_eq!(role_c["external"], "core");
    let name_c = items.iter().find(|c| c["field"] == "name"
        && c["entityType"] == "site").unwrap();
    // accept role, keep site name
    e.ok("adapter.conflict.resolve",
         json!({"sessionId":op,"id":role_c["id"],"resolution":"accept"}));
    e.ok("adapter.conflict.resolve",
         json!({"sessionId":op,"id":name_c["id"],"resolution":"keep"}));
    let dev3 = e.ok("sot.device.get", json!({"sessionId":op,"id":dev_id}));
    assert_eq!(dev3["role"], "core");
    let site2 = e.ok("sot.site.get", json!({"sessionId":op,"id":site["id"]}));
    assert_eq!(site2["name"], "Pune");
    let bindings2 = e.ok("adapter.binding.list", json!({"sessionId":ro,"adapterId":nb_id}));
    assert!(bindings2["items"].as_array().unwrap().iter()
        .any(|b| b["entityType"] == "ip" && b["state"] == "missing"));

    // #99 netsot sync: canonical normalize into SoT, provenance, partial abort
    let ns = e.ok("adapter.create", json!({"sessionId":admin,"slug":"ns1","name":"netsot Nautobot",
        "type":"netsot","baseUrl":fx.base(),"authScheme":"none","allowPrivateNetwork":true}));
    let ns_id = ns["id"].as_str().unwrap().to_string();
    let nrun = e.ok("adapter.sync", json!({"sessionId":op,"id":ns_id}));
    assert_eq!(nrun["status"], "completed", "{nrun}");
    assert_eq!(nrun["counts"]["source"], "netsot");
    assert_eq!(nrun["counts"]["vendor"], "nautobot", "{nrun}");
    assert_eq!(nrun["counts"]["createdDraft"], 6, "{nrun}");
    let devs = e.ok("sot.device.list", json!({"sessionId":op}));
    let sw2 = devs["items"].as_array().unwrap().iter()
        .find(|d| d["name"] == "sw2").expect("sw2 imported");
    assert_eq!(sw2["status"], "draft");
    assert_eq!(sw2["role"], "core");
    let obs = e.ok("sot.observed.list", json!({"sessionId":op,
        "entityType":"device","entityId":sw2["id"],"field":"role"}));
    assert!(obs["items"].as_array().unwrap().iter()
        .any(|o| o["sourceSystem"] == "adapter:ns1"), "{obs}");
    // source-scoped CF: observed only, desired customFields untouched
    let cf = e.ok("sot.observed.list", json!({"sessionId":op,
        "entityType":"device","entityId":sw2["id"],"field":"custom.owner"}));
    assert!(cf["items"].as_array().unwrap().iter()
        .any(|o| o["value"] == "netops" && o["sourceSystem"] == "adapter:ns1"), "{cf}");
    assert_eq!(sw2["customFields"], json!({}));
    // idempotent re-sync: no new drafts, governed desired untouched
    let nrun2 = e.ok("adapter.sync", json!({"sessionId":op,"id":ns_id}));
    assert_eq!(nrun2["counts"]["createdDraft"], 0, "{nrun2}");
    // partial completeness aborts, imports nothing
    *fx.version.lock().unwrap() = 3;
    let nrun3 = e.ok("adapter.sync", json!({"sessionId":op,"id":ns_id}));
    assert_eq!(nrun3["status"], "failed", "{nrun3}");
    assert!(nrun3["error"].as_str().unwrap().contains("partial"), "{nrun3}");
    *fx.version.lock().unwrap() = 2;
    // #99 CF registry: source-scoped, read-only
    let reg = e.ok("adapter.customFieldRegistry.list",
        json!({"sessionId":ro,"adapterId":ns_id}));
    assert!(reg["items"].as_array().unwrap().iter().any(|r|
        r["key"] == "owner" && r["sourceSystem"] == "adapter:ns1"
        && r["editable"] == false), "{reg}");
    // #99 relay transport: netsot-only, fail-closed when worker
    // unavailable (no direct fallback, sync failed, nothing new)
    e.err("adapter.create", json!({"sessionId":admin,"slug":"nb-relay","name":"x",
        "type":"netbox","baseUrl":fx.base(),"authScheme":"none",
        "allowPrivateNetwork":true,"transport":"relay"}));
    let nsr = e.ok("adapter.create", json!({"sessionId":admin,"slug":"ns-relay",
        "name":"netsot relay","type":"netsot","baseUrl":fx.base(),
        "authScheme":"none","allowPrivateNetwork":true,"transport":"relay"}));
    assert_eq!(nsr["transport"], "relay");
    let rrun = e.ok("adapter.sync", json!({"sessionId":op,"id":nsr["id"]}));
    assert_eq!(rrun["status"], "failed", "relay down must fail closed: {rrun}");
    assert_eq!(rrun["counts"]["transport"], "relay", "{rrun}");

    // #100 itsm-bridge: sync mirror, staged approvals SoD, gated writeback
    let approver = e.user(&admin, "appr1", "Approver");
    e.err("adapter.create", json!({"sessionId":admin,"slug":"itsm1","name":"itsm-bridge PDI",
        "type":"itsm","baseUrl":fx.base(),"authScheme":"api-key","vaultRef":secret_id,
        "allowPrivateNetwork":true})); // instanceId required
    let itsm = e.ok("adapter.create", json!({"sessionId":admin,"slug":"itsm1",
        "name":"itsm-bridge PDI","type":"itsm","baseUrl":fx.base(),
        "authScheme":"api-key","vaultRef":secret_id,"instanceId":"pdi-servicenow",
        "allowPrivateNetwork":true}));
    assert_eq!(itsm["instanceId"], "pdi-servicenow");
    assert_eq!(itsm["healthPath"], Value::Null);
    let itsm_id = itsm["id"].as_str().unwrap().to_string();
    let ih = e.ok("adapter.health.check", json!({"sessionId":op,"id":itsm_id}));
    assert_eq!(ih["healthStatus"], "healthy", "{ih}");
    let irun = e.ok("adapter.sync", json!({"sessionId":op,"id":itsm_id}));
    assert_eq!(irun["status"], "completed", "{irun}");
    assert_eq!(irun["counts"]["seen"], 3, "{irun}");
    assert_eq!(irun["counts"]["created"], 3, "{irun}");
    let tickets = e.ok("adapter.itsm.ticket.list",
        json!({"sessionId":ro,"adapterId":itsm_id,"limit":50}));
    let titems = tickets["items"].as_array().unwrap();
    assert_eq!(titems.len(), 3, "{tickets}");
    let chg = titems.iter().find(|t| t["entityType"] == "change").unwrap().clone();
    assert_eq!(chg["number"], "CHG0030004");
    assert_eq!(chg["status"], "new");
    let inc = titems.iter().find(|t| t["entityType"] == "incident").unwrap().clone();
    assert_eq!(inc["customFields"]["site"], "pune");
    let apr = titems.iter().find(|t| t["entityType"] == "approval").unwrap().clone();
    // idempotent re-sync
    let irun2 = e.ok("adapter.sync", json!({"sessionId":op,"id":itsm_id}));
    assert_eq!(irun2["counts"]["created"], 0, "{irun2}");
    // staged change assess: request by op, self-decide refused, approver decides+writeback
    e.err("adapter.itsm.stage.request",
        json!({"sessionId":op,"ticketId":inc["id"],"stage":"assess"}));
    let staged = e.ok("adapter.itsm.stage.request",
        json!({"sessionId":op,"ticketId":chg["id"],"stage":"assess","reason":"ready"}));
    e.err("adapter.itsm.stage.request",
        json!({"sessionId":op,"ticketId":chg["id"],"stage":"authorize"})); // one pending
    e.err("adapter.itsm.stage.decide",
        json!({"sessionId":op,"approvalId":staged["id"],"decision":"approved"}));
    let decided = e.ok("adapter.itsm.stage.decide",
        json!({"sessionId":approver,"approvalId":staged["id"],"decision":"approved",
               "writeback":true}));
    assert_eq!(decided["writebackState"], "sent", "{decided}");
    assert!(fx.posts.lock().unwrap().iter().any(|x|
        x.contains("/v1/instances/pdi-servicenow/change/chg1/transition")
        && x.contains("\"target_status\":\"assess\"")),
        "posts: {:?}", fx.posts.lock().unwrap());
    let chg2 = e.ok("adapter.itsm.ticket.get", json!({"sessionId":ro,"id":chg["id"]}));
    assert_eq!(chg2["status"], "assess");
    // incident ack local-only (no writeback): status unchanged
    let staged2 = e.ok("adapter.itsm.stage.request",
        json!({"sessionId":op,"ticketId":inc["id"],"stage":"ack"}));
    let decided2 = e.ok("adapter.itsm.stage.decide",
        json!({"sessionId":admin,"approvalId":staged2["id"],"decision":"approved"}));
    assert_eq!(decided2["writebackState"], "local-only");
    let inc2 = e.ok("adapter.itsm.ticket.get", json!({"sessionId":ro,"id":inc["id"]}));
    assert_eq!(inc2["status"], "new");
    // comment writeback + approval decide dry-run (not live-verified label)
    let comment = e.ok("adapter.itsm.comment",
        json!({"sessionId":op,"ticketId":inc["id"],"body":"looking","writeback":true}));
    assert_eq!(comment["writebackState"], "sent", "{comment}");
    let apr_decide = e.ok("adapter.itsm.approval.decide",
        json!({"sessionId":approver,"ticketId":apr["id"],"decision":"approved","dryRun":true}));
    assert_eq!(apr_decide["writebackState"], "dry-run", "{apr_decide}");
    assert_eq!(apr_decide["verificationState"], "approval-decide-not-live-verified");
    assert!(fx.posts.lock().unwrap().iter().any(|x|
        x.contains("/change/chg1/approvals/ap1/decide")), "posts: {:?}", fx.posts.lock().unwrap());
    let staged_list = e.ok("adapter.itsm.approval.list",
        json!({"sessionId":ro,"adapterId":itsm_id}));
    assert_eq!(staged_list["items"].as_array().unwrap().len(), 2);


    // #101 auto-trigger: wiring + implement window -> trigger once,
    // SoD, approver/admin starts workflow, close-loop off = no close,
    // close-loop on = close on tick, pagination (205 changes).
    e.ok("workflow.definition.create", json!({"sessionId":admin,
        "id":"wf-itsm-trigger","name":"ITSM trigger",
        "trigger":{"eventType":"itsm.incident.created","condition":null},
        "steps":[{"key":"notify","type":"notification.send",
                  "params":{"to":["op1"],"title":"Triggered","body":"implement window"}}]}));
    e.err("adapter.itsm.wiring.create", json!({"sessionId":op,"adapterId":itsm_id,
        "ticketId":chg["id"],"workflowDefinitionId":"wf-nope"}));
    let wiring = e.ok("adapter.itsm.wiring.create", json!({"sessionId":op,
        "adapterId":itsm_id,"ticketId":chg["id"],
        "workflowDefinitionId":"wf-itsm-trigger","commentWriteback":true}));
    assert_eq!(wiring["closeLoop"], false, "close-loop default OFF: {wiring}");
    assert_eq!(wiring["commentWriteback"], true);
    assert_eq!(wiring["createdBy"], "op1");
    // Not implement yet (status assess): tick creates nothing.
    let tick0 = e.ok("adapter.itsm.trigger.tick",
        json!({"sessionId":op,"adapterId":itsm_id}));
    assert_eq!(tick0["created"], 0, "{tick0}");
    // Sync poll: paginated mirror (207 seen) + trigger created once.
    *fx.version.lock().unwrap() = 4;
    let irun4 = e.ok("adapter.sync", json!({"sessionId":op,"id":itsm_id}));
    assert_eq!(irun4["status"], "completed", "{irun4}");
    assert_eq!(irun4["counts"]["seen"], 207, "pagination: {irun4}");
    assert_eq!(irun4["counts"]["created"], 204, "{irun4}");
    assert_eq!(irun4["counts"]["triggersCreated"], 1, "{irun4}");
    let tick1 = e.ok("adapter.itsm.trigger.tick",
        json!({"sessionId":op,"adapterId":itsm_id}));
    assert_eq!(tick1["created"], 0, "idempotent once: {tick1}");
    let triggers = e.ok("adapter.itsm.trigger.list",
        json!({"sessionId":ro,"adapterId":itsm_id}));
    let titems2 = triggers["items"].as_array().unwrap();
    assert_eq!(titems2.len(), 1, "{triggers}");
    let trig = titems2[0].clone();
    assert_eq!(trig["state"], "pending-approval");
    assert_eq!(trig["ticketNumber"], "CHG0030004");
    assert!(trig["idempotencyKey"].as_str().unwrap()
        .ends_with(":2020-01-01t00:00:00z"), "{trig}");
    // Creator (op, no approve perm) and approver (spine:approve but
    // no workflow:manage) are both refused; trigger stays pending.
    e.err("adapter.itsm.trigger.decide",
        json!({"sessionId":op,"triggerId":trig["id"],"decision":"approved"}));
    e.err("adapter.itsm.trigger.decide",
        json!({"sessionId":approver,"triggerId":trig["id"],"decision":"approved"}));
    let still = e.ok("adapter.itsm.trigger.list",
        json!({"sessionId":ro,"adapterId":itsm_id,"state":"pending-approval"}));
    assert_eq!(still["items"].as_array().unwrap().len(), 1, "{still}");
    // Admin approves: workflow starts + completes, comment written.
    let decided_trig = e.ok("adapter.itsm.trigger.decide",
        json!({"sessionId":admin,"triggerId":trig["id"],"decision":"approved"}));
    assert_eq!(decided_trig["state"], "completed", "{decided_trig}");
    assert!(decided_trig["workflowInstanceId"].as_str().is_some(), "{decided_trig}");
    assert!(decided_trig["detail"].as_str().unwrap().contains("close-loop: off"),
        "{decided_trig}");
    assert!(fx.posts.lock().unwrap().iter().any(|x|
        x.contains("/v1/instances/pdi-servicenow/change/chg1/comments")),
        "comment writeback posts: {:?}", fx.posts.lock().unwrap());
    // Close-loop OFF: tick never closes the external ticket.
    let tick2 = e.ok("adapter.itsm.trigger.tick",
        json!({"sessionId":op,"adapterId":itsm_id}));
    assert_eq!(tick2["closed"], 0, "{tick2}");
    let chg3 = e.ok("adapter.itsm.ticket.get", json!({"sessionId":ro,"id":chg["id"]}));
    assert_eq!(chg3["status"], "implement", "close-loop off must not close: {chg3}");
    assert!(!fx.posts.lock().unwrap().iter().any(|x|
        x.contains("/change/chg1/transition") && x.contains("\"target_status\":\"closed\"")),
        "no close transition: {:?}", fx.posts.lock().unwrap());
    // Close-loop ON + SoD: admin creates wiring for chg2, cannot
    // decide it; a second admin approves; tick closes + comments.
    let all_tickets = e.ok("adapter.itsm.ticket.list",
        json!({"sessionId":ro,"adapterId":itsm_id,"entityType":"change","limit":500}));
    assert_eq!(all_tickets["items"].as_array().unwrap().len(), 205);
    let chg2 = all_tickets["items"].as_array().unwrap().iter()
        .find(|t| t["number"] == "CHG0030005").unwrap().clone();
    let wiring2 = e.ok("adapter.itsm.wiring.create", json!({"sessionId":admin,
        "adapterId":itsm_id,"ticketId":chg2["id"],
        "workflowDefinitionId":"wf-itsm-trigger","closeLoop":true}));
    assert_eq!(wiring2["closeLoop"], true);
    let tick3 = e.ok("adapter.itsm.trigger.tick",
        json!({"sessionId":op,"adapterId":itsm_id}));
    assert_eq!(tick3["created"], 1, "{tick3}");
    let triggers2 = e.ok("adapter.itsm.trigger.list",
        json!({"sessionId":ro,"wiringId":wiring2["id"]}));
    let trig2 = triggers2["items"][0].clone();
    e.err("adapter.itsm.trigger.decide",
        json!({"sessionId":admin,"triggerId":trig2["id"],"decision":"approved"})); // SoD
    let admin2 = e.user(&admin, "admin2", "Admin");
    let decided2 = e.ok("adapter.itsm.trigger.decide",
        json!({"sessionId":admin2,"triggerId":trig2["id"],"decision":"approved"}));
    assert_eq!(decided2["state"], "completed", "{decided2}");
    let tick4 = e.ok("adapter.itsm.trigger.tick",
        json!({"sessionId":op,"adapterId":itsm_id}));
    assert_eq!(tick4["closed"], 1, "close-loop on tick: {tick4}");
    let chg2_after = e.ok("adapter.itsm.ticket.get",
        json!({"sessionId":ro,"id":chg2["id"]}));
    assert_eq!(chg2_after["status"], "closed", "{chg2_after}");
    assert_eq!(fx.posts.lock().unwrap().iter().filter(|x|
        x.contains("/change/chg2/transition")
        && x.contains("\"target_status\":\"closed\"")).count(), 1,
        "posts: {:?}", fx.posts.lock().unwrap());
    assert!(fx.posts.lock().unwrap().iter().any(|x|
        x.contains("/change/chg2/comments")), "close-loop comment");
    // No re-close on later ticks; wiring delete removes its triggers.
    let tick5 = e.ok("adapter.itsm.trigger.tick",
        json!({"sessionId":op,"adapterId":itsm_id}));
    assert_eq!(tick5["closed"], 0, "{tick5}");
    e.ok("adapter.itsm.wiring.delete",
        json!({"sessionId":op,"id":wiring2["id"]}));
    let gone = e.ok("adapter.itsm.trigger.list",
        json!({"sessionId":ro,"wiringId":wiring2["id"]}));
    assert_eq!(gone["items"].as_array().unwrap().len(), 0);
    let wirings = e.ok("adapter.itsm.wiring.list",
        json!({"sessionId":ro,"adapterId":itsm_id}));
    assert_eq!(wirings["items"].as_array().unwrap().len(), 1, "{wirings}");

    // #102 cron tasks: admin-only CRUD, loud cron validation,
    // Run now = same sync path, scheduler due run once + next
    // advances (no double run), disable clears next.
    e.err("adapter.cron.create", json!({"sessionId":op,"adapterId":itsm_id,
        "name":"tickets","cronExpr":"*/15 * * * *"})); // adapter:admin only
    e.err("adapter.cron.create", json!({"sessionId":ro,"adapterId":itsm_id,
        "name":"tickets","cronExpr":"*/15 * * * *"}));
    e.err("adapter.cron.create", json!({"sessionId":admin,"adapterId":itsm_id,
        "name":"bad","cronExpr":"every 15 minutes"}));
    e.err("adapter.cron.create", json!({"sessionId":admin,"adapterId":itsm_id,
        "name":"bad","cronExpr":"0 0 30 2 *"})); // Feb 30 never runs
    e.err("adapter.cron.create", json!({"sessionId":admin,"adapterId":custom["id"],
        "name":"bad","cronExpr":"*/15 * * * *"})); // custom: no sync
    let cron = e.ok("adapter.cron.create", json!({"sessionId":admin,
        "adapterId":itsm_id,"name":"Sync tickets","cronExpr":"*/15 * * * *"}));
    assert_eq!(cron["enabled"], true);
    assert_eq!(cron["lastStatus"], "never");
    assert!(cron["nextRunAt"].as_str().is_some(), "{cron}");
    assert_eq!(cron["adapterSlug"], "itsm1");
    let cron_id = cron["id"].as_str().unwrap().to_string();
    let cron_list = e.ok("adapter.cron.list",
        json!({"sessionId":ro,"adapterId":itsm_id}));
    assert_eq!(cron_list["items"].as_array().unwrap().len(), 1);
    e.err("adapter.cron.runNow", json!({"sessionId":op,"id":cron_id}));
    let ran = e.ok("adapter.cron.runNow", json!({"sessionId":admin,"id":cron_id}));
    assert_eq!(ran["lastStatus"], "completed", "{ran}");
    assert_eq!(ran["syncCounts"]["seen"], 207, "same sync path: {ran}");
    assert!(ran["lastRunAt"].as_str().is_some());
    // Rename must not push next run out.
    let renamed = e.ok("adapter.cron.update", json!({"sessionId":admin,
        "id":cron_id,"name":"Sync tickets renamed"}));
    assert_eq!(renamed["nextRunAt"], cron["nextRunAt"], "{renamed}");
    // Disable clears next; re-enable on a due-soon schedule and
    // let the engine scheduler tick run it exactly once.
    let off = e.ok("adapter.cron.update", json!({"sessionId":admin,
        "id":cron_id,"enabled":false}));
    assert_eq!(off["nextRunAt"], Value::Null, "{off}");
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let target = ((now_secs + 75) / 60) * 60; // minute-aligned, ~75s out
    let due_expr = format!("{} {} * * *", (target / 60) % 60, (target / 3600) % 24);
    let on = e.ok("adapter.cron.update", json!({"sessionId":admin,
        "id":cron_id,"enabled":true,"cronExpr":due_expr}));
    assert!(on["nextRunAt"].as_str().is_some(), "{on}");
    let mut due_row = Value::Null;
    for _ in 0..75 {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let l = e.ok("adapter.cron.list", json!({"sessionId":ro,"adapterId":itsm_id}));
        let row = l["items"][0].clone();
        if row["lastStatus"] == "completed"
            && row["lastRunAt"].as_str() > ran["lastRunAt"].as_str() {
            due_row = row; break;
        }
    }
    assert_eq!(due_row["lastStatus"], "completed",
               "scheduler due run: {due_row}");
    assert!(due_row["nextRunAt"].as_str() > due_row["lastRunAt"].as_str(),
            "next advanced past run: {due_row}");
    // No double run: lastRunAt stable across later scheduler ticks.
    std::thread::sleep(std::time::Duration::from_secs(18));
    let l2 = e.ok("adapter.cron.list", json!({"sessionId":ro,"adapterId":itsm_id}));
    assert_eq!(l2["items"][0]["lastRunAt"], due_row["lastRunAt"],
               "exactly one due run: {}", l2["items"][0]);
    e.err("adapter.cron.delete", json!({"sessionId":op,"id":cron_id}));
    e.ok("adapter.cron.delete", json!({"sessionId":admin,"id":cron_id}));
    let empty = e.ok("adapter.cron.list", json!({"sessionId":ro}));
    assert_eq!(empty["items"].as_array().unwrap().len(), 0);

    // #103 webhook pull: admin-only create, secret shown once
    // (vault-stored, never in get), HMAC + timestamp + replay
    // dedupe, debounce coalesces many pings into ONE sync,
    // disable refuses, rotate kills the old secret.
    let wh0 = e.ok("adapter.webhook.get",
        json!({"sessionId":ro,"adapterId":itsm_id}));
    assert_eq!(wh0["configured"], false, "{wh0}");
    assert_eq!(wh0["urlPath"], "/webhooks/adapters/itsm1");
    e.err("adapter.webhook.createOrRotate",
        json!({"sessionId":op,"adapterId":itsm_id})); // adapter:admin only
    e.err("adapter.webhook.createOrRotate",
        json!({"sessionId":admin,"adapterId":custom["id"]})); // no sync type
    let wh = e.ok("adapter.webhook.createOrRotate",
        json!({"sessionId":admin,"adapterId":itsm_id}));
    assert_eq!(wh["enabled"], true, "{wh}");
    assert_eq!(wh["secretShownOnce"], true);
    let wh_secret = wh["secret"].as_str().unwrap().to_string();
    assert_eq!(wh_secret.len(), 64);
    let wh_get = e.ok("adapter.webhook.get",
        json!({"sessionId":ro,"adapterId":itsm_id}));
    assert_eq!(wh_get["configured"], true);
    assert!(wh_get.get("secret").is_none(), "secret never in get: {wh_get}");
    assert!(wh_get.get("vaultRef").is_none(), "vault ref not exposed: {wh_get}");
    assert!(!wh_get.to_string().contains(&wh_secret));
    let wh_body = r#"{"event":"updated","model":"change"}"#;
    let wh_sig = format!("sha256={}", hmac_sha256_hex(&wh_secret, wh_body));
    // bad signature / stale timestamp / unknown adapter: same
    // generic rejection, nothing queued
    for bad in [
        json!({"adapterId":itsm_id,"body":wh_body,
               "signature":"sha256=0000000000000000000000000000000000000000000000000000000000000000",
               "timestamp":now_unix().to_string(),"eventId":"bad-1"}),
        json!({"adapterId":itsm_id,"body":wh_body,"signature":wh_sig,
               "timestamp":(now_unix()-3600).to_string(),"eventId":"bad-2"}),
        json!({"adapterId":"no-such-adapter","body":wh_body,"signature":wh_sig,
               "timestamp":now_unix().to_string(),"eventId":"bad-3"}),
        json!({"adapterId":itsm_id,"body":wh_body,"signature":wh_sig,
               "eventId":"bad-4"}), // Molecule sig needs timestamp
    ] {
        let r = e.err("adapter.webhook.receive", bad);
        assert!(r.to_string().contains("webhook rejected"), "{r}");
    }
    // three valid pings inside the debounce window -> one sync
    let mut due = Value::Null;
    for i in 1..=3 {
        let acc = e.ok("adapter.webhook.receive", json!({
            "adapterId":"itsm1","body":wh_body,"signature":wh_sig,
            "timestamp":now_unix().to_string(),
            "eventId":format!("evt-{i}")}));
        assert_eq!(acc["accepted"], true, "{acc}");
        assert_eq!(acc["duplicate"], false);
        if i == 1 { due = acc["pendingDueAt"].clone(); }
        assert_eq!(acc["pendingDueAt"], due, "coalesced due: {acc}");
    }
    // replay of evt-1 is a duplicate, queues nothing new
    let dup = e.ok("adapter.webhook.receive", json!({
        "adapterId":itsm_id,"body":wh_body,"signature":wh_sig,
        "timestamp":now_unix().to_string(),"eventId":"evt-1"}));
    assert_eq!(dup["duplicate"], true, "{dup}");
    let mut wh_done = Value::Null;
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let g = e.ok("adapter.webhook.get",
            json!({"sessionId":ro,"adapterId":itsm_id}));
        if g["syncCount"] == 1 && g["lastStatus"] == "completed" {
            wh_done = g; break;
        }
    }
    assert_eq!(wh_done["lastStatus"], "completed", "webhook sync: {wh_done}");
    assert_eq!(wh_done["receivedCount"], 4, "3 pings + 1 duplicate: {wh_done}");
    assert_eq!(wh_done["lastEventType"], "updated");
    assert!(wh_done["lastSyncAt"].as_str().is_some());
    // exactly one sync for the burst: stable across later ticks
    std::thread::sleep(std::time::Duration::from_secs(5));
    let wh_stable = e.ok("adapter.webhook.get",
        json!({"sessionId":ro,"adapterId":itsm_id}));
    assert_eq!(wh_stable["syncCount"], 1, "debounce = one sync: {wh_stable}");
    // disable refuses even a valid signature
    e.err("adapter.webhook.disable", json!({"sessionId":op,"adapterId":itsm_id}));
    let wh_off = e.ok("adapter.webhook.disable",
        json!({"sessionId":admin,"adapterId":itsm_id}));
    assert_eq!(wh_off["enabled"], false);
    e.err("adapter.webhook.receive", json!({
        "adapterId":itsm_id,"body":wh_body,"signature":wh_sig,
        "timestamp":now_unix().to_string(),"eventId":"evt-off"}));
    // rotate re-enables with a new secret; the old one is dead
    let wh2 = e.ok("adapter.webhook.createOrRotate",
        json!({"sessionId":admin,"adapterId":itsm_id}));
    let wh_secret2 = wh2["secret"].as_str().unwrap().to_string();
    assert_ne!(wh_secret2, wh_secret);
    assert_eq!(wh2["enabled"], true);
    e.err("adapter.webhook.receive", json!({
        "adapterId":itsm_id,"body":wh_body,"signature":wh_sig,
        "timestamp":now_unix().to_string(),"eventId":"evt-old-secret"}));
    // admin self-test signs internally and queues a real sync
    let wh_test = e.ok("adapter.webhook.test",
        json!({"sessionId":admin,"adapterId":itsm_id}));
    assert_eq!(wh_test["test"]["accepted"], true, "{wh_test}");
    assert!(wh_test.get("secret").is_none());
    let mut wh_done2 = Value::Null;
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let g = e.ok("adapter.webhook.get",
            json!({"sessionId":ro,"adapterId":itsm_id}));
        if g["syncCount"] == 2 && g["lastStatus"] == "completed" {
            wh_done2 = g; break;
        }
    }
    assert_eq!(wh_done2["syncCount"], 2, "test-event sync: {wh_done2}");

    // REST read-only scope
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"api","enabled":true}));
    e.err("api.token.create", json!({"sessionId":admin,"name":"bad","scopes":["adapter:write"]}));
    let tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"adapters-ro",
        "scopes":["adapter:read"]}))["token"].as_str().unwrap().to_string();
    let list = e.http("GET", "/api/v1/adapters", &tok, json!({}), json!({}), None, None);
    assert_eq!(list["status"], 200, "{list}");
    assert!(list["body"]["items"].as_array().unwrap().len() >= 2);
    let no_route = e.http("POST", &format!("/api/v1/adapters/{nb_id}/sync"),
                          &tok, json!({}), json!({}), None, None);
    assert_eq!(no_route["status"], 404, "{no_route}");
}
