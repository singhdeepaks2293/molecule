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
