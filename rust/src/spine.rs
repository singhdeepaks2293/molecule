//! #83 T2 changeset spine (3/3 agree v2): the one governed path
//! every later driver (config-push / ansible-local / awx-remote)
//! runs through. T2 ships the spine + a `noop` driver only — it
//! touches NO device. Invariants:
//! - immutable manifest (git/template ref, frozen SoT snapshot,
//!   vars hash, secret REFS only, targets, baseline) hashed
//!   canonically; approval binds to that exact hash, approver !=
//!   creator, approval never token-grantable;
//! - baseline invalidation: SoT change after plan => stale,
//!   approve/run refused until replan + re-approve;
//! - per-device leases with monotonic fencing tokens; a stale
//!   holder can never release/complete over a newer holder;
//! - write-ahead journal (hash-chained): intent committed BEFORE
//!   the driver call, outcome after; interrupted/unknown stays
//!   UNKNOWN, lease retained, dependent writes blocked until a
//!   human reconcile verdict — never blind retry/rollback;
//! - serial waves, max-fail abort, idempotent create/run.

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

pub const PERM_READ: &str = "spine:read";
pub const PERM_WRITE: &str = "spine:write";
pub const PERM_APPROVE: &str = "spine:approve";
pub const PERM_ADMIN: &str = "spine:admin";
pub const DRIVERS: &[&str] = &["noop", "config-push", "ansible-local", "awx-remote", "netbox-writeback", "relay-apply"];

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
    let _ = crate::events::emit_aaa(e, event, "spine_changeset", id, ctx, payload);
}
fn audit(e: &Engine, ctx: &SessionCtx, method: &str, id: &str) {
    let _ = e.audit(&ctx.username, method, id, "success", "");
}
fn limit(p: &Value) -> Result<i64, ApiError> {
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&n) { return Err(ApiError::validation("limit must be 1..=200")); }
    Ok(n)
}
fn expiry(secs: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339()
}
fn is_expired(ts: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(ts)
        .map(|t| t.with_timezone(&chrono::Utc) <= chrono::Utc::now())
        .unwrap_or(true)
}

// ---------------------------------------------------------------- rows
fn changeset_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT id,title,description,driver,status,manifest_json,manifest_hash,snapshot_id,snapshot_hash,baseline_hash,vars_json,vars_hash,template_ref,secret_refs_json,max_fail_percent,created_by,created_at,updated_at,approved_by,approved_at,approval_manifest_hash,rejected_reason,version FROM spine_changesets WHERE id=?1",
        params![id], |r| {
            let parse = |i: usize| -> rusqlite::Result<Value> {
                Ok(r.get::<_, Option<String>>(i)?.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null))
            };
            Ok(json!({"id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,
                "description":r.get::<_,Option<String>>(2)?,"driver":r.get::<_,String>(3)?,
                "status":r.get::<_,String>(4)?,"manifest":parse(5)?,
                "manifestHash":r.get::<_,Option<String>>(6)?,"snapshotId":r.get::<_,Option<String>>(7)?,
                "snapshotHash":r.get::<_,Option<String>>(8)?,"baselineHash":r.get::<_,Option<String>>(9)?,
                "vars":parse(10)?,"varsHash":r.get::<_,Option<String>>(11)?,
                "templateRef":r.get::<_,Option<String>>(12)?,"secretRefs":parse(13)?,
                "maxFailPercent":r.get::<_,i64>(14)?,"createdBy":r.get::<_,String>(15)?,
                "createdAt":r.get::<_,String>(16)?,"updatedAt":r.get::<_,String>(17)?,
                "approvedBy":r.get::<_,Option<String>>(18)?,"approvedAt":r.get::<_,Option<String>>(19)?,
                "approvalManifestHash":r.get::<_,Option<String>>(20)?,
                "rejectedReason":r.get::<_,Option<String>>(21)?,"version":r.get::<_,i64>(22)?}))
        }).map_err(|_| ApiError::validation(format!("changeset not found: {id}")))
}
fn targets_of(e: &Engine, changeset_id: &str) -> Result<Vec<Value>, ApiError> {
    let mut st = e.conn.prepare(
        "SELECT id,device_id,device_name,wave,seq,status,baseline_hash,payload_json,payload_hash FROM spine_targets WHERE changeset_id=?1 ORDER BY wave,seq")?;
    let rows = st.query_map(params![changeset_id], |r| {
        Ok(json!({"id":r.get::<_,String>(0)?,"deviceId":r.get::<_,String>(1)?,
            "deviceName":r.get::<_,String>(2)?,"wave":r.get::<_,i64>(3)?,"seq":r.get::<_,i64>(4)?,
            "status":r.get::<_,String>(5)?,"baselineHash":r.get::<_,Option<String>>(6)?,
            "payload":serde_json::from_str::<Value>(&r.get::<_,String>(7)?).unwrap_or(Value::Null),
            "payloadHash":r.get::<_,String>(8)?}))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}
fn get_changeset(e: &Engine, id: &str) -> Result<Value, ApiError> {
    let mut cs = changeset_row(e, id)?;
    cs["targets"] = json!(targets_of(e, id)?);
    Ok(cs)
}
fn run_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    let mut run = e.conn.query_row(
        "SELECT id,changeset_id,status,manifest_hash,idempotency_key,started_by,started_at,finished_at,summary_json,version FROM spine_runs WHERE id=?1",
        params![id], |r| Ok(json!({"id":r.get::<_,String>(0)?,"changesetId":r.get::<_,String>(1)?,
            "status":r.get::<_,String>(2)?,"manifestHash":r.get::<_,String>(3)?,
            "idempotencyKey":r.get::<_,Option<String>>(4)?,"startedBy":r.get::<_,String>(5)?,
            "startedAt":r.get::<_,String>(6)?,"finishedAt":r.get::<_,Option<String>>(7)?,
            "summary":r.get::<_,Option<String>>(8)?.and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null),
            "version":r.get::<_,i64>(9)?})))
        .map_err(|_| ApiError::validation(format!("run not found: {id}")))?;
    let mut st = e.conn.prepare(
        "SELECT id,target_id,device_id,wave,status,fencing_token,error_code,message,evidence_json,started_at,finished_at FROM spine_run_targets WHERE run_id=?1 ORDER BY wave,started_at,id")?;
    let rows = st.query_map(params![id], |r| {
        Ok(json!({"id":r.get::<_,String>(0)?,"targetId":r.get::<_,String>(1)?,
            "deviceId":r.get::<_,String>(2)?,"wave":r.get::<_,i64>(3)?,"status":r.get::<_,String>(4)?,
            "fencingToken":r.get::<_,Option<i64>>(5)?,"errorCode":r.get::<_,Option<String>>(6)?,
            "message":r.get::<_,Option<String>>(7)?,
            "evidence":r.get::<_,Option<String>>(8)?.and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null),
            "startedAt":r.get::<_,Option<String>>(9)?,"finishedAt":r.get::<_,Option<String>>(10)?}))
    })?;
    run["targets"] = json!(rows.collect::<Result<Vec<_>, _>>()?);
    Ok(run)
}
fn check_version(cs: &Value, p: &Value) -> Result<(), ApiError> {
    if let Some(v) = p.get("expectedVersion").and_then(|x| x.as_i64()) {
        if v != cs["version"].as_i64().unwrap_or(0) {
            return Err(ApiError::conflict("VERSION_CONFLICT: changeset version conflict; re-read"));
        }
    }
    Ok(())
}
fn set_status(e: &Engine, id: &str, status: &str) -> Result<(), ApiError> {
    e.conn.execute(
        "UPDATE spine_changesets SET status=?2,version=version+1,updated_at=?3 WHERE id=?1",
        params![id, status, now_str()])?;
    Ok(())
}
fn device_baseline(e: &Engine, device_id: &str) -> Result<String, ApiError> {
    let row: Option<(String, Option<String>, Option<String>, Option<String>, Option<String>, String, i64)> =
        e.conn.query_row(
            "SELECT name,role,vendor,model,serial,status,version FROM sot_devices WHERE id=?1",
            params![device_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
            .optional()?;
    let (name, role, vendor, model, serial, status, _v) =
        row.ok_or_else(|| ApiError::validation(format!("device not found: {device_id}")))?;
    Ok(crate::sot::canonical_hash(&json!({"id":device_id,"name":name,"role":role,
        "vendor":vendor,"model":model,"serial":serial,"status":status})))
}
fn current_baseline(e: &Engine) -> Result<String, ApiError> {
    Ok(crate::sot::canonical_hash(&crate::sot::export_value(e)?))
}
/// Baseline gate: any SoT semantic change since plan makes the
/// changeset stale (conservative, whole-SoT hash). Returns Err
/// after marking stale so approval can never bind to old state.
fn baseline_gate(e: &Engine, ctx: &SessionCtx, cs: &Value) -> Result<(), ApiError> {
    let planned = cs["baselineHash"].as_str().unwrap_or_default();
    if !planned.is_empty() && current_baseline(e)? != planned {
        let id = cs["id"].as_str().unwrap_or_default();
        crate::itsm::in_tx(e, |e| {
            set_status(e, id, "stale")?;
            emit(e, ctx, "spine.changeset.stale", id,
                 json!({"state":"stale","manifestHash":cs["manifestHash"]}));
            Ok(())
        })?;
        return Err(ApiError::conflict(
            "STALE_BASELINE: SoT changed since plan; replan and re-approve"));
    }
    Ok(())
}
fn journal(e: &Engine, cs_id: &str, run_id: Option<&str>, target_id: Option<&str>,
           phase: &str, state: &str, payload: Value, actor: &str) -> Result<String, ApiError> {
    let prev: String = e.conn.query_row(
        "SELECT hash FROM spine_journal WHERE changeset_id=?1 ORDER BY rowid DESC LIMIT 1",
        params![cs_id], |r| r.get(0)).optional()?.unwrap_or_else(|| "GENESIS".into());
    let id = uuid::Uuid::new_v4().to_string();
    let hash = crate::crypto::sha256_hex(&format!(
        "{prev}|{cs_id}|{}|{}|{phase}|{state}|{}",
        run_id.unwrap_or_default(), target_id.unwrap_or_default(),
        crate::sot::canonical_json(&payload)));
    e.conn.execute(
        "INSERT INTO spine_journal(id,changeset_id,run_id,target_id,phase,state,payload_json,prev_hash,hash,actor,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![id, cs_id, run_id, target_id, phase, state, payload.to_string(), prev, hash, actor, now_str()])?;
    Ok(hash)
}

// ---------------------------------------------------------------- create/plan
fn create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "spine.changeset.create", PERM_WRITE)?;
    reject_unknown(p, &["title", "description", "driver", "templateRef", "vars",
        "secretRefs", "maxFailPercent", "targets", "idempotencyKey"])?;
    // secretRefs carries reference NAMES only (validated below);
    // the scanner would refuse the key name itself, so scan a
    // copy without it — every other field is still scanned.
    let mut scan_copy = p.clone();
    if let Some(obj) = scan_copy.as_object_mut() { obj.remove("secretRefs"); }
    crate::secret_scan::scan_json(&scan_copy, "spine.create")?;
    let title = req(p, "title")?;
    if title.len() > 200 { return Err(ApiError::validation("title too long")); }
    let driver = s(p, "driver").unwrap_or_else(|| "noop".into());
    if !DRIVERS.contains(&driver.as_str()) {
        return Err(ApiError::validation(format!(
            "driver {driver} not available (noop|config-push|ansible-local|awx-remote|netbox-writeback|relay-apply)")));
    }
    let max_fail = p.get("maxFailPercent").and_then(|v| v.as_i64()).unwrap_or(0);
    if !(0..=100).contains(&max_fail) {
        return Err(ApiError::validation("maxFailPercent must be 0..=100"));
    }
    let vars = p.get("vars").cloned().unwrap_or_else(|| json!({}));
    if !vars.is_object() { return Err(ApiError::validation("vars must be an object")); }
    let secret_refs = p.get("secretRefs").cloned().unwrap_or_else(|| json!([]));
    let refs_ok = secret_refs.as_array().map(|a| a.len() <= 50 && a.iter().all(|x| {
        x.as_str().map(|t| !t.is_empty() && t.len() <= 128
            && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))).unwrap_or(false)
    })).unwrap_or(false);
    if !refs_ok { return Err(ApiError::validation("secretRefs must be reference names only")); }
    let targets = p.get("targets").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    if targets.is_empty() || targets.len() > 500 {
        return Err(ApiError::validation("targets must be 1..=500"));
    }
    // validate targets before any write
    let mut seen = std::collections::HashSet::new();
    let mut parsed = Vec::new();
    for (i, t) in targets.iter().enumerate() {
        let device_id = t.get("deviceId").and_then(|v| v.as_str())
            .ok_or_else(|| ApiError::validation("target.deviceId required"))?.to_string();
        if !seen.insert(device_id.clone()) {
            return Err(ApiError::conflict("duplicate target device in changeset"));
        }
        let wave = t.get("wave").and_then(|v| v.as_i64()).unwrap_or(1);
        if !(1..=20).contains(&wave) { return Err(ApiError::validation("wave must be 1..=20")); }
        let payload = t.get("payload").cloned().unwrap_or_else(|| json!({}));
        if !payload.is_object() { return Err(ApiError::validation("target.payload must be an object")); }
        let (name, status): (String, String) = e.conn.query_row(
            "SELECT name,status FROM sot_devices WHERE id=?1", params![device_id],
            |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|_| ApiError::validation(format!("device not found: {device_id}")))?;
        if status == "retired" {
            return Err(ApiError::validation(format!("device {name} is retired")));
        }
        parsed.push((device_id, name, wave, i as i64, payload));
    }
    if driver == "config-push" {
        let payloads: Vec<Value> = parsed.iter().map(|x| x.4.clone()).collect();
        crate::push::validate_create(max_fail, &vars, &payloads)?;
    }
    if driver == "ansible-local" || driver == "awx-remote" {
        let payloads: Vec<Value> = parsed.iter().map(|x| x.4.clone()).collect();
        crate::automation::validate_create(&driver, max_fail, &payloads)?;
    }
    if driver == "netbox-writeback" {
        let payloads: Vec<Value> = parsed.iter().map(|x| x.4.clone()).collect();
        crate::writeback::validate_create(max_fail, &payloads)?;
    }
    if driver == "relay-apply" {
        // #82 real-device driver: Relay config.apply typed ops.
        // Create-time shape check only; the Relay engine gate
        // (flag/kill switch/canary/planRef/typed-op grammar) is
        // re-validated at dispatch in submit_job_inner.
        if max_fail != 0 {
            return Err(ApiError::validation(
                "relay-apply requires maxFailPercent=0 (first failure/unknown aborts the rest)"));
        }
        for (_, _, _, _, payload) in &parsed {
            let apply = payload.get("apply").ok_or_else(|| ApiError::validation(
                "relay-apply target payload.apply {mode:shadow|real,canary,ops:[typed ops]} required"))?;
            let mode = apply.get("mode").and_then(|v| v.as_str()).unwrap_or_default();
            if !matches!(mode, "shadow" | "real") {
                return Err(ApiError::validation("relay-apply payload.apply.mode must be shadow|real"));
            }
            if mode == "real" && apply.get("canary").and_then(|v| v.as_bool()) != Some(true) {
                return Err(ApiError::validation(
                    "relay-apply real mode requires payload.apply.canary=true (bounded single-device cohort per job)"));
            }
            let ops = apply.get("ops").and_then(|v| v.as_array())
                .filter(|o| !o.is_empty() && o.len() <= 20)
                .ok_or_else(|| ApiError::validation(
                    "relay-apply payload.apply.ops must be 1..20 typed ops"))?;
            for op in ops {
                let kind = op.get("op").and_then(|v| v.as_str()).unwrap_or_default();
                if !matches!(kind, "set_hostname" | "set_interface_description" | "set_ntp_server" | "add_vlan" | "remove_vlan") {
                    return Err(ApiError::validation(format!(
                        "relay-apply unknown typed op '{kind}'; arbitrary CLI is refused")));
                }
            }
            for k in ["ciId", "endpointId"] {
                if let Some(v) = payload.get(k) {
                    if v.as_str().map(|x| x.trim().is_empty()).unwrap_or(true) {
                        return Err(ApiError::validation(format!(
                            "relay-apply payload.{k} must be a non-empty string when present")));
                    }
                }
            }
        }
    }
    // idempotency: same actor+key+request replays, different request 422
    let request_hash = crate::sot::canonical_hash(&json!({
        "title":title,"driver":driver,"vars":vars,"targets":targets,"maxFailPercent":max_fail}));
    if let Some(key) = s(p, "idempotencyKey").filter(|k| !k.is_empty()) {
        if key.len() > 200 { return Err(ApiError::validation("idempotencyKey too long")); }
        let existing: Option<(String, String)> = e.conn.query_row(
            "SELECT request_hash,resource_id FROM spine_idempotency WHERE actor=?1 AND idempotency_key=?2",
            params![ctx.username, key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        if let Some((h, rid)) = existing {
            if h != request_hash {
                return Err(ApiError::validation(
                    "IDEMPOTENCY_KEY_REUSE: key reused with a different request"));
            }
            let mut out = get_changeset(e, &rid)?;
            out["idempotencyReplayed"] = json!(true);
            return Ok(out);
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let vars_hash = crate::sot::canonical_hash(&vars);
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO spine_changesets(id,title,description,driver,status,vars_json,vars_hash,template_ref,secret_refs_json,max_fail_percent,created_by,created_at,updated_at,version) VALUES(?1,?2,?3,?4,'draft',?5,?6,?7,?8,?9,?10,?11,?11,1)",
            params![id, title, s(p, "description"), driver, vars.to_string(), vars_hash,
                    s(p, "templateRef"), secret_refs.to_string(), max_fail, ctx.username, now_str()])?;
        for (device_id, name, wave, seq, payload) in &parsed {
            e.conn.execute(
                "INSERT INTO spine_targets(id,changeset_id,device_id,device_name,wave,seq,status,payload_json,payload_hash) VALUES(?1,?2,?3,?4,?5,?6,'pending',?7,?8)",
                params![uuid::Uuid::new_v4().to_string(), id, device_id, name, wave, seq,
                        payload.to_string(), crate::sot::canonical_hash(payload)])?;
        }
        if let Some(key) = s(p, "idempotencyKey").filter(|k| !k.is_empty()) {
            e.conn.execute(
                "INSERT INTO spine_idempotency(actor,idempotency_key,request_hash,resource_type,resource_id,created_at) VALUES(?1,?2,?3,'changeset',?4,?5)",
                params![ctx.username, key, request_hash, id, now_str()])?;
        }
        journal(e, &id, None, None, "changeset", "draft",
                json!({"driver":driver,"targets":parsed.len()}), &ctx.username)?;
        emit(e, &ctx, "spine.changeset.created", &id, json!({"state":"draft","driver":driver}));
        Ok(())
    })?;
    audit(e, &ctx, "spine.changeset.create", &id);
    get_changeset(e, &id)
}

fn plan(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "spine.changeset.plan", PERM_WRITE)?;
    reject_unknown(p, &["id", "expectedVersion"])?;
    let id = req(p, "id")?;
    let cs = changeset_row(e, &id)?;
    check_version(&cs, p)?;
    if !matches!(cs["status"].as_str(), Some("draft" | "stale" | "rejected")) {
        return Err(ApiError::conflict(format!(
            "cannot plan from status {}", cs["status"].as_str().unwrap_or("?"))));
    }
    // freeze SoT snapshot (immutable row, same store as T1)
    let export = crate::sot::export_value(e)?;
    let text = crate::sot::canonical_json(&export);
    let snapshot_hash = crate::crypto::sha256_hex(&text);
    let snapshot_id = uuid::Uuid::new_v4().to_string();
    let targets = targets_of(e, &id)?;
    let mut manifest_targets = Vec::new();
    for t in &targets {
        let baseline = device_baseline(e, t["deviceId"].as_str().unwrap_or_default())?;
        manifest_targets.push(json!({"deviceId":t["deviceId"],"deviceName":t["deviceName"],
            "wave":t["wave"],"seq":t["seq"],"payload":t["payload"],
            "payloadHash":t["payloadHash"],"baselineHash":baseline}));
    }
    let manifest = json!({"schemaVersion":1,"changesetId":id,"title":cs["title"],
        "driver":cs["driver"],"templateRef":cs["templateRef"],"vars":cs["vars"],
        "varsHash":cs["varsHash"],"secretRefs":cs["secretRefs"],
        "snapshotId":snapshot_id,"snapshotHash":snapshot_hash,
        "baselineHash":snapshot_hash,"maxFailPercent":cs["maxFailPercent"],
        "targets":manifest_targets});
    let manifest_hash = crate::sot::canonical_hash(&manifest);
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO sot_snapshots(id,name,export_json,hash,created_by,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![snapshot_id, format!("spine-plan-{}", &manifest_hash[..8]), text,
                    snapshot_hash, ctx.username, now_str()])?;
        for t in manifest["targets"].as_array().unwrap() {
            e.conn.execute(
                "UPDATE spine_targets SET baseline_hash=?3,status='pending' WHERE changeset_id=?1 AND device_id=?2",
                params![id, t["deviceId"].as_str(), t["baselineHash"].as_str()])?;
        }
        e.conn.execute(
            "UPDATE spine_changesets SET status='planned',manifest_json=?2,manifest_hash=?3,snapshot_id=?4,snapshot_hash=?5,baseline_hash=?5,approved_by=NULL,approved_at=NULL,approval_manifest_hash=NULL,rejected_reason=NULL,version=version+1,updated_at=?6 WHERE id=?1",
            params![id, manifest.to_string(), manifest_hash, snapshot_id, snapshot_hash, now_str()])?;
        journal(e, &id, None, None, "plan", "planned",
                json!({"manifestHash":manifest_hash,"snapshotHash":snapshot_hash}), &ctx.username)?;
        emit(e, &ctx, "spine.changeset.planned", &id,
             json!({"state":"planned","manifestHash":manifest_hash}));
        Ok(())
    })?;
    audit(e, &ctx, "spine.changeset.plan", &id);
    get_changeset(e, &id)
}

fn transition(e: &Engine, p: &Value, method: &str) -> Result<Value, ApiError> {
    let perm = match method {
        "spine.changeset.approve" | "spine.changeset.reject" => PERM_APPROVE,
        _ => PERM_WRITE,
    };
    let ctx = require(e, p, method, perm)?;
    reject_unknown(p, &["id", "expectedVersion", "reason", "manifestHash"])?;
    let id = req(p, "id")?;
    let cs = changeset_row(e, &id)?;
    check_version(&cs, p)?;
    let status = cs["status"].as_str().unwrap_or_default().to_string();
    match method {
        "spine.changeset.submit" => {
            if status != "planned" {
                return Err(ApiError::conflict(format!("cannot submit from {status}")));
            }
            baseline_gate(e, &ctx, &cs)?;
            crate::itsm::in_tx(e, |e| {
                set_status(e, &id, "pending_approval")?;
                journal(e, &id, None, None, "approval", "pending_approval",
                        json!({"manifestHash":cs["manifestHash"]}), &ctx.username)?;
                emit(e, &ctx, "spine.changeset.submitted", &id, json!({"state":"pending_approval"}));
                Ok(())
            })?;
        }
        "spine.changeset.approve" => {
            if status != "pending_approval" {
                return Err(ApiError::conflict(format!("cannot approve from {status}")));
            }
            if cs["createdBy"].as_str() == Some(ctx.username.as_str()) {
                return Err(ApiError::denied(
                    "self-approval refused: approver must differ from creator"));
            }
            if let Some(h) = s(p, "manifestHash") {
                if Some(h.as_str()) != cs["manifestHash"].as_str() {
                    return Err(ApiError::conflict(
                        "approval manifestHash does not match planned manifest"));
                }
            }
            baseline_gate(e, &ctx, &cs)?;
            crate::itsm::in_tx(e, |e| {
                e.conn.execute(
                    "UPDATE spine_changesets SET status='approved',approved_by=?2,approved_at=?3,approval_manifest_hash=manifest_hash,version=version+1,updated_at=?3 WHERE id=?1",
                    params![id, ctx.username, now_str()])?;
                journal(e, &id, None, None, "approval", "approved",
                        json!({"manifestHash":cs["manifestHash"],"approvedBy":ctx.username}), &ctx.username)?;
                emit(e, &ctx, "spine.changeset.approved", &id,
                     json!({"state":"approved","manifestHash":cs["manifestHash"]}));
                Ok(())
            })?;
        }
        "spine.changeset.reject" => {
            if status != "pending_approval" {
                return Err(ApiError::conflict(format!("cannot reject from {status}")));
            }
            let reason = s(p, "reason").unwrap_or_else(|| "rejected".into());
            crate::itsm::in_tx(e, |e| {
                e.conn.execute(
                    "UPDATE spine_changesets SET status='rejected',rejected_reason=?2,version=version+1,updated_at=?3 WHERE id=?1",
                    params![id, reason, now_str()])?;
                journal(e, &id, None, None, "approval", "rejected", json!({}), &ctx.username)?;
                emit(e, &ctx, "spine.changeset.rejected", &id, json!({"state":"rejected"}));
                Ok(())
            })?;
        }
        "spine.changeset.cancel" => {
            if !matches!(status.as_str(), "draft" | "planned" | "pending_approval" | "approved" | "stale") {
                return Err(ApiError::conflict(format!(
                    "cannot cancel from {status}; unknown/running needs reconcile, never cancel-away")));
            }
            crate::itsm::in_tx(e, |e| {
                set_status(e, &id, "cancelled")?;
                journal(e, &id, None, None, "changeset", "cancelled", json!({}), &ctx.username)?;
                emit(e, &ctx, "spine.changeset.cancelled", &id, json!({"state":"cancelled"}));
                Ok(())
            })?;
        }
        _ => return Err(ApiError::validation("unknown spine transition")),
    }
    audit(e, &ctx, method, &id);
    get_changeset(e, &id)
}

// ---------------------------------------------------------------- leases
fn next_fence(e: &Engine) -> Result<i64, ApiError> {
    e.conn.execute("UPDATE spine_fencing SET next_token=next_token+1 WHERE id=1", [])?;
    Ok(e.conn.query_row("SELECT next_token FROM spine_fencing WHERE id=1", [], |r| r.get(0))?)
}
/// Acquire per-device lease. Returns fencing token, or None when a
/// live lease blocks (dependent write refused, never queued over).
fn acquire_lease(e: &Engine, device_id: &str, run_id: &str, run_target_id: &str,
                 holder: &str, ttl_secs: i64) -> Result<Option<i64>, ApiError> {
    let existing: Option<(String, i64)> = e.conn.query_row(
        "SELECT expires_at,fencing_token FROM spine_leases WHERE device_id=?1",
        params![device_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    if let Some((exp, _)) = &existing {
        if !is_expired(exp) { return Ok(None); }
    }
    let fence = next_fence(e)?;
    e.conn.execute(
        "INSERT INTO spine_leases(device_id,run_id,run_target_id,holder,fencing_token,acquired_at,heartbeat_at,expires_at) VALUES(?1,?2,?3,?4,?5,?6,?6,?7) \
         ON CONFLICT(device_id) DO UPDATE SET run_id=excluded.run_id,run_target_id=excluded.run_target_id,holder=excluded.holder,fencing_token=excluded.fencing_token,acquired_at=excluded.acquired_at,heartbeat_at=excluded.heartbeat_at,expires_at=excluded.expires_at",
        params![device_id, run_id, run_target_id, holder, fence, now_str(), expiry(ttl_secs)])?;
    Ok(Some(fence))
}
fn release_lease(e: &Engine, device_id: &str, fence: i64) -> Result<bool, ApiError> {
    // Fencing: only the current holder token may release.
    let n = e.conn.execute(
        "DELETE FROM spine_leases WHERE device_id=?1 AND fencing_token=?2",
        params![device_id, fence])?;
    Ok(n == 1)
}

// ---------------------------------------------------------------- run
/// #82 relay-apply: one target = one Relay `config.apply` job
/// (single-target canary bound, typed ops only, planRef = this
/// changeset). Core never opens a device session: the Relay
/// worker is the constrained executor with the vault credential
/// lease. Shadow mode never mutates (worker-enforced) and is
/// reported as shadow, never as applied. Any dispatch refusal is
/// `failed` (nothing was sent); a job that ran and failed with an
/// unknown outcome stays `unknown` (lease retained by spine).
fn relay_apply_execute(e: &Engine, ctx: &SessionCtx, cs: &Value, target: &Value,
                       run_id: &str)
    -> (&'static str, Option<&'static str>, String, Value) {
    let payload = target["payload"].clone();
    let device_name = target["deviceName"].as_str().unwrap_or_default().to_string();
    let fail = |code: &'static str, msg: String| {
        ("failed", Some(code), msg,
         json!({"driver":"relay-apply","deviceName":device_name,"applied":false}))
    };
    if !ctx.has(crate::relay::PERM_RELAY_SUBMIT) {
        return fail("PERMISSION_DENIED",
            "relay-apply requires relay:submit in addition to spine:write".into());
    }
    let ci_id = match crate::relay::resolve_ci_id(e, &device_name, &payload) {
        Ok(ci) => ci,
        Err(err) => return fail("NO_CI", err.message),
    };
    let apply = payload.get("apply").cloned().unwrap_or(Value::Null);
    let mode = apply.get("mode").and_then(|v| v.as_str()).unwrap_or_default().to_string();
    let req = crate::relay::SubmitRequest {
        capability: "config.apply".to_string(),
        target_ci_ids: vec![ci_id.clone()],
        endpoint_id: payload.get("endpointId").and_then(|v| v.as_str()).map(|x| x.to_string()),
        group_id: None,
        change_id: None,
        workflow_instance_id: None,
        step_ref: Some(format!("spine:{run_id}")),
        idempotency_key: Some(format!("spine-relay-apply:{run_id}:{}", target["id"].as_str().unwrap_or_default())),
        logical_operation_id: None,
        expires_at: None,
        plan_ref: Some(cs["id"].as_str().unwrap_or_default().to_string()),
        precheck: None,
        parse_debug: false,
        apply: Some(apply),
        platform_hint: None,
    };
    match crate::relay::submit_job_inner(e, ctx, req) {
        Err(err) => fail("RELAY_REFUSED", err.message),
        Ok(job) => {
            let result = job["results"].as_array().and_then(|a| a.first()).cloned()
                .unwrap_or(Value::Null);
            let evidence = json!({"driver":"relay-apply","deviceName":device_name,
                "ciId":ci_id,"relayJobId":job["jobId"],"mode":mode,
                "applied": mode == "real" && job["failureCode"].is_null(),
                "evidenceIds":job["evidenceIds"],
                "summary":result["summary"],"details":result["details"]});
            if let Some(code) = job["failureCode"].as_str().filter(|c| !c.is_empty()) {
                let unknown = result["details"]["outcome"].as_str() == Some("unknown")
                    || code == "POSTCHECK_FAILED";
                if unknown {
                    ("unknown", Some("OUTCOME_UNKNOWN"),
                     format!("relay config.apply outcome unknown ({code}); reconcile, never blind retry"),
                     evidence)
                } else {
                    ("failed", Some("RELAY_JOB_FAILED"),
                     format!("relay config.apply failed ({code}): {}",
                             result["summary"].as_str().unwrap_or("no summary")),
                     evidence)
                }
            } else if mode == "shadow" {
                ("succeeded", None,
                 "relay config.apply shadow: diff computed, nothing mutated".into(), evidence)
            } else {
                ("succeeded", None,
                 format!("relay config.apply real canary applied + post-check passed: {}",
                         result["summary"].as_str().unwrap_or("completed")), evidence)
            }
        }
    }
}

fn run_start(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "spine.run.start", PERM_WRITE)?;
    reject_unknown(p, &["changesetId", "idempotencyKey", "leaseTtlSeconds"])?;
    let cs_id = req(p, "changesetId")?;
    let cs = changeset_row(e, &cs_id)?;
    // idempotent replay before state checks: same key returns the run
    if let Some(key) = s(p, "idempotencyKey").filter(|k| !k.is_empty()) {
        if key.len() > 200 { return Err(ApiError::validation("idempotencyKey too long")); }
        let existing: Option<String> = e.conn.query_row(
            "SELECT id FROM spine_runs WHERE changeset_id=?1 AND idempotency_key=?2",
            params![cs_id, key], |r| r.get(0)).optional()?;
        if let Some(run_id) = existing {
            let mut out = run_row(e, &run_id)?;
            out["idempotencyReplayed"] = json!(true);
            return Ok(out);
        }
    }
    if cs["status"].as_str() != Some("approved") {
        return Err(ApiError::conflict(format!(
            "run requires approved changeset, status is {}",
            cs["status"].as_str().unwrap_or("?"))));
    }
    if cs["approvalManifestHash"] != cs["manifestHash"] {
        return Err(ApiError::conflict("approval does not bind to current manifest"));
    }
    baseline_gate(e, &ctx, &cs)?;
    if cs["driver"].as_str() == Some("config-push") && crate::push::kill_switch_engaged(e) {
        return Err(ApiError::conflict(
            "KILL_SWITCH_ENGAGED: config-push kill switch is engaged; run refused, changeset stays approved"));
    }
    let ttl = p.get("leaseTtlSeconds").and_then(|v| v.as_i64()).unwrap_or(300);
    if !(1..=3600).contains(&ttl) {
        return Err(ApiError::validation("leaseTtlSeconds must be 1..=3600"));
    }
    let run_id = uuid::Uuid::new_v4().to_string();
    let targets = targets_of(e, &cs_id)?;
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO spine_runs(id,changeset_id,status,manifest_hash,idempotency_key,started_by,started_at,version) VALUES(?1,?2,'running',?3,?4,?5,?6,1)",
            params![run_id, cs_id, cs["manifestHash"].as_str(),
                    s(p, "idempotencyKey"), ctx.username, now_str()])?;
        set_status(e, &cs_id, "running")?;
        journal(e, &cs_id, Some(&run_id), None, "run", "running",
                json!({"manifestHash":cs["manifestHash"],"driver":cs["driver"]}), &ctx.username)?;
        emit(e, &ctx, "spine.run.started", &cs_id,
             json!({"state":"running","runId":run_id,"driver":cs["driver"]}));
        Ok(())
    })?;

    let total = targets.len() as i64;
    let max_fail = cs["maxFailPercent"].as_i64().unwrap_or(0);
    let (mut succeeded, mut failed, mut unknown, mut skipped) = (0i64, 0i64, 0i64, 0i64);
    let mut abort = false;
    let mut current_wave: Option<i64> = None;
    for t in &targets {
        let wave = t["wave"].as_i64().unwrap_or(1);
        if current_wave != Some(wave) {
            // wave boundary: max-fail gate over all targets
            if current_wave.is_some() && total > 0 && failed * 100 > max_fail * total {
                abort = true;
            }
            current_wave = Some(wave);
        }
        let target_id = t["id"].as_str().unwrap_or_default().to_string();
        let device_id = t["deviceId"].as_str().unwrap_or_default().to_string();
        let run_target_id = uuid::Uuid::new_v4().to_string();
        if abort {
            skipped += 1;
            crate::itsm::in_tx(e, |e| {
                e.conn.execute(
                    "INSERT INTO spine_run_targets(id,run_id,target_id,device_id,wave,status,error_code,message,started_at,finished_at) VALUES(?1,?2,?3,?4,?5,'skipped','MAX_FAIL_ABORT','skipped: max-fail threshold exceeded in an earlier wave',?6,?6)",
                    params![run_target_id, run_id, target_id, device_id, wave, now_str()])?;
                e.conn.execute("UPDATE spine_targets SET status='skipped' WHERE id=?1", params![target_id])?;
                journal(e, &cs_id, Some(&run_id), Some(&target_id), "target", "skipped",
                        json!({"wave":wave}), &ctx.username)?;
                Ok(())
            })?;
            continue;
        }
        // lease + write-ahead intent in ONE committed tx, BEFORE driver
        let fence = crate::itsm::in_tx(e, |e| {
            let fence = acquire_lease(e, &device_id, &run_id, &run_target_id, &ctx.username, ttl)?;
            e.conn.execute(
                "INSERT INTO spine_run_targets(id,run_id,target_id,device_id,wave,status,fencing_token,started_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![run_target_id, run_id, target_id, device_id, wave,
                        if fence.is_some() { "running" } else { "failed" }, fence, now_str()])?;
            journal(e, &cs_id, Some(&run_id), Some(&target_id), "intent",
                    if fence.is_some() { "running" } else { "lease_conflict" },
                    json!({"wave":wave,"fencingToken":fence,"payloadHash":t["payloadHash"]}),
                    &ctx.username)?;
            Ok(fence)
        })?;
        let Some(fence) = fence else {
            failed += 1;
            crate::itsm::in_tx(e, |e| {
                e.conn.execute(
                    "UPDATE spine_run_targets SET error_code='LEASE_CONFLICT',message='device lease held by another run; dependent write refused',finished_at=?2 WHERE id=?1",
                    params![run_target_id, now_str()])?;
                e.conn.execute("UPDATE spine_targets SET status='failed' WHERE id=?1", params![target_id])?;
                journal(e, &cs_id, Some(&run_id), Some(&target_id), "outcome", "failed",
                        json!({"errorCode":"LEASE_CONFLICT"}), &ctx.username)?;
                Ok(())
            })?;
            continue;
        };
        // ---- driver dispatch (noop simulate is explicit test
        // input; config-push verifies its envelope in push.rs)
        let driver_name = cs["driver"].as_str().unwrap_or("noop").to_string();
        let (state, code, message, evidence) = if driver_name == "config-push" {
            let out = crate::push::execute(e, &ctx, &cs, t, &run_id);
            (out.state, out.code, out.message, out.evidence)
        } else if driver_name == "ansible-local" || driver_name == "awx-remote" {
            let out = crate::automation::execute(e, &ctx, &cs, t, &run_id);
            (out.state, out.code, out.message, out.evidence)
        } else if driver_name == "netbox-writeback" {
            let out = crate::writeback::execute(e, &ctx, &cs, t, &run_id);
            (out.state, out.code, out.message, out.evidence)
        } else if driver_name == "relay-apply" {
            relay_apply_execute(e, &ctx, &cs, t, &run_id)
        } else {
            let simulate = t["payload"].get("simulate").and_then(|v| v.as_str()).unwrap_or("ok");
            let (state, code, message) = match simulate {
                "ok" => ("succeeded", None, "noop driver: no device touched"),
                "fail" => ("failed", Some("DRIVER_FAILED"), "noop driver simulated failure"),
                "unknown" | "crash-after-intent" => ("unknown", Some("OUTCOME_UNKNOWN"),
                    "outcome unknown; lease retained until human reconcile — never blind retry"),
                _ => ("failed", Some("VALIDATION_FAILED"), "unknown simulate value"),
            };
            (state, code, message.to_string(),
             json!({"driver":"noop","simulate":simulate,"fencingToken":fence}))
        };
        match state {
            "succeeded" => succeeded += 1,
            "failed" => failed += 1,
            _ => unknown += 1,
        }
        // config-push/automation max-fail=0: first failure/unknown aborts rest.
        if driver_name != "noop" && state != "succeeded" { abort = true; }
        crate::itsm::in_tx(e, |e| {
            // fencing check: outcome writes only if we still hold lease
            let holder: Option<i64> = e.conn.query_row(
                "SELECT fencing_token FROM spine_leases WHERE device_id=?1",
                params![device_id], |r| r.get(0)).optional()?;
            if holder != Some(fence) {
                journal(e, &cs_id, Some(&run_id), Some(&target_id), "outcome", "stale_fence_rejected",
                        json!({"fencingToken":fence}), &ctx.username)?;
                e.conn.execute(
                    "UPDATE spine_run_targets SET status='unknown',error_code='STALE_FENCE_REJECTED',message='lease lost to a newer holder; outcome not applied',finished_at=?2 WHERE id=?1",
                    params![run_target_id, now_str()])?;
                e.conn.execute("UPDATE spine_targets SET status='unknown' WHERE id=?1", params![target_id])?;
                return Ok(());
            }
            e.conn.execute(
                "UPDATE spine_run_targets SET status=?2,error_code=?3,message=?4,evidence_json=?5,finished_at=?6 WHERE id=?1",
                params![run_target_id, state, code, message,
                        evidence.to_string(),
                        now_str()])?;
            e.conn.execute("UPDATE spine_targets SET status=?2 WHERE id=?1",
                           params![target_id, state])?;
            journal(e, &cs_id, Some(&run_id), Some(&target_id), "outcome", state,
                    json!({"errorCode":code,"fencingToken":fence}), &ctx.username)?;
            if state != "unknown" {
                release_lease(e, &device_id, fence)?;
            }
            Ok(())
        })?;
    }
    let run_status = if unknown > 0 { "unknown" }
        else if failed == 0 && skipped == 0 { "completed" }
        else if succeeded > 0 { "partial" } else { "failed" };
    let summary = json!({"total":total,"succeeded":succeeded,"failed":failed,
        "unknown":unknown,"skipped":skipped,"maxFailPercent":max_fail,"driver":cs["driver"]});
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE spine_runs SET status=?2,finished_at=?3,summary_json=?4,version=version+1 WHERE id=?1",
            params![run_id, run_status, now_str(), summary.to_string()])?;
        set_status(e, &cs_id, run_status)?;
        journal(e, &cs_id, Some(&run_id), None, "run", run_status, summary.clone(), &ctx.username)?;
        emit(e, &ctx, "spine.run.finished", &cs_id,
             json!({"state":run_status,"runId":run_id}));
        Ok(())
    })?;
    audit(e, &ctx, "spine.run.start", &cs_id);
    run_row(e, &run_id)
}

/// Human reconcile of unknown targets: verdict per target.
/// unknown verdict keeps lease + unknown (blocks dependent writes).
fn run_reconcile(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "spine.run.reconcile", PERM_WRITE)?;
    reject_unknown(p, &["runId", "verdicts"])?;
    let run_id = req(p, "runId")?;
    let run = run_row(e, &run_id)?;
    let cs_id = run["changesetId"].as_str().unwrap_or_default().to_string();
    let verdicts = p.get("verdicts").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    if verdicts.is_empty() {
        return Err(ApiError::validation("verdicts {targetId: succeeded|failed|unknown} required"));
    }
    for (target_id, verdict) in &verdicts {
        let verdict = verdict.as_str().unwrap_or_default();
        if !matches!(verdict, "succeeded" | "failed" | "unknown") {
            return Err(ApiError::validation("verdict must be succeeded|failed|unknown"));
        }
        let row: Option<(String, String, Option<i64>, String)> = e.conn.query_row(
            "SELECT id,device_id,fencing_token,status FROM spine_run_targets WHERE run_id=?1 AND target_id=?2",
            params![run_id, target_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()?;
        let Some((rt_id, device_id, fence, status)) = row else {
            return Err(ApiError::validation(format!("target not in run: {target_id}")));
        };
        if status != "unknown" {
            return Err(ApiError::conflict(format!(
                "target is {status}, only unknown targets reconcile")));
        }
        crate::itsm::in_tx(e, |e| {
            journal(e, &cs_id, Some(&run_id), Some(target_id), "reconcile", verdict,
                    json!({"verdict":verdict,"by":ctx.username}), &ctx.username)?;
            if verdict != "unknown" {
                e.conn.execute(
                    "UPDATE spine_run_targets SET status=?2,message='reconciled by operator verdict',finished_at=?3 WHERE id=?1",
                    params![rt_id, verdict, now_str()])?;
                e.conn.execute("UPDATE spine_targets SET status=?2 WHERE id=?1",
                               params![target_id, verdict])?;
                if let Some(f) = fence { release_lease(e, &device_id, f)?; }
            }
            Ok(())
        })?;
    }
    // recompute run/changeset status from run targets
    let counts: Vec<(String, i64)> = {
        let mut st = e.conn.prepare(
            "SELECT status,COUNT(*) FROM spine_run_targets WHERE run_id=?1 GROUP BY status")?;
        let rows = st.query_map(params![run_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let get = |k: &str| counts.iter().find(|(s, _)| s == k).map(|(_, n)| *n).unwrap_or(0);
    let (ok, bad, unk, skip) = (get("succeeded"), get("failed"), get("unknown"), get("skipped"));
    let status = if unk > 0 { "unknown" }
        else if bad == 0 && skip == 0 { "completed" }
        else if ok > 0 { "partial" } else { "failed" };
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE spine_runs SET status=?2,version=version+1 WHERE id=?1",
            params![run_id, status])?;
        set_status(e, &cs_id, status)?;
        emit(e, &ctx, "spine.run.reconciled", &cs_id,
             json!({"state":status,"runId":run_id}));
        Ok(())
    })?;
    audit(e, &ctx, "spine.run.reconcile", &cs_id);
    run_row(e, &run_id)
}

/// Recovery sweep: expired leases whose target is still
/// running/unknown become UNKNOWN (never auto-resume writes).
/// force=true (spine:admin) expires leases immediately for drills.
fn reconcile_sweep(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let force = p.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
    let ctx = require(e, p, "spine.reconcile",
                      if force { PERM_ADMIN } else { PERM_WRITE })?;
    reject_unknown(p, &["force"])?;
    let mut st = e.conn.prepare(
        "SELECT device_id,run_id,run_target_id,fencing_token,expires_at FROM spine_leases")?;
    let leases: Vec<(String, String, String, i64, String)> = st.query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    })?.collect::<Result<Vec<_>, _>>()?;
    drop(st);
    let mut marked = Vec::new();
    for (device_id, run_id, rt_id, fence, expires) in leases {
        if !force && !is_expired(&expires) { continue; }
        let row: Option<(String, String)> = e.conn.query_row(
            "SELECT status,target_id FROM spine_run_targets WHERE id=?1",
            params![rt_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let Some((status, target_id)) = row else { continue };
        if !matches!(status.as_str(), "running" | "unknown") { continue; }
        let cs_id: String = e.conn.query_row(
            "SELECT changeset_id FROM spine_runs WHERE id=?1", params![run_id], |r| r.get(0))?;
        crate::itsm::in_tx(e, |e| {
            e.conn.execute(
                "UPDATE spine_run_targets SET status='unknown',error_code='LEASE_EXPIRED_UNKNOWN',message='lease expired with outcome unproven; human reconcile required' WHERE id=?1",
                params![rt_id])?;
            e.conn.execute("UPDATE spine_targets SET status='unknown' WHERE id=?1",
                           params![target_id])?;
            e.conn.execute("UPDATE spine_runs SET status='unknown',version=version+1 WHERE id=?1",
                           params![run_id])?;
            set_status(e, &cs_id, "unknown")?;
            journal(e, &cs_id, Some(&run_id), Some(&target_id), "recovery", "unknown",
                    json!({"deviceId":device_id,"fencingToken":fence,"force":force}), &ctx.username)?;
            emit(e, &ctx, "spine.run.unknown", &cs_id,
                 json!({"state":"unknown","runId":run_id}));
            Ok(())
        })?;
        marked.push(json!({"deviceId":device_id,"runId":run_id,"targetId":target_id}));
    }
    audit(e, &ctx, "spine.reconcile", "spine");
    Ok(json!({"markedUnknown": marked, "count": marked.len()}))
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "spine.changeset.create" => create(e, p),
        "spine.changeset.plan" => plan(e, p),
        "spine.changeset.submit" | "spine.changeset.approve"
        | "spine.changeset.reject" | "spine.changeset.cancel" => transition(e, p, method),
        "spine.changeset.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["limit", "cursor", "status"])?;
            let cursor = s(p, "cursor").unwrap_or_default();
            let mut sql = "SELECT id FROM spine_changesets WHERE id>?1".to_string();
            let mut args: Vec<rusqlite::types::Value> = vec![cursor.into()];
            if let Some(st) = s(p, "status") {
                args.push(st.into());
                sql += &format!(" AND status=?{}", args.len());
            }
            sql += &format!(" ORDER BY id LIMIT {}", limit(p)? + 1);
            let mut st = e.conn.prepare(&sql)?;
            let ids: Vec<String> = st.query_map(rusqlite::params_from_iter(args.iter()),
                |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?;
            let next = if ids.len() as i64 > limit(p)? {
                Some(ids[limit(p)? as usize - 1].clone())
            } else { None };
            let items = ids.iter().take(limit(p)? as usize)
                .map(|id| changeset_row(e, id)).collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"items": items, "nextCursor": next}))
        }
        "spine.changeset.get" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["id"])?;
            get_changeset(e, &req(p, "id")?)
        }
        "spine.target.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["changesetId"])?;
            Ok(json!({"items": targets_of(e, &req(p, "changesetId")?)?}))
        }
        "spine.run.start" => run_start(e, p),
        "spine.run.reconcile" => run_reconcile(e, p),
        "spine.run.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["limit", "changesetId"])?;
            let mut sql = "SELECT id FROM spine_runs WHERE 1=1".to_string();
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(cs) = s(p, "changesetId") {
                args.push(cs.into());
                sql += &format!(" AND changeset_id=?{}", args.len());
            }
            sql += &format!(" ORDER BY started_at DESC,id DESC LIMIT {}", limit(p)?);
            let mut st = e.conn.prepare(&sql)?;
            let ids: Vec<String> = st.query_map(rusqlite::params_from_iter(args.iter()),
                |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?;
            let items = ids.iter().map(|id| run_row(e, id)).collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"items": items, "nextCursor": Value::Null}))
        }
        "spine.run.get" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["id"])?;
            run_row(e, &req(p, "id")?)
        }
        "spine.lease.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &[])?;
            let mut st = e.conn.prepare(
                "SELECT device_id,run_id,run_target_id,holder,fencing_token,acquired_at,expires_at FROM spine_leases ORDER BY device_id")?;
            let rows = st.query_map([], |r| {
                let exp = r.get::<_, String>(6)?;
                Ok(json!({"deviceId":r.get::<_,String>(0)?,"runId":r.get::<_,String>(1)?,
                    "runTargetId":r.get::<_,String>(2)?,"holder":r.get::<_,String>(3)?,
                    "fencingToken":r.get::<_,i64>(4)?,"acquiredAt":r.get::<_,String>(5)?,
                    "expiresAt":exp,"expired":is_expired(&exp)}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        "spine.lease.release" => {
            // Admin force-release, fencing-checked: caller must name
            // the current token, so a stale holder cannot release a
            // newer lease. Unknown targets stay unknown.
            let ctx = require(e, p, method, PERM_ADMIN)?;
            reject_unknown(p, &["deviceId", "fencingToken"])?;
            let device_id = req(p, "deviceId")?;
            let fence = p.get("fencingToken").and_then(|v| v.as_i64())
                .ok_or_else(|| ApiError::validation("fencingToken required"))?;
            if !release_lease(e, &device_id, fence)? {
                return Err(ApiError::conflict(
                    "STALE_FENCE_REJECTED: fencing token is not the current lease holder"));
            }
            audit(e, &ctx, method, &device_id);
            Ok(json!({"deviceId": device_id, "released": true}))
        }
        "spine.journal.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["changesetId", "limit"])?;
            let cs_id = req(p, "changesetId")?;
            let mut st = e.conn.prepare(&format!(
                "SELECT id,run_id,target_id,phase,state,payload_json,prev_hash,hash,actor,created_at FROM spine_journal WHERE changeset_id=?1 ORDER BY rowid LIMIT {}",
                limit(p)?))?;
            let rows = st.query_map(params![cs_id], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"runId":r.get::<_,Option<String>>(1)?,
                    "targetId":r.get::<_,Option<String>>(2)?,"phase":r.get::<_,String>(3)?,
                    "state":r.get::<_,String>(4)?,
                    "payload":serde_json::from_str::<Value>(&r.get::<_,String>(5)?).unwrap_or(Value::Null),
                    "prevHash":r.get::<_,String>(6)?,"hash":r.get::<_,String>(7)?,
                    "actor":r.get::<_,String>(8)?,"createdAt":r.get::<_,String>(9)?}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        "spine.reconcile" => reconcile_sweep(e, p),
        "spine.driver.list" => {
            require(e, p, method, PERM_READ)?;
            Ok(json!({"items": [
                {"name":"noop","available":true,"touchesDevices":false,
                 "description":"T2 spine proof driver; simulate ok|fail|unknown per target payload"},
                {"name":"config-push","available":true,"touchesDevices":false,
                 "simulated":true,"transport":"lab-simulated",
                 "description":"#83 T5 EOS full / IOS degraded / FortiOS refused; lab-simulated transport only (Relay config.apply does not exist), kill switch + max-fail 0"},
                {"name":"ansible-local","available":true,"touchesDevices":false,
                 "simulated":true,"transport":"lab-simulated","readOnly":true,
                 "description":"#83 T6 lightweight AWX read-only: git-pinned scanned playbook, frozen inventory, typed vars, EE digest; lab-simulated runner (EE sandbox not wired)"},
                {"name":"netbox-writeback","available":true,"touchesDevices":false,
                 "simulated":false,"transport":"netbox-adapter|lab-simulated",
                 "description":"#83 T7 governed NetBox update-only single-object molecule_* custom fields; ETag CAS probe blocks unproven, 60m approval, durable outbox + read-back; lab-simulated without vault-ref credential"},
                {"name":"relay-apply","available":true,"touchesDevices":true,
                 "simulated":false,"transport":"relay-config-apply",
                 "description":"#82/#86 real device change via Relay config.apply typed ops only (set_hostname/set_interface_description/set_ntp_server/add_vlan/remove_vlan), shadow|real canary, planRef=changeset, relayConfigApply flag + kill switch gated, max-fail 0; payload {ciId?,endpointId?,apply:{mode,canary,ops}}"},
                {"name":"awx-remote","available":true,"touchesDevices":true,
                 "simulated":false,"transport":"awx-adapter","readOnly":true,
                 "description":"#83 T6 external AWX read-only: job-template launch + poll via adapter connection, unknown on poll ambiguity"},
            ]}))
        }
        _ => Err(ApiError::validation("unknown spine method")),
    }
}
