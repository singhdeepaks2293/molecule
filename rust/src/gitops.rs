//! #82 GitOps E2E, all-local inbuilt slice: a pipeline pins a
//! built-in Git repo + intent JSON path + ref. Reconcile resolves
//! the ref to a commit, reads the intent at that pinned commit,
//! validates it (local drivers only), resolves target device
//! names against the local SoT, then creates a spine changeset
//! (plan + submit) and a linked local ITSM change, and stops at
//! the approval gate. Approval stays with the existing gates:
//! spine SoD approve (approver != creator, bound to manifest
//! hash) and the ITSM change approval. `gitops.execute` refuses
//! unless BOTH are approved, then runs the spine run and records
//! verification (assurance verdict when the intent names a check;
//! otherwise the spine run outcome, never dressed up as a check
//! pass). Failure/unknown/assurance-fail lands in
//! `recovery_required` with a journal — never a blind rollback
//! (checks.rollback / spine reconcile stay manual human paths).
//! External AWX/ServiceNow/NetBox/Gitea are optional adapters and
//! are NOT required here; intent drivers naming them are refused
//! in local mode. Queen carries notifications only.
//! Contract: docs/schema/23-gitops-local.md.

use crate::engine::{now_str, Engine, SessionCtx};
use crate::error::ApiError;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

/// Drivers that run entirely on inbuilt components. `relay-apply`
/// is the real-device driver (Relay config.apply typed ops);
/// `config-push`/`ansible-local` keep their honest lab-simulated
/// transport status.
pub const LOCAL_DRIVERS: &[&str] = &["noop", "config-push", "ansible-local", "relay-apply"];
/// Spine drivers that need an external system; refused in local
/// GitOps mode with a clear error (use the spine directly with
/// the optional adapter configured if you really want them).
pub const EXTERNAL_DRIVERS: &[&str] = &["awx-remote", "netbox-writeback"];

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
fn limit(p: &Value) -> Result<i64, ApiError> {
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&n) { return Err(ApiError::validation("limit must be 1..=200")); }
    Ok(n)
}
/// Reuse spine permissions: read = spine:read, write/reconcile/
/// execute = spine:write. Reading intent additionally needs
/// git:read so a pipeline cannot launder repo access.
fn require(e: &Engine, p: &Value, method: &str, perm: &str) -> Result<SessionCtx, ApiError> {
    e.require_session(p, method, Some(perm))
}
fn emit(e: &Engine, ctx: &SessionCtx, event: &str, id: &str, payload: Value) {
    let _ = crate::events::emit_aaa(e, event, "gitops_pipeline", id, ctx, payload.clone());
    crate::queen::publish_internal(e, event, "gitops_pipeline", id, &payload);
}
fn journal(e: &Engine, pipeline_id: &str, event: &str, state: &str,
           payload: Value, actor: &str) -> Result<(), ApiError> {
    e.conn.execute(
        "INSERT INTO gitops_events(id,pipeline_id,event,state,payload_json,actor,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![uuid::Uuid::new_v4().to_string(), pipeline_id, event, state,
                payload.to_string(), actor, now_str()])?;
    Ok(())
}

const COLS: &str = "id,name,repo_id,repo_slug,path,ref_name,commit_sha,intent_hash,changeset_id,itsm_change_id,run_id,assurance_slug,status,verification_json,last_error,created_by,created_at,updated_at,last_reconciled_at,version,running_config_json";
fn row_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,
        "repoId":r.get::<_,String>(2)?,"repo":r.get::<_,String>(3)?,
        "path":r.get::<_,String>(4)?,"ref":r.get::<_,String>(5)?,
        "commit":r.get::<_,Option<String>>(6)?,"intentHash":r.get::<_,Option<String>>(7)?,
        "changesetId":r.get::<_,Option<String>>(8)?,"itsmChangeId":r.get::<_,Option<String>>(9)?,
        "runId":r.get::<_,Option<String>>(10)?,"assuranceSlug":r.get::<_,Option<String>>(11)?,
        "status":r.get::<_,String>(12)?,
        "verification":r.get::<_,Option<String>>(13)?.and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null),
        "lastError":r.get::<_,Option<String>>(14)?,"createdBy":r.get::<_,String>(15)?,
        "createdAt":r.get::<_,String>(16)?,"updatedAt":r.get::<_,String>(17)?,
        "lastReconciledAt":r.get::<_,Option<String>>(18)?,"version":r.get::<_,i64>(19)?,
        "runningConfig":r.get::<_,Option<String>>(20)?.and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null)}))
}
fn pipeline_row(e: &Engine, id_or_name: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        &format!("SELECT {COLS} FROM gitops_pipelines WHERE id=?1 OR name=?1"),
        params![id_or_name], row_json)
        .map_err(|_| ApiError::validation(format!("pipeline not found: {id_or_name}")))
}
fn changeset_status(e: &Engine, id: &str) -> Option<String> {
    e.conn.query_row("SELECT status FROM spine_changesets WHERE id=?1",
        params![id], |r| r.get(0)).optional().ok().flatten()
}
fn itsm_state(e: &Engine, id: &str) -> Option<Value> {
    e.conn.query_row(
        "SELECT number,lifecycle_state,approval_state,verification_state FROM itsm_changes WHERE id=?1",
        params![id], |r| Ok(json!({"id":id,"number":r.get::<_,String>(0)?,
            "lifecycleState":r.get::<_,String>(1)?,"approvalState":r.get::<_,String>(2)?,
            "verificationState":r.get::<_,String>(3)?})))
        .optional().ok().flatten()
}
/// Effective status folds the live approval gates into the stored
/// status without mutating on read: awaiting_approval becomes
/// approved only when BOTH spine and ITSM approvals are in.
fn decorate(e: &Engine, mut pipe: Value) -> Value {
    let cs_status = pipe["changesetId"].as_str().and_then(|id| changeset_status(e, id));
    let itsm = pipe["itsmChangeId"].as_str().and_then(|id| itsm_state(e, id));
    let stored = pipe["status"].as_str().unwrap_or("idle").to_string();
    let effective = if stored == "awaiting_approval"
        && cs_status.as_deref() == Some("approved")
        && itsm.as_ref().map(|i| i["approvalState"].as_str()) == Some(Some("approved")) {
        "approved"
    } else if stored == "awaiting_approval"
        && matches!(cs_status.as_deref(), Some("rejected" | "cancelled")) {
        "error"
    } else {
        stored.as_str()
    };
    pipe["effectiveStatus"] = json!(effective);
    pipe["changesetStatus"] = json!(cs_status);
    pipe["itsmChange"] = itsm.unwrap_or(Value::Null);
    pipe["localOnly"] = json!(true);
    pipe
}
fn update_pipeline(e: &Engine, id: &str, sets: &[(&str, Value)]) -> Result<(), ApiError> {
    // Column names are internal constants only, never caller input.
    let mut sql = "UPDATE gitops_pipelines SET version=version+1,updated_at=?1".to_string();
    let mut args: Vec<rusqlite::types::Value> = vec![now_str().into()];
    for (col, val) in sets {
        args.push(match val {
            Value::Null => rusqlite::types::Value::Null,
            Value::String(t) => t.clone().into(),
            Value::Number(n) => n.as_i64().unwrap_or(0).into(),
            other => other.to_string().into(),
        });
        sql += &format!(",{col}=?{}", args.len());
    }
    args.push(id.to_string().into());
    sql += &format!(" WHERE id=?{}", args.len());
    e.conn.execute(&sql, rusqlite::params_from_iter(args.iter()))?;
    Ok(())
}

// ---------------------------------------------------------------- pipeline CRUD
fn pipeline_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "gitops.pipeline.create", crate::spine::PERM_WRITE)?;
    reject_unknown(p, &["name", "repo", "repoId", "path", "ref"])?;
    let name = req(p, "name")?;
    if name.len() > 128 || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return Err(ApiError::validation("name must be 1..=128 chars of [A-Za-z0-9._-]"));
    }
    let repo_ident = s(p, "repo").or_else(|| s(p, "repoId"))
        .ok_or_else(|| ApiError::validation("repo (slug or id of a built-in Git repo) required"))?;
    let path = req(p, "path")?;
    if !crate::git::valid_path(&path) {
        return Err(ApiError::validation("path invalid (repo-relative intent JSON path)"));
    }
    let ref_name = s(p, "ref").unwrap_or_else(|| "main".into());
    if ref_name != "HEAD" && !crate::git::valid_ref_name(&ref_name)
        && !crate::git::valid_full_sha(&ref_name) {
        return Err(ApiError::validation("ref invalid (branch, tag, HEAD, or full commit sha)"));
    }
    // Repo must exist in the built-in Git module; no external SCM.
    let repo = crate::git::repo_summary(e, &repo_ident)?;
    let id = uuid::Uuid::new_v4().to_string();
    let inserted = crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO gitops_pipelines(id,name,repo_id,repo_slug,path,ref_name,status,created_by,created_at,updated_at,version) VALUES(?1,?2,?3,?4,?5,?6,'idle',?7,?8,?8,1)",
            params![id, name, repo["id"].as_str(), repo["slug"].as_str(), path,
                    ref_name, ctx.username, now_str()])?;
        journal(e, &id, "gitops.pipeline.created", "idle",
                json!({"repo":repo["slug"],"path":path,"ref":ref_name}), &ctx.username)?;
        emit(e, &ctx, "gitops.pipeline.created", &id,
             json!({"state":"idle","repo":repo["slug"].clone()}));
        Ok(())
    });
    if let Err(err) = inserted {
        if err.message.contains("UNIQUE") {
            return Err(ApiError::conflict(format!("pipeline name already exists: {name}")));
        }
        return Err(err);
    }
    let _ = e.audit(&ctx.username, "gitops.pipeline.create", &id, "success", &name);
    Ok(decorate(e, pipeline_row(e, &id)?))
}

fn pipeline_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "gitops.pipeline.list", crate::spine::PERM_READ)?;
    reject_unknown(p, &["limit", "status"])?;
    let mut sql = format!("SELECT {COLS} FROM gitops_pipelines WHERE 1=1");
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(st) = s(p, "status") {
        args.push(st.into());
        sql += &format!(" AND status=?{}", args.len());
    }
    sql += &format!(" ORDER BY name LIMIT {}", limit(p)?);
    let mut st = e.conn.prepare(&sql)?;
    let rows = st.query_map(rusqlite::params_from_iter(args.iter()), row_json)?;
    let items = rows.collect::<Result<Vec<_>, _>>()?
        .into_iter().map(|r| decorate(e, r)).collect::<Vec<_>>();
    Ok(json!({"items": items, "localOnly": true,
              "drivers": LOCAL_DRIVERS, "externalDriversRefused": EXTERNAL_DRIVERS}))
}

// ---------------------------------------------------------------- intent
struct Intent {
    title: String,
    description: Option<String>,
    driver: String,
    targets: Vec<Value>, // spine target objects
    vars: Value,
    secret_refs: Value,
    template_ref: Option<String>,
    max_fail: i64,
    assurance_slug: Option<String>,
    /// Intent `runningConfig` config (enabled/path), resolved
    /// with defaults; stored on the pipeline at reconcile.
    running_config: Value,
}
fn resolve_device(e: &Engine, name: &str) -> Result<(String, String), ApiError> {
    // "device" or "site-slug/device" (names are unique per site).
    let (site, dev) = match name.split_once('/') {
        Some((site, dev)) if !site.is_empty() && !dev.is_empty() => (Some(site), dev),
        _ => (None, name),
    };
    let mut st = e.conn.prepare(
        "SELECT d.id,d.name FROM sot_devices d JOIN sot_sites st ON st.id=d.site_id \
         WHERE d.name=?1 AND (?2 IS NULL OR st.slug=?2)")?;
    let rows: Vec<(String, String)> = st.query_map(params![dev, site],
        |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
    match rows.len() {
        1 => Ok(rows.into_iter().next().unwrap()),
        0 => Err(ApiError::validation(format!(
            "target device '{name}' not found in local SoT"))),
        _ => Err(ApiError::validation(format!(
            "target device '{name}' is ambiguous in local SoT; use site-slug/device"))),
    }
}
fn parse_intent(e: &Engine, raw: &Value) -> Result<Intent, ApiError> {
    let obj = raw.as_object()
        .ok_or_else(|| ApiError::validation("intent must be a JSON object"))?;
    const ALLOWED: &[&str] = &["schemaVersion", "title", "description", "driver",
        "targets", "vars", "secretRefs", "templateRef", "maxFailPercent", "assurance",
        "runningConfig"];
    for k in obj.keys() {
        if !ALLOWED.contains(&k.as_str()) {
            return Err(ApiError::validation(format!("intent unknown field: {k}")));
        }
    }
    if let Some(v) = raw.get("schemaVersion") {
        if v.as_i64() != Some(1) {
            return Err(ApiError::validation("intent schemaVersion must be 1"));
        }
    }
    // secretRefs = reference names only (validated below); scan
    // a copy without that key, everything else still scanned.
    let mut scan_copy = raw.clone();
    if let Some(obj) = scan_copy.as_object_mut() { obj.remove("secretRefs"); }
    crate::secret_scan::scan_json(&scan_copy, "gitops.intent")?;
    if let Some(refs) = raw.get("secretRefs") {
        let ok = refs.as_array().map(|a| a.len() <= 50 && a.iter().all(|x| {
            x.as_str().map(|t| !t.is_empty() && t.len() <= 128
                && t.chars().all(|c| c.is_ascii_alphanumeric()
                    || matches!(c, '.' | '_' | '-' | '/'))).unwrap_or(false)
        })).unwrap_or(false);
        if !ok {
            return Err(ApiError::validation(
                "intent secretRefs must be reference names only"));
        }
    }
    let title = req(raw, "title")?;
    if title.len() > 200 { return Err(ApiError::validation("intent title too long")); }
    let driver = s(raw, "driver").unwrap_or_else(|| "noop".into());
    if EXTERNAL_DRIVERS.contains(&driver.as_str()) {
        return Err(ApiError::validation(format!(
            "driver '{driver}' requires an external system and is refused in local GitOps mode; \
             local drivers are noop|config-push|ansible-local|relay-apply (external adapters stay optional via the spine directly)")));
    }
    if !LOCAL_DRIVERS.contains(&driver.as_str()) {
        return Err(ApiError::validation(format!(
            "intent driver '{driver}' unknown; local drivers are noop|config-push|ansible-local|relay-apply")));
    }
    let max_fail = raw.get("maxFailPercent").and_then(|v| v.as_i64()).unwrap_or(0);
    if !(0..=100).contains(&max_fail) {
        return Err(ApiError::validation("intent maxFailPercent must be 0..=100"));
    }
    let vars = raw.get("vars").cloned().unwrap_or_else(|| json!({}));
    if !vars.is_object() { return Err(ApiError::validation("intent vars must be an object")); }
    let raw_targets = raw.get("targets").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    if raw_targets.is_empty() || raw_targets.len() > 500 {
        return Err(ApiError::validation("intent targets must be 1..=500 device names"));
    }
    let mut targets = Vec::new();
    for t in &raw_targets {
        let (name, wave, payload) = match t {
            Value::String(name) => (name.clone(), 1, json!({})),
            Value::Object(_) => {
                let name = s(t, "device").or_else(|| s(t, "name"))
                    .ok_or_else(|| ApiError::validation("intent target.device required"))?;
                (name, t.get("wave").and_then(|v| v.as_i64()).unwrap_or(1),
                 t.get("payload").cloned().unwrap_or_else(|| json!({})))
            }
            _ => return Err(ApiError::validation(
                "intent targets must be device names or {device,wave,payload} objects")),
        };
        let (device_id, device_name) = resolve_device(e, &name)?;
        targets.push(json!({"deviceId":device_id,"deviceName":device_name,
                            "wave":wave,"payload":payload}));
    }
    let assurance_slug = match raw.get("assurance") {
        None | Some(Value::Null) => None,
        Some(Value::String(slug)) if !slug.trim().is_empty() => Some(slug.clone()),
        Some(Value::Object(_)) => Some(s(&raw["assurance"], "slug")
            .filter(|x| !x.trim().is_empty())
            .ok_or_else(|| ApiError::validation("intent assurance.slug required"))?),
        _ => return Err(ApiError::validation(
            "intent assurance must be a check slug or {slug}")),
    };
    // runningConfig: keep device running config in the same Git
    // repo. Default ON for relay-apply (real device change must
    // leave pre/post config in Git), opt-in for other drivers,
    // explicit enabled:false always honoured + recorded.
    let running_config = parse_running_config(raw.get("runningConfig"), &driver)?;
    Ok(Intent {
        title, description: s(raw, "description"), driver, targets, vars,
        secret_refs: raw.get("secretRefs").cloned().unwrap_or_else(|| json!([])),
        template_ref: s(raw, "templateRef"), max_fail, assurance_slug,
        running_config,
    })
}

pub const DEFAULT_RUNNING_CONFIG_PATH: &str = "devices/{device}/running-config.txt";

fn parse_running_config(raw: Option<&Value>, driver: &str) -> Result<Value, ApiError> {
    let default_enabled = driver == "relay-apply";
    let (enabled, path) = match raw {
        None | Some(Value::Null) => (default_enabled, DEFAULT_RUNNING_CONFIG_PATH.to_string()),
        Some(Value::Bool(b)) => (*b, DEFAULT_RUNNING_CONFIG_PATH.to_string()),
        Some(Value::Object(obj)) => {
            for k in obj.keys() {
                if !matches!(k.as_str(), "enabled" | "path") {
                    return Err(ApiError::validation(format!(
                        "intent runningConfig unknown field: {k} (enabled|path)")));
                }
            }
            let enabled = match obj.get("enabled") {
                None => default_enabled,
                Some(Value::Bool(b)) => *b,
                _ => return Err(ApiError::validation(
                    "intent runningConfig.enabled must be a boolean")),
            };
            let path = match obj.get("path") {
                None => DEFAULT_RUNNING_CONFIG_PATH.to_string(),
                Some(Value::String(p)) => p.clone(),
                _ => return Err(ApiError::validation(
                    "intent runningConfig.path must be a string")),
            };
            (enabled, path)
        }
        _ => return Err(ApiError::validation(
            "intent runningConfig must be a boolean or {enabled,path}")),
    };
    if !path.contains("{device}") {
        return Err(ApiError::validation(
            "intent runningConfig.path must contain {device} (one file per target)"));
    }
    // Validate the substituted shape with a placeholder device.
    if !crate::git::valid_path(&path.replace("{device}", "device1")) {
        return Err(ApiError::validation(
            "intent runningConfig.path invalid (repo-relative path with {device})"));
    }
    Ok(json!({"enabled": enabled, "path": path}))
}

fn snapshot_path(template: &str, device_name: &str) -> Result<String, ApiError> {
    if device_name.is_empty()
        || !device_name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return Err(ApiError::validation(format!(
            "device name '{device_name}' cannot be used in a running-config path")));
    }
    let path = template.replace("{device}", device_name);
    if !crate::git::valid_path(&path) {
        return Err(ApiError::validation(format!("running-config path invalid: {path}")));
    }
    Ok(path)
}

/// Redact credential-bearing config lines before Git commit.
/// Relay evidence is already redacted at store time; this is
/// defense in depth for lines like `username x secret sha512 …`,
/// `snmp-server user … auth sha … priv aes …`, community strings.
/// The keyword and everything before it stay (structure visible);
/// the value becomes `<redacted>`. Returns (text, lines_redacted).
fn redact_config(text: &str) -> (String, usize) {
    const MARKERS: &[&str] = &[
        " password ", " passwd ", " secret ", " community ",
        " auth sha", " auth md5", " priv aes", " priv des",
        " key-string ", " private-key", " pre-shared-key ",
        " enable secret", " snmp-server community",
    ];
    let mut redacted = 0usize;
    let out: Vec<String> = text.lines().map(|line| {
        let lower = format!(" {} ", line.to_ascii_lowercase());
        for m in MARKERS {
            if let Some(pos) = lower.find(m) {
                // pos is in the padded string; line index = pos
                // (padding adds 1, marker starts with a space).
                let cut = (pos + m.len() - 1).min(line.len());
                redacted += 1;
                return format!("{} <redacted>", line[..cut].trim_end());
            }
        }
        line.to_string()
    }).collect();
    let mut joined = out.join("\n");
    if !joined.is_empty() { joined.push('\n'); }
    (joined, redacted)
}

/// Fetch one target's running config via Relay `config.fetch`
/// (constrained executor, vault credential lease; core never
/// opens a device session) and return the redacted text + hash
/// of the ORIGINAL fetched config (hash only, from Relay details
/// when present). Any failure is an Err with an honest reason —
/// the caller marks the snapshot unknown, never saved.
fn fetch_running_config(e: &Engine, ctx: &SessionCtx, device_name: &str,
                        payload: &Value, changeset_id: &str)
    -> Result<(String, usize, Option<String>, String), ApiError> {
    let ci_id = crate::relay::resolve_ci_id(e, device_name, payload)?;
    let req = crate::relay::SubmitRequest {
        capability: "config.fetch".to_string(),
        target_ci_ids: vec![ci_id.clone()],
        endpoint_id: payload.get("endpointId").and_then(|v| v.as_str()).map(|x| x.to_string()),
        group_id: None,
        change_id: None,
        workflow_instance_id: None,
        step_ref: Some("gitops-running-config".to_string()),
        idempotency_key: None,
        logical_operation_id: None,
        expires_at: None,
        plan_ref: Some(changeset_id.to_string()),
        precheck: None,
        parse_debug: false,
        apply: None,
        platform_hint: None,
    };
    let job = crate::relay::submit_job_inner(e, ctx, req)?;
    if let Some(code) = job["failureCode"].as_str().filter(|c| !c.is_empty()) {
        let summary = job["results"].as_array().and_then(|a| a.first())
            .and_then(|t| t["summary"].as_str()).unwrap_or("no summary").to_string();
        return Err(ApiError::unknown(format!(
            "config.fetch for {device_name} failed ({code}): {summary}")));
    }
    let result = job["results"].as_array().and_then(|a| a.first()).cloned()
        .unwrap_or(Value::Null);
    let original_hash = result["details"]["runningSha256"].as_str().map(|x| x.to_string());
    let evidence_ids: Vec<String> = job["evidenceIds"].as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(|x| x.to_string())).collect())
        .unwrap_or_default();
    // Running config evidence is kind=config (config.fetch);
    // startup-config shares the kind, so take the artifact whose
    // text is not the startup one: Relay writes running first.
    // Prefer an artifact matching the reported runningSha256.
    let mut chosen: Option<String> = None;
    for id in &evidence_ids {
        if let Some((kind, text, _redacted)) = crate::relay::evidence_text(e, id)? {
            if kind != "config" && kind != "backup" { continue; }
            if let Some(h) = &original_hash {
                if crate::crypto::sha256_hex(&text) == *h {
                    chosen = Some(text);
                    break;
                }
            }
            if chosen.is_none() { chosen = Some(text); }
        }
    }
    let text = chosen.ok_or_else(|| ApiError::unknown(format!(
        "config.fetch for {device_name} completed but no running-config evidence artifact was stored")))?;
    if text.trim().is_empty() {
        return Err(ApiError::unknown(format!(
            "config.fetch for {device_name} returned an empty running config")));
    }
    let (redacted_text, lines) = redact_config(&text);
    // Final gate: nothing secret-shaped may enter Git. The
    // consumer commit scans again (no exemption); refuse here so
    // the pipeline records refused-secret, not a generic failure.
    if crate::secret_scan::value_looks_secret(&redacted_text)
        || redacted_text.lines().any(crate::secret_scan::value_looks_secret) {
        return Err(ApiError::validation(format!(
            "running config for {device_name} still looks secret-bearing after redaction; snapshot refused, nothing committed")));
    }
    Ok((redacted_text, lines, original_hash,
        job["jobId"].as_str().unwrap_or_default().to_string()))
}

/// Commit snapshot files to the pipeline repo branch. No-change
/// (every file identical to branch head) creates NO commit and
/// reports state=unchanged with the head sha.
fn commit_snapshot(e: &Engine, repo_slug: &str, branch: &str,
                   files: &[(String, String)], message: &str,
                   pipeline_id: &str)
    -> Result<Value, ApiError> {
    let mut unchanged = true;
    if let Ok((_id, _slug, head)) = crate::git::resolve_ref(e, repo_slug, branch) {
        for (path, content) in files {
            match crate::git::read_pinned(e, repo_slug, &head, path) {
                Ok(existing) if existing["content"].as_str() == Some(content.as_str()) => {}
                _ => { unchanged = false; break; }
            }
        }
        if unchanged {
            return Ok(json!({"state":"unchanged","commit":head,"branch":branch,
                "files": files.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>()}));
        }
    }
    let out = crate::git::consumer_commit_system(e, &crate::git::ConsumerCommit {
        repo_ident: repo_slug.to_string(),
        branch: branch.to_string(),
        message: message.to_string(),
        files: files.iter().map(|(p, c)| json!({"path":p,"content":c})).collect(),
        consumer_kind: Some("gitops".to_string()),
        consumer_id: Some(pipeline_id.to_string()),
        source_version: None,
    })?;
    Ok(json!({"state":"committed","commit":out["commit"],"branch":branch,
        "files": files.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>()}))
}

/// One snapshot phase (pre|post): fetch every target, commit all
/// files in one commit. Err = snapshot unknown (caller decides
/// fail-closed pre / recovery_required post).
fn snapshot_phase(e: &Engine, ctx: &SessionCtx, pipe: &Value, phase: &str,
                  targets: &[Value], itsm_number: &str)
    -> Result<Value, ApiError> {
    let cfg = &pipe["runningConfig"];
    let template = cfg["path"].as_str().unwrap_or(DEFAULT_RUNNING_CONFIG_PATH);
    let repo_slug = pipe["repo"].as_str().unwrap_or_default();
    let ref_name = pipe["ref"].as_str().unwrap_or("main");
    let branch = if ref_name != "HEAD" && crate::git::valid_ref_name(ref_name)
        && !crate::git::valid_full_sha(ref_name) { ref_name } else { "main" };
    let cs_id = pipe["changesetId"].as_str().unwrap_or_default();
    let mut files: Vec<(String, String)> = Vec::new();
    let mut per_device: Vec<Value> = Vec::new();
    for t in targets {
        let device_name = t["deviceName"].as_str().unwrap_or_default();
        let (text, redacted_lines, original_hash, job_id) =
            fetch_running_config(e, ctx, device_name, &t["payload"], cs_id)?;
        let path = snapshot_path(template, device_name)?;
        per_device.push(json!({"device":device_name,"path":path,
            "relayJobId":job_id,"originalRunningSha256":original_hash,
            "committedSha256":crate::crypto::sha256_hex(&text),
            "redactedLines":redacted_lines,"bytes":text.len()}));
        files.push((path, text));
    }
    let message = format!(
        "gitops({}): {} running-config snapshot pipeline={} changeset={} change={}",
        pipe["name"].as_str().unwrap_or_default(), phase,
        pipe["id"].as_str().unwrap_or_default(), cs_id, itsm_number);
    let mut out = commit_snapshot(e, repo_slug, branch, &files, &message,
        pipe["id"].as_str().unwrap_or_default())?;
    out["phase"] = json!(phase);
    out["devices"] = json!(per_device);
    out["at"] = json!(now_str());
    Ok(out)
}

// ---------------------------------------------------------------- reconcile
fn reconcile(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "gitops.reconcile", crate::spine::PERM_WRITE)?;
    reject_unknown(p, &["id", "name"])?;
    if !ctx.has(crate::git::PERM_READ) && !ctx.has(crate::git::PERM_ADMIN) {
        return Err(ApiError::denied(
            "gitops.reconcile also requires git:read (intent is read from the built-in Git repo)"));
    }
    let ident = s(p, "id").or_else(|| s(p, "name"))
        .ok_or_else(|| ApiError::validation("id (or name) required"))?;
    let pipe = pipeline_row(e, &ident)?;
    let pipe_id = pipe["id"].as_str().unwrap_or_default().to_string();
    let outcome = reconcile_inner(e, p, &ctx, &pipe);
    if let Err(err) = &outcome {
        // Record the failure honestly; never leave a stale success.
        let _ = crate::itsm::in_tx(e, |e| {
            update_pipeline(e, &pipe_id, &[
                ("status", json!("error")), ("last_error", json!(err.message))])?;
            journal(e, &pipe_id, "gitops.reconcile.failed", "error",
                    json!({"error": err.message}), &ctx.username)
        });
    }
    outcome
}
fn reconcile_inner(e: &Engine, p: &Value, ctx: &SessionCtx, pipe: &Value)
    -> Result<Value, ApiError> {
    let pipe_id = pipe["id"].as_str().unwrap_or_default().to_string();
    let repo_slug = pipe["repo"].as_str().unwrap_or_default().to_string();
    let path = pipe["path"].as_str().unwrap_or_default().to_string();
    let ref_name = pipe["ref"].as_str().unwrap_or("main").to_string();
    // Observe: resolve ref -> pinned commit, read intent there.
    let (_repo_id, _slug, commit) = crate::git::resolve_ref(e, &repo_slug, &ref_name)?;
    let file = crate::git::read_pinned(e, &repo_slug, &commit, &path)?;
    let content = file["content"].as_str().unwrap_or_default();
    let raw: Value = serde_json::from_str(content).map_err(|err| {
        ApiError::validation(format!("intent at {path}@{commit} is not valid JSON: {err}"))
    })?;
    let intent_hash = crate::sot::canonical_hash(&raw);
    let intent = parse_intent(e, &raw)?;

    // Idempotent: same pinned commit + same intent hash already
    // reconciled => no duplicate changeset/ITSM change.
    if pipe["commit"].as_str() == Some(commit.as_str())
        && pipe["intentHash"].as_str() == Some(intent_hash.as_str())
        && pipe["changesetId"].is_string() {
        let cs_id = pipe["changesetId"].as_str().unwrap_or_default().to_string();
        let cs_status = changeset_status(e, &cs_id).unwrap_or_default();
        if cs_status == "stale" {
            // Baseline moved: replan + resubmit the SAME changeset
            // (spine clears the old approval), back to the gate.
            crate::spine::dispatch_as(e, "spine.changeset.plan",
                &json!({"id": cs_id}), ctx.clone())?;
            crate::spine::dispatch_as(e, "spine.changeset.submit",
                &json!({"id": cs_id}), ctx.clone())?;
            crate::itsm::in_tx(e, |e| {
                update_pipeline(e, &pipe_id, &[
                    ("status", json!("awaiting_approval")), ("last_error", Value::Null),
                    ("last_reconciled_at", json!(now_str()))])?;
                journal(e, &pipe_id, "gitops.reconciled", "awaiting_approval",
                        json!({"commit":commit,"intentHash":intent_hash,
                               "changesetId":cs_id,"replannedStale":true}), &ctx.username)?;
                emit(e, ctx, "gitops.awaiting_approval", &pipe_id,
                     json!({"state":"awaiting_approval","commit":commit}));
                Ok(())
            })?;
            let _ = e.audit(&ctx.username, "gitops.reconcile", &pipe_id, "success", "replanned stale");
            let mut out = decorate(e, pipeline_row(e, &pipe_id)?);
            out["idempotent"] = json!(false);
            out["replannedStale"] = json!(true);
            return Ok(out);
        }
        crate::itsm::in_tx(e, |e| {
            update_pipeline(e, &pipe_id, &[("last_reconciled_at", json!(now_str()))])?;
            journal(e, &pipe_id, "gitops.reconciled", pipe["status"].as_str().unwrap_or("idle"),
                    json!({"commit":commit,"intentHash":intent_hash,"idempotent":true}),
                    &ctx.username)
        })?;
        let mut out = decorate(e, pipeline_row(e, &pipe_id)?);
        out["idempotent"] = json!(true);
        return Ok(out);
    }

    // Plan: spine changeset create + plan + submit (deterministic
    // manifest over frozen SoT snapshot/baseline, spine-owned).
    let session_id = s(p, "sessionId").unwrap_or_default();
    let cs = crate::spine::dispatch_as(e, "spine.changeset.create", &json!({
        "title": intent.title, "description": intent.description,
        "driver": intent.driver, "templateRef": intent.template_ref,
        "vars": intent.vars, "secretRefs": intent.secret_refs,
        "maxFailPercent": intent.max_fail, "targets": intent.targets,
        "idempotencyKey": format!("gitops:{pipe_id}:{commit}:{intent_hash}"),
    }), ctx.clone())?;
    let cs_id = cs["id"].as_str().unwrap_or_default().to_string();
    if cs["status"].as_str() == Some("draft") {
        crate::spine::dispatch_as(e, "spine.changeset.plan",
            &json!({"id": cs_id}), ctx.clone())?;
        crate::spine::dispatch_as(e, "spine.changeset.submit",
            &json!({"id": cs_id}), ctx.clone())?;
    }

    // Governance: linked local ITSM change (real itsm internals,
    // caller's session so itsm.change:write is enforced). It
    // starts as a draft; approval is requested/decided through
    // the existing itsm.change.* approval path.
    let itsm = crate::itsm::create_change(e, &json!({
        "sessionId": session_id,
        "title": format!("[gitops:{}] {}", pipe["name"].as_str().unwrap_or_default(), intent.title),
        "description": format!(
            "GitOps local pipeline {} reconciled {}@{} (intent {}). Spine changeset {}.",
            pipe["name"].as_str().unwrap_or_default(), path, commit, intent_hash, cs_id),
        "changeType": "normal",
        "riskLevel": "medium",
        "riskAssessment": format!(
            "Driver {} on {} target(s); spine leases/fencing, max-fail {}%, approval bound to manifest hash.",
            intent.driver, intent.targets.len(), intent.max_fail),
        "impactAssessment": format!(
            "Targets: {}. Baseline gate refuses execution if the SoT changed since plan.",
            intent.targets.iter().filter_map(|t| t["deviceName"].as_str())
                .collect::<Vec<_>>().join(", ")),
        "implementationPlan": format!(
            "Approve spine changeset {cs_id} (SoD) and this change, then gitops.execute runs driver {} on {} target(s).",
            intent.driver, intent.targets.len()),
        "verificationPlan": match &intent.assurance_slug {
            Some(slug) => format!("Assurance check '{slug}' runs after execution; fail/unknown => recovery_required."),
            None => "Spine run outcome recorded; no assurance check configured in intent.".to_string(),
        },
        "backoutPlan": "No blind rollback: on failure the pipeline enters recovery_required; a human reconciles via spine and, if needed, checks.rollback.",
        "noCi": true,
        "noCiReason": "Targets are local SoT devices governed by the spine changeset, not ITSM CIs.",
        "unscheduled": true,
    }))?;
    let itsm_id = itsm["id"].as_str().unwrap_or_default().to_string();

    crate::itsm::in_tx(e, |e| {
        update_pipeline(e, &pipe_id, &[
            ("commit_sha", json!(commit)), ("intent_hash", json!(intent_hash)),
            ("changeset_id", json!(cs_id)), ("itsm_change_id", json!(itsm_id)),
            ("run_id", Value::Null), ("assurance_slug", json!(intent.assurance_slug)),
            ("running_config_json", intent.running_config.clone()),
            ("status", json!("awaiting_approval")), ("verification_json", Value::Null),
            ("last_error", Value::Null), ("last_reconciled_at", json!(now_str()))])?;
        journal(e, &pipe_id, "gitops.reconciled", "awaiting_approval",
                json!({"commit":commit,"intentHash":intent_hash,"changesetId":cs_id,
                       "itsmChangeId":itsm_id,"driver":intent.driver,
                       "targets":intent.targets.len()}), &ctx.username)?;
        emit(e, ctx, "gitops.reconciled", &pipe_id,
             json!({"state":"awaiting_approval","commit":commit,"driver":intent.driver}));
        emit(e, ctx, "gitops.awaiting_approval", &pipe_id,
             json!({"state":"awaiting_approval","commit":commit}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "gitops.reconcile", &pipe_id, "success", &commit);
    let mut out = decorate(e, pipeline_row(e, &pipe_id)?);
    out["idempotent"] = json!(false);
    Ok(out)
}

// ---------------------------------------------------------------- execute / verify
fn execute(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "gitops.execute", crate::spine::PERM_WRITE)?;
    reject_unknown(p, &["id", "name"])?;
    let ident = s(p, "id").or_else(|| s(p, "name"))
        .ok_or_else(|| ApiError::validation("id (or name) required"))?;
    let pipe = pipeline_row(e, &ident)?;
    let pipe_id = pipe["id"].as_str().unwrap_or_default().to_string();
    let cs_id = pipe["changesetId"].as_str().map(|x| x.to_string())
        .ok_or_else(|| ApiError::conflict(
            "pipeline has no changeset; run gitops.reconcile first"))?;
    let cs_status = changeset_status(e, &cs_id).unwrap_or_default();
    if cs_status != "approved" {
        return Err(ApiError::conflict(format!(
            "gitops.execute refused: spine changeset is '{cs_status}', not approved \
             (approve via spine.changeset.approve by a different user with spine:approve)")));
    }
    let itsm_id = pipe["itsmChangeId"].as_str().map(|x| x.to_string())
        .ok_or_else(|| ApiError::conflict(
            "pipeline has no linked ITSM change; run gitops.reconcile first"))?;
    let itsm = itsm_state(e, &itsm_id).unwrap_or(Value::Null);
    if itsm["approvalState"].as_str() != Some("approved") {
        return Err(ApiError::conflict(format!(
            "gitops.execute refused: local ITSM change {} approval is '{}', not approved \
             (itsm.change.requestApproval + decideApproval)",
            itsm["number"].as_str().unwrap_or(&itsm_id),
            itsm["approvalState"].as_str().unwrap_or("unknown"))));
    }
    // Running-config-in-Git (#82): pre-change snapshot FIRST.
    // Fail closed: if the pre snapshot cannot be fetched/committed,
    // the device change does not run at all.
    let snapshot_enabled = pipe["runningConfig"]["enabled"].as_bool().unwrap_or(false);
    let itsm_number = itsm["number"].as_str().unwrap_or(&itsm_id).to_string();
    let mut snapshot = json!({"enabled": snapshot_enabled,
        "path": pipe["runningConfig"]["path"]});
    let targets: Vec<Value> = {
        let mut st = e.conn.prepare(
            "SELECT device_name,payload_json FROM spine_targets WHERE changeset_id=?1 ORDER BY wave,seq")?;
        let rows = st.query_map(params![cs_id], |r| {
            Ok(json!({"deviceName":r.get::<_,String>(0)?,
                "payload":serde_json::from_str::<Value>(&r.get::<_,String>(1)?).unwrap_or(Value::Null)}))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if snapshot_enabled {
        if !ctx.has(crate::relay::PERM_RELAY_SUBMIT) {
            return Err(ApiError::denied(
                "gitops.execute with runningConfig enabled requires relay:submit (config.fetch snapshot)"));
        }
        match snapshot_phase(e, &ctx, &pipe, "pre", &targets, &itsm_number) {
            Ok(pre) => {
                snapshot["pre"] = pre;
                let mut stored = pipe["runningConfig"].clone();
                stored["pre"] = snapshot["pre"].clone();
                crate::itsm::in_tx(e, |e| {
                    update_pipeline(e, &pipe_id, &[("running_config_json", stored)])?;
                    journal(e, &pipe_id, "gitops.running_config.pre", "awaiting_approval",
                            snapshot["pre"].clone(), &ctx.username)
                })?;
            }
            Err(err) => {
                snapshot["pre"] = json!({"state":"unknown","error":err.message,
                    "note":"pre-change snapshot failed; device change NOT executed"});
                let mut stored = pipe["runningConfig"].clone();
                stored["pre"] = snapshot["pre"].clone();
                let verification = json!({"state":"unknown","source":"running-config-pre",
                    "runningConfig":snapshot,
                    "note":"pre-change running-config snapshot failed; nothing executed, recovery_required"});
                crate::itsm::in_tx(e, |e| {
                    update_pipeline(e, &pipe_id, &[
                        ("status", json!("recovery_required")),
                        ("verification_json", verification.clone()),
                        ("running_config_json", stored),
                        ("last_error", json!(err.message))])?;
                    journal(e, &pipe_id, "gitops.recovery_required", "recovery_required",
                            verification, &ctx.username)?;
                    emit(e, &ctx, "gitops.recovery_required", &pipe_id,
                         json!({"state":"recovery_required","phase":"running-config-pre"}));
                    Ok(())
                })?;
                let _ = e.audit(&ctx.username, "gitops.execute", &pipe_id, "failure",
                                "running-config pre snapshot failed; not executed");
                return Ok(decorate(e, pipeline_row(e, &pipe_id)?));
            }
        }
    }
    // Execute through the spine (leases/fences/journal/driver).
    let run = crate::spine::dispatch_as(e, "spine.run.start", &json!({
        "changesetId": cs_id,
        "idempotencyKey": format!("gitops-run:{cs_id}"),
    }), ctx.clone())?;
    let run_id = run["id"].as_str().unwrap_or_default().to_string();
    let run_status = run["status"].as_str().unwrap_or_default().to_string();

    // Verify: assurance verdict when configured; otherwise record
    // the spine outcome plainly (not a check pass).
    let session_id = s(p, "sessionId").unwrap_or_default();
    let (verification, status) = if run_status != "completed" {
        (json!({"state":"failed","source":"spine-run","runStatus":run_status,
                "note":"run did not complete; recovery_required, never blind rollback"}),
         "recovery_required")
    } else if let Some(slug) = pipe["assuranceSlug"].as_str() {
        match crate::assurance::dispatch(e, "assurance.run",
            &json!({"sessionId": session_id, "id": slug, "origin": "gitops"})) {
            Ok(check) => {
                let verdict = check["verdict"].as_str().unwrap_or("unknown").to_string();
                let st = if verdict == "pass" { "completed" } else { "recovery_required" };
                (json!({"state":verdict,"source":"assurance","slug":slug,
                        "assuranceRunId":check["id"],"runStatus":run_status}), st)
            }
            Err(err) => (json!({"state":"unknown","source":"assurance","slug":slug,
                                "error":err.message,"runStatus":run_status,
                                "note":"configured check could not run; unknown is never a pass"}),
                         "recovery_required"),
        }
    } else {
        (json!({"state":"not-configured","source":"spine-run","runStatus":run_status,
                "note":"no assurance check in intent; spine run completed only"}),
         "completed")
    };
    // Post-change snapshot: fetch + commit the new running
    // config. Failure here means the change may have applied but
    // Git does not hold its config: unknown => recovery_required,
    // never completed, never blind rollback.
    let (mut verification, mut status) = (verification, status);
    if snapshot_enabled {
        match snapshot_phase(e, &ctx, &pipe, "post", &targets, &itsm_number) {
            Ok(post) => { snapshot["post"] = post; }
            Err(err) => {
                snapshot["post"] = json!({"state":"unknown","error":err.message,
                    "note":"post-change snapshot failed; Git may not hold current device config"});
                status = "recovery_required";
            }
        }
        verification["runningConfig"] = snapshot.clone();
    }
    let mut stored_cfg = pipe["runningConfig"].clone();
    if snapshot_enabled {
        stored_cfg["pre"] = snapshot["pre"].clone();
        stored_cfg["post"] = snapshot["post"].clone();
    }
    crate::itsm::in_tx(e, |e| {
        update_pipeline(e, &pipe_id, &[
            ("run_id", json!(run_id)), ("status", json!(status)),
            ("verification_json", verification.clone()),
            ("running_config_json", stored_cfg),
            ("last_error", Value::Null)])?;
        journal(e, &pipe_id, "gitops.executed", status,
                json!({"runId":run_id,"runStatus":run_status,
                       "verification":verification}), &ctx.username)?;
        emit(e, &ctx, "gitops.executed", &pipe_id,
             json!({"state":status,"runStatus":run_status}));
        if status == "completed" {
            emit(e, &ctx, "gitops.verified", &pipe_id,
                 json!({"state":"completed","runStatus":run_status}));
        } else {
            emit(e, &ctx, "gitops.recovery_required", &pipe_id,
                 json!({"state":"recovery_required","runStatus":run_status}));
        }
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "gitops.execute", &pipe_id,
                    if status == "completed" { "success" } else { "failure" }, &run_id);
    let mut out = decorate(e, pipeline_row(e, &pipe_id)?);
    out["run"] = run;
    Ok(out)
}

fn status(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "gitops.status", crate::spine::PERM_READ)?;
    reject_unknown(p, &["id", "name"])?;
    let ident = s(p, "id").or_else(|| s(p, "name"))
        .ok_or_else(|| ApiError::validation("id (or name) required"))?;
    let pipe = decorate(e, pipeline_row(e, &ident)?);
    let pipe_id = pipe["id"].as_str().unwrap_or_default().to_string();
    let mut st = e.conn.prepare(
        "SELECT event,state,payload_json,actor,created_at FROM gitops_events \
         WHERE pipeline_id=?1 ORDER BY rowid DESC LIMIT 50")?;
    let events: Vec<Value> = st.query_map(params![pipe_id], |r| {
        Ok(json!({"event":r.get::<_,String>(0)?,"state":r.get::<_,String>(1)?,
            "payload":serde_json::from_str::<Value>(&r.get::<_,String>(2)?).unwrap_or(Value::Null),
            "actor":r.get::<_,String>(3)?,"createdAt":r.get::<_,String>(4)?}))
    })?.collect::<Result<Vec<_>, _>>()?;
    let mut out = pipe;
    out["events"] = json!(events);
    Ok(out)
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "gitops.pipeline.create" => pipeline_create(e, p),
        "gitops.pipeline.list" => pipeline_list(e, p),
        "gitops.pipeline.get" => {
            require(e, p, method, crate::spine::PERM_READ)?;
            reject_unknown(p, &["id", "name"])?;
            let ident = s(p, "id").or_else(|| s(p, "name"))
                .ok_or_else(|| ApiError::validation("id (or name) required"))?;
            Ok(decorate(e, pipeline_row(e, &ident)?))
        }
        "gitops.reconcile" => reconcile(e, p),
        "gitops.execute" => execute(e, p),
        "gitops.status" => status(e, p),
        _ => Err(ApiError::validation("unknown gitops method")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_config_defaults_on_for_relay_apply_only() {
        assert_eq!(parse_running_config(None, "relay-apply").unwrap()["enabled"], true);
        assert_eq!(parse_running_config(None, "noop").unwrap()["enabled"], false);
        assert_eq!(parse_running_config(Some(&json!(false)), "relay-apply").unwrap()["enabled"], false);
        assert_eq!(parse_running_config(Some(&json!({"enabled":true})), "noop").unwrap()["path"],
                   DEFAULT_RUNNING_CONFIG_PATH);
        assert!(parse_running_config(Some(&json!({"path":"devices/running.txt"})), "noop").is_err());
        assert!(parse_running_config(Some(&json!({"bogus":1})), "noop").is_err());
        assert!(parse_running_config(Some(&json!({"path":"../{device}.txt"})), "noop").is_err());
    }

    #[test]
    fn snapshot_path_substitutes_and_validates() {
        assert_eq!(snapshot_path(DEFAULT_RUNNING_CONFIG_PATH, "switch1").unwrap(),
                   "devices/switch1/running-config.txt");
        assert!(snapshot_path(DEFAULT_RUNNING_CONFIG_PATH, "../etc").is_err());
        assert!(snapshot_path(DEFAULT_RUNNING_CONFIG_PATH, "a/b").is_err());
    }

    #[test]
    fn redact_config_strips_credential_values() {
        let cfg = "hostname switch1\nusername molecule privilege 15 secret sha512 $6$rounds=5000$abcdefgh$ijklmnopqrstuvwxyz0123456789ABCDEFGHIJ\nsnmp-server user molecule netops v3 auth sha AuthPass123 priv aes PrivPass123\nsnmp-server community PublicString123 ro\ninterface Ethernet1\n description uplink\n";
        let (out, n) = redact_config(cfg);
        assert_eq!(n, 3, "{out}");
        assert!(out.contains("hostname switch1"));
        assert!(out.contains("description uplink"));
        for secret in ["$6$rounds", "AuthPass123", "PrivPass123", "PublicString123"] {
            assert!(!out.contains(secret), "leaked {secret} in {out}");
        }
        assert!(!crate::secret_scan::value_looks_secret(&out));
        assert!(!out.lines().any(crate::secret_scan::value_looks_secret), "{out}");
    }
}
