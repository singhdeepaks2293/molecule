//! #78 S1: lightweight Git module core (transport OFF).
//!
//! Bare repositories under a dedicated `MOLECULE_GIT_DIR`, touched
//! only by this engine-side broker via the system `git` binary with
//! fixed argv (no shell), an env allowlist, empty hooks dir and
//! hardened repo config. Repo directories are named by immutable
//! UUID id only; the slug is a DB field and never a path component.
//! Unset/unwritable `MOLECULE_GIT_DIR` (or no usable git binary)
//! makes the module honestly unavailable — never a fallback path.
//!
//! Smart HTTP transport + tokens are S2 (#34 contract first); S1
//! ships RPC browse + consumer commits only, flag off. Consumer
//! commits go through plumbing (temp index, hash-object, write-tree,
//! commit-tree, CAS update-ref) under the push-operation state
//! machine with quota reservation, secret-scan reject and
//! protected-branch rules (Operator never direct-pushes protected
//! `main`, even fast-forward).

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::crypto;
use crate::engine::{now_str, Engine, SessionCtx};
use crate::error::ApiError;

pub const PERM_READ: &str = "git:read";
pub const PERM_WRITE: &str = "git:write";
pub const PERM_ADMIN: &str = "git:admin";

// Caps (§3.4 defaults).
pub const CAP_TOTAL_BYTES: i64 = 10 * 1024 * 1024 * 1024;
pub const CAP_REPO_BYTES: i64 = 1024 * 1024 * 1024;
pub const CAP_BLOB_BYTES: usize = 25 * 1024 * 1024;
pub const CAP_PUSH_BYTES: i64 = 100 * 1024 * 1024;
pub const CAP_FILES_PER_PUSH: usize = 10_000;
pub const CAP_TREE_PAGE: usize = 1_000;
pub const CAP_FILE_INLINE: usize = 1024 * 1024;
pub const CAP_DIFF_FILES: usize = 200;
pub const CAP_DIFF_BYTES: usize = 2 * 1024 * 1024;
pub const CAP_COMMIT_PAGE: i64 = 100;
pub const PUSH_TIMEOUT_SECS: u64 = 300;
const ZERO_SHA: &str = "0000000000000000000000000000000000000000";

/// Broker child rlimits (T2 enable gate): every git process the
/// broker spawns (browse/consumer/transport/hook children inherit)
/// runs bounded — address space, single-file size, CPU seconds
/// (wall timeout + grace) and open files. Sized above the caps:
/// repo cap 1 GiB (pack mmap + index), push pack 100 MiB, clone
/// output file up to repo size. setrlimit failure refuses the
/// spawn (fail closed, never an unbounded git).
pub const BROKER_RLIMIT_AS_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const BROKER_RLIMIT_FSIZE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const BROKER_RLIMIT_NOFILE: u64 = 256;

fn apply_broker_rlimits(cmd: &mut Command, timeout_secs: u64) {
    use std::os::unix::process::CommandExt;
    let cpu = timeout_secs.max(1) + 30;
    unsafe {
        cmd.pre_exec(move || {
            // Async-signal-safe only: setrlimit syscalls, no alloc.
            let limits: [(libc::__rlimit_resource_t, u64); 5] = [
                (libc::RLIMIT_AS, BROKER_RLIMIT_AS_BYTES),
                (libc::RLIMIT_FSIZE, BROKER_RLIMIT_FSIZE_BYTES),
                (libc::RLIMIT_CPU, cpu),
                (libc::RLIMIT_NOFILE, BROKER_RLIMIT_NOFILE),
                (libc::RLIMIT_CORE, 0),
            ];
            for (resource, value) in limits {
                let rl = libc::rlimit {
                    rlim_cur: value,
                    rlim_max: value,
                };
                if libc::setrlimit(resource, &rl) != 0 {
                    return Err(std::io::Error::from_raw_os_error(libc::EACCES));
                }
            }
            Ok(())
        });
    }
}


fn s(p: &Value, k: &str) -> Option<String> {
    p.get(k).and_then(|v| v.as_str()).map(|x| x.to_string())
}
fn req(p: &Value, k: &str) -> Result<String, ApiError> {
    s(p, k)
        .filter(|x| !x.trim().is_empty())
        .ok_or_else(|| ApiError::validation(format!("{k} required")))
}

// ---------------------------------------------------------------------------
// Validation (unit-tested)
// ---------------------------------------------------------------------------

/// Slug: `^[a-z0-9][a-z0-9._-]{1,63}$`, no `..`, no trailing dot.
pub fn valid_slug(slug: &str) -> bool {
    let b = slug.as_bytes();
    (2..=64).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-'))
        && !slug.contains("..")
        && !slug.ends_with('.')
        && !slug.ends_with(".git")
}

pub fn valid_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

pub fn valid_full_sha(v: &str) -> bool {
    v.len() == 40 && v.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// Branch/tag short name or full ref; rejects traversal/control/.lock.
pub fn valid_ref_name(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 255
        && !v.starts_with('-')
        && !v.starts_with('/')
        && !v.ends_with('/')
        && !v.ends_with(".lock")
        && !v.contains("..")
        && !v.contains("//")
        && !v.contains("@{")
        && v != "@"
        && v.bytes().all(|c| {
            c > 0x20 && c != 0x7f && !matches!(c, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        })
        && v.split('/').all(|seg| !seg.is_empty() && !seg.starts_with('.'))
}

/// Protection pattern: branch name possibly with `*` glob segments.
pub fn valid_pattern(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 255
        && !v.contains("..")
        && v.bytes().all(|c| c > 0x20 && c != 0x7f && !matches!(c, b'~' | b'^' | b':' | b'?' | b'[' | b'\\'))
}

/// Repo-relative path for tree/file/commit files. No absolute, no
/// `..`/`.` segments, no backslash/NUL/control.
pub fn valid_path(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 1024
        && !v.starts_with('/')
        && !v.ends_with('/')
        && v.bytes().all(|c| c >= 0x20 && c != 0x7f && c != b'\\')
        && v.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn glob_match(pattern: &str, value: &str) -> bool {
    // Iterative glob with `*` (any run incl. `/`) — protection patterns.
    let (p, v) = (pattern.as_bytes(), value.as_bytes());
    let (mut pi, mut vi) = (0usize, 0usize);
    let (mut star, mut mark) = (usize::MAX, 0usize);
    while vi < v.len() {
        if pi < p.len() && p[pi] == v[vi] {
            pi += 1;
            vi += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = pi;
            mark = vi;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            mark += 1;
            vi = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Protection {
    pub pattern: String,
    pub allow_direct_push: String, // admin | none
    pub allow_force: bool,
    pub allow_delete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ActorKind {
    Operator,
    Admin,
    System,
}

/// Protected-branch decision for one ref update. Returns Err(reason)
/// when the update must be rejected. Operator never direct-pushes a
/// protected branch (even fast-forward); Admin only when the rule
/// allows admin; force/delete only when flagged (Admin/system);
/// system consumer commits pass direct-push but never force/delete
/// a protected branch unless flagged.
pub fn check_protection(
    rules: &[Protection],
    branch: &str,
    actor: ActorKind,
    forced: bool,
    deleted: bool,
) -> Result<(), String> {
    for r in rules {
        if !glob_match(&r.pattern, branch) {
            continue;
        }
        if deleted && !r.allow_delete {
            return Err(format!("branch '{branch}' is protected against deletion"));
        }
        if forced && !r.allow_force {
            return Err(format!("branch '{branch}' is protected against force-push"));
        }
        match actor {
            ActorKind::Operator => {
                return Err(format!(
                    "branch '{branch}' is protected: Operator cannot direct-push it; push a feature branch for Admin/consumer promotion"
                ));
            }
            ActorKind::Admin if r.allow_direct_push != "admin" => {
                return Err(format!(
                    "branch '{branch}' is protected: direct push is disabled (allowDirectPush=none)"
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Quota arithmetic: would reserving `reserve` bytes overrun?
pub fn quota_exceeded(current: i64, reserved: i64, reserve: i64, cap: i64) -> bool {
    current as i128 + reserved as i128 + reserve as i128 > cap as i128
}

fn is_lfs_pointer(content: &[u8]) -> bool {
    content.starts_with(b"version https://git-lfs.github.com/spec/v1")
}

// ---------------------------------------------------------------------------
// Broker: directory, git binary, hardened runner
// ---------------------------------------------------------------------------

pub struct Broker {
    root: PathBuf,
    git: PathBuf,
}

fn unavailable(msg: impl Into<String>) -> ApiError {
    ApiError::unsupported(format!("git module unavailable: {}", msg.into()))
}

fn git_binary() -> Result<PathBuf, ApiError> {
    let cand = std::env::var("MOLECULE_GIT_BINARY").unwrap_or_else(|_| "git".to_string());
    let out = Command::new(&cand)
        .arg("--version")
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .output()
        .map_err(|_| unavailable("git binary not found"))?;
    if !out.status.success() {
        return Err(unavailable("git binary not usable"));
    }
    let v = String::from_utf8_lossy(&out.stdout).to_string();
    // "git version 2.43.0" — require >= 2.30 (initial-branch, quarantine).
    let nums: Vec<u64> = v
        .split_whitespace()
        .last()
        .unwrap_or("")
        .split('.')
        .filter_map(|x| x.parse().ok())
        .collect();
    if nums.len() < 2 || nums[0] < 2 || (nums[0] == 2 && nums[1] < 30) {
        return Err(unavailable(format!("git version too old: {}", v.trim())));
    }
    Ok(PathBuf::from(cand))
}

pub fn broker() -> Result<Broker, ApiError> {
    let raw = std::env::var("MOLECULE_GIT_DIR").unwrap_or_default();
    if raw.trim().is_empty() {
        return Err(unavailable("MOLECULE_GIT_DIR is not set"));
    }
    let root = PathBuf::from(&raw);
    if !root.is_absolute() {
        return Err(unavailable("MOLECULE_GIT_DIR must be an absolute path"));
    }
    for sub in ["repos", "quarantine-repos", "receive-quarantine", "tmp", "bundles"] {
        let d = root.join(sub);
        std::fs::create_dir_all(&d).map_err(|_| unavailable("MOLECULE_GIT_DIR is not writable"))?;
        let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    }
    let _ = std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700));
    // Probe writability honestly.
    let probe = root.join("tmp").join(".probe");
    std::fs::write(&probe, b"").map_err(|_| unavailable("MOLECULE_GIT_DIR is not writable"))?;
    let _ = std::fs::remove_file(&probe);
    Ok(Broker { root, git: git_binary()? })
}

pub fn http_enabled_flag() -> bool {
    matches!(
        std::env::var("MOLECULE_GIT_HTTP_ENABLED").unwrap_or_default().as_str(),
        "1" | "true" | "yes"
    )
}

impl Broker {
    fn repo_path(&self, id: &str) -> Result<PathBuf, ApiError> {
        if !valid_uuid(id) {
            return Err(ApiError::validation("repository not found"));
        }
        Ok(self.root.join("repos").join(format!("{id}.git")))
    }
    fn quarantine_path(&self, id: &str) -> PathBuf {
        self.root.join("quarantine-repos").join(format!("{id}.git"))
    }
    fn empty_hooks(&self) -> PathBuf {
        let d = self.root.join("tmp").join("empty-hooks");
        let _ = std::fs::create_dir_all(&d);
        d
    }
    fn scratch_home(&self) -> PathBuf {
        let d = self.root.join("tmp").join("home");
        let _ = std::fs::create_dir_all(&d);
        let cfg = d.join(".gitconfig");
        if !cfg.exists() {
            let _ = std::fs::write(&cfg, b"");
        }
        d
    }

    /// Run git with fixed argv, env allowlist, empty hooks, timeout
    /// and output cap. Never a shell; stderr is never returned raw.
    fn run(
        &self,
        repo: Option<&Path>,
        args: &[&str],
        stdin_data: Option<&[u8]>,
        extra_env: &[(&str, &str)],
        timeout_secs: u64,
        out_cap: usize,
    ) -> Result<(bool, Vec<u8>), ApiError> {
        let mut cmd = Command::new(&self.git);
        cmd.arg("-c").arg(format!("core.hooksPath={}", self.empty_hooks().display()));
        cmd.arg("-c").arg("protocol.allow=never");
        if let Some(r) = repo {
            // Canonicalize + prefix-check under repos/ (or quarantine).
            let canon = r.canonicalize().map_err(|_| ApiError::validation("repository not found"))?;
            let root_c = self.root.canonicalize().unwrap_or_else(|_| self.root.clone());
            if !canon.starts_with(&root_c) {
                return Err(ApiError::validation("repository not found"));
            }
            cmd.arg("--git-dir").arg(&canon);
        }
        cmd.args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.scratch_home())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "Molecule")
            .env("GIT_AUTHOR_EMAIL", "molecule@localhost")
            .env("GIT_COMMITTER_NAME", "Molecule")
            .env("GIT_COMMITTER_EMAIL", "molecule@localhost");
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd.stdin(if stdin_data.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        apply_broker_rlimits(&mut cmd, timeout_secs);
        let mut child = cmd.spawn().map_err(|_| unavailable("cannot spawn git"))?;
        if let Some(data) = stdin_data {
            let mut inp = child.stdin.take().unwrap();
            let data = data.to_vec();
            std::thread::spawn(move || {
                let _ = inp.write_all(&data);
            });
        }
        let mut out_pipe = child.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                match out_pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        if buf.len() < out_cap {
                            let take = (out_cap - buf.len()).min(n);
                            buf.extend_from_slice(&chunk[..take]);
                        }
                    }
                    Err(_) => break,
                }
            }
            buf
        });
        // Drain stderr so git never blocks; contents discarded.
        let mut err_pipe = child.stderr.take().unwrap();
        std::thread::spawn(move || {
            let mut sink = [0u8; 4096];
            while matches!(err_pipe.read(&mut sink), Ok(n) if n > 0) {}
        });
        let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(ApiError::validation("git operation timed out"));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return Err(ApiError::unknown("git operation failed")),
            }
        };
        let out = reader.join().unwrap_or_default();
        Ok((status.success(), out))
    }

    fn git_ok(&self, repo: Option<&Path>, args: &[&str]) -> Result<Vec<u8>, ApiError> {
        let (ok, out) = self.run(repo, args, None, &[], 60, 16 * 1024 * 1024)?;
        if ok {
            Ok(out)
        } else {
            Err(ApiError::validation("git operation failed"))
        }
    }
    fn git_text(&self, repo: &Path, args: &[&str]) -> Result<String, ApiError> {
        Ok(String::from_utf8_lossy(&self.git_ok(Some(repo), args)?).trim().to_string())
    }
    fn try_text(&self, repo: &Path, args: &[&str]) -> Option<String> {
        let (ok, out) = self.run(Some(repo), args, None, &[], 60, 1024 * 1024).ok()?;
        if ok {
            Some(String::from_utf8_lossy(&out).trim().to_string())
        } else {
            None
        }
    }
}

fn dir_size(path: &Path) -> i64 {
    let mut total: i64 = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                if let Ok(m) = e.metadata() {
                    if m.is_dir() {
                        stack.push(e.path());
                    } else {
                        total += m.len() as i64;
                    }
                }
            }
        }
    }
    total
}

fn sha256_bytes(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    data_encoding::HEXLOWER.encode(&h.finalize())
}
fn sha256_file(path: &Path) -> Result<String, ApiError> {
    let mut f = std::fs::File::open(path).map_err(ApiError::from)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf).map_err(ApiError::from)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(data_encoding::HEXLOWER.encode(&h.finalize()))
}

// Per-repo writer lock (lock file, create_new). Held for consumer
// commit / backup bundle; second writer gets a retryable conflict.
struct RepoLock {
    path: PathBuf,
}
impl Drop for RepoLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
fn acquire_lock(b: &Broker, repo_id: &str, owner: &str) -> Result<RepoLock, ApiError> {
    let dir = b.root.join("tmp").join("locks");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{repo_id}.lock"));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut f) => {
            let _ = writeln!(f, "{owner}");
            Ok(RepoLock { path })
        }
        Err(_) => Err(ApiError::conflict(
            "repository is busy (another push/backup in progress); retry",
        )),
    }
}

// ---------------------------------------------------------------------------
// DB rows / events / audit
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Repo {
    id: String,
    slug: String,
    display_name: String,
    description: Option<String>,
    default_branch: String,
    state: String,
    owner_kind: String,
    owner_ref: Option<String>,
    size_bytes: Option<i64>,
    created_by: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    archived_at: Option<String>,
    quarantined_at: Option<String>,
}

const REPO_COLS: &str = "id,slug,display_name,description,default_branch,state,owner_kind,owner_ref,size_bytes,created_by,created_at,updated_at,archived_at,quarantined_at";

fn repo_from_row(r: &rusqlite::Row) -> rusqlite::Result<Repo> {
    Ok(Repo {
        id: r.get(0)?, slug: r.get(1)?, display_name: r.get(2)?, description: r.get(3)?,
        default_branch: r.get(4)?, state: r.get(5)?, owner_kind: r.get(6)?, owner_ref: r.get(7)?,
        size_bytes: r.get(8)?, created_by: r.get(9)?, created_at: r.get(10)?, updated_at: r.get(11)?,
        archived_at: r.get(12)?, quarantined_at: r.get(13)?,
    })
}

fn find_repo(e: &Engine, ident: &str) -> Result<Repo, ApiError> {
    e.conn
        .query_row(
            &format!("SELECT {REPO_COLS} FROM git_repos WHERE id=?1 OR slug=?1"),
            params![ident],
            repo_from_row,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation("repository not found"))
}

fn repo_ident(p: &Value) -> Result<String, ApiError> {
    for k in ["repoId", "id", "slug", "repo"] {
        if let Some(v) = s(p, k).filter(|x| !x.trim().is_empty()) {
            return Ok(v);
        }
    }
    Err(ApiError::validation("repoId or slug required"))
}

fn emit(e: &Engine, ctx: &SessionCtx, event: &str, repo: &Repo, extra: Value) {
    let mut payload = json!({"repoId": repo.id, "slug": repo.slug, "state": repo.state});
    if let (Some(o), Some(x)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, v) in x {
            o.insert(k.clone(), v.clone());
        }
    }
    let _ = crate::events::emit_aaa(e, event, "git_repo", &repo.id, ctx, payload);
}

fn protections(e: &Engine, repo_id: &str) -> Vec<Protection> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = e.conn.prepare(
        "SELECT pattern,allow_direct_push,allow_force,allow_delete FROM git_protected_branches WHERE repo_id=?1 ORDER BY pattern",
    ) {
        if let Ok(rows) = stmt.query_map(params![repo_id], |r| {
            Ok(Protection {
                pattern: r.get(0)?,
                allow_direct_push: r.get(1)?,
                allow_force: r.get::<_, i64>(2)? != 0,
                allow_delete: r.get::<_, i64>(3)? != 0,
            })
        }) {
            out = rows.flatten().collect();
        }
    }
    out
}

fn refresh_refs_cache(e: &Engine, b: &Broker, repo: &Repo) -> Vec<(String, String)> {
    let mut refs = Vec::new();
    if let Ok(path) = b.repo_path(&repo.id) {
        if path.exists() {
            if let Some(txt) = b.try_text(&path, &["for-each-ref", "--format=%(refname) %(objectname)"]) {
                for line in txt.lines() {
                    if let Some((name, sha)) = line.split_once(' ') {
                        refs.push((name.to_string(), sha.to_string()));
                    }
                }
            }
        }
    }
    let _ = e.conn.execute("DELETE FROM git_refs_cache WHERE repo_id=?1", params![repo.id]);
    for (name, sha) in &refs {
        let _ = e.conn.execute(
            "INSERT OR REPLACE INTO git_refs_cache(repo_id,ref_name,sha,updated_at) VALUES (?1,?2,?3,?4)",
            params![repo.id, name, sha, now_str()],
        );
    }
    refs
}

fn head_sha(b: &Broker, repo: &Repo) -> Option<String> {
    let path = b.repo_path(&repo.id).ok()?;
    if !path.exists() {
        return None;
    }
    b.try_text(&path, &["rev-parse", "--verify", &format!("refs/heads/{}^{{commit}}", repo.default_branch)])
        .filter(|x| valid_full_sha(x))
}

fn repo_json(e: &Engine, b: Option<&Broker>, repo: &Repo) -> Value {
    let head = b.and_then(|b| head_sha(b, repo));
    let mut consumer_pins: Vec<Value> = Vec::new();
    if let Ok(mut stmt) = e.conn.prepare(
        "SELECT consumer_kind,consumer_id,pinned_commit,source_version,state,updated_at \
         FROM git_consumer_pins WHERE repo_id=?1 ORDER BY consumer_kind,consumer_id",
    ) {
        if let Ok(rows) = stmt.query_map(params![repo.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        }) {
            for (kind, cid, pinned, source_version, stored, updated_at) in rows.flatten() {
                let state = if stored == "degraded" || pinned.is_empty() {
                    "degraded"
                } else if let Some(h) = &head {
                    if h == &pinned { "mirrored" } else { "diverged" }
                } else {
                    stored.as_str()
                };
                consumer_pins.push(json!({
                    "consumerKind": kind, "consumerId": cid,
                    "repoId": repo.id, "repo": repo.slug,
                    "pinnedCommit": pinned, "sourceVersion": source_version,
                    "state": state, "storedState": stored,
                    "headSha": head, "headKnown": head.is_some(),
                    "updatedAt": updated_at,
                }));
            }
        }
    }
    json!({
        "id": repo.id, "slug": repo.slug, "displayName": repo.display_name, "name": repo.display_name,
        "description": repo.description, "defaultBranch": repo.default_branch, "state": repo.state,
        "ownerKind": repo.owner_kind, "ownerRef": repo.owner_ref, "sizeBytes": repo.size_bytes,
        "createdBy": repo.created_by, "createdAt": repo.created_at, "updatedAt": repo.updated_at,
        "archivedAt": repo.archived_at, "quarantinedAt": repo.quarantined_at,
        "headSha": head, "empty": head.is_none(),
        "head": head.as_ref().map(|h| json!({"ref": format!("refs/heads/{}", repo.default_branch), "sha": h})),
        "consumerPins": consumer_pins,
    })
}

fn check_writable(e: &Engine, repo: &Repo) -> Result<(), ApiError> {
    if e.maintenance_mode.load(Ordering::SeqCst) {
        return Err(ApiError::maintenance_mode("git writes refused during maintenance/update"));
    }
    match repo.state.as_str() {
        "active" => Ok(()),
        "archived" => Err(ApiError::validation("repository is archived (read-only)")),
        _ => Err(ApiError::validation("repository not found")),
    }
}

fn actor_kind(ctx: &SessionCtx) -> ActorKind {
    if ctx.has(PERM_ADMIN) {
        ActorKind::Admin
    } else {
        ActorKind::Operator
    }
}

// ---------------------------------------------------------------------------
// Repo lifecycle RPCs
// ---------------------------------------------------------------------------

fn repo_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "git.repo.list", Some(PERM_READ))?;
    let limit = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return Err(ApiError::validation("limit must be 1..=200"));
    }
    let cursor = s(p, "cursor").unwrap_or_default();
    let include_quarantined = p.get("includeQuarantined").and_then(|v| v.as_bool()).unwrap_or(false);
    let b = broker();
    let mut stmt = e.conn.prepare(&format!(
        "SELECT {REPO_COLS} FROM git_repos WHERE slug > ?1 AND (?2 OR state != 'quarantined') ORDER BY slug ASC LIMIT ?3"
    )).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![cursor, include_quarantined as i64, limit + 1], repo_from_row)
        .map_err(ApiError::from)?;
    let mut repos: Vec<Repo> = Vec::new();
    for r in rows {
        repos.push(r.map_err(ApiError::from)?);
    }
    let next = if repos.len() > limit as usize {
        repos.truncate(limit as usize);
        repos.last().map(|r| r.slug.clone())
    } else {
        None
    };
    match &b {
        Ok(b) => Ok(json!({
            "available": true, "httpEnabled": false, "transportEnabled": false,
            "items": repos.iter().map(|r| repo_json(e, Some(b), r)).collect::<Vec<_>>(),
            "nextCursor": next,
        })),
        Err(err) => Ok(json!({
            "available": false, "httpEnabled": false, "transportEnabled": false,
            "unavailableReason": err.message,
            "items": repos.iter().map(|r| repo_json(e, None, r)).collect::<Vec<_>>(),
            "nextCursor": next,
        })),
    }
}

fn repo_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "git.repo.get", Some(PERM_READ))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    if repo.state == "quarantined" {
        return Err(ApiError::validation("repository not found"));
    }
    let b = broker()?;
    Ok(json!({"available": true, "repo": repo_json(e, Some(&b), &repo)}))
}

fn hardened_init(b: &Broker, path: &Path, default_branch: &str) -> Result<(), ApiError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(ApiError::from)?;
    }
    let path_str = path.to_string_lossy().to_string();
    let (ok, _) = b.run(
        None,
        &["init", "--bare", &format!("--initial-branch={default_branch}"), "--", &path_str],
        None, &[], 60, 65536,
    )?;
    if !ok {
        return Err(ApiError::unknown("git init failed"));
    }
    for (k, v) in [
        ("transfer.fsckObjects", "true"),
        ("fetch.fsckObjects", "true"),
        ("receive.fsckObjects", "true"),
        ("core.logAllRefUpdates", "true"),
        ("protocol.allow", "never"),
        ("uploadpack.allowAnySHA1InWant", "false"),
        ("receive.advertisePushOptions", "false"),
        ("gc.auto", "6700"),
        ("core.hooksPath", &b.empty_hooks().to_string_lossy()),
    ] {
        let _ = b.run(Some(path), &["config", k, v], None, &[], 30, 65536);
    }
    // Remove sample hooks; the only hook that may ever run is a
    // future trusted receive hook outside the repo (S2).
    let hooks = path.join("hooks");
    if let Ok(rd) = std::fs::read_dir(&hooks) {
        for entry in rd.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    Ok(())
}

fn repo_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "git.repo.create", Some(PERM_ADMIN))?;
    if e.maintenance_mode.load(Ordering::SeqCst) {
        return Err(ApiError::maintenance_mode("git writes refused during maintenance/update"));
    }
    let slug = req(p, "slug")?;
    if !valid_slug(&slug) {
        return Err(ApiError::validation("slug must match ^[a-z0-9][a-z0-9._-]{1,63}$"));
    }
    let display = s(p, "displayName").or_else(|| s(p, "name")).filter(|x| !x.trim().is_empty())
        .unwrap_or_else(|| slug.clone());
    if display.len() > 200 {
        return Err(ApiError::validation("displayName too long"));
    }
    let description = s(p, "description");
    if description.as_ref().is_some_and(|d| d.len() > 2000) {
        return Err(ApiError::validation("description too long"));
    }
    let default_branch = s(p, "defaultBranch").unwrap_or_else(|| "main".to_string());
    if !valid_ref_name(&default_branch) || default_branch.contains('/') {
        return Err(ApiError::validation("defaultBranch must be a simple branch name"));
    }
    let owner_kind = s(p, "ownerKind").unwrap_or_else(|| "user".to_string());
    if !matches!(owner_kind.as_str(), "user" | "system") {
        return Err(ApiError::validation("ownerKind must be user|system"));
    }
    let b = broker()?;
    if find_repo(e, &slug).is_ok() {
        return Err(ApiError::conflict(format!("repository slug '{slug}' already exists")));
    }
    let id = crypto::new_uuid();
    let path = b.repo_path(&id)?;
    hardened_init(&b, &path, &default_branch)?;
    let now = now_str();
    let ins = e.conn.execute(
        "INSERT INTO git_repos(id,slug,display_name,description,default_branch,state,owner_kind,owner_ref,size_bytes,created_by,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,'active',?6,?7,?8,?9,?10,?10)",
        params![id, slug, display, description, default_branch, owner_kind, s(p, "ownerRef"), dir_size(&path), ctx.username, now],
    );
    if let Err(err) = ins {
        let _ = std::fs::remove_dir_all(&path);
        return Err(ApiError::from(err));
    }
    // Protected default branch at create (§7.4).
    let _ = e.conn.execute(
        "INSERT OR IGNORE INTO git_protected_branches(repo_id,pattern,allow_direct_push,allow_force,allow_delete) VALUES (?1,?2,'admin',0,0)",
        params![id, default_branch],
    );
    let repo = find_repo(e, &id)?;
    emit(e, &ctx, "git.repo.created", &repo, json!({}));
    let _ = e.audit(&ctx.username, "git.repo.create", &repo.slug, "success", &format!("repo {}", repo.id));
    Ok(json!({"available": true, "repo": repo_json(e, Some(&b), &repo)}))
}

fn bound_to_consumer(e: &Engine, repo_id: &str) -> bool {
    e.conn.query_row(
        "SELECT COUNT(*) FROM git_consumer_pins WHERE repo_id=?1",
        params![repo_id], |r| r.get::<_, i64>(0),
    ).unwrap_or(0) > 0
}

fn repo_update(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "git.repo.update", Some(PERM_ADMIN))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    if let Some(new_slug) = s(p, "slug") {
        if new_slug != repo.slug && s(p, "repoId").is_some() {
            return Err(ApiError::validation("slug is immutable; rename displayName only"));
        }
    }
    let b = broker()?;
    let display = s(p, "displayName").or_else(|| s(p, "name")).unwrap_or_else(|| repo.display_name.clone());
    if display.trim().is_empty() || display.len() > 200 {
        return Err(ApiError::validation("displayName invalid"));
    }
    let description = if p.get("description").is_some() { s(p, "description") } else { repo.description.clone() };
    let mut default_branch = repo.default_branch.clone();
    if let Some(db) = s(p, "defaultBranch") {
        if !valid_ref_name(&db) {
            return Err(ApiError::validation("defaultBranch invalid"));
        }
        let path = b.repo_path(&repo.id)?;
        let exists = b.try_text(&path, &["rev-parse", "--verify", &format!("refs/heads/{db}^{{commit}}")]).is_some();
        if !exists && head_sha(&b, &repo).is_some() {
            return Err(ApiError::validation("defaultBranch must exist"));
        }
        default_branch = db;
        let _ = b.run(Some(&path), &["symbolic-ref", "HEAD", &format!("refs/heads/{default_branch}")], None, &[], 30, 65536);
    }
    e.conn.execute(
        "UPDATE git_repos SET display_name=?1,description=?2,default_branch=?3,updated_at=?4 WHERE id=?5",
        params![display, description, default_branch, now_str(), repo.id],
    ).map_err(ApiError::from)?;
    let repo = find_repo(e, &repo.id)?;
    let _ = e.audit(&ctx.username, "git.repo.update", &repo.slug, "success", "");
    Ok(json!({"repo": repo_json(e, Some(&b), &repo)}))
}

fn repo_archive(e: &Engine, p: &Value, archive: bool) -> Result<Value, ApiError> {
    let method = if archive { "git.repo.archive" } else { "git.repo.unarchive" };
    let ctx = e.require_session(p, method, Some(PERM_ADMIN))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    if archive && bound_to_consumer(e, &repo.id) {
        return Err(ApiError::conflict("repository is bound to a consumer; unbind first"));
    }
    let (state, archived_at) = if archive {
        ("archived", Some(now_str()))
    } else {
        ("active", None)
    };
    e.conn.execute(
        "UPDATE git_repos SET state=?1,archived_at=?2,updated_at=?3 WHERE id=?4",
        params![state, archived_at, now_str(), repo.id],
    ).map_err(ApiError::from)?;
    let repo = find_repo(e, &repo.id)?;
    emit(e, &ctx, if archive { "git.repo.archived" } else { "git.repo.unarchived" }, &repo, json!({}));
    let _ = e.audit(&ctx.username, method, &repo.slug, "success", "");
    let b = broker().ok();
    Ok(json!({"repo": repo_json(e, b.as_ref(), &repo)}))
}

fn repo_delete(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "git.repo.delete", Some(PERM_ADMIN))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    let confirm = s(p, "confirmSlug")
        .or_else(|| s(p, "typedSlug"))
        .or_else(|| s(p, "confirm"))
        .unwrap_or_default();
    if confirm != repo.slug {
        return Err(ApiError::validation("typed slug confirmation does not match"));
    }
    if repo.owner_kind == "system" || bound_to_consumer(e, &repo.id) {
        return Err(ApiError::conflict("system/consumer-bound repository cannot be deleted; unbind first"));
    }
    let b = broker()?;
    let src = b.repo_path(&repo.id)?;
    let dst = b.quarantine_path(&repo.id);
    if src.exists() {
        if dst.exists() {
            return Err(ApiError::conflict("quarantine target already exists"));
        }
        std::fs::rename(&src, &dst).map_err(ApiError::from)?;
    }
    e.conn.execute(
        "UPDATE git_repos SET state='quarantined',quarantined_at=?1,updated_at=?1 WHERE id=?2",
        params![now_str(), repo.id],
    ).map_err(ApiError::from)?;
    let repo = find_repo(e, &repo.id)?;
    emit(e, &ctx, "git.repo.deleted", &repo, json!({"quarantined": true}));
    let _ = e.audit(&ctx.username, "git.repo.delete", &repo.slug, "success", "moved to quarantine");
    Ok(json!({"repo": repo_json(e, Some(&b), &repo), "quarantined": true}))
}

// ---------------------------------------------------------------------------
// Read RPCs (broker plumbing only)
// ---------------------------------------------------------------------------

fn resolve_commit(b: &Broker, repo: &Repo, refname: &str) -> Result<String, ApiError> {
    if refname != "HEAD" && !valid_ref_name(refname) && !valid_full_sha(refname) {
        return Err(ApiError::validation("ref not found"));
    }
    let path = b.repo_path(&repo.id)?;
    if !path.exists() {
        return Err(ApiError::validation("repository not found"));
    }
    // Only advertised refs / full sha / HEAD; no rev syntax smuggling.
    let spec = if valid_full_sha(refname) || refname == "HEAD" || refname.starts_with("refs/") {
        format!("{refname}^{{commit}}")
    } else {
        // branch or tag short name
        let branch = b.try_text(&path, &["rev-parse", "--verify", &format!("refs/heads/{refname}^{{commit}}")]);
        if let Some(sha) = branch.filter(|x| valid_full_sha(x)) {
            return Ok(sha);
        }
        format!("refs/tags/{refname}^{{commit}}")
    };
    b.try_text(&path, &["rev-parse", "--verify", &spec])
        .filter(|x| valid_full_sha(x))
        .ok_or_else(|| ApiError::validation("ref not found"))
}

fn read_repo(e: &Engine, p: &Value, method: &str) -> Result<(Broker, Repo, String), ApiError> {
    e.require_session(p, method, Some(PERM_READ))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    if repo.state == "quarantined" {
        return Err(ApiError::validation("repository not found"));
    }
    let b = broker()?;
    let refname = s(p, "ref").or_else(|| s(p, "branch")).unwrap_or_else(|| repo.default_branch.clone());
    let sha = resolve_commit(&b, &repo, &refname)?;
    Ok((b, repo, sha))
}

fn tree_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let (b, repo, sha) = read_repo(e, p, "git.tree.list")?;
    let path = s(p, "path").unwrap_or_default();
    if !path.is_empty() && !valid_path(&path) {
        return Err(ApiError::validation("path invalid"));
    }
    let offset = p.get("offset").and_then(|v| v.as_i64()).unwrap_or(0).max(0) as usize;
    let limit = (p.get("limit").and_then(|v| v.as_i64()).unwrap_or(CAP_TREE_PAGE as i64))
        .clamp(1, CAP_TREE_PAGE as i64) as usize;
    let repo_path = b.repo_path(&repo.id)?;
    let tree_spec = if path.is_empty() { sha.clone() } else { format!("{sha}:{path}") };
    let (ok, out) = b.run(Some(&repo_path), &["ls-tree", "-z", "-l", &tree_spec], None, &[], 60, 8 * 1024 * 1024)?;
    if !ok {
        return Err(ApiError::validation("path not found"));
    }
    let mut entries = Vec::new();
    for rec in out.split(|c| *c == 0) {
        if rec.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(rec).to_string();
        // "<mode> <type> <sha> <size>\t<name>"
        let Some((meta, name)) = text.split_once('\t') else { continue };
        let parts: Vec<&str> = meta.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let full = if path.is_empty() { name.to_string() } else { format!("{path}/{name}") };
        entries.push(json!({
            "name": name, "path": full, "mode": parts[0], "type": parts[1],
            "sha": parts[2], "size": parts[3].parse::<i64>().ok(),
        }));
    }
    let total = entries.len();
    let page: Vec<Value> = entries.into_iter().skip(offset).take(limit).collect();
    Ok(json!({
        "repo": repo.slug, "ref": s(p, "ref").unwrap_or_else(|| repo.default_branch.clone()),
        "sha": sha, "path": path, "entries": page, "total": total,
        "truncated": offset + limit < total,
    }))
}

fn file_at(b: &Broker, repo: &Repo, sha: &str, path: &str) -> Result<Value, ApiError> {
    if !valid_path(path) {
        return Err(ApiError::validation("path invalid"));
    }
    let repo_path = b.repo_path(&repo.id)?;
    let spec = format!("{sha}:{path}");
    let size: i64 = b.git_text(&repo_path, &["cat-file", "-s", &spec])
        .map_err(|_| ApiError::validation("file not found"))?
        .parse().unwrap_or(0);
    let (ok, out) = b.run(Some(&repo_path), &["cat-file", "-p", &spec], None, &[], 60, CAP_FILE_INLINE + 1)?;
    if !ok {
        return Err(ApiError::validation("file not found"));
    }
    let binary = out.contains(&0) || std::str::from_utf8(&out).is_err();
    let truncated = size as usize > CAP_FILE_INLINE;
    Ok(json!({
        "repo": repo.slug, "sha": sha, "path": path, "size": size,
        "binary": binary, "truncated": truncated,
        "content": if binary { Value::Null } else { json!(String::from_utf8_lossy(&out[..out.len().min(CAP_FILE_INLINE)])) },
    }))
}

fn file_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let (b, repo, sha) = read_repo(e, p, "git.file.get")?;
    file_at(&b, &repo, &sha, &req(p, "path")?)
}

/// Catalogue `git.read`: pinned full sha only, binary refused.
pub fn read_pinned(e: &Engine, repo_ident: &str, commit: &str, path: &str) -> Result<Value, ApiError> {
    if !valid_full_sha(commit) {
        return Err(ApiError::validation("git.read requires a pinned full commit sha (40 hex)"));
    }
    let repo = find_repo(e, repo_ident)?;
    if repo.state == "quarantined" {
        return Err(ApiError::validation("repository not found"));
    }
    let b = broker()?;
    let sha = resolve_commit(&b, &repo, commit)?;
    if sha != commit {
        return Err(ApiError::validation("pinned commit not found"));
    }
    let v = file_at(&b, &repo, &sha, path)?;
    if v["binary"].as_bool().unwrap_or(false) {
        return Err(ApiError::validation("git.read refuses binary files"));
    }
    if v["truncated"].as_bool().unwrap_or(false) {
        return Err(ApiError::validation("git.read file exceeds 1 MiB cap"));
    }
    Ok(json!({"repo": repo.slug, "commit": sha, "path": path, "content": v["content"], "size": v["size"]}))
}

/// Internal (no session): resolve a repo ident + ref to
/// (repo_id, slug, pinned commit sha). Callers (e.g. gitops
/// reconcile) must enforce their own session/permission first;
/// the returned sha is then pinned for `read_pinned`.
pub fn resolve_ref(e: &Engine, repo_ident: &str, refname: &str)
    -> Result<(String, String, String), ApiError> {
    let repo = find_repo(e, repo_ident)?;
    if repo.state == "quarantined" {
        return Err(ApiError::validation("repository not found"));
    }
    let b = broker()?;
    let sha = resolve_commit(&b, &repo, refname)?;
    Ok((repo.id, repo.slug, sha))
}

/// Internal (no session): repo existence/state summary for
/// callers that pin a repo (gitops pipeline create).
pub fn repo_summary(e: &Engine, repo_ident: &str) -> Result<Value, ApiError> {
    let repo = find_repo(e, repo_ident)?;
    if repo.state == "quarantined" {
        return Err(ApiError::validation("repository not found"));
    }
    Ok(json!({"id": repo.id, "slug": repo.slug,
              "defaultBranch": repo.default_branch, "state": repo.state}))
}

const COMMIT_FMT: &str = "%H%x1f%P%x1f%an%x1f%ae%x1f%aI%x1f%cn%x1f%ce%x1f%cI%x1f%s%x1f%b%x1e";

fn parse_commits(out: &[u8]) -> Vec<Value> {
    let text = String::from_utf8_lossy(out).to_string();
    let mut items = Vec::new();
    for rec in text.split('\u{1e}') {
        let rec = rec.trim_start_matches('\n');
        if rec.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = rec.split('\u{1f}').collect();
        if f.len() < 10 {
            continue;
        }
        items.push(json!({
            "sha": f[0], "parents": f[1].split_whitespace().collect::<Vec<_>>(),
            "author": {"name": f[2], "email": f[3], "date": f[4]},
            "committer": {"name": f[5], "email": f[6], "date": f[7]},
            "subject": f[8], "message": format!("{}\n{}", f[8], f[9]).trim(),
        }));
    }
    items
}

fn commit_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let limit = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=CAP_COMMIT_PAGE).contains(&limit) {
        return Err(ApiError::validation(format!("limit must be 1..={CAP_COMMIT_PAGE}")));
    }
    let (b, repo, sha) = read_repo(e, p, "git.commit.list")?;
    let start = match s(p, "cursor") {
        Some(c) if valid_full_sha(&c) => c,
        Some(_) => return Err(ApiError::validation("cursor must be a full sha")),
        None => sha,
    };
    let repo_path = b.repo_path(&repo.id)?;
    let mut args: Vec<String> = vec![
        "log".into(), format!("--format={COMMIT_FMT}"), "-n".into(), format!("{}", limit + 1),
    ];
    if s(p, "cursor").is_some() {
        args.push("--skip=1".into());
    }
    args.push(start);
    if let Some(path) = s(p, "path") {
        if !valid_path(&path) {
            return Err(ApiError::validation("path invalid"));
        }
        args.push("--".into());
        args.push(path);
    }
    let refs: Vec<&str> = args.iter().map(|x| x.as_str()).collect();
    let (ok, out) = b.run(Some(&repo_path), &refs, None, &[], 60, 8 * 1024 * 1024)?;
    if !ok {
        return Err(ApiError::validation("ref not found"));
    }
    let mut items = parse_commits(&out);
    let next = if items.len() > limit as usize {
        items.truncate(limit as usize);
        items.last().and_then(|i| i["sha"].as_str().map(|x| x.to_string()))
    } else {
        None
    };
    Ok(json!({"items": items, "nextCursor": next}))
}

fn commit_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "git.commit.get", Some(PERM_READ))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    let b = broker()?;
    let sha_in = s(p, "sha").or_else(|| s(p, "commit")).ok_or_else(|| ApiError::validation("sha required"))?;
    let sha = resolve_commit(&b, &repo, &sha_in)?;
    let repo_path = b.repo_path(&repo.id)?;
    let fmt = format!("--format={COMMIT_FMT}");
    let (ok, out) = b.run(Some(&repo_path), &["show", "-s", &fmt, &sha], None, &[], 60, 1024 * 1024)?;
    if !ok {
        return Err(ApiError::validation("commit not found"));
    }
    let mut items = parse_commits(&out);
    if items.is_empty() {
        return Err(ApiError::validation("commit not found"));
    }
    let mut commit = items.remove(0);
    let (_, stat) = b.run(
        Some(&repo_path),
        &["diff-tree", "--no-commit-id", "--name-status", "-r", "-z", &sha],
        None, &[], 60, 2 * 1024 * 1024,
    )?;
    let mut files = Vec::new();
    let parts: Vec<String> = stat.split(|c| *c == 0).filter(|x| !x.is_empty())
        .map(|x| String::from_utf8_lossy(x).to_string()).collect();
    let mut i = 0;
    while i + 1 < parts.len() && files.len() < CAP_DIFF_FILES {
        files.push(json!({"status": parts[i], "path": parts[i + 1]}));
        i += 2;
    }
    commit["files"] = json!(files);
    Ok(json!({"commit": commit}))
}

fn diff_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "git.diff.get", Some(PERM_READ))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    let b = broker()?;
    let from_in = s(p, "from").or_else(|| s(p, "base")).ok_or_else(|| ApiError::validation("from required"))?;
    let to_in = s(p, "to").or_else(|| s(p, "head")).unwrap_or_else(|| repo.default_branch.clone());
    let from = resolve_commit(&b, &repo, &from_in)?;
    let to = resolve_commit(&b, &repo, &to_in)?;
    let repo_path = b.repo_path(&repo.id)?;
    let (_, ns) = b.run(Some(&repo_path), &["diff", "--name-status", "-z", &from, &to, "--"], None, &[], 60, 2 * 1024 * 1024)?;
    let parts: Vec<String> = ns.split(|c| *c == 0).filter(|x| !x.is_empty())
        .map(|x| String::from_utf8_lossy(x).to_string()).collect();
    let mut files = Vec::new();
    let mut i = 0;
    let mut total_files = 0usize;
    while i + 1 < parts.len() {
        total_files += 1;
        if files.len() < CAP_DIFF_FILES {
            files.push(json!({"status": parts[i], "path": parts[i + 1]}));
        }
        i += 2;
    }
    let (_, patch) = b.run(
        Some(&repo_path),
        &["diff", "--patch", "-U3", "--no-ext-diff", "--no-textconv", &from, &to, "--"],
        None, &[], 120, CAP_DIFF_BYTES + 1,
    )?;
    let truncated = total_files > CAP_DIFF_FILES || patch.len() > CAP_DIFF_BYTES;
    Ok(json!({
        "repo": repo.slug, "from": from, "to": to, "files": files,
        "totalFiles": total_files, "truncated": truncated,
        "patch": String::from_utf8_lossy(&patch[..patch.len().min(CAP_DIFF_BYTES)]),
    }))
}

fn ref_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "git.ref.list", Some(PERM_READ))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    let b = broker()?;
    refresh_refs_cache(e, &b, &repo);
    let repo_path = b.repo_path(&repo.id)?;
    let txt = b.try_text(&repo_path, &["for-each-ref", "--format=%(refname)%00%(objectname)%00%(*objectname)%00%(objecttype)"])
        .unwrap_or_default();
    let mut items = Vec::new();
    for line in txt.lines() {
        let f: Vec<&str> = line.split('\0').collect();
        if f.len() < 4 {
            continue;
        }
        let kind = if f[0].starts_with("refs/heads/") { "branch" } else if f[0].starts_with("refs/tags/") { "tag" } else { "ref" };
        items.push(json!({
            "name": f[0], "shortName": f[0].trim_start_matches("refs/heads/").trim_start_matches("refs/tags/"),
            "type": kind, "sha": f[1],
            "peeledSha": if f[2].is_empty() { Value::Null } else { json!(f[2]) },
            "objectType": f[3],
        }));
    }
    Ok(json!({"items": items, "defaultBranch": repo.default_branch}))
}

fn protection_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "git.protection.list", Some(PERM_READ))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    let items: Vec<Value> = protections(e, &repo.id).iter().map(|r| json!({
        "pattern": r.pattern, "allowDirectPush": r.allow_direct_push,
        "allowForce": r.allow_force, "allowDelete": r.allow_delete,
        "operatorDirectPush": false,
    })).collect();
    Ok(json!({"items": items, "note": "Operator can never direct-push a protected branch, even fast-forward."}))
}

fn protection_set(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "git.protection.set", Some(PERM_ADMIN))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    let pattern = req(p, "pattern")?;
    if !valid_pattern(&pattern) {
        return Err(ApiError::validation("pattern invalid"));
    }
    if p.get("remove").and_then(|v| v.as_bool()).unwrap_or(false) {
        e.conn.execute("DELETE FROM git_protected_branches WHERE repo_id=?1 AND pattern=?2",
            params![repo.id, pattern]).map_err(ApiError::from)?;
    } else {
        let allow = s(p, "allowDirectPush").unwrap_or_else(|| "admin".to_string());
        if !matches!(allow.as_str(), "admin" | "none") {
            return Err(ApiError::validation("allowDirectPush must be admin|none (Operator never)"));
        }
        let force = p.get("allowForce").and_then(|v| v.as_bool()).unwrap_or(false) as i64;
        let delete = p.get("allowDelete").and_then(|v| v.as_bool()).unwrap_or(false) as i64;
        e.conn.execute(
            "INSERT INTO git_protected_branches(repo_id,pattern,allow_direct_push,allow_force,allow_delete) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(repo_id,pattern) DO UPDATE SET allow_direct_push=?3,allow_force=?4,allow_delete=?5",
            params![repo.id, pattern, allow, force, delete],
        ).map_err(ApiError::from)?;
    }
    emit(e, &ctx, "git.protection.changed", &repo, json!({"pattern": pattern}));
    let _ = e.audit(&ctx.username, "git.protection.set", &repo.slug, "success", &pattern);
    protection_list(e, &json!({"sessionId": p["sessionId"], "repoId": repo.id}))
}

fn push_operations_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "git.push_operations.list", Some(PERM_READ))?;
    let limit = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50).clamp(1, 200);
    let repo_filter = match s(p, "repoId").or_else(|| s(p, "slug")) {
        Some(ident) => find_repo(e, &ident).map(|r| r.id).unwrap_or_default(),
        None => String::new(),
    };
    let mut stmt = e.conn.prepare(
        "SELECT id,repo_id,actor,transport,state,reserved_bytes,pack_bytes,result,reason,created_at,updated_at,deadline_at FROM git_push_operations WHERE (?1='' OR repo_id=?1) ORDER BY created_at DESC LIMIT ?2",
    ).map_err(ApiError::from)?;
    let rows = stmt.query_map(params![repo_filter, limit], |r| {
        Ok(json!({
            "id": r.get::<_, String>(0)?, "repoId": r.get::<_, String>(1)?,
            "actor": r.get::<_, String>(2)?, "transport": r.get::<_, String>(3)?,
            "state": r.get::<_, String>(4)?, "reservedBytes": r.get::<_, Option<i64>>(5)?,
            "packBytes": r.get::<_, Option<i64>>(6)?, "result": r.get::<_, Option<String>>(7)?,
            "reason": r.get::<_, Option<String>>(8)?, "createdAt": r.get::<_, String>(9)?,
            "updatedAt": r.get::<_, String>(10)?, "deadlineAt": r.get::<_, Option<String>>(11)?,
        }))
    }).map_err(ApiError::from)?;
    let mut items = Vec::new();
    for row in rows {
        let mut op = row.map_err(ApiError::from)?;
        let op_id = op["id"].as_str().unwrap_or_default().to_string();
        let mut st = e.conn.prepare(
            "SELECT ref_name,old_sha,new_sha,forced,applied FROM git_push_ref_updates WHERE operation_id=?1",
        ).map_err(ApiError::from)?;
        let ups = st.query_map(params![op_id], |r| {
            Ok(json!({"ref": r.get::<_, String>(0)?, "oldSha": r.get::<_, Option<String>>(1)?,
                "newSha": r.get::<_, Option<String>>(2)?, "forced": r.get::<_, i64>(3)? != 0,
                "applied": r.get::<_, i64>(4)? != 0}))
        }).map_err(ApiError::from)?;
        let mut ref_updates = Vec::new();
        for u in ups {
            ref_updates.push(u.map_err(ApiError::from)?);
        }
        op["refUpdates"] = json!(ref_updates);
        items.push(op);
    }
    Ok(json!({"items": items}))
}

fn clone_info(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "git.clone_info", Some(PERM_READ))?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    let flag = http_enabled_flag();
    let posture = crate::tokens::posture_row(e, "git");
    let enabled = flag && posture.enabled;
    let ack_live = posture
        .ack_expires_at
        .as_deref()
        .and_then(|x| chrono::DateTime::parse_from_rfc3339(x).ok())
        .map(|x| x.with_timezone(&chrono::Utc) > chrono::Utc::now())
        .unwrap_or(false);
    let message = if !flag {
        "HTTP transport is hard-disabled by MOLECULE_GIT_HTTP_ENABLED=0 (master kill-switch).".to_string()
    } else if !posture.enabled {
        "Git smart HTTP is not enabled yet. An Admin enables it (and, on plain-HTTP LAN, separately acknowledges plaintext) in Settings > API Tokens. No session-cookie or anonymous git access exists.".to_string()
    } else if ack_live {
        "Git smart HTTP is enabled with a live plaintext acknowledgement: tokens over plain HTTP on this LAN are sniffable by anyone on the segment. Prefer loopback or a reverse-proxy HTTPS origin.".to_string()
    } else {
        "Git smart HTTP is enabled. Clone/fetch/push with your Molecule username and an API token (git:read / git:write scope) as the password.".to_string()
    };
    Ok(json!({
        "repo": repo.slug, "available": broker().is_ok(),
        "httpEnabled": enabled, "transportEnabled": enabled, "httpFlagSet": flag,
        "cloneUrl": if enabled { json!(format!("/git/{}", repo.slug)) } else { Value::Null },
        "username": ctx.username,
        "posture": {
            "enabled": posture.enabled,
            "ackExpiresAt": posture.ack_expires_at,
            "ackCidr": posture.ack_cidr,
            "ackLive": ack_live,
        },
        "message": message,
        "instructions": "Create a token in Settings > API Tokens with git:read (clone/fetch) and/or git:write (push) scope, then use it as the password with your Molecule username. Protected default branch refuses direct Operator pushes; secrets, submodules and LFS pointers are rejected.",
    }))
}

// ---------------------------------------------------------------------------
// Push operations: state machine, quota reservation, reconcile
// ---------------------------------------------------------------------------

fn op_transition(e: &Engine, op_id: &str, state: &str, result: Option<&str>, reason: Option<&str>) {
    let _ = e.conn.execute(
        "UPDATE git_push_operations SET state=?1,result=COALESCE(?2,result),reason=COALESCE(?3,reason),updated_at=?4 WHERE id=?5",
        params![state, result, reason, now_str(), op_id],
    );
}

fn total_cap() -> i64 {
    std::env::var("MOLECULE_GIT_MAX_TOTAL_BYTES")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(CAP_TOTAL_BYTES)
}

/// Reserve quota; expired reservations are reaped first. Concurrent
/// pushes cannot jointly overrun per-repo or total caps.
fn reserve_quota(e: &Engine, op_id: &str, repo: &Repo, bytes: i64) -> Result<(), ApiError> {
    let _ = e.conn.execute(
        "DELETE FROM git_quota_reservations WHERE expires_at < ?1",
        params![now_str()],
    );
    if bytes > CAP_PUSH_BYTES {
        return Err(ApiError::validation("push exceeds 100 MiB pack cap (rejected-quota)"));
    }
    let repo_reserved: i64 = e.conn.query_row(
        "SELECT COALESCE(SUM(bytes),0) FROM git_quota_reservations WHERE repo_id=?1",
        params![repo.id], |r| r.get(0)).unwrap_or(0);
    if quota_exceeded(repo.size_bytes.unwrap_or(0), repo_reserved, bytes, CAP_REPO_BYTES) {
        return Err(ApiError::validation("per-repo quota exceeded (rejected-quota)"));
    }
    let total_size: i64 = e.conn.query_row(
        "SELECT COALESCE(SUM(COALESCE(size_bytes,0)),0) FROM git_repos WHERE state != 'quarantined'",
        [], |r| r.get(0)).unwrap_or(0);
    let total_reserved: i64 = e.conn.query_row(
        "SELECT COALESCE(SUM(bytes),0) FROM git_quota_reservations", [], |r| r.get(0)).unwrap_or(0);
    if quota_exceeded(total_size, total_reserved, bytes, total_cap()) {
        return Err(ApiError::validation("total git quota exceeded (rejected-quota)"));
    }
    let expires = (chrono::Utc::now() + chrono::Duration::seconds(PUSH_TIMEOUT_SECS as i64 + 60))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    e.conn.execute(
        "INSERT INTO git_quota_reservations(operation_id,repo_id,bytes,expires_at) VALUES (?1,?2,?3,?4)",
        params![op_id, repo.id, bytes, expires],
    ).map_err(ApiError::from)?;
    Ok(())
}

fn release_reservation(e: &Engine, op_id: &str) {
    let _ = e.conn.execute("DELETE FROM git_quota_reservations WHERE operation_id=?1", params![op_id]);
}

/// Reconcile non-terminal push operations against actual refs.
/// refs at new sha -> finish (audited/completed); refs at old sha
/// and no quarantine -> rejected/failed, reservation released;
/// mixed/unknown -> ambiguous (pushes to that repo then refused by
/// consumer commit until resolved — never silent).
pub fn reconcile(e: &Engine) -> Result<Value, ApiError> {
    let b = broker()?;
    let _ = e.conn.execute("DELETE FROM git_quota_reservations WHERE expires_at < ?1", params![now_str()]);
    let mut stmt = e.conn.prepare(
        "SELECT id,repo_id,actor,state FROM git_push_operations WHERE state IN ('received','quarantined','validated','refs_moved','audited','ambiguous') ORDER BY created_at ASC LIMIT 200",
    ).map_err(ApiError::from)?;
    let ops: Vec<(String, String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(ApiError::from)?
        .flatten()
        .collect();
    drop(stmt);
    let mut results = Vec::new();
    for (op_id, repo_id, actor, _state) in ops {
        let Ok(repo) = find_repo(e, &repo_id) else { continue };
        let mut st = e.conn.prepare(
            "SELECT ref_name,old_sha,new_sha FROM git_push_ref_updates WHERE operation_id=?1",
        ).map_err(ApiError::from)?;
        let updates: Vec<(String, Option<String>, Option<String>)> = st
            .query_map(params![op_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(ApiError::from)?.flatten().collect();
        drop(st);
        let repo_path = b.repo_path(&repo.id)?;
        let mut all_new = !updates.is_empty();
        let mut all_old = true;
        for (ref_name, old, new) in &updates {
            let actual = b.try_text(&repo_path, &["rev-parse", "--verify", &format!("{ref_name}^{{commit}}")])
                .unwrap_or_else(|| ZERO_SHA.to_string());
            if Some(&actual) != new.as_ref() {
                all_new = false;
            }
            let old_sha = old.clone().unwrap_or_else(|| ZERO_SHA.to_string());
            if actual != old_sha {
                all_old = false;
            }
        }
        let quarantine = b.root.join("receive-quarantine").join(&op_id);
        let outcome = if all_new {
            for (ref_name, _, _) in &updates {
                let _ = e.conn.execute(
                    "UPDATE git_push_ref_updates SET applied=1 WHERE operation_id=?1 AND ref_name=?2",
                    params![op_id, ref_name]);
            }
            op_transition(e, &op_id, "reconciled", Some("accepted"), Some("reconcile: refs at new sha"));
            release_reservation(e, &op_id);
            refresh_refs_cache(e, &b, &repo);
            "reconciled"
        } else if all_old && !quarantine.exists() {
            op_transition(e, &op_id, "rejected", Some("failed"), Some("reconcile: nothing applied"));
            release_reservation(e, &op_id);
            "rejected"
        } else {
            op_transition(e, &op_id, "ambiguous", None, Some("reconcile: mixed/unknown ref state; operator resolution required"));
            "ambiguous"
        };
        let _ = e.audit(&actor, "git.push.reconcile", &repo.slug, "success", &format!("op {op_id} -> {outcome}"));
        results.push(json!({"operationId": op_id, "repo": repo.slug, "outcome": outcome}));
    }
    // Diverged sweep + opportunistic gc --auto tick (one repo).
    let ctx = SessionCtx {
        id: "system:git-reconcile".to_string(),
        username: "system:git-reconcile".to_string(),
        roles: vec!["system".to_string()],
        permissions: vec![PERM_ADMIN.to_string()],
        mfa_verified: true,
    };
    if let Ok(mut stmt) = e.conn.prepare(&format!(
        "SELECT {REPO_COLS} FROM git_repos WHERE state != 'quarantined' ORDER BY slug")) {
        if let Ok(rows) = stmt.query_map([], repo_from_row) {
            for repo in rows.flatten() {
                detect_diverged(e, &ctx, &b, &repo);
            }
        }
    }
    let gc = gc_auto_tick(e);
    Ok(json!({"reconciled": results, "gc": gc}))
}

fn repo_has_ambiguous(e: &Engine, repo_id: &str) -> bool {
    e.conn.query_row(
        "SELECT COUNT(*) FROM git_push_operations WHERE repo_id=?1 AND state='ambiguous'",
        params![repo_id], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
}

// ---------------------------------------------------------------------------
// Consumer commit (system/admin/operator under protection rules)
// ---------------------------------------------------------------------------

#[allow(dead_code)] // S3 consumer entry point
pub struct ConsumerCommit {
    pub repo_ident: String,
    pub branch: String,
    pub message: String,
    pub files: Vec<Value>,
    pub consumer_kind: Option<String>,
    pub consumer_id: Option<String>,
    pub source_version: Option<String>,
}

/// Internal system-actor consumer commit (S3 consumers call this;
/// still secret/size/protection-policy checked, never exempt).
#[allow(dead_code)] // S3 consumer entry point
pub fn consumer_commit_system(e: &Engine, req: &ConsumerCommit) -> Result<Value, ApiError> {
    let ctx = SessionCtx {
        id: "system:git-consumer".to_string(),
        username: "system:git-consumer".to_string(),
        roles: vec!["system".to_string()],
        permissions: vec![PERM_WRITE.to_string()],
        mfa_verified: true,
    };
    consumer_commit_inner(e, &ctx, ActorKind::System, "consumer", req)
}

/// Typed in-process consumer commit as an already-authenticated
/// session (e.g. gitops.intent.commit #96): same protection,
/// secret-scan and audit path as the RPC, actor kind from the
/// caller's live permissions only — never system.
pub fn consumer_commit_as(e: &Engine, ctx: &SessionCtx, req: &ConsumerCommit)
    -> Result<Value, ApiError> {
    consumer_commit_inner(e, ctx, actor_kind(ctx), "consumer", req)
}

fn consumer_commit_rpc(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    // Caller needs git:write (Operator feature branch) or git:admin.
    let ctx = e.require_any(p, "git.consumer.commit", &[PERM_WRITE, PERM_ADMIN])?;
    let files = p.get("files").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let req = ConsumerCommit {
        repo_ident: repo_ident(p)?,
        branch: s(p, "branch").unwrap_or_else(|| "main".to_string()),
        message: s(p, "message").unwrap_or_else(|| "Molecule consumer commit".to_string()),
        files,
        consumer_kind: s(p, "consumerKind"),
        consumer_id: s(p, "consumerId"),
        source_version: s(p, "sourceVersion"),
    };
    // A caller claiming to be a consumer does not become system:
    // actor kind comes from live permissions only. Protected main
    // therefore still rejects Operator even with consumer fields.
    consumer_commit_inner(e, &ctx, actor_kind(&ctx), "consumer", &req)
}

fn consumer_commit_inner(
    e: &Engine,
    ctx: &SessionCtx,
    actor: ActorKind,
    transport: &str,
    req: &ConsumerCommit,
) -> Result<Value, ApiError> {
    let repo = find_repo(e, &req.repo_ident)?;
    check_writable(e, &repo)?;
    if repo_has_ambiguous(e, &repo.id) {
        return Err(ApiError::conflict(
            "repository has an ambiguous push operation; resolve it before pushing (git.push_operations.list)",
        ));
    }
    if !valid_ref_name(&req.branch) || req.branch.starts_with("refs/") {
        return Err(ApiError::validation("branch invalid"));
    }
    if req.message.trim().is_empty() || req.message.len() > 4096 {
        return Err(ApiError::validation("message required (max 4096 chars)"));
    }
    crate::secret_scan::scan_text(&req.message)
        .map_err(|_| ApiError::validation("commit message refused: suspected secret content"))?;
    if req.files.is_empty() || req.files.len() > CAP_FILES_PER_PUSH {
        return Err(ApiError::validation(format!("files must be 1..={CAP_FILES_PER_PUSH}")));
    }
    // Validate + policy-scan every file BEFORE any object is written.
    struct FileOp { path: String, content: Vec<u8>, delete: bool, executable: bool }
    let mut ops: Vec<FileOp> = Vec::new();
    let mut total_bytes: i64 = 0;
    for f in &req.files {
        let path = f.get("path").and_then(|v| v.as_str()).unwrap_or_default().to_string();
        if !valid_path(&path) {
            return Err(ApiError::validation(format!("file path invalid: {path}")));
        }
        if path == ".gitmodules" || path.ends_with("/.gitmodules") {
            return Err(ApiError::validation("submodules are rejected (.gitmodules)"));
        }
        let delete = f.get("delete").and_then(|v| v.as_bool()).unwrap_or(false);
        let content: Vec<u8> = if delete {
            Vec::new()
        } else if let Some(b64) = f.get("contentBase64").and_then(|v| v.as_str()) {
            data_encoding::BASE64.decode(b64.as_bytes())
                .map_err(|_| ApiError::validation(format!("contentBase64 invalid for {path}")))?
        } else {
            f.get("content").and_then(|v| v.as_str()).unwrap_or_default().as_bytes().to_vec()
        };
        if content.len() > CAP_BLOB_BYTES {
            return Err(ApiError::validation(format!("blob {path} exceeds 25 MiB cap (rejected-size)")));
        }
        if is_lfs_pointer(&content) {
            return Err(ApiError::validation(format!("LFS pointers are rejected: {path}")));
        }
        if !delete {
            // Secret-scan reject, no consumer exemption. Rule/path
            // only in the error, never the secret itself.
            if let Ok(text) = std::str::from_utf8(&content) {
                if crate::secret_scan::value_looks_secret(text) {
                    // Record the rejected operation (auditable).
                    record_rejected(e, ctx, &repo, transport, "rejected-secret",
                        &format!("secret scan hit in {path}"));
                    if let (Some(kind), Some(cid)) = (&req.consumer_kind, &req.consumer_id) {
                        upsert_pin(e, kind, cid, &repo, "", req.source_version.as_deref(), "degraded");
                        emit(e, ctx, "git.consumer.degraded", &repo,
                            json!({"consumerKind": kind, "consumerId": cid, "reason": "rejected-secret"}));
                    }
                    return Err(ApiError::validation(format!(
                        "secret scan rejected commit: suspected secret in {path} (rejected-secret)"
                    )));
                }
            }
        }
        total_bytes += content.len() as i64;
        ops.push(FileOp {
            path, content, delete,
            executable: f.get("executable").and_then(|v| v.as_bool()).unwrap_or(false),
        });
    }
    // Protection before reservation/objects.
    let rules = protections(e, &repo.id);
    if let Err(reason) = check_protection(&rules, &req.branch, actor, false, false) {
        record_rejected(e, ctx, &repo, transport, "rejected-protected", &reason);
        return Err(ApiError::denied(reason));
    }

    let b = broker()?;
    let repo_path = b.repo_path(&repo.id)?;
    if !repo_path.exists() {
        return Err(ApiError::validation("repository not found"));
    }
    let op_id = crypto::new_uuid();
    let _lock = acquire_lock(&b, &repo.id, &op_id)?;
    let now = now_str();
    let deadline = (chrono::Utc::now() + chrono::Duration::seconds(PUSH_TIMEOUT_SECS as i64))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    e.conn.execute(
        "INSERT INTO git_push_operations(id,repo_id,actor,transport,state,reserved_bytes,pack_bytes,created_at,updated_at,deadline_at) VALUES (?1,?2,?3,?4,'received',?5,?5,?6,?6,?7)",
        params![op_id, repo.id, ctx.username, transport, total_bytes, now, deadline],
    ).map_err(ApiError::from)?;
    if let Err(err) = reserve_quota(e, &op_id, &repo, total_bytes) {
        op_transition(e, &op_id, "rejected", Some("rejected-quota"), Some(&err.message));
        emit(e, ctx, "git.push.rejected", &repo, json!({"operationId": op_id, "result": "rejected-quota"}));
        return Err(err);
    }
    op_transition(e, &op_id, "quarantined", None, None);

    let ref_name = format!("refs/heads/{}", req.branch);
    let old_sha = b.try_text(&repo_path, &["rev-parse", "--verify", &format!("{ref_name}^{{commit}}")])
        .filter(|x| valid_full_sha(x));
    // Parent: branch head, else default-branch head (feature branch
    // from main), else none (first commit).
    let parent = old_sha.clone().or_else(|| head_sha(&b, &repo));

    let result = (|| -> Result<String, ApiError> {
        let scratch = b.root.join("tmp").join(&op_id);
        std::fs::create_dir_all(&scratch).map_err(ApiError::from)?;
        let index = scratch.join("index");
        let index_str = index.to_string_lossy().to_string();
        let env: [(&str, &str); 1] = [("GIT_INDEX_FILE", &index_str)];
        let run_idx = |args: &[&str], stdin: Option<&[u8]>| -> Result<Vec<u8>, ApiError> {
            let (ok, out) = b.run(Some(&repo_path), args, stdin, &env, 120, 4 * 1024 * 1024)?;
            if ok { Ok(out) } else { Err(ApiError::validation("git plumbing failed")) }
        };
        if let Some(parent_sha) = &parent {
            run_idx(&["read-tree", parent_sha], None)?;
        } else {
            run_idx(&["read-tree", "--empty"], None)?;
        }
        for op in &ops {
            if op.delete {
                run_idx(&["update-index", "--force-remove", "--", &op.path], None)?;
            } else {
                let sha = String::from_utf8_lossy(&run_idx(&["hash-object", "-w", "--stdin"], Some(&op.content))?)
                    .trim().to_string();
                if !valid_full_sha(&sha) {
                    return Err(ApiError::unknown("hash-object failed"));
                }
                let mode = if op.executable { "100755" } else { "100644" };
                let cacheinfo = format!("{mode},{sha},{}", op.path);
                run_idx(&["update-index", "--add", "--cacheinfo", &cacheinfo], None)?;
            }
        }
        let tree = String::from_utf8_lossy(&run_idx(&["write-tree"], None)?).trim().to_string();
        if !valid_full_sha(&tree) {
            return Err(ApiError::unknown("write-tree failed"));
        }
        // No-change: tree equals parent tree -> pin/return parent.
        if let Some(parent_sha) = &parent {
            if let Some(parent_tree) = b.try_text(&repo_path, &["rev-parse", &format!("{parent_sha}^{{tree}}")]) {
                if parent_tree == tree && old_sha.is_some() {
                    let _ = std::fs::remove_dir_all(&scratch);
                    return Ok(parent_sha.clone());
                }
            }
        }
        op_transition(e, &op_id, "validated", None, None);
        let mut commit_args: Vec<&str> = vec!["commit-tree", &tree];
        if let Some(parent_sha) = &parent {
            commit_args.push("-p");
            commit_args.push(parent_sha);
        }
        commit_args.push("-m");
        commit_args.push(&req.message);
        let author_env = [
            ("GIT_AUTHOR_NAME", ctx.username.as_str()),
            ("GIT_COMMITTER_NAME", ctx.username.as_str()),
        ];
        let (ok, out) = b.run(Some(&repo_path), &commit_args, None, &author_env, 60, 65536)?;
        if !ok {
            return Err(ApiError::unknown("commit-tree failed"));
        }
        let new_sha = String::from_utf8_lossy(&out).trim().to_string();
        if !valid_full_sha(&new_sha) {
            return Err(ApiError::unknown("commit-tree failed"));
        }
        // Record ref update BEFORE refs move.
        let _ = e.conn.execute(
            "INSERT OR REPLACE INTO git_push_ref_updates(operation_id,ref_name,old_sha,new_sha,forced,applied) VALUES (?1,?2,?3,?4,0,0)",
            params![op_id, ref_name, old_sha.clone().unwrap_or_else(|| ZERO_SHA.to_string()), new_sha],
        );
        // CAS update-ref: old value must still match.
        let old_arg = old_sha.clone().unwrap_or_else(|| ZERO_SHA.to_string());
        let (ok, _) = b.run(Some(&repo_path), &["update-ref", &ref_name, &new_sha, &old_arg], None, &[], 60, 65536)?;
        if !ok {
            op_transition(e, &op_id, "ambiguous", None, Some("update-ref CAS failed"));
            emit(e, ctx, "git.push.ambiguous", &repo, json!({"operationId": op_id}));
            return Err(ApiError::conflict("branch moved concurrently; operation marked ambiguous for reconcile"));
        }
        let _ = e.conn.execute(
            "UPDATE git_push_ref_updates SET applied=1 WHERE operation_id=?1 AND ref_name=?2",
            params![op_id, ref_name]);
        op_transition(e, &op_id, "refs_moved", None, None);
        let _ = std::fs::remove_dir_all(&scratch);
        Ok(new_sha)
    })();

    match result {
        Ok(new_sha) => {
            refresh_refs_cache(e, &b, &repo);
            let size = dir_size(&repo_path);
            let _ = e.conn.execute(
                "UPDATE git_repos SET size_bytes=?1,updated_at=?2 WHERE id=?3",
                params![size, now_str(), repo.id]);
            op_transition(e, &op_id, "audited", Some("accepted"), None);
            let _ = e.audit(&ctx.username, "git.consumer.commit", &repo.slug, "success",
                &format!("op {op_id} {} -> {}", req.branch, &new_sha[..12.min(new_sha.len())]));
            emit(e, ctx, "git.push.completed", &repo, json!({
                "operationId": op_id, "ref": ref_name, "newSha": new_sha,
                "oldSha": old_sha.clone().unwrap_or_else(|| ZERO_SHA.to_string()),
            }));
            if let (Some(kind), Some(cid)) = (&req.consumer_kind, &req.consumer_id) {
                upsert_pin(e, kind, cid, &repo, &new_sha, req.source_version.as_deref(), "mirrored");
                emit(e, ctx, "git.consumer.mirrored", &repo, json!({
                    "consumerKind": kind, "consumerId": cid, "pinnedCommit": new_sha,
                }));
            }
            // Head may have moved beyond other consumers' pins.
            detect_diverged(e, ctx, &b, &repo);
            release_reservation(e, &op_id);
            op_transition(e, &op_id, "completed", Some("accepted"), None);
            Ok(json!({
                "operationId": op_id, "repo": repo.slug, "branch": req.branch,
                "commit": new_sha, "sha": new_sha, "state": "completed", "result": "accepted",
            }))
        }
        Err(err) => {
            // Ambiguous stays ambiguous for reconcile; other failures
            // are terminal rejected/failed with reservation released.
            let state: String = e.conn.query_row(
                "SELECT state FROM git_push_operations WHERE id=?1", params![op_id], |r| r.get(0))
                .unwrap_or_default();
            if state != "ambiguous" {
                op_transition(e, &op_id, "rejected", Some("failed"), Some(&err.message));
                release_reservation(e, &op_id);
                emit(e, ctx, "git.push.rejected", &repo, json!({"operationId": op_id, "result": "failed"}));
            }
            Err(err)
        }
    }
}

fn record_rejected(e: &Engine, ctx: &SessionCtx, repo: &Repo, transport: &str, result: &str, reason: &str) {
    let op_id = crypto::new_uuid();
    let now = now_str();
    let _ = e.conn.execute(
        "INSERT INTO git_push_operations(id,repo_id,actor,transport,state,result,reason,created_at,updated_at) VALUES (?1,?2,?3,?4,'rejected',?5,?6,?7,?7)",
        params![op_id, repo.id, ctx.username, transport, result, reason, now],
    );
    emit(e, ctx, "git.push.rejected", repo, json!({"operationId": op_id, "result": result}));
    let _ = e.audit(&ctx.username, "git.push.rejected", &repo.slug, "denied", reason);
}

fn upsert_pin(e: &Engine, kind: &str, cid: &str, repo: &Repo, commit: &str, source_version: Option<&str>, state: &str) {
    // Degraded keeps any previous pin (never overwrites with empty).
    if state == "degraded" {
        let existing: Option<String> = e.conn.query_row(
            "SELECT pinned_commit FROM git_consumer_pins WHERE consumer_kind=?1 AND consumer_id=?2",
            params![kind, cid], |r| r.get(0)).optional().ok().flatten();
        if let Some(prev) = existing {
            let _ = e.conn.execute(
                "UPDATE git_consumer_pins SET state='degraded',diverged_notified_head=NULL,updated_at=?1 WHERE consumer_kind=?2 AND consumer_id=?3",
                params![now_str(), kind, cid]);
            let _ = prev;
            return;
        }
    }
    let _ = e.conn.execute(
        "INSERT INTO git_consumer_pins(consumer_kind,consumer_id,repo_id,pinned_commit,source_version,state,diverged_notified_head,updated_at) VALUES (?1,?2,?3,?4,?5,?6,NULL,?7) ON CONFLICT(consumer_kind,consumer_id) DO UPDATE SET repo_id=?3,pinned_commit=?4,source_version=?5,state=?6,diverged_notified_head=NULL,updated_at=?7",
        params![kind, cid, repo.id, commit, source_version, state, now_str()],
    );
}

// ---------------------------------------------------------------------------
// S3 consumers: export / import-draft / pins (plan v2 §8, §11)
//
// DB remains truth for published versions. Export is an explicit
// action (never hooked into publish, so a git failure can never
// block publishing): it serialises the published version (or an
// explicitly named version) under `<kind>s/<consumer-id>/...` via
// the system consumer commit (secret/size/protection policy still
// applies, no exemption) and the pin is recorded `mirrored` with
// `source_version`. A failed export marks an existing pin
// `degraded` (previous pinned commit kept) and returns the honest
// error. Import reads only at a pinned full 40-hex commit (branch
// names / short shas refused) and creates a DRAFT version only —
// it never publishes and never overwrites a published version
// (a fresh draft version is minted even if a draft already exists).
// ---------------------------------------------------------------------------

fn consumer_kind(p: &Value) -> Result<String, ApiError> {
    let kind = req(p, "consumerKind")?;
    if matches!(kind.as_str(), "script" | "check" | "workflow") {
        Ok(kind)
    } else {
        Err(ApiError::validation(
            "consumerKind must be script|check|workflow",
        ))
    }
}

fn mark_pin_degraded_if_exists(e: &Engine, kind: &str, consumer_id: &str) {
    // Only an existing pin is degraded; a failed first export does
    // not invent a pin (the secret-scan path in consumer_commit_inner
    // is the one exception: it records the rejection as degraded).
    let _ = e.conn.execute(
        "UPDATE git_consumer_pins SET state='degraded',updated_at=?1 WHERE consumer_kind=?2 AND consumer_id=?3",
        params![now_str(), kind, consumer_id],
    );
}

/// Pin info for run/publish responses (S3 item: runs use pinned).
/// Returns the pin only when it exists and, if `version` is given,
/// its `source_version` matches that version — a pin for another
/// version is not claimed for this run.
pub(crate) fn consumer_pin_json(
    e: &Engine,
    kind: &str,
    consumer_id: &str,
    version: Option<i64>,
) -> Option<Value> {
    let row: Option<(String, String, Option<String>, String, Option<String>, String)> = e
        .conn
        .query_row(
            "SELECT p.repo_id,p.pinned_commit,p.source_version,p.state,p.updated_at,r.slug \
             FROM git_consumer_pins p JOIN git_repos r ON r.id=p.repo_id \
             WHERE p.consumer_kind=?1 AND p.consumer_id=?2",
            params![kind, consumer_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .ok()
        .flatten();
    let (repo_id, pinned, source_version, state, updated_at, slug) = row?;
    if let Some(v) = version {
        if source_version.as_deref() != Some(v.to_string().as_str()) {
            return None;
        }
    }
    Some(json!({
        "consumerKind": kind, "consumerId": consumer_id,
        "repoId": repo_id, "repo": slug,
        "pinnedCommit": pinned, "sourceVersion": source_version,
        "state": state, "updatedAt": updated_at,
    }))
}

fn path_safe_id(id: &str) -> Result<(), ApiError> {
    if !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        && !id.contains("..")
    {
        Ok(())
    } else {
        Err(ApiError::validation(format!(
            "consumer id '{id}' is not path-safe for git export (allowed: letters, digits, '.', '_', '-')"
        )))
    }
}

fn explicit_version(p: &Value) -> Result<Option<i64>, ApiError> {
    match p.get("version") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .filter(|n| *n > 0)
            .map(Some)
            .ok_or_else(|| ApiError::validation("version must be a positive integer")),
    }
}

fn latest_published_version(
    e: &Engine,
    table: &str,
    def_id: &str,
    kind: &str,
) -> Result<i64, ApiError> {
    // `table` is a fixed internal literal, never caller input.
    let v: Option<i64> = e
        .conn
        .query_row(
            &format!(
                "SELECT MAX(version) FROM {table} WHERE definition_id=?1 AND published_at IS NOT NULL"
            ),
            params![def_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    v.ok_or_else(|| {
        ApiError::validation(format!(
            "no published {kind} version to export; publish first or pass an explicit version"
        ))
    })
}

/// Resolve + serialise one consumer version for export.
/// Returns (canonical consumer id, version, files).
fn consumer_export_files(
    e: &Engine,
    kind: &str,
    consumer_id: &str,
    version: Option<i64>,
) -> Result<(String, i64, Vec<Value>), ApiError> {
    match kind {
        "script" => {
            let def = crate::qapp::load_definition(e, consumer_id)?;
            let def_id = def["id"].as_str().unwrap_or_default().to_string();
            path_safe_id(&def_id)?;
            let version = match version {
                Some(v) => v,
                None => latest_published_version(e, "qapp_definition_versions", &def_id, "script")?,
            };
            let ver = crate::qapp::load_version(e, &def_id, version)?;
            let meta = json!({
                "format": "molecule-git-consumer/1",
                "consumerKind": "script", "consumerId": def_id,
                "slug": def["slug"], "name": def["name"],
                "description": def["description"], "version": version,
                "inputSchema": ver["inputSchema"],
                "outputSchema": ver["outputSchema"],
                "inventoryReads": ver["inventoryReads"],
                "outputKind": ver["outputKind"],
                "timeoutSeconds": ver["timeoutSeconds"],
                "sourceSha256": ver["sourceSha256"],
                "publishedAt": ver["publishedAt"],
            });
            Ok((
                def_id.clone(),
                version,
                vec![
                    json!({"path": format!("scripts/{def_id}/source.py"),
                           "content": ver["source"].as_str().unwrap_or_default()}),
                    json!({"path": format!("scripts/{def_id}/meta.json"),
                           "content": format!("{}\n", serde_json::to_string_pretty(&meta).unwrap_or_default())}),
                ],
            ))
        }
        "check" => {
            let def = crate::assurance::get_definition(e, consumer_id)?;
            let def_id = def["id"].as_str().unwrap_or_default().to_string();
            path_safe_id(&def_id)?;
            let version = match version {
                Some(v) => v,
                None => latest_published_version(e, "assurance_versions", &def_id, "check")?,
            };
            let spec = crate::assurance::get_spec(e, &def_id, version)?;
            crate::assurance::validate_spec(&spec)?;
            let published_at: Option<String> = e
                .conn
                .query_row(
                    "SELECT published_at FROM assurance_versions WHERE definition_id=?1 AND version=?2",
                    params![def_id, version],
                    |r| r.get(0),
                )
                .optional()
                .map_err(ApiError::from)?
                .flatten();
            let doc = json!({
                "format": "molecule-git-consumer/1",
                "consumerKind": "check", "consumerId": def_id,
                "slug": def["slug"], "name": def["name"],
                "intent": def["intent"], "version": version,
                "publishedAt": published_at, "spec": spec,
            });
            Ok((
                def_id.clone(),
                version,
                vec![json!({"path": format!("checks/{def_id}/spec.json"),
                            "content": format!("{}\n", serde_json::to_string_pretty(&doc).unwrap_or_default())})],
            ))
        }
        _ => {
            // workflow: no draft/published lifecycle; versions are
            // immutable rows, latest is the live definition.
            path_safe_id(consumer_id)?;
            let version = match version {
                Some(v) => v,
                None => {
                    let v: Option<i64> = e
                        .conn
                        .query_row(
                            "SELECT MAX(version) FROM workflow_definitions WHERE id=?1",
                            params![consumer_id],
                            |r| r.get(0),
                        )
                        .map_err(ApiError::from)?;
                    v.ok_or_else(|| {
                        ApiError::validation("workflow definition not found")
                    })?
                }
            };
            let row: Option<(String, i64, String, String, String, String, i64)> = e
                .conn
                .query_row(
                    "SELECT name,enabled,trigger_json,steps_json,created_by,created_at,schema_version \
                     FROM workflow_definitions WHERE id=?1 AND version=?2",
                    params![consumer_id, version],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    },
                )
                .optional()
                .map_err(ApiError::from)?;
            let (name, enabled, trigger_json, steps_json, created_by, created_at, schema_version) =
                row.ok_or_else(|| ApiError::validation("workflow definition version not found"))?;
            let trigger: Value = serde_json::from_str(&trigger_json)
                .map_err(|_| ApiError::unknown("stored workflow trigger is not valid JSON"))?;
            let steps: Value = serde_json::from_str(&steps_json)
                .map_err(|_| ApiError::unknown("stored workflow steps are not valid JSON"))?;
            let doc = json!({
                "format": "molecule-git-consumer/1",
                "consumerKind": "workflow", "consumerId": consumer_id,
                "id": consumer_id, "version": version, "name": name,
                "enabled": enabled != 0, "schemaVersion": schema_version,
                "trigger": trigger, "steps": steps,
                "createdBy": created_by, "createdAt": created_at,
            });
            Ok((
                consumer_id.to_string(),
                version,
                vec![json!({"path": format!("workflows/{consumer_id}/definition.json"),
                            "content": format!("{}\n", serde_json::to_string_pretty(&doc).unwrap_or_default())})],
            ))
        }
    }
}

fn consumer_export(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_any(p, "git.consumer.export", &[PERM_WRITE, PERM_ADMIN])?;
    let kind = consumer_kind(p)?;
    let consumer_id = req(p, "consumerId")?;
    let repo = find_repo(e, &repo_ident(p)?)?;
    let version = explicit_version(p)?;
    // Canonical id for degraded marking even when addressed by slug
    // and resolution then fails (pins are keyed by canonical id).
    let addressed_id = match kind.as_str() {
        "script" => crate::qapp::load_definition(e, &consumer_id)
            .ok()
            .and_then(|d| d["id"].as_str().map(|x| x.to_string()))
            .unwrap_or_else(|| consumer_id.clone()),
        "check" => crate::assurance::get_definition(e, &consumer_id)
            .ok()
            .and_then(|d| d["id"].as_str().map(|x| x.to_string()))
            .unwrap_or_else(|| consumer_id.clone()),
        _ => consumer_id.clone(),
    };
    let (canonical_id, version, files) =
        match consumer_export_files(e, &kind, &consumer_id, version) {
            Ok(v) => v,
            Err(err) => {
                mark_pin_degraded_if_exists(e, &kind, &addressed_id);
                return Err(err);
            }
        };
    let paths: Vec<Value> = files
        .iter()
        .filter_map(|f| f.get("path").cloned())
        .collect();
    let commit_req = ConsumerCommit {
        repo_ident: repo.slug.clone(),
        branch: repo.default_branch.clone(),
        message: format!("Export {kind} {canonical_id} v{version}"),
        files,
        consumer_kind: Some(kind.clone()),
        consumer_id: Some(canonical_id.clone()),
        source_version: Some(version.to_string()),
    };
    match consumer_commit_system(e, &commit_req) {
        Ok(result) => {
            let _ = e.audit(
                &ctx.username,
                "git.consumer.export",
                &repo.slug,
                "success",
                &format!("{kind} {canonical_id} v{version}"),
            );
            Ok(json!({
                "consumerKind": kind, "consumerId": canonical_id,
                "repo": repo.slug, "repoId": repo.id,
                "branch": repo.default_branch,
                "version": version, "sourceVersion": version.to_string(),
                "commit": result["commit"], "pinnedCommit": result["commit"],
                "operationId": result["operationId"],
                "state": "mirrored", "paths": paths,
            }))
        }
        Err(err) => {
            // Honest failure: existing pin goes degraded (kept
            // pinned commit), publish is never involved/blocked.
            mark_pin_degraded_if_exists(e, &kind, &canonical_id);
            let _ = e.audit(
                &ctx.username,
                "git.consumer.export",
                &repo.slug,
                "failure",
                &format!("{kind} {canonical_id} v{version}"),
            );
            Err(err)
        }
    }
}

fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let mut slug = out.trim_matches('-').to_string();
    if slug.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        slug = format!("s-{slug}");
    }
    slug.truncate(64);
    slug.trim_end_matches('-').to_string()
}

fn sibling_path(path: &str, name: &str) -> String {
    match path.rfind('/') {
        Some(i) => format!("{}/{name}", &path[..i]),
        None => name.to_string(),
    }
}

fn read_pinned_text(
    e: &Engine,
    repo_ident: &str,
    sha: &str,
    path: &str,
) -> Result<String, ApiError> {
    let v = read_pinned(e, repo_ident, sha, path)?;
    v["content"]
        .as_str()
        .map(|x| x.to_string())
        .ok_or_else(|| ApiError::validation("pinned file has no text content"))
}

fn import_script_draft(
    e: &Engine,
    ctx: &SessionCtx,
    p: &Value,
    repo_ident: &str,
    sha: &str,
    path: &str,
    content: &str,
) -> Result<Value, ApiError> {
    let (source, meta): (String, Value) = if path.ends_with(".py") {
        let meta = read_pinned_text(e, repo_ident, sha, &sibling_path(path, "meta.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or_else(|| json!({}));
        (content.to_string(), meta)
    } else if path.ends_with(".json") {
        let meta: Value = serde_json::from_str(content)
            .map_err(|_| ApiError::validation("script meta file is not valid JSON"))?;
        let source = match meta.get("source").and_then(|v| v.as_str()) {
            Some(src) => src.to_string(),
            None => read_pinned_text(e, repo_ident, sha, &sibling_path(path, "source.py"))
                .map_err(|_| {
                    ApiError::validation(
                        "script import needs a .py source file (or meta.json beside source.py at the pinned commit)",
                    )
                })?,
        };
        (source, meta)
    } else {
        return Err(ApiError::validation(
            "script import path must be a .py source file (export layout: scripts/<id>/source.py)",
        ));
    };
    if crate::secret_scan::value_looks_secret(&source) {
        return Err(ApiError::validation(
            "script import refused: suspected secret content in source (rejected-secret)",
        ));
    }
    // Reuse the existing Script version validation (source size,
    // schema subset, inventory-read allowlist, output kind, timeout).
    let mut input = json!({"source": source});
    for k in ["inputSchema", "outputSchema", "inventoryReads", "outputKind", "timeoutSeconds"] {
        if let Some(v) = meta.get(k) {
            input[k] = v.clone();
        }
    }
    let change_note = format!("Imported draft from git {sha} {path}");
    match s(p, "consumerId").filter(|x| !x.trim().is_empty()) {
        Some(consumer_id) => {
            let def = crate::qapp::load_definition(e, &consumer_id)?;
            if def["owner"].as_str() != Some(ctx.username.as_str())
                && !ctx.has(crate::qapp::PERM_QAPP_ADMIN)
                && !ctx.has(PERM_ADMIN)
            {
                return Err(ApiError::denied(
                    "only the script owner, a qapp:admin holder, or git:admin may import a draft into this definition",
                ));
            }
            let def_id = def["id"].as_str().unwrap_or_default().to_string();
            let current = def["currentVersion"].as_i64().unwrap_or(1);
            let cur = crate::qapp::load_version(e, &def_id, current)?;
            let base = crate::qapp::VersionInput {
                source: cur["source"].as_str().unwrap_or_default().to_string(),
                input_schema: cur["inputSchema"].clone(),
                output_schema: cur["outputSchema"].clone(),
                inventory_reads: cur["inventoryReads"].clone(),
                output_kind: cur["outputKind"].as_str().unwrap_or("analysis").to_string(),
                timeout_seconds: cur["timeoutSeconds"].as_i64().unwrap_or(30),
            };
            let v = crate::qapp::parse_version_input(&input, Some(&base))?;
            let next: i64 = e
                .conn
                .query_row(
                    "SELECT COALESCE(MAX(version),0)+1 FROM qapp_definition_versions WHERE definition_id=?1",
                    params![def_id],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            crate::itsm::in_tx(e, |e| {
                crate::qapp::insert_version(e, &def_id, next, &v, &ctx.username, &change_note)?;
                e.conn.execute(
                    "UPDATE qapp_definitions SET lifecycle='draft',current_version=?2,updated_at=?3 WHERE id=?1",
                    params![def_id, next, now_str()],
                )?;
                Ok(())
            })?;
            Ok(json!({"consumerKind": "script", "consumerId": def_id,
                      "definitionId": def_id, "slug": def["slug"],
                      "version": next, "draft": true, "published": false,
                      "lifecycle": "draft"}))
        }
        None => {
            let name = s(p, "name")
                .or_else(|| meta.get("name").and_then(|v| v.as_str()).map(|x| x.to_string()))
                .filter(|x| !x.trim().is_empty())
                .ok_or_else(|| {
                    ApiError::validation("name required when consumerId is absent (new script definition)")
                })?;
            // An explicit name means a new identity: derive its slug
            // rather than reusing the exported definition's slug.
            let slug = s(p, "slug")
                .or_else(|| {
                    if s(p, "name").is_some() {
                        Some(slugify(&name))
                    } else {
                        meta.get("slug").and_then(|v| v.as_str()).map(|x| x.to_string())
                    }
                })
                .unwrap_or_else(|| slugify(&name));
            if !crate::qapp::valid_slug(&slug) {
                return Err(ApiError::validation(
                    "slug must start with a letter and contain only lowercase letters, digits, '-' or '_' (max 64)",
                ));
            }
            let v = crate::qapp::parse_version_input(&input, None)?;
            let id = crypto::new_uuid();
            let t = now_str();
            let description = s(p, "description")
                .or_else(|| meta.get("description").and_then(|v| v.as_str()).map(|x| x.to_string()))
                .unwrap_or_default();
            crate::itsm::in_tx(e, |e| {
                e.conn
                    .execute(
                        "INSERT INTO qapp_definitions(id,slug,name,description,owner,lifecycle,current_version,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'draft',1,?6,?6)",
                        params![id, slug, name, description, ctx.username, t],
                    )
                    .map_err(|err| {
                        if err.to_string().contains("UNIQUE") {
                            ApiError::conflict("a script with this slug already exists")
                        } else {
                            ApiError::from(err)
                        }
                    })?;
                crate::qapp::insert_version(e, &id, 1, &v, &ctx.username, &change_note)?;
                Ok(())
            })?;
            Ok(json!({"consumerKind": "script", "consumerId": id,
                      "definitionId": id, "slug": slug,
                      "version": 1, "draft": true, "published": false,
                      "lifecycle": "draft", "created": true}))
        }
    }
}

fn import_check_draft(
    e: &Engine,
    ctx: &SessionCtx,
    p: &Value,
    sha: &str,
    path: &str,
    content: &str,
) -> Result<Value, ApiError> {
    let doc: Value = serde_json::from_str(content)
        .map_err(|_| ApiError::validation("check import file is not valid JSON"))?;
    let spec = doc.get("spec").cloned().unwrap_or_else(|| doc.clone());
    crate::assurance::validate_spec(&spec)?;
    let _ = (sha, path);
    match s(p, "consumerId").filter(|x| !x.trim().is_empty()) {
        Some(consumer_id) => {
            let def = crate::assurance::get_definition(e, &consumer_id)?;
            if def["owner"].as_str() != Some(ctx.username.as_str())
                && !ctx.has(crate::assurance::PERM_ADMIN)
                && !ctx.has(PERM_ADMIN)
            {
                return Err(ApiError::denied(
                    "only the check owner, an assurance:admin holder, or git:admin may import a draft into this definition",
                ));
            }
            let def_id = def["id"].as_str().unwrap_or_default().to_string();
            let next: i64 = e
                .conn
                .query_row(
                    "SELECT COALESCE(MAX(version),0)+1 FROM assurance_versions WHERE definition_id=?1",
                    params![def_id],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            crate::itsm::in_tx(e, |e| {
                e.conn.execute(
                    "INSERT INTO assurance_versions(definition_id,version,spec_json,author,created_at) VALUES(?1,?2,?3,?4,?5)",
                    params![def_id, next, spec.to_string(), ctx.username, now_str()],
                )?;
                e.conn.execute(
                    "UPDATE assurance_definitions SET lifecycle='draft',current_version=?2,updated_at=?3 WHERE id=?1",
                    params![def_id, next, now_str()],
                )?;
                Ok(())
            })?;
            Ok(json!({"consumerKind": "check", "consumerId": def_id,
                      "definitionId": def_id, "slug": def["slug"],
                      "version": next, "draft": true, "published": false,
                      "lifecycle": "draft"}))
        }
        None => {
            let name = s(p, "name")
                .or_else(|| doc.get("name").and_then(|v| v.as_str()).map(|x| x.to_string()))
                .filter(|x| !x.trim().is_empty())
                .ok_or_else(|| {
                    ApiError::validation("name required when consumerId is absent (new check definition)")
                })?;
            let slug = s(p, "slug")
                .or_else(|| {
                    if s(p, "name").is_some() {
                        Some(slugify(&name))
                    } else {
                        doc.get("slug").and_then(|v| v.as_str()).map(|x| x.to_string())
                    }
                })
                .unwrap_or_else(|| slugify(&name));
            if slug.len() > 64
                || slug.is_empty()
                || !slug
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
            {
                return Err(ApiError::validation("slug must be lowercase slug"));
            }
            let intent = s(p, "intent")
                .or_else(|| doc.get("intent").and_then(|v| v.as_str()).map(|x| x.to_string()))
                .unwrap_or_default();
            let id = crypto::new_uuid();
            let t = now_str();
            crate::itsm::in_tx(e, |e| {
                e.conn
                    .execute(
                        "INSERT INTO assurance_definitions(id,slug,name,intent,owner,lifecycle,current_version,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'draft',1,?6,?6)",
                        params![id, slug, name, intent, ctx.username, t],
                    )
                    .map_err(|_| ApiError::conflict("a check with this slug already exists"))?;
                e.conn.execute(
                    "INSERT INTO assurance_versions(definition_id,version,spec_json,author,created_at) VALUES(?1,1,?2,?3,?4)",
                    params![id, spec.to_string(), ctx.username, t],
                )?;
                Ok(())
            })?;
            Ok(json!({"consumerKind": "check", "consumerId": id,
                      "definitionId": id, "slug": slug,
                      "version": 1, "draft": true, "published": false,
                      "lifecycle": "draft", "created": true}))
        }
    }
}

fn consumer_import_draft(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_any(p, "git.consumer.import_draft", &[PERM_WRITE, PERM_ADMIN])?;
    let kind = consumer_kind(p)?;
    let repo_ident = repo_ident(p)?;
    let repo = find_repo(e, &repo_ident)?;
    if repo.state == "quarantined" {
        return Err(ApiError::validation("repository not found"));
    }
    let path = req(p, "path")?;
    if !valid_path(&path) {
        return Err(ApiError::validation("path invalid"));
    }
    let sha = s(p, "commitSha")
        .or_else(|| s(p, "pinnedCommit"))
        .or_else(|| s(p, "sha"))
        .filter(|x| !x.trim().is_empty())
        .ok_or_else(|| ApiError::validation("commitSha required (pinned full 40-hex commit)"))?;
    if !valid_full_sha(&sha) {
        return Err(ApiError::validation(
            "commitSha must be a pinned full 40-hex commit sha; branch names and short shas are refused for import",
        ));
    }
    // Pinned read through the broker (binary / >1 MiB refused).
    let content = read_pinned_text(e, &repo.slug, &sha, &path)?;
    let mut out = match kind.as_str() {
        "script" => import_script_draft(e, &ctx, p, &repo.slug, &sha, &path, &content)?,
        "check" => import_check_draft(e, &ctx, p, &sha, &path, &content)?,
        _ => {
            return Err(ApiError::validation(
                "workflow import_draft is unsupported: workflow definitions have no draft lifecycle (a new version would supersede the latest version and change what runs); workflow export is supported, import creates no version and never overwrites a published definition",
            ))
        }
    };
    let _ = e.audit(
        &ctx.username,
        "git.consumer.import_draft",
        &repo.slug,
        "success",
        &format!("{kind} {} draft v{} from {} {path}",
            out["consumerId"].as_str().unwrap_or_default(),
            out["version"].as_i64().unwrap_or_default(),
            &sha[..12]),
    );
    out["repo"] = json!(repo.slug);
    out["commitSha"] = json!(sha);
    out["path"] = json!(path);
    Ok(out)
}

/// Pins with computed state: stored `degraded` wins; otherwise
/// `diverged` when the repo default-branch head has moved beyond
/// the pinned commit, `mirrored` when head == pin. When the head
/// cannot be read (broker unavailable / empty repo) the stored
/// state is reported with `headKnown:false` — never faked.
fn consumer_pins_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "git.consumer.pins", Some(PERM_READ))?;
    let kind_filter = s(p, "consumerKind").filter(|x| !x.trim().is_empty());
    if let Some(k) = &kind_filter {
        if !matches!(k.as_str(), "script" | "check" | "workflow") {
            return Err(ApiError::validation("consumerKind must be script|check|workflow"));
        }
    }
    let repo_filter = match s(p, "repo").or_else(|| s(p, "slug")).or_else(|| s(p, "repoId")) {
        Some(ident) if !ident.trim().is_empty() => Some(find_repo(e, &ident)?.id),
        _ => None,
    };
    let b = broker();
    // Pins-read divergence detection (deduped event, v41 marker).
    if let Ok(broker) = &b {
        if let Ok(mut stmt) = e.conn.prepare(&format!(
            "SELECT {REPO_COLS} FROM git_repos WHERE state != 'quarantined' ORDER BY slug")) {
            if let Ok(rows) = stmt.query_map([], repo_from_row) {
                for repo in rows.flatten() {
                    detect_diverged(e, &ctx, broker, &repo);
                }
            }
        }
    }
    let mut stmt = e
        .conn
        .prepare(
            "SELECT p.consumer_kind,p.consumer_id,p.repo_id,p.pinned_commit,p.source_version,p.state,p.updated_at,r.slug,r.default_branch \
             FROM git_consumer_pins p JOIN git_repos r ON r.id=p.repo_id \
             WHERE (?1 IS NULL OR p.consumer_kind=?1) AND (?2 IS NULL OR p.repo_id=?2) \
             ORDER BY p.consumer_kind,p.consumer_id LIMIT 500",
        )
        .map_err(ApiError::from)?;
    let rows: Vec<(String, String, String, String, Option<String>, String, Option<String>, String, String)> =
        stmt.query_map(params![kind_filter, repo_filter], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        })
        .map_err(ApiError::from)?
        .collect::<Result<_, _>>()
        .map_err(ApiError::from)?;
    drop(stmt);
    let mut heads: std::collections::HashMap<String, Option<String>> =
        std::collections::HashMap::new();
    let mut items = Vec::new();
    for (kind, cid, repo_id, pinned, source_version, stored, updated_at, slug, default_branch) in rows {
        let head = heads
            .entry(repo_id.clone())
            .or_insert_with(|| match (&b, find_repo(e, &repo_id)) {
                (Ok(broker), Ok(repo)) => head_sha(broker, &repo),
                _ => None,
            })
            .clone();
        let state = if stored == "degraded" || pinned.is_empty() {
            "degraded"
        } else if let Some(h) = &head {
            if h == &pinned {
                "mirrored"
            } else {
                "diverged"
            }
        } else {
            stored.as_str()
        };
        items.push(json!({
            "consumerKind": kind, "consumerId": cid,
            "repoId": repo_id, "repo": slug,
            "defaultBranch": default_branch,
            "pinnedCommit": pinned, "sourceVersion": source_version,
            "state": state, "storedState": stored,
            "headSha": head, "headKnown": head.is_some(),
            "updatedAt": updated_at,
        }));
    }
    Ok(json!({"available": b.is_ok(), "items": items, "total": items.len()}))
}

// ---------------------------------------------------------------------------
// Backup foundation: bundle-per-repo under lock + manifest + journal
// ---------------------------------------------------------------------------

fn backup_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "git.backup.create", Some(PERM_ADMIN))?;
    let b = broker()?;
    let repos: Vec<Repo> = match s(p, "repoId").or_else(|| s(p, "slug")) {
        Some(ident) => vec![find_repo(e, &ident)?],
        None => {
            let mut stmt = e.conn.prepare(&format!(
                "SELECT {REPO_COLS} FROM git_repos WHERE state != 'quarantined' ORDER BY slug"))
                .map_err(ApiError::from)?;
            let rows = stmt.query_map([], repo_from_row).map_err(ApiError::from)?;
            rows.flatten().collect()
        }
    };
    let journal_id = crypto::new_uuid();
    let now = now_str();
    e.conn.execute(
        "INSERT INTO git_backup_journal(id,kind,state,created_at,updated_at) VALUES (?1,'backup','started',?2,?2)",
        params![journal_id, now],
    ).map_err(ApiError::from)?;
    let set_dir = b.root.join("bundles").join(&journal_id);
    let outcome = (|| -> Result<Value, ApiError> {
        std::fs::create_dir_all(&set_dir).map_err(ApiError::from)?;
        let _ = std::fs::set_permissions(&set_dir, std::fs::Permissions::from_mode(0o700));
        let mut manifest_repos = Vec::new();
        for repo in &repos {
            let _lock = acquire_lock(&b, &repo.id, &journal_id)?;
            let repo_path = b.repo_path(&repo.id)?;
            let refs = refresh_refs_cache(e, &b, repo);
            let ref_map: serde_json::Map<String, Value> = refs.iter()
                .map(|(n, sha)| (n.clone(), json!(sha))).collect();
            // S4: full DB-row metadata in the manifest (additive
            // fields, format stays molecule-git-backup/1) so restore
            // can rebuild repos/protection/pins even when the DB
            // rows are gone. Empty repos carry them too.
            let protection: Vec<Value> = protections(e, &repo.id).iter().map(|r| json!({
                "pattern": r.pattern, "allowDirectPush": r.allow_direct_push,
                "allowForce": r.allow_force, "allowDelete": r.allow_delete,
            })).collect();
            let mut pins = Vec::new();
            if let Ok(mut stmt) = e.conn.prepare(
                "SELECT consumer_kind,consumer_id,pinned_commit,source_version,state FROM git_consumer_pins WHERE repo_id=?1") {
                if let Ok(rows) = stmt.query_map(params![repo.id], |r| {
                    Ok(json!({"consumerKind": r.get::<_, String>(0)?, "consumerId": r.get::<_, String>(1)?,
                        "pinnedCommit": r.get::<_, String>(2)?, "sourceVersion": r.get::<_, Option<String>>(3)?,
                        "state": r.get::<_, String>(4)?}))
                }) {
                    pins = rows.flatten().collect();
                }
            }
            let meta = json!({
                "displayName": repo.display_name, "description": repo.description,
                "ownerKind": repo.owner_kind, "ownerRef": repo.owner_ref,
                "createdBy": repo.created_by, "createdAt": repo.created_at,
                "archivedAt": repo.archived_at,
            });
            if refs.is_empty() {
                let mut entry = json!({
                    "repoId": repo.id, "slug": repo.slug, "state": repo.state,
                    "defaultBranch": repo.default_branch,
                    "bundle": Value::Null, "empty": true, "refs": ref_map,
                    "protection": protection, "consumerPins": pins,
                });
                if let (Some(o), Some(m)) = (entry.as_object_mut(), meta.as_object()) {
                    for (k, v) in m { o.insert(k.clone(), v.clone()); }
                }
                manifest_repos.push(entry);
                continue;
            }
            // fsck before bundling; a corrupt repo fails the backup.
            let (fsck_ok, _) = b.run(Some(&repo_path), &["fsck", "--full"], None, &[], 300, 1024 * 1024)?;
            if !fsck_ok {
                return Err(ApiError::validation(format!("fsck failed for repository {}", repo.slug)));
            }
            let bundle_name = format!("{}.bundle", repo.id);
            let bundle_path = set_dir.join(&bundle_name);
            let bundle_str = bundle_path.to_string_lossy().to_string();
            let (ok, _) = b.run(Some(&repo_path), &["bundle", "create", &bundle_str, "--all"], None, &[], 300, 1024 * 1024)?;
            if !ok {
                return Err(ApiError::unknown(format!("bundle create failed for {}", repo.slug)));
            }
            let (verify_ok, _) = b.run(Some(&repo_path), &["bundle", "verify", &bundle_str], None, &[], 300, 1024 * 1024)?;
            if !verify_ok {
                return Err(ApiError::validation(format!("bundle verify failed for {}", repo.slug)));
            }
            let sha = sha256_file(&bundle_path)?;
            let size = std::fs::metadata(&bundle_path).map(|m| m.len() as i64).unwrap_or(0);
            let mut entry = json!({
                "repoId": repo.id, "slug": repo.slug, "state": repo.state,
                "defaultBranch": repo.default_branch, "bundle": bundle_name,
                "bundleSha256": sha, "sizeBytes": size, "refs": ref_map,
                "protection": protection, "consumerPins": pins,
            });
            if let (Some(o), Some(m)) = (entry.as_object_mut(), meta.as_object()) {
                for (k, v) in m { o.insert(k.clone(), v.clone()); }
            }
            manifest_repos.push(entry);
        }
        let _ = e.conn.execute(
            "UPDATE git_backup_journal SET state='bundled',updated_at=?1 WHERE id=?2",
            params![now_str(), journal_id]);
        let manifest = json!({
            "format": "molecule-git-backup/1", "journalId": journal_id,
            "createdAt": now, "schemaVersion": e.schema_version,
            "repos": manifest_repos,
        });
        let manifest_text = serde_json::to_string_pretty(&manifest).unwrap_or_default();
        let manifest_path = set_dir.join("manifest.json");
        std::fs::write(&manifest_path, &manifest_text).map_err(ApiError::from)?;
        let manifest_sha = sha256_bytes(manifest_text.as_bytes());
        let _ = e.conn.execute(
            "UPDATE git_backup_journal SET state='manifest_written',manifest_path=?1,manifest_sha256=?2,updated_at=?3 WHERE id=?4",
            params![manifest_path.to_string_lossy(), manifest_sha, now_str(), journal_id]);
        // Verify: re-hash manifest + every bundle against manifest.
        if sha256_file(&manifest_path)? != manifest_sha {
            return Err(ApiError::validation("manifest hash mismatch after write"));
        }
        for r in manifest["repos"].as_array().cloned().unwrap_or_default() {
            if let (Some(bundle), Some(expect)) = (r["bundle"].as_str(), r["bundleSha256"].as_str()) {
                if sha256_file(&set_dir.join(bundle))? != expect {
                    return Err(ApiError::validation("bundle hash mismatch after write"));
                }
            }
        }
        let _ = e.conn.execute(
            "UPDATE git_backup_journal SET state='verified',updated_at=?1 WHERE id=?2",
            params![now_str(), journal_id]);
        Ok(manifest)
    })();
    match outcome {
        Ok(manifest) => {
            let _ = e.conn.execute(
                "UPDATE git_backup_journal SET state='completed',updated_at=?1 WHERE id=?2",
                params![now_str(), journal_id]);
            let _ = e.audit(&ctx.username, "git.backup.create", &journal_id, "success",
                &format!("{} repo(s)", repos.len()));
            Ok(json!({
                "journalId": journal_id, "state": "completed",
                "manifestSha256": sha256_bytes(serde_json::to_string_pretty(&manifest).unwrap_or_default().as_bytes()),
                "repos": manifest["repos"],
            }))
        }
        Err(err) => {
            let _ = e.conn.execute(
                "UPDATE git_backup_journal SET state='failed',detail=?1,updated_at=?2 WHERE id=?3",
                params![err.message, now_str(), journal_id]);
            Err(err)
        }
    }
}

fn backup_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "git.backup.list", Some(PERM_ADMIN))?;
    let limit = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50).clamp(1, 200);
    let mut stmt = e.conn.prepare(
        "SELECT id,kind,state,manifest_sha256,detail,created_at,updated_at FROM git_backup_journal ORDER BY created_at DESC LIMIT ?1",
    ).map_err(ApiError::from)?;
    let rows = stmt.query_map(params![limit], |r| {
        Ok(json!({"id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?,
            "state": r.get::<_, String>(2)?, "manifestSha256": r.get::<_, Option<String>>(3)?,
            "detail": r.get::<_, Option<String>>(4)?, "createdAt": r.get::<_, String>(5)?,
            "updatedAt": r.get::<_, String>(6)?,
            "restorable": r.get::<_, String>(1)? == "backup" && r.get::<_, String>(2)? == "completed"}))
    }).map_err(ApiError::from)?;
    let mut items = Vec::new();
    for r in rows {
        items.push(r.map_err(ApiError::from)?);
    }
    Ok(json!({"items": items}))
}

// ---------------------------------------------------------------------------
// S4: restore / gc / quarantine purge / diverged events (plan §10, §13 S4)
// ---------------------------------------------------------------------------

/// Emit `git.consumer.diverged` once per mirrored->diverged
/// transition (dedup: `diverged_notified_head`, migration v41).
/// A pin whose head returns to the pinned commit transitions back
/// to mirrored and the dedup marker clears, so a later divergence
/// emits again. Degraded pins are left alone (their own event).
/// Returns how many diverged events were emitted.
fn detect_diverged(e: &Engine, ctx: &SessionCtx, b: &Broker, repo: &Repo) -> usize {
    let Some(head) = head_sha(b, repo) else { return 0 };
    let mut stmt = match e.conn.prepare(
        "SELECT consumer_kind,consumer_id,pinned_commit,state,diverged_notified_head \
         FROM git_consumer_pins WHERE repo_id=?1",
    ) {
        Ok(s) => s,
        Err(_) => return 0,
    };
    let pins: Vec<(String, String, String, String, Option<String>)> = stmt
        .query_map(params![repo.id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default();
    drop(stmt);
    let mut emitted = 0;
    for (kind, cid, pinned, stored, notified) in pins {
        if stored == "degraded" || pinned.is_empty() {
            continue;
        }
        if head == pinned {
            if stored != "mirrored" || notified.is_some() {
                let _ = e.conn.execute(
                    "UPDATE git_consumer_pins SET state='mirrored',diverged_notified_head=NULL,updated_at=?1 WHERE consumer_kind=?2 AND consumer_id=?3",
                    params![now_str(), kind, cid]);
            }
        } else if notified.as_deref() != Some(head.as_str()) {
            let _ = e.conn.execute(
                "UPDATE git_consumer_pins SET state='diverged',diverged_notified_head=?1,updated_at=?2 WHERE consumer_kind=?3 AND consumer_id=?4",
                params![head, now_str(), kind, cid]);
            emit(e, ctx, "git.consumer.diverged", repo, json!({
                "consumerKind": kind, "consumerId": cid,
                "pinnedCommit": pinned, "headSha": head,
            }));
            emitted += 1;
        }
    }
    emitted
}

fn journal_update(e: &Engine, id: &str, state: &str, detail: Option<&str>) {
    let _ = e.conn.execute(
        "UPDATE git_backup_journal SET state=?1,detail=COALESCE(?2,detail),updated_at=?3 WHERE id=?4",
        params![state, detail, now_str(), id]);
}

/// Ref map of a bare repo dir (for-each-ref), sorted by ref name.
fn ref_map_of(b: &Broker, path: &Path) -> Vec<(String, String)> {
    let mut refs = Vec::new();
    if let Some(txt) = b.try_text(path, &["for-each-ref", "--format=%(refname) %(objectname)"]) {
        for line in txt.lines() {
            if let Some((name, sha)) = line.split_once(' ') {
                refs.push((name.to_string(), sha.to_string()));
            }
        }
    }
    refs.sort();
    refs
}

/// `git.backup.restore` (Admin, typed confirm `RESTORE`): staged
/// restore from a completed backup journal/manifest. Manifest sha
/// vs journal, schema pairing, per-bundle sha256, `bundle verify`,
/// `clone --mirror` into staging under the git root, full fsck and
/// ref-map equality are all verified BEFORE any swap. A mismatched
/// pair (manifest hash / journal / schema) is refused unless
/// `force:true` with the typed confirm, audited as forced; bundle /
/// fsck / ref-map mismatches are integrity failures and are never
/// forced — that repo is reported failed and the rest still restore
/// (partial is explicit, per-repo outcomes in the journal detail).
/// Existing live dirs are moved to quarantine-repos (never deleted,
/// never adopted); orphan dirs under repos/ with no DB row and not
/// in the manifest are quarantined too.
fn backup_restore(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "git.backup.restore", Some(PERM_ADMIN))?;
    if e.maintenance_mode.load(Ordering::SeqCst) {
        return Err(ApiError::maintenance_mode("git writes refused during maintenance/update"));
    }
    let confirm = s(p, "confirm").or_else(|| s(p, "typedConfirm")).unwrap_or_default();
    if confirm != "RESTORE" {
        return Err(ApiError::validation("typed confirmation must be RESTORE"));
    }
    let force = p.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
    let backup_id = s(p, "journalId").or_else(|| s(p, "backupId")).or_else(|| s(p, "id"))
        .filter(|x| valid_uuid(x))
        .ok_or_else(|| ApiError::validation("journalId (backup journal id) required"))?;
    let b = broker()?;
    let set_dir = b.root.join("bundles").join(&backup_id);
    let manifest_path = set_dir.join("manifest.json");
    let manifest_text = std::fs::read_to_string(&manifest_path)
        .map_err(|_| ApiError::validation("backup manifest not found for that journalId"))?;
    let manifest: Value = serde_json::from_str(&manifest_text)
        .map_err(|_| ApiError::validation("backup manifest is not valid JSON"))?;
    if manifest["format"].as_str() != Some("molecule-git-backup/1") {
        return Err(ApiError::validation("backup manifest format not recognised"));
    }
    // Pairing checks (mismatched pair -> refuse unless force+audit).
    let mut pair_problems: Vec<String> = Vec::new();
    let journal: Option<(String, String, Option<String>)> = e.conn.query_row(
        "SELECT kind,state,manifest_sha256 FROM git_backup_journal WHERE id=?1",
        params![backup_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional().map_err(ApiError::from)?;
    match &journal {
        None => pair_problems.push("no backup journal row for this set (unpaired bundle set)".into()),
        Some((kind, state, sha)) => {
            if kind != "backup" || state != "completed" {
                pair_problems.push(format!("journal is {kind}/{state}, not a completed backup"));
            }
            if sha.as_deref() != Some(sha256_bytes(manifest_text.as_bytes()).as_str()) {
                pair_problems.push("manifest sha256 does not match the journal record".into());
            }
        }
    }
    if manifest["journalId"].as_str() != Some(backup_id.as_str()) {
        pair_problems.push("manifest journalId does not match the selected backup".into());
    }
    let manifest_schema = manifest["schemaVersion"].as_i64().unwrap_or(-1);
    if manifest_schema != e.schema_version as i64 {
        pair_problems.push(format!(
            "manifest schemaVersion {manifest_schema} != current schema {}", e.schema_version));
    }
    if !pair_problems.is_empty() && !force {
        return Err(ApiError::conflict(format!(
            "restore refused: mismatched backup pair ({}); pass force:true with the typed RESTORE confirm to override (audited)",
            pair_problems.join("; "))));
    }
    let restore_id = crypto::new_uuid();
    let now = now_str();
    e.conn.execute(
        "INSERT INTO git_backup_journal(id,kind,state,manifest_path,manifest_sha256,created_at,updated_at) VALUES (?1,'restore','started',?2,?3,?4,?4)",
        params![restore_id, manifest_path.to_string_lossy(),
                sha256_bytes(manifest_text.as_bytes()), now],
    ).map_err(ApiError::from)?;
    if force && !pair_problems.is_empty() {
        let _ = e.audit(&ctx.username, "git.backup.restore", &backup_id, "success",
            &format!("FORCED restore of mismatched pair: {}", pair_problems.join("; ")));
    }
    let manifest_repos = manifest["repos"].as_array().cloned().unwrap_or_default();
    let staging_root = b.root.join("tmp").join(format!("restore-{restore_id}"));
    let _ = std::fs::create_dir_all(&staging_root);
    // Phase 1: stage + verify every repo; nothing is swapped yet.
    struct Staged { entry: Value, staging: PathBuf }
    let mut staged: Vec<Staged> = Vec::new();
    let mut outcomes: Vec<Value> = Vec::new();
    for entry in &manifest_repos {
        let slug = entry["slug"].as_str().unwrap_or_default().to_string();
        let repo_id = entry["repoId"].as_str().unwrap_or_default().to_string();
        let fail = |outcomes: &mut Vec<Value>, reason: &str| {
            outcomes.push(json!({"repoId": repo_id, "slug": slug,
                "outcome": "failed", "reason": reason}));
        };
        if !valid_uuid(&repo_id) || !valid_slug(&slug) {
            fail(&mut outcomes, "manifest repo id/slug invalid");
            continue;
        }
        // Slug owned by a different repo id: refuse that repo.
        let slug_owner: Option<String> = e.conn.query_row(
            "SELECT id FROM git_repos WHERE slug=?1", params![slug], |r| r.get(0),
        ).optional().map_err(ApiError::from)?;
        if slug_owner.as_deref().is_some_and(|o| o != repo_id) {
            fail(&mut outcomes, "slug is owned by a different repository id");
            continue;
        }
        let staging = staging_root.join(format!("{repo_id}.git"));
        let empty = entry["empty"].as_bool().unwrap_or(false)
            || entry["bundle"].is_null();
        let stage_result = (|| -> Result<(), String> {
            if empty {
                let branch = entry["defaultBranch"].as_str().unwrap_or("main");
                hardened_init(&b, &staging, branch).map_err(|x| x.message)?;
            } else {
                let bundle_name = entry["bundle"].as_str()
                    .ok_or("manifest bundle name missing")?;
                // Bundle name is a plain file name, never a path.
                if bundle_name.contains('/') || bundle_name.contains('\\')
                    || bundle_name != format!("{repo_id}.bundle") {
                    return Err("manifest bundle name invalid".into());
                }
                let bundle_path = set_dir.join(bundle_name);
                let expect = entry["bundleSha256"].as_str()
                    .ok_or("manifest bundleSha256 missing")?;
                let actual = sha256_file(&bundle_path)
                    .map_err(|_| "bundle file missing/unreadable".to_string())?;
                if actual != expect {
                    return Err("bundle sha256 mismatch (integrity failure, never forced)".into());
                }
                let bundle_str = bundle_path.to_string_lossy().to_string();
                // bundle verify needs a repo context; use a scratch
                // init so a wiped live repo is not required.
                let scratch = staging_root.join(format!("{repo_id}.verify.git"));
                hardened_init(&b, &scratch, "main").map_err(|x| x.message)?;
                let (vok, _) = b.run(Some(&scratch),
                    &["bundle", "verify", &bundle_str], None, &[], 300, 1024 * 1024)
                    .map_err(|x| x.message)?;
                let _ = std::fs::remove_dir_all(&scratch);
                if !vok {
                    return Err("git bundle verify failed".into());
                }
                let staging_str = staging.to_string_lossy().to_string();
                // Broker runs protocol.allow=never; cloning our own
                // verified bundle file needs the file transport for
                // this one operation (unset again when hardening).
                let (cok, _) = b.run(None,
                    &["clone", "--mirror", "--config=protocol.file.allow=always",
                      "--", &bundle_str, &staging_str],
                    None, &[], 300, 1024 * 1024).map_err(|x| x.message)?;
                if !cok {
                    return Err("clone --mirror from bundle failed".into());
                }
                // Harden the restored repo like a fresh create
                // (clone --mirror writes its own config/remotes).
                let _ = b.run(Some(&staging), &["remote", "remove", "origin"],
                    None, &[], 30, 65536);
                let _ = b.run(Some(&staging),
                    &["config", "--unset", "protocol.file.allow"],
                    None, &[], 30, 65536);
                for (k, v) in [
                    ("transfer.fsckObjects", "true"), ("fetch.fsckObjects", "true"),
                    ("receive.fsckObjects", "true"), ("core.logAllRefUpdates", "true"),
                    ("protocol.allow", "never"), ("uploadpack.allowAnySHA1InWant", "false"),
                    ("receive.advertisePushOptions", "false"), ("gc.auto", "6700"),
                ] {
                    let _ = b.run(Some(&staging), &["config", k, v], None, &[], 30, 65536);
                }
                let hooks = staging.join("hooks");
                if let Ok(rd) = std::fs::read_dir(&hooks) {
                    for h in rd.flatten() { let _ = std::fs::remove_file(h.path()); }
                }
                let branch = entry["defaultBranch"].as_str().unwrap_or("main");
                let _ = b.run(Some(&staging),
                    &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
                    None, &[], 30, 65536);
            }
            let (fsck_ok, _) = b.run(Some(&staging), &["fsck", "--full"],
                None, &[], 300, 1024 * 1024).map_err(|x| x.message)?;
            if !fsck_ok {
                return Err("git fsck failed on staged restore".into());
            }
            // Ref-map equality with the manifest.
            let want: Vec<(String, String)> = entry["refs"].as_object()
                .map(|m| m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect())
                .unwrap_or_default();
            let mut want_sorted = want.clone();
            want_sorted.sort();
            if ref_map_of(&b, &staging) != want_sorted {
                return Err("staged ref map does not match manifest (integrity failure, never forced)".into());
            }
            Ok(())
        })();
        match stage_result {
            Ok(()) => staged.push(Staged { entry: entry.clone(), staging }),
            Err(reason) => {
                let _ = std::fs::remove_dir_all(&staging);
                fail(&mut outcomes, &reason);
            }
        }
    }
    journal_update(e, &restore_id, "verified", None);
    // Orphan dirs under repos/: no DB row, not in this manifest ->
    // quarantine, never adopt. (Manifest repos are swapped below.)
    let manifest_ids: std::collections::HashSet<String> = manifest_repos.iter()
        .filter_map(|r| r["repoId"].as_str().map(|s| s.to_string())).collect();
    let mut quarantined_orphans: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(b.root.join("repos")) {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            let Some(id) = name.strip_suffix(".git") else { continue };
            if manifest_ids.contains(id) { continue; }
            let known: bool = valid_uuid(id) && e.conn.query_row(
                "SELECT COUNT(*) FROM git_repos WHERE id=?1", params![id],
                |r| r.get::<_, i64>(0)).unwrap_or(0) > 0;
            if !known {
                let dst = b.root.join("quarantine-repos")
                    .join(format!("orphan-{name}"));
                if !dst.exists() && std::fs::rename(ent.path(), &dst).is_ok() {
                    quarantined_orphans.push(name);
                }
            }
        }
    }
    // Phase 2: swap verified staging into place + restore DB rows.
    for st in staged {
        let entry = &st.entry;
        let repo_id = entry["repoId"].as_str().unwrap_or_default().to_string();
        let slug = entry["slug"].as_str().unwrap_or_default().to_string();
        let swap = (|| -> Result<Value, String> {
            let _lock = acquire_lock(&b, &repo_id, &restore_id)
                .map_err(|x| x.message)?;
            let dest = b.repo_path(&repo_id).map_err(|x| x.message)?;
            let mut preserved: Option<String> = None;
            if dest.exists() {
                let qname = format!("{repo_id}.git.pre-restore-{}", &restore_id[..8]);
                let qdst = b.root.join("quarantine-repos").join(&qname);
                std::fs::rename(&dest, &qdst)
                    .map_err(|_| "could not quarantine existing repo dir".to_string())?;
                preserved = Some(qname);
            }
            if let Err(err) = std::fs::rename(&st.staging, &dest) {
                // Roll the preserved dir back; never leave a hole.
                if let Some(qname) = &preserved {
                    let _ = std::fs::rename(
                        b.root.join("quarantine-repos").join(qname), &dest);
                }
                return Err(format!("swap into place failed: {err}"));
            }
            let _ = std::fs::set_permissions(&dest,
                std::fs::Permissions::from_mode(0o700));
            // DB rows from the manifest (additive fields; old
            // manifests without them restore with honest defaults).
            let state = entry["state"].as_str()
                .filter(|s| matches!(*s, "active" | "archived"))
                .unwrap_or("active");
            let display = entry["displayName"].as_str().unwrap_or(&slug);
            let description = entry["description"].as_str();
            let branch = entry["defaultBranch"].as_str().unwrap_or("main");
            let owner_kind = entry["ownerKind"].as_str()
                .filter(|s| matches!(*s, "user" | "system")).unwrap_or("user");
            let owner_ref = entry["ownerRef"].as_str();
            let created_by = entry["createdBy"].as_str();
            let created_at = entry["createdAt"].as_str().unwrap_or(&now);
            let archived_at = entry["archivedAt"].as_str();
            let size = dir_size(&dest);
            e.conn.execute(
                "INSERT INTO git_repos(id,slug,display_name,description,default_branch,state,owner_kind,owner_ref,size_bytes,created_by,created_at,updated_at,archived_at,quarantined_at) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,NULL) \
                 ON CONFLICT(id) DO UPDATE SET slug=?2,display_name=?3,description=?4,default_branch=?5,state=?6,owner_kind=?7,owner_ref=?8,size_bytes=?9,updated_at=?12,archived_at=?13,quarantined_at=NULL",
                params![repo_id, slug, display, description, branch, state,
                        owner_kind, owner_ref, size, created_by, created_at,
                        now, archived_at],
            ).map_err(|x| x.to_string())?;
            // Protection + pins replace wholesale from the manifest.
            let _ = e.conn.execute(
                "DELETE FROM git_protected_branches WHERE repo_id=?1", params![repo_id]);
            if let Some(rows) = entry["protection"].as_array() {
                for r in rows {
                    if let Some(pattern) = r["pattern"].as_str() {
                        let _ = e.conn.execute(
                            "INSERT OR IGNORE INTO git_protected_branches(repo_id,pattern,allow_direct_push,allow_force,allow_delete) VALUES (?1,?2,?3,?4,?5)",
                            params![repo_id, pattern,
                                r["allowDirectPush"].as_str().unwrap_or("admin"),
                                r["allowForce"].as_bool().unwrap_or(false) as i64,
                                r["allowDelete"].as_bool().unwrap_or(false) as i64]);
                    }
                }
            }
            if protections(e, &repo_id).is_empty() {
                let _ = e.conn.execute(
                    "INSERT OR IGNORE INTO git_protected_branches(repo_id,pattern,allow_direct_push,allow_force,allow_delete) VALUES (?1,?2,'admin',0,0)",
                    params![repo_id, branch]);
            }
            if let Some(pins) = entry["consumerPins"].as_array() {
                for pin in pins {
                    if let (Some(kind), Some(cid), Some(commit)) = (
                        pin["consumerKind"].as_str(), pin["consumerId"].as_str(),
                        pin["pinnedCommit"].as_str()) {
                        let pstate = pin["state"].as_str()
                            .filter(|s| matches!(*s, "mirrored" | "diverged" | "degraded"))
                            .unwrap_or("mirrored");
                        let _ = e.conn.execute(
                            "INSERT INTO git_consumer_pins(consumer_kind,consumer_id,repo_id,pinned_commit,source_version,state,diverged_notified_head,updated_at) VALUES (?1,?2,?3,?4,?5,?6,NULL,?7) \
                             ON CONFLICT(consumer_kind,consumer_id) DO UPDATE SET repo_id=?3,pinned_commit=?4,source_version=?5,state=?6,diverged_notified_head=NULL,updated_at=?7",
                            params![kind, cid, repo_id, commit,
                                    pin["sourceVersion"].as_str(), pstate, now]);
                    }
                }
            }
            if let Ok(repo) = find_repo(e, &repo_id) {
                refresh_refs_cache(e, &b, &repo);
                emit(e, &ctx, "git.backup.restored", &repo,
                    json!({"backupJournalId": backup_id, "restoreJournalId": restore_id}));
            }
            Ok(json!({"repoId": repo_id, "slug": slug, "outcome": "restored",
                "state": state, "sizeBytes": size,
                "preservedPreviousAs": preserved}))
        })();
        match swap {
            Ok(v) => outcomes.push(v),
            Err(reason) => outcomes.push(json!({
                "repoId": repo_id, "slug": slug,
                "outcome": "failed", "reason": reason})),
        }
    }
    let _ = std::fs::remove_dir_all(&staging_root);
    let restored = outcomes.iter().filter(|o| o["outcome"] == "restored").count();
    let failed = outcomes.len() - restored;
    let final_state = if failed == 0 { "completed" } else { "failed" };
    let detail = json!({"backupJournalId": backup_id, "forced": force && !pair_problems.is_empty(),
        "pairProblems": pair_problems, "outcomes": outcomes,
        "quarantinedOrphans": quarantined_orphans}).to_string();
    journal_update(e, &restore_id, final_state, Some(&detail));
    let _ = e.audit(&ctx.username, "git.backup.restore", &backup_id,
        if failed == 0 { "success" } else { "denied" },
        &format!("restore {restore_id}: {restored} restored, {failed} failed{}",
            if force && !pair_problems.is_empty() { " (forced mismatched pair)" } else { "" }));
    Ok(json!({
        "journalId": restore_id, "restoreJournalId": restore_id,
        "backupJournalId": backup_id,
        "state": if failed == 0 { "completed" } else { "partial" },
        "journalState": final_state,
        "forced": force && !pair_problems.is_empty(),
        "restored": restored, "failed": failed,
        "outcomes": outcomes, "quarantinedOrphans": quarantined_orphans,
    }))
}

/// `git.gc` (Admin): `git gc` per repo under the writer lock,
/// sizes before/after. `auto:true` runs `gc --auto` (the tick
/// form; never `--prune=now`). One repo via slug/repoId, else all
/// non-quarantined. Busy/missing repos are reported, not hidden.
fn git_gc(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "git.gc", Some(PERM_ADMIN))?;
    if e.maintenance_mode.load(Ordering::SeqCst) {
        return Err(ApiError::maintenance_mode("git writes refused during maintenance/update"));
    }
    let b = broker()?;
    let auto = p.get("auto").and_then(|v| v.as_bool()).unwrap_or(false);
    let repos: Vec<Repo> = match s(p, "repoId").or_else(|| s(p, "slug")).or_else(|| s(p, "repo")) {
        Some(ident) => vec![find_repo(e, &ident)?],
        None => {
            let mut stmt = e.conn.prepare(&format!(
                "SELECT {REPO_COLS} FROM git_repos WHERE state != 'quarantined' ORDER BY slug"))
                .map_err(ApiError::from)?;
            let rows = stmt.query_map([], repo_from_row).map_err(ApiError::from)?;
            rows.flatten().collect()
        }
    };
    let mut items = Vec::new();
    for repo in &repos {
        if repo.state == "quarantined" {
            items.push(json!({"repoId": repo.id, "slug": repo.slug,
                "outcome": "skipped", "reason": "quarantined"}));
            continue;
        }
        let path = b.repo_path(&repo.id)?;
        if !path.exists() {
            items.push(json!({"repoId": repo.id, "slug": repo.slug,
                "outcome": "skipped", "reason": "repository directory missing (unavailable, not empty)"}));
            continue;
        }
        let _lock = match acquire_lock(&b, &repo.id, "git.gc") {
            Ok(l) => l,
            Err(_) => {
                items.push(json!({"repoId": repo.id, "slug": repo.slug,
                    "outcome": "skipped", "reason": "repository busy (push/backup in progress)"}));
                continue;
            }
        };
        let before = dir_size(&path);
        let args: Vec<&str> = if auto { vec!["gc", "--auto", "--quiet"] }
            else { vec!["gc", "--quiet"] };
        let (ok, _) = b.run(Some(&path), &args, None, &[], 300, 1024 * 1024)?;
        let after = dir_size(&path);
        if ok {
            let _ = e.conn.execute(
                "UPDATE git_repos SET size_bytes=?1,updated_at=?2 WHERE id=?3",
                params![after, now_str(), repo.id]);
        }
        items.push(json!({"repoId": repo.id, "slug": repo.slug,
            "outcome": if ok { "completed" } else { "failed" },
            "auto": auto, "sizeBeforeBytes": before, "sizeAfterBytes": after,
            "reclaimedBytes": before - after}));
    }
    let _ = e.audit(&ctx.username, "git.gc", "git", "success",
        &format!("gc{} {} repo(s)", if auto { " --auto" } else { "" }, items.len()));
    Ok(json!({"items": items, "auto": auto}))
}

/// Opportunistic gc tick: one repo per call, `gc --auto` under the
/// writer lock, skipped silently when busy/unavailable. Driven
/// from `git.reconcile` (the Admin sweep entry point; there is no
/// periodic engine tick to hook — see docs 09-git S4).
pub fn gc_auto_tick(e: &Engine) -> Value {
    let Ok(b) = broker() else { return json!({"outcome": "unavailable"}) };
    let repo: Option<Repo> = e.conn.query_row(
        &format!("SELECT {REPO_COLS} FROM git_repos WHERE state != 'quarantined' ORDER BY updated_at ASC LIMIT 1"),
        [], repo_from_row).optional().ok().flatten();
    let Some(repo) = repo else { return json!({"outcome": "no-repos"}) };
    let Ok(path) = b.repo_path(&repo.id) else { return json!({"outcome": "unavailable"}) };
    if !path.exists() {
        return json!({"outcome": "skipped", "slug": repo.slug, "reason": "directory missing"});
    }
    let Ok(_lock) = acquire_lock(&b, &repo.id, "git.gc.tick") else {
        return json!({"outcome": "skipped", "slug": repo.slug, "reason": "busy"});
    };
    let before = dir_size(&path);
    let ok = b.run(Some(&path), &["gc", "--auto", "--quiet"], None, &[], 300, 65536)
        .map(|(ok, _)| ok).unwrap_or(false);
    let after = dir_size(&path);
    if ok {
        let _ = e.conn.execute(
            "UPDATE git_repos SET size_bytes=?1 WHERE id=?2", params![after, repo.id]);
    }
    json!({"outcome": if ok { "completed" } else { "failed" }, "slug": repo.slug,
        "auto": true, "sizeBeforeBytes": before, "sizeAfterBytes": after})
}

fn dir_age_days(path: &Path) -> Option<f64> {
    let m = std::fs::metadata(path).ok()?;
    let modified = m.modified().ok()?;
    let age = std::time::SystemTime::now().duration_since(modified).ok()?;
    Some(age.as_secs_f64() / 86400.0)
}

fn quarantine_items(e: &Engine, b: &Broker) -> Vec<Value> {
    let mut items = Vec::new();
    let mut known_ids = std::collections::HashSet::new();
    if let Ok(mut stmt) = e.conn.prepare(&format!(
        "SELECT {REPO_COLS} FROM git_repos WHERE state='quarantined' ORDER BY slug")) {
        if let Ok(rows) = stmt.query_map([], repo_from_row) {
            for repo in rows.flatten() {
                known_ids.insert(repo.id.clone());
                let path = b.quarantine_path(&repo.id);
                items.push(json!({
                    "kind": "repo", "repoId": repo.id, "slug": repo.slug,
                    "displayName": repo.display_name, "state": repo.state,
                    "quarantinedAt": repo.quarantined_at,
                    "ageDays": dir_age_days(&path),
                    "sizeBytes": if path.exists() { dir_size(&path) } else { 0 },
                    "dirPresent": path.exists(),
                }));
            }
        }
    }
    // Orphan / preserved dirs in quarantine-repos (no DB row).
    if let Ok(rd) = std::fs::read_dir(b.root.join("quarantine-repos")) {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            let id = name.strip_suffix(".git").unwrap_or(&name);
            if known_ids.contains(id) { continue; }
            items.push(json!({
                "kind": "orphan", "name": name,
                "ageDays": dir_age_days(&ent.path()),
                "sizeBytes": dir_size(&ent.path()),
            }));
        }
    }
    // Stale receive-quarantine dirs (push object quarantine).
    if let Ok(rd) = std::fs::read_dir(b.root.join("receive-quarantine")) {
        for ent in rd.flatten() {
            items.push(json!({
                "kind": "receive", "name": ent.file_name().to_string_lossy(),
                "ageDays": dir_age_days(&ent.path()),
                "sizeBytes": dir_size(&ent.path()),
            }));
        }
    }
    items
}

/// `git.quarantine.list` (Admin): quarantined repos + orphan dirs
/// + receive-quarantine dirs, with ages and sizes.
fn quarantine_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    e.require_session(p, "git.quarantine.list", Some(PERM_ADMIN))?;
    let b = broker()?;
    let items = quarantine_items(e, &b);
    Ok(json!({"items": items, "total": items.len()}))
}

/// `git.quarantine.purge` (Admin, typed confirm `PURGE`): deletes
/// quarantined repos older than `olderThanDays` (default 30; 0 =
/// all), or one selected repo (repoId/slug, any age), plus orphan
/// quarantine dirs and receive-quarantine dirs older than the same
/// cutoff. Purging a repo deletes its DB row/protection/pins/
/// refs-cache. Active/archived repos are never purged.
fn quarantine_purge(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "git.quarantine.purge", Some(PERM_ADMIN))?;
    if e.maintenance_mode.load(Ordering::SeqCst) {
        return Err(ApiError::maintenance_mode("git writes refused during maintenance/update"));
    }
    let confirm = s(p, "confirm").or_else(|| s(p, "typedConfirm")).unwrap_or_default();
    if confirm != "PURGE" {
        return Err(ApiError::validation("typed confirmation must be PURGE"));
    }
    let older_than = p.get("olderThanDays").and_then(|v| v.as_f64()).unwrap_or(30.0);
    if !(0.0..=36500.0).contains(&older_than) {
        return Err(ApiError::validation("olderThanDays must be 0..=36500"));
    }
    let b = broker()?;
    let selected = s(p, "repoId").or_else(|| s(p, "slug")).or_else(|| s(p, "repo"));
    let mut purged: Vec<Value> = Vec::new();
    let mut kept: Vec<Value> = Vec::new();
    // Quarantined repos (DB rows).
    let repos: Vec<Repo> = {
        let mut stmt = e.conn.prepare(&format!(
            "SELECT {REPO_COLS} FROM git_repos WHERE state='quarantined' ORDER BY slug"))
            .map_err(ApiError::from)?;
        let rows = stmt.query_map([], repo_from_row).map_err(ApiError::from)?;
        rows.flatten().collect()
    };
    if let Some(ident) = &selected {
        let repo = find_repo(e, ident)?;
        if repo.state != "quarantined" {
            return Err(ApiError::conflict(
                "selected repository is not quarantined; delete it first (quarantine), then purge"));
        }
    }
    for repo in &repos {
        let is_selected = selected.as_deref()
            .is_some_and(|i| i == repo.id || i == repo.slug);
        let path = b.quarantine_path(&repo.id);
        let age = repo.quarantined_at.as_deref()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map(|t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc))
                .num_seconds() as f64 / 86400.0)
            .or_else(|| dir_age_days(&path));
        let due = is_selected
            || age.is_some_and(|a| a >= older_than);
        if !due {
            kept.push(json!({"kind": "repo", "slug": repo.slug, "ageDays": age}));
            continue;
        }
        let _lock = acquire_lock(&b, &repo.id, "git.quarantine.purge")?;
        let size = if path.exists() { dir_size(&path) } else { 0 };
        if path.exists() {
            std::fs::remove_dir_all(&path).map_err(ApiError::from)?;
        }
        let _ = e.conn.execute("DELETE FROM git_consumer_pins WHERE repo_id=?1", params![repo.id]);
        let _ = e.conn.execute("DELETE FROM git_protected_branches WHERE repo_id=?1", params![repo.id]);
        let _ = e.conn.execute("DELETE FROM git_refs_cache WHERE repo_id=?1", params![repo.id]);
        e.conn.execute("DELETE FROM git_repos WHERE id=?1", params![repo.id])
            .map_err(ApiError::from)?;
        emit(e, &ctx, "git.quarantine.purged", repo, json!({"sizeBytes": size}));
        purged.push(json!({"kind": "repo", "repoId": repo.id,
            "slug": repo.slug, "sizeBytes": size}));
    }
    // Orphan quarantine dirs + receive-quarantine stale dirs.
    if selected.is_none() {
        for (kind, sub) in [("orphan", "quarantine-repos"), ("receive", "receive-quarantine")] {
            if let Ok(rd) = std::fs::read_dir(b.root.join(sub)) {
                for ent in rd.flatten() {
                    let name = ent.file_name().to_string_lossy().to_string();
                    if kind == "orphan" {
                        let id = name.strip_suffix(".git").unwrap_or(&name);
                        let known: bool = e.conn.query_row(
                            "SELECT COUNT(*) FROM git_repos WHERE id=?1 AND state='quarantined'",
                            params![id], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0;
                        if known { continue; } // handled above / kept
                    }
                    let age = dir_age_days(&ent.path());
                    if age.is_some_and(|a| a >= older_than) {
                        let size = dir_size(&ent.path());
                        if std::fs::remove_dir_all(&ent.path()).is_ok() {
                            purged.push(json!({"kind": kind, "name": name,
                                "sizeBytes": size}));
                        }
                    } else {
                        kept.push(json!({"kind": kind, "name": name, "ageDays": age}));
                    }
                }
            }
        }
    }
    let _ = e.audit(&ctx.username, "git.quarantine.purge", "git", "success",
        &format!("purged {} item(s), olderThanDays={older_than}{}",
            purged.len(),
            selected.as_deref().map(|s| format!(", selected={s}")).unwrap_or_default()));
    Ok(json!({"purged": purged, "kept": kept, "olderThanDays": older_than}))
}

// ---------------------------------------------------------------------------
// Search names-only projection (§9): slug/display/description/ref names.
// Never file contents, commit messages or diffs. Consumed by search.rs.
// ---------------------------------------------------------------------------

pub fn search_names(conn: &rusqlite::Connection, repo_id: &str) -> Option<(String, String, String, String, String)> {
    // (slug, display_name, description, state, ref-names-joined)
    let row: Option<(String, String, Option<String>, String)> = conn.query_row(
        "SELECT slug,display_name,description,state FROM git_repos WHERE id=?1 AND state != 'quarantined'",
        params![repo_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).optional().ok().flatten();
    let (slug, display, desc, state) = row?;
    let mut names = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT ref_name FROM git_refs_cache WHERE repo_id=?1 ORDER BY ref_name") {
        if let Ok(rows) = stmt.query_map(params![repo_id], |r| r.get::<_, String>(0)) {
            for n in rows.flatten() {
                names.push(n.trim_start_matches("refs/heads/").trim_start_matches("refs/tags/").to_string());
            }
        }
    }
    Some((slug, display, desc.unwrap_or_default(), state, names.join(" ")))
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "git.repo.list" => repo_list(e, p),
        "git.repo.get" => repo_get(e, p),
        "git.repo.create" => repo_create(e, p),
        "git.repo.update" => repo_update(e, p),
        "git.repo.archive" => repo_archive(e, p, true),
        "git.repo.unarchive" => repo_archive(e, p, false),
        "git.repo.delete" => repo_delete(e, p),
        "git.tree.list" => tree_list(e, p),
        "git.file.get" => file_get(e, p),
        "git.commit.list" => commit_list(e, p),
        "git.commit.get" => commit_get(e, p),
        "git.diff.get" => diff_get(e, p),
        "git.ref.list" => ref_list(e, p),
        "git.protection.list" => protection_list(e, p),
        "git.protection.set" => protection_set(e, p),
        "git.push_operations.list" => push_operations_list(e, p),
        "git.clone_info" => clone_info(e, p),
        "git.transport.begin" => transport_begin(e, p),
        "git.transport.write" => transport_write(e, p),
        "git.transport.finish" => transport_finish(e, p),
        "git.transport.read" => transport_read(e, p),
        "git.transport.abort" => transport_abort(e, p),
        "git.consumer.commit" => consumer_commit_rpc(e, p),
        "git.consumer.export" => consumer_export(e, p),
        "git.consumer.import_draft" => consumer_import_draft(e, p),
        "git.consumer.pins" => consumer_pins_list(e, p),
        "git.backup.create" => backup_create(e, p),
        "git.backup.list" => backup_list(e, p),
        "git.backup.restore" => backup_restore(e, p),
        "git.gc" => git_gc(e, p),
        "git.quarantine.list" => quarantine_list(e, p),
        "git.quarantine.purge" => quarantine_purge(e, p),
        "git.reconcile" => {
            e.require_session(p, method, Some(PERM_ADMIN))?;
            reconcile(e)
        }
        _ => Err(ApiError::validation("unknown git method")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn broker_rlimits_applied_to_child() {
        // Child reports its own limits: AS KiB, FSIZE 512-byte
        // blocks (bash ulimit -f), NOFILE, CPU seconds.
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("ulimit -v; ulimit -f; ulimit -n; ulimit -t");
        apply_broker_rlimits(&mut cmd, 60);
        let out = cmd.output().expect("spawn sh");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let vals: Vec<u64> = String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        assert_eq!(vals.len(), 4, "{vals:?}");
        assert_eq!(vals[0], BROKER_RLIMIT_AS_BYTES / 1024);
        assert_eq!(vals[1], BROKER_RLIMIT_FSIZE_BYTES / 512);
        assert_eq!(vals[2], BROKER_RLIMIT_NOFILE);
        assert_eq!(vals[3], 90); // timeout 60 + 30 grace
    }
    #[test]
    fn transport_job_runs_off_dispatch_thread() {
        // Fake git that sleeps: submit must return immediately
        // (pending), dispatch thread stays free, result arrives
        // on the receiver. This is the T2 enable gate proof that
        // a 300 s transport cannot block the RPC loop.
        let root = std::env::temp_dir().join(format!(
            "mol-git-worker-{}-{}",
            std::process::id(),
            crypto::new_uuid()
        ));
        let repo = root.join("repos").join("r.git");
        std::fs::create_dir_all(&repo).unwrap();
        let fake = root.join("fake-git");
        std::fs::write(&fake, "#!/bin/sh\nsleep 2\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let b = Broker {
            root: root.clone(),
            git: fake,
        };
        let started = Instant::now();
        let rx = submit_transport_job(
            &b,
            &repo,
            vec!["upload-pack".into(), "--stateless-rpc".into()],
            root.join("hooks"),
            None,
            root.join("out"),
            vec![],
            30,
        )
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(1), "submit blocked");
        assert!(matches!(
            rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        let result = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("worker replies");
        assert!(result.unwrap());
        assert!(started.elapsed() >= Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn slug_ref_path_validation() {
        assert!(valid_slug("workflows"));
        assert!(valid_slug("a1"));
        assert!(!valid_slug("a"));
        assert!(!valid_slug("-bad"));
        assert!(!valid_slug("Bad"));
        assert!(!valid_slug("a..b"));
        assert!(!valid_slug("x.git"));
        assert!(valid_ref_name("feature/x-1"));
        assert!(!valid_ref_name("../etc"));
        assert!(!valid_ref_name("a.lock"));
        assert!(!valid_ref_name("-x"));
        assert!(valid_path("a/b.txt"));
        assert!(!valid_path("../x"));
        assert!(!valid_path("/abs"));
        assert!(!valid_path("a\\b"));
        assert!(valid_full_sha("0123456789abcdef0123456789abcdef01234567"));
        assert!(!valid_full_sha("main"));
    }
    #[test]
    fn protection_operator_main_rejected() {
        let rules = vec![Protection { pattern: "main".into(), allow_direct_push: "admin".into(), allow_force: false, allow_delete: false }];
        assert!(check_protection(&rules, "main", ActorKind::Operator, false, false).is_err());
        assert!(check_protection(&rules, "main", ActorKind::Admin, false, false).is_ok());
        assert!(check_protection(&rules, "main", ActorKind::System, false, false).is_ok());
        assert!(check_protection(&rules, "feature/x", ActorKind::Operator, false, false).is_ok());
        assert!(check_protection(&rules, "main", ActorKind::Admin, true, false).is_err());
        assert!(check_protection(&rules, "main", ActorKind::Admin, false, true).is_err());
        let none = vec![Protection { pattern: "release/*".into(), allow_direct_push: "none".into(), allow_force: false, allow_delete: false }];
        assert!(check_protection(&none, "release/1.0", ActorKind::Admin, false, false).is_err());
        assert!(check_protection(&none, "release/1.0", ActorKind::System, false, false).is_ok());
    }
    #[test]
    fn quota_arithmetic() {
        assert!(!quota_exceeded(100, 100, 100, 300));
        assert!(quota_exceeded(100, 100, 101, 300));
        assert!(quota_exceeded(i64::MAX - 1, 10, 10, i64::MAX));
    }
    #[test]
    fn caps_defaults() {
        assert_eq!(CAP_REPO_BYTES, 1024 * 1024 * 1024);
        assert_eq!(CAP_TOTAL_BYTES, 10 * 1024 * 1024 * 1024);
        assert_eq!(CAP_BLOB_BYTES, 25 * 1024 * 1024);
        assert_eq!(CAP_PUSH_BYTES, 100 * 1024 * 1024);
        assert!(is_lfs_pointer(b"version https://git-lfs.github.com/spec/v1\noid sha256:x"));
    }
}

// ---------------------------------------------------------------------------
// Smart HTTP transport (#34 T2 / #78 S2). Reachable ONLY on the
// dedicated git socket channel (main.rs); browser RPC cannot call
// these methods, so token verification is never a public oracle.
// Web tier streams pack bytes as base64 frames (<=1 MiB) over the
// NDJSON bridge; broker re-validates posture, token scope, repo,
// quota, protection and secret policy itself. Flag + DB posture
// both default OFF; enabling and plaintext-ack are separate acts.
// ---------------------------------------------------------------------------

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const CAP_TRANSPORT_FRAME: usize = 1024 * 1024;
const CAP_UPLOAD_REQUEST: i64 = 10 * 1024 * 1024;
const MAX_TRANSPORT_SESSIONS: usize = 8;

struct TransportSession {
    repo_id: String,
    slug: String,
    service: String,
    username: String,
    token_id: String,
    actor: ActorKind,
    dir: PathBuf,
    bytes_written: i64,
    created: Instant,
    finished: bool,
    /// Running bounded-worker job (T2 enable gate): the long git
    /// child runs OFF the single-threaded dispatch loop; finish
    /// polls this receiver. DB/audit post-processing stays on the
    /// dispatch thread (single writer, audit chain intact).
    job_rx: Option<std::sync::mpsc::Receiver<Result<bool, ApiError>>>,
    finish_ctx: Option<FinishCtx>,
    final_result: Option<Result<Value, ApiError>>,
}

enum FinishCtx {
    Advertise {
        slug: String,
        dir: PathBuf,
    },
    Upload {
        slug: String,
        token_id: String,
        bytes_written: i64,
        dir: PathBuf,
    },
    Receive {
        repo: Repo,
        slug: String,
        username: String,
        token_id: String,
        bytes_written: i64,
        dir: PathBuf,
        result_path: PathBuf,
        op_id: String,
        _lock: RepoLock,
    },
}

/// Bounded git-transport worker pool: 2 workers, queue 8 (the
/// session cap). A full queue is a retryable conflict, never an
/// unbounded thread spawn. Workers run ONLY the git child (files
/// in/out, rlimits applied in run_transport); they never touch
/// the DB, audit chain, or Engine.
pub const TRANSPORT_WORKERS: usize = 2;
pub const TRANSPORT_QUEUE: usize = 8;

struct TransportJob {
    root: PathBuf,
    git: PathBuf,
    repo_path: PathBuf,
    args: Vec<String>,
    hooks_dir: PathBuf,
    stdin_file: Option<PathBuf>,
    stdout_file: PathBuf,
    env: Vec<(String, String)>,
    timeout_secs: u64,
    reply: std::sync::mpsc::Sender<Result<bool, ApiError>>,
}

#[allow(clippy::too_many_arguments)]
fn submit_transport_job(
    b: &Broker,
    repo_path: &Path,
    args: Vec<String>,
    hooks_dir: PathBuf,
    stdin_file: Option<PathBuf>,
    stdout_file: PathBuf,
    env: Vec<(String, String)>,
    timeout_secs: u64,
) -> Result<std::sync::mpsc::Receiver<Result<bool, ApiError>>, ApiError> {
    use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
    static SENDER: OnceLock<SyncSender<TransportJob>> = OnceLock::new();
    let sender = SENDER.get_or_init(|| {
        let (tx, rx) = sync_channel::<TransportJob>(TRANSPORT_QUEUE);
        let rx = std::sync::Arc::new(Mutex::new(rx));
        for _ in 0..TRANSPORT_WORKERS {
            let rx = rx.clone();
            std::thread::spawn(move || loop {
                let job = {
                    let guard = rx.lock().unwrap_or_else(|x| x.into_inner());
                    guard.recv()
                };
                let Ok(job) = job else { return };
                let broker = Broker {
                    root: job.root,
                    git: job.git,
                };
                let arg_refs: Vec<&str> = job.args.iter().map(|a| a.as_str()).collect();
                let env_refs: Vec<(&str, &str)> = job
                    .env
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                let result = broker.run_transport(
                    &job.repo_path,
                    &arg_refs,
                    &job.hooks_dir,
                    job.stdin_file.as_deref(),
                    &job.stdout_file,
                    &env_refs,
                    job.timeout_secs,
                );
                let _ = job.reply.send(result);
            });
        }
        tx
    });
    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    let job = TransportJob {
        root: b.root.clone(),
        git: b.git.clone(),
        repo_path: repo_path.to_path_buf(),
        args,
        hooks_dir,
        stdin_file,
        stdout_file,
        env,
        timeout_secs,
        reply: reply_tx,
    };
    match sender.try_send(job) {
        Ok(()) => Ok(reply_rx),
        Err(TrySendError::Full(_)) => {
            Err(ApiError::conflict("git transport worker queue full; retry"))
        }
        Err(TrySendError::Disconnected(_)) => {
            Err(ApiError::unknown("git transport worker unavailable"))
        }
    }
}

fn transport_sessions() -> &'static Mutex<HashMap<String, TransportSession>> {
    static S: OnceLock<Mutex<HashMap<String, TransportSession>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

fn transport_gate_check(
    e: &Engine,
    source_ip: &str,
    forwarded_proto: Option<&str>,
    proxy_trusted: bool,
) -> Result<(), ApiError> {
    if !http_enabled_flag() {
        return Err(ApiError::denied(
            "transport disabled: MOLECULE_GIT_HTTP_ENABLED is off (master kill-switch)",
        ));
    }
    let posture = crate::tokens::posture_row(e, "git");
    if !posture.enabled {
        return Err(ApiError::denied(
            "transport disabled: git smart HTTP is not enabled (Admin enables it in Settings > API Tokens)",
        ));
    }
    // Plaintext rule (plan v2 §5.3): loopback exempt; trusted-proxy
    // HTTPS exempt; otherwise a live per-surface ack is required,
    // CIDR-scoped when set.
    let https = proxy_trusted
        && forwarded_proto
            .map(|p| p.eq_ignore_ascii_case("https"))
            .unwrap_or(false);
    if crate::tokens::is_loopback_ip(source_ip) || https {
        return Ok(());
    }
    let ack_live = posture
        .ack_expires_at
        .as_deref()
        .and_then(|x| chrono::DateTime::parse_from_rfc3339(x).ok())
        .map(|x| x.with_timezone(&chrono::Utc) > chrono::Utc::now())
        .unwrap_or(false);
    if !ack_live {
        return Err(ApiError::denied(
            "plaintext refused: non-loopback git over plain HTTP needs a live Admin plaintext acknowledgement (max 30 days) or a reverse-proxy HTTPS origin",
        ));
    }
    if let Some(cidr) = posture.ack_cidr.as_deref().filter(|c| !c.is_empty()) {
        if !crate::tokens::ip_in_cidr(source_ip, cidr) {
            return Err(ApiError::denied(
                "plaintext refused: source address is outside the acknowledgement CIDR",
            ));
        }
    }
    Ok(())
}

impl Broker {
    /// Transport runner: stdin/stdout via files (packs never held
    /// whole in memory), explicit hooks dir + config overrides.
    #[allow(clippy::too_many_arguments)]
    fn run_transport(
        &self,
        repo: &Path,
        args: &[&str],
        hooks_dir: &Path,
        stdin_file: Option<&Path>,
        stdout_file: &Path,
        extra_env: &[(&str, &str)],
        timeout_secs: u64,
    ) -> Result<bool, ApiError> {
        let canon = repo
            .canonicalize()
            .map_err(|_| ApiError::validation("repository not found"))?;
        let root_c = self.root.canonicalize().unwrap_or_else(|_| self.root.clone());
        if !canon.starts_with(&root_c) {
            return Err(ApiError::validation("repository not found"));
        }
        let mut cmd = Command::new(&self.git);
        cmd.arg("-c")
            .arg(format!("core.hooksPath={}", hooks_dir.display()))
            .arg("-c")
            .arg("protocol.allow=never")
            .arg("-c")
            .arg("transfer.fsckObjects=true")
            .arg("-c")
            .arg("receive.fsckObjects=true")
            .arg("-c")
            .arg("uploadpack.allowAnySHA1InWant=false")
            .arg("-c")
            .arg("uploadpack.allowTipSHA1InWant=false")
            .arg("-c")
            .arg("receive.advertisePushOptions=false")
            .arg("--git-dir")
            .arg(&canon)
            .args(args)
            .arg(&canon)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.scratch_home())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        match stdin_file {
            Some(f) => {
                cmd.stdin(Stdio::from(
                    std::fs::File::open(f).map_err(ApiError::from)?,
                ));
            }
            None => {
                cmd.stdin(Stdio::null());
            }
        }
        cmd.stdout(Stdio::from(
            std::fs::File::create(stdout_file).map_err(ApiError::from)?,
        ))
        .stderr(Stdio::piped());
        apply_broker_rlimits(&mut cmd, timeout_secs);
        let mut child = cmd.spawn().map_err(|_| unavailable("cannot spawn git"))?;
        let mut err_pipe = child.stderr.take().unwrap();
        let err_thread = std::thread::spawn(move || {
            let mut sink = [0u8; 4096];
            let mut kept = Vec::new();
            while let Ok(n) = err_pipe.read(&mut sink) {
                if n == 0 {
                    break;
                }
                if kept.len() < 65536 {
                    kept.extend_from_slice(&sink[..n.min(65536 - kept.len())]);
                }
            }
            kept
        });
        let deadline = Instant::now() + Duration::from_secs(timeout_secs.max(1));
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(ApiError::validation("git transport timed out"));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return Err(ApiError::unknown("git transport failed")),
            }
        };
        let _ = err_thread.join();
        Ok(status.success())
    }

    /// Trusted hooks dir: outside every repo, regenerated with a
    /// fixed script that execs this engine binary in hook mode.
    /// Users can never install/replace hooks (bare repo, push
    /// cannot write config/hooks).
    fn trusted_hooks(&self) -> Result<PathBuf, ApiError> {
        let d = self.root.join("tmp").join("trusted-hooks");
        std::fs::create_dir_all(&d).map_err(ApiError::from)?;
        let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
        let hook = d.join("pre-receive");
        let script = "#!/bin/sh\nexec \"$MOLECULE_GIT_HOOK_ENGINE\" git-pre-receive-hook\n";
        std::fs::write(&hook, script).map_err(ApiError::from)?;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700))
            .map_err(ApiError::from)?;
        Ok(d)
    }
}

fn insert_transport_session(op_id: String, sess: TransportSession) -> Result<(), ApiError> {
    let mut sessions = transport_sessions()
        .lock()
        .unwrap_or_else(|x| x.into_inner());
    // Reap expired sessions (300 s deadline per operation); a
    // session with a running worker job is never reaped under it.
    let expired: Vec<String> = sessions
        .iter()
        .filter(|(_, s)| {
            s.job_rx.is_none() && s.created.elapsed() > Duration::from_secs(PUSH_TIMEOUT_SECS)
        })
        .map(|(k, _)| k.clone())
        .collect();
    for k in expired {
        if let Some(s) = sessions.remove(&k) {
            let _ = std::fs::remove_dir_all(&s.dir);
        }
    }
    if sessions.len() >= MAX_TRANSPORT_SESSIONS {
        let _ = std::fs::remove_dir_all(&sess.dir);
        return Err(ApiError::conflict(
            "too many concurrent git transport operations; retry",
        ));
    }
    sessions.insert(op_id, sess);
    Ok(())
}

fn transport_begin(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let slug = s(p, "slug").unwrap_or_default();
    let service = s(p, "service").unwrap_or_default();
    if !matches!(service.as_str(), "git-upload-pack" | "git-receive-pack") {
        return Err(ApiError::validation("unknown git service"));
    }
    let source_ip = s(p, "sourceIp").unwrap_or_else(|| "unknown".into());
    transport_gate_check(
        e,
        &source_ip,
        s(p, "forwardedProto").as_deref(),
        p.get("proxyTrusted").and_then(|v| v.as_bool()) == Some(true),
    )?;
    let required = if service == "git-receive-pack" {
        PERM_WRITE
    } else {
        PERM_READ
    };
    // Token first (no repo-existence oracle for unauthenticated
    // callers), then repo resolution by slug (DB only).
    let verified = crate::tokens::verify_token(
        e,
        &s(p, "token").unwrap_or_default(),
        s(p, "username").as_deref(),
        Some(required),
        Some(&slug),
        &source_ip,
        "git",
    )?;
    if !valid_slug(&slug) {
        return Err(ApiError::validation("repository not found"));
    }
    let repo = find_repo(e, &slug)
        .map_err(|_| ApiError::validation("repository not found"))?;
    if repo.slug != slug || repo.state == "quarantined" {
        return Err(ApiError::validation("repository not found"));
    }
    let receive = service == "git-receive-pack";
    if receive {
        if e.is_gated() || e.maintenance_mode.load(Ordering::SeqCst) {
            return Err(ApiError::maintenance_mode(
                "git pushes refused during maintenance/update; retry after promotion",
            ));
        }
        check_writable(e, &repo)?;
        if repo_has_ambiguous(e, &repo.id) {
            return Err(ApiError::conflict(
                "repository has an ambiguous push operation; resolve it before pushing",
            ));
        }
    }
    let b = broker()?;
    let repo_path = b.repo_path(&repo.id)?;
    if !repo_path.exists() {
        return Err(ApiError::validation("repository not found"));
    }
    let actor = if verified.owner_permissions.iter().any(|x| x == PERM_ADMIN) {
        ActorKind::Admin
    } else {
        ActorKind::Operator
    };
    // Advertisement (info/refs): async like finish — the git
    // child runs on the bounded worker pool, never the dispatch
    // loop. Caller polls git.transport.finish for the result.
    if s(p, "mode").as_deref() == Some("advertise") {
        let op_id = crypto::new_uuid();
        let dir = b.root.join("tmp").join("transport").join(&op_id);
        std::fs::create_dir_all(&dir).map_err(ApiError::from)?;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        let svc = service.trim_start_matches("git-").to_string();
        let rx = submit_transport_job(
            &b,
            &repo_path,
            vec![svc, "--stateless-rpc".into(), "--advertise-refs".into()],
            b.empty_hooks(),
            None,
            dir.join("output"),
            vec![],
            60,
        )?;
        insert_transport_session(
            op_id.clone(),
            TransportSession {
                repo_id: repo.id.clone(),
                slug: repo.slug.clone(),
                service: service.clone(),
                username: verified.owner.clone(),
                token_id: verified.id.clone(),
                actor,
                dir: dir.clone(),
                bytes_written: 0,
                created: Instant::now(),
                finished: true,
                job_rx: Some(rx),
                finish_ctx: Some(FinishCtx::Advertise {
                    slug: repo.slug.clone(),
                    dir,
                }),
                final_result: None,
            },
        )?;
        return Ok(json!({"operationId": op_id, "pending": true, "repo": repo.slug}));
    }
    let op_id = crypto::new_uuid();
    let dir = b.root.join("tmp").join("transport").join(&op_id);
    std::fs::create_dir_all(&dir).map_err(ApiError::from)?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    insert_transport_session(
        op_id.clone(),
        TransportSession {
            repo_id: repo.id.clone(),
            slug: repo.slug.clone(),
            service: service.clone(),
            username: verified.owner.clone(),
            token_id: verified.id.clone(),
            actor,
            dir,
            bytes_written: 0,
            created: Instant::now(),
            finished: false,
            job_rx: None,
            finish_ctx: None,
            final_result: None,
        },
    )?;
    let _ = e.audit(
        &format!("api-token:{}", verified.id),
        "git.transport.begin",
        &repo.slug,
        "success",
        &format!("service={service} source={source_ip}"),
    );
    Ok(json!({"operationId": op_id, "repo": repo.slug, "service": service}))
}

fn transport_session(p: &Value) -> Result<(String, PathBuf, String), ApiError> {
    let op_id = s(p, "operationId").unwrap_or_default();
    let sessions = transport_sessions().lock().unwrap_or_else(|x| x.into_inner());
    let sess = sessions
        .get(&op_id)
        .ok_or_else(|| ApiError::validation("transport operation not found or expired"))?;
    Ok((op_id, sess.dir.clone(), sess.service.clone()))
}

fn transport_write(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let _ = e;
    let data = data_encoding::BASE64
        .decode(s(p, "dataBase64").unwrap_or_default().as_bytes())
        .map_err(|_| ApiError::validation("dataBase64 invalid"))?;
    if data.len() > CAP_TRANSPORT_FRAME {
        return Err(ApiError::validation("transport frame exceeds 1 MiB"));
    }
    let op_id = s(p, "operationId").unwrap_or_default();
    let mut sessions = transport_sessions().lock().unwrap_or_else(|x| x.into_inner());
    let sess = sessions
        .get_mut(&op_id)
        .ok_or_else(|| ApiError::validation("transport operation not found or expired"))?;
    if sess.finished {
        return Err(ApiError::conflict("transport operation already finished"));
    }
    let cap = if sess.service == "git-receive-pack" {
        CAP_PUSH_BYTES + 1024 * 1024
    } else {
        CAP_UPLOAD_REQUEST
    };
    if sess.bytes_written + data.len() as i64 > cap {
        return Err(ApiError::validation(
            "push exceeds 100 MiB pack cap (rejected-quota)",
        ));
    }
    let input = sess.dir.join("input");
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&input)
        .map_err(ApiError::from)?;
    f.write_all(&data).map_err(ApiError::from)?;
    sess.bytes_written += data.len() as i64;
    Ok(json!({"bytesWritten": sess.bytes_written}))
}

/// Async finish (T2 enable gate): first call does fast pre-work
/// on the dispatch thread (quota/op-row/policy) and submits the
/// long git child to the bounded worker pool, returning
/// {pending:true}. Polls return pending until the worker replies,
/// then DB/audit post-processing runs on the dispatch thread and
/// the terminal result is cached (idempotent polls). The dispatch
/// loop never blocks on git (300 s) again.
fn transport_finish(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let op_id = s(p, "operationId").unwrap_or_default();
    {
        let mut sessions = transport_sessions()
            .lock()
            .unwrap_or_else(|x| x.into_inner());
        let sess = sessions
            .get_mut(&op_id)
            .ok_or_else(|| ApiError::validation("transport operation not found or expired"))?;
        if let Some(final_result) = &sess.final_result {
            return final_result.clone();
        }
        if sess.job_rx.is_some() {
            use std::sync::mpsc::TryRecvError;
            match sess.job_rx.as_ref().unwrap().try_recv() {
                Err(TryRecvError::Empty) => {
                    return Ok(json!({"pending": true, "operationId": op_id}));
                }
                Ok(run_result) => {
                    sess.job_rx = None;
                    let ctx = sess
                        .finish_ctx
                        .take()
                        .ok_or_else(|| ApiError::unknown("git transport finish context missing"))?;
                    drop(sessions);
                    let result = finish_post(e, ctx, run_result);
                    let mut sessions = transport_sessions()
                        .lock()
                        .unwrap_or_else(|x| x.into_inner());
                    if let Some(sess) = sessions.get_mut(&op_id) {
                        sess.final_result = Some(result.clone());
                    }
                    return result;
                }
                Err(TryRecvError::Disconnected) => {
                    sess.job_rx = None;
                    let ctx = sess
                        .finish_ctx
                        .take()
                        .ok_or_else(|| ApiError::unknown("git transport finish context missing"))?;
                    drop(sessions);
                    let result =
                        finish_post(e, ctx, Err(ApiError::unknown("git transport worker died")));
                    let mut sessions = transport_sessions()
                        .lock()
                        .unwrap_or_else(|x| x.into_inner());
                    if let Some(sess) = sessions.get_mut(&op_id) {
                        sess.final_result = Some(result.clone());
                    }
                    return result;
                }
            }
        }
        if sess.finished {
            return Err(ApiError::conflict("transport operation already finished"));
        }
    }
    let (repo_id, slug, service, username, token_id, actor, dir, bytes_written) = {
        let mut sessions = transport_sessions()
            .lock()
            .unwrap_or_else(|x| x.into_inner());
        let sess = sessions
            .get_mut(&op_id)
            .ok_or_else(|| ApiError::validation("transport operation not found or expired"))?;
        sess.finished = true;
        (
            sess.repo_id.clone(),
            sess.slug.clone(),
            sess.service.clone(),
            sess.username.clone(),
            sess.token_id.clone(),
            sess.actor,
            sess.dir.clone(),
            sess.bytes_written,
        )
    };
    let repo = find_repo(e, &repo_id)?;
    let b = broker()?;
    let repo_path = b.repo_path(&repo.id)?;
    let input = dir.join("input");
    if !input.exists() {
        std::fs::write(&input, b"").map_err(ApiError::from)?;
    }
    let output = dir.join("output");
    let svc = service.trim_start_matches("git-");
    if service == "git-upload-pack" {
        let rx = submit_transport_job(
            &b,
            &repo_path,
            vec![svc.to_string(), "--stateless-rpc".into()],
            b.empty_hooks(),
            Some(input),
            output,
            vec![],
            PUSH_TIMEOUT_SECS,
        )?;
        store_finish_job(
            &op_id,
            rx,
            FinishCtx::Upload {
                slug,
                token_id,
                bytes_written,
                dir,
            },
        )?;
        return Ok(json!({"pending": true, "operationId": op_id}));
    }
    // ---- receive-pack: operation row + quota BEFORE receive ----
    if e.is_gated() || e.maintenance_mode.load(Ordering::SeqCst) {
        return Err(ApiError::maintenance_mode(
            "git pushes refused during maintenance/update; retry after promotion",
        ));
    }
    check_writable(e, &repo)?;
    let lock = acquire_lock(&b, &repo.id, &op_id)?;
    let now = now_str();
    let deadline = (chrono::Utc::now() + chrono::Duration::seconds(PUSH_TIMEOUT_SECS as i64))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let actor_label = format!("api-token:{token_id} ({username})");
    e.conn
        .execute(
            "INSERT INTO git_push_operations(id,repo_id,actor,transport,state,reserved_bytes,pack_bytes,created_at,updated_at,deadline_at) VALUES (?1,?2,?3,'http','received',?4,?4,?5,?5,?6)",
            params![op_id, repo.id, actor_label, bytes_written, now, deadline],
        )
        .map_err(ApiError::from)?;
    if let Err(err) = reserve_quota(e, &op_id, &repo, bytes_written) {
        op_transition(
            e,
            &op_id,
            "rejected",
            Some("rejected-quota"),
            Some(&err.message),
        );
        return Err(err);
    }
    op_transition(e, &op_id, "quarantined", None, None);
    // Object quarantine is git's own receive-pack mechanism
    // (objects/incoming-* under the repo, migrated only when the
    // trusted pre-receive hook accepts; setting GIT_QUARANTINE_PATH
    // externally would forbid ref updates entirely).
    let policy_path = dir.join("hook-policy.json");
    let result_path = dir.join("hook-result.json");
    let rules: Vec<Value> = protections(e, &repo.id)
        .iter()
        .map(|r| {
            json!({"pattern": r.pattern, "allowDirectPush": r.allow_direct_push,
                   "allowForce": r.allow_force, "allowDelete": r.allow_delete})
        })
        .collect();
    let policy = json!({
        "repoPath": repo_path.to_string_lossy(),
        "gitBinary": b.git.to_string_lossy(),
        "actorKind": match actor { ActorKind::Admin => "admin", _ => "operator" },
        "protections": rules,
        "resultPath": result_path.to_string_lossy(),
    });
    std::fs::write(&policy_path, policy.to_string()).map_err(ApiError::from)?;
    let engine_bin = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let policy_s = policy_path.to_string_lossy().to_string();
    let hooks = b.trusted_hooks()?;
    let rx = submit_transport_job(
        &b,
        &repo_path,
        vec![svc.to_string(), "--stateless-rpc".into()],
        hooks,
        Some(input),
        output,
        vec![
            ("MOLECULE_GIT_HOOK_ENGINE".into(), engine_bin),
            ("MOLECULE_GIT_HOOK_POLICY".into(), policy_s),
        ],
        PUSH_TIMEOUT_SECS,
    )?;
    store_finish_job(
        &op_id,
        rx,
        FinishCtx::Receive {
            repo,
            slug,
            username,
            token_id,
            bytes_written,
            dir,
            result_path,
            op_id: op_id.clone(),
            _lock: lock,
        },
    )?;
    Ok(json!({"pending": true, "operationId": op_id}))
}

fn store_finish_job(
    op_id: &str,
    rx: std::sync::mpsc::Receiver<Result<bool, ApiError>>,
    ctx: FinishCtx,
) -> Result<(), ApiError> {
    let mut sessions = transport_sessions()
        .lock()
        .unwrap_or_else(|x| x.into_inner());
    let sess = sessions
        .get_mut(op_id)
        .ok_or_else(|| ApiError::validation("transport operation not found or expired"))?;
    sess.job_rx = Some(rx);
    sess.finish_ctx = Some(ctx);
    Ok(())
}

/// Dispatch-thread post-processing after the worker git child
/// exits: advertisement bytes, upload audit, or the full receive
/// record/audit/emit state machine. Single-writer DB access.
fn finish_post(
    e: &Engine,
    ctx: FinishCtx,
    run_result: Result<bool, ApiError>,
) -> Result<Value, ApiError> {
    let (repo, slug, username, token_id, bytes_written, dir, result_path, op_id) = match ctx {
        FinishCtx::Advertise { slug, dir } => {
            let ok = run_result?;
            if !ok {
                return Err(ApiError::unknown("git advertisement failed"));
            }
            let bytes = std::fs::read(dir.join("output")).unwrap_or_default();
            return Ok(json!({
                "advertisementBase64": data_encoding::BASE64.encode(&bytes),
                "repo": slug,
            }));
        }
        FinishCtx::Upload {
            slug,
            token_id,
            bytes_written,
            dir,
        } => {
            let ok = run_result?;
            let len = std::fs::metadata(dir.join("output"))
                .map(|m| m.len())
                .unwrap_or(0);
            let _ = e.audit(
                &("api-token:".to_string() + &token_id),
                "git.transport.upload",
                &slug,
                if ok { "success" } else { "denied" },
                &format!("bytesIn={bytes_written} bytesOut={len}"),
    );
            return Ok(json!({
                "resultBytes": len,
                "contentType": "application/x-git-upload-pack-result",
                "ok": ok,
            }));
        }
        FinishCtx::Receive {
            repo,
            slug,
            username,
            token_id,
            bytes_written,
            dir,
            result_path,
            op_id,
            _lock,
        } => (
            repo,
            slug,
            username,
            token_id,
            bytes_written,
            dir,
            result_path,
            op_id,
        ),
    };
    let b = broker()?;
    let repo_path = b.repo_path(&repo.id)?;
    let output = dir.join("output");
    let hook_result: Value = std::fs::read_to_string(&result_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({"verdict": "unknown", "updates": []}));
    let updates = hook_result["updates"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // Record ref updates + verify actual refs (partial multi-ref
    // application is surfaced, never hidden).
    let mut applied = 0usize;
    for u in &updates {
        let ref_name = u["ref"].as_str().unwrap_or_default();
        let old = u["old"].as_str().unwrap_or(ZERO_SHA);
        let new = u["new"].as_str().unwrap_or(ZERO_SHA);
        let actual = b
            .try_text(
                &repo_path,
                &["rev-parse", "--verify", &format!("{ref_name}^{{commit}}")],
            )
            .unwrap_or_else(|| ZERO_SHA.to_string());
        // Tag refs point at tag objects; compare raw ref value too.
        let raw = b
            .try_text(&repo_path, &["rev-parse", "--verify", ref_name])
            .unwrap_or_else(|| ZERO_SHA.to_string());
        let is_applied = actual == new || raw == new || (new == ZERO_SHA && raw == ZERO_SHA);
        if is_applied {
            applied += 1;
        }
        let _ = e.conn.execute(
            "INSERT OR REPLACE INTO git_push_ref_updates(operation_id,ref_name,old_sha,new_sha,forced,applied) VALUES (?1,?2,?3,?4,?5,?6)",
            params![op_id, ref_name, old, new,
                    u["forced"].as_bool().unwrap_or(false) as i64, is_applied as i64],
        );
    }
    let verdict = hook_result["verdict"].as_str().unwrap_or("unknown");
    let reason = hook_result["reason"].as_str().unwrap_or("").to_string();
    let len = std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
    let ctx = SessionCtx {
        id: format!("api-token:{token_id}"),
        username: username.clone(),
        roles: vec![],
        permissions: vec![PERM_WRITE.to_string()],
        mfa_verified: false,
    };
    match run_result {
        Ok(_) if verdict == "accept" && applied == updates.len() && !updates.is_empty() => {
            op_transition(e, &op_id, "validated", None, None);
            op_transition(e, &op_id, "refs_moved", None, None);
            refresh_refs_cache(e, &b, &repo);
            let size = dir_size(&repo_path);
            let _ = e.conn.execute(
                "UPDATE git_repos SET size_bytes=?1,updated_at=?2 WHERE id=?3",
                params![size, now_str(), repo.id],
            );
            op_transition(e, &op_id, "audited", Some("accepted"), None);
            let _ = e.audit(
                &format!("api-token:{token_id}"),
                "git.transport.push",
                &slug,
                "success",
                &format!(
                    "op {op_id} refs={} packBytes={bytes_written}",
                    updates.len()
                ),
            );
            emit(
                e,
                &ctx,
                "git.push.completed",
                &repo,
                json!({
                "operationId": op_id, "transport": "http",
                "refs": updates.iter().map(|u| u["ref"].clone()).collect::<Vec<_>>(),
                }),
            );
            detect_diverged(e, &ctx, &b, &repo);
            release_reservation(e, &op_id);
            op_transition(e, &op_id, "completed", Some("accepted"), None);
        }
        Ok(_) if verdict == "reject" => {
            let result = if reason.contains("secret") {
                "rejected-secret"
            } else if reason.contains("protected") {
                "rejected-protected"
            } else {
                "rejected-policy"
            };
            op_transition(e, &op_id, "rejected", Some(result), Some(&reason));
            let _ = e.audit(
                &format!("api-token:{token_id}"),
                "git.transport.push",
                &slug,
                "denied",
                &format!("op {op_id} {result}: {reason}"),
            );
            emit(
                e,
                &ctx,
                "git.push.rejected",
                &repo,
                json!({
                "operationId": op_id, "result": result, "transport": "http",
                }),
            );
            release_reservation(e, &op_id);
        }
        Ok(_) if updates.is_empty() => {
            // No ref updates (e.g. everything up-to-date): accepted
            // no-op, still recorded honestly.
            op_transition(
                e,
                &op_id,
                "completed",
                Some("accepted"),
                Some("no ref updates"),
            );
            release_reservation(e, &op_id);
        }
        _ => {
            op_transition(
                e,
                &op_id,
                "ambiguous",
                None,
                Some(&format!(
                    "receive outcome unproven: verdict={verdict} applied={applied}/{}",
                    updates.len()
                )),
            );
            emit(
                e,
                &ctx,
                "git.push.ambiguous",
                &repo,
                json!({"operationId": op_id}),
            );
            // Reservation held until reconcile (deadline reaps).
        }
    }
    Ok(json!({
        "resultBytes": len,
        "contentType": "application/x-git-receive-pack-result",
        "ok": verdict == "accept",
        "verdict": verdict,
        "reason": reason,
    }))
}

fn transport_read(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let _ = e;
    // Output is only complete after finish polls non-pending.
    {
        let op_id = s(p, "operationId").unwrap_or_default();
        let sessions = transport_sessions()
            .lock()
            .unwrap_or_else(|x| x.into_inner());
        if let Some(sess) = sessions.get(&op_id) {
            if sess.job_rx.is_some() {
                return Err(ApiError::conflict(
                    "transport operation still running; poll git.transport.finish",
                ));
            }
        }
    }
    let (_, dir, _) = transport_session(p)?;
    let offset = p.get("offset").and_then(|v| v.as_i64()).unwrap_or(0).max(0) as u64;
    let max = p
        .get("maxBytes")
        .and_then(|v| v.as_i64())
        .unwrap_or(CAP_TRANSPORT_FRAME as i64)
        .clamp(1, CAP_TRANSPORT_FRAME as i64) as usize;
    let output = dir.join("output");
    let total = std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
    let mut buf = vec![0u8; max];
    let n = if offset < total {
        use std::io::{Read as _, Seek, SeekFrom};
        let mut f = std::fs::File::open(&output).map_err(ApiError::from)?;
        f.seek(SeekFrom::Start(offset)).map_err(ApiError::from)?;
        f.read(&mut buf).map_err(ApiError::from)?
    } else {
        0
    };
    buf.truncate(n);
    let next = offset + n as u64;
    Ok(json!({
        "dataBase64": data_encoding::BASE64.encode(&buf),
        "nextOffset": next,
        "eof": next >= total,
        "totalBytes": total,
    }))
}

fn transport_abort(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let _ = e;
    let op_id = s(p, "operationId").unwrap_or_default();
    let mut sessions = transport_sessions()
        .lock()
        .unwrap_or_else(|x| x.into_inner());
    // A running receive-pack cannot be un-applied: abort is
    // refused while the worker job runs; the caller polls finish
    // to the terminal state, then aborts to clean the session.
    if sessions
        .get(&op_id)
        .map(|s| s.job_rx.is_some())
        .unwrap_or(false)
    {
        return Ok(json!({"aborted": false, "running": true}));
    }
    if let Some(sess) = sessions.remove(&op_id) {
        let _ = std::fs::remove_dir_all(&sess.dir);
    }
    Ok(json!({"aborted": true}))
}

/// Trusted pre-receive hook (engine binary in hook mode, spawned
/// by git receive-pack via the broker's trusted hooks dir).
/// Policy: ref namespace, protection, force/delete, caps,
/// .gitmodules/LFS rejection, secret-scan of new text blobs and
/// commit messages — all in quarantine, before refs move.
/// Returns process exit code; verdict JSON written to resultPath.
pub fn pre_receive_hook() -> i32 {
    let policy_path = std::env::var("MOLECULE_GIT_HOOK_POLICY").unwrap_or_default();
    let policy: Value = std::fs::read_to_string(&policy_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let result_path = policy["resultPath"].as_str().unwrap_or_default().to_string();
    let mut updates: Vec<Value> = Vec::new();
    let mut reject: Option<String> = None;
    let stdin = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
    let repo_path = policy["repoPath"].as_str().unwrap_or_default();
    let git = policy["gitBinary"].as_str().unwrap_or("git");
    let actor = if policy["actorKind"].as_str() == Some("admin") {
        ActorKind::Admin
    } else {
        ActorKind::Operator
    };
    let rules: Vec<Protection> = policy["protections"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|r| Protection {
            pattern: r["pattern"].as_str().unwrap_or_default().to_string(),
            allow_direct_push: r["allowDirectPush"].as_str().unwrap_or("none").to_string(),
            allow_force: r["allowForce"].as_bool().unwrap_or(false),
            allow_delete: r["allowDelete"].as_bool().unwrap_or(false),
        })
        .collect();
    let git_out = |args: &[&str]| -> Option<String> {
        let out = Command::new(git)
            .arg("--git-dir")
            .arg(repo_path)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .ok()?;
        if out.status.success() {
            Some(String::from_utf8_lossy(&out.stdout).to_string())
        } else {
            None
        }
    };
    for line in stdin.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 3 {
            reject = Some("malformed ref update".into());
            break;
        }
        let (old, new, ref_name) = (parts[0], parts[1], parts[2]);
        let deleted = new == ZERO_SHA;
        let mut forced = false;
        if old != ZERO_SHA && !deleted {
            forced = git_out(&["merge-base", "--is-ancestor", old, new]).is_none();
        }
        updates.push(json!({"ref": ref_name, "old": old, "new": new, "forced": forced}));
        if !(ref_name.starts_with("refs/heads/") || ref_name.starts_with("refs/tags/"))
            || !valid_ref_name(ref_name)
        {
            reject = Some(format!("ref '{ref_name}' is not pushable (branches/tags only)"));
            break;
        }
        if let Some(branch) = ref_name.strip_prefix("refs/heads/") {
            if let Err(reason) = check_protection(&rules, branch, actor, forced, deleted) {
                reject = Some(reason);
                break;
            }
        } else if (forced || deleted) && actor != ActorKind::Admin {
            reject = Some(format!("tag '{ref_name}' cannot be moved/deleted by Operator"));
            break;
        }
        if deleted {
            continue;
        }
        // New commits: message secret scan.
        let range = if old != ZERO_SHA {
            format!("{old}..{new}")
        } else {
            new.to_string()
        };
        let mut log_args = vec!["log", "--format=%B%x00", &range];
        if old == ZERO_SHA {
            log_args.push("--not");
            log_args.push("--all");
        }
        if let Some(messages) = git_out(&log_args) {
            if crate::secret_scan::scan_text(&messages).is_err() {
                reject = Some("secret scan rejected push: suspected secret in commit message (rejected-secret)".into());
                break;
            }
        }
        // New blobs: caps, .gitmodules, LFS, secret scan.
        let mut list_args = vec!["rev-list", "--objects", &range];
        if old == ZERO_SHA {
            list_args.push("--not");
            list_args.push("--all");
        }
        let objects = git_out(&list_args).unwrap_or_default();
        let mut blob_count = 0usize;
        for obj_line in objects.lines() {
            let mut it = obj_line.splitn(2, ' ');
            let sha = it.next().unwrap_or_default();
            let path = it.next().unwrap_or_default();
            if sha.len() != 40 {
                continue;
            }
            let kind = git_out(&["cat-file", "-t", sha]).unwrap_or_default();
            if kind.trim() != "blob" {
                continue;
            }
            blob_count += 1;
            if blob_count > CAP_FILES_PER_PUSH {
                reject = Some("push exceeds file-count cap (rejected-size)".into());
                break;
            }
            if path == ".gitmodules" || path.ends_with("/.gitmodules") {
                reject = Some("submodules are rejected (.gitmodules)".into());
                break;
            }
            let size: usize = git_out(&["cat-file", "-s", sha])
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
            if size > CAP_BLOB_BYTES {
                reject = Some(format!("blob {path} exceeds 25 MiB cap (rejected-size)"));
                break;
            }
            if size > 0 && size <= CAP_BLOB_BYTES {
                if let Some(content) = git_out(&["cat-file", "blob", sha]) {
                    if is_lfs_pointer(content.as_bytes()) {
                        reject = Some(format!("LFS pointers are rejected: {path}"));
                        break;
                    }
                    if !content.as_bytes().contains(&0)
                        && crate::secret_scan::value_looks_secret(&content)
                    {
                        reject = Some(format!(
                            "secret scan rejected push: suspected secret in {path} (rejected-secret)"
                        ));
                        break;
                    }
                }
            }
        }
        if reject.is_some() {
            break;
        }
    }
    let verdict = if reject.is_some() { "reject" } else { "accept" };
    let result = json!({
        "verdict": verdict,
        "reason": reject.clone().unwrap_or_default(),
        "updates": updates,
    });
    if !result_path.is_empty() {
        let _ = std::fs::write(&result_path, result.to_string());
    }
    if let Some(reason) = reject {
        eprintln!("Molecule: push rejected: {reason}");
        1
    } else {
        0
    }
}
