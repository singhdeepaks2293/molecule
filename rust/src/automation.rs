//! #83 T6 lightweight AWX: `ansible-local` + `awx-remote`
//! drivers on the T2 spine, READ-ONLY v1 (3/3 agree v2).
//!
//! Honest runner story: there is no EE sandbox runner wired in
//! the engine yet (no container runtime invocation, and the
//! production image does not ship ansible), so `ansible-local`
//! executes through a clearly labelled `lab-simulated` runner:
//! the plan, scan, inventory freeze, typed vars, EE digest and
//! redacted artifact are all real and enforced; the per-device
//! task execution is simulated (changed=0, read-only) and every
//! record/evidence says `simulated:true`. The sandbox plan the
//! real runner must implement is recorded on every plan.
//! `awx-remote` is real: it launches + polls a job template on
//! the configured AWX adapter connection (vault-ref credential,
//! SSRF policy from T3) and maps the job status honestly —
//! poll timeout / transport ambiguity is UNKNOWN, never success.
//!
//! Invariants:
//! - playbook is git-pinned (full 40-hex commit via
//!   git::read_pinned) and statically scanned at plan time AND
//!   re-read/re-scanned at execution; only an allowlist of
//!   read-only modules passes — shell/command/raw/script and
//!   every mutating module (copy/template/file/service/package/
//!   *_config/uri/...) are denied, as are roles/include_tasks
//!   (unscanned code), become, delegate_to, lookup()/query()
//!   plugins and check_mode:false overrides;
//! - inventory is frozen at plan time (device ids + snapshot
//!   hash); execution refuses targets outside the frozen set;
//! - vars are typed (schema + values validated, unknown/missing/
//!   mistyped refused, secret-looking names refused — secrets
//!   are never plan vars in v1);
//! - EE image digest (sha256:<64hex>) is required and bound
//!   into the plan hash for both drivers;
//! - max-fail forced 0 (first failure/unknown aborts the rest,
//!   spine lease/fencing/unknown semantics reused);
//! - artifacts are redacted (var values never written into
//!   artifacts/records/evidence; only names/types/hashes) and
//!   hash-recorded.

use crate::engine::{now_str, Engine, SessionCtx};
use crate::error::ApiError;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

thread_local! {
    static ACTOR: std::cell::RefCell<Option<SessionCtx>> = const { std::cell::RefCell::new(None) };
}
fn require(e: &Engine, p: &Value, method: &str, perm: &str) -> Result<SessionCtx, ApiError> {
    let actor = ACTOR.with(|a| a.borrow().clone());
    match actor {
        Some(ctx) => {
            if ctx.has(perm) { Ok(ctx) } else {
                Err(ApiError::denied(format!("{method} requires {perm}")))
            }
        }
        None => e.require_session(p, method, Some(perm)),
    }
}
pub fn dispatch_as(e: &Engine, method: &str, p: &Value, ctx: SessionCtx) -> Result<Value, ApiError> {
    ACTOR.with(|a| *a.borrow_mut() = Some(ctx));
    let out = dispatch(e, method, p);
    ACTOR.with(|a| *a.borrow_mut() = None);
    out
}

pub const PERM_READ: &str = "automation:read";
pub const PERM_WRITE: &str = "automation:write";
pub const PERM_ADMIN: &str = "automation:admin";
pub const DRIVERS: &[&str] = &["ansible-local", "awx-remote"];
pub const LOCAL_TRANSPORT: &str = "lab-simulated";
pub const AWX_TRANSPORT: &str = "awx-adapter";

/// Read-only module allowlist (short names; FQCN prefix stripped).
pub const ALLOWED_MODULES: &[&str] = &[
    "debug", "assert", "set_fact", "ping", "setup", "gather_facts",
    "fail", "stat", "wait_for_connection",
    "ios_facts", "eos_facts", "nxos_facts", "junos_facts",
    "vyos_facts", "iosxr_facts", "fortios_facts", "panos_facts",
];
/// YAML keys that are play/task structure, not modules.
const RESERVED_KEYS: &[&str] = &[
    "name", "hosts", "vars", "tasks", "handlers", "pre_tasks", "post_tasks",
    "gather_facts", "become", "become_user", "become_method", "connection",
    "remote_user", "port", "check_mode", "diff", "register", "when",
    "changed_when", "failed_when", "ignore_errors", "ignore_unreachable",
    "loop", "loop_control", "with_items", "with_dict", "with_list",
    "until", "retries", "delay", "notify", "tags", "block", "rescue",
    "always", "environment", "delegate_to", "run_once", "serial",
    "strategy", "max_fail_percentage", "any_errors_fatal", "force_handlers",
    "vars_files", "vars_prompt", "roles", "collections", "module_defaults",
    "throttle", "timeout", "poll", "async", "args", "vars_prompt",
    "no_log", "listen", "order", "fact_path", "gather_subset",
    "gather_timeout", "ignore_unreachable", "remote_tmp",
];

fn s(p: &Value, k: &str) -> Option<String> {
    p.get(k).and_then(|v| v.as_str()).map(|x| x.to_string())
}
fn req(p: &Value, k: &str) -> Result<String, ApiError> {
    s(p, k).filter(|x| !x.trim().is_empty())
        .ok_or_else(|| ApiError::validation(format!("{k} required")))
}
fn reject_unknown(p: &Value, allowed: &[&str]) -> Result<(), ApiError> {
    if let Some(obj) = p.as_object() {
        for k in obj.keys() {
            if k != "sessionId" && !allowed.contains(&k.as_str()) {
                return Err(ApiError::validation(format!("unknown field: {k}")));
            }
        }
    }
    Ok(())
}
fn emit(e: &Engine, ctx: &SessionCtx, event: &str, id: &str, extra: Value) {
    let mut payload = json!({});
    if let (Some(o), Some(x)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, v) in x { o.insert(k.clone(), v.clone()); }
    }
    let _ = crate::events::emit_aaa(e, event, "automation", id, ctx, payload);
}
fn limit(p: &Value) -> Result<i64, ApiError> {
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&n) { return Err(ApiError::validation("limit must be 1..=200")); }
    Ok(n)
}
fn hash_text(text: &str) -> String { crate::crypto::sha256_hex(text) }
fn ansible_binary_available() -> bool {
    std::env::var_os("PATH").map(|paths| {
        std::env::split_paths(&paths).any(|d| d.join("ansible-playbook").is_file())
    }).unwrap_or(false)
}
fn sandbox_plan(ee_digest: &str) -> Value {
    json!({
        "mode": "ee-sandbox-plan",
        "eeDigest": ee_digest,
        "checkModeForced": true, "diffMode": false,
        "readOnlyRootfs": true, "network": "targets-only",
        "cpuLimit": "1", "memoryLimitMiB": 512, "timeoutSeconds": 600,
        "wired": false,
        "note": "EE sandbox runner is not wired in T6; ansible-local executes via the lab-simulated runner and records say simulated:true. This plan is the contract the real runner must enforce (digest-pinned EE, check mode, read-only rootfs, targets-only network, cpu/mem/time caps).",
    })
}

// ---------------------------------------------------------------- scan
/// Static read-only scan of playbook YAML text. Returns the
/// sorted module list on success; Err names every denied item.
pub fn scan_playbook(content: &str) -> Result<Vec<String>, ApiError> {
    let lower = content.to_lowercase();
    let mut denied: Vec<String> = Vec::new();
    for pat in ["lookup(", "query(", "!vault", "ansible-vault",
                "check_mode: false", "check_mode:false",
                "become: true", "become:true", "delegate_to:",
                "include_tasks:", "import_tasks:", "include_role:",
                "import_role:", "include_vars:", "roles:"] {
        if lower.contains(pat) {
            denied.push(format!("denied construct: {}", pat.trim_end_matches(':')));
        }
    }
    if !lower.contains("hosts:") {
        denied.push("playbook has no hosts: play".into());
    }
    let mut modules: Vec<String> = Vec::new();
    // Block-skip context: lines deeper than a vars/args/module
    // key are arguments/values, not module positions.
    let mut skip_indent: Option<usize> = None;
    for line in content.lines() {
        let indent = line.len() - line.trim_start().len();
        if let Some(si) = skip_indent {
            if indent > si && !line.trim().is_empty() { continue; }
            skip_indent = None;
        }
        let t = line.trim_start();
        let dash = t.starts_with("- ");
        let t = t.strip_prefix("- ").unwrap_or(t);
        let eff_indent = indent + if dash { 2 } else { 0 };
        let Some((key, _rest)) = t.split_once(':') else { continue };
        let key = key.trim().trim_matches('"').trim_matches('\'');
        if key.is_empty() || key.contains(' ') || key.contains('{')
            || key.contains('}') || key.contains('#') {
            continue;
        }
        if !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
            continue;
        }
        if RESERVED_KEYS.contains(&key) {
            // Structural containers keep scanning their children;
            // value blocks (vars/args/loop/environment/...) skip.
            if !matches!(key, "tasks" | "handlers" | "pre_tasks" | "post_tasks"
                         | "block" | "rescue" | "always") {
                skip_indent = Some(eff_indent);
            }
            continue;
        }
        let short = key.rsplit('.').next().unwrap_or(key);
        if ALLOWED_MODULES.contains(&short) {
            if !modules.contains(&short.to_string()) {
                modules.push(short.to_string());
            }
            skip_indent = Some(eff_indent); // module args
        } else {
            denied.push(format!("module not in read-only allowlist: {key}"));
            skip_indent = Some(eff_indent);
        }
    }
    if modules.is_empty() {
        denied.push("no read-only task modules found".into());
    }
    if denied.is_empty() {
        modules.sort();
        Ok(modules)
    } else {
        denied.sort();
        denied.dedup();
        Err(ApiError::validation(format!(
            "playbook scan refused (read-only v1): {}", denied.join("; "))))
    }
}
/// Well-known mutating modules, named for clearer scan errors
/// even when deeply indented.
const DENIED_MODULES: &[&str] = &[
    "shell", "command", "raw", "script", "copy", "template", "file",
    "service", "systemd", "package", "apt", "yum", "dnf", "user",
    "group", "lineinfile", "blockinfile", "replace", "uri", "get_url",
    "unarchive", "git", "pip", "reboot", "ios_config", "eos_config",
    "nxos_config", "cli_config", "netconf_config", "ios_command",
    "eos_command", "nxos_command", "cli_command", "fortios_system_global",
    "slurp", "fetch", "synchronize", "cron", "mount", "iptables",
    "sysctl", "hostname", "authorized_key", "known_hosts", "pause",
    "meta", "add_host", "group_by", "set_stats",
];

// ---------------------------------------------------------------- vars
fn secret_looking(name: &str) -> bool {
    let n = name.to_lowercase();
    ["password", "passwd", "secret", "token", "credential", "api_key",
     "apikey", "private_key", "auth_key"].iter().any(|p| n.contains(p))
}
fn validate_typed_vars(schema: &Value, vars: &Value) -> Result<(), ApiError> {
    let schema = schema.as_object()
        .ok_or_else(|| ApiError::validation("varsSchema must be an object"))?;
    let vars = vars.as_object()
        .ok_or_else(|| ApiError::validation("vars must be an object"))?;
    if schema.len() > 100 || vars.len() > 100 {
        return Err(ApiError::validation("vars/varsSchema cap is 100 entries"));
    }
    for (name, spec) in schema {
        if name.is_empty() || name.len() > 64
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(ApiError::validation(format!("invalid var name: {name}")));
        }
        if secret_looking(name) {
            return Err(ApiError::validation(format!(
                "var {name} looks like a secret; secrets are never plan vars in T6 (vault refs only, later slice)")));
        }
        let ty = spec.get("type").and_then(|v| v.as_str()).unwrap_or_default();
        if !matches!(ty, "string" | "number" | "integer" | "boolean" | "array" | "object") {
            return Err(ApiError::validation(format!(
                "varsSchema.{name}.type must be string|number|integer|boolean|array|object")));
        }
        let required = spec.get("required").and_then(|v| v.as_bool()).unwrap_or(false);
        match vars.get(name) {
            None => {
                if required {
                    return Err(ApiError::validation(format!("required var missing: {name}")));
                }
            }
            Some(v) => {
                let ok = match ty {
                    "string" => v.is_string(),
                    "number" => v.is_number(),
                    "integer" => v.as_i64().is_some(),
                    "boolean" => v.is_boolean(),
                    "array" => v.is_array(),
                    _ => v.is_object(),
                };
                if !ok {
                    return Err(ApiError::validation(format!(
                        "var {name} must be of type {ty}")));
                }
                if let Some(allowed) = spec.get("enum").and_then(|x| x.as_array()) {
                    if !allowed.contains(v) {
                        return Err(ApiError::validation(format!(
                            "var {name} is not in its schema enum")));
                    }
                }
            }
        }
    }
    for name in vars.keys() {
        if !schema.contains_key(name) {
            return Err(ApiError::validation(format!(
                "var {name} is not declared in varsSchema (typed vars only)")));
        }
    }
    Ok(())
}
fn valid_ee_digest(d: &str) -> bool {
    d.strip_prefix("sha256:").map(|h| h.len() == 64
        && h.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
        .unwrap_or(false)
}

// ---------------------------------------------------------------- plans
fn plan_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT id,name,driver,repo,commit_sha,path,playbook_hash,modules_json,ee_image,ee_digest,vars_schema_json,vars_json,vars_hash,inventory_json,inventory_hash,adapter_id,job_template_id,poll_attempts,poll_interval_ms,plan_hash,created_by,created_at FROM automation_plans WHERE id=?1",
        params![id], |r| {
            let parse = |i: usize| -> rusqlite::Result<Value> {
                Ok(serde_json::from_str(&r.get::<_, String>(i)?).unwrap_or(Value::Null))
            };
            Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,
                "driver":r.get::<_,String>(2)?,"repo":r.get::<_,String>(3)?,
                "commit":r.get::<_,String>(4)?,"path":r.get::<_,String>(5)?,
                "playbookHash":r.get::<_,String>(6)?,"modules":parse(7)?,
                "eeImage":r.get::<_,Option<String>>(8)?,"eeDigest":r.get::<_,String>(9)?,
                "varsSchema":parse(10)?,"vars":parse(11)?,"varsHash":r.get::<_,String>(12)?,
                "inventory":parse(13)?,"inventoryHash":r.get::<_,String>(14)?,
                "adapterId":r.get::<_,Option<String>>(15)?,
                "jobTemplateId":r.get::<_,Option<i64>>(16)?,
                "pollAttempts":r.get::<_,i64>(17)?,"pollIntervalMs":r.get::<_,i64>(18)?,
                "planHash":r.get::<_,String>(19)?,"readOnly":true,
                "simulated":r.get::<_,String>(2)? == "ansible-local",
                "createdBy":r.get::<_,String>(20)?,"createdAt":r.get::<_,String>(21)?}))
        }).map_err(|_| ApiError::validation(format!("automation plan not found: {id}")))
}

fn plan_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "automation.plan.create", PERM_WRITE)?;
    reject_unknown(p, &["name", "driver", "repo", "commit", "path", "eeImage",
        "eeDigest", "varsSchema", "vars", "deviceIds", "adapterId",
        "jobTemplateId", "pollAttempts", "pollIntervalMs"])?;
    crate::secret_scan::scan_json(p, "automation.plan.create")?;
    let name = req(p, "name")?;
    if name.len() > 200 { return Err(ApiError::validation("name too long")); }
    let driver = req(p, "driver")?;
    if !DRIVERS.contains(&driver.as_str()) {
        return Err(ApiError::validation("driver must be ansible-local|awx-remote"));
    }
    let repo = req(p, "repo")?;
    let commit = req(p, "commit")?;
    let path = req(p, "path")?;
    let ee_digest = req(p, "eeDigest")?;
    if !valid_ee_digest(&ee_digest) {
        return Err(ApiError::validation(
            "eeDigest is required and must be sha256:<64 lowercase hex> (EE digest pinning)"));
    }
    let ee_image = s(p, "eeImage");
    if let Some(img) = &ee_image {
        if img.len() > 300 || img.chars().any(|c| c.is_whitespace()) {
            return Err(ApiError::validation("eeImage invalid"));
        }
        if let Some((_, d)) = img.split_once('@') {
            if d != ee_digest {
                return Err(ApiError::validation("eeImage @digest must equal eeDigest"));
            }
        }
    }
    let vars_schema = p.get("varsSchema").cloned().unwrap_or_else(|| json!({}));
    let vars = p.get("vars").cloned().unwrap_or_else(|| json!({}));
    validate_typed_vars(&vars_schema, &vars)?;
    // AWX binding
    let (adapter_id, job_template_id) = if driver == "awx-remote" {
        let adapter_id = req(p, "adapterId")?;
        let (ty, enabled): (String, i64) = e.conn.query_row(
            "SELECT type,enabled FROM adapters WHERE id=?1 OR slug=?1",
            params![adapter_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|_| ApiError::validation(format!("adapter not found: {adapter_id}")))?;
        if ty != "awx" {
            return Err(ApiError::validation("awx-remote requires an adapter of type awx"));
        }
        if enabled == 0 {
            return Err(ApiError::validation("AWX adapter is disabled"));
        }
        let jt = p.get("jobTemplateId").and_then(|v| v.as_i64())
            .filter(|n| *n > 0)
            .ok_or_else(|| ApiError::validation("jobTemplateId (positive integer) required for awx-remote"))?;
        (Some(adapter_id), Some(jt))
    } else {
        if p.get("adapterId").is_some() || p.get("jobTemplateId").is_some() {
            return Err(ApiError::validation("adapterId/jobTemplateId are awx-remote only"));
        }
        (None, None)
    };
    let poll_attempts = p.get("pollAttempts").and_then(|v| v.as_i64()).unwrap_or(30);
    let poll_interval = p.get("pollIntervalMs").and_then(|v| v.as_i64()).unwrap_or(2000);
    if !(1..=120).contains(&poll_attempts) || !(10..=30000).contains(&poll_interval) {
        return Err(ApiError::validation("pollAttempts 1..=120, pollIntervalMs 10..=30000"));
    }
    // Frozen inventory from SoT devices.
    let device_ids: Vec<String> = p.get("deviceIds").and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|t| t.to_string())).collect())
        .unwrap_or_default();
    if device_ids.is_empty() || device_ids.len() > 500 {
        return Err(ApiError::validation("deviceIds must be 1..=500 (frozen inventory)"));
    }
    let mut seen = std::collections::HashSet::new();
    let mut inventory = Vec::new();
    for id in &device_ids {
        if !seen.insert(id.clone()) {
            return Err(ApiError::conflict("duplicate device in frozen inventory"));
        }
        let row: Option<(String, Option<String>, Option<String>, String)> = e.conn.query_row(
            "SELECT name,role,site_id,status FROM sot_devices WHERE id=?1",
            params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()?;
        let (dname, role, site_id, status) = row
            .ok_or_else(|| ApiError::validation(format!("device not found: {id}")))?;
        if status == "retired" {
            return Err(ApiError::validation(format!("device {dname} is retired")));
        }
        inventory.push(json!({"deviceId":id,"name":dname,"role":role,
                              "siteId":site_id,"status":status}));
    }
    let inventory = Value::Array(inventory);
    let inventory_hash = crate::sot::canonical_hash(&inventory);
    // Git-pinned playbook + read-only scan.
    let pinned = crate::git::read_pinned(e, &repo, &commit, &path)?;
    let content = pinned["content"].as_str().unwrap_or_default().to_string();
    if content.len() > 256 * 1024 {
        return Err(ApiError::validation("playbook exceeds 256 KiB cap"));
    }
    let modules = scan_playbook(&content)?;
    let playbook_hash = hash_text(&content);
    let vars_hash = crate::sot::canonical_hash(&vars);
    let plan_hash = crate::sot::canonical_hash(&json!({
        "driver":driver,"repo":pinned["repo"],"commit":commit,"path":path,
        "playbookHash":playbook_hash,"modules":modules,"eeImage":ee_image,
        "eeDigest":ee_digest,"varsSchema":vars_schema,"varsHash":vars_hash,
        "inventoryHash":inventory_hash,"adapterId":adapter_id,
        "jobTemplateId":job_template_id,"readOnly":true}));
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO automation_plans(id,name,driver,repo,commit_sha,path,playbook_hash,modules_json,ee_image,ee_digest,vars_schema_json,vars_json,vars_hash,inventory_json,inventory_hash,adapter_id,job_template_id,poll_attempts,poll_interval_ms,plan_hash,created_by,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)",
            params![id, name, driver, pinned["repo"].as_str(), commit, path,
                    playbook_hash, json!(modules).to_string(), ee_image, ee_digest,
                    vars_schema.to_string(), vars.to_string(), vars_hash,
                    inventory.to_string(), inventory_hash, adapter_id,
                    job_template_id, poll_attempts, poll_interval, plan_hash,
                    ctx.username, now_str()])?;
        emit(e, &ctx, "automation.plan.created", &id,
             json!({"state":"created","driver":driver,"planHash":plan_hash}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "automation.plan.create", &id, "success", "");
    let mut out = plan_row(e, &id)?;
    out["sandboxPlan"] = sandbox_plan(&ee_digest);
    Ok(out)
}

fn plan_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "automation.plan.list", PERM_READ)?;
    reject_unknown(p, &["limit", "driver"])?;
    let mut st = e.conn.prepare(
        "SELECT id FROM automation_plans WHERE (?2 IS NULL OR driver=?2) ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let ids = st.query_map(params![limit(p)?, s(p, "driver")],
        |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    let mut items = Vec::new();
    for id in ids { items.push(plan_row(e, &id)?); }
    Ok(json!({"items": items}))
}
fn plan_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "automation.plan.get", PERM_READ)?;
    reject_unknown(p, &["id"])?;
    let mut out = plan_row(e, &req(p, "id")?)?;
    out["sandboxPlan"] = sandbox_plan(out["eeDigest"].as_str().unwrap_or_default());
    Ok(out)
}

// ---------------------------------------------------------------- execute
/// Create-time validation called by spine for automation drivers.
pub fn validate_create(driver: &str, max_fail: i64, payloads: &[Value]) -> Result<(), ApiError> {
    if max_fail != 0 {
        return Err(ApiError::validation(
            "automation drivers require maxFailPercent=0 (first failure/unknown aborts the rest)"));
    }
    let want_transport = if driver == "ansible-local" { LOCAL_TRANSPORT } else { AWX_TRANSPORT };
    for payload in payloads {
        if payload.get("planId").and_then(|v| v.as_str()).unwrap_or_default().is_empty()
            || payload.get("planHash").and_then(|v| v.as_str())
                .map(|h| h.len() != 64).unwrap_or(true) {
            return Err(ApiError::validation(
                "automation target payload needs planId + planHash (frozen T6 plan envelope)"));
        }
        if let Some(t) = payload.get("transport").and_then(|v| v.as_str()) {
            if t != want_transport {
                return Err(ApiError::validation(format!(
                    "transport {t} not available for {driver} (only {want_transport})")));
            }
        }
        if let Some(f) = payload.get("labFault").and_then(|v| v.as_str()) {
            if driver != "ansible-local"
                || !matches!(f, "timeout" | "task-failed") {
                return Err(ApiError::validation(
                    "labFault is ansible-local only: timeout|task-failed"));
            }
        }
    }
    Ok(())
}

pub struct Outcome {
    pub state: &'static str,
    pub code: Option<&'static str>,
    pub message: String,
    pub evidence: Value,
}

/// Execute one automation target. Called by spine AFTER lease +
/// write-ahead intent. Never returns Err.
pub fn execute(e: &Engine, ctx: &SessionCtx, cs: &Value, target: &Value,
               run_id: &str) -> Outcome {
    let driver = cs["driver"].as_str().unwrap_or_default().to_string();
    let cs_id = cs["id"].as_str().unwrap_or_default().to_string();
    let target_id = target["id"].as_str().unwrap_or_default().to_string();
    let device_id = target["deviceId"].as_str().unwrap_or_default().to_string();
    let payload = target["payload"].clone();
    let plan_id = payload.get("planId").and_then(|v| v.as_str())
        .unwrap_or_default().to_string();
    let plan_hash = payload.get("planHash").and_then(|v| v.as_str())
        .unwrap_or_default().to_string();
    let simulated = driver == "ansible-local";
    let mut record = json!({
        "id": uuid::Uuid::new_v4().to_string(), "planId": plan_id,
        "changesetId": cs_id, "runId": run_id, "targetId": target_id,
        "deviceId": device_id, "driver": driver,
        "transport": if simulated { LOCAL_TRANSPORT } else { AWX_TRANSPORT },
        "planHash": plan_hash, "inventoryHash": Value::Null,
        "eeDigest": Value::Null, "awxJobId": Value::Null,
        "artifactHash": Value::Null, "changed": 0, "readOnly": true,
        "simulated": simulated,
    });
    let finish = |e: &Engine, state: &'static str, code: Option<&'static str>,
                  message: String, record: &Value, artifact: &str| -> Outcome {
        let mut rec = record.clone();
        rec["status"] = json!(state);
        rec["errorCode"] = json!(code);
        if !artifact.is_empty() {
            rec["artifactHash"] = json!(hash_text(artifact));
        }
        let _ = crate::itsm::in_tx(e, |e| {
            e.conn.execute(
                "INSERT INTO automation_records(id,plan_id,changeset_id,run_id,target_id,device_id,driver,transport,status,error_code,plan_hash,inventory_hash,ee_digest,awx_job_id,artifact_redacted,artifact_hash,changed,message,created_by,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",
                params![rec["id"].as_str(), rec["planId"].as_str(), rec["changesetId"].as_str(),
                        rec["runId"].as_str(), rec["targetId"].as_str(), rec["deviceId"].as_str(),
                        driver, rec["transport"].as_str(), state, code,
                        rec["planHash"].as_str(), rec["inventoryHash"].as_str(),
                        rec["eeDigest"].as_str(), rec["awxJobId"].as_i64(),
                        artifact, rec["artifactHash"].as_str(), 0,
                        message, ctx.username, now_str()])?;
            emit(e, ctx, "automation.attempt.recorded", rec["id"].as_str().unwrap_or_default(),
                 json!({"state": state, "driver": driver, "planHash": plan_hash,
                        "manifestHash": cs["manifestHash"]}));
            Ok(())
        });
        rec["artifactRedacted"] = json!(artifact);
        Outcome { state, code, message, evidence: rec }
    };

    // Envelope verify: frozen plan, hash, driver, frozen inventory.
    let plan = match plan_row(e, &plan_id) {
        Ok(p) => p,
        Err(_) => return finish(e, "failed", Some("ENVELOPE_PLAN_NOT_FOUND"),
            "envelope verify failed: automation plan not found".into(), &record, ""),
    };
    record["inventoryHash"] = plan["inventoryHash"].clone();
    record["eeDigest"] = plan["eeDigest"].clone();
    if plan["planHash"].as_str() != Some(plan_hash.as_str()) {
        return finish(e, "failed", Some("ENVELOPE_HASH_MISMATCH"),
            "envelope verify failed: planHash does not match frozen plan".into(), &record, "");
    }
    if plan["driver"].as_str() != Some(driver.as_str()) {
        return finish(e, "failed", Some("ENVELOPE_DRIVER_MISMATCH"),
            "envelope verify failed: plan driver != changeset driver".into(), &record, "");
    }
    let frozen = plan["inventory"].as_array().cloned().unwrap_or_default();
    let Some(host) = frozen.iter().find(|h| h["deviceId"].as_str() == Some(device_id.as_str())) else {
        return finish(e, "failed", Some("INVENTORY_NOT_FROZEN"),
            "target device is not in the plan's frozen inventory; refused".into(), &record, "");
    };
    let host_name = host["name"].as_str().unwrap_or_default().to_string();
    // Re-read + re-scan the pinned playbook at execution time.
    let pinned = match crate::git::read_pinned(e,
        plan["repo"].as_str().unwrap_or_default(),
        plan["commit"].as_str().unwrap_or_default(),
        plan["path"].as_str().unwrap_or_default()) {
        Ok(v) => v,
        Err(err) => return finish(e, "failed", Some("PLAYBOOK_UNAVAILABLE"),
            format!("pinned playbook unavailable at execution: {}", err.message), &record, ""),
    };
    let content = pinned["content"].as_str().unwrap_or_default();
    if hash_text(content) != plan["playbookHash"].as_str().unwrap_or_default() {
        return finish(e, "failed", Some("PLAYBOOK_HASH_MISMATCH"),
            "pinned playbook content hash changed; refused".into(), &record, "");
    }
    if let Err(err) = scan_playbook(content) {
        return finish(e, "failed", Some("PLAYBOOK_SCAN_FAILED"),
            format!("playbook re-scan refused: {}", err.message), &record, "");
    }
    let modules: Vec<String> = plan["modules"].as_array().map(|a| a.iter()
        .filter_map(|m| m.as_str().map(|t| t.to_string())).collect()).unwrap_or_default();
    let var_names: Vec<String> = plan["vars"].as_object()
        .map(|o| o.keys().cloned().collect()).unwrap_or_default();

    if simulated {
        let fault = payload.get("labFault").and_then(|v| v.as_str()).unwrap_or_default();
        let mut artifact = format!(
            "PLAY [read-only] host={host_name} driver=ansible-local transport=lab-simulated simulated=true\n");
        for m in &modules {
            artifact.push_str(&format!("TASK [{m}] ok changed=0\n"));
        }
        artifact.push_str(&format!(
            "vars(names only, values redacted): {}\nRECAP host={host_name} ok={} changed=0 unreachable=0 failed={}\n",
            if var_names.is_empty() { "-".into() } else { var_names.join(",") },
            modules.len(), if fault == "task-failed" { 1 } else { 0 }));
        return match fault {
            "timeout" => finish(e, "unknown", Some("OUTCOME_UNKNOWN"),
                "lab-simulated runner timed out; outcome unknown, lease retained until human reconcile — never blind retry".into(),
                &record, &artifact),
            "task-failed" => finish(e, "failed", Some("TASK_FAILED"),
                "read-only task failed (lab-simulated); changed=0".into(), &record, &artifact),
            _ => finish(e, "succeeded", None,
                format!("read-only run ok (lab-simulated, EE sandbox not wired; eeDigest {}); {} modules, changed=0",
                        plan["eeDigest"].as_str().unwrap_or_default(), modules.len()),
                &record, &artifact),
        };
    }

    // awx-remote: real launch + poll via the adapter connection.
    let mut extra_vars = plan["vars"].as_object().cloned().unwrap_or_default();
    extra_vars.insert("molecule_device_id".into(), json!(device_id));
    extra_vars.insert("molecule_device_name".into(), json!(host_name));
    extra_vars.insert("molecule_plan_hash".into(), json!(plan_hash));
    extra_vars.insert("molecule_read_only".into(), json!(true));
    let adapter_id = plan["adapterId"].as_str().unwrap_or_default();
    let jt = plan["jobTemplateId"].as_i64().unwrap_or_default();
    let out = crate::adapters::awx_launch_poll(e, adapter_id, jt,
        &Value::Object(extra_vars),
        plan["pollAttempts"].as_i64().unwrap_or(30),
        plan["pollIntervalMs"].as_i64().unwrap_or(2000));
    record["awxJobId"] = out["jobId"].clone();
    let artifact = format!(
        "AWX jobTemplate={jt} job={} status={} polls={} host={host_name} readOnly=true\nvars(names only, values redacted): {}\nstdout: not fetched in T6 (redacted artifact is this summary)\n",
        out["jobId"], out["jobStatus"], out["polls"],
        if var_names.is_empty() { "-".into() } else { var_names.join(",") });
    match out["outcome"].as_str().unwrap_or_default() {
        "succeeded" => finish(e, "succeeded", None,
            format!("AWX job {} successful ({} polls); read-only plan, changed not claimed from AWX summary",
                    out["jobId"], out["polls"]), &record, &artifact),
        "failed" => finish(e, "failed", Some("AWX_JOB_FAILED"),
            format!("AWX job {} ended {}", out["jobId"], out["jobStatus"]), &record, &artifact),
        "launch-refused" => finish(e, "failed", Some("AWX_LAUNCH_REFUSED"),
            format!("AWX launch refused: {}", out["message"].as_str().unwrap_or_default()),
            &record, &artifact),
        _ => finish(e, "unknown", Some("OUTCOME_UNKNOWN"),
            format!("AWX outcome unknown ({}); lease retained until human reconcile — never blind retry",
                    out["message"].as_str().unwrap_or_default()), &record, &artifact),
    }
}

// ---------------------------------------------------------------- RPC
fn status(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "automation.status", PERM_READ)?;
    reject_unknown(p, &[])?;
    Ok(json!({
        "readOnly": true,
        "drivers": [
            {"name":"ansible-local","available":true,"simulated":true,
             "transport":LOCAL_TRANSPORT,
             "note":"lab-simulated runner; EE sandbox not wired, production image ships no ansible"},
            {"name":"awx-remote","available":true,"simulated":false,
             "transport":AWX_TRANSPORT,
             "note":"real AWX job-template launch + poll via adapter connection (vault-ref credential)"},
        ],
        "ansibleBinaryAvailable": ansible_binary_available(),
        "eeSandboxWired": false,
        "sandboxPlan": sandbox_plan("sha256:<plan-ee-digest>"),
        "allowedModules": ALLOWED_MODULES,
        "deniedExamples": ["shell","command","raw","script","copy","template",
            "file","service","package","uri","ios_config","eos_config","cli_config"],
        "maxFailPercent": 0,
        "eeDigestRequired": true,
        "typedVarsRequired": true,
        "frozenInventoryRequired": true,
    }))
}
fn record_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "automation.record.list", PERM_READ)?;
    reject_unknown(p, &["limit", "changesetId", "deviceId", "planId"])?;
    let mut st = e.conn.prepare(
        "SELECT id,plan_id,changeset_id,run_id,target_id,device_id,driver,transport,status,error_code,plan_hash,inventory_hash,ee_digest,awx_job_id,artifact_redacted,artifact_hash,changed,message,created_by,created_at FROM automation_records \
         WHERE (?2 IS NULL OR changeset_id=?2) AND (?3 IS NULL OR device_id=?3) AND (?4 IS NULL OR plan_id=?4) \
         ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let rows = st.query_map(params![limit(p)?, s(p, "changesetId"), s(p, "deviceId"), s(p, "planId")], |r| {
        let driver = r.get::<_, String>(6)?;
        Ok(json!({"id":r.get::<_,String>(0)?,"planId":r.get::<_,String>(1)?,
            "changesetId":r.get::<_,String>(2)?,"runId":r.get::<_,String>(3)?,
            "targetId":r.get::<_,String>(4)?,"deviceId":r.get::<_,String>(5)?,
            "driver":driver,"transport":r.get::<_,String>(7)?,
            "status":r.get::<_,String>(8)?,"errorCode":r.get::<_,Option<String>>(9)?,
            "planHash":r.get::<_,String>(10)?,"inventoryHash":r.get::<_,Option<String>>(11)?,
            "eeDigest":r.get::<_,Option<String>>(12)?,"awxJobId":r.get::<_,Option<i64>>(13)?,
            "artifactRedacted":r.get::<_,String>(14)?,"artifactHash":r.get::<_,Option<String>>(15)?,
            "changed":r.get::<_,i64>(16)?,"readOnly":true,
            "simulated":driver == "ansible-local",
            "message":r.get::<_,String>(17)?,"createdBy":r.get::<_,String>(18)?,
            "createdAt":r.get::<_,String>(19)?}))
    })?;
    Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "automation.status" => status(e, p),
        "automation.plan.create" => plan_create(e, p),
        "automation.plan.list" => plan_list(e, p),
        "automation.plan.get" => plan_get(e, p),
        "automation.record.list" => record_list(e, p),
        _ => Err(ApiError::validation(format!("unknown automation method {method}"))),
    }
}

#[cfg(test)]
mod fixture_tests_89 {
    #[test]
    fn demo_readonly_fixture_89() {
        let c = include_str!("../../examples/playbooks/demo-readonly.yml");
        let m = super::scan_playbook(c).expect("fixture passes scan");
        assert!(m.contains(&"ping".to_string()));
    }
}
