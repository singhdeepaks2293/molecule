//! #83 T1 SoT core E2E: CRUD/custom fields/tags/provenance/observed,
//! canonical snapshot hash, natural-key 409, ETag 412/428, CSV
//! export, VRF namespace, RBAC + token scopes (RPC + REST).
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
        let base = std::env::temp_dir().join(format!("mol-sot-{}", std::process::id()));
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

#[test]
fn sot_t1_e2e() {
    let mut e = E::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
        ["sessionId"].as_str().unwrap().to_string();
    let operator = e.user(&admin, "op1", "Network Engineer-Operator");
    let readonly = e.user(&admin, "ro1", "Read-Only");
    let approver = e.user(&admin, "ap1", "Approver");

    // --- CRUD + draft status + natural keys (409) ---
    let site = e.ok("sot.site.create", json!({"sessionId":operator,"slug":"pune-1","name":"Pune 1","country":"IN","status":"draft"}));
    let site_id = site["id"].as_str().unwrap().to_string();
    assert_eq!(site["status"], "draft");
    assert_eq!(site["version"], 1);
    let dup = e.err("sot.site.create", json!({"sessionId":operator,"slug":"pune-1","name":"Dup"}));
    assert!(dup.to_string().contains("CONFLICT"), "natural key: {dup}");
    e.err("sot.site.create", json!({"sessionId":operator,"slug":"bad slug!","name":"X"}));
    e.err("sot.site.create", json!({"sessionId":operator,"slug":"ok-1","name":"X","status":"bogus"}));

    // --- custom fields: admin defines, required+typed enforced ---
    e.err("sot.customField.create", json!({"sessionId":operator,"key":"rack","label":"Rack","fieldType":"number","appliesTo":"device","required":true,"validation":{"min":1,"max":50}}));
    e.ok("sot.customField.create", json!({"sessionId":admin,"key":"rack","label":"Rack","fieldType":"number","appliesTo":"device","required":true,"validation":{"min":1,"max":50}}));
    e.ok("sot.customField.create", json!({"sessionId":admin,"key":"env","label":"Env","fieldType":"select","appliesTo":"device","choices":["prod","lab"]}));
    e.err("sot.device.create", json!({"sessionId":operator,"siteId":site_id,"name":"sw1"})); // required rack
    e.err("sot.device.create", json!({"sessionId":operator,"siteId":site_id,"name":"sw1","customFields":{"rack":"twelve"}}));
    e.err("sot.device.create", json!({"sessionId":operator,"siteId":site_id,"name":"sw1","customFields":{"rack":99}}));
    let dev = e.ok("sot.device.create", json!({"sessionId":operator,"siteId":site_id,"name":"sw1",
        "vendor":"Cisco","serial":"SN-1","managementIp":"10.0.0.1","customFields":{"rack":12,"env":"prod"}}));
    let dev_id = dev["id"].as_str().unwrap().to_string();
    assert_eq!(dev["customFields"]["rack"], 12);
    e.err("sot.device.create", json!({"sessionId":operator,"siteId":site_id,"name":"sw1","customFields":{"rack":1}})); // (site,name)
    e.err("sot.device.create", json!({"sessionId":operator,"siteId":site_id,"name":"sw2","serial":"SN-1","customFields":{"rack":1}})); // serial
    let dev = e.ok("sot.customField.setValue", json!({"sessionId":operator,"entityType":"device","entityId":dev_id,"key":"env","value":"lab"}));
    assert_eq!(dev["customFields"]["env"], "lab");

    // --- version conflict (412 semantics at RPC: VERSION_CONFLICT) ---
    let stale = e.err("sot.device.update", json!({"sessionId":operator,"id":dev_id,"expectedVersion":99,"role":"core"}));
    assert!(stale.to_string().contains("VERSION_CONFLICT"), "{stale}");
    let dev = e.ok("sot.device.update", json!({"sessionId":operator,"id":dev_id,"expectedVersion":1,"role":"core","status":"active"}));
    assert_eq!(dev["version"], 2);

    // --- tags ---
    e.ok("sot.tag.create", json!({"sessionId":operator,"slug":"core","name":"Core"}));
    let dev = e.ok("sot.tag.assign", json!({"sessionId":operator,"entityType":"device","entityId":dev_id,"slug":"core"}));
    assert_eq!(dev["tags"][0]["slug"], "core");
    let dev = e.ok("sot.tag.unassign", json!({"sessionId":operator,"entityType":"device","entityId":dev_id,"slug":"core"}));
    assert_eq!(dev["tags"].as_array().unwrap().len(), 0);
    e.ok("sot.tag.assign", json!({"sessionId":operator,"entityType":"device","entityId":dev_id,"slug":"core"}));

    // --- interface / vlan / vrf / prefix / ip + VRF namespace ---
    let vlan = e.ok("sot.vlan.create", json!({"sessionId":operator,"siteId":site_id,"vid":10,"name":"users"}));
    let vlan_id = vlan["id"].as_str().unwrap().to_string();
    e.err("sot.vlan.create", json!({"sessionId":operator,"siteId":site_id,"vid":10,"name":"dup"}));
    e.err("sot.vlan.create", json!({"sessionId":operator,"siteId":site_id,"vid":5000,"name":"bad"}));
    let iface = e.ok("sot.interface.create", json!({"sessionId":operator,"deviceId":dev_id,"name":"Gi0/1","mtu":1500,"mac":"AA-BB-CC-DD-EE-FF","vlanId":vlan_id}));
    assert_eq!(iface["mac"], "aa:bb:cc:dd:ee:ff");
    let iface_id = iface["id"].as_str().unwrap().to_string();
    let vrf_a = e.ok("sot.vrf.create", json!({"sessionId":operator,"name":"cust-a","rd":"65000:1"}));
    let vrf_b = e.ok("sot.vrf.create", json!({"sessionId":operator,"name":"cust-b","rd":"65000:2"}));
    let (va, vb) = (vrf_a["id"].as_str().unwrap().to_string(), vrf_b["id"].as_str().unwrap().to_string());
    let pfx = e.ok("sot.prefix.create", json!({"sessionId":operator,"cidr":"10.1.0.5/24","vrfId":va,"siteId":site_id}));
    assert_eq!(pfx["cidr"], "10.1.0.0/24", "host bits masked");
    let pfx_id = pfx["id"].as_str().unwrap().to_string();
    e.ok("sot.prefix.create", json!({"sessionId":operator,"cidr":"10.1.0.0/24","vrfId":vb})); // same CIDR, other VRF
    e.err("sot.prefix.create", json!({"sessionId":operator,"cidr":"10.1.0.0/24","vrfId":va})); // same VRF dup
    let ip = e.ok("sot.ip.create", json!({"sessionId":operator,"address":"10.1.0.10","prefixId":pfx_id,"interfaceId":iface_id,"deviceId":dev_id}));
    assert_eq!(ip["vrfId"], va, "IP inherits prefix VRF");
    e.ok("sot.ip.create", json!({"sessionId":operator,"address":"10.1.0.10","vrfId":vb})); // same IP, other VRF
    e.err("sot.ip.create", json!({"sessionId":operator,"address":"10.1.0.10","vrfId":va})); // same VRF dup
    e.err("sot.ip.create", json!({"sessionId":operator,"address":"10.9.0.10","prefixId":pfx_id})); // outside prefix

    // --- provenance + observed sidecar (desired untouched) ---
    let prov = e.ok("sot.provenance.list", json!({"sessionId":readonly,"entityType":"device","entityId":dev_id}));
    assert!(prov["items"].as_array().unwrap().iter().any(|p| p["field"] == "name" && p["source"] == "desired"));
    let obs = e.ok("sot.observed.record", json!({"sessionId":operator,"entityType":"device","entityId":dev_id,
        "field":"vendor","value":"Arista","source":"observed","sourceSystem":"discovery","externalId":"nb-42"}));
    assert_eq!(obs["desiredUnchanged"], true);
    let dev_now = e.ok("sot.device.get", json!({"sessionId":readonly,"id":dev_id}));
    assert_eq!(dev_now["vendor"], "Cisco", "observed must not overwrite desired");
    let obs_list = e.ok("sot.observed.list", json!({"sessionId":approver,"entityType":"device","entityId":dev_id}));
    assert_eq!(obs_list["items"][0]["value"], "Arista");
    e.err("sot.provenance.setAuthority", json!({"sessionId":operator,"entityType":"device","entityId":dev_id,"field":"vendor","authority":"observed"}));
    e.ok("sot.provenance.setAuthority", json!({"sessionId":admin,"entityType":"device","entityId":dev_id,"field":"vendor","authority":"observed","source":"observed","sourceSystem":"discovery"}));

    // --- RBAC: read-only/approver cannot write ---
    e.err("sot.site.create", json!({"sessionId":readonly,"slug":"ro-1","name":"RO"}));
    e.err("sot.site.create", json!({"sessionId":approver,"slug":"ap-1","name":"AP"}));
    assert!(e.ok("sot.site.list", json!({"sessionId":approver}))["items"].is_array());

    // --- canonical snapshot hash ---
    let snap1 = e.ok("sot.snapshot.create", json!({"sessionId":operator,"name":"s1"}));
    let snap2 = e.ok("sot.snapshot.create", json!({"sessionId":operator,"name":"s2"}));
    assert_eq!(snap1["hash"], snap2["hash"], "same desired state, same canonical hash");
    let export = e.ok("sot.export", json!({"sessionId":readonly}));
    assert_eq!(export["hash"], snap1["hash"], "export hash is canonical");
    assert_eq!(export["export"]["policy"]["desiredOnly"], true);
    e.ok("sot.site.update", json!({"sessionId":operator,"id":site_id,"expectedVersion":1,"status":"active"}));
    let snap3 = e.ok("sot.snapshot.create", json!({"sessionId":operator,"name":"s3"}));
    assert_ne!(snap3["hash"], snap1["hash"], "semantic change changes hash");

    // --- CSV export (P0) ---
    let csv = e.ok("sot.export", json!({"sessionId":readonly,"format":"csv","entity":"device"}));
    let text = csv["csv"].as_str().unwrap();
    assert!(text.starts_with("id,siteId,name,"), "{text}");
    assert!(text.contains("sw1") && text.contains("core"), "{text}");

    // --- REST: token scopes, 409/428/412, ETag, CSV ---
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"api","enabled":true}));
    e.err("api.token.create", json!({"sessionId":admin,"name":"bad","scopes":["sot:admin"]}));
    let ro_tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"sot-ro","scopes":["sot:read"]}))
        ["token"].as_str().unwrap().to_string();
    let rw_tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"sot-rw","scopes":["sot:read","sot:write"]}))
        ["token"].as_str().unwrap().to_string();
    let list = e.http("GET", "/api/v1/sot/devices", &ro_tok, json!({}), json!({}), None, None);
    assert_eq!(list["status"], 200, "{list}");
    assert_eq!(list["body"]["items"][0]["name"], "sw1");
    let denied = e.http("POST", "/api/v1/sot/sites", &ro_tok,
        json!({"slug":"rest-1","name":"REST"}), json!({}), None, None);
    assert_eq!(denied["status"], 403, "sot:read token cannot write: {denied}");
    let created = e.http("POST", "/api/v1/sot/sites", &rw_tok,
        json!({"slug":"rest-1","name":"REST, Site"}), json!({}), None, Some("k-site-1"));
    assert_eq!(created["status"], 201, "{created}");
    assert_eq!(created["headers"]["etag"], "\"1\"");
    let replay = e.http("POST", "/api/v1/sot/sites", &rw_tok,
        json!({"slug":"rest-1","name":"REST, Site"}), json!({}), None, Some("k-site-1"));
    assert_eq!(replay["status"], 201);
    assert_eq!(replay["headers"]["idempotency-replayed"], "true");
    assert_eq!(replay["body"]["id"], created["body"]["id"]);
    let conflict = e.http("POST", "/api/v1/sot/sites", &rw_tok,
        json!({"slug":"rest-1","name":"Again"}), json!({}), None, None);
    assert_eq!(conflict["status"], 409, "natural key: {conflict}");
    let rest_id = created["body"]["id"].as_str().unwrap().to_string();
    let no_match = e.http("PUT", &format!("/api/v1/sot/sites/{rest_id}"), &rw_tok,
        json!({"status":"active"}), json!({}), None, None);
    assert_eq!(no_match["status"], 428, "{no_match}");
    let stale = e.http("PUT", &format!("/api/v1/sot/sites/{rest_id}"), &rw_tok,
        json!({"status":"active"}), json!({}), Some("\"99\""), None);
    assert_eq!(stale["status"], 412, "{stale}");
    let updated = e.http("PUT", &format!("/api/v1/sot/sites/{rest_id}"), &rw_tok,
        json!({"status":"active"}), json!({}), Some("\"1\""), None);
    assert_eq!(updated["status"], 200, "{updated}");
    assert_eq!(updated["headers"]["etag"], "\"2\"");
    let csv_rest = e.http("GET", "/api/v1/sot/export", &ro_tok, json!({}),
        json!({"format":"csv","entity":"site"}), None, None);
    assert_eq!(csv_rest["status"], 200, "{csv_rest}");
    assert!(csv_rest["headers"]["content-type"].as_str().unwrap().contains("text/csv"));
    assert!(csv_rest["bodyText"].as_str().unwrap().contains("\"REST, Site\""), "RFC4180 quoting");
    let gone = e.http("DELETE", &format!("/api/v1/sot/sites/{rest_id}"), &rw_tok,
        json!({}), json!({}), None, None);
    assert_eq!(gone["status"], 200, "{gone}");
    assert_eq!(e.http("GET", &format!("/api/v1/sot/sites/{rest_id}"), &ro_tok,
        json!({}), json!({}), None, None)["status"], 404);
}
