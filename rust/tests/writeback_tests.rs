//! #83 T7 writeback E2E: registry/binding refusals, dry-run
//! manifest, spine approval, lab-simulated CAS + read-back,
//! conflict, unknown + reconcile, compensation, REST.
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


fn run_cs(e: &mut E, operator: &str, approver: &str, cs_id: &str) -> Value {
    e.ok("spine.changeset.plan", json!({"sessionId":operator,"id":cs_id}));
    e.ok("spine.changeset.submit", json!({"sessionId":operator,"id":cs_id}));
    e.err("spine.changeset.approve", json!({"sessionId":operator,"id":cs_id}));
    e.ok("spine.changeset.approve", json!({"sessionId":approver,"id":cs_id}));
    e.ok("spine.run.start", json!({"sessionId":operator,"changesetId":cs_id}))
}

#[test]
fn writeback_t7_e2e() {
    let mut e = E::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
        ["sessionId"].as_str().unwrap().to_string();
    let operator = e.user(&admin, "op1", "Network Engineer-Operator");
    let approver = e.user(&admin, "ap1", "Approver");
    let readonly = e.user(&admin, "ro1", "Read-Only");

    let site = e.ok("sot.site.create", json!({"sessionId":operator,"slug":"lab-1","name":"Lab 1","country":"IN"}));
    let site_id = site["id"].as_str().unwrap().to_string();
    let dev = e.ok("sot.device.create", json!({"sessionId":operator,"siteId":site_id,"name":"dev1","role":"access"}))
        ["id"].as_str().unwrap().to_string();

    // Disabled NetBox adapter => explicitly not live, lab-simulated.
    let secret = e.ok("aaa.secrets.create", json!({"sessionId":admin,"name":"netbox-key",
        "kind":"api-key","reference":"adapters/netbox","value":"fixture-key"}));
    let nb = e.ok("adapter.create", json!({"sessionId":admin,"slug":"nb-lab","name":"NetBox Lab",
        "type":"netbox","baseUrl":"https://8.8.8.8",
        "vaultRef":secret["id"],"enabled":false}));
    let nb_id = nb["id"].as_str().unwrap().to_string();

    let st = e.ok("writeback.status", json!({"sessionId":readonly}));
    assert_eq!(st["updateOnly"], true);
    assert_eq!(st["etagCasRequired"], true);
    assert_eq!(st["approvalWindowMinutes"], 60);

    // Registry: admin only, molecule_* only.
    e.err("writeback.field.register", json!({"sessionId":operator,"adapterId":nb_id,
        "objectType":"dcim.device","fieldName":"molecule_owner"}));
    e.err("writeback.field.register", json!({"sessionId":admin,"adapterId":nb_id,
        "objectType":"dcim.device","fieldName":"status"}));
    e.ok("writeback.field.register", json!({"sessionId":admin,"adapterId":nb_id,
        "objectType":"dcim.device","fieldName":"molecule_owner","valueType":"string"}));

    // Binding: human confirm required; duplicate refused.
    e.err("writeback.binding.confirm", json!({"sessionId":operator,"adapterId":nb_id,
        "deviceId":dev,"externalPk":42}));
    let binding = e.ok("writeback.binding.confirm", json!({"sessionId":operator,"adapterId":nb_id,
        "deviceId":dev,"externalType":"dcim.device","externalPk":42,"confirm":true}));
    let binding_id = binding["id"].as_str().unwrap().to_string();
    e.err("writeback.binding.confirm", json!({"sessionId":operator,"adapterId":nb_id,
        "deviceId":dev,"externalPk":43,"confirm":true}));

    // Lab object + probe (simulated ETag proven).
    e.ok("writeback.labObject.upsert", json!({"sessionId":admin,"adapterId":nb_id,
        "externalType":"dcim.device","externalPk":42,
        "customFields":{"molecule_owner":"old-team"}}));
    let probe = e.ok("writeback.probe", json!({"sessionId":operator,"bindingId":binding_id}));
    assert_eq!(probe["writeAllowed"], true);
    assert_eq!(probe["object"]["simulated"], true);
    assert_eq!(probe["object"]["etagState"], "proven");

    // Proposal refusals: ordinary field, unregistered, no-op, readonly.
    e.err("writeback.proposal.create", json!({"sessionId":operator,"bindingId":binding_id,
        "changes":{"status":"active"}}));
    e.err("writeback.proposal.create", json!({"sessionId":operator,"bindingId":binding_id,
        "changes":{"molecule_unregistered":"x"}}));
    e.err("writeback.proposal.create", json!({"sessionId":operator,"bindingId":binding_id,
        "changes":{"molecule_owner":"old-team"}}));
    e.err("writeback.proposal.create", json!({"sessionId":readonly,"bindingId":binding_id,
        "changes":{"molecule_owner":"new-team"}}));

    // Happy path: dry-run manifest -> spine approval -> CAS -> read-back.
    let prop = e.ok("writeback.proposal.create", json!({"sessionId":operator,
        "bindingId":binding_id,"changes":{"molecule_owner":"new-team"}}));
    assert_eq!(prop["simulated"], true);
    assert_eq!(prop["dryRun"]["diff"][0]["from"], "old-team");
    assert_eq!(prop["dryRun"]["diff"][0]["to"], "new-team");
    assert_eq!(prop["manifestHash"].as_str().unwrap().len(), 64);
    let cs_id = prop["changesetId"].as_str().unwrap().to_string();
    let run = run_cs(&mut e, &operator, &approver, &cs_id);
    assert_eq!(run["status"], "completed", "{run}");
    let after = e.ok("writeback.proposal.get", json!({"sessionId":readonly,"id":prop["id"]}));
    assert_eq!(after["status"], "applied");
    let outbox = e.ok("writeback.outbox.list", json!({"sessionId":readonly}));
    assert_eq!(outbox["items"][0]["state"], "readback_ok");

    // Compensation: governed reverse proposal, fresh approval.
    let comp = e.ok("writeback.compensate", json!({"sessionId":operator,"proposalId":prop["id"]}));
    assert_eq!(comp["compensationOf"], prop["id"]);
    assert_eq!(comp["dryRun"]["diff"][0]["to"], "old-team");
    let run = run_cs(&mut e, &operator, &approver,
                     comp["changesetId"].as_str().unwrap());
    assert_eq!(run["status"], "completed", "{run}");

    // Conflict: labFault conflict => failed, nothing overwritten.
    let prop2 = e.ok("writeback.proposal.create", json!({"sessionId":operator,
        "bindingId":binding_id,"changes":{"molecule_owner":"team-x"},
        "labFault":"conflict"}));
    let run = run_cs(&mut e, &operator, &approver,
                     prop2["changesetId"].as_str().unwrap());
    assert_eq!(run["status"], "failed", "{run}");
    let p2 = e.ok("writeback.proposal.get", json!({"sessionId":readonly,"id":prop2["id"]}));
    assert_eq!(p2["status"], "conflict");

    // Unknown: timeout => unknown; reconcile by read-back (not applied).
    let prop3 = e.ok("writeback.proposal.create", json!({"sessionId":operator,
        "bindingId":binding_id,"changes":{"molecule_owner":"team-y"},
        "labFault":"timeout"}));
    let run = run_cs(&mut e, &operator, &approver,
                     prop3["changesetId"].as_str().unwrap());
    assert_eq!(run["status"], "unknown", "{run}");
    let rec = e.ok("writeback.reconcile", json!({"sessionId":operator,"proposalId":prop3["id"]}));
    assert_eq!(rec["reconciledState"], "not_applied");
    // Unknown retained the device lease; operator verdict frees it.
    let tid = run["targets"][0]["targetId"].as_str().unwrap().to_string();
    e.ok("spine.run.reconcile", json!({"sessionId":operator,"runId":run["id"],
        "verdicts":{tid:"failed"}}));

    // Read-back mismatch => unknown, compensation available.
    let prop4 = e.ok("writeback.proposal.create", json!({"sessionId":operator,
        "bindingId":binding_id,"changes":{"molecule_owner":"team-z"},
        "labFault":"readback-mismatch"}));
    let run = run_cs(&mut e, &operator, &approver,
                     prop4["changesetId"].as_str().unwrap());
    assert_eq!(run["status"], "unknown", "{run}");
    let p4 = e.ok("writeback.proposal.get", json!({"sessionId":readonly,"id":prop4["id"]}));
    assert_eq!(p4["status"], "readback_mismatch");

    // REST read-only + token scope: read grantable, write/admin not.
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"api","enabled":true}));
    let tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"wb-read","scopes":["writeback:read"]}));
    let token = tok["token"].as_str().unwrap().to_string();
    for path in ["/api/v1/writeback/proposals", "/api/v1/writeback/outbox", "/api/v1/writeback/status"] {
        let list = e.http("GET", path, &token);
        assert_eq!(list["status"], 200, "{path}: {list}");
    }
    e.err("api.token.create", json!({"sessionId":admin,"name":"wb-write","scopes":["writeback:write"]}));
    e.err("api.token.create", json!({"sessionId":admin,"name":"wb-admin","scopes":["writeback:admin"]}));
}
