//! #83 T9 queen E2E: typed notification-only publish + dedupe,
//! subscriptions, claim lease/fencing, nack->DLQ->requeue,
//! bounded replay, kill switch, in-process producer, REST.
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
        let base = std::env::temp_dir().join(format!("mol-queen-{}", std::process::id()));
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
fn queen_t9_e2e() {
    let mut e = E::new();
    e.ok("auth.setupFirstAdmin", json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
    let admin = e.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
        ["sessionId"].as_str().unwrap().to_string();
    let operator = e.user(&admin, "op1", "Network Engineer-Operator");
    let readonly = e.user(&admin, "ro1", "Read-Only");

    let st = e.ok("queen.status", json!({"sessionId":readonly}));
    assert_eq!(st["notificationOnly"], true);
    assert_eq!(st["killSwitchEngaged"], false);
    assert_eq!(st["replayWindowDays"], 7);

    // Typed only: unregistered, queen.*, wildcard, imperative and
    // secret payloads all refused.
    e.err("queen.subscription.create", json!({"sessionId":operator,"name":"bad",
        "eventTypes":["nope.not.registered"]}));
    e.err("queen.subscription.create", json!({"sessionId":operator,"name":"bad",
        "eventTypes":["queen.event.published"]}));
    e.err("queen.subscription.create", json!({"sessionId":operator,"name":"bad",
        "eventTypes":["*"]}));
    e.err("queen.subscription.create", json!({"sessionId":readonly,"name":"bad",
        "eventTypes":["discovery.run.finished"]}));
    let sub = e.ok("queen.subscription.create", json!({"sessionId":operator,
        "name":"ops-notify","eventTypes":["discovery.run.finished","discovery.draft.created"],
        "maxAttempts":2}));
    let sub_id = sub["id"].as_str().unwrap().to_string();
    e.err("queen.subscription.create", json!({"sessionId":operator,"name":"ops-notify",
        "eventTypes":["discovery.run.finished"]}));

    e.err("queen.event.publish", json!({"sessionId":operator,
        "eventType":"discovery.run.finished","entityType":"discovery","entityId":"run-1",
        "dedupeKey":"k-cmd","payload":{"state":"completed","command":"reload"}}));
    e.err("queen.event.publish", json!({"sessionId":operator,
        "eventType":"discovery.run.finished","entityType":"discovery","entityId":"run-1",
        "dedupeKey":"k-secret","payload":{"state":"completed","note":"password=hunter2hunter2"}}));
    e.err("queen.event.publish", json!({"sessionId":readonly,
        "eventType":"discovery.run.finished","entityType":"discovery","entityId":"run-1",
        "dedupeKey":"k-ro","payload":{"state":"completed"}}));

    let ev = e.ok("queen.event.publish", json!({"sessionId":operator,
        "eventType":"discovery.run.finished","entityType":"discovery","entityId":"run-1",
        "dedupeKey":"run-1-finished","payload":{"state":"partial","discovered":1,"unknown":2}}));
    assert_eq!(ev["deduplicated"], false);
    assert!(ev["seq"].as_i64().unwrap() >= 1);
    // Dedupe: same key+payload returns existing, different payload conflicts.
    let dup = e.ok("queen.event.publish", json!({"sessionId":operator,
        "eventType":"discovery.run.finished","entityType":"discovery","entityId":"run-1",
        "dedupeKey":"run-1-finished","payload":{"state":"partial","discovered":1,"unknown":2}}));
    assert_eq!(dup["deduplicated"], true);
    assert_eq!(dup["id"], ev["id"]);
    e.err("queen.event.publish", json!({"sessionId":operator,
        "eventType":"discovery.run.finished","entityType":"discovery","entityId":"run-1",
        "dedupeKey":"run-1-finished","payload":{"state":"completed"}}));

    // Claim under lease; zombie token/worker cannot ack.
    let claimed = e.ok("queen.delivery.claim", json!({"sessionId":operator,
        "subscriptionId":sub_id,"workerId":"w1","limit":10,"leaseSeconds":60}));
    let items = claimed["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1, "{claimed}");
    let d = items[0].clone();
    assert_eq!(d["state"], "claimed");
    assert_eq!(d["attempts"], 1);
    assert_eq!(d["event"]["payload"]["state"], "partial");
    let token = d["fencingToken"].as_i64().unwrap();
    assert!(token >= 1);
    e.err("queen.delivery.ack", json!({"sessionId":operator,"deliveryId":d["id"],
        "workerId":"w1","fencingToken":token - 1}));
    e.err("queen.delivery.ack", json!({"sessionId":operator,"deliveryId":d["id"],
        "workerId":"w2","fencingToken":token}));
    // Second claim while leased: nothing.
    let again = e.ok("queen.delivery.claim", json!({"sessionId":operator,
        "subscriptionId":sub_id,"workerId":"w2","limit":10}));
    assert_eq!(again["items"].as_array().unwrap().len(), 0);

    // Nack -> pending; reclaim (fencing bumps); nack again -> DLQ.
    let nacked = e.ok("queen.delivery.nack", json!({"sessionId":operator,
        "deliveryId":d["id"],"workerId":"w1","fencingToken":token,"error":"consumer down"}));
    assert_eq!(nacked["state"], "pending");
    let claimed2 = e.ok("queen.delivery.claim", json!({"sessionId":operator,
        "subscriptionId":sub_id,"workerId":"w2","limit":10}));
    let d2 = claimed2["items"][0].clone();
    assert!(d2["fencingToken"].as_i64().unwrap() > token);
    // Old token is now a zombie.
    e.err("queen.delivery.ack", json!({"sessionId":operator,"deliveryId":d["id"],
        "workerId":"w1","fencingToken":token}));
    let dead = e.ok("queen.delivery.nack", json!({"sessionId":operator,
        "deliveryId":d2["id"],"workerId":"w2","fencingToken":d2["fencingToken"],
        "error":"still down"}));
    assert_eq!(dead["state"], "dead");
    let dlq = e.ok("queen.dlq.list", json!({"sessionId":readonly}));
    assert_eq!(dlq["items"].as_array().unwrap().len(), 1);
    // Requeue is admin + confirm.
    e.err("queen.dlq.requeue", json!({"sessionId":operator,"deliveryId":d["id"],"confirm":true}));
    let requeued = e.ok("queen.dlq.requeue", json!({"sessionId":admin,
        "deliveryId":d["id"],"confirm":true}));
    assert_eq!(requeued["state"], "pending");
    assert_eq!(requeued["attempts"], 0);
    let claimed3 = e.ok("queen.delivery.claim", json!({"sessionId":operator,
        "subscriptionId":sub_id,"workerId":"w1","limit":10}));
    let d3 = claimed3["items"][0].clone();
    let acked = e.ok("queen.delivery.ack", json!({"sessionId":operator,
        "deliveryId":d3["id"],"workerId":"w1","fencingToken":d3["fencingToken"]}));
    assert_eq!(acked["state"], "acked");

    // Bounded replay resets the acked delivery (generation bumps).
    e.err("queen.replay", json!({"sessionId":operator,"subscriptionId":sub_id,
        "fromSequence":0,"limit":101,"confirm":true}));
    let replay = e.ok("queen.replay", json!({"sessionId":operator,
        "subscriptionId":sub_id,"fromSequence":0,"limit":100,"confirm":true}));
    assert_eq!(replay["reset"], 1, "{replay}");
    assert_eq!(replay["windowDays"], 7);
    let pending = e.ok("queen.delivery.list", json!({"sessionId":readonly,"state":"pending"}));
    assert_eq!(pending["items"].as_array().unwrap().len(), 1);
    assert!(pending["items"][0]["generation"].as_i64().unwrap() >= 1);

    // Kill switch: claim/publish/replay refused; ack of in-flight ok.
    e.err("queen.killSwitch.set", json!({"sessionId":operator,"engaged":true,"confirm":true}));
    let killed = e.ok("queen.killSwitch.set", json!({"sessionId":admin,
        "engaged":true,"reason":"test","confirm":true}));
    assert_eq!(killed["killSwitchEngaged"], true);
    e.err("queen.delivery.claim", json!({"sessionId":operator,
        "subscriptionId":sub_id,"workerId":"w1"}));
    e.err("queen.event.publish", json!({"sessionId":operator,
        "eventType":"discovery.draft.created","entityType":"discovery","entityId":"draft-1",
        "dedupeKey":"draft-1","payload":{"state":"draft"}}));
    e.err("queen.replay", json!({"sessionId":operator,"subscriptionId":sub_id,
        "fromSequence":0,"confirm":true}));
    let cleared = e.ok("queen.killSwitch.set", json!({"sessionId":admin,
        "engaged":false,"confirm":true}));
    assert_eq!(cleared["killSwitchEngaged"], false);

    // In-process producer: a discovery scope create lands in the
    // outbox for a matching subscription without manual publish.
    let site = e.ok("sot.site.create", json!({"sessionId":operator,"slug":"lab-1","name":"Lab 1","country":"IN"}));
    let secret = e.ok("aaa.secrets.create", json!({"sessionId":admin,"name":"disc-ssh",
        "kind":"password","reference":"discovery/ssh","value":"fixture-pass"}));
    e.ok("queen.subscription.create", json!({"sessionId":operator,"name":"scope-watch",
        "eventTypes":["discovery.scope.created"]}));
    e.ok("discovery.scope.create", json!({"sessionId":operator,"name":"s1",
        "siteId":site["id"],"targets":["10.0.0.5"],
        "collectors":[{"kind":"ssh","port":22,"hostKeyPins":
            {"10.0.0.5":"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}}],
        "credentialRefs":[secret["id"]]}));
    let events = e.ok("queen.event.list", json!({"sessionId":readonly,
        "eventType":"discovery.scope.created"}));
    assert_eq!(events["items"].as_array().unwrap().len(), 1, "{events}");
    assert_eq!(events["items"][0]["producer"], "in-process");

    // Disabled subscription claims nothing.
    e.ok("queen.subscription.setEnabled", json!({"sessionId":operator,
        "id":sub_id,"enabled":false}));
    e.err("queen.delivery.claim", json!({"sessionId":operator,
        "subscriptionId":sub_id,"workerId":"w1"}));

    // REST read-only with queen:read; write/admin never grantable.
    e.ok("api.posture.set", json!({"sessionId":admin,"surface":"api","enabled":true}));
    let tok = e.ok("api.token.create", json!({"sessionId":admin,"name":"queen-read","scopes":["queen:read"]}));
    let token = tok["token"].as_str().unwrap().to_string();
    for path in ["/api/v1/queen/events", "/api/v1/queen/deliveries",
                 "/api/v1/queen/dlq", "/api/v1/queen/status"] {
        let list = e.http("GET", path, &token);
        assert_eq!(list["status"], 200, "{path}: {list}");
    }
    e.err("api.token.create", json!({"sessionId":admin,"name":"queen-write","scopes":["queen:write"]}));
    e.err("api.token.create", json!({"sessionId":admin,"name":"queen-admin","scopes":["queen:admin"]}));
}
