//! #78 S1 git core E2E over real stdio RPC + real git binary:
//! repo CRUD, consumer commits, protected main (Operator rejected,
//! Admin/system accepted), secret-scan reject, browse/diff/refs,
//! archive/delete quarantine, clone_info flag OFF, catalogue v8
//! git.read pin, backup bundle+manifest, search names only,
//! unavailable when MOLECULE_GIT_DIR unset, Approver has no git.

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
    fn new(with_git: bool) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("molecule-git-test-{}-{}", std::process::id(), n));
        let git_dir = std::env::temp_dir().join(format!("molecule-gitdir-test-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&git_dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_molecule-engine"));
        cmd.env("MOLECULE_DATA_DIR", &dir)
            .env("MOLECULE_LOG", "error")
            .env_remove("MOLECULE_GIT_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if with_git {
            cmd.env("MOLECULE_GIT_DIR", &git_dir);
        }
        let mut child = cmd.spawn().expect("spawn molecule-engine");
        let stdin = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        Rpc { child, stdin, reader, next_id: 1, dir, git_dir }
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
            json!({"username": "admin", "password": "correct-horse-battery", "enableMfa": false}));
        let login = self.ok("auth.login",
            json!({"username": "admin", "password": "correct-horse-battery"}));
        login["sessionId"].as_str().unwrap().to_string()
    }
    fn user(&mut self, admin: &str, name: &str, role: &str) -> String {
        self.ok("users.create",
            json!({"sessionId": admin, "username": name, "password": "correct-horse-battery",
                   "displayName": name, "roles": [role]}));
        let login = self.ok("auth.login",
            json!({"username": name, "password": "correct-horse-battery"}));
        login["sessionId"].as_str().unwrap().to_string()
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
fn git_unavailable_without_git_dir() {
    let mut rpc = Rpc::new(false);
    let admin = rpc.admin();
    let list = rpc.ok("git.repo.list", json!({"sessionId": admin}));
    assert_eq!(list["available"], false, "{list}");
    let (code, msg) = rpc.err("git.repo.create",
        json!({"sessionId": admin, "slug": "workflows", "displayName": "Workflows"}));
    assert!(msg.contains("unavailable"), "{code} {msg}");
}

#[test]
fn git_core_e2e() {
    let mut rpc = Rpc::new(true);
    let admin = rpc.admin();
    let operator = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let approver = rpc.user(&admin, "ap1", "Approver");
    let readonly = rpc.user(&admin, "ro1", "Read-Only");

    // Approver: no git permission at all.
    let (code, _) = rpc.err("git.repo.list", json!({"sessionId": approver}));
    assert_eq!(code, "PERMISSION_DENIED");
    // Operator/Read-Only cannot create (git:admin).
    rpc.err("git.repo.create", json!({"sessionId": operator, "slug": "nope-repo"}));
    rpc.err("git.repo.create", json!({"sessionId": readonly, "slug": "nope-repo"}));

    // Create + slug validation + duplicate.
    rpc.err("git.repo.create", json!({"sessionId": admin, "slug": "Bad Slug!"}));
    let created = rpc.ok("git.repo.create",
        json!({"sessionId": admin, "slug": "workflows", "displayName": "Workflows",
               "description": "workflow definitions"}));
    let repo = &created["repo"];
    assert_eq!(repo["slug"], "workflows");
    assert_eq!(repo["state"], "active");
    assert_eq!(repo["empty"], true);
    let repo_id = repo["id"].as_str().unwrap().to_string();
    assert!(rpc.git_dir.join("repos").join(format!("{repo_id}.git")).exists(),
        "bare repo must live under UUID id, never slug");
    assert!(!rpc.git_dir.join("repos").join("workflows.git").exists());
    rpc.err("git.repo.create", json!({"sessionId": admin, "slug": "workflows"}));

    // Protection seeded: main admin-only, operator never.
    let prot = rpc.ok("git.protection.list", json!({"sessionId": operator, "slug": "workflows"}));
    assert_eq!(prot["items"][0]["pattern"], "main");
    assert_eq!(prot["items"][0]["allowDirectPush"], "admin");

    // Operator direct-push main rejected even though fast-forward.
    let (_, msg) = rpc.err("git.consumer.commit", json!({
        "sessionId": operator, "slug": "workflows", "branch": "main",
        "message": "op to main",
        "files": [{"path": "a.txt", "content": "hello\n"}]}));
    assert!(msg.contains("protected"), "{msg}");
    // Operator claiming consumer fields does not become system.
    rpc.err("git.consumer.commit", json!({
        "sessionId": operator, "slug": "workflows", "branch": "main",
        "message": "sneaky", "consumerKind": "workflow", "consumerId": "wf1",
        "files": [{"path": "a.txt", "content": "hello\n"}]}));

    // Admin consumer commit to main (system-style mirror + pin).
    let commit = rpc.ok("git.consumer.commit", json!({
        "sessionId": admin, "slug": "workflows", "branch": "main",
        "message": "mirror wf v1", "consumerKind": "workflow", "consumerId": "wf1",
        "sourceVersion": "1",
        "files": [{"path": "defs/wf1.json", "content": "{\"name\":\"wf1\"}\n"},
                  {"path": "README.md", "content": "workflows repo\n"}]}));
    let sha1 = commit["commit"].as_str().unwrap().to_string();
    assert_eq!(sha1.len(), 40);
    assert_eq!(commit["state"], "completed");

    // Operator feature branch accepted.
    let feat = rpc.ok("git.consumer.commit", json!({
        "sessionId": operator, "slug": "workflows", "branch": "feature/x",
        "message": "feature change",
        "files": [{"path": "defs/wf1.json", "content": "{\"name\":\"wf1\",\"v\":2}\n"}]}));
    assert_eq!(feat["state"], "completed");

    // Secret-scan reject (whole commit, operation row recorded).
    let (_, msg) = rpc.err("git.consumer.commit", json!({
        "sessionId": admin, "slug": "workflows", "branch": "main",
        "message": "bad",
        "files": [{"path": "cfg.txt", "content": "password = hunter2hunter2\n"}]}));
    assert!(msg.contains("secret"), "{msg}");
    assert!(!msg.contains("hunter2"), "secret must never be echoed: {msg}");

    // Browse: tree/file/commits/diff/refs.
    let tree = rpc.ok("git.tree.list", json!({"sessionId": readonly, "slug": "workflows", "ref": "main"}));
    assert!(tree["entries"].as_array().unwrap().iter().any(|e| e["name"] == "defs"), "{tree}");
    let file = rpc.ok("git.file.get", json!({
        "sessionId": readonly, "slug": "workflows", "ref": sha1, "path": "defs/wf1.json"}));
    assert!(file["content"].as_str().unwrap().contains("wf1"));
    rpc.err("git.file.get", json!({
        "sessionId": readonly, "slug": "workflows", "ref": "main", "path": "../etc/passwd"}));
    rpc.err("git.tree.list", json!({
        "sessionId": readonly, "slug": "workflows", "ref": "no-such-branch"}));
    let commits = rpc.ok("git.commit.list", json!({"sessionId": operator, "slug": "workflows", "ref": "main"}));
    assert_eq!(commits["items"].as_array().unwrap().len(), 1);
    let detail = rpc.ok("git.commit.get", json!({"sessionId": operator, "slug": "workflows", "sha": sha1}));
    assert_eq!(detail["commit"]["sha"], sha1);
    // Second admin commit then diff.
    let commit2 = rpc.ok("git.consumer.commit", json!({
        "sessionId": admin, "slug": "workflows", "branch": "main",
        "message": "mirror wf v2", "consumerKind": "workflow", "consumerId": "wf1",
        "sourceVersion": "2",
        "files": [{"path": "defs/wf1.json", "content": "{\"name\":\"wf1\",\"v\":2}\n"}]}));
    let sha2 = commit2["commit"].as_str().unwrap().to_string();
    let diff = rpc.ok("git.diff.get", json!({
        "sessionId": operator, "slug": "workflows", "from": sha1, "to": sha2}));
    assert_eq!(diff["totalFiles"], 1, "{diff}");
    assert!(diff["patch"].as_str().unwrap().contains("wf1"));
    let refs = rpc.ok("git.ref.list", json!({"sessionId": operator, "slug": "workflows"}));
    let names: Vec<&str> = refs["items"].as_array().unwrap().iter()
        .filter_map(|r| r["shortName"].as_str()).collect();
    assert!(names.contains(&"main") && names.contains(&"feature/x"), "{names:?}");

    // Push operations recorded incl. rejected-secret/protected.
    let ops = rpc.ok("git.push_operations.list", json!({"sessionId": operator, "slug": "workflows"}));
    let results: Vec<&str> = ops["items"].as_array().unwrap().iter()
        .filter_map(|o| o["result"].as_str()).collect();
    assert!(results.contains(&"accepted"), "{results:?}");
    assert!(results.contains(&"rejected-secret"), "{results:?}");
    assert!(results.contains(&"rejected-protected"), "{results:?}");

    // Clone info: transport OFF honestly.
    let clone = rpc.ok("git.clone_info", json!({"sessionId": operator, "slug": "workflows"}));
    assert_eq!(clone["httpEnabled"], false);
    assert_eq!(clone["transportEnabled"], false);
    assert!(clone["cloneUrl"].is_null());

    // Catalogue v8 git.read pinned.
    let cat = rpc.ok("workflow.catalog.get", json!({"sessionId": admin}));
    assert_eq!(cat["catalogueVersion"], 8, "{cat}");
    assert!(cat["actions"].as_array().unwrap().iter().any(|a| a["type"] == "git.read"));

    // Search names only: slug/display findable, file content not.
    let found = rpc.ok("search.query", json!({
        "sessionId": admin, "query": "workflows", "recordTypes": ["git_repo"]}));
    assert!(found.to_string().contains("workflows"), "{found}");
    let leaked = rpc.ok("search.query", json!({
        "sessionId": admin, "query": "defs", "recordTypes": ["git_repo"]}));
    assert!(!leaked.to_string().contains("wf1.json"), "file names/contents must not leak: {leaked}");

    // Backup bundle + manifest + journal.
    let backup = rpc.ok("git.backup.create", json!({"sessionId": admin, "slug": "workflows"}));
    assert_eq!(backup["state"], "completed", "{backup}");
    assert_eq!(backup["repos"][0]["slug"], "workflows");
    assert_eq!(backup["repos"][0]["bundleSha256"].as_str().unwrap().len(), 64);
    let journal = backup["journalId"].as_str().unwrap().to_string();
    assert!(rpc.git_dir.join("bundles").join(&journal).join("manifest.json").exists());
    let backups = rpc.ok("git.backup.list", json!({"sessionId": admin}));
    assert_eq!(backups["items"][0]["state"], "completed");

    // Reconcile is a no-op success with no stuck operations.
    let rec = rpc.ok("git.reconcile", json!({"sessionId": admin}));
    assert!(rec["reconciled"].is_array());

    // Archive blocks writes; unarchive restores. Consumer-bound
    // repo cannot archive/delete.
    rpc.err("git.repo.archive", json!({"sessionId": admin, "slug": "workflows"}));
    let other = rpc.ok("git.repo.create",
        json!({"sessionId": admin, "slug": "scratch", "displayName": "Scratch"}));
    let scratch_id = other["repo"]["id"].as_str().unwrap().to_string();
    rpc.ok("git.consumer.commit", json!({
        "sessionId": admin, "slug": "scratch", "branch": "main", "message": "init",
        "files": [{"path": "x.txt", "content": "x\n"}]}));
    rpc.ok("git.repo.archive", json!({"sessionId": admin, "slug": "scratch"}));
    rpc.err("git.consumer.commit", json!({
        "sessionId": admin, "slug": "scratch", "branch": "main", "message": "no",
        "files": [{"path": "x.txt", "content": "y\n"}]}));
    rpc.ok("git.repo.unarchive", json!({"sessionId": admin, "slug": "scratch"}));

    // Delete needs typed slug; then quarantine dir, list hides it.
    rpc.err("git.repo.delete", json!({"sessionId": admin, "slug": "scratch", "confirmSlug": "wrong"}));
    let deleted = rpc.ok("git.repo.delete",
        json!({"sessionId": admin, "slug": "scratch", "confirmSlug": "scratch"}));
    assert_eq!(deleted["quarantined"], true);
    assert!(rpc.git_dir.join("quarantine-repos").join(format!("{scratch_id}.git")).exists());
    assert!(!rpc.git_dir.join("repos").join(format!("{scratch_id}.git")).exists());
    let list = rpc.ok("git.repo.list", json!({"sessionId": admin}));
    let slugs: Vec<&str> = list["items"].as_array().unwrap().iter()
        .filter_map(|r| r["slug"].as_str()).collect();
    assert_eq!(slugs, vec!["workflows"]);
}

#[test]
fn git_consumer_s3_e2e() {
    let mut rpc = Rpc::new(true);
    let admin = rpc.admin();
    let operator = rpc.user(&admin, "op1", "Network Engineer-Operator");
    let approver = rpc.user(&admin, "ap1", "Approver");
    let readonly = rpc.user(&admin, "ro1", "Read-Only");

    rpc.ok("git.repo.create",
        json!({"sessionId": admin, "slug": "artifacts", "displayName": "Artifacts"}));

    // Script: export before publish honestly refuses (no published
    // version); publish never depends on git.
    let script = rpc.ok("qapp.definition.create", json!({
        "sessionId": admin, "slug": "mirror-me", "name": "Mirror Me",
        "source": "def run(ctx, input):\n    return {\"v\": 1}\n"}));
    let script_id = script["id"].as_str().unwrap().to_string();
    let (_, msg) = rpc.err("git.consumer.export", json!({
        "sessionId": admin, "consumerKind": "script",
        "consumerId": script_id, "repo": "artifacts"}));
    assert!(msg.contains("no published"), "{msg}");
    rpc.ok("qapp.definition.publish", json!({"sessionId": admin, "id": script_id}));

    // Read-Only cannot export; Operator (git:write) can — the commit
    // itself is the system consumer commit to protected main.
    rpc.err("git.consumer.export", json!({
        "sessionId": readonly, "consumerKind": "script",
        "consumerId": script_id, "repo": "artifacts"}));
    let exported = rpc.ok("git.consumer.export", json!({
        "sessionId": operator, "consumerKind": "script",
        "consumerId": "mirror-me", "repo": "artifacts"}));
    assert_eq!(exported["state"], "mirrored", "{exported}");
    assert_eq!(exported["consumerId"], script_id);
    assert_eq!(exported["version"], 1);
    assert_eq!(exported["sourceVersion"], "1");
    let pin_sha = exported["pinnedCommit"].as_str().unwrap().to_string();
    assert_eq!(pin_sha.len(), 40);
    let source_path = format!("scripts/{script_id}/source.py");
    assert!(exported["paths"].as_array().unwrap().iter()
        .any(|p| p.as_str() == Some(source_path.as_str())), "{exported}");
    let file = rpc.ok("git.file.get", json!({
        "sessionId": readonly, "slug": "artifacts", "ref": pin_sha, "path": source_path}));
    assert!(file["content"].as_str().unwrap().contains("\"v\": 1"), "{file}");
    let meta = rpc.ok("git.file.get", json!({
        "sessionId": readonly, "slug": "artifacts", "ref": pin_sha,
        "path": format!("scripts/{script_id}/meta.json")}));
    assert!(meta["content"].as_str().unwrap().contains("\"version\": 1"), "{meta}");

    // Pins: mirrored, head == pin. Approver has no git at all.
    rpc.err("git.consumer.pins", json!({"sessionId": approver}));
    let pins = rpc.ok("git.consumer.pins", json!({"sessionId": readonly, "repo": "artifacts"}));
    assert_eq!(pins["total"], 1, "{pins}");
    assert_eq!(pins["items"][0]["state"], "mirrored");
    assert_eq!(pins["items"][0]["pinnedCommit"], pin_sha);
    assert_eq!(pins["items"][0]["headSha"], pin_sha);

    // Run of the exported version carries the pin.
    let run = rpc.ok("qapp.run", json!({
        "sessionId": admin, "id": script_id, "version": 1, "input": {}}));
    assert_eq!(run["pinnedCommit"], pin_sha, "{run}");
    assert_eq!(run["gitPin"]["sourceVersion"], "1");

    // Human commit moves main beyond the pin -> diverged (S4:
    // stored state flips + git.consumer.diverged emitted once,
    // DB version unchanged).
    let divergent = rpc.ok("git.consumer.commit", json!({
        "sessionId": admin, "slug": "artifacts", "branch": "main",
        "message": "human edit",
        "files": [{"path": source_path,
                   "content": "def run(ctx, input):\n    return {\"v\": 2}\n"}]}));
    let head_sha = divergent["commit"].as_str().unwrap().to_string();
    assert_ne!(head_sha, pin_sha);
    let pins = rpc.ok("git.consumer.pins", json!({"sessionId": operator}));
    let pin = pins["items"].as_array().unwrap().iter()
        .find(|p| p["consumerKind"] == "script").unwrap().clone();
    assert_eq!(pin["state"], "diverged", "{pin}");
    assert_eq!(pin["storedState"], "diverged");
    assert_eq!(pin["headSha"], head_sha);
    assert_eq!(pin["pinnedCommit"], pin_sha);

    // Import refuses branch names and short shas: pinned only.
    for bad in ["main", &pin_sha[..12]] {
        let (_, msg) = rpc.err("git.consumer.import_draft", json!({
            "sessionId": admin, "consumerKind": "script",
            "consumerId": script_id, "repo": "artifacts",
            "path": source_path, "commitSha": bad}));
        assert!(msg.contains("pinned"), "{bad}: {msg}");
    }

    // Import from the pinned commit mints a DRAFT v2; published v1
    // is untouched and nothing is auto-published.
    let imported = rpc.ok("git.consumer.import_draft", json!({
        "sessionId": admin, "consumerKind": "script",
        "consumerId": script_id, "repo": "artifacts",
        "path": source_path, "commitSha": pin_sha}));
    assert_eq!(imported["draft"], true, "{imported}");
    assert_eq!(imported["published"], false);
    assert_eq!(imported["version"], 2);
    let def = rpc.ok("qapp.definition.get", json!({"sessionId": admin, "id": script_id}));
    assert_eq!(def["lifecycle"], "draft");
    assert_eq!(def["currentVersion"], 2);
    let versions = def["versions"].as_array().unwrap();
    let v1 = versions.iter().find(|v| v["version"] == 1).unwrap();
    let v2 = versions.iter().find(|v| v["version"] == 2).unwrap();
    assert!(!v1["publishedAt"].is_null(), "v1 stays published: {v1}");
    assert!(v2["publishedAt"].is_null(), "v2 is draft only: {v2}");
    assert!(v2["source"].as_str().unwrap().contains("\"v\": 1"), "{v2}");

    // Import with no consumerId creates a new draft definition.
    let created = rpc.ok("git.consumer.import_draft", json!({
        "sessionId": admin, "consumerKind": "script",
        "repo": "artifacts", "path": source_path,
        "commitSha": head_sha, "name": "Imported Copy"}));
    assert_eq!(created["created"], true, "{created}");
    assert_eq!(created["slug"], "imported-copy");
    let copy = rpc.ok("qapp.definition.get",
        json!({"sessionId": admin, "id": created["consumerId"]}));
    assert_eq!(copy["lifecycle"], "draft");
    assert!(copy["versions"][0]["source"].as_str().unwrap().contains("\"v\": 2"));

    // Check consumer: publish, export, pin, import draft.
    let check = rpc.ok("assurance.definition.create", json!({
        "sessionId": admin, "slug": "mirror-check", "name": "Mirror Check",
        "intent": "device up",
        "spec": {"target": {"selector": "all"},
                 "observation": {"provider": "inventory", "type": "device.state",
                                 "field": "observed.status"},
                 "assertion": {"operator": "exists"}}}));
    let check_id = check["id"].as_str().unwrap().to_string();
    rpc.ok("assurance.definition.publish", json!({"sessionId": admin, "id": check_id}));
    let check_export = rpc.ok("git.consumer.export", json!({
        "sessionId": admin, "consumerKind": "check",
        "consumerId": check_id, "repo": "artifacts"}));
    assert_eq!(check_export["state"], "mirrored", "{check_export}");
    let check_pin = check_export["pinnedCommit"].as_str().unwrap().to_string();
    let check_import = rpc.ok("git.consumer.import_draft", json!({
        "sessionId": admin, "consumerKind": "check",
        "consumerId": check_id, "repo": "artifacts",
        "path": format!("checks/{check_id}/spec.json"), "commitSha": check_pin}));
    assert_eq!(check_import["version"], 2, "{check_import}");
    assert_eq!(check_import["published"], false);
    let check_def = rpc.ok("assurance.definition.get",
        json!({"sessionId": admin, "id": check_id}));
    assert_eq!(check_def["lifecycle"], "draft");
    assert_eq!(check_def["currentVersion"], 2);

    // Workflow consumer: export works; import is honestly
    // unsupported (no draft lifecycle) and creates no version.
    let wf_export = rpc.ok("git.consumer.export", json!({
        "sessionId": admin, "consumerKind": "workflow",
        "consumerId": "wf-scheduled-config-backup", "repo": "artifacts",
        "version": 1}));
    assert_eq!(wf_export["state"], "mirrored", "{wf_export}");
    let wf_pin = wf_export["pinnedCommit"].as_str().unwrap().to_string();
    let (_, msg) = rpc.err("git.consumer.import_draft", json!({
        "sessionId": admin, "consumerKind": "workflow",
        "consumerId": "wf-scheduled-config-backup", "repo": "artifacts",
        "path": "workflows/wf-scheduled-config-backup/definition.json",
        "commitSha": wf_pin}));
    assert!(msg.contains("unsupported"), "{msg}");
    let wf = rpc.ok("workflow.definition.get",
        json!({"sessionId": admin, "id": "wf-scheduled-config-backup"}));
    assert_eq!(wf["version"], 1, "{wf}");

    // Failed export degrades the existing pin (kept commit, honest
    // error); explicit re-export of v1 mirrors again.
    rpc.err("git.consumer.export", json!({
        "sessionId": admin, "consumerKind": "script",
        "consumerId": "mirror-me", "repo": "artifacts", "version": 99}));
    let pins = rpc.ok("git.consumer.pins",
        json!({"sessionId": admin, "consumerKind": "script"}));
    let pin = pins["items"].as_array().unwrap().iter()
        .find(|p| p["consumerId"] == script_id).unwrap().clone();
    assert_eq!(pin["state"], "degraded", "{pin}");
    assert_eq!(pin["pinnedCommit"], pin_sha, "degraded keeps previous pin");
    let re_export = rpc.ok("git.consumer.export", json!({
        "sessionId": admin, "consumerKind": "script",
        "consumerId": script_id, "repo": "artifacts", "version": 1}));
    assert_eq!(re_export["state"], "mirrored", "{re_export}");
    let pins = rpc.ok("git.consumer.pins",
        json!({"sessionId": admin, "consumerKind": "script"}));
    let pin = pins["items"].as_array().unwrap().iter()
        .find(|p| p["consumerId"] == script_id).unwrap().clone();
    assert_eq!(pin["state"], "mirrored", "{pin}");
    assert_eq!(pin["headSha"], pin["pinnedCommit"]);
}

#[test]
fn git_s4_restore_gc_quarantine_diverged_e2e() {
    let mut rpc = Rpc::new(true);
    let admin = rpc.admin();
    let operator = rpc.user(&admin, "op1", "Network Engineer-Operator");

    let created = rpc.ok("git.repo.create",
        json!({"sessionId": admin, "slug": "restore-me", "displayName": "Restore Me"}));
    let repo_id = created["repo"]["id"].as_str().unwrap().to_string();
    rpc.ok("git.repo.create",
        json!({"sessionId": admin, "slug": "empty-repo", "displayName": "Empty"}));
    let c1 = rpc.ok("git.consumer.commit", json!({
        "sessionId": admin, "slug": "restore-me", "branch": "main",
        "message": "mirror v1", "consumerKind": "workflow", "consumerId": "wf-restore",
        "sourceVersion": "1",
        "files": [{"path": "defs/a.json", "content": "{\"v\":1}\n"}]}));
    let pin_sha = c1["commit"].as_str().unwrap().to_string();
    rpc.ok("git.consumer.commit", json!({
        "sessionId": operator, "slug": "restore-me", "branch": "feature/x",
        "message": "feature", "files": [{"path": "defs/b.json", "content": "{}\n"}]}));

    // gc (Admin only), sizes reported.
    rpc.err("git.gc", json!({"sessionId": operator, "slug": "restore-me"}));
    let gc = rpc.ok("git.gc", json!({"sessionId": admin, "slug": "restore-me"}));
    assert_eq!(gc["items"][0]["outcome"], "completed", "{gc}");
    assert!(gc["items"][0]["sizeAfterBytes"].as_i64().unwrap() > 0);

    // Diverged event: human commit moves main beyond the pin ->
    // exactly one event per transition (dedup), stored state flips.
    let diverged_count = |rpc: &mut Rpc| -> i64 {
        let ev = rpc.ok("events.list", json!({
            "sessionId": admin, "eventType": "git.consumer.diverged", "limit": 50}));
        ev["total"].as_i64().unwrap_or_else(|| {
            ev["items"].as_array().map(|a| a.len() as i64).unwrap_or(-1)
        })
    };
    assert_eq!(diverged_count(&mut rpc), 0);
    rpc.ok("git.consumer.commit", json!({
        "sessionId": admin, "slug": "restore-me", "branch": "main",
        "message": "human edit", "files": [{"path": "defs/a.json", "content": "{\"v\":2}\n"}]}));
    assert_eq!(diverged_count(&mut rpc), 1, "push completion emits diverged once");
    let pins = rpc.ok("git.consumer.pins", json!({"sessionId": admin, "repo": "restore-me"}));
    assert_eq!(pins["items"][0]["state"], "diverged", "{pins}");
    assert_eq!(pins["items"][0]["storedState"], "diverged");
    assert_eq!(pins["items"][0]["pinnedCommit"], pin_sha);
    // Pins-read detection is deduped: no second event for same head.
    rpc.ok("git.consumer.pins", json!({"sessionId": admin}));
    assert_eq!(diverged_count(&mut rpc), 1);
    // Head moves again -> a new transition event.
    rpc.ok("git.consumer.commit", json!({
        "sessionId": admin, "slug": "restore-me", "branch": "main",
        "message": "human edit 2", "files": [{"path": "defs/a.json", "content": "{\"v\":3}\n"}]}));
    assert_eq!(diverged_count(&mut rpc), 2);

    // Backup all repos (incl. empty), capture ref map.
    let refs_before = rpc.ok("git.ref.list", json!({"sessionId": admin, "slug": "restore-me"}));
    let backup = rpc.ok("git.backup.create", json!({"sessionId": admin}));
    assert_eq!(backup["state"], "completed", "{backup}");
    assert_eq!(backup["repos"].as_array().unwrap().len(), 2);
    let journal = backup["journalId"].as_str().unwrap().to_string();
    let backups = rpc.ok("git.backup.list", json!({"sessionId": admin}));
    assert_eq!(backups["items"][0]["restorable"], true, "{backups}");

    // Restore drill: wipe the live repo dir, plant an orphan dir.
    let repo_dir = rpc.git_dir.join("repos").join(format!("{repo_id}.git"));
    std::fs::remove_dir_all(&repo_dir).unwrap();
    let orphan = rpc.git_dir.join("repos")
        .join("11111111-2222-3333-4444-555555555555.git");
    std::fs::create_dir_all(&orphan).unwrap();
    std::fs::write(orphan.join("junk"), b"orphan").unwrap();

    // Typed confirm + Admin enforced.
    rpc.err("git.backup.restore", json!({
        "sessionId": admin, "journalId": journal, "confirm": "yes"}));
    rpc.err("git.backup.restore", json!({
        "sessionId": operator, "journalId": journal, "confirm": "RESTORE"}));
    let restored = rpc.ok("git.backup.restore", json!({
        "sessionId": admin, "journalId": journal, "confirm": "RESTORE"}));
    assert_eq!(restored["state"], "completed", "{restored}");
    assert_eq!(restored["restored"], 2);
    assert_eq!(restored["failed"], 0);
    assert!(restored["quarantinedOrphans"].as_array().unwrap()
        .iter().any(|o| o.as_str().unwrap_or_default().contains("11111111")), "{restored}");
    assert!(!orphan.exists(), "orphan quarantined, never adopted");
    assert!(rpc.git_dir.join("quarantine-repos")
        .join("orphan-11111111-2222-3333-4444-555555555555.git").exists());
    // fsck + ref-map equality + content + pin restored.
    let fsck = Command::new("git").arg("--git-dir").arg(&repo_dir)
        .args(["fsck", "--full"]).output().unwrap();
    assert!(fsck.status.success(), "fsck: {}", String::from_utf8_lossy(&fsck.stderr));
    let refs_after = rpc.ok("git.ref.list", json!({"sessionId": admin, "slug": "restore-me"}));
    let norm = |v: &Value| {
        let mut rows: Vec<(String, String)> = v["items"].as_array().unwrap().iter()
            .map(|r| (r["name"].as_str().unwrap_or_default().to_string(),
                      r["sha"].as_str().unwrap_or_default().to_string())).collect();
        rows.sort();
        rows
    };
    assert_eq!(norm(&refs_before), norm(&refs_after));
    let file = rpc.ok("git.file.get", json!({
        "sessionId": admin, "slug": "restore-me", "ref": "main", "path": "defs/a.json"}));
    assert!(file["content"].as_str().unwrap().contains("\"v\":3"), "{file}");
    let pins = rpc.ok("git.consumer.pins", json!({"sessionId": admin, "repo": "restore-me"}));
    assert_eq!(pins["items"][0]["pinnedCommit"], pin_sha, "{pins}");
    let prot = rpc.ok("git.protection.list", json!({"sessionId": admin, "slug": "restore-me"}));
    assert_eq!(prot["items"][0]["pattern"], "main", "{prot}");
    // Restore journal recorded completed.
    let journals = rpc.ok("git.backup.list", json!({"sessionId": admin}));
    assert!(journals["items"].as_array().unwrap().iter()
        .any(|j| j["kind"] == "restore" && j["state"] == "completed"), "{journals}");

    // Mismatched manifest refused; force + typed confirm overrides.
    let b2 = rpc.ok("git.backup.create", json!({"sessionId": admin, "slug": "restore-me"}));
    let j2 = b2["journalId"].as_str().unwrap().to_string();
    let manifest_path = rpc.git_dir.join("bundles").join(&j2).join("manifest.json");
    let mut text = std::fs::read_to_string(&manifest_path).unwrap();
    text.push('\n');
    std::fs::write(&manifest_path, text).unwrap();
    let (_, msg) = rpc.err("git.backup.restore", json!({
        "sessionId": admin, "journalId": j2, "confirm": "RESTORE"}));
    assert!(msg.contains("mismatched"), "{msg}");
    let forced = rpc.ok("git.backup.restore", json!({
        "sessionId": admin, "journalId": j2, "confirm": "RESTORE", "force": true}));
    assert_eq!(forced["forced"], true, "{forced}");
    assert_eq!(forced["state"], "completed");

    // Bundle tamper: integrity failure, explicit partial, no swap.
    let b3 = rpc.ok("git.backup.create", json!({"sessionId": admin, "slug": "restore-me"}));
    let j3 = b3["journalId"].as_str().unwrap().to_string();
    let bundle_path = rpc.git_dir.join("bundles").join(&j3)
        .join(format!("{repo_id}.bundle"));
    let mut bytes = std::fs::read(&bundle_path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(&bundle_path, bytes).unwrap();
    let partial = rpc.ok("git.backup.restore", json!({
        "sessionId": admin, "journalId": j3, "confirm": "RESTORE", "force": true}));
    assert_eq!(partial["state"], "partial", "{partial}");
    assert_eq!(partial["failed"], 1);
    assert!(partial["outcomes"][0]["reason"].as_str().unwrap()
        .contains("sha256"), "{partial}");
    // Live repo untouched by the refused swap.
    let file = rpc.ok("git.file.get", json!({
        "sessionId": admin, "slug": "restore-me", "ref": "main", "path": "defs/a.json"}));
    assert!(file["content"].as_str().unwrap().contains("\"v\":3"));

    // Quarantine list + purge: retention keeps, selected purges.
    rpc.ok("git.repo.create", json!({"sessionId": admin, "slug": "scratch2"}));
    rpc.ok("git.consumer.commit", json!({
        "sessionId": admin, "slug": "scratch2", "branch": "main",
        "message": "init", "files": [{"path": "x.txt", "content": "x\n"}]}));
    rpc.ok("git.repo.delete", json!({
        "sessionId": admin, "slug": "scratch2", "confirmSlug": "scratch2"}));
    rpc.err("git.quarantine.list", json!({"sessionId": operator}));
    let q = rpc.ok("git.quarantine.list", json!({"sessionId": admin}));
    assert!(q["items"].as_array().unwrap().iter()
        .any(|i| i["kind"] == "repo" && i["slug"] == "scratch2"), "{q}");
    rpc.err("git.quarantine.purge", json!({
        "sessionId": admin, "confirm": "yes", "olderThanDays": 0}));
    let kept = rpc.ok("git.quarantine.purge", json!({
        "sessionId": admin, "confirm": "PURGE", "olderThanDays": 30}));
    assert!(!kept["purged"].as_array().unwrap().iter()
        .any(|i| i["slug"] == "scratch2"), "retention keeps fresh quarantine: {kept}");
    // Active repo cannot be purge-selected.
    rpc.err("git.quarantine.purge", json!({
        "sessionId": admin, "confirm": "PURGE", "slug": "restore-me"}));
    let purged = rpc.ok("git.quarantine.purge", json!({
        "sessionId": admin, "confirm": "PURGE", "slug": "scratch2"}));
    assert!(purged["purged"].as_array().unwrap().iter()
        .any(|i| i["slug"] == "scratch2"), "{purged}");
    let q = rpc.ok("git.quarantine.list", json!({"sessionId": admin}));
    assert!(!q["items"].as_array().unwrap().iter()
        .any(|i| i["slug"] == "scratch2"), "{q}");
    // Stale receive-quarantine dir purged at olderThanDays=0.
    let stale = rpc.git_dir.join("receive-quarantine").join("stale-op");
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("pack"), b"junk").unwrap();
    let purged = rpc.ok("git.quarantine.purge", json!({
        "sessionId": admin, "confirm": "PURGE", "olderThanDays": 0}));
    assert!(purged["purged"].as_array().unwrap().iter()
        .any(|i| i["kind"] == "receive" && i["name"] == "stale-op"), "{purged}");
    assert!(!stale.exists());

    // Reconcile drives the gc --auto tick and reports it.
    let rec = rpc.ok("git.reconcile", json!({"sessionId": admin}));
    assert!(rec["gc"]["outcome"].is_string(), "{rec}");
}
