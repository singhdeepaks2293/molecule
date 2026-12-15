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

const COLS: &str = "id,name,repo_id,repo_slug,path,ref_name,commit_sha,intent_hash,changeset_id,itsm_change_id,run_id,assurance_slug,status,verification_json,last_error,created_by,created_at,updated_at,last_reconciled_at,version,running_config_json,scenario_json";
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
        "runningConfig":r.get::<_,Option<String>>(20)?.and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null),
        "scenario":r.get::<_,Option<String>>(21)?.and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null)}))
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
        "SELECT number,lifecycle_state,approval_state,verification_state,version FROM itsm_changes WHERE id=?1",
        params![id], |r| Ok(json!({"id":id,"number":r.get::<_,String>(0)?,
            "lifecycleState":r.get::<_,String>(1)?,"approvalState":r.get::<_,String>(2)?,
            "verificationState":r.get::<_,String>(3)?,"version":r.get::<_,i64>(4)?})))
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
    // #94: last OPA policy decision (shadow/enforce) for the GUI.
    pipe["policy"] = e.conn.query_row(
        "SELECT payload_json FROM gitops_events WHERE pipeline_id=?1          AND event='gitops.policy.decision' ORDER BY rowid DESC LIMIT 1",
        params![pipe["id"].as_str().unwrap_or_default()],
        |r| r.get::<_, String>(0))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null);
    if let Some(pr_id) = pipe["scenario"]["pr"]["id"].as_str().map(|x| x.to_string()) {
        if let Ok(pr) = e.conn.query_row(
            "SELECT number,source_branch,target_branch,title,state,head_commit,merge_commit,created_by,created_at,closed_at FROM gitops_prs WHERE id=?1",
            params![pr_id], |r| Ok(json!({"id":pr_id,"number":r.get::<_,i64>(0)?,
                "sourceBranch":r.get::<_,String>(1)?,"targetBranch":r.get::<_,String>(2)?,
                "title":r.get::<_,String>(3)?,"state":r.get::<_,String>(4)?,
                "headCommit":r.get::<_,Option<String>>(5)?,"mergeCommit":r.get::<_,Option<String>>(6)?,
                "createdBy":r.get::<_,String>(7)?,"createdAt":r.get::<_,String>(8)?,
                "closedAt":r.get::<_,Option<String>>(9)?}))) {
            let mut pr = pr;
            if let Ok(mut st) = e.conn.prepare(
                "SELECT author,body,created_at FROM gitops_pr_comments WHERE pr_id=?1 ORDER BY rowid") {
                if let Ok(rows) = st.query_map(params![pr_id], |r| Ok(json!(
                    {"author":r.get::<_,String>(0)?,"body":r.get::<_,String>(1)?,
                     "createdAt":r.get::<_,String>(2)?}))) {
                    pr["comments"] = json!(rows.collect::<Result<Vec<_>,_>>().unwrap_or_default());
                }
            }
            pipe["pr"] = pr;
        }
    }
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

/// #95: when Molecule itself commits to the branch a pipeline
/// watches (running-config snapshot, scenario merge), advance the
/// stored commit_sha to that commit. Otherwise HEAD moves past the
/// reconciled commit while the intent file is unchanged, and the
/// next reconcile falls through the commit+hash idempotency check
/// and creates a duplicate changeset/ITSM change (or, for the VLAN
/// scenario, errors on the SoT conflict gate). Only the watched
/// branch counts: a pipeline pinned to a tag/SHA keeps its pinned
/// commit (snapshots land on main, reconcile still resolves the
/// pin). HEAD watches the default branch snapshot_phase uses.
fn advance_commit_sha(e: &Engine, pipe: &Value, branch: &str, commit: &str)
    -> Result<(), ApiError> {
    let ref_name = pipe["ref"].as_str().unwrap_or("main");
    if ref_name == branch || (ref_name == "HEAD" && branch == "main") {
        update_pipeline(e, pipe["id"].as_str().unwrap_or_default(),
            &[("commit_sha", json!(commit))])?;
    }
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
    /// #82 Part 3 add-user-vlan scenario (allocation/schedule),
    /// None for ordinary intents.
    scenario: Option<Value>,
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
        "runningConfig", "kind", "device", "tag", "vlanRange",
        "scheduledStart", "scheduledEnd", "endpointId", "ciId"];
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
    let kind = s(raw, "kind");
    if let Some(k) = &kind {
        if k != "add-user-vlan" {
            return Err(ApiError::validation(format!(
                "intent kind '{k}' unknown; supported kind is add-user-vlan")));
        }
    }
    let driver = s(raw, "driver")
        .unwrap_or_else(|| if kind.is_some() { "relay-apply".into() } else { "noop".into() });
    if kind.is_some() && driver != "relay-apply" {
        return Err(ApiError::validation(
            "add-user-vlan intent driver must be relay-apply (local Relay typed op)"));
    }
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
    if kind.is_none() && (raw_targets.is_empty() || raw_targets.len() > 500) {
        return Err(ApiError::validation("intent targets must be 1..=500 device names"));
    }
    if kind.is_some() && !raw_targets.is_empty() {
        return Err(ApiError::validation(
            "add-user-vlan intent names one device via device, not targets"));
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
    if kind.is_some() && running_config["enabled"].as_bool() != Some(true) {
        return Err(ApiError::validation(
            "add-user-vlan intent requires runningConfig enabled (running config merged to main)"));
    }
    let mut scenario = None;
    if kind.is_some() {
        let (sc, target) = parse_vlan_scenario(e, raw)?;
        scenario = Some(sc);
        targets.push(target);
    }
    Ok(Intent {
        title, description: s(raw, "description"), driver, targets, vars,
        secret_refs: raw.get("secretRefs").cloned().unwrap_or_else(|| json!([])),
        template_ref: s(raw, "templateRef"), max_fail, assurance_slug,
        running_config, scenario,
    })
}


/// #82 Part 3 allocation policy: user-VLAN range 10-20, tag `ull`
/// deterministically allocates VLAN 15. Any other tag, a range not
/// containing the allocation, or a device not carrying the tag in
/// the local SoT (NetBox stand-in) fails closed. Prefix scheme is
/// deterministic: 10.0.<vlan>.0/24, gateway 10.0.<vlan>.1.
fn allocate_user_vlan(tag: &str, range: (i64, i64)) -> Result<i64, ApiError> {
    if range.0 < 10 || range.1 > 20 || range.0 > range.1 {
        return Err(ApiError::validation(
            "intent vlanRange must be within user-VLAN range 10-20"));
    }
    let vid = match tag {
        "ull" => 15,
        other => return Err(ApiError::validation(format!(
            "no user-VLAN allocation policy for tag '{other}' (known: ull -> 15); refusing"))),
    };
    if vid < range.0 || vid > range.1 {
        return Err(ApiError::validation(format!(
            "allocated user VLAN {vid} for tag '{tag}' is outside intent vlanRange {}-{}",
            range.0, range.1)));
    }
    Ok(vid)
}

fn parse_vlan_scenario(e: &Engine, raw: &Value) -> Result<(Value, Value), ApiError> {
    let device = req(raw, "device")?;
    let tag = req(raw, "tag")?;
    let range = match raw.get("vlanRange") {
        None => (10, 20),
        Some(Value::Array(a)) if a.len() == 2 => (
            a[0].as_i64().ok_or_else(|| ApiError::validation("vlanRange must be [min,max] integers"))?,
            a[1].as_i64().ok_or_else(|| ApiError::validation("vlanRange must be [min,max] integers"))?),
        _ => return Err(ApiError::validation("intent vlanRange must be [min,max]")),
    };
    let vid = allocate_user_vlan(&tag, range)?;
    let start = req(raw, "scheduledStart")?;
    let end = req(raw, "scheduledEnd")?;
    let start_t = chrono::DateTime::parse_from_rfc3339(&start)
        .map_err(|_| ApiError::validation("scheduledStart must be RFC3339"))?;
    let end_t = chrono::DateTime::parse_from_rfc3339(&end)
        .map_err(|_| ApiError::validation("scheduledEnd must be RFC3339"))?;
    if end_t <= start_t {
        return Err(ApiError::validation("scheduledEnd must be after scheduledStart"));
    }
    let (device_id, device_name) = resolve_device(e, &device)?;
    let site_id: String = e.conn.query_row(
        "SELECT site_id FROM sot_devices WHERE id=?1", params![device_id],
        |r| r.get(0))?;
    // Device must carry the tag in local SoT (NetBox tag stand-in).
    let tagged: i64 = e.conn.query_row(
        "SELECT COUNT(*) FROM sot_tag_links l JOIN sot_tags t ON t.id=l.tag_id \
         WHERE l.entity_type='device' AND l.entity_id=?1 AND t.slug=?2",
        params![device_id, tag], |r| r.get(0))?;
    if tagged == 0 {
        return Err(ApiError::validation(format!(
            "device '{device_name}' does not carry tag '{tag}' in local SoT; refusing allocation")));
    }
    let vlan_name = format!("user-vlan-{vid}-{tag}");
    let prefix = format!("10.0.{vid}.0/24");
    let gateway = format!("10.0.{vid}.1");
    let mut payload = json!({"apply":{"mode":"real","canary":true,"ops":[
        {"op":"add_vlan","vlanId":vid,"name":vlan_name,"gateway":gateway}]}});
    if let Some(ci) = s(raw, "ciId") { payload["ciId"] = json!(ci); }
    if let Some(ep) = s(raw, "endpointId") { payload["endpointId"] = json!(ep); }
    let scenario = json!({"kind":"add-user-vlan","device":device_name,
        "deviceId":device_id,"siteId":site_id,"tag":tag,
        "vlanRange":[range.0,range.1],"vlanId":vid,"vlanName":vlan_name,
        "prefix":prefix,"gateway":gateway,
        "scheduledStart":start,"scheduledEnd":end,
        "ciId":s(raw,"ciId"),"endpointId":s(raw,"endpointId"),
        "state":"intent-raised",
        "localMapping":{"netbox":"local SoT sot_vlans/sot_prefixes (draft=reserved/inactive -> active)",
            "serviceNow":"local ITSM change (scheduled -> in-execution/implement -> executed -> verified -> closed)",
            "pr":"built-in Git branch + gitops_prs PR-lite with comments",
            "awx":"rendered Cisco config + Ansible playbook artifacts in PR branch; push via Relay add_vlan typed op"}});
    let target = json!({"deviceId":device_id,"deviceName":device_name,
        "wave":1,"payload":payload});
    Ok((scenario, target))
}

/// Rendered Cisco (IOS-XE/Catalyst) config artifact for the PR.
fn render_cisco_vlan_config(sc: &Value) -> String {
    format!("! #82 add-user-vlan rendered Cisco config (local artifact; push via Relay typed op)\n\
        ! device {} tag {} ticket-pending\nvlan {}\n name {}\nexit\ninterface Vlan{}\n description {}\n ip address {} 255.255.255.0\n no shutdown\nexit\n",
        sc["device"].as_str().unwrap_or_default(), sc["tag"].as_str().unwrap_or_default(),
        sc["vlanId"], sc["vlanName"].as_str().unwrap_or_default(), sc["vlanId"],
        sc["vlanName"].as_str().unwrap_or_default(), sc["gateway"].as_str().unwrap_or_default())
}
/// Rendered Ansible playbook artifact (AWX stand-in; not executed
/// by AWX locally — Relay typed op performs the push).
fn render_vlan_playbook(sc: &Value) -> String {
    format!("---\n# #82 add-user-vlan (AWX stand-in artifact; local push is Relay add_vlan typed op)\n\
        - name: Add user VLAN {} on {}\n  hosts: {}\n  gather_facts: false\n  tasks:\n    \
        - name: Configure user VLAN and SVI\n      cisco.ios.ios_config:\n        lines:\n          \
        - vlan {}\n          - name {}\n          - interface Vlan{}\n          \
        - ip address {} 255.255.255.0\n          - no shutdown\n",
        sc["vlanId"], sc["device"].as_str().unwrap_or_default(),
        sc["device"].as_str().unwrap_or_default(), sc["vlanId"],
        sc["vlanName"].as_str().unwrap_or_default(), sc["vlanId"],
        sc["gateway"].as_str().unwrap_or_default())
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
    // #95: a committed snapshot advanced the watched branch;
    // track it so re-reconcile stays idempotent. Unchanged =
    // no commit created, HEAD did not move by our hand: leave
    // commit_sha alone (an external commit must still reconcile).
    if out["state"].as_str() == Some("committed") {
        if let Some(commit) = out["commit"].as_str() {
            advance_commit_sha(e, pipe, branch, commit)?;
        }
    }
    out["phase"] = json!(phase);
    out["devices"] = json!(per_device);
    out["at"] = json!(now_str());
    Ok(out)
}


/// Scenario reconcile side-effects: reserve VLAN+prefix inactive
/// (SoT status draft) and open PR-lite on an intent branch with
/// rendered Cisco config + Ansible playbook artifacts and the
/// ticket/VLAN/prefix comment. Returns enriched scenario JSON.
fn scenario_setup(e: &Engine, ctx: &SessionCtx, pipe: &Value, sc: &Value,
                  itsm_id: &str, itsm_number: &str, intent_raw: &Value,
                  intent_hash: &str) -> Result<Value, ApiError> {
    let now = now_str();
    let vlan_row_id = uuid::Uuid::new_v4().to_string();
    let prefix_row_id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO sot_vlans(id,site_id,vid,name,status,description,version,created_at,created_by,updated_at,updated_by) VALUES(?1,?2,?3,?4,'draft',?5,1,?6,?7,?6,?7)",
            params![vlan_row_id, sc["siteId"].as_str(), sc["vlanId"].as_i64(),
                sc["vlanName"].as_str(),
                format!("reserved inactive by gitops {} ticket {}", pipe["name"].as_str().unwrap_or_default(), itsm_number),
                now, ctx.username])?;
        e.conn.execute(
            "INSERT INTO sot_prefixes(id,cidr,site_id,vlan_id,role,status,description,version,created_at,created_by,updated_at,updated_by) VALUES(?1,?2,?3,?4,'user-vlan','draft',?5,1,?6,?7,?6,?7)",
            params![prefix_row_id, sc["prefix"].as_str(), sc["siteId"].as_str(),
                vlan_row_id,
                format!("reserved inactive by gitops {} ticket {}", pipe["name"].as_str().unwrap_or_default(), itsm_number),
                now, ctx.username])?;
        Ok(())
    })?;
    let device = sc["device"].as_str().unwrap_or_default();
    // Pin baseline: main head + baseline running config BEFORE
    // scenario. Rollback/diff use this pinned SHA, never HEAD~1.
    let baseline_path = format!("devices/{device}/running-config.txt");
    let (baseline_commit, baseline_exists) = match crate::git::resolve_ref(
        e, pipe["repo"].as_str().unwrap_or_default(), "main") {
        Ok((_, _, head)) => {
            let exists = crate::git::read_pinned(e,
                pipe["repo"].as_str().unwrap_or_default(), &head, &baseline_path).is_ok();
            (Some(head), exists)
        }
        Err(_) => (None, false),
    };
    let branch = format!("intent/{}-vlan{}-{}", device, sc["vlanId"],
        &intent_hash[..8.min(intent_hash.len())]);
    let files = vec![
        json!({"path": format!("config/{device}.cisco.cfg"),
               "content": render_cisco_vlan_config(sc)}),
        json!({"path": "playbooks/add-user-vlan.yml",
               "content": render_vlan_playbook(sc)}),
        json!({"path": pipe["path"].as_str().unwrap_or("intent.json"),
               "content": serde_json::to_string_pretty(intent_raw).unwrap_or_default()}),
    ];
    let commit = crate::git::consumer_commit_system(e, &crate::git::ConsumerCommit {
        repo_ident: pipe["repo"].as_str().unwrap_or_default().to_string(),
        branch: branch.clone(),
        message: format!("gitops({}): add user VLAN {} on {} ({})",
            pipe["name"].as_str().unwrap_or_default(), sc["vlanId"], device, itsm_number),
        files,
        consumer_kind: Some("gitops-pr".to_string()),
        consumer_id: Some(pipe["id"].as_str().unwrap_or_default().to_string()),
        source_version: None,
    })?;
    let pr_id = uuid::Uuid::new_v4().to_string();
    let comment = format!(
        "Ticket {itsm_number} (local ITSM, ServiceNow stand-in): add user VLAN {} ({}) on {} tag {}. \
         Prefix {} gateway {} reserved in local SoT (NetBox stand-in) as draft/inactive. \
         Scheduled {} to {}. Rendered Cisco config + Ansible playbook on this branch; \
         local push at implement time via Relay add_vlan typed op (AWX stand-in). \
         Baseline running config {} pinned at commit {} (diff/rollback target; not HEAD~1).",
        sc["vlanId"], sc["vlanName"].as_str().unwrap_or_default(), device,
        sc["tag"].as_str().unwrap_or_default(), sc["prefix"].as_str().unwrap_or_default(),
        sc["gateway"].as_str().unwrap_or_default(),
        sc["scheduledStart"].as_str().unwrap_or_default(),
        sc["scheduledEnd"].as_str().unwrap_or_default(),
        baseline_path,
        baseline_commit.as_deref().unwrap_or("MISSING"));
    let pr_number: i64 = crate::itsm::in_tx(e, |e| {
        let n: i64 = e.conn.query_row(
            "SELECT COALESCE(MAX(number),0)+1 FROM gitops_prs", [], |r| r.get(0))?;
        e.conn.execute(
            "INSERT INTO gitops_prs(id,number,pipeline_id,repo_slug,source_branch,target_branch,title,state,head_commit,created_by,created_at) VALUES(?1,?2,?3,?4,?5,'main',?6,'open',?7,?8,?9)",
            params![pr_id, n, pipe["id"].as_str(), pipe["repo"].as_str(), branch,
                format!("Add user VLAN {} on {}", sc["vlanId"], device),
                commit["commit"].as_str(), ctx.username, now_str()])?;
        e.conn.execute(
            "INSERT INTO gitops_pr_comments(id,pr_id,author,body,created_at) VALUES(?1,?2,?3,?4,?5)",
            params![uuid::Uuid::new_v4().to_string(), pr_id, ctx.username, comment, now_str()])?;
        Ok(n)
    })?;
    let mut out = sc.clone();
    out["state"] = json!("reserved-inactive");
    out["reservation"] = json!({"vlanRowId":vlan_row_id,"prefixRowId":prefix_row_id,
        "status":"draft","meaning":"reserved/inactive in local SoT"});
    out["pr"] = json!({"id":pr_id,"number":pr_number,"sourceBranch":branch,
        "targetBranch":"main","state":"open","headCommit":commit["commit"]});
    out["itsm"] = json!({"id":itsm_id,"number":itsm_number});
    out["baseline"] = json!({"path":baseline_path,"commit":baseline_commit,
        "exists":baseline_exists,
        "note":"pinned baseline SHA for git diff + rollback; HEAD~1 is not relied on"});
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

    // #94 OPA policy check (shadow default: logged, not blocked;
    // enforce: deny fails closed before anything is created).
    let target_names: Vec<String> = intent.targets.iter()
        .filter_map(|t| t["deviceName"].as_str().map(|x| x.to_string()))
        .collect();
    let policy_input = policy_input("reconcile", &intent.driver,
        &target_names, intent.scenario.as_ref());
    let (policy_decision, policy_summary) = policy_check(
        e, ctx, &pipe_id, "reconcile", &policy_input, None)?;

    // Scenario conflict gate (fail closed before creating
    // anything): VLAN/prefix already present in local SoT in ANY
    // state (active or reserved by another intent) refuses.
    if let Some(sc) = &intent.scenario {
        let existing_vlan: i64 = e.conn.query_row(
            "SELECT COUNT(*) FROM sot_vlans WHERE site_id=?1 AND vid=?2",
            params![sc["siteId"].as_str(), sc["vlanId"].as_i64()], |r| r.get(0))?;
        if existing_vlan > 0 {
            return Err(ApiError::conflict(format!(
                "user VLAN {} already exists/reserved in local SoT for this site; refusing duplicate allocation",
                sc["vlanId"])));
        }
        let existing_prefix: i64 = e.conn.query_row(
            "SELECT COUNT(*) FROM sot_prefixes WHERE cidr=?1",
            params![sc["prefix"].as_str()], |r| r.get(0))?;
        if existing_prefix > 0 {
            return Err(ApiError::conflict(format!(
                "prefix {} already exists/reserved in local SoT; refusing duplicate allocation",
                sc["prefix"].as_str().unwrap_or_default())));
        }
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
    // Scenario: plan AFTER reservation (below) so the frozen SoT
    // baseline includes the draft VLAN/prefix; planning first
    // would make approval fail STALE_BASELINE.
    if cs["status"].as_str() == Some("draft") && intent.scenario.is_none() {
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
        "unscheduled": intent.scenario.is_none(),
        "scheduledStart": intent.scenario.as_ref().map(|sc| sc["scheduledStart"].clone()).unwrap_or(Value::Null),
        "scheduledEnd": intent.scenario.as_ref().map(|sc| sc["scheduledEnd"].clone()).unwrap_or(Value::Null),
        "windowTimezone": if intent.scenario.is_some() { json!("UTC") } else { Value::Null },
        "steps": if intent.scenario.is_some() { json!([
            {"title":"Reserve VLAN/prefix inactive in local SoT","action":"reserve","expectedOutcome":"draft reservation"},
            {"title":"Push add_vlan via Relay at scheduled time","action":"apply","expectedOutcome":"VLAN active on device"},
            {"title":"Activate SoT, merge running config, close PR/ticket","action":"verify","expectedOutcome":"active + merged + closed"}]) } else { json!([]) },
    }))?;
    let itsm_id = itsm["id"].as_str().unwrap_or_default().to_string();
    let itsm_number = itsm["number"].as_str().unwrap_or_default().to_string();
    let scenario_json = match &intent.scenario {
        Some(sc) => {
            let out = scenario_setup(e, ctx, pipe, sc, &itsm_id,
                &itsm_number, &raw, &intent_hash)?;
            pr_comment(e, &out, &ctx.username, &policy_summary);
            if cs["status"].as_str() == Some("draft") {
                crate::spine::dispatch_as(e, "spine.changeset.plan",
                    &json!({"id": cs_id}), ctx.clone())?;
                crate::spine::dispatch_as(e, "spine.changeset.submit",
                    &json!({"id": cs_id}), ctx.clone())?;
            }
            Some(out)
        }
        None => None,
    };

    crate::itsm::in_tx(e, |e| {
        update_pipeline(e, &pipe_id, &[
            ("commit_sha", json!(commit)), ("intent_hash", json!(intent_hash)),
            ("changeset_id", json!(cs_id)), ("itsm_change_id", json!(itsm_id)),
            ("run_id", Value::Null), ("assurance_slug", json!(intent.assurance_slug)),
            ("running_config_json", intent.running_config.clone()),
            ("scenario_json", scenario_json.clone().unwrap_or(Value::Null)),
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
    out["policy"] = policy_decision;
    Ok(out)
}

// ---------------------------------------------------------------- execute / verify
fn pr_comment(e: &Engine, sc: &Value, author: &str, body: &str) {
    if let Some(pr_id) = sc["pr"]["id"].as_str() {
        let _ = e.conn.execute(
            "INSERT INTO gitops_pr_comments(id,pr_id,author,body,created_at) VALUES(?1,?2,?3,?4,?5)",
            params![uuid::Uuid::new_v4().to_string(), pr_id, author, body, now_str()]);
    }
}
fn diff_lines(baseline: &str, current: &str) -> Value {
    let base: Vec<&str> = baseline.lines().collect();
    let cur: Vec<&str> = current.lines().collect();
    json!({"added": cur.iter().filter(|l| !base.contains(l)).collect::<Vec<_>>(),
           "removed": base.iter().filter(|l| !cur.contains(l)).collect::<Vec<_>>()})
}
fn baseline_content(e: &Engine, pipe: &Value, sc: &Value) -> Result<(String, String), String> {
    let repo = pipe["repo"].as_str().unwrap_or_default();
    let path = sc["baseline"]["path"].as_str()
        .map(|x| x.to_string())
        .unwrap_or_else(|| format!("devices/{}/running-config.txt",
            sc["device"].as_str().unwrap_or_default()));
    let commit = match sc["baseline"]["commit"].as_str() {
        Some(c) => c.to_string(),
        None => crate::git::resolve_ref(e, repo, "main")
            .map(|(_, _, h)| h).map_err(|err| err.message)?,
    };
    let file = crate::git::read_pinned(e, repo, &commit, &path)
        .map_err(|_| format!("baseline running config {path} missing at pinned commit {commit}"))?;
    Ok((commit, file["content"].as_str().unwrap_or_default().to_string()))
}

// ---------------------------------------------------------------- policy (#94)
/// Build the (secret-free) OPA policy input for a phase.
fn policy_input(phase: &str, driver: &str, target_names: &[String],
                scenario: Option<&Value>) -> Value {
    let epoch = |v: &Value| v.as_str()
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map(|d| d.timestamp()).unwrap_or(0);
    let scenario_json = match scenario {
        Some(sc) => json!({"device":sc["device"],"tag":sc["tag"],
            "vlanId":sc["vlanId"],"vlanRange":sc["vlanRange"],
            "prefix":sc["prefix"],"gateway":sc["gateway"],
            "scheduledStart":sc["scheduledStart"],
            "scheduledEnd":sc["scheduledEnd"],
            "scheduledStartEpoch":epoch(&sc["scheduledStart"]),
            "scheduledEndEpoch":epoch(&sc["scheduledEnd"])}),
        None => Value::Null,
    };
    let config_lines: Vec<String> = match scenario {
        Some(sc) => render_cisco_vlan_config(sc).lines()
            .map(|l| l.to_string()).collect(),
        None => Vec::new(),
    };
    json!({"phase":phase,"driver":driver,
        "targetCount":target_names.len(),"targets":target_names,
        "scenario":scenario_json,"configLines":config_lines,
        "nowEpoch":chrono::Utc::now().timestamp()})
}
/// Evaluate policy, journal the decision (+ PR comment when a PR
/// exists), then gate by mode: shadow logs only, enforce denies
/// fail-closed before any push. Hard gates in this file are
/// unchanged; policy can only make rules stricter.
fn policy_check(e: &Engine, ctx: &SessionCtx, pipe_id: &str, phase: &str,
                input: &Value, scenario: Option<&Value>)
    -> Result<(Value, String), ApiError> {
    let cfg = crate::policy::config(e);
    let decision = crate::policy::evaluate(&cfg.bundle, input);
    let decision_json = decision.to_json(&cfg, phase, input);
    let summary = decision.summary(&cfg, phase);
    let _ = journal(e, pipe_id, "gitops.policy.decision",
        if decision.allow { "allow" } else { "deny" },
        decision_json.clone(), &ctx.username);
    if let Some(sc) = scenario {
        pr_comment(e, sc, &ctx.username, &summary);
    }
    crate::policy::gate(&cfg, &decision)
        .map_err(ApiError::conflict)?;
    Ok((decision_json, summary))
}
fn policy_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "gitops.policy.get", crate::spine::PERM_READ)?;
    reject_unknown(p, &[])?;
    let cfg = crate::policy::config(e);
    Ok(json!({"engine":"regorus (embedded Rego/OPA policy language)",
        "mode":cfg.mode,"policyVersion":cfg.version,
        "bundleHash":cfg.bundle_hash,
        "starterVersion":crate::policy::POLICY_VERSION,
        "note":"shadow logs decisions without blocking; enforce denies fail-closed; hard gates stay in code"}))
}
fn policy_set(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "gitops.policy.set", crate::spine::PERM_ADMIN)?;
    reject_unknown(p, &["mode", "bundle", "confirm"])?;
    if p["confirm"].as_bool() != Some(true) {
        return Err(ApiError::validation(
            "confirm:true required to change GitOps policy"));
    }
    let mode = s(p, "mode");
    // bundle: absent = keep, null = reset to starter, string = replace
    // (validated by compiling before it is stored).
    let bundle = match p.get("bundle") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(text)) => Some(Some(text.as_str())),
        _ => return Err(ApiError::validation("bundle must be a Rego string or null")),
    };
    let cfg = crate::policy::set_config(e, mode.as_deref(), bundle)
        .map_err(ApiError::validation)?;
    let _ = e.audit(&ctx.username, "gitops.policy.set", "policy", "success",
                    &format!("mode={} version={}", cfg.mode, cfg.version));
    policy_get(e, &json!({"sessionId":p["sessionId"]}))
}

fn scenario_payload(sc: &Value) -> Value {
    let mut payload = json!({});
    if let Some(ci) = sc["ciId"].as_str() { payload["ciId"] = json!(ci); }
    if let Some(ep) = sc["endpointId"].as_str() { payload["endpointId"] = json!(ep); }
    payload
}
/// Pre-checks before push. Any failure: do not push.
fn scenario_precheck(e: &Engine, ctx: &SessionCtx, pipe: &Value, sc: &Value,
                     cs_id: &str) -> Value {
    let mut checks: Vec<Value> = Vec::new();
    let mut add = |name: &str, passed: bool, detail: String| {
        checks.push(json!({"name":name,"passed":passed,"detail":detail}));
    };
    match baseline_content(e, pipe, sc) {
        Ok((commit, _)) => add("baseline-running-config-on-main", true,
            format!("{} pinned at {commit}", sc["baseline"]["path"].as_str().unwrap_or_default())),
        Err(err) => add("baseline-running-config-on-main", false, err),
    }
    let range = (sc["vlanRange"][0].as_i64().unwrap_or(10),
                 sc["vlanRange"][1].as_i64().unwrap_or(20));
    match allocate_user_vlan(sc["tag"].as_str().unwrap_or_default(), range) {
        Ok(vid) if vid == sc["vlanId"].as_i64().unwrap_or(-1) =>
            add("allocation-tag-range", true, format!("tag {} -> VLAN {vid} in {}-{}",
                sc["tag"].as_str().unwrap_or_default(), range.0, range.1)),
        Ok(vid) => add("allocation-tag-range", false, format!("allocation changed to {vid}")),
        Err(err) => add("allocation-tag-range", false, err.message),
    }
    let vlan_status: Option<String> = e.conn.query_row(
        "SELECT status FROM sot_vlans WHERE id=?1",
        params![sc["reservation"]["vlanRowId"].as_str()], |r| r.get(0)).ok();
    let prefix_status: Option<String> = e.conn.query_row(
        "SELECT status FROM sot_prefixes WHERE id=?1",
        params![sc["reservation"]["prefixRowId"].as_str()], |r| r.get(0)).ok();
    add("reservation-inactive-prefix-free",
        vlan_status.as_deref() == Some("draft") && prefix_status.as_deref() == Some("draft"),
        format!("vlan={vlan_status:?} prefix={prefix_status:?} (draft=reserved/inactive)"));
    let rendered = render_cisco_vlan_config(sc);
    add("shadow-render-valid", rendered.contains(&format!("vlan {}", sc["vlanId"])),
        "Cisco config + playbook rendered from typed intent".into());
    // Endpoint / credential / hostkey
    let ep_id = sc["endpointId"].as_str().unwrap_or_default();
    if ep_id.is_empty() {
        add("endpoint-credential-hostkey", true,
            "no endpointId in intent; Relay resolves primary endpoint at submit".into());
    } else {
        let ep: Option<(String, String, String)> = e.conn.query_row(
            "SELECT state,transport,ci_id FROM device_endpoints WHERE id=?1",
            params![ep_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok();
        let cred: i64 = e.conn.query_row(
            "SELECT COUNT(*) FROM device_credentials WHERE state='active' AND (endpoint_id=?1 OR ci_id=?2)",
            params![ep_id, ep.as_ref().map(|x| x.2.clone()).unwrap_or_default()],
            |r| r.get(0)).unwrap_or(0);
        let hostkey: i64 = e.conn.query_row(
            "SELECT COUNT(*) FROM relay_host_keys WHERE endpoint_id=?1 AND state='trusted'",
            params![ep_id], |r| r.get(0)).unwrap_or(0);
        let ok = ep.as_ref().map(|x| x.0 == "active").unwrap_or(false)
            && cred > 0
            && (ep.as_ref().map(|x| x.1.as_str()) != Some("ssh") || hostkey > 0);
        add("endpoint-credential-hostkey", ok,
            format!("endpoint={ep:?} credentials={cred} trustedHostKeys={hostkey}"));
    }
    // Device reachable + VLAN not already present.
    match fetch_running_config(e, ctx, sc["device"].as_str().unwrap_or_default(),
                               &scenario_payload(sc), cs_id) {
        Ok((content, _, _, _)) => {
            let needle = format!("interface Vlan{}", sc["vlanId"]);
            if content.contains(&needle) {
                let exact = content.contains(sc["vlanName"].as_str().unwrap_or_default())
                    && content.contains(sc["gateway"].as_str().unwrap_or_default());
                add("device-reachable-vlan-absent", false, if exact {
                    format!("{needle} already present exactly as desired (idempotent note); refusing to push over pre-existing VLAN")
                } else {
                    format!("{needle} already present with different config; refusing")
                });
            } else {
                add("device-reachable-vlan-absent", true,
                    format!("device reachable via Relay config.fetch; {needle} absent"));
            }
        }
        Err(err) => add("device-reachable-vlan-absent", false, err.message),
    }
    let passed = checks.iter().all(|c| c["passed"].as_bool().unwrap_or(false));
    json!({"passed":passed,"checks":checks,
           "baselineCommit":sc["baseline"]["commit"]})
}
/// Post-check after push: fetch + verify + diff vs pinned baseline.
fn scenario_postcheck(e: &Engine, ctx: &SessionCtx, pipe: &Value, sc: &Value,
                      cs_id: &str) -> Value {
    let mut checks: Vec<Value> = Vec::new();
    let fetched = fetch_running_config(e, ctx,
        sc["device"].as_str().unwrap_or_default(), &scenario_payload(sc), cs_id);
    let content = match fetched {
        Ok((c, _, _, _)) => { checks.push(json!({"name":"device-reachable-after-push",
            "passed":true,"detail":"Relay config.fetch ok after push"})); c }
        Err(err) => { checks.push(json!({"name":"device-reachable-after-push",
            "passed":false,"detail":err.message})); String::new() }
    };
    let needle = format!("interface Vlan{}", sc["vlanId"]);
    checks.push(json!({"name":"vlan-present","passed":content.contains(&needle),
        "detail":format!("running-config contains {needle}")}));
    checks.push(json!({"name":"vlan-name","passed":
        content.contains(sc["vlanName"].as_str().unwrap_or_default()),
        "detail":format!("name {}", sc["vlanName"].as_str().unwrap_or_default())}));
    checks.push(json!({"name":"svi-gateway","passed":
        content.contains(sc["gateway"].as_str().unwrap_or_default()),
        "detail":format!("gateway {} prefix {}", sc["gateway"].as_str().unwrap_or_default(),
            sc["prefix"].as_str().unwrap_or_default())}));
    let (baseline_commit, diff) = match baseline_content(e, pipe, sc) {
        Ok((commit, base)) => (commit, diff_lines(&base, &content)),
        Err(err) => (String::new(), json!({"error":err})),
    };
    let passed = checks.iter().all(|c| c["passed"].as_bool().unwrap_or(false));
    json!({"passed":passed,"checks":checks,"baselineCommit":baseline_commit,
           "diffBaselineToPost":diff})
}
/// Bounded automatic rollback: remove_vlan typed op + verify +
/// snapshot. Only for VLAN created by this run (pre-check proved
/// it was absent before push).
fn scenario_rollback(e: &Engine, ctx: &SessionCtx, pipe: &Value, sc: &Value,
                     cs_id: &str, itsm_number: &str) -> Value {
    let payload = scenario_payload(sc);
    let ci_id = match crate::relay::resolve_ci_id(e,
        sc["device"].as_str().unwrap_or_default(), &payload) {
        Ok(ci) => ci,
        Err(err) => return json!({"state":"unknown","error":err.message}),
    };
    let req = crate::relay::SubmitRequest {
        capability: "config.apply".to_string(),
        target_ci_ids: vec![ci_id],
        endpoint_id: sc["endpointId"].as_str().map(|x| x.to_string()),
        group_id: None, change_id: None, workflow_instance_id: None,
        step_ref: Some("gitops-vlan-rollback".to_string()),
        idempotency_key: None, logical_operation_id: None, expires_at: None,
        plan_ref: Some(cs_id.to_string()), precheck: None, parse_debug: false,
        apply: Some(json!({"mode":"real","canary":true,"ops":[
            {"op":"remove_vlan","vlanId":sc["vlanId"],"name":sc["vlanName"],
             "gateway":sc["gateway"]}]})),
        platform_hint: None,
    };
    let job = match crate::relay::submit_job_inner(e, ctx, req) {
        Ok(j) => j,
        Err(err) => return json!({"state":"unknown","error":err.message,
            "note":"rollback job refused; human reconcile"}),
    };
    if let Some(code) = job["failureCode"].as_str().filter(|c| !c.is_empty()) {
        return json!({"state":"unknown","relayJobId":job["jobId"],"failureCode":code,
            "note":"rollback outcome unknown/failed; never claim rolled back, human reconcile"});
    }
    // Verify VLAN gone + snapshot post-rollback + diff vs baseline.
    let fetched = fetch_running_config(e, ctx,
        sc["device"].as_str().unwrap_or_default(), &payload, cs_id);
    let (content, gone) = match fetched {
        Ok((c, _, _, _)) => {
            let gone = !c.contains(&format!("interface Vlan{}", sc["vlanId"]));
            (c, gone)
        }
        Err(_) => (String::new(), false),
    };
    let targets = vec![json!({"deviceName":sc["device"],"payload":payload})];
    let snapshot = snapshot_phase(e, ctx, pipe, "post-rollback", &targets, itsm_number)
        .unwrap_or_else(|err| json!({"state":"unknown","error":err.message}));
    let (baseline_commit, diff) = match baseline_content(e, pipe, sc) {
        Ok((commit, base)) => (commit, diff_lines(&base, &content)),
        Err(err) => (String::new(), json!({"error":err})),
    };
    let diff_empty = diff["added"].as_array().map(|a| a.is_empty()).unwrap_or(false)
        && diff["removed"].as_array().map(|a| a.is_empty()).unwrap_or(false);
    json!({"state": if gone { "rolled-back" } else { "unknown" },
        "relayJobId":job["jobId"],"vlanGone":gone,
        "snapshot":snapshot,"baselineCommit":baseline_commit,
        "diffBaselineToPostRollback":diff,"diffEmpty":diff_empty,
        "note":"bounded remove_vlan only; no full-config replace"})
}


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
    // #94 OPA policy check before any push (shadow default:
    // logged + PR comment, not blocked; enforce: deny or policy
    // error fails closed here, before schedule/pre-check/push).
    let execute_targets: Vec<String> = {
        let mut st = e.conn.prepare(
            "SELECT device_name FROM spine_targets WHERE changeset_id=?1 ORDER BY wave,seq")?;
        let rows = st.query_map(params![cs_id], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let scenario_for_policy = if pipe["scenario"]["kind"].as_str() == Some("add-user-vlan") {
        Some(pipe["scenario"].clone())
    } else { None };
    // Driver from the changeset (intent driver, frozen at plan).
    let execute_driver: String = e.conn.query_row(
        "SELECT driver FROM spine_changesets WHERE id=?1",
        params![cs_id], |r| r.get(0)).unwrap_or_else(|_| "noop".into());
    let policy_input = policy_input("execute", &execute_driver,
        &execute_targets, scenario_for_policy.as_ref());
    let (policy_decision, _policy_summary) = policy_check(
        e, &ctx, &pipe_id, "execute", &policy_input,
        scenario_for_policy.as_ref())?;

    // Scenario schedule gate: implementation only inside the
    // scheduled window; ticket approved -> scheduled -> implement
    // (in-execution) through the real local ITSM lifecycle.
    let mut scenario = pipe["scenario"].clone();
    let is_scenario = scenario["kind"].as_str() == Some("add-user-vlan");
    if is_scenario {
        let now = chrono::Utc::now();
        let start = chrono::DateTime::parse_from_rfc3339(
            scenario["scheduledStart"].as_str().unwrap_or_default())
            .map(|d| d.with_timezone(&chrono::Utc))
            .map_err(|_| ApiError::validation("scenario scheduledStart invalid"))?;
        let end = chrono::DateTime::parse_from_rfc3339(
            scenario["scheduledEnd"].as_str().unwrap_or_default())
            .map(|d| d.with_timezone(&chrono::Utc))
            .map_err(|_| ApiError::validation("scenario scheduledEnd invalid"))?;
        if now < start {
            return Err(ApiError::conflict(format!(
                "gitops.execute refused: scheduled implementation window starts at {} (now {}); reservation stays inactive, PR/ticket stay open",
                scenario["scheduledStart"].as_str().unwrap_or_default(), now.to_rfc3339())));
        }
        if now > end {
            return Err(ApiError::conflict(format!(
                "gitops.execute refused: scheduled implementation window ended at {}; reschedule via a new intent",
                scenario["scheduledEnd"].as_str().unwrap_or_default())));
        }
        let session_id = s(p, "sessionId").unwrap_or_default();
        let lifecycle = itsm["lifecycleState"].as_str().unwrap_or_default();
        if lifecycle == "approved" {
            let ch = crate::itsm::transition_change(e, &json!({
                "sessionId": session_id, "id": itsm_id, "toState": "scheduled",
                "version": itsm["version"]}))?;
            let _ = ch;
        } else if lifecycle != "scheduled" {
            return Err(ApiError::conflict(format!(
                "gitops.execute refused: local ITSM change {} lifecycle is '{lifecycle}', expected approved|scheduled",
                itsm["number"].as_str().unwrap_or(&itsm_id))));
        }
        // Pre-checks before push: fail = do not push.
        let precheck = scenario_precheck(e, &ctx, &pipe, &scenario, &cs_id);
        scenario["checks"] = json!({"pre":precheck});
        if precheck["passed"].as_bool() != Some(true) {
            scenario["state"] = json!("precheck-failed");
            let verification = json!({"state":"failed","source":"scenario-precheck",
                "precheck":precheck,
                "note":"pre-check failed; device NOT pushed, reservation stays inactive, PR/ticket not closed"});
            pr_comment(e, &scenario, &ctx.username, &format!(
                "Pre-check FAILED for ticket {}; device not pushed, reservation stays inactive. Checks: {}",
                itsm["number"].as_str().unwrap_or_default(), verification["precheck"]["checks"]));
            crate::itsm::in_tx(e, |e| {
                update_pipeline(e, &pipe_id, &[
                    ("status", json!("precheck_failed")),
                    ("verification_json", verification.clone()),
                    ("scenario_json", scenario.clone()),
                    ("last_error", json!("scenario pre-check failed; not pushed"))])?;
                journal(e, &pipe_id, "gitops.scenario.precheck_failed",
                        "precheck_failed", verification, &ctx.username)
            })?;
            return Ok(decorate(e, pipeline_row(e, &pipe_id)?));
        }
        pr_comment(e, &scenario, &ctx.username, &format!(
            "Pre-check passed (baseline {} pinned). Implementing VLAN {} at scheduled time.",
            scenario["baseline"]["commit"].as_str().unwrap_or_default(), scenario["vlanId"]));
        // ITSM gates: dry-run = rendered Cisco config + playbook
        // artifacts on the PR branch (typed op validated);
        // backup = baseline running config already on main at
        // devices/<device>/running-config.txt (pre-snapshot also
        // commits before the change runs).
        crate::itsm::dry_run_change(e, &json!({
            "sessionId": session_id, "id": itsm_id, "passed": true,
            "diff": render_cisco_vlan_config(&scenario)}))?;
        crate::itsm::record_backup(e, &json!({
            "sessionId": session_id, "id": itsm_id,
            "backupRef": format!("git:{}:main:devices/{}/running-config.txt",
                pipe["repo"].as_str().unwrap_or_default(),
                scenario["device"].as_str().unwrap_or_default())}))?;
        crate::itsm::execute_change(e, &json!({
            "sessionId": session_id, "id": itsm_id}))?;
        journal(e, &pipe_id, "gitops.scenario.implement", "in-execution",
                json!({"itsmChangeId":itsm_id,"vlanId":scenario["vlanId"],
                       "prefix":scenario["prefix"]}), &ctx.username)?;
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
                if is_scenario {
                    let _ = crate::itsm::record_execution(e, &json!({
                        "sessionId": s(p, "sessionId").unwrap_or_default(),
                        "id": itsm_id,
                        "steps": [{"position":1,"outcome":"failed",
                            "detail":"pre-change running-config snapshot failed; device change not executed; reservation stays inactive"}]}));
                }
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
    // Scenario completion: only on completed run + post snapshot.
    // Activate SoT VLAN/prefix, merge PR artifacts + latest
    // running config to main, close PR (merged). Ticket stays
    // executed until gitops.finalize (verifier != executor SoD).
    let mut scenario_out = scenario.clone();
    if is_scenario {
        let session_id = s(p, "sessionId").unwrap_or_default();
        // Post-check after push (only if run completed): fetch,
        // verify VLAN/name/SVI, diff vs pinned baseline.
        let mut postcheck = Value::Null;
        if status == "completed" {
            postcheck = scenario_postcheck(e, &ctx, &pipe, &scenario, &cs_id);
            scenario_out["checks"]["post"] = postcheck.clone();
            if postcheck["passed"].as_bool() != Some(true) {
                // Automatic bounded rollback (user-directed):
                // remove_vlan only for VLAN created by this run
                // (pre-check proved absence), then re-verify.
                let rollback = scenario_rollback(e, &ctx, &pipe, &scenario,
                                                 &cs_id, &itsm_number);
                scenario_out["rollback"] = rollback.clone();
                let rolled = rollback["state"].as_str() == Some("rolled-back");
                status = if rolled { "rolled_back" } else { "recovery_required" };
                scenario_out["state"] = json!(if rolled { "rolled-back" } else { "recovery-required" });
                scenario_out["reservation"]["status"] = json!("draft");
                scenario_out["reservation"]["meaning"] =
                    json!("released back to reserved/inactive after rollback; SoT not active");
                verification["state"] = json!("failed");
                verification["postcheck"] = postcheck.clone();
                verification["rollback"] = rollback.clone();
                pr_comment(e, &scenario, &ctx.username, &format!(
                    "Post-check FAILED for ticket {}; automatic rollback {} (remove_vlan {}). \
                     Baseline {} diff post: {}. Rollback diff vs baseline: {}. \
                     Reservation inactive/released, SoT not active, PR/ticket not closed-success.",
                    itsm_number, rollback["state"].as_str().unwrap_or_default(),
                    scenario["vlanId"],
                    scenario["baseline"]["commit"].as_str().unwrap_or_default(),
                    postcheck["diffBaselineToPost"], rollback["diffBaselineToPostRollback"]));
            }
        }
        let success = status == "completed";
        let _ = crate::itsm::record_execution(e, &json!({
            "sessionId": session_id, "id": itsm_id,
            "steps": [
                {"position":1,"outcome":"success","detail":"pre-check passed; VLAN/prefix reserved inactive"},
                {"position":2,"outcome": if success {"success"} else {"failed"},
                 "detail": format!("Relay add_vlan run {run_id} status {run_status}; postcheck {}", postcheck["passed"])},
                {"position":3,"outcome": if success {"success"} else {"failed"},
                 "detail": if success {"post-check passed; SoT activation + merge + PR close"}
                           else {"unsuccessful: post-check/rollback path; reservation inactive, PR/ticket not closed-success"}}]}));
        if success {
            pr_comment(e, &scenario, &ctx.username, &format!(
                "Post-check passed. Baseline {} diff to post-change running config: {}",
                scenario["baseline"]["commit"].as_str().unwrap_or_default(),
                postcheck["diffBaselineToPost"]));
            match scenario_complete(e, &ctx, &pipe, &scenario_out, &itsm_number) {
                Ok(done) => { scenario_out = done; }
                Err(err) => {
                    status = "recovery_required";
                    verification["scenarioCompletionError"] = json!(err.message);
                    scenario_out["state"] = json!("recovery-required");
                }
            }
        } else if scenario_out["state"].as_str() == Some("reserved-inactive") {
            scenario_out["state"] = json!("recovery-required");
        }
        verification["scenario"] = scenario_out.clone();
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
            ("scenario_json", if is_scenario { scenario_out.clone() } else { Value::Null }),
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
    out["policy"] = policy_decision;
    Ok(out)
}


/// Activate reservation + merge PR artifacts and latest running
/// config to main + close PR as merged. Merge is a system
/// consumer commit on main carrying the PR branch files and the
/// post-change running config, referencing the PR (built-in Git
/// has no merge-commit plumbing exposed; documented honestly).
fn scenario_complete(e: &Engine, ctx: &SessionCtx, pipe: &Value, sc: &Value,
                     itsm_number: &str) -> Result<Value, ApiError> {
    let device = sc["device"].as_str().unwrap_or_default();
    let repo_slug = pipe["repo"].as_str().unwrap_or_default();
    // Latest running config now on main (post snapshot commit).
    let (_id, _slug, head) = crate::git::resolve_ref(e, repo_slug, "main")?;
    let rc_path = format!("devices/{device}/running-config.txt");
    let rc = crate::git::read_pinned(e, repo_slug, &head, &rc_path)?;
    let rc_content = rc["content"].as_str().unwrap_or_default().to_string();
    if !rc_content.contains(&format!("interface Vlan{}", sc["vlanId"])) {
        return Err(ApiError::unknown(format!(
            "post running config on main does not contain interface Vlan{}; not activating SoT or closing PR",
            sc["vlanId"])));
    }
    let pr_number = sc["pr"]["number"].as_i64().unwrap_or_default();
    let merge = crate::git::consumer_commit_system(e, &crate::git::ConsumerCommit {
        repo_ident: repo_slug.to_string(),
        branch: "main".to_string(),
        message: format!(
            "Merge PR #{pr_number} (gitops {}): user VLAN {} on {} ({itsm_number}); latest running config merged to {rc_path}",
            pipe["name"].as_str().unwrap_or_default(), sc["vlanId"], device),
        files: vec![
            json!({"path": format!("config/{device}.cisco.cfg"),
                   "content": render_cisco_vlan_config(sc)}),
            json!({"path": "playbooks/add-user-vlan.yml",
                   "content": render_vlan_playbook(sc)}),
            json!({"path": rc_path, "content": rc_content}),
        ],
        consumer_kind: Some("gitops-pr-merge".to_string()),
        consumer_id: Some(pipe["id"].as_str().unwrap_or_default().to_string()),
        source_version: None,
    })?;
    let now = now_str();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE sot_vlans SET status='active',version=version+1,updated_at=?1,updated_by=?2 WHERE id=?3 AND status='draft'",
            params![now, ctx.username, sc["reservation"]["vlanRowId"].as_str()])?;
        e.conn.execute(
            "UPDATE sot_prefixes SET status='active',version=version+1,updated_at=?1,updated_by=?2 WHERE id=?3 AND status='draft'",
            params![now, ctx.username, sc["reservation"]["prefixRowId"].as_str()])?;
        e.conn.execute(
            "UPDATE gitops_prs SET state='merged',merge_commit=?1,closed_at=?2 WHERE id=?3 AND state='open'",
            params![merge["commit"].as_str(), now, sc["pr"]["id"].as_str()])?;
        e.conn.execute(
            "INSERT INTO gitops_pr_comments(id,pr_id,author,body,created_at) VALUES(?1,?2,?3,?4,?5)",
            params![uuid::Uuid::new_v4().to_string(), sc["pr"]["id"].as_str(),
                ctx.username,
                format!("Implemented in scheduled window: VLAN {} active on {}, prefix {} active in local SoT, running config merged to main at devices/{}/running-config.txt (merge {}). Ticket {} executed; verification/close via gitops.finalize by a different user (SoD).",
                    sc["vlanId"], device, sc["prefix"].as_str().unwrap_or_default(),
                    device, merge["commit"].as_str().unwrap_or_default(), itsm_number),
                now])?;
        // #95: merge commit advanced main; if that is the watched
        // branch, track it so re-reconcile stays idempotent
        // (completed, not a SoT-conflict error).
        if let Some(commit) = merge["commit"].as_str() {
            advance_commit_sha(e, pipe, "main", commit)?;
        }
        Ok(())
    })?;
    let mut out = sc.clone();
    out["state"] = json!("implemented-awaiting-verification");
    out["reservation"]["status"] = json!("active");
    out["pr"]["state"] = json!("merged");
    out["pr"]["mergeCommit"] = merge["commit"].clone();
    out["mergedRunningConfigPath"] = json!(format!("devices/{device}/running-config.txt"));
    Ok(out)
}

/// gitops.finalize: verifier ( != executor, ITSM SoD R3) verifies
/// and closes the local ITSM ticket after scenario execution.
fn finalize(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "gitops.finalize", crate::spine::PERM_READ)?; // itsm verify/close perms enforced inside
    reject_unknown(p, &["id", "name"])?;
    let ident = s(p, "id").or_else(|| s(p, "name"))
        .ok_or_else(|| ApiError::validation("id (or name) required"))?;
    let pipe = pipeline_row(e, &ident)?;
    let pipe_id = pipe["id"].as_str().unwrap_or_default().to_string();
    let sc = pipe["scenario"].clone();
    if sc["kind"].as_str() != Some("add-user-vlan") {
        return Err(ApiError::validation("gitops.finalize is for add-user-vlan scenario pipelines"));
    }
    if pipe["status"].as_str() != Some("completed") {
        return Err(ApiError::conflict(format!(
            "pipeline is '{}', not completed; ticket/PR stay open",
            pipe["status"].as_str().unwrap_or_default())));
    }
    let itsm_id = pipe["itsmChangeId"].as_str().unwrap_or_default().to_string();
    let session_id = s(p, "sessionId").unwrap_or_default();
    crate::itsm::verify_change(e, &json!({
        "sessionId": session_id, "id": itsm_id,
        "checks": [
            {"name": format!("user VLAN {} active on {}", sc["vlanId"], sc["device"].as_str().unwrap_or_default()),
             "result": "passed", "evidence": format!("running config merged to main {}", sc["mergedRunningConfigPath"].as_str().unwrap_or_default())},
            {"name": format!("prefix {} active in local SoT", sc["prefix"].as_str().unwrap_or_default()),
             "result": "passed", "evidence": "sot_vlans/sot_prefixes status active"},
            {"name": "PR merged and closed", "result": "passed",
             "evidence": format!("PR #{} merge {}", sc["pr"]["number"], sc["pr"]["mergeCommit"].as_str().unwrap_or_default())}]}))?;
    let fresh = itsm_state(e, &itsm_id).unwrap_or(Value::Null);
    let closed = crate::itsm::close_change(e, &json!({
        "sessionId": session_id, "id": itsm_id, "version": fresh["version"],
        "reason": "verified-closed",
        "closureNotes": format!("User VLAN {} on {} implemented in scheduled window; SoT active; running config merged to main; PR #{} merged/closed.",
            sc["vlanId"], sc["device"].as_str().unwrap_or_default(), sc["pr"]["number"])}))?;
    let mut sc_out = sc.clone();
    sc_out["state"] = json!("closed");
    crate::itsm::in_tx(e, |e| {
        update_pipeline(e, &pipe_id, &[("scenario_json", sc_out.clone())])?;
        journal(e, &pipe_id, "gitops.scenario.closed", "completed",
                json!({"itsmChangeId":itsm_id,"lifecycle":closed["lifecycleState"]}),
                &ctx.username)
    })?;
    let _ = e.audit(&ctx.username, "gitops.finalize", &pipe_id, "success", &itsm_id);
    Ok(decorate(e, pipeline_row(e, &pipe_id)?))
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

// ---------------------------------------------------------------- #96 intent editor
/// GUI intent editor (#96): validate + commit an add-user-vlan
/// intent to the built-in Git repo without terminal/git clone.
/// Server validation reuses parse_intent exactly (schema, SoT
/// device+tag, allocation, window, runningConfig, secret scan);
/// commit goes through the consumer-commit path (protection
/// rules, secret scan, audit) as the calling user — protected
/// main still refuses non-admin direct commits.
fn intent_editor_parse(e: &Engine, p: &Value) -> Result<(Value, Intent), ApiError> {
    reject_unknown(p, &["repo", "ref", "branch", "path", "message", "intent"])?;
    let raw = p.get("intent").cloned()
        .ok_or_else(|| ApiError::validation("intent required"))?;
    if raw.get("kind").and_then(|v| v.as_str()) != Some("add-user-vlan") {
        return Err(ApiError::validation(
            "intent editor supports kind add-user-vlan only"));
    }
    let parsed = parse_intent(e, &raw)?;
    Ok((raw, parsed))
}
fn intent_summary(parsed: &Intent) -> Value {
    let sc = parsed.scenario.clone().unwrap_or(Value::Null);
    json!({"valid":true,"title":parsed.title,"driver":parsed.driver,
        "device":sc["device"],"tag":sc["tag"],"vlanId":sc["vlanId"],
        "prefix":sc["prefix"],"gateway":sc["gateway"],
        "scheduledStart":sc["scheduledStart"],"scheduledEnd":sc["scheduledEnd"],
        "runningConfig":parsed.running_config})
}
fn intent_validate(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "gitops.intent.validate", crate::spine::PERM_WRITE)?;
    let (_raw, parsed) = intent_editor_parse(e, p)?;
    Ok(intent_summary(&parsed))
}
fn intent_commit(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "gitops.intent.commit", crate::spine::PERM_WRITE)?;
    if !ctx.has(crate::git::PERM_WRITE) && !ctx.has(crate::git::PERM_ADMIN) {
        return Err(ApiError::denied(
            "gitops.intent.commit requires git:write or git:admin"));
    }
    let (raw, parsed) = intent_editor_parse(e, p)?;
    let repo = s(p, "repo").filter(|x| !x.trim().is_empty())
        .ok_or_else(|| ApiError::validation("repo required"))?;
    let branch = s(p, "branch").or_else(|| s(p, "ref"))
        .unwrap_or_else(|| "main".to_string());
    let path = s(p, "path").unwrap_or_else(|| "intent.json".to_string());
    if path.starts_with('/') || path.contains("..") || path.contains('\\')
        || !path.ends_with(".json") || path.len() > 256 {
        return Err(ApiError::validation(
            "intent path must be a relative .json path"));
    }
    let message = s(p, "message").filter(|x| !x.trim().is_empty())
        .unwrap_or_else(|| format!("intent: {}", parsed.title));
    let content = serde_json::to_string_pretty(&raw)
        .map_err(|_| ApiError::validation("intent not serializable"))? + "\n";
    let req = crate::git::ConsumerCommit {
        repo_ident: repo.clone(), branch: branch.clone(), message,
        files: vec![json!({"path":path,"content":content})],
        consumer_kind: None, consumer_id: None, source_version: None,
    };
    let out = crate::git::consumer_commit_as(e, &ctx, &req)?;
    let commit = out["commit"].as_str().unwrap_or_default().to_string();
    let _ = e.audit(&ctx.username, "gitops.intent.commit", &repo, "success",
        &format!("{path}@{branch} -> {}", &commit[..12.min(commit.len())]));
    emit(e, &ctx, "gitops.intent.committed", &repo,
        json!({"repo":repo,"branch":branch,"path":path,"commit":commit,
               "title":parsed.title}));
    let mut summary = intent_summary(&parsed);
    summary["commit"] = json!(commit);
    summary["repo"] = json!(repo);
    summary["branch"] = json!(branch);
    summary["path"] = json!(path);
    summary["actor"] = json!(ctx.username);
    Ok(summary)
}

// ---------------------------------------------------------------- PR-lite API
fn pr_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({"id":r.get::<_,String>(0)?,"number":r.get::<_,i64>(1)?,
        "pipelineId":r.get::<_,String>(2)?,"repo":r.get::<_,String>(3)?,
        "sourceBranch":r.get::<_,String>(4)?,"targetBranch":r.get::<_,String>(5)?,
        "title":r.get::<_,String>(6)?,"state":r.get::<_,String>(7)?,
        "headCommit":r.get::<_,Option<String>>(8)?,"mergeCommit":r.get::<_,Option<String>>(9)?,
        "createdBy":r.get::<_,String>(10)?,"createdAt":r.get::<_,String>(11)?,
        "closedAt":r.get::<_,Option<String>>(12)?}))
}
const PR_COLS: &str = "id,number,pipeline_id,repo_slug,source_branch,target_branch,title,state,head_commit,merge_commit,created_by,created_at,closed_at";
fn pr_row(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    if let Some(n) = p.get("number").and_then(|v| v.as_i64()) {
        return e.conn.query_row(&format!("SELECT {PR_COLS} FROM gitops_prs WHERE number=?1"),
            params![n], pr_json)
            .map_err(|_| ApiError::validation(format!("PR not found: #{n}")));
    }
    let id = req(p, "id")?;
    e.conn.query_row(&format!("SELECT {PR_COLS} FROM gitops_prs WHERE id=?1"),
        params![id], pr_json)
        .map_err(|_| ApiError::validation(format!("PR not found: {id}")))
}
fn pr_with_comments(e: &Engine, mut pr: Value) -> Value {
    let id = pr["id"].as_str().unwrap_or_default().to_string();
    let mut comments = Vec::new();
    if let Ok(mut st) = e.conn.prepare(
        "SELECT id,author,body,created_at FROM gitops_pr_comments WHERE pr_id=?1 ORDER BY rowid") {
        if let Ok(rows) = st.query_map(params![id], |r| Ok(json!(
            {"id":r.get::<_,String>(0)?,"author":r.get::<_,String>(1)?,
             "body":r.get::<_,String>(2)?,"createdAt":r.get::<_,String>(3)?}))) {
            comments = rows.collect::<Result<Vec<_>,_>>().unwrap_or_default();
        }
    }
    pr["comments"] = json!(comments);
    pr
}
fn pr_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "gitops.pr.list", crate::spine::PERM_READ)?;
    reject_unknown(p, &["state", "pipelineId", "limit"])?;
    let state = s(p, "state");
    if let Some(st) = &state {
        if !matches!(st.as_str(), "open" | "closed" | "merged") {
            return Err(ApiError::validation("state must be open|closed|merged"));
        }
    }
    let mut st = e.conn.prepare(&format!(
        "SELECT {PR_COLS} FROM gitops_prs WHERE (?1 IS NULL OR state=?1) \
         AND (?2 IS NULL OR pipeline_id=?2) ORDER BY number DESC LIMIT ?3"))?;
    let rows = st.query_map(params![state, s(p, "pipelineId"), limit(p)?], pr_json)?;
    Ok(json!({"items": rows.collect::<Result<Vec<_>,_>>()?}))
}
fn pr_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "gitops.pr.get", crate::spine::PERM_READ)?;
    reject_unknown(p, &["id", "number"])?;
    Ok(pr_with_comments(e, pr_row(e, p)?))
}
fn pr_comment_rpc(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "gitops.pr.comment", crate::spine::PERM_WRITE)?;
    reject_unknown(p, &["id", "number", "body"])?;
    let body = req(p, "body")?;
    if body.len() > 4000 { return Err(ApiError::validation("body must be 1..=4000 chars")); }
    if crate::secret_scan::value_looks_secret(&body) {
        return Err(ApiError::validation("comment looks like it contains a secret; refused"));
    }
    let pr = pr_row(e, p)?;
    let cid = uuid::Uuid::new_v4().to_string();
    e.conn.execute(
        "INSERT INTO gitops_pr_comments(id,pr_id,author,body,created_at) VALUES(?1,?2,?3,?4,?5)",
        params![cid, pr["id"].as_str(), ctx.username, body, now_str()])?;
    journal(e, pr["pipelineId"].as_str().unwrap_or_default(), "gitops.pr.commented",
        pr["state"].as_str().unwrap_or_default(),
        json!({"prId":pr["id"],"number":pr["number"],"commentId":cid}), &ctx.username)?;
    emit(e, &ctx, "gitops.pr.commented", pr["id"].as_str().unwrap_or_default(),
        json!({"number":pr["number"],"commentId":cid}));
    Ok(pr_with_comments(e, pr))
}
fn pr_close(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "gitops.pr.close", crate::spine::PERM_WRITE)?;
    reject_unknown(p, &["id", "number", "reason"])?;
    let pr = pr_row(e, p)?;
    if pr["state"].as_str() != Some("open") {
        return Err(ApiError::validation(format!(
            "PR #{} is {}; only open PRs can be closed",
            pr["number"], pr["state"].as_str().unwrap_or_default())));
    }
    let reason = s(p, "reason").filter(|x| !x.trim().is_empty())
        .unwrap_or_else(|| "Closed without merging".to_string());
    if reason.len() > 4000 || crate::secret_scan::value_looks_secret(&reason) {
        return Err(ApiError::validation("reason invalid or looks like a secret; refused"));
    }
    let now = now_str();
    let n = e.conn.execute(
        "UPDATE gitops_prs SET state='closed',closed_at=?1 WHERE id=?2 AND state='open'",
        params![now, pr["id"].as_str()])?;
    if n != 1 { return Err(ApiError::validation("PR state changed; not closed")); }
    e.conn.execute(
        "INSERT INTO gitops_pr_comments(id,pr_id,author,body,created_at) VALUES(?1,?2,?3,?4,?5)",
        params![uuid::Uuid::new_v4().to_string(), pr["id"].as_str(), ctx.username,
                format!("Closed: {reason}"), now])?;
    journal(e, pr["pipelineId"].as_str().unwrap_or_default(), "gitops.pr.closed", "closed",
        json!({"prId":pr["id"],"number":pr["number"],"reason":reason}), &ctx.username)?;
    emit(e, &ctx, "gitops.pr.closed", pr["id"].as_str().unwrap_or_default(),
        json!({"number":pr["number"]}));
    Ok(pr_with_comments(e, pr_row(e, p)?))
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
        "gitops.finalize" => finalize(e, p),
        "gitops.status" => status(e, p),
        "gitops.policy.get" => policy_get(e, p),
        "gitops.policy.set" => policy_set(e, p),
        "gitops.intent.validate" => intent_validate(e, p),
        "gitops.intent.commit" => intent_commit(e, p),
        "gitops.pr.list" => pr_list(e, p),
        "gitops.pr.get" => pr_get(e, p),
        "gitops.pr.comment" => pr_comment_rpc(e, p),
        "gitops.pr.close" => pr_close(e, p),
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
    fn vlan_allocation_ull_is_15_in_range_only() {
        assert_eq!(allocate_user_vlan("ull", (10, 20)).unwrap(), 15);
        assert!(allocate_user_vlan("ull", (10, 14)).is_err());
        assert!(allocate_user_vlan("ull", (1, 20)).is_err());
        assert!(allocate_user_vlan("other", (10, 20)).is_err());
        let sc = json!({"device":"switch01","tag":"ull","vlanId":15,
            "vlanName":"user-vlan-15-ull","gateway":"10.0.15.1"});
        assert!(render_cisco_vlan_config(&sc).contains("vlan 15"));
        assert!(render_vlan_playbook(&sc).contains("cisco.ios.ios_config"));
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
