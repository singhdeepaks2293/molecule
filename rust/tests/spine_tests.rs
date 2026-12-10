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
        let base = std::env::temp_dir().join(format!("mol-spine-{}", std::process::id()));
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


fn device(e: &mut E, op: &str, site: &str, name: &str) -> String {
    e.ok("sot.device.create", json!({"sessionId":op,"siteId":site,"name":name}))
        ["id"].as_str().unwrap().to_string()
}
fn approved(e: &mut E, op: &str, ap: &str, title: &str, targets: Value, max_fail: i64) -> String {
    let cs = e.ok("spine.changeset.create", json!({"sessionId":op,"title":title,
        "driver":"noop","maxFailPercent":max_fail,"targets":targets}));
    let id = cs["id"].as_str().unwrap().to_string();
    let planned = e.ok("spine.changeset.plan", json!({"sessionId":op,"id":id}));
    assert_eq!(planned["status"], "planned");
    assert!(planned["manifestHash"].as_str().unwrap().len() == 64);
    assert_eq!(planned["manifest"]["baselineHash"], planned["baselineHash"]);
    e.ok("spine.changeset.submit", json!({"sessionId":op,"id":id}));
    let ok = e.ok("spine.changeset.approve", json!({"sessionId":ap,"id":id,
        "manifestHash":planned["manifestHash"]}));
    assert_eq!(ok["status"], "approved");
    assert_eq!(ok["approvalManifestHash"], ok["manifestHash"]);
    id
}

#[test]
fn spine_t2_e2e() {
    let mut e = E::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
        ["sessionId"].as_str().unwrap().to_string();
    let op = e.user(&admin, "op1", "Network Engineer-Operator");
    let ap = e.user(&admin, "ap1", "Approver");
    let ro = e.user(&admin, "ro1", "Read-Only");
    let site = e.ok("sot.site.create", json!({"sessionId":op,"slug":"pune-1","name":"Pune 1","country":"IN"}))
        ["id"].as_str().unwrap().to_string();
    let d1 = device(&mut e, &op, &site, "sw1");
    let d2 = device(&mut e, &op, &site, "sw2");
    let d3 = device(&mut e, &op, &site, "sw3");

    // RBAC + driver gate + secret scan
    e.err("spine.changeset.create", json!({"sessionId":ro,"title":"x","targets":[{"deviceId":d1}]}));
    e.err("spine.changeset.create", json!({"sessionId":op,"title":"x","driver":"ansible-local","targets":[{"deviceId":d1}]}));
    e.err("spine.changeset.create", json!({"sessionId":op,"title":"x","vars":{"password":"hunter2-secret"},"targets":[{"deviceId":d1}]}));

    // idempotent create replay + reuse refusal
    let body = json!({"sessionId":op,"title":"wave ok","idempotencyKey":"c-1",
        "targets":[{"deviceId":d1,"wave":1},{"deviceId":d2,"wave":2}]});
    let cs = e.ok("spine.changeset.create", body.clone());
    let cs_id = cs["id"].as_str().unwrap().to_string();
    let replay = e.ok("spine.changeset.create", body);
    assert_eq!(replay["id"], cs_id);
    assert_eq!(replay["idempotencyReplayed"], true);
    e.err("spine.changeset.create", json!({"sessionId":op,"title":"different",
        "idempotencyKey":"c-1","targets":[{"deviceId":d1}]}));

    // run before approval refused; self-approval refused (admin creator)
    e.err("spine.run.start", json!({"sessionId":op,"changesetId":cs_id}));
    let planned = e.ok("spine.changeset.plan", json!({"sessionId":op,"id":cs_id}));
    e.ok("spine.changeset.submit", json!({"sessionId":op,"id":cs_id}));
    e.err("spine.changeset.approve", json!({"sessionId":op,"id":cs_id})); // no spine:approve
    let admin_cs = e.ok("spine.changeset.create", json!({"sessionId":admin,"title":"admin own",
        "targets":[{"deviceId":d3}]}));
    let admin_id = admin_cs["id"].as_str().unwrap().to_string();
    e.ok("spine.changeset.plan", json!({"sessionId":admin,"id":admin_id}));
    e.ok("spine.changeset.submit", json!({"sessionId":admin,"id":admin_id}));
    let self_appr = e.err("spine.changeset.approve", json!({"sessionId":admin,"id":admin_id}));
    assert!(self_appr.to_string().contains("self-approval"), "{self_appr}");
    e.ok("spine.changeset.cancel", json!({"sessionId":admin,"id":admin_id}));

    // approve binds manifest; wrong hash refused first
    e.err("spine.changeset.approve", json!({"sessionId":ap,"id":cs_id,"manifestHash":"00"}));
    e.ok("spine.changeset.approve", json!({"sessionId":ap,"id":cs_id,
        "manifestHash":planned["manifestHash"]}));

    // happy run: serial waves, journal intent before outcome, leases released
    let run = e.ok("spine.run.start", json!({"sessionId":op,"changesetId":cs_id,
        "idempotencyKey":"r-1"}));
    assert_eq!(run["status"], "completed", "{run}");
    assert_eq!(run["summary"]["succeeded"], 2);
    let run_replay = e.ok("spine.run.start", json!({"sessionId":op,"changesetId":cs_id,
        "idempotencyKey":"r-1"}));
    assert_eq!(run_replay["id"], run["id"]);
    assert_eq!(run_replay["idempotencyReplayed"], true);
    let journal = e.ok("spine.journal.list", json!({"sessionId":ro,"changesetId":cs_id,"limit":200}));
    let phases: Vec<&str> = journal["items"].as_array().unwrap().iter()
        .map(|j| j["phase"].as_str().unwrap()).collect();
    let first_intent = phases.iter().position(|p| *p == "intent").unwrap();
    let first_outcome = phases.iter().position(|p| *p == "outcome").unwrap();
    assert!(first_intent < first_outcome, "write-ahead: {phases:?}");
    // hash chain linked
    let items = journal["items"].as_array().unwrap();
    for w in items.windows(2) { assert_eq!(w[1]["prevHash"], w[0]["hash"]); }
    let leases = e.ok("spine.lease.list", json!({"sessionId":ro}));
    assert_eq!(leases["items"].as_array().unwrap().len(), 0);

    // stale baseline: SoT change after plan invalidates approval path
    let stale_id = {
        let cs = e.ok("spine.changeset.create", json!({"sessionId":op,"title":"stale",
            "targets":[{"deviceId":d1}]}));
        let id = cs["id"].as_str().unwrap().to_string();
        e.ok("spine.changeset.plan", json!({"sessionId":op,"id":id}));
        e.ok("spine.changeset.submit", json!({"sessionId":op,"id":id}));
        id
    };
    let dev = e.ok("sot.device.get", json!({"sessionId":op,"id":d1}));
    e.ok("sot.device.update", json!({"sessionId":op,"id":d1,
        "expectedVersion":dev["version"],"description":"changed after plan"}));
    let stale_err = e.err("spine.changeset.approve", json!({"sessionId":ap,"id":stale_id}));
    assert!(stale_err.to_string().contains("STALE_BASELINE"), "{stale_err}");
    let stale = e.ok("spine.changeset.get", json!({"sessionId":op,"id":stale_id}));
    assert_eq!(stale["status"], "stale");
    // replan + resubmit + approve + run recovers
    e.ok("spine.changeset.plan", json!({"sessionId":op,"id":stale_id}));
    e.ok("spine.changeset.submit", json!({"sessionId":op,"id":stale_id}));
    e.ok("spine.changeset.approve", json!({"sessionId":ap,"id":stale_id}));
    let run = e.ok("spine.run.start", json!({"sessionId":op,"changesetId":stale_id}));
    assert_eq!(run["status"], "completed");

    // max-fail: wave1 fail (100% > 0) skips wave2
    let mf = approved(&mut e, &op, &ap, "maxfail", json!([
        {"deviceId":d1,"wave":1,"payload":{"simulate":"fail"}},
        {"deviceId":d2,"wave":2}]), 0);
    let run = e.ok("spine.run.start", json!({"sessionId":op,"changesetId":mf}));
    assert_eq!(run["status"], "failed", "{run}");
    assert_eq!(run["summary"]["failed"], 1);
    assert_eq!(run["summary"]["skipped"], 1);

    // unknown: lease retained, dependent changeset blocked, reconcile verdict
    let unk = approved(&mut e, &op, &ap, "unknown", json!([
        {"deviceId":d1,"wave":1,"payload":{"simulate":"unknown"}}]), 100);
    let run = e.ok("spine.run.start", json!({"sessionId":op,"changesetId":unk}));
    assert_eq!(run["status"], "unknown", "{run}");
    let target_id = run["targets"][0]["targetId"].as_str().unwrap().to_string();
    let fence = run["targets"][0]["fencingToken"].as_i64().unwrap();
    let leases = e.ok("spine.lease.list", json!({"sessionId":op}));
    assert_eq!(leases["items"].as_array().unwrap().len(), 1);
    // stale fence release refused; unknown verdict keeps unknown+lease
    e.err("spine.lease.release", json!({"sessionId":admin,"deviceId":d1,"fencingToken":fence + 99}));
    let still = e.ok("spine.run.reconcile", json!({"sessionId":op,"runId":run["id"],
        "verdicts":{target_id.clone():"unknown"}}));
    assert_eq!(still["status"], "unknown");
    // dependent write on same device lease-conflicts
    let dep = approved(&mut e, &op, &ap, "dependent", json!([{"deviceId":d1,"wave":1}]), 100);
    let dep_run = e.ok("spine.run.start", json!({"sessionId":op,"changesetId":dep}));
    assert_eq!(dep_run["targets"][0]["errorCode"], "LEASE_CONFLICT", "{dep_run}");
    // human verdict releases lease
    let done = e.ok("spine.run.reconcile", json!({"sessionId":op,"runId":run["id"],
        "verdicts":{target_id:"succeeded"}}));
    assert_eq!(done["status"], "completed");
    let leases = e.ok("spine.lease.list", json!({"sessionId":op}));
    assert_eq!(leases["items"].as_array().unwrap().len(), 0);

    // recovery sweep: crash-after-intent + force expire => unknown, then verdict
    let crash = approved(&mut e, &op, &ap, "crash", json!([
        {"deviceId":d2,"wave":1,"payload":{"simulate":"crash-after-intent"}}]), 100);
    let run = e.ok("spine.run.start", json!({"sessionId":op,"changesetId":crash,
        "leaseTtlSeconds":3600}));
    assert_eq!(run["status"], "unknown");
    let sweep = e.ok("spine.reconcile", json!({"sessionId":admin,"force":true}));
    assert!(sweep["count"].as_i64().unwrap() >= 1, "{sweep}");
    let tid = run["targets"][0]["targetId"].as_str().unwrap().to_string();
    let done = e.ok("spine.run.reconcile", json!({"sessionId":op,"runId":run["id"],
        "verdicts":{tid:"failed"}}));
    assert_eq!(done["status"], "failed");

    // REST: spine:read/write scopes, approve never grantable, no approve route
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"api","enabled":true}));
    e.err("api.token.create", json!({"sessionId":admin,"name":"bad","scopes":["spine:approve"]}));
    let rw = e.ok("api.token.create", json!({"sessionId":admin,"name":"spine-rw",
        "scopes":["spine:read","spine:write"]}))["token"].as_str().unwrap().to_string();
    let ro_tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"spine-ro",
        "scopes":["spine:read"]}))["token"].as_str().unwrap().to_string();
    let list = e.http("GET", "/api/v1/spine/changesets", &ro_tok, json!({}), json!({}), None, None);
    assert_eq!(list["status"], 200, "{list}");
    assert!(!list["body"]["items"].as_array().unwrap().is_empty());
    let denied = e.http("POST", "/api/v1/spine/changesets", &ro_tok,
        json!({"title":"x","targets":[{"deviceId":d1}]}), json!({}), None, None);
    assert_eq!(denied["status"], 403, "{denied}");
    let created = e.http("POST", "/api/v1/spine/changesets", &rw,
        json!({"title":"rest cs","targets":[{"deviceId":d3}]}), json!({}), None, Some("rest-1"));
    assert_eq!(created["status"], 201, "{created}");
    let rest_id = created["body"]["id"].as_str().unwrap().to_string();
    let planned = e.http("POST", &format!("/api/v1/spine/changesets/{rest_id}/plan"),
        &rw, json!({}), json!({}), None, None);
    assert_eq!(planned["status"], 200, "{planned}");
    // run without approval + without idempotency key refused
    let no_key = e.http("POST", &format!("/api/v1/spine/changesets/{rest_id}/runs"),
        &rw, json!({}), json!({}), None, None);
    assert_eq!(no_key["status"], 422, "{no_key}");
    let unapproved = e.http("POST", &format!("/api/v1/spine/changesets/{rest_id}/runs"),
        &rw, json!({}), json!({}), None, Some("rest-run-1"));
    assert_eq!(unapproved["status"], 409, "{unapproved}");
    // approve has no REST route at all
    let no_route = e.http("POST", &format!("/api/v1/spine/changesets/{rest_id}/approve"),
        &rw, json!({}), json!({}), None, None);
    assert_eq!(no_route["status"], 404, "{no_route}");
    let drivers = e.ok("spine.driver.list", json!({"sessionId":ro}));
    assert_eq!(drivers["items"][0]["name"], "noop");
    assert_eq!(drivers["items"][0]["touchesDevices"], false);
}
