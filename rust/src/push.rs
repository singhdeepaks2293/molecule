//! #83 T5 native config-push driver (3/3 agree v2).
//!
//! Honest transport story: the existing Relay is read-only
//! (inventory.collect / config.fetch / config.backup / precheck /
//! verify; `config.apply` is refused there and the worker is not
//! in this repo), so T5 does NOT pretend to push to real devices.
//! It ships the typed driver + envelope verification + a clearly
//! labelled simulated/lab transport (`lab-simulated`) whose device
//! running-config lives in `push_lab_devices`. A real Relay
//! config.apply transport can slot behind the same envelope later
//! without changing changeset/approval semantics.
//!
//! Invariants:
//! - envelope verify before any mutation: payload platform +
//!   configRenderId + artifactHash must match a frozen T4 artifact
//!   for exactly this device, and the artifact content must hash
//!   to that hash; the changeset manifest/approval already bind
//!   the payload, so approval binds the envelope;
//! - EOS v1 full driver (atomic session-commit semantics in lab);
//!   IOS degraded explicit: no atomicity claim, requires
//!   payload.acknowledgeDegraded=true; FortiOS refused outright;
//! - backup hash of prior running config recorded before apply
//!   (hash only — raw running config is never persisted in push
//!   records/evidence);
//! - dry-run mode (changeset vars.mode, default dryrun) computes
//!   diff + backup hash and mutates nothing;
//! - post-check re-reads running config after apply and compares
//!   normalized content to the artifact; mismatch => UNKNOWN
//!   (lease retained by spine, human reconcile), never success;
//! - timeout-after/before-apply => UNKNOWN, never blind retry;
//! - max-fail is forced to 0 for config-push changesets (spine
//!   aborts remaining targets after first failure/unknown);
//! - global kill switch (push:admin) blocks run start and every
//!   target execution.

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

pub const PERM_READ: &str = "push:read";
pub const PERM_WRITE: &str = "push:write";
pub const PERM_ADMIN: &str = "push:admin";
pub const TRANSPORT: &str = "lab-simulated";
pub const PLATFORMS: &[&str] = &["eos", "ios", "fortios"];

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
    let _ = crate::events::emit_aaa(e, event, "config_push", id, ctx, payload);
}
fn limit(p: &Value) -> Result<i64, ApiError> {
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&n) { return Err(ApiError::validation("limit must be 1..=200")); }
    Ok(n)
}
fn normalize(text: &str) -> String {
    text.lines().map(|l| l.trim_end()).filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>().join("\n")
}
fn hash_text(text: &str) -> String { crate::crypto::sha256_hex(text) }

pub fn kill_switch_engaged(e: &Engine) -> bool {
    e.conn.query_row(
        "SELECT kill_switch FROM push_settings WHERE id=1", [], |r| r.get::<_, i64>(0))
        .map(|v| v != 0).unwrap_or(true) // fail closed if unreadable
}

/// Create-time validation called by spine for driver=config-push.
pub fn validate_create(max_fail: i64, vars: &Value, payloads: &[Value]) -> Result<(), ApiError> {
    if max_fail != 0 {
        return Err(ApiError::validation(
            "config-push requires maxFailPercent=0 (first failure/unknown aborts the rest)"));
    }
    if let Some(mode) = vars.get("mode") {
        if !matches!(mode.as_str(), Some("dryrun" | "apply")) {
            return Err(ApiError::validation("vars.mode must be dryrun|apply"));
        }
    }
    for payload in payloads {
        let platform = payload.get("platform").and_then(|v| v.as_str()).unwrap_or_default();
        if !PLATFORMS.contains(&platform) {
            return Err(ApiError::validation(
                "config-push target payload.platform must be eos|ios|fortios"));
        }
        if payload.get("configRenderId").and_then(|v| v.as_str()).unwrap_or_default().is_empty()
            || payload.get("artifactHash").and_then(|v| v.as_str())
                .map(|h| h.len() != 64).unwrap_or(true) {
            return Err(ApiError::validation(
                "config-push target payload needs configRenderId + artifactHash (frozen T4 artifact envelope)"));
        }
        if let Some(t) = payload.get("transport").and_then(|v| v.as_str()) {
            if t != TRANSPORT {
                return Err(ApiError::validation(format!(
                    "transport {t} not available in T5 (only {TRANSPORT}; Relay config.apply does not exist yet)")));
            }
        }
        if let Some(f) = payload.get("labFault").and_then(|v| v.as_str()) {
            if !matches!(f, "timeout-after-apply" | "timeout-before-apply"
                             | "apply-rejected" | "postcheck-fail") {
                return Err(ApiError::validation("unknown labFault value"));
            }
        }
    }
    Ok(())
}

pub struct Outcome {
    pub state: &'static str, // succeeded | failed | unknown
    pub code: Option<&'static str>,
    pub message: String,
    pub evidence: Value,
}

/// Execute one config-push target. Called by spine AFTER lease +
/// write-ahead intent are committed. Never returns Err: every
/// refusal/failure is a typed outcome + a push record row.
pub fn execute(e: &Engine, ctx: &SessionCtx, cs: &Value, target: &Value,
               run_id: &str) -> Outcome {
    let cs_id = cs["id"].as_str().unwrap_or_default().to_string();
    let target_id = target["id"].as_str().unwrap_or_default().to_string();
    let device_id = target["deviceId"].as_str().unwrap_or_default().to_string();
    let payload = target["payload"].clone();
    let platform = payload.get("platform").and_then(|v| v.as_str())
        .unwrap_or_default().to_string();
    let mode = cs["vars"].get("mode").and_then(|v| v.as_str())
        .unwrap_or("dryrun").to_string();
    let artifact_hash = payload.get("artifactHash").and_then(|v| v.as_str())
        .unwrap_or_default().to_string();
    let envelope_hash = crate::sot::canonical_hash(&json!({
        "manifestHash": cs["manifestHash"], "deviceId": device_id,
        "platform": platform, "artifactHash": artifact_hash,
        "configRenderId": payload.get("configRenderId"),
        "mode": mode, "transport": TRANSPORT}));
    let degraded = platform == "ios";

    let mut record = json!({
        "id": uuid::Uuid::new_v4().to_string(), "changesetId": cs_id,
        "runId": run_id, "targetId": target_id, "deviceId": device_id,
        "platform": platform, "transport": TRANSPORT, "mode": mode,
        "envelopeHash": envelope_hash, "artifactHash": artifact_hash,
        "backupHash": Value::Null, "diffHash": Value::Null,
        "postcheck": "not-run", "degraded": degraded,
        "simulated": true,
    });
    let finish = |e: &Engine, state: &'static str, code: Option<&'static str>,
                  message: String, record: &Value| -> Outcome {
        let mut rec = record.clone();
        rec["status"] = json!(state);
        rec["errorCode"] = json!(code);
        let _ = crate::itsm::in_tx(e, |e| {
            e.conn.execute(
                "INSERT INTO push_records(id,changeset_id,run_id,target_id,device_id,platform,transport,mode,status,error_code,envelope_hash,artifact_hash,backup_hash,diff_hash,postcheck,degraded,message,created_by,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)",
                params![rec["id"].as_str(), rec["changesetId"].as_str(), rec["runId"].as_str(),
                        rec["targetId"].as_str(), rec["deviceId"].as_str(), rec["platform"].as_str(),
                        TRANSPORT, rec["mode"].as_str(), state, code,
                        rec["envelopeHash"].as_str(), rec["artifactHash"].as_str(),
                        rec["backupHash"].as_str(), rec["diffHash"].as_str(),
                        rec["postcheck"].as_str(), if degraded { 1 } else { 0 },
                        message, ctx.username, now_str()])?;
            emit(e, ctx, "push.attempt.recorded", rec["id"].as_str().unwrap_or_default(),
                 json!({"state": state, "platform": platform, "mode": mode,
                        "manifestHash": cs["manifestHash"]}));
            Ok(())
        });
        Outcome { state, code, message, evidence: rec }
    };

    if kill_switch_engaged(e) {
        return finish(e, "failed", Some("KILL_SWITCH_ENGAGED"),
            "config-push kill switch is engaged; nothing was sent".into(), &record);
    }
    if platform == "fortios" {
        return finish(e, "failed", Some("PLATFORM_UNSUPPORTED"),
            "FortiOS config-push is refused in T5 (no driver); nothing was sent".into(), &record);
    }
    if degraded && payload.get("acknowledgeDegraded").and_then(|v| v.as_bool()) != Some(true) {
        return finish(e, "failed", Some("DEGRADED_ACK_REQUIRED"),
            "IOS driver is degraded (no atomic session commit/rollback guarantee); \
             payload.acknowledgeDegraded=true is required".into(), &record);
    }
    // Envelope verify: frozen artifact for exactly this device.
    let render_id = payload.get("configRenderId").and_then(|v| v.as_str()).unwrap_or_default();
    let artifact: Option<(String, String)> = e.conn.query_row(
        "SELECT content,artifact_hash FROM config_artifacts WHERE render_id=?1 AND device_id=?2",
        params![render_id, device_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional().unwrap_or(None);
    let Some((content, stored_hash)) = artifact else {
        return finish(e, "failed", Some("ENVELOPE_ARTIFACT_NOT_FOUND"),
            "envelope verify failed: no frozen artifact for this render+device".into(), &record);
    };
    if stored_hash != artifact_hash || hash_text(&content) != artifact_hash {
        return finish(e, "failed", Some("ENVELOPE_HASH_MISMATCH"),
            "envelope verify failed: artifact hash does not match frozen content".into(), &record);
    }
    // Lab transport device (simulated, honest).
    let lab: Option<(String, String)> = e.conn.query_row(
        "SELECT platform,running_config FROM push_lab_devices WHERE device_id=?1",
        params![device_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional().unwrap_or(None);
    let Some((lab_platform, running)) = lab else {
        return finish(e, "failed", Some("LAB_DEVICE_NOT_SEEDED"),
            "no lab-simulated device seeded for this target; T5 has no real-device \
             transport (Relay config.apply does not exist yet)".into(), &record);
    };
    if lab_platform != platform {
        return finish(e, "failed", Some("PLATFORM_MISMATCH"),
            format!("lab device platform {lab_platform} != envelope platform {platform}"),
            &record);
    }
    // Backup hash BEFORE any mutation (hash only, never raw config).
    record["backupHash"] = json!(hash_text(&running));
    let desired = normalize(&content);
    let current = normalize(&running);
    let diff_lines: Vec<String> = {
        let cur: std::collections::HashSet<&str> = current.lines().collect();
        let des: std::collections::HashSet<&str> = desired.lines().collect();
        let mut d: Vec<String> = desired.lines().filter(|l| !cur.contains(l))
            .map(|l| format!("+ {l}")).collect();
        d.extend(current.lines().filter(|l| !des.contains(l)).map(|l| format!("- {l}")));
        d
    };
    record["diffHash"] = json!(hash_text(&diff_lines.join("\n")));
    record["diffLines"] = json!(diff_lines.len());

    if mode == "dryrun" {
        record["postcheck"] = json!("not-run-dryrun");
        return finish(e, "succeeded", None,
            format!("dry-run (lab-simulated, {platform}{}): {} diff lines, backup hash recorded, nothing mutated",
                    if degraded { ", degraded" } else { "" }, diff_lines.len()),
            &record);
    }
    let fault = payload.get("labFault").and_then(|v| v.as_str()).unwrap_or_default();
    let apply = |e: &Engine, new_running: &str| {
        let _ = e.conn.execute(
            "UPDATE push_lab_devices SET running_config=?2,version=version+1,updated_at=?3 WHERE device_id=?1",
            params![device_id, new_running, now_str()]);
    };
    match fault {
        "timeout-before-apply" => {
            record["postcheck"] = json!("unknown");
            return finish(e, "unknown", Some("OUTCOME_UNKNOWN"),
                "transport timed out before apply confirmation; outcome unknown, \
                 lease retained until human reconcile — never blind retry".into(), &record);
        }
        "apply-rejected" => {
            return finish(e, "failed", Some("APPLY_REJECTED"),
                "device rejected the config session; nothing applied".into(), &record);
        }
        "timeout-after-apply" => {
            apply(e, &content);
            record["postcheck"] = json!("unknown");
            return finish(e, "unknown", Some("OUTCOME_UNKNOWN"),
                "transport timed out after apply; outcome unknown, lease retained \
                 until human reconcile — never blind retry".into(), &record);
        }
        "postcheck-fail" => {
            apply(e, &format!("{content}\n! unexpected drift\n"));
        }
        _ => apply(e, &content),
    }
    // Post-check: re-read and compare normalized running vs artifact.
    let after: String = e.conn.query_row(
        "SELECT running_config FROM push_lab_devices WHERE device_id=?1",
        params![device_id], |r| r.get(0)).unwrap_or_default();
    if normalize(&after) == desired {
        record["postcheck"] = json!("passed");
        finish(e, "succeeded", None,
            format!("applied (lab-simulated, {platform}{}); backup hash recorded, post-check passed",
                    if degraded { ", degraded: no atomicity guarantee" } else { ", atomic session commit" }),
            &record)
    } else {
        record["postcheck"] = json!("failed");
        finish(e, "unknown", Some("POSTCHECK_FAILED"),
            "post-check mismatch after apply; device state unproven, lease retained \
             until human reconcile — never blind rollback".into(), &record)
    }
}

// ---------------------------------------------------------------- RPC
fn status(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "push.status", PERM_READ)?;
    reject_unknown(p, &[])?;
    let row: Option<(i64, Option<String>, Option<String>, Option<String>)> = e.conn.query_row(
        "SELECT kill_switch,reason,updated_by,updated_at FROM push_settings WHERE id=1",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()?;
    let (ks, reason, by, at) = row.unwrap_or((1, None, None, None));
    Ok(json!({
        "killSwitchEngaged": ks != 0, "killSwitchReason": reason,
        "killSwitchUpdatedBy": by, "killSwitchUpdatedAt": at,
        "transport": TRANSPORT, "simulated": true,
        "relayApplyAvailable": true,
        "transportNote": "T5 changeset push is lab-simulated; real device apply is Relay config.apply typed ops via relay.job.submit (flag relayConfigApply default off, shadow then canary)",
        "platforms": [
            {"platform": "eos", "support": "full", "atomic": true},
            {"platform": "ios", "support": "degraded", "atomic": false,
             "note": "no atomic session commit/rollback guarantee; acknowledgeDegraded required"},
            {"platform": "fortios", "support": "refused", "atomic": false},
        ],
        "maxFailPercent": 0,
    }))
}

fn kill_switch_set(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "push.killSwitch.set", PERM_ADMIN)?;
    reject_unknown(p, &["engaged", "reason"])?;
    let engaged = p.get("engaged").and_then(|v| v.as_bool())
        .ok_or_else(|| ApiError::validation("engaged (bool) required"))?;
    let reason = s(p, "reason");
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO push_settings(id,kill_switch,reason,updated_by,updated_at) VALUES(1,?1,?2,?3,?4) \
             ON CONFLICT(id) DO UPDATE SET kill_switch=excluded.kill_switch,reason=excluded.reason,updated_by=excluded.updated_by,updated_at=excluded.updated_at",
            params![if engaged { 1 } else { 0 }, reason, ctx.username, now_str()])?;
        emit(e, &ctx, "push.killswitch.changed", "push",
             json!({"state": if engaged { "engaged" } else { "released" }}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "push.killSwitch.set", "push", "success", "");
    status(e, &json!({"sessionId": p.get("sessionId").cloned().unwrap_or(Value::Null)}))
        .or_else(|_| Ok(json!({"killSwitchEngaged": engaged})))
}

fn lab_upsert(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "push.labDevice.upsert", PERM_WRITE)?;
    reject_unknown(p, &["deviceId", "platform", "runningConfig"])?;
    crate::secret_scan::scan_json(p, "push.labDevice.upsert")?;
    let device_id = req(p, "deviceId")?;
    let platform = req(p, "platform")?;
    if !PLATFORMS.contains(&platform.as_str()) {
        return Err(ApiError::validation("platform must be eos|ios|fortios"));
    }
    let running = s(p, "runningConfig").unwrap_or_default();
    if running.len() > 256 * 1024 {
        return Err(ApiError::validation("runningConfig exceeds 256 KiB cap"));
    }
    let exists: i64 = e.conn.query_row(
        "SELECT COUNT(*) FROM sot_devices WHERE id=?1", params![device_id], |r| r.get(0))?;
    if exists == 0 {
        return Err(ApiError::validation(format!("device not found: {device_id}")));
    }
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO push_lab_devices(device_id,platform,running_config,version,created_by,created_at,updated_at) VALUES(?1,?2,?3,1,?4,?5,?5) \
             ON CONFLICT(device_id) DO UPDATE SET platform=excluded.platform,running_config=excluded.running_config,version=version+1,updated_at=excluded.updated_at",
            params![device_id, platform, running, ctx.username, now_str()])?;
        emit(e, &ctx, "push.labdevice.upserted", &device_id,
             json!({"state": "seeded", "platform": platform}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "push.labDevice.upsert", &device_id, "success", "");
    Ok(json!({"deviceId": device_id, "platform": platform, "simulated": true,
              "runningHash": hash_text(&running)}))
}

fn lab_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "push.labDevice.list", PERM_READ)?;
    reject_unknown(p, &["limit"])?;
    let mut st = e.conn.prepare(
        "SELECT device_id,platform,running_config,version,updated_at FROM push_lab_devices ORDER BY device_id LIMIT ?1")?;
    let rows = st.query_map(params![limit(p)?], |r| {
        let running = r.get::<_, String>(2)?;
        Ok(json!({"deviceId": r.get::<_, String>(0)?, "platform": r.get::<_, String>(1)?,
                  "runningHash": hash_text(&running), "simulated": true,
                  "version": r.get::<_, i64>(3)?, "updatedAt": r.get::<_, String>(4)?}))
    })?;
    Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
}

fn record_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "push.record.list", PERM_READ)?;
    reject_unknown(p, &["limit", "changesetId", "deviceId"])?;
    let mut st = e.conn.prepare(
        "SELECT id,changeset_id,run_id,target_id,device_id,platform,transport,mode,status,error_code,envelope_hash,artifact_hash,backup_hash,diff_hash,postcheck,degraded,message,created_by,created_at FROM push_records \
         WHERE (?2 IS NULL OR changeset_id=?2) AND (?3 IS NULL OR device_id=?3) \
         ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let rows = st.query_map(params![limit(p)?, s(p, "changesetId"), s(p, "deviceId")], |r| {
        Ok(json!({"id": r.get::<_, String>(0)?, "changesetId": r.get::<_, String>(1)?,
            "runId": r.get::<_, String>(2)?, "targetId": r.get::<_, String>(3)?,
            "deviceId": r.get::<_, String>(4)?, "platform": r.get::<_, String>(5)?,
            "transport": r.get::<_, String>(6)?, "mode": r.get::<_, String>(7)?,
            "status": r.get::<_, String>(8)?, "errorCode": r.get::<_, Option<String>>(9)?,
            "envelopeHash": r.get::<_, String>(10)?, "artifactHash": r.get::<_, String>(11)?,
            "backupHash": r.get::<_, Option<String>>(12)?, "diffHash": r.get::<_, Option<String>>(13)?,
            "postcheck": r.get::<_, String>(14)?, "degraded": r.get::<_, i64>(15)? != 0,
            "simulated": true, "message": r.get::<_, String>(16)?,
            "createdBy": r.get::<_, String>(17)?, "createdAt": r.get::<_, String>(18)?}))
    })?;
    Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "push.status" => status(e, p),
        "push.killSwitch.set" => kill_switch_set(e, p),
        "push.labDevice.upsert" => lab_upsert(e, p),
        "push.labDevice.list" => lab_list(e, p),
        "push.record.list" => record_list(e, p),
        _ => Err(ApiError::validation(format!("unknown push method {method}"))),
    }
}
