//! #83 T9 Queen v1: in-process, notification-only typed event
//! distribution. Queen distributes facts ("X happened") to
//! named in-process subscribers; it never orchestrates,
//! approves, leases devices, holds secrets, or executes
//! anything. There is no imperative payload: event types must
//! be registered in `event_schemas`, payloads are bounded
//! objects scanned for secrets and refused if they carry
//! command/action/script/webhook-shaped keys.
//!
//! Durable outbox (`queen_events`, monotonic seq, dedupe key
//! unique) + per-subscriber deliveries with claim leases and
//! fencing tokens (a zombie worker with a stale token or an
//! expired lease cannot ack/nack), bounded attempts into a
//! dead-letter state, bounded 7-day replay, and a kill switch
//! that stops claims/publish/replay/requeue (in-process
//! producers still append to the outbox so notifications are
//! not lost; nothing is delivered while engaged).
//!
//! In-process producers: discovery/writeback `emit()` also
//! publish here best-effort. Delivery is pull-based via RPC;
//! there is no external transport (no webhook/Kafka/HTTP) in v1.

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

pub const PERM_READ: &str = "queen:read";
pub const PERM_WRITE: &str = "queen:write";
pub const PERM_ADMIN: &str = "queen:admin";
pub const REPLAY_WINDOW_DAYS: i64 = 7;
pub const MAX_PAYLOAD_BYTES: usize = 16 * 1024;
pub const MAX_EVENT_TYPES_PER_SUB: usize = 32;
pub const MAX_ATTEMPTS_CAP: i64 = 5;
pub const MAX_CLAIM: i64 = 100;
pub const MAX_REPLAY: i64 = 100;
pub const MAX_LEASE_SECONDS: i64 = 300;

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
    let _ = crate::events::emit_aaa(e, event, "queen", id, ctx, payload);
}
fn limit(p: &Value) -> Result<i64, ApiError> {
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&n) { return Err(ApiError::validation("limit must be 1..=200")); }
    Ok(n)
}
fn ts_after(seconds: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(seconds)).to_rfc3339()
}
fn is_past(ts: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(ts)
        .map(|t| t.with_timezone(&chrono::Utc) <= chrono::Utc::now())
        .unwrap_or(true)
}
pub fn kill_switch_engaged(e: &Engine) -> bool {
    e.conn.query_row("SELECT kill_switch FROM queen_settings WHERE id=1", [],
        |r| r.get::<_, i64>(0)).map(|v| v != 0).unwrap_or(true)
}
fn refuse_if_killed(e: &Engine, what: &str) -> Result<(), ApiError> {
    if kill_switch_engaged(e) {
        return Err(ApiError::conflict(format!(
            "queen kill switch is engaged; {what} refused (outbox appends from in-process producers still land, nothing is delivered)")));
    }
    Ok(())
}

// ------------------------------------------------------------ validation
/// Imperative-shaped keys are refused anywhere in the payload:
/// Queen carries notifications, never instructions.
const IMPERATIVE_KEYS: &[&str] = &[
    "command", "commands", "action", "actions", "execute", "exec",
    "script", "shell", "webhook", "callback", "callbackurl", "url",
    "instruction", "instructions", "imperative", "approve", "approval",
    "lease", "credential", "credentials", "password", "token", "secret",
    "$secretref",
];
fn validate_payload(payload: &Value) -> Result<(), ApiError> {
    let obj = payload.as_object()
        .ok_or_else(|| ApiError::validation("payload must be a JSON object (typed notification)"))?;
    if obj.len() > 64 {
        return Err(ApiError::validation("payload exceeds 64 keys"));
    }
    fn walk(v: &Value, depth: usize) -> Result<(), ApiError> {
        if depth > 6 {
            return Err(ApiError::validation("payload nesting exceeds 6 levels"));
        }
        match v {
            Value::Object(o) => {
                for (k, val) in o {
                    if IMPERATIVE_KEYS.contains(&k.to_ascii_lowercase().as_str()) {
                        return Err(ApiError::validation(format!(
                            "payload key '{k}' refused: queen is notification-only (no imperative/secret fields)")));
                    }
                    walk(val, depth + 1)?;
                }
                Ok(())
            }
            Value::Array(a) => {
                if a.len() > 256 {
                    return Err(ApiError::validation("payload array exceeds 256 entries"));
                }
                for val in a { walk(val, depth + 1)?; }
                Ok(())
            }
            Value::String(t) if t.len() > 4096 => {
                Err(ApiError::validation("payload string exceeds 4096 chars"))
            }
            _ => Ok(()),
        }
    }
    walk(payload, 0)?;
    if payload.to_string().len() > MAX_PAYLOAD_BYTES {
        return Err(ApiError::validation(format!(
            "payload exceeds {MAX_PAYLOAD_BYTES} bytes")));
    }
    crate::secret_scan::scan_json(payload, "queen.event.publish")
}
fn validate_event_type(e: &Engine, event_type: &str) -> Result<(), ApiError> {
    if event_type.starts_with("queen.") {
        return Err(ApiError::validation(
            "queen.* events are Queen's own audit events, not distributable notifications"));
    }
    let n: i64 = e.conn.query_row(
        "SELECT COUNT(*) FROM event_schemas WHERE event_type=?1 AND version=1",
        params![event_type], |r| r.get(0))?;
    if n == 0 {
        return Err(ApiError::validation(format!(
            "eventType '{event_type}' is not a registered typed event (event_schemas v1); untyped events refused")));
    }
    Ok(())
}

// ------------------------------------------------------------ outbox core
/// Append to the durable outbox + fan out deliveries to enabled
/// subscriptions. Dedupe: same dedupeKey + same type/payload
/// returns the existing event; same key, different content is a
/// conflict. Caller owns any surrounding transaction.
fn append_event(
    e: &Engine, event_type: &str, entity_type: &str, entity_id: &str,
    dedupe_key: &str, payload: &Value, producer: &str,
) -> Result<(Value, bool), ApiError> {
    validate_event_type(e, event_type)?;
    validate_payload(payload)?;
    let payload_hash = crate::sot::canonical_hash(payload);
    let existing: Option<(i64, String, String, String)> = e.conn.query_row(
        "SELECT seq,id,event_type,payload_hash FROM queen_events WHERE dedupe_key=?1",
        params![dedupe_key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()?;
    if let Some((seq, id, ty, hash)) = existing {
        if ty == event_type && hash == payload_hash {
            return Ok((event_row(e, &id)?, true));
        }
        let _ = seq;
        return Err(ApiError::conflict(format!(
            "dedupeKey '{dedupe_key}' already used for a different event/payload")));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_str();
    let expires = ts_after(REPLAY_WINDOW_DAYS * 24 * 3600);
    e.conn.execute(
        "INSERT INTO queen_events(id,event_type,entity_type,entity_id,dedupe_key,payload_json,payload_hash,producer,occurred_at,expires_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![id, event_type, entity_type, entity_id, dedupe_key,
                payload.to_string(), payload_hash, producer, now, expires])?;
    let seq: i64 = e.conn.query_row(
        "SELECT seq FROM queen_events WHERE id=?1", params![id], |r| r.get(0))?;
    // Fan out to enabled subscriptions listing this exact type.
    let mut st = e.conn.prepare(
        "SELECT id,event_types_json FROM queen_subscriptions WHERE enabled=1")?;
    let subs = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(st);
    for (sub_id, types_json) in subs {
        let types: Vec<String> = serde_json::from_str(&types_json).unwrap_or_default();
        if types.iter().any(|t| t == event_type) {
            e.conn.execute(
                "INSERT OR IGNORE INTO queen_deliveries(id,subscription_id,event_id,seq,state,attempts,generation,fencing_token,created_at,updated_at) VALUES(?1,?2,?3,?4,'pending',0,0,0,?5,?5)",
                params![uuid::Uuid::new_v4().to_string(), sub_id, id, seq, now])?;
        }
    }
    Ok((event_row(e, &id)?, false))
}

/// In-process producer hook (discovery/writeback emit). Best
/// effort and notification-only: failures never break the
/// producing operation, and appends land even while the kill
/// switch is engaged (delivery is what stops).
pub fn publish_internal(
    e: &Engine, event_type: &str, entity_type: &str, entity_id: &str, payload: &Value,
) {
    if event_type.starts_with("queen.") { return; }
    let dedupe = format!("{event_type}:{entity_id}:{}",
        crate::sot::canonical_hash(payload));
    let _ = append_event(e, event_type, entity_type, entity_id,
                         &dedupe, payload, "in-process");
}

fn event_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT seq,id,event_type,entity_type,entity_id,dedupe_key,payload_json,payload_hash,producer,occurred_at,expires_at FROM queen_events WHERE id=?1",
        params![id], |r| Ok(json!({"seq":r.get::<_,i64>(0)?,"id":r.get::<_,String>(1)?,
            "eventType":r.get::<_,String>(2)?,"entityType":r.get::<_,String>(3)?,
            "entityId":r.get::<_,String>(4)?,"dedupeKey":r.get::<_,String>(5)?,
            "payload":serde_json::from_str::<Value>(&r.get::<_,String>(6)?).unwrap_or(Value::Null),
            "payloadHash":r.get::<_,String>(7)?,"producer":r.get::<_,String>(8)?,
            "occurredAt":r.get::<_,String>(9)?,"expiresAt":r.get::<_,String>(10)?})))
        .map_err(|_| ApiError::validation(format!("queen event not found: {id}")))
}

// ------------------------------------------------------------ subscriptions
fn subscription_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT id,name,event_types_json,max_attempts,enabled,created_by,created_at FROM queen_subscriptions WHERE id=?1",
        params![id], |r| Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,
            "eventTypes":serde_json::from_str::<Value>(&r.get::<_,String>(2)?).unwrap_or(Value::Null),
            "maxAttempts":r.get::<_,i64>(3)?,"enabled":r.get::<_,i64>(4)? != 0,
            "createdBy":r.get::<_,String>(5)?,"createdAt":r.get::<_,String>(6)?})))
        .map_err(|_| ApiError::validation(format!("queen subscription not found: {id}")))
}
fn subscription_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "queen.subscription.create", PERM_WRITE)?;
    reject_unknown(p, &["name", "eventTypes", "maxAttempts"])?;
    let name = req(p, "name")?;
    if name.len() > 120
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return Err(ApiError::validation("name: <=120 chars [A-Za-z0-9._-]"));
    }
    let types: Vec<String> = p.get("eventTypes").and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::validation("eventTypes [registered typed events] required"))?
        .iter().map(|v| v.as_str().map(|x| x.to_string())
            .ok_or_else(|| ApiError::validation("eventTypes must be strings")))
        .collect::<Result<_, _>>()?;
    if types.is_empty() || types.len() > MAX_EVENT_TYPES_PER_SUB {
        return Err(ApiError::validation(format!(
            "eventTypes must be 1..={MAX_EVENT_TYPES_PER_SUB} explicit typed events (no wildcard)")));
    }
    let mut deduped = types.clone();
    deduped.sort();
    deduped.dedup();
    if deduped.len() != types.len() {
        return Err(ApiError::validation("eventTypes contains duplicates"));
    }
    for t in &types { validate_event_type(e, t)?; }
    let max_attempts = p.get("maxAttempts").and_then(|v| v.as_i64()).unwrap_or(3);
    if !(1..=MAX_ATTEMPTS_CAP).contains(&max_attempts) {
        return Err(ApiError::validation(format!(
            "maxAttempts must be 1..={MAX_ATTEMPTS_CAP} (then DLQ)")));
    }
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO queen_subscriptions(id,name,event_types_json,max_attempts,enabled,created_by,created_at) VALUES(?1,?2,?3,?4,1,?5,?6)",
            params![id, name, json!(types).to_string(), max_attempts,
                    ctx.username, now_str()])
            .map_err(|_| ApiError::conflict(format!(
                "subscription name '{name}' already exists")))?;
        emit(e, &ctx, "queen.subscription.created", &id,
             json!({"state":"enabled","name":name,"eventTypes":types.len()}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "queen.subscription.create", &id, "success", "");
    subscription_row(e, &id)
}
fn subscription_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "queen.subscription.list", PERM_READ)?;
    reject_unknown(p, &["limit"])?;
    let mut st = e.conn.prepare(
        "SELECT id FROM queen_subscriptions ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let ids = st.query_map(params![limit(p)?], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let items = ids.iter().map(|id| subscription_row(e, id))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"items": items}))
}
fn subscription_set_enabled(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "queen.subscription.setEnabled", PERM_WRITE)?;
    reject_unknown(p, &["id", "enabled"])?;
    let enabled = p.get("enabled").and_then(|v| v.as_bool())
        .ok_or_else(|| ApiError::validation("enabled boolean required"))?;
    let sub = subscription_row(e, &req(p, "id")?)?;
    let id = sub["id"].as_str().unwrap_or_default().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE queen_subscriptions SET enabled=?2 WHERE id=?1",
            params![id, enabled as i64])?;
        emit(e, &ctx, "queen.subscription.enabled_changed", &id,
             json!({"state": if enabled { "enabled" } else { "disabled" }}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "queen.subscription.setEnabled", &id, "success", "");
    subscription_row(e, &id)
}

// ------------------------------------------------------------ publish / read
fn event_publish(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "queen.event.publish", PERM_WRITE)?;
    reject_unknown(p, &["eventType", "entityType", "entityId", "dedupeKey", "payload"])?;
    refuse_if_killed(e, "manual publish")?;
    let event_type = req(p, "eventType")?;
    let entity_type = req(p, "entityType")?;
    let entity_id = req(p, "entityId")?;
    let dedupe_key = req(p, "dedupeKey")?;
    if entity_type.len() > 64 || entity_id.len() > 256 || dedupe_key.len() > 256 {
        return Err(ApiError::validation("entityType<=64, entityId/dedupeKey<=256 chars"));
    }
    let payload = p.get("payload").cloned().unwrap_or_else(|| json!({}));
    let (mut out, deduplicated) = crate::itsm::in_tx(e, |e| {
        let (ev, dedup) = append_event(e, &event_type, &entity_type,
            &entity_id, &dedupe_key, &payload, &ctx.username)?;
        if !dedup {
            emit(e, &ctx, "queen.event.published",
                 ev["id"].as_str().unwrap_or_default(),
                 json!({"state":"published","eventType":event_type,
                        "seq":ev["seq"]}));
        }
        Ok((ev, dedup))
    })?;
    out["deduplicated"] = json!(deduplicated);
    let _ = e.audit(&ctx.username, "queen.event.publish",
        out["id"].as_str().unwrap_or_default(), "success", "");
    Ok(out)
}
fn event_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "queen.event.list", PERM_READ)?;
    reject_unknown(p, &["limit", "eventType", "afterSeq"])?;
    let after = p.get("afterSeq").and_then(|v| v.as_i64()).unwrap_or(0);
    let mut st = e.conn.prepare(
        "SELECT id FROM queen_events WHERE seq>?3 AND (?2 IS NULL OR event_type=?2) ORDER BY seq ASC LIMIT ?1")?;
    let ids = st.query_map(params![limit(p)?, s(p, "eventType"), after],
        |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    let items = ids.iter().map(|id| event_row(e, id)).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"items": items}))
}
fn event_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "queen.event.get", PERM_READ)?;
    reject_unknown(p, &["id"])?;
    event_row(e, &req(p, "id")?)
}

// ------------------------------------------------------------ deliveries
fn delivery_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT d.id,d.subscription_id,s.name,d.event_id,d.seq,d.state,d.attempts,s.max_attempts,d.generation,d.lease_owner,d.lease_expires_at,d.fencing_token,d.last_error,d.created_at,d.updated_at,d.acked_at,ev.event_type,ev.entity_type,ev.entity_id,ev.payload_json,ev.occurred_at,ev.expires_at \
         FROM queen_deliveries d JOIN queen_subscriptions s ON s.id=d.subscription_id \
         JOIN queen_events ev ON ev.id=d.event_id WHERE d.id=?1",
        params![id], |r| Ok(json!({"id":r.get::<_,String>(0)?,
            "subscriptionId":r.get::<_,String>(1)?,"subscriptionName":r.get::<_,String>(2)?,
            "eventId":r.get::<_,String>(3)?,"seq":r.get::<_,i64>(4)?,
            "state":r.get::<_,String>(5)?,"attempts":r.get::<_,i64>(6)?,
            "maxAttempts":r.get::<_,i64>(7)?,"generation":r.get::<_,i64>(8)?,
            "leaseOwner":r.get::<_,Option<String>>(9)?,
            "leaseExpiresAt":r.get::<_,Option<String>>(10)?,
            "fencingToken":r.get::<_,i64>(11)?,
            "lastError":r.get::<_,Option<String>>(12)?,
            "createdAt":r.get::<_,String>(13)?,"updatedAt":r.get::<_,String>(14)?,
            "ackedAt":r.get::<_,Option<String>>(15)?,
            "event":{"eventType":r.get::<_,String>(16)?,
                     "entityType":r.get::<_,String>(17)?,
                     "entityId":r.get::<_,String>(18)?,
                     "payload":serde_json::from_str::<Value>(&r.get::<_,String>(19)?).unwrap_or(Value::Null),
                     "occurredAt":r.get::<_,String>(20)?,
                     "expiresAt":r.get::<_,String>(21)?}})))
        .map_err(|_| ApiError::validation(format!("queen delivery not found: {id}")))
}
fn delivery_list(e: &Engine, p: &Value, dead_only: bool) -> Result<Value, ApiError> {
    require(e, p, if dead_only { "queen.dlq.list" } else { "queen.delivery.list" }, PERM_READ)?;
    reject_unknown(p, &["limit", "state", "subscriptionId"])?;
    let state = if dead_only { Some("dead".to_string()) } else { s(p, "state") };
    if let Some(st) = &state {
        if !matches!(st.as_str(), "pending" | "claimed" | "acked" | "dead") {
            return Err(ApiError::validation("state: pending|claimed|acked|dead"));
        }
    }
    let mut stmt = e.conn.prepare(
        "SELECT id FROM queen_deliveries WHERE (?2 IS NULL OR state=?2) AND (?3 IS NULL OR subscription_id=?3) ORDER BY seq ASC,id ASC LIMIT ?1")?;
    let ids = stmt.query_map(params![limit(p)?, state, s(p, "subscriptionId")],
        |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    let items = ids.iter().map(|id| delivery_row(e, id)).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"items": items}))
}

/// Claim up to `limit` deliveries for a subscription under a
/// lease; every claim bumps the fencing token. Expired-lease
/// claims are reclaimable; deliveries whose event aged out of
/// the 7-day window go to DLQ instead of being delivered stale.
fn delivery_claim(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "queen.delivery.claim", PERM_WRITE)?;
    reject_unknown(p, &["subscriptionId", "workerId", "limit", "leaseSeconds"])?;
    refuse_if_killed(e, "delivery claim")?;
    let sub = subscription_row(e, &req(p, "subscriptionId")?)?;
    if sub["enabled"].as_bool() != Some(true) {
        return Err(ApiError::conflict("subscription is disabled; claim refused"));
    }
    let worker = req(p, "workerId")?;
    if worker.len() > 128 {
        return Err(ApiError::validation("workerId <= 128 chars"));
    }
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(10);
    if !(1..=MAX_CLAIM).contains(&n) {
        return Err(ApiError::validation(format!("limit must be 1..={MAX_CLAIM}")));
    }
    let lease_seconds = p.get("leaseSeconds").and_then(|v| v.as_i64()).unwrap_or(60);
    if !(5..=MAX_LEASE_SECONDS).contains(&lease_seconds) {
        return Err(ApiError::validation(format!(
            "leaseSeconds must be 5..={MAX_LEASE_SECONDS}")));
    }
    let sub_id = sub["id"].as_str().unwrap_or_default().to_string();
    let now = now_str();
    let lease_expires = ts_after(lease_seconds);
    let claimed = crate::itsm::in_tx(e, |e| {
        // Age-out sweep: never deliver beyond the replay window.
        e.conn.execute(
            "UPDATE queen_deliveries SET state='dead',lease_owner=NULL,lease_expires_at=NULL,last_error='event_expired: beyond 7d window',updated_at=?2 \
             WHERE subscription_id=?1 AND state IN ('pending','claimed') \
             AND event_id IN (SELECT id FROM queen_events WHERE expires_at<=?2)",
            params![sub_id, now])?;
        let mut st = e.conn.prepare(
            "SELECT id FROM queen_deliveries WHERE subscription_id=?1 \
             AND (state='pending' OR (state='claimed' AND lease_expires_at<=?2)) \
             ORDER BY seq ASC,id ASC LIMIT ?3")?;
        let ids = st.query_map(params![sub_id, now, n],
            |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        drop(st);
        for id in &ids {
            e.conn.execute(
                "UPDATE queen_deliveries SET state='claimed',attempts=attempts+1,lease_owner=?2,lease_expires_at=?3,fencing_token=fencing_token+1,updated_at=?4 WHERE id=?1",
                params![id, worker, lease_expires, now])?;
        }
        Ok(ids)
    })?;
    let items = claimed.iter().map(|id| delivery_row(e, id))
        .collect::<Result<Vec<_>, _>>()?;
    let _ = e.audit(&ctx.username, "queen.delivery.claim", &sub_id, "success", "");
    Ok(json!({"items": items, "workerId": worker, "leaseExpiresAt": lease_expires}))
}
/// Shared ack/nack guard: claimed state, exact fencing token,
/// same worker, lease still live. A zombie fails all of these.
fn claimed_delivery(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let d = delivery_row(e, &req(p, "deliveryId")?)?;
    if d["state"].as_str() != Some("claimed") {
        return Err(ApiError::conflict(format!(
            "delivery is {}; only a claimed delivery can ack/nack", d["state"])));
    }
    let token = p.get("fencingToken").and_then(|v| v.as_i64())
        .ok_or_else(|| ApiError::validation("fencingToken required"))?;
    if d["fencingToken"].as_i64() != Some(token) {
        return Err(ApiError::conflict(
            "stale fencingToken: delivery was reclaimed; zombie ack/nack refused"));
    }
    let worker = req(p, "workerId")?;
    if d["leaseOwner"].as_str() != Some(worker.as_str()) {
        return Err(ApiError::conflict("workerId does not hold the delivery lease"));
    }
    if is_past(d["leaseExpiresAt"].as_str().unwrap_or_default()) {
        return Err(ApiError::conflict(
            "delivery lease expired; ack/nack refused (reclaim first)"));
    }
    Ok(d)
}
fn delivery_ack(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "queen.delivery.ack", PERM_WRITE)?;
    reject_unknown(p, &["deliveryId", "workerId", "fencingToken"])?;
    let d = claimed_delivery(e, p)?;
    let id = d["id"].as_str().unwrap_or_default().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE queen_deliveries SET state='acked',lease_owner=NULL,lease_expires_at=NULL,acked_at=?2,updated_at=?2 WHERE id=?1 AND state='claimed' AND fencing_token=?3",
            params![id, now_str(), d["fencingToken"].as_i64()])?;
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "queen.delivery.ack", &id, "success", "");
    delivery_row(e, &id)
}
fn delivery_nack(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "queen.delivery.nack", PERM_WRITE)?;
    reject_unknown(p, &["deliveryId", "workerId", "fencingToken", "error"])?;
    let d = claimed_delivery(e, p)?;
    let id = d["id"].as_str().unwrap_or_default().to_string();
    let error = s(p, "error").unwrap_or_else(|| "nack".to_string());
    if error.len() > 512 {
        return Err(ApiError::validation("error <= 512 chars"));
    }
    crate::secret_scan::scan_json(&json!({"error": error}), "queen.delivery.nack")?;
    let dead = d["attempts"].as_i64().unwrap_or(0)
        >= d["maxAttempts"].as_i64().unwrap_or(3);
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE queen_deliveries SET state=?2,lease_owner=NULL,lease_expires_at=NULL,last_error=?3,updated_at=?4 WHERE id=?1 AND state='claimed' AND fencing_token=?5",
            params![id, if dead { "dead" } else { "pending" }, error,
                    now_str(), d["fencingToken"].as_i64()])?;
        if dead {
            emit(e, &ctx, "queen.delivery.dead", &id,
                 json!({"state":"dead","attempts":d["attempts"],
                        "eventType":d["event"]["eventType"]}));
        }
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "queen.delivery.nack", &id, "success", "");
    delivery_row(e, &id)
}
fn dlq_requeue(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "queen.dlq.requeue", PERM_ADMIN)?;
    reject_unknown(p, &["deliveryId", "confirm"])?;
    refuse_if_killed(e, "DLQ requeue")?;
    if p.get("confirm").and_then(|v| v.as_bool()) != Some(true) {
        return Err(ApiError::validation("confirm:true required to requeue a dead delivery"));
    }
    let d = delivery_row(e, &req(p, "deliveryId")?)?;
    if d["state"].as_str() != Some("dead") {
        return Err(ApiError::conflict(format!(
            "delivery is {}; only dead (DLQ) deliveries requeue", d["state"])));
    }
    if is_past(d["event"]["expiresAt"].as_str().unwrap_or_default()) {
        return Err(ApiError::conflict(
            "event is beyond the 7d window; requeue refused (stale notification)"));
    }
    let id = d["id"].as_str().unwrap_or_default().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE queen_deliveries SET state='pending',attempts=0,generation=generation+1,fencing_token=fencing_token+1,lease_owner=NULL,lease_expires_at=NULL,updated_at=?2 WHERE id=?1 AND state='dead'",
            params![id, now_str()])?;
        emit(e, &ctx, "queen.delivery.requeued", &id, json!({"state":"pending"}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "queen.dlq.requeue", &id, "success", "");
    delivery_row(e, &id)
}

// ------------------------------------------------------------ replay
/// Bounded replay: events in the 7-day window at/after
/// fromSequence, for this subscription's types, at most
/// MAX_REPLAY. Missing deliveries are created; acked/dead are
/// reset (generation+1, fencing+1 so old tokens die);
/// pending/claimed are left alone. Older events never replay.
fn replay(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "queen.replay", PERM_WRITE)?;
    reject_unknown(p, &["subscriptionId", "fromSequence", "limit", "confirm"])?;
    refuse_if_killed(e, "replay")?;
    if p.get("confirm").and_then(|v| v.as_bool()) != Some(true) {
        return Err(ApiError::validation("confirm:true required to replay"));
    }
    let sub = subscription_row(e, &req(p, "subscriptionId")?)?;
    let sub_id = sub["id"].as_str().unwrap_or_default().to_string();
    let types: Vec<String> = sub["eventTypes"].as_array().cloned().unwrap_or_default()
        .iter().filter_map(|v| v.as_str().map(|x| x.to_string())).collect();
    let from_seq = p.get("fromSequence").and_then(|v| v.as_i64()).unwrap_or(0);
    if from_seq < 0 {
        return Err(ApiError::validation("fromSequence must be >= 0"));
    }
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=MAX_REPLAY).contains(&n) {
        return Err(ApiError::validation(format!("limit must be 1..={MAX_REPLAY}")));
    }
    let now = now_str();
    let out = crate::itsm::in_tx(e, |e| {
        let skipped_expired: i64 = e.conn.query_row(
            "SELECT COUNT(*) FROM queen_events WHERE seq>=?1 AND expires_at<=?2",
            params![from_seq, now], |r| r.get(0))?;
        let mut st = e.conn.prepare(
            "SELECT seq,id,event_type FROM queen_events WHERE seq>=?1 AND expires_at>?2 ORDER BY seq ASC LIMIT ?3")?;
        let rows = st.query_map(params![from_seq, now, n + 1],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(st);
        let truncated = rows.len() as i64 > n;
        let (mut created, mut reset, mut skipped) = (0i64, 0i64, 0i64);
        for (seq, event_id, event_type) in rows.iter().take(n as usize) {
            if !types.iter().any(|t| t == event_type) { skipped += 1; continue; }
            let existing: Option<(String, String)> = e.conn.query_row(
                "SELECT id,state FROM queen_deliveries WHERE subscription_id=?1 AND event_id=?2",
                params![sub_id, event_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            match existing {
                None => {
                    e.conn.execute(
                        "INSERT INTO queen_deliveries(id,subscription_id,event_id,seq,state,attempts,generation,fencing_token,created_at,updated_at) VALUES(?1,?2,?3,?4,'pending',0,0,0,?5,?5)",
                        params![uuid::Uuid::new_v4().to_string(), sub_id,
                                event_id, seq, now])?;
                    created += 1;
                }
                Some((delivery_id, state)) if state == "acked" || state == "dead" => {
                    e.conn.execute(
                        "UPDATE queen_deliveries SET state='pending',attempts=0,generation=generation+1,fencing_token=fencing_token+1,lease_owner=NULL,lease_expires_at=NULL,acked_at=NULL,updated_at=?2 WHERE id=?1",
                        params![delivery_id, now])?;
                    reset += 1;
                }
                Some(_) => skipped += 1,
            }
        }
        emit(e, &ctx, "queen.replay.requested", &sub_id,
             json!({"state":"replayed","fromSequence":from_seq,
                    "created":created,"reset":reset}));
        Ok(json!({"subscriptionId": sub_id, "fromSequence": from_seq,
                  "created": created, "reset": reset, "skipped": skipped,
                  "skippedExpired": skipped_expired, "truncated": truncated,
                  "windowDays": REPLAY_WINDOW_DAYS}))
    })?;
    let _ = e.audit(&ctx.username, "queen.replay", &sub_id, "success", "");
    Ok(out)
}

// ------------------------------------------------------------ status / kill
fn kill_switch_set(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "queen.killSwitch.set", PERM_ADMIN)?;
    reject_unknown(p, &["engaged", "reason", "confirm"])?;
    if p.get("confirm").and_then(|v| v.as_bool()) != Some(true) {
        return Err(ApiError::validation("confirm:true required to change the kill switch"));
    }
    let engaged = p.get("engaged").and_then(|v| v.as_bool())
        .ok_or_else(|| ApiError::validation("engaged boolean required"))?;
    let reason = s(p, "reason").unwrap_or_default();
    if reason.len() > 512 {
        return Err(ApiError::validation("reason <= 512 chars"));
    }
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO queen_settings(id,kill_switch,reason,updated_by,updated_at) VALUES(1,?1,?2,?3,?4) \
             ON CONFLICT(id) DO UPDATE SET kill_switch=excluded.kill_switch,reason=excluded.reason,updated_by=excluded.updated_by,updated_at=excluded.updated_at",
            params![engaged as i64, reason, ctx.username, now_str()])?;
        emit(e, &ctx, "queen.killswitch.changed", "queen",
             json!({"state": if engaged { "engaged" } else { "cleared" }}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "queen.killSwitch.set", "queen", "success", "");
    status(e, &json!({"sessionId": p.get("sessionId").cloned().unwrap_or(Value::Null)}))
        .or_else(|_| Ok(json!({"killSwitchEngaged": engaged})))
}
fn count(e: &Engine, sql: &str) -> i64 {
    e.conn.query_row(sql, [], |r| r.get(0)).unwrap_or(-1)
}
fn status(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "queen.status", PERM_READ)?;
    reject_unknown(p, &[])?;
    let (ks, reason, by, at): (i64, String, String, String) = e.conn.query_row(
        "SELECT kill_switch,reason,updated_by,updated_at FROM queen_settings WHERE id=1",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap_or((1, "settings row missing — fail closed".into(), "".into(), "".into()));
    Ok(json!({
        "notificationOnly": true, "inProcess": true,
        "killSwitchEngaged": ks != 0, "killSwitchReason": reason,
        "killSwitchUpdatedBy": by, "killSwitchUpdatedAt": at,
        "replayWindowDays": REPLAY_WINDOW_DAYS,
        "maxPayloadBytes": MAX_PAYLOAD_BYTES,
        "maxClaim": MAX_CLAIM, "maxReplay": MAX_REPLAY,
        "maxAttemptsCap": MAX_ATTEMPTS_CAP, "maxLeaseSeconds": MAX_LEASE_SECONDS,
        "counts": {
            "events": count(e, "SELECT COUNT(*) FROM queen_events"),
            "subscriptions": count(e, "SELECT COUNT(*) FROM queen_subscriptions"),
            "pending": count(e, "SELECT COUNT(*) FROM queen_deliveries WHERE state='pending'"),
            "claimed": count(e, "SELECT COUNT(*) FROM queen_deliveries WHERE state='claimed'"),
            "acked": count(e, "SELECT COUNT(*) FROM queen_deliveries WHERE state='acked'"),
            "dead": count(e, "SELECT COUNT(*) FROM queen_deliveries WHERE state='dead'"),
        },
        "producers": ["discovery emit", "writeback emit", "queen.event.publish (queen:write)"],
        "delivery": "pull-based claim/ack/nack with lease + fencing token; no external transport",
        "outOfScope": ["imperative/command payloads", "secrets/credentials",
            "webhooks", "kafka/http transport", "orchestration/approval",
            "device leases", "wildcard subscriptions", "untyped events"],
    }))
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "queen.status" => status(e, p),
        "queen.killSwitch.set" => kill_switch_set(e, p),
        "queen.subscription.create" => subscription_create(e, p),
        "queen.subscription.list" => subscription_list(e, p),
        "queen.subscription.setEnabled" => subscription_set_enabled(e, p),
        "queen.event.publish" => event_publish(e, p),
        "queen.event.list" => event_list(e, p),
        "queen.event.get" => event_get(e, p),
        "queen.delivery.claim" => delivery_claim(e, p),
        "queen.delivery.ack" => delivery_ack(e, p),
        "queen.delivery.nack" => delivery_nack(e, p),
        "queen.delivery.list" => delivery_list(e, p, false),
        "queen.dlq.list" => delivery_list(e, p, true),
        "queen.dlq.requeue" => dlq_requeue(e, p),
        "queen.replay" => replay(e, p),
        _ => Err(ApiError::validation(format!("unknown queen method {method}"))),
    }
}
