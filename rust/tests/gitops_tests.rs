//! #82 GitOps local E2E: built-in Git intent -> spine changeset
//! (plan/submit) + local ITSM change -> approval gate (both) ->
//! execute -> verification/recovery. No external AWX/ServiceNow/
//! NetBox/Gitea: external drivers are refused in local mode.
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
    git_dir: std::path::PathBuf,
}
impl Rpc {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("mol-gitops-{}-{n}", std::process::id()));
        let git_dir = std::env::temp_dir().join(format!("mol-gitops-git-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&git_dir);
        std::fs::create_dir_all(&dir).unwrap();
        let worker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests").join("fake_relay_worker.py");
        let mut child = Command::new(env!("CARGO_BIN_EXE_molecule-engine"))
            .env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_GIT_DIR", &git_dir)
            .env("MOLECULE_LOG", "error")
            .env("MOLECULE_RELAY_WORKER", &worker)
            .env("MOLECULE_RELAY_PYTHON", "/usr/bin/python3")
            .env("FAKE_WORKER_STATE_FILE", dir.join("fake-device-state.txt"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        Rpc { child, stdin, reader, next_id: 1, dir, git_dir }
    }
    fn api(&mut self, method: &str, params: Value) -> Result<Value, (String, String)> {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(self.stdin, "{}", json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).unwrap();
        self.stdin.flush().unwrap();
        let mut out = String::new();
        self.reader.read_line(&mut out).unwrap();
        assert!(!out.is_empty(), "engine closed stdout unexpectedly");
        let resp: Value = serde_json::from_str(&out).unwrap();
        let result = &resp["result"];
        if result["ok"] == true {
            Ok(result["data"].clone())
        } else {
            Err((result["error"]["code"].as_str().unwrap_or("?").to_string(),
                 result["error"]["message"].as_str().unwrap_or("?").to_string()))
        }
    }
    fn marker(&self, suffix: &str) {
        std::fs::write(self.dir.join(format!("fake-device-state.txt.{suffix}")), "1").unwrap();
    }
    fn ok(&mut self, method: &str, params: Value) -> Value {
        self.api(method, params).unwrap_or_else(|e| panic!("{method} expected ok, got {}: {}", e.0, e.1))
    }
    fn err(&mut self, method: &str, params: Value) -> (String, String) {
        match self.api(method, params) {
            Ok(v) => panic!("{method} expected error, got ok: {v}"),
            Err(e) => e,
        }
    }
    fn admin(&mut self) -> String {
        self.ok("auth.setupFirstAdmin",
            json!({"username":"admin","password":"correct-horse-battery","enableMfa":false}));
        self.ok("auth.login", json!({"username":"admin","password":"correct-horse-battery"}))
            ["sessionId"].as_str().unwrap().to_string()
    }
    fn user(&mut self, admin: &str, name: &str, role: &str) -> String {
        self.ok("users.create", json!({"sessionId":admin,"username":name,
            "password":"correct-horse-battery","displayName":name,"roles":[role]}));
        self.ok("auth.login", json!({"username":name,"password":"correct-horse-battery"}))
            ["sessionId"].as_str().unwrap().to_string()
    }
    fn commit_intent(&mut self, admin: &str, path: &str, intent: Value) -> String {
        self.ok("git.consumer.commit", json!({
            "sessionId": admin, "slug": "intent", "branch": "main",
            "message": format!("intent {path}"),
            "files": [{"path": path, "content": intent.to_string()}]}))
            ["commit"].as_str().unwrap().to_string()
    }
    /// Approve BOTH gates: spine (ap1, SoD) + local ITSM change.
    fn approve_both(&mut self, op: &str, ap: &str, pipe: &Value) {
        let cs = self.ok("spine.changeset.get",
            json!({"sessionId":op,"id":pipe["changesetId"]}));
        assert_eq!(cs["status"], "pending_approval", "{cs}");
        self.ok("spine.changeset.approve", json!({"sessionId":ap,
            "id":pipe["changesetId"],"manifestHash":cs["manifestHash"]}));
        let ch = self.ok("itsm.change.get",
            json!({"sessionId":op,"id":pipe["itsmChangeId"]}));
        let ch = self.ok("itsm.change.requestApproval", json!({"sessionId":op,
            "id":ch["id"],"version":ch["version"],
            "policy":{"type":"single","deciders":["ap1"],"expiryMinutes":1440}}));
        assert_eq!(ch["approvalState"], "pending", "{ch}");
        let decided = self.ok("itsm.change.decideApproval", json!({"sessionId":ap,
            "id":ch["id"],"expectedVersion":1,"decision":"approve",
            "reason":"GitOps intent reviewed"}));
        assert_eq!(decided["approvalState"], "approved", "{decided}");
    }
}
impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_dir_all(&self.git_dir);
    }
}

#[test]
fn gitops_local_e2e() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    let ro = rpc.user(&admin, "ro1", "Read-Only");

    // Local SoT targets + built-in Git repo with intent v1.
    let site = rpc.ok("sot.site.create", json!({"sessionId":op,"slug":"pune-1",
        "name":"Pune 1","country":"IN"}))["id"].as_str().unwrap().to_string();
    for name in ["sw1", "sw2"] {
        rpc.ok("sot.device.create", json!({"sessionId":op,"siteId":site,"name":name}));
    }
    rpc.ok("git.repo.create", json!({"sessionId":admin,"slug":"intent",
        "displayName":"Intent"}));
    let sha1 = rpc.commit_intent(&admin, "intent.json", json!({
        "schemaVersion":1,"title":"Baseline noop change","driver":"noop",
        "targets":["sw1",{"device":"sw2","wave":2,"payload":{"simulate":"ok"}}],
        "vars":{"site":"pune-1"},"maxFailPercent":0}));

    // Pipeline create: read-only refused, operator ok, duplicate refused.
    rpc.err("gitops.pipeline.create", json!({"sessionId":ro,"name":"core",
        "repo":"intent","path":"intent.json","ref":"main"}));
    let pipe = rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"core",
        "repo":"intent","path":"intent.json","ref":"main"}));
    assert_eq!(pipe["status"], "idle");
    assert_eq!(pipe["localOnly"], true);
    rpc.err("gitops.pipeline.create", json!({"sessionId":op,"name":"core",
        "repo":"intent","path":"intent.json"}));

    // Reconcile: changeset planned+submitted, ITSM change linked,
    // stops at the approval gate.
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"core"}));
    assert_eq!(rec["status"], "awaiting_approval", "{rec}");
    assert_eq!(rec["commit"], sha1);
    assert_eq!(rec["idempotent"], false);
    let cs_id = rec["changesetId"].as_str().unwrap().to_string();
    let itsm_id = rec["itsmChangeId"].as_str().unwrap().to_string();
    let cs = rpc.ok("spine.changeset.get", json!({"sessionId":op,"id":cs_id}));
    assert_eq!(cs["status"], "pending_approval");
    assert_eq!(cs["driver"], "noop");
    assert_eq!(cs["targets"].as_array().unwrap().len(), 2);
    assert!(cs["manifestHash"].as_str().unwrap().len() == 64);
    let ch = rpc.ok("itsm.change.get", json!({"sessionId":op,"id":itsm_id}));
    assert!(ch["number"].as_str().unwrap().starts_with("CHG-"), "{ch}");
    assert_eq!(ch["lifecycleState"], "draft");

    // Execute refused before any approval.
    let (_, msg) = rpc.err("gitops.execute", json!({"sessionId":op,"id":"core"}));
    assert!(msg.contains("not approved"), "{msg}");

    // Idempotent re-reconcile: same commit+intent, no duplicates.
    let again = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"core"}));
    assert_eq!(again["idempotent"], true, "{again}");
    assert_eq!(again["changesetId"], cs_id);
    assert_eq!(again["itsmChangeId"], itsm_id);
    let all = rpc.ok("spine.changeset.list", json!({"sessionId":op,"limit":50}));
    assert_eq!(all["items"].as_array().unwrap().len(), 1, "{all}");

    // Spine approval alone is not enough: ITSM gate still blocks.
    rpc.ok("spine.changeset.approve", json!({"sessionId":ap,"id":cs_id,
        "manifestHash":cs["manifestHash"]}));
    let (_, msg) = rpc.err("gitops.execute", json!({"sessionId":op,"id":"core"}));
    assert!(msg.contains("ITSM"), "{msg}");
    let ch = rpc.ok("itsm.change.get", json!({"sessionId":op,"id":itsm_id}));
    rpc.ok("itsm.change.requestApproval", json!({"sessionId":op,"id":itsm_id,
        "version":ch["version"],
        "policy":{"type":"single","deciders":["ap1"],"expiryMinutes":1440}}));
    rpc.ok("itsm.change.decideApproval", json!({"sessionId":ap,"id":itsm_id,
        "expectedVersion":1,"decision":"approve","reason":"reviewed"}));
    let st = rpc.ok("gitops.status", json!({"sessionId":ro,"id":"core"}));
    assert_eq!(st["effectiveStatus"], "approved", "{st}");
    assert!(!st["events"].as_array().unwrap().is_empty());

    // Execute: spine run completes; no assurance configured, and
    // verification says so honestly instead of faking a pass.
    let done = rpc.ok("gitops.execute", json!({"sessionId":op,"id":"core"}));
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["run"]["status"], "completed");
    assert_eq!(done["verification"]["state"], "not-configured");

    // Changed intent (new commit): new changeset + ITSM change.
    // This one fails on sw1 -> recovery_required, never rollback.
    let sha2 = rpc.commit_intent(&admin, "intent.json", json!({
        "schemaVersion":1,"title":"Failing change","driver":"noop",
        "targets":[{"device":"sw1","payload":{"simulate":"fail"}}],
        "maxFailPercent":100}));
    assert_ne!(sha1, sha2);
    let rec2 = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"core"}));
    assert_eq!(rec2["status"], "awaiting_approval", "{rec2}");
    assert_eq!(rec2["commit"], sha2);
    assert_ne!(rec2["changesetId"].as_str().unwrap(), cs_id);
    assert_ne!(rec2["itsmChangeId"].as_str().unwrap(), itsm_id);
    rpc.approve_both(&op, &ap, &rec2);
    let failed = rpc.ok("gitops.execute", json!({"sessionId":op,"id":"core"}));
    assert_eq!(failed["status"], "recovery_required", "{failed}");
    assert_eq!(failed["run"]["status"], "failed");
    assert_eq!(failed["verification"]["state"], "failed");

    // External driver refused in local mode, clearly.
    rpc.commit_intent(&admin, "ext.json", json!({
        "schemaVersion":1,"title":"AWX change","driver":"awx-remote",
        "targets":["sw1"]}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"ext",
        "repo":"intent","path":"ext.json","ref":"main"}));
    let (_, msg) = rpc.err("gitops.reconcile", json!({"sessionId":op,"id":"ext"}));
    assert!(msg.contains("refused in local GitOps mode"), "{msg}");
    let ext = rpc.ok("gitops.pipeline.get", json!({"sessionId":op,"id":"ext"}));
    assert_eq!(ext["status"], "error");
    assert!(ext["changesetId"].is_null());

    // Unknown device name refused, no changeset created.
    rpc.commit_intent(&admin, "bad.json", json!({
        "schemaVersion":1,"title":"Bad target","driver":"noop",
        "targets":["no-such-device"]}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"bad",
        "repo":"intent","path":"bad.json","ref":"main"}));
    let (_, msg) = rpc.err("gitops.reconcile", json!({"sessionId":op,"id":"bad"}));
    assert!(msg.contains("not found in local SoT"), "{msg}");

    // List shows all three pipelines.
    let list = rpc.ok("gitops.pipeline.list", json!({"sessionId":ro}));
    assert_eq!(list["items"].as_array().unwrap().len(), 3, "{list}");
    assert_eq!(list["localOnly"], true);
}

#[test]
fn gitops_assurance_verification() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    let site = rpc.ok("sot.site.create", json!({"sessionId":op,"slug":"pune-1",
        "name":"Pune 1","country":"IN"}))["id"].as_str().unwrap().to_string();
    rpc.ok("sot.device.create", json!({"sessionId":op,"siteId":site,"name":"sw1"}));
    // Assurance check over observed inventory state (sw1 up).
    let it = rpc.ok("inventory.create", json!({"sessionId":admin,"kind":"switch",
        "name":"sw1","site":"pune","declared":{"group":"core"}}));
    rpc.ok("inventory.observe", json!({"sessionId":admin,"id":it["id"],
        "observed":{"status":"up","hostname":"sw1"}}));
    rpc.ok("assurance.definition.create", json!({"sessionId":admin,
        "slug":"device-up","name":"Device up","intent":"device status up",
        "spec":{"target":{"selector":"single","value":"sw1"},
                "observation":{"type":"device.status","provider":"inventory",
                               "field":"observed.status"},
                "assertion":{"operator":"equals","expected":"up"},
                "freshnessSeconds":86400,"severity":"major","phase":"post"}}));
    rpc.ok("git.repo.create", json!({"sessionId":admin,"slug":"intent",
        "displayName":"Intent"}));
    rpc.commit_intent(&admin, "intent.json", json!({
        "schemaVersion":1,"title":"Verified change","driver":"noop",
        "targets":["sw1"],"assurance":{"slug":"device-up"}}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"verified",
        "repo":"intent","path":"intent.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"verified"}));
    assert_eq!(rec["assuranceSlug"], "device-up", "{rec}");
    rpc.approve_both(&op, &ap, &rec);
    // Execute as admin (assurance:run + cmdb read holder).
    let done = rpc.ok("gitops.execute", json!({"sessionId":admin,"id":"verified"}));
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["verification"]["state"], "pass", "{done}");
    assert_eq!(done["verification"]["source"], "assurance");
    assert!(done["verification"]["assuranceRunId"].is_string());
}

#[test]
fn gitops_relay_apply_running_config_snapshot_fail_closed() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    let site = rpc.ok("sot.site.create", json!({"sessionId":op,"slug":"pune-1",
        "name":"Pune 1","country":"IN"}))["id"].as_str().unwrap().to_string();
    rpc.ok("sot.device.create", json!({"sessionId":op,"siteId":site,"name":"sw1"}));
    rpc.ok("git.repo.create", json!({"sessionId":admin,"slug":"intent",
        "displayName":"Intent"}));

    // relay-apply intent: runningConfig defaults ON.
    rpc.commit_intent(&admin, "device.json", json!({
        "schemaVersion":1,"title":"Set NTP on sw1","driver":"relay-apply",
        "targets":[{"device":"sw1","payload":{"apply":{
            "mode":"real","canary":true,
            "ops":[{"op":"set_ntp_server","address":"10.0.0.10"}]}}}],
        "maxFailPercent":0}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"device",
        "repo":"intent","path":"device.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"device"}));
    assert_eq!(rec["status"], "awaiting_approval", "{rec}");
    assert_eq!(rec["runningConfig"]["enabled"], true, "{rec}");
    assert_eq!(rec["runningConfig"]["path"], "devices/{device}/running-config.txt");
    let cs = rpc.ok("spine.changeset.get",
        json!({"sessionId":op,"id":rec["changesetId"]}));
    assert_eq!(cs["driver"], "relay-apply");
    rpc.approve_both(&op, &ap, &rec);

    // No CMDB CI named sw1 => pre-change snapshot cannot fetch.
    // Fail closed: recovery_required, unknown, device change NOT run.
    let out = rpc.ok("gitops.execute", json!({"sessionId":admin,"id":"device"}));
    assert_eq!(out["status"], "recovery_required", "{out}");
    assert_eq!(out["verification"]["state"], "unknown", "{out}");
    assert_eq!(out["runningConfig"]["pre"]["state"], "unknown", "{out}");
    assert!(out["runId"].is_null(), "{out}");
    let cs = rpc.ok("spine.changeset.get",
        json!({"sessionId":op,"id":rec["changesetId"]}));
    assert_eq!(cs["status"], "approved", "change must not have run: {cs}");

    // Invalid typed op refused at reconcile, before any approval.
    rpc.commit_intent(&admin, "badops.json", json!({
        "schemaVersion":1,"title":"Arbitrary CLI","driver":"relay-apply",
        "targets":[{"device":"sw1","payload":{"apply":{
            "mode":"real","canary":true,
            "ops":[{"op":"run_cli","command":"reload"}]}}}],
        "maxFailPercent":0}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"badops",
        "repo":"intent","path":"badops.json","ref":"main"}));
    let (_, msg) = rpc.err("gitops.reconcile", json!({"sessionId":op,"id":"badops"}));
    assert!(msg.contains("typed op"), "{msg}");

    // Snapshot commit layer: changed commits, unchanged does not
    // create an empty commit, secret-shaped content is refused.
    let cfg = "hostname sw1\ninterface Ethernet1\n description uplink\n";
    let c1 = rpc.ok("git.consumer.commit", json!({"sessionId":admin,
        "slug":"intent","branch":"main","message":"snapshot sw1",
        "files":[{"path":"devices/sw1/running-config.txt","content":cfg}]}));
    let c2 = rpc.ok("git.consumer.commit", json!({"sessionId":admin,
        "slug":"intent","branch":"main","message":"snapshot sw1 again",
        "files":[{"path":"devices/sw1/running-config.txt","content":cfg}]}));
    assert_eq!(c1["commit"], c2["commit"], "unchanged snapshot must not commit");
    let c3 = rpc.ok("git.consumer.commit", json!({"sessionId":admin,
        "slug":"intent","branch":"main","message":"snapshot sw1 changed",
        "files":[{"path":"devices/sw1/running-config.txt",
                  "content":"hostname sw1\nntp server 10.0.0.10\n"}]}));
    assert_ne!(c1["commit"], c3["commit"]);
    let (_, msg) = rpc.err("git.consumer.commit", json!({"sessionId":admin,
        "slug":"intent","branch":"main","message":"snapshot secret",
        "files":[{"path":"devices/sw1/running-config.txt",
                  "content":"hostname sw1\npassword=SuperSecretValue123\n"}]}));
    assert!(msg.contains("secret"), "{msg}");
}


fn vlan_lab(rpc: &mut Rpc, admin: &str, op: &str) -> (String, String) { vlan_lab_inner(rpc, admin, op, true) }
fn vlan_lab_inner(rpc: &mut Rpc, admin: &str, op: &str, baseline: bool) -> (String, String) {
    let site = rpc.ok("sot.site.create", json!({"sessionId":op,"slug":"pune-1",
        "name":"Pune 1","country":"IN"}))["id"].as_str().unwrap().to_string();
    let dev = rpc.ok("sot.device.create", json!({"sessionId":op,"siteId":site,
        "name":"switch01","managementIp":"172.24.23.6"}));
    rpc.ok("sot.tag.create", json!({"sessionId":op,"slug":"ull","name":"ULL"}));
    rpc.ok("sot.tag.assign", json!({"sessionId":op,"entityType":"device",
        "entityId":dev["id"],"slug":"ull"}));
    rpc.ok("git.repo.create", json!({"sessionId":admin,"slug":"intent",
        "displayName":"Intent"}));
    if baseline {
        rpc.ok("git.consumer.commit", json!({"sessionId":admin,
            "slug":"intent","branch":"main","message":"baseline switch01 running config",
            "files":[{"path":"devices/switch01/running-config.txt",
                      "content":"hostname switch01\n! baseline before VLAN scenario\n"}]}));
    }
    let ci = rpc.ok("itsm.cmdb.createCi", json!({"sessionId":op,"ciClass":"switch",
        "name":"switch01","ownerId":"op1","attributes":{"managementIp":"172.24.23.6"}}));
    let group = rpc.ok("relay.group.create", json!({"sessionId":admin,
        "name":"lab-switch01","rolloutStage":"canary","labOnly":true}));
    rpc.ok("relay.group.addMember", json!({"sessionId":admin,
        "groupId":group["id"],"ciId":ci["id"]}));
    let ep = rpc.ok("relay.endpoint.create", json!({"sessionId":admin,
        "ciId":ci["id"],"kind":"ssh","address":"172.24.23.6","port":22,
        "transport":"ssh","isPrimary":true}));
    rpc.ok("relay.device.setPlatformFacts", json!({"sessionId":admin,
        "ciId":ci["id"],"platform":"eos","platformVersion":"4.32",
        "model":"DRN-7050X","serial":"FAKE-1","source":"manual","confidence":"unverified"}));
    rpc.ok("relay.device.setCredential", json!({"sessionId":admin,
        "ciId":ci["id"],"endpointId":ep["id"],"kind":"password",
        "privilege":"read-only","username":"labuser","value":"lab-secret-password"}));
    rpc.ok("relay.hostkey.trust", json!({"sessionId":admin,"host":"172.24.23.6",
        "fingerprint":"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        "endpointId":ep["id"]}));
    rpc.ok("transport.settings.set", json!({"sessionId":admin,"confirm":true,
        "defaultMode":"real","killSwitch":false,
        "enabled":{"relayConfigApply":true},"reason":"gitops vlan test"}));
    (ci["id"].as_str().unwrap().to_string(), ep["id"].as_str().unwrap().to_string())
}

fn rfc3339(offset_secs: i64) -> String {
    // Civil-date conversion without chrono (tests stay std-only):
    // use the engine-visible format via a fixed known epoch anchor
    // is fragile, so shell out to date(1) which is present in CI.
    let out = Command::new("date")
        .args(["-u", "-d", &format!("@{}", std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64 + offset_secs),
            "+%Y-%m-%dT%H:%M:%SZ"])
        .output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

#[test]
fn gitops_add_user_vlan_scenario_local() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    let site = rpc.ok("sot.site.create", json!({"sessionId":op,"slug":"pune-1",
        "name":"Pune 1","country":"IN"}))["id"].as_str().unwrap().to_string();
    let dev = rpc.ok("sot.device.create", json!({"sessionId":op,"siteId":site,
        "name":"switch01","managementIp":"172.24.23.6"}));
    rpc.ok("sot.tag.create", json!({"sessionId":op,"slug":"ull","name":"ULL"}));
    rpc.ok("sot.tag.assign", json!({"sessionId":op,"entityType":"device",
        "entityId":dev["id"],"slug":"ull"}));
    rpc.ok("git.repo.create", json!({"sessionId":admin,"slug":"intent",
        "displayName":"Intent"}));
    // Baseline running config on main BEFORE the scenario starts.
    let baseline = rpc.ok("git.consumer.commit", json!({"sessionId":admin,
        "slug":"intent","branch":"main","message":"baseline switch01 running config",
        "files":[{"path":"devices/switch01/running-config.txt",
                  "content":"hostname switch01\n! baseline before VLAN scenario\n"}]}));
    // Lab Relay target named switch01 (CI) + transport flag on.
    let ci = rpc.ok("itsm.cmdb.createCi", json!({"sessionId":op,"ciClass":"switch",
        "name":"switch01","ownerId":"op1","attributes":{"managementIp":"172.24.23.6"}}));
    let group = rpc.ok("relay.group.create", json!({"sessionId":admin,
        "name":"lab-switch01","rolloutStage":"canary","labOnly":true}));
    rpc.ok("relay.group.addMember", json!({"sessionId":admin,
        "groupId":group["id"],"ciId":ci["id"]}));
    let ep = rpc.ok("relay.endpoint.create", json!({"sessionId":admin,
        "ciId":ci["id"],"kind":"ssh","address":"172.24.23.6","port":22,
        "transport":"ssh","isPrimary":true}));
    rpc.ok("relay.device.setPlatformFacts", json!({"sessionId":admin,
        "ciId":ci["id"],"platform":"eos","platformVersion":"4.32",
        "model":"DRN-7050X","serial":"FAKE-1","source":"manual","confidence":"unverified"}));
    rpc.ok("relay.device.setCredential", json!({"sessionId":admin,
        "ciId":ci["id"],"endpointId":ep["id"],"kind":"password",
        "privilege":"read-only","username":"labuser","value":"lab-secret-password"}));
    rpc.ok("relay.hostkey.trust", json!({"sessionId":admin,"host":"172.24.23.6",
        "fingerprint":"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        "endpointId":ep["id"]}));
    rpc.ok("transport.settings.set", json!({"sessionId":admin,"confirm":true,
        "defaultMode":"real","killSwitch":false,
        "enabled":{"relayConfigApply":true},"reason":"gitops vlan test"}));

    // Future-scheduled intent: reconcile reserves + PR, execute refused early.
    rpc.commit_intent(&admin, "vlan.json", json!({
        "schemaVersion":1,"title":"Add user VLAN on switch01","kind":"add-user-vlan",
        "device":"switch01","tag":"ull","vlanRange":[10,20],
        "scheduledStart":rfc3339(3600),"scheduledEnd":rfc3339(7200),
        "ciId":ci["id"],"endpointId":ep["id"]}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"vlan",
        "repo":"intent","path":"vlan.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"vlan"}));
    assert_eq!(rec["status"], "awaiting_approval", "{rec}");
    assert_eq!(rec["scenario"]["vlanId"], 15, "{rec}");
    assert_eq!(rec["scenario"]["prefix"], "10.0.15.0/24");
    assert_eq!(rec["scenario"]["reservation"]["status"], "draft");
    assert_eq!(rec["pr"]["state"], "open", "{rec}");
    let comment = rec["pr"]["comments"][0]["body"].as_str().unwrap();
    assert!(comment.contains("CHG-") && comment.contains("VLAN 15")
        && comment.contains("10.0.15.0/24") && comment.contains("inactive"), "{comment}");
    let vlans = rpc.ok("sot.vlan.list", json!({"sessionId":op,"limit":50}));
    assert_eq!(vlans["items"][0]["status"], "draft", "{vlans}");
    assert_eq!(vlans["items"][0]["vid"], 15);
    rpc.approve_both(&op, &ap, &rec);
    let (_, msg) = rpc.err("gitops.execute", json!({"sessionId":admin,"id":"vlan"}));
    assert!(msg.contains("scheduled implementation window starts"), "{msg}");

    // Due intent (new commit): conflict with existing reservation fails closed.
    rpc.commit_intent(&admin, "vlan2.json", json!({
        "schemaVersion":1,"title":"Add user VLAN again","kind":"add-user-vlan",
        "device":"switch01","tag":"ull","vlanRange":[10,20],
        "scheduledStart":rfc3339(-3600),"scheduledEnd":rfc3339(3600),
        "ciId":ci["id"],"endpointId":ep["id"]}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"vlan2",
        "repo":"intent","path":"vlan2.json","ref":"main"}));
    let (_, msg) = rpc.err("gitops.reconcile", json!({"sessionId":op,"id":"vlan2"}));
    assert!(msg.contains("already exists/reserved"), "{msg}");

    // Unknown tag allocation fails closed.
    rpc.commit_intent(&admin, "vlan3.json", json!({
        "schemaVersion":1,"title":"Bad tag","kind":"add-user-vlan",
        "device":"switch01","tag":"unknown-tag","vlanRange":[10,20],
        "scheduledStart":rfc3339(-3600),"scheduledEnd":rfc3339(3600)}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"vlan3",
        "repo":"intent","path":"vlan3.json","ref":"main"}));
    let (_, msg) = rpc.err("gitops.reconcile", json!({"sessionId":op,"id":"vlan3"}));
    assert!(msg.contains("does not carry tag") || msg.contains("allocation policy"), "{msg}");
    let _ = baseline;
}

#[test]
fn gitops_add_user_vlan_scenario_due_execute_and_finalize() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    let (ci_id, ep_id) = vlan_lab(&mut rpc, &admin, &op);
    rpc.commit_intent(&admin, "vlan.json", json!({
        "schemaVersion":1,"title":"Add user VLAN on switch01","kind":"add-user-vlan",
        "device":"switch01","tag":"ull","vlanRange":[10,20],
        "scheduledStart":rfc3339(-3600),"scheduledEnd":rfc3339(3600),
        "ciId":ci_id,"endpointId":ep_id}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"vlan",
        "repo":"intent","path":"vlan.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"vlan"}));
    assert_eq!(rec["scenario"]["vlanId"], 15, "{rec}");
    rpc.approve_both(&op, &ap, &rec);
    let done = rpc.ok("gitops.execute", json!({"sessionId":admin,"id":"vlan"}));
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["scenario"]["state"], "implemented-awaiting-verification", "{done}");
    assert_eq!(done["scenario"]["reservation"]["status"], "active");
    assert!(done["scenario"]["baseline"]["commit"].is_string(), "{done}");
    assert_eq!(done["scenario"]["checks"]["pre"]["passed"], true, "{done}");
    assert_eq!(done["scenario"]["checks"]["post"]["passed"], true, "{done}");
    let added = done["scenario"]["checks"]["post"]["diffBaselineToPost"]["added"]
        .as_array().unwrap();
    assert!(added.iter().any(|l| l.as_str().unwrap_or_default().contains("Vlan15")), "{done}");
    assert_eq!(done["pr"]["state"], "merged", "{done}");
    assert!(done["pr"]["mergeCommit"].is_string());
    let vlans = rpc.ok("sot.vlan.list", json!({"sessionId":op,"limit":50}));
    assert_eq!(vlans["items"][0]["status"], "active", "{vlans}");
    let prefixes = rpc.ok("sot.prefix.list", json!({"sessionId":op,"limit":50}));
    assert_eq!(prefixes["items"][0]["status"], "active", "{prefixes}");
    assert_eq!(prefixes["items"][0]["cidr"], "10.0.15.0/24");
    // Baseline file on main updated in place with VLAN config.
    let file = rpc.ok("git.file.get", json!({"sessionId":admin,"slug":"intent",
        "ref":"main","path":"devices/switch01/running-config.txt"}));
    let content = file["content"].as_str().unwrap_or_default();
    assert!(content.contains("interface Vlan15"), "{file}");
    assert!(content.contains("10.0.15.1"), "{file}");
    let ch = rpc.ok("itsm.change.get", json!({"sessionId":op,"id":done["itsmChangeId"]}));
    assert_eq!(ch["lifecycleState"], "executed", "{ch}");
    // Finalize by verifier != executor closes ticket (demo-approver
    // in live lab is Admin+Approver; here a second Admin).
    let ap2 = rpc.user(&admin, "ap2", "Admin");
    let fin = rpc.ok("gitops.finalize", json!({"sessionId":ap2,"id":"vlan"}));
    assert_eq!(fin["scenario"]["state"], "closed", "{fin}");
    let ch = rpc.ok("itsm.change.get", json!({"sessionId":op,"id":done["itsmChangeId"]}));
    assert_eq!(ch["lifecycleState"], "closed", "{ch}");
}

#[test]
fn gitops_vlan_postcheck_fail_auto_rollback() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    let (ci_id, ep_id) = vlan_lab(&mut rpc, &admin, &op);
    rpc.commit_intent(&admin, "vlan.json", json!({
        "schemaVersion":1,"title":"Add user VLAN on switch01","kind":"add-user-vlan",
        "device":"switch01","tag":"ull","vlanRange":[10,20],
        "scheduledStart":rfc3339(-3600),"scheduledEnd":rfc3339(3600),
        "ciId":ci_id,"endpointId":ep_id}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"vlan",
        "repo":"intent","path":"vlan.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"vlan"}));
    rpc.approve_both(&op, &ap, &rec);
    rpc.marker("fail-postcheck");
    let done = rpc.ok("gitops.execute", json!({"sessionId":admin,"id":"vlan"}));
    assert_eq!(done["status"], "rolled_back", "{done}");
    assert_eq!(done["scenario"]["state"], "rolled-back", "{done}");
    assert_eq!(done["scenario"]["reservation"]["status"], "draft");
    assert_eq!(done["scenario"]["rollback"]["vlanGone"], true, "{done}");
    assert_eq!(done["pr"]["state"], "open", "{done}");
    let vlans = rpc.ok("sot.vlan.list", json!({"sessionId":op,"limit":50}));
    assert_eq!(vlans["items"][0]["status"], "draft", "{vlans}");
    let ch = rpc.ok("itsm.change.get", json!({"sessionId":op,"id":done["itsmChangeId"]}));
    assert_ne!(ch["lifecycleState"], "closed", "{ch}");
}

#[test]
fn gitops_vlan_rollback_fail_recovery_required() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    let (ci_id, ep_id) = vlan_lab(&mut rpc, &admin, &op);
    rpc.commit_intent(&admin, "vlan.json", json!({
        "schemaVersion":1,"title":"Add user VLAN on switch01","kind":"add-user-vlan",
        "device":"switch01","tag":"ull","vlanRange":[10,20],
        "scheduledStart":rfc3339(-3600),"scheduledEnd":rfc3339(3600),
        "ciId":ci_id,"endpointId":ep_id}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"vlan",
        "repo":"intent","path":"vlan.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"vlan"}));
    rpc.approve_both(&op, &ap, &rec);
    rpc.marker("fail-postcheck");
    rpc.marker("fail-rollback");
    let done = rpc.ok("gitops.execute", json!({"sessionId":admin,"id":"vlan"}));
    assert_eq!(done["status"], "recovery_required", "{done}");
    assert_eq!(done["scenario"]["rollback"]["state"], "unknown", "{done}");
    assert_eq!(done["pr"]["state"], "open", "{done}");
}

#[test]
fn gitops_vlan_precheck_fail_no_push() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    // No baseline running config on main -> pre-check must fail.
    let (ci_id, ep_id) = vlan_lab_inner(&mut rpc, &admin, &op, false);
    rpc.commit_intent(&admin, "vlan.json", json!({
        "schemaVersion":1,"title":"Add user VLAN on switch01","kind":"add-user-vlan",
        "device":"switch01","tag":"ull","vlanRange":[10,20],
        "scheduledStart":rfc3339(-3600),"scheduledEnd":rfc3339(3600),
        "ciId":ci_id,"endpointId":ep_id}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"vlan",
        "repo":"intent","path":"vlan.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"vlan"}));
    rpc.approve_both(&op, &ap, &rec);
    let done = rpc.ok("gitops.execute", json!({"sessionId":admin,"id":"vlan"}));
    assert_eq!(done["status"], "precheck_failed", "{done}");
    assert_eq!(done["scenario"]["checks"]["pre"]["passed"], false, "{done}");
    assert_eq!(done["scenario"]["reservation"]["status"], "draft");
    assert_eq!(done["pr"]["state"], "open", "{done}");
    let vlans = rpc.ok("sot.vlan.list", json!({"sessionId":op,"limit":50}));
    assert_eq!(vlans["items"][0]["status"], "draft", "{vlans}");
}

#[test]
fn gitops_reconcile_after_snapshot_execute_idempotent() {
    // #95: pre/post running-config snapshot commits advance the
    // watched branch; re-reconcile must stay idempotent (same
    // changeset, no duplicate ITSM change), not double-fire.
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    let _ = vlan_lab(&mut rpc, &admin, &op);
    rpc.commit_intent(&admin, "device.json", json!({
        "schemaVersion":1,"title":"Set NTP on switch01","driver":"relay-apply",
        "targets":[{"device":"switch01","payload":{"apply":{
            "mode":"real","canary":true,
            "ops":[{"op":"set_ntp_server","address":"10.0.0.10"}]}}}],
        "maxFailPercent":0}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"device",
        "repo":"intent","path":"device.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"device"}));
    assert_eq!(rec["idempotent"], false, "{rec}");
    assert_eq!(rec["runningConfig"]["enabled"], true, "{rec}");
    let cs_id = rec["changesetId"].as_str().unwrap().to_string();
    let itsm_id = rec["itsmChangeId"].as_str().unwrap().to_string();
    rpc.approve_both(&op, &ap, &rec);
    let done = rpc.ok("gitops.execute", json!({"sessionId":admin,"id":"device"}));
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["runningConfig"]["pre"]["state"], "committed", "{done}");
    assert_eq!(done["runningConfig"]["post"]["state"], "committed", "{done}");
    // Stored commit tracked the post snapshot commit on main.
    assert_eq!(done["commit"], done["runningConfig"]["post"]["commit"], "{done}");
    assert_ne!(done["commit"], rec["commit"], "{done}");

    let again = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"device"}));
    assert_eq!(again["idempotent"], true, "{again}");
    assert_eq!(again["status"], "completed", "{again}");
    assert_eq!(again["changesetId"], cs_id, "{again}");
    assert_eq!(again["itsmChangeId"], itsm_id, "{again}");
    let all = rpc.ok("spine.changeset.list", json!({"sessionId":op,"limit":50}));
    assert_eq!(all["items"].as_array().unwrap().len(), 1, "{all}");
    let changes = rpc.ok("itsm.change.list", json!({"sessionId":op,"limit":50}));
    assert_eq!(changes["total"], 1, "{changes}");
}

#[test]
fn gitops_vlan_reconcile_after_completion_stays_completed() {
    // #95 scenario variant: snapshot + merge commits advance main;
    // re-reconcile after completion is idempotent, not a
    // SoT-conflict error flipping the pipeline to error.
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    let (ci_id, ep_id) = vlan_lab(&mut rpc, &admin, &op);
    rpc.commit_intent(&admin, "vlan.json", json!({
        "schemaVersion":1,"title":"Add user VLAN on switch01","kind":"add-user-vlan",
        "device":"switch01","tag":"ull","vlanRange":[10,20],
        "scheduledStart":rfc3339(-3600),"scheduledEnd":rfc3339(3600),
        "ciId":ci_id,"endpointId":ep_id}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"vlan",
        "repo":"intent","path":"vlan.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"vlan"}));
    let cs_id = rec["changesetId"].as_str().unwrap().to_string();
    let itsm_id = rec["itsmChangeId"].as_str().unwrap().to_string();
    rpc.approve_both(&op, &ap, &rec);
    let done = rpc.ok("gitops.execute", json!({"sessionId":admin,"id":"vlan"}));
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["pr"]["state"], "merged", "{done}");
    // Stored commit tracked the merge commit on main.
    assert_eq!(done["commit"], done["pr"]["mergeCommit"], "{done}");

    let again = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"vlan"}));
    assert_eq!(again["idempotent"], true, "{again}");
    assert_eq!(again["status"], "completed", "{again}");
    assert_eq!(again["changesetId"], cs_id, "{again}");
    assert_eq!(again["itsmChangeId"], itsm_id, "{again}");
    let all = rpc.ok("spine.changeset.list", json!({"sessionId":op,"limit":50}));
    assert_eq!(all["items"].as_array().unwrap().len(), 1, "{all}");
    let changes = rpc.ok("itsm.change.list", json!({"sessionId":op,"limit":50}));
    assert_eq!(changes["total"], 1, "{changes}");
}

#[test]
fn gitops_policy_shadow_logs_enforce_blocks() {
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ap = rpc.user(&admin, "ap1", "Approver");
    let site = rpc.ok("sot.site.create", json!({"sessionId":op,"slug":"pune-1",
        "name":"Pune 1","country":"IN"}))["id"].as_str().unwrap().to_string();
    rpc.ok("sot.device.create", json!({"sessionId":op,"siteId":site,"name":"sw1"}));
    rpc.ok("git.repo.create", json!({"sessionId":admin,"slug":"intent",
        "displayName":"Intent"}));

    // Default: shadow mode, starter bundle.
    let pol = rpc.ok("gitops.policy.get", json!({"sessionId":op}));
    assert_eq!(pol["mode"], "shadow", "{pol}");
    assert_eq!(pol["policyVersion"], "gitops-starter-v1", "{pol}");

    // Broken bundle refused at set time (validated by compiling).
    let (_, msg) = rpc.err("gitops.policy.set", json!({"sessionId":admin,
        "confirm":true,"bundle":"not rego {{{"}));
    assert!(msg.contains("policy"), "{msg}");
    // Operator cannot set policy (spine:admin required).
    rpc.err("gitops.policy.set", json!({"sessionId":op,"confirm":true,
        "mode":"enforce"}));

    // Custom deny-all bundle in shadow: decision logged, flow NOT blocked.
    let deny_all = "package molecule.gitops\ndefault allow := false\n\
        allow if { count(deny) == 0 }\n\
        deny contains \"test deny-all\" if { input.phase == \"reconcile\" }\n\
        deny contains \"test deny-all\" if { input.phase == \"execute\" }";
    let pol = rpc.ok("gitops.policy.set", json!({"sessionId":admin,
        "confirm":true,"mode":"shadow","bundle":deny_all}));
    assert!(pol["policyVersion"].as_str().unwrap().starts_with("custom-"), "{pol}");
    rpc.commit_intent(&admin, "intent.json", json!({
        "schemaVersion":1,"title":"Shadow noop","driver":"noop","targets":["sw1"]}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"core",
        "repo":"intent","path":"intent.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"core"}));
    assert_eq!(rec["status"], "awaiting_approval", "{rec}");
    assert_eq!(rec["policy"]["allow"], false, "{rec}");
    assert_eq!(rec["policy"]["mode"], "shadow");
    assert!(rec["policy"]["inputHash"].as_str().unwrap().len() == 64);
    rpc.approve_both(&op, &ap, &rec);
    let done = rpc.ok("gitops.execute", json!({"sessionId":op,"id":"core"}));
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done["policy"]["allow"], false, "{done}");
    // Decision journalled + visible on pipeline status.
    let st = rpc.ok("gitops.status", json!({"sessionId":op,"id":"core"}));
    assert_eq!(st["policy"]["allow"], false, "{st}");
    assert!(st["events"].as_array().unwrap().iter()
        .any(|e| e["event"] == "gitops.policy.decision"), "{st}");

    // Enforce mode: same bundle now blocks reconcile fail-closed,
    // no changeset created.
    rpc.ok("gitops.policy.set", json!({"sessionId":admin,"confirm":true,
        "mode":"enforce"}));
    rpc.commit_intent(&admin, "intent2.json", json!({
        "schemaVersion":1,"title":"Enforce noop","driver":"noop","targets":["sw1"]}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"core2",
        "repo":"intent","path":"intent2.json","ref":"main"}));
    let (_, msg) = rpc.err("gitops.reconcile", json!({"sessionId":op,"id":"core2"}));
    assert!(msg.contains("policy denied"), "{msg}");
    let pipe2 = rpc.ok("gitops.pipeline.get", json!({"sessionId":op,"id":"core2"}));
    assert!(pipe2["changesetId"].is_null(), "{pipe2}");
    assert_eq!(pipe2["policy"]["allow"], false, "{pipe2}");

    // Reset to starter + shadow: reconcile allowed again.
    let pol = rpc.ok("gitops.policy.set", json!({"sessionId":admin,
        "confirm":true,"mode":"shadow","bundle":null}));
    assert_eq!(pol["policyVersion"], "gitops-starter-v1", "{pol}");
    let rec2 = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"core2"}));
    assert_eq!(rec2["status"], "awaiting_approval", "{rec2}");
    assert_eq!(rec2["policy"]["allow"], true, "{rec2}");
}

#[test]
fn gitops_intent_editor_validate_commit_permission() {
    // #96: GUI intent editor RPCs — server validation reuses the
    // intent schema, commit lands in built-in Git as the caller,
    // protected main refuses Operator, read-only refused entirely.
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ro = rpc.user(&admin, "ro1", "Read-Only");
    let site = rpc.ok("sot.site.create", json!({"sessionId":op,"slug":"pune-1",
        "name":"Pune 1","country":"IN"}))["id"].as_str().unwrap().to_string();
    let dev = rpc.ok("sot.device.create", json!({"sessionId":op,"siteId":site,
        "name":"switch01","managementIp":"172.24.23.6"}));
    rpc.ok("sot.tag.create", json!({"sessionId":op,"slug":"ull","name":"ULL"}));
    rpc.ok("sot.tag.assign", json!({"sessionId":op,"entityType":"device",
        "entityId":dev["id"],"slug":"ull"}));
    rpc.ok("git.repo.create", json!({"sessionId":admin,"slug":"live-test",
        "displayName":"Live Test"}));
    rpc.ok("git.consumer.commit", json!({"sessionId":admin,"slug":"live-test",
        "branch":"main","message":"baseline",
        "files":[{"path":"devices/switch01/running-config.txt",
                  "content":"hostname switch01\n"}]}));
    let intent = json!({"schemaVersion":1,"title":"Add user VLAN on switch01",
        "kind":"add-user-vlan","device":"switch01","tag":"ull",
        "vlanRange":[10,20],"scheduledStart":rfc3339(3600),
        "scheduledEnd":rfc3339(7200),"ciId":"ci-1","endpointId":"ep-1",
        "runningConfig":{"enabled":true,
            "path":"devices/{device}/running-config.txt"}});
    // Validate: operator ok, summary carries allocation.
    let v = rpc.ok("gitops.intent.validate",
        json!({"sessionId":op,"intent":intent}));
    assert_eq!(v["valid"], true, "{v}");
    assert_eq!(v["vlanId"], 15);
    assert_eq!(v["prefix"], "10.0.15.0/24");
    // Invalid: bad tag, range outside 10-20, reversed window,
    // runningConfig off, unknown kind — all refused server-side.
    for bad in [
        json!({"kind":"add-user-vlan","title":"x","device":"switch01","tag":"nope",
            "vlanRange":[10,20],"scheduledStart":rfc3339(60),"scheduledEnd":rfc3339(120)}),
        json!({"kind":"add-user-vlan","title":"x","device":"switch01","tag":"ull",
            "vlanRange":[1,20],"scheduledStart":rfc3339(60),"scheduledEnd":rfc3339(120)}),
        json!({"kind":"add-user-vlan","title":"x","device":"switch01","tag":"ull",
            "vlanRange":[10,20],"scheduledStart":rfc3339(120),"scheduledEnd":rfc3339(60)}),
        json!({"kind":"add-user-vlan","title":"x","device":"switch01","tag":"ull",
            "vlanRange":[10,20],"scheduledStart":rfc3339(60),"scheduledEnd":rfc3339(120),
            "runningConfig":{"enabled":false}}),
        json!({"kind":"other","title":"x"}),
    ] {
        rpc.err("gitops.intent.validate", json!({"sessionId":op,"intent":bad}));
    }
    // Permission: read-only cannot validate or commit; operator
    // commit to protected main refused (git:admin required there).
    rpc.err("gitops.intent.validate", json!({"sessionId":ro,"intent":intent}));
    rpc.err("gitops.intent.commit", json!({"sessionId":ro,
        "repo":"live-test","intent":intent}));
    rpc.err("gitops.intent.commit", json!({"sessionId":op,
        "repo":"live-test","ref":"main","path":"intent.json","intent":intent}));
    // Admin commits: SHA returned, actor recorded, reconcile works
    // straight from the GUI-committed intent.
    let out = rpc.ok("gitops.intent.commit", json!({"sessionId":admin,
        "repo":"live-test","ref":"main","path":"intent.json","intent":intent}));
    assert_eq!(out["actor"], "admin", "{out}");
    assert_eq!(out["vlanId"], 15);
    let sha = out["commit"].as_str().unwrap().to_string();
    assert_eq!(sha.len(), 40, "{out}");
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"gui-vlan",
        "repo":"live-test","path":"intent.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"gui-vlan"}));
    assert_eq!(rec["status"], "awaiting_approval", "{rec}");
    assert_eq!(rec["commit"], sha, "{rec}");
    assert_eq!(rec["scenario"]["vlanId"], 15);
    assert_eq!(rec["scenario"]["reservation"]["status"], "draft");
}

#[test]
fn gitops_pr_list_get_comment_close() {
    // PR-lite API gap: orphan PRs could not be closed/commented.
    let mut rpc = Rpc::new();
    let admin = rpc.admin();
    let op = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let ro = rpc.user(&admin, "ro1", "Read-Only");
    let site = rpc.ok("sot.site.create", json!({"sessionId":op,"slug":"pune-1",
        "name":"Pune 1","country":"IN"}))["id"].as_str().unwrap().to_string();
    let dev = rpc.ok("sot.device.create", json!({"sessionId":op,"siteId":site,
        "name":"switch01","status":"active"}));
    rpc.ok("sot.tag.create", json!({"sessionId":op,"slug":"ull","name":"ULL"}));
    rpc.ok("sot.tag.assign", json!({"sessionId":op,"entityType":"device",
        "entityId":dev["id"],"slug":"ull"}));
    rpc.ok("git.repo.create", json!({"sessionId":admin,"slug":"live-test",
        "displayName":"Live Test"}));
    rpc.ok("git.consumer.commit", json!({"sessionId":admin,"slug":"live-test",
        "branch":"main","message":"baseline",
        "files":[{"path":"devices/switch01/running-config.txt",
                  "content":"hostname switch01\n"}]}));
    let intent = json!({"schemaVersion":1,"title":"Add user VLAN on switch01",
        "kind":"add-user-vlan","device":"switch01","tag":"ull",
        "vlanRange":[10,20],"scheduledStart":rfc3339(3600),
        "scheduledEnd":rfc3339(7200),"ciId":"ci-1","endpointId":"ep-1",
        "runningConfig":{"enabled":true,
            "path":"devices/{device}/running-config.txt"}});
    rpc.ok("gitops.intent.commit", json!({"sessionId":admin,
        "repo":"live-test","ref":"main","path":"intent.json","intent":intent}));
    rpc.ok("gitops.pipeline.create", json!({"sessionId":op,"name":"gui-vlan",
        "repo":"live-test","path":"intent.json","ref":"main"}));
    let rec = rpc.ok("gitops.reconcile", json!({"sessionId":op,"id":"gui-vlan"}));
    let number = rec["pr"]["number"].as_i64().unwrap();
    // list/get with read perm; comment/close need write.
    let list = rpc.ok("gitops.pr.list", json!({"sessionId":ro,"state":"open"}));
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    let got = rpc.ok("gitops.pr.get", json!({"sessionId":ro,"number":number}));
    assert_eq!(got["state"], "open");
    assert!(!got["comments"].as_array().unwrap().is_empty(), "{got}");
    rpc.err("gitops.pr.comment", json!({"sessionId":ro,"number":number,"body":"hi"}));
    rpc.err("gitops.pr.close", json!({"sessionId":ro,"number":number}));
    rpc.err("gitops.pr.list", json!({"sessionId":ro,"state":"bogus"}));
    let commented = rpc.ok("gitops.pr.comment", json!({"sessionId":op,
        "number":number,"body":"superseded by later PR"}));
    assert!(commented["comments"].as_array().unwrap().iter()
        .any(|c| c["body"] == "superseded by later PR"), "{commented}");
    let closed = rpc.ok("gitops.pr.close", json!({"sessionId":op,
        "number":number,"reason":"malformed intent, superseded"}));
    assert_eq!(closed["state"], "closed", "{closed}");
    assert!(closed["closedAt"].is_string());
    assert!(closed["comments"].as_array().unwrap().iter()
        .any(|c| c["body"].as_str().unwrap_or("").contains("malformed intent")), "{closed}");
    // Only open PRs close; closed list reflects it.
    rpc.err("gitops.pr.close", json!({"sessionId":op,"number":number}));
    let closed_list = rpc.ok("gitops.pr.list", json!({"sessionId":ro,"state":"closed"}));
    assert_eq!(closed_list["items"].as_array().unwrap().len(), 1);
}
