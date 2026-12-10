//! Qapp #31 E2E over the real stdio RPC: versioned definitions,
//! publish immutability, frozen deny-by-default inventory
//! projection, sandboxed Python (incl. escape attempts: network,
//! host files, /proc, writes outside /tmp, env, fork/memory/CPU,
//! stdout flood), $secretRef refusal, propose-only validation,
//! permissions, and the workflow qapp.run action.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Rpc {
    child: Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: u64,
    dir: std::path::PathBuf,
}

impl Rpc {
    fn new() -> Self {
        Self::with_env(&[])
    }
    fn with_env(extra: &[(&str, &str)]) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("molecule-assurance-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_molecule-engine"));
        cmd.env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        Rpc { child, stdin, reader, next_id: 1, dir }
    }
    fn api(&mut self, method: &str, params: Value) -> Result<Value, (String, String)> {
        let id = self.next_id;
        self.next_id += 1;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        let mut out = String::new();
        self.reader.read_line(&mut out).unwrap();
        assert!(!out.is_empty(), "engine closed stdout unexpectedly");
        let resp: Value = serde_json::from_str(&out).unwrap();
        let result = &resp["result"];
        if result["ok"] == true {
            Ok(result["data"].clone())
        } else {
            Err((
                result["error"]["code"].as_str().unwrap_or("?").to_string(),
                result["error"]["message"].as_str().unwrap_or("?").to_string(),
            ))
        }
    }
    fn ok(&mut self, method: &str, params: Value) -> Value {
        self.api(method, params)
            .unwrap_or_else(|e| panic!("{method} expected ok, got {}: {}", e.0, e.1))
    }
    fn err(&mut self, method: &str, params: Value) -> (String, String) {
        match self.api(method, params) {
            Ok(v) => panic!("{method} expected error, got ok: {v}"),
            Err(e) => e,
        }
    }
    fn admin(&mut self) -> String {
        self.ok(
            "auth.setupFirstAdmin",
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}),
        );
        let login = self.ok(
            "auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}),
        );
        login["sessionId"].as_str().unwrap().to_string()
    }
    fn user(&mut self, admin: &str, name: &str, role: &str) -> String {
        self.ok(
            "users.create",
            json!({"sessionId": admin, "username": name, "password": "correct-horse-battery", "displayName": name, "roles": [role]}),
        );
        let login = self.ok(
            "auth.login",
            json!({"username": name, "password": "correct-horse-battery"}),
        );
        login["sessionId"].as_str().unwrap().to_string()
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn spec(selector:&str,value:&str,expected:&str)->Value{json!({"target":{"selector":selector,"value":value},
 "observation":{"type":"device.status","provider":"inventory","field":"observed.status"},
 "assertion":{"operator":"equals","expected":expected},"freshnessSeconds":86400,"severity":"major","phase":"both"})}

#[test]
fn assurance_intent_checks_e2e(){
 let mut rpc=Rpc::new(); let admin=rpc.admin();
 // inventory group core: one up, one down
 for (name,status) in [("sw1","up"),("sw2","down")] {
   let it=rpc.ok("inventory.create",json!({"sessionId":admin,"kind":"switch","name":name,"site":"pune","declared":{"group":"core"}}));
   rpc.ok("inventory.observe",json!({"sessionId":admin,"id":it["id"],"observed":{"status":status,"hostname":name}}));
 }
 let def=rpc.ok("assurance.definition.create",json!({"sessionId":admin,"slug":"device-up","name":"Device up","intent":"device status up","spec":spec("group","core","up")}));
 assert_eq!(def["lifecycle"],"draft");
 // group run: sw2 down => fail, alert
 let run=rpc.ok("assurance.run",json!({"sessionId":admin,"id":"device-up"}));
 assert_eq!(run["verdict"],"fail"); assert_eq!(run["alert"],true);
 assert_eq!(run["results"].as_array().unwrap().len(),2);
 // single run passes
 let run=rpc.ok("assurance.run",json!({"sessionId":admin,"id":"device-up","target":{"selector":"single","value":"sw1"}}));
 assert_eq!(run["verdict"],"pass");
 // empty target unknown never pass
 let run=rpc.ok("assurance.run",json!({"sessionId":admin,"id":"device-up","target":{"selector":"group","value":"nope"}}));
 assert_eq!(run["verdict"],"unknown");
 // publish, edit mints v2 draft, v1 immutable
 rpc.ok("assurance.definition.publish",json!({"sessionId":admin,"id":"device-up"}));
 let edited=rpc.ok("assurance.definition.update",json!({"sessionId":admin,"id":"device-up","spec":spec("single","sw1","up")}));
 assert_eq!(edited["currentVersion"],2); assert_eq!(edited["lifecycle"],"draft");
 // dependency unknown blocks
 let mut dep=spec("single","sw1","up"); dep["dependsOn"]=json!(["device-up"]);
 rpc.ok("assurance.definition.create",json!({"sessionId":admin,"slug":"dep-check","name":"Dep","intent":"dep","spec":dep}));
 // device-up current v2 single sw1 passes, so dep passes; make failing dep target group
 let run=rpc.ok("assurance.run",json!({"sessionId":admin,"id":"dep-check","target":{"selector":"group","value":"core"}}));
 assert_eq!(run["verdict"],"unknown", "dependency group fail => unknown: {run}");
 // schedule + sweep (published only: publish dep-check, due in past via interval then sweep after forcing? create then sweep not due)
 rpc.ok("assurance.definition.publish",json!({"sessionId":admin,"id":"dep-check"}));
 let sched=rpc.ok("assurance.schedule.create",json!({"sessionId":admin,"definitionId":"dep-check","intervalSeconds":60}));
 assert_eq!(sched["items"].as_array().unwrap().len(),1);
 let sweep=rpc.ok("assurance.schedule.sweep",json!({"sessionId":admin}));
 assert_eq!(sweep["ran"].as_array().unwrap().len(),0);
 // history/trend + export/import
 let hist=rpc.ok("assurance.run.list",json!({"sessionId":admin,"definitionId":"device-up"}));
 assert!(hist["trend"]["fail"].as_i64().unwrap()>=1);
 let exp=rpc.ok("assurance.definition.export",json!({"sessionId":admin}));
 assert_eq!(exp["format"],"molecule-assurance/1");
 // catalogue check.run
 let cat=rpc.ok("workflow.catalog.get",json!({"sessionId":admin}));
 assert_eq!(cat["catalogueVersion"],8);
 assert!(cat["actions"].as_array().unwrap().iter().any(|a|a["type"]=="check.run"));
}
