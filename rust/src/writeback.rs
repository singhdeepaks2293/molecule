//! #83 T7 governed NetBox writeback v1 (3/3 agree v2):
//! update-only, single object, allowlisted `molecule_*` custom
//! fields only. Human-confirmed PK binding, registered field
//! authority (Molecule-owned), immutable manifest + dry-run,
//! T2 spine approval (60-minute execution window), native
//! ETag/If-Match CAS probe (unavailable/unproven = BLOCK, a
//! changelog is not CAS), durable outbox, independent read-back,
//! conflicts, compensation proposal, vault-ref credentials.
//!
//! Honest transport: an enabled NetBox adapter with a
//! vault-ref credential does real GET/PATCH through the T3
//! SSRF policy. A disabled adapter is explicitly not live:
//! transport is `lab-simulated` against a seeded
//! lab object store and every record says simulated:true —
//! never presented as a real NetBox write.
//! Out of v1: create/delete/bulk, ordinary fields, Nautobot/
//! GitHub/GitLab/Jira/ServiceNow/Custom, auto-sync.

use crate::engine::{now_str, Engine, SessionCtx};
use crate::error::ApiError;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};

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

pub const PERM_READ: &str = "writeback:read";
pub const PERM_WRITE: &str = "writeback:write";
pub const PERM_ADMIN: &str = "writeback:admin";
pub const DRIVER: &str = "netbox-writeback";
pub const APPROVAL_WINDOW_SECS: i64 = 3600;
/// v1 object types: external_type -> NetBox API collection path.
pub const OBJECT_TYPES: &[(&str, &str)] = &[("dcim.device", "/api/dcim/devices/")];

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
    let _ = crate::events::emit_aaa(e, event, "writeback", id, ctx, payload.clone());
    crate::queen::publish_internal(e, event, "writeback", id, &payload);
}
fn limit(p: &Value) -> Result<i64, ApiError> {
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&n) { return Err(ApiError::validation("limit must be 1..=200")); }
    Ok(n)
}
fn object_path(object_type: &str, pk: i64) -> Result<String, ApiError> {
    OBJECT_TYPES.iter().find(|(t, _)| *t == object_type)
        .map(|(_, base)| format!("{base}{pk}/"))
        .ok_or_else(|| ApiError::validation(format!(
            "objectType {object_type} not in T7 v1 allowlist (dcim.device only)")))
}
fn valid_field_name(name: &str) -> bool {
    name.starts_with("molecule_") && name.len() > 9 && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}
fn valid_value_type(ty: &str, v: &Value) -> bool {
    match ty {
        "string" => v.is_string() || v.is_null(),
        "integer" => v.as_i64().is_some() || v.is_null(),
        "boolean" => v.is_boolean() || v.is_null(),
        "number" => v.is_number() || v.is_null(),
        _ => false,
    }
}
fn expiry(secs: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339()
}
fn is_expired(ts: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(ts)
        .map(|t| t.with_timezone(&chrono::Utc) <= chrono::Utc::now())
        .unwrap_or(true)
}
fn age_secs(ts: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(ts)
        .map(|t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds())
        .ok()
}

// ---------------------------------------------------------------- registry
fn field_register(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "writeback.field.register", PERM_ADMIN)?;
    reject_unknown(p, &["adapterId", "objectType", "fieldName", "valueType", "enabled"])?;
    let t = crate::adapters::netbox_transport(e, &req(p, "adapterId")?)?;
    let adapter_id = t["adapterId"].as_str().unwrap_or_default().to_string();
    let object_type = req(p, "objectType")?;
    object_path(&object_type, 1)?;
    let field = req(p, "fieldName")?;
    if !valid_field_name(&field) {
        return Err(ApiError::validation(
            "fieldName must be an allowlisted molecule_* custom field (lowercase/digit/_)"));
    }
    let value_type = s(p, "valueType").unwrap_or_else(|| "string".into());
    if !matches!(value_type.as_str(), "string" | "integer" | "boolean" | "number") {
        return Err(ApiError::validation("valueType must be string|integer|boolean|number"));
    }
    let enabled = p.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO writeback_fields(id,adapter_id,object_type,field_name,value_type,authority,enabled,registered_by,registered_at) VALUES(?1,?2,?3,?4,?5,'molecule',?6,?7,?8) \
             ON CONFLICT(adapter_id,object_type,field_name) DO UPDATE SET value_type=excluded.value_type,enabled=excluded.enabled,registered_by=excluded.registered_by,registered_at=excluded.registered_at",
            params![id, adapter_id, object_type, field, value_type,
                    enabled as i64, ctx.username, now_str()])?;
        emit(e, &ctx, "writeback.field.registered", &id,
             json!({"state":"registered","field":field}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "writeback.field.register", &id, "success", "");
    dispatch_as(e, "writeback.field.list", &json!({"adapterId": adapter_id}), ctx)
}
fn field_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "writeback.field.list", PERM_READ)?;
    reject_unknown(p, &["adapterId", "limit"])?;
    let adapter_id = match s(p, "adapterId") {
        Some(a) => Some(crate::adapters::netbox_transport(e, &a)?
            ["adapterId"].as_str().unwrap_or_default().to_string()),
        None => None,
    };
    let mut st = e.conn.prepare(
        "SELECT id,adapter_id,object_type,field_name,value_type,authority,enabled,registered_by,registered_at FROM writeback_fields WHERE (?2 IS NULL OR adapter_id=?2) ORDER BY adapter_id,object_type,field_name LIMIT ?1")?;
    let rows = st.query_map(params![limit(p)?, adapter_id], |r| Ok(json!({
        "id":r.get::<_,String>(0)?,"adapterId":r.get::<_,String>(1)?,
        "objectType":r.get::<_,String>(2)?,"fieldName":r.get::<_,String>(3)?,
        "valueType":r.get::<_,String>(4)?,"authority":r.get::<_,String>(5)?,
        "enabled":r.get::<_,i64>(6)? != 0,"registeredBy":r.get::<_,String>(7)?,
        "registeredAt":r.get::<_,String>(8)?})))?;
    Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
}
fn registered_field(e: &Engine, adapter_id: &str, object_type: &str, field: &str)
    -> Option<(String, bool)> {
    e.conn.query_row(
        "SELECT value_type,enabled FROM writeback_fields WHERE adapter_id=?1 AND object_type=?2 AND field_name=?3 AND authority='molecule'",
        params![adapter_id, object_type, field],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0))).optional().ok().flatten()
}

// ---------------------------------------------------------------- bindings
fn binding_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT id,adapter_id,entity_type,entity_id,external_type,external_pk,state,confirmed_by,confirmed_at FROM writeback_bindings WHERE id=?1",
        params![id], |r| Ok(json!({
            "id":r.get::<_,String>(0)?,"adapterId":r.get::<_,String>(1)?,
            "entityType":r.get::<_,String>(2)?,"entityId":r.get::<_,String>(3)?,
            "externalType":r.get::<_,String>(4)?,"externalPk":r.get::<_,i64>(5)?,
            "state":r.get::<_,String>(6)?,"confirmedBy":r.get::<_,String>(7)?,
            "confirmedAt":r.get::<_,String>(8)?})))
        .map_err(|_| ApiError::validation(format!("writeback binding not found: {id}")))
}
fn binding_confirm(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "writeback.binding.confirm", PERM_WRITE)?;
    reject_unknown(p, &["adapterId", "deviceId", "externalType", "externalPk", "confirm"])?;
    if p.get("confirm").and_then(|v| v.as_bool()) != Some(true) {
        return Err(ApiError::validation(
            "confirm:true required — PK binding is human-confirmed, never inferred"));
    }
    let t = crate::adapters::netbox_transport(e, &req(p, "adapterId")?)?;
    let adapter_id = t["adapterId"].as_str().unwrap_or_default().to_string();
    let device_id = req(p, "deviceId")?;
    let (name, status): (String, String) = e.conn.query_row(
        "SELECT name,status FROM sot_devices WHERE id=?1", params![device_id],
        |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|_| ApiError::validation(format!("device not found: {device_id}")))?;
    if status == "retired" {
        return Err(ApiError::validation(format!("device {name} is retired")));
    }
    let external_type = s(p, "externalType").unwrap_or_else(|| "dcim.device".into());
    object_path(&external_type, 1)?;
    let pk = p.get("externalPk").and_then(|v| v.as_i64()).filter(|n| *n > 0)
        .ok_or_else(|| ApiError::validation("externalPk (positive integer NetBox PK) required"))?;
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO writeback_bindings(id,adapter_id,entity_type,entity_id,external_type,external_pk,state,confirmed_by,confirmed_at) VALUES(?1,?2,'device',?3,?4,?5,'active',?6,?7)",
            params![id, adapter_id, device_id, external_type, pk, ctx.username, now_str()])
            .map_err(|err| ApiError::conflict(format!(
                "binding conflict (device or PK already bound on this adapter): {err}")))?;
        emit(e, &ctx, "writeback.binding.confirmed", &id,
             json!({"state":"active","externalPk":pk}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "writeback.binding.confirm", &id, "success", "");
    binding_row(e, &id)
}
fn binding_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "writeback.binding.list", PERM_READ)?;
    reject_unknown(p, &["adapterId", "deviceId", "limit"])?;
    let adapter_id = match s(p, "adapterId") {
        Some(a) => Some(crate::adapters::netbox_transport(e, &a)?
            ["adapterId"].as_str().unwrap_or_default().to_string()),
        None => None,
    };
    let mut st = e.conn.prepare(
        "SELECT id FROM writeback_bindings WHERE (?2 IS NULL OR adapter_id=?2) AND (?3 IS NULL OR entity_id=?3) ORDER BY confirmed_at DESC LIMIT ?1")?;
    let ids = st.query_map(params![limit(p)?, adapter_id, s(p, "deviceId")],
        |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    let items = ids.iter().map(|id| binding_row(e, id)).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"items": items}))
}
fn binding_revoke(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "writeback.binding.revoke", PERM_ADMIN)?;
    reject_unknown(p, &["id"])?;
    let id = req(p, "id")?;
    binding_row(e, &id)?;
    crate::itsm::in_tx(e, |e| {
        e.conn.execute("UPDATE writeback_bindings SET state='revoked' WHERE id=?1", params![id])?;
        emit(e, &ctx, "writeback.binding.revoked", &id, json!({"state":"revoked"}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "writeback.binding.revoke", &id, "success", "");
    binding_row(e, &id)
}

// ---------------------------------------------------------------- transport
/// Current object state: {transport, simulated, status, customFields, etag, etagState}
fn fetch_object(e: &Engine, adapter_id: &str, external_type: &str, pk: i64)
    -> Result<Value, ApiError> { fetch_object_prove(e, adapter_id, external_type, pk, false) }

/// ETag proof-or-cut (#86): a validator is only "proven" when
/// BOTH conditional GET honours it (304) AND a stale If-Match
/// PATCH is refused 412. The stale proof PATCH carries empty
/// custom_fields, so even a server that ignores If-Match
/// changes nothing — but then proof fails and writeback is cut
/// (no unconditional PATCH, no If-Match:*, no workaround).
fn fetch_object_prove(e: &Engine, adapter_id: &str, external_type: &str, pk: i64,
                      prove_if_match: bool) -> Result<Value, ApiError> {
    let t = crate::adapters::netbox_transport(e, adapter_id)?;
    if t["real"].as_bool() == Some(true) {
        let path = object_path(external_type, pk)?;
        let got = crate::adapters::netbox_get_object(e, adapter_id, &path, None)?;
        let status = got["status"].as_i64().unwrap_or(0);
        let etag = got["etag"].clone();
        // Probe: a validator is only proven if conditional GET
        // honours it (304). No ETag / no 304 => unproven = block.
        let mut etag_state = "unavailable";
        let mut conditional_status: Option<i64> = None;
        let mut stale_patch_status: Option<i64> = None;
        if status == 200 {
            if let Some(tag) = etag.as_str() {
                if let Ok(probe) = crate::adapters::netbox_get_object(
                        e, adapter_id, &path, Some(tag)) {
                    conditional_status = probe["status"].as_i64();
                    if conditional_status == Some(304) {
                        etag_state = "conditional-get-only";
                        if prove_if_match {
                            let stale = crate::adapters::netbox_patch_custom_fields(
                                e, adapter_id, &path, &json!({}),
                                "\"molecule-stale-etag-proof\"");
                            if let Ok(res) = stale {
                                stale_patch_status = res["status"].as_i64();
                                if stale_patch_status == Some(412) {
                                    etag_state = "proven";
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(json!({"transport":"netbox-adapter","simulated":false,"status":status,
            "path": path, "etagPresent": etag.is_string(),
            "conditionalGetStatus": conditional_status,
            "staleIfMatchPatchStatus": stale_patch_status,
            "customFields": got["body"].get("custom_fields").cloned().unwrap_or_else(|| json!({})),
            "etag": etag, "etagState": etag_state}))
    } else {
        let row: Option<(String, i64)> = e.conn.query_row(
            "SELECT fields_json,etag_counter FROM writeback_lab_objects WHERE adapter_id=?1 AND external_type=?2 AND external_pk=?3",
            params![t["adapterId"].as_str(), external_type, pk],
            |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        match row {
            Some((fields, counter)) => Ok(json!({
                "transport":"lab-simulated","simulated":true,"status":200,
                "customFields": serde_json::from_str::<Value>(&fields).unwrap_or_else(|_| json!({})),
                "etag": format!("\"lab-{counter}\""), "etagState":"proven"})),
            None => Ok(json!({"transport":"lab-simulated","simulated":true,"status":404,
                "customFields":{}, "etag":Value::Null, "etagState":"unavailable"})),
        }
    }
}
fn lab_upsert(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "writeback.labObject.upsert", PERM_ADMIN)?;
    reject_unknown(p, &["adapterId", "externalType", "externalPk", "customFields"])?;
    let t = crate::adapters::netbox_transport(e, &req(p, "adapterId")?)?;
    if t["real"].as_bool() == Some(true) {
        return Err(ApiError::validation(
            "lab objects are refused on an enabled (real) NetBox adapter; disable it for lab-simulated"));
    }
    let external_type = s(p, "externalType").unwrap_or_else(|| "dcim.device".into());
    object_path(&external_type, 1)?;
    let pk = p.get("externalPk").and_then(|v| v.as_i64()).filter(|n| *n > 0)
        .ok_or_else(|| ApiError::validation("externalPk required"))?;
    let fields = p.get("customFields").cloned().unwrap_or_else(|| json!({}));
    if !fields.is_object() {
        return Err(ApiError::validation("customFields must be an object"));
    }
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO writeback_lab_objects(adapter_id,external_type,external_pk,fields_json,etag_counter,updated_by,updated_at) VALUES(?1,?2,?3,?4,1,?5,?6) \
             ON CONFLICT(adapter_id,external_type,external_pk) DO UPDATE SET fields_json=excluded.fields_json,etag_counter=etag_counter+1,updated_by=excluded.updated_by,updated_at=excluded.updated_at",
            params![t["adapterId"].as_str(), external_type, pk, fields.to_string(),
                    ctx.username, now_str()])?;
        Ok(())
    })?;
    fetch_object(e, t["adapterId"].as_str().unwrap_or_default(), &external_type, pk)
}
fn probe(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "writeback.probe", PERM_WRITE)?;
    reject_unknown(p, &["bindingId"])?;
    let b = binding_row(e, &req(p, "bindingId")?)?;
    let obj = fetch_object_prove(e, b["adapterId"].as_str().unwrap_or_default(),
        b["externalType"].as_str().unwrap_or_default(),
        b["externalPk"].as_i64().unwrap_or_default(), true)?;
    Ok(json!({"binding": b, "object": obj,
        "writeAllowed": obj["etagState"] == "proven" && obj["status"] == 200,
        "note": "ETag proof-or-cut: conditional GET 304 AND stale If-Match PATCH 412 on the exact NetBox path; unproven blocks writeback — changelog is not CAS"}))
}

// ---------------------------------------------------------------- proposals
fn proposal_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT id,adapter_id,binding_id,device_id,external_type,external_pk,changes_json,manifest_json,manifest_hash,dry_run_json,etag,etag_state,transport,status,changeset_id,compensation_of,expires_at,created_by,created_at FROM writeback_proposals WHERE id=?1",
        params![id], |r| {
            let parse = |i: usize| -> rusqlite::Result<Value> {
                Ok(serde_json::from_str(&r.get::<_, String>(i)?).unwrap_or(Value::Null))
            };
            let transport = r.get::<_, String>(12)?;
            Ok(json!({"id":r.get::<_,String>(0)?,"adapterId":r.get::<_,String>(1)?,
                "bindingId":r.get::<_,String>(2)?,"deviceId":r.get::<_,String>(3)?,
                "externalType":r.get::<_,String>(4)?,"externalPk":r.get::<_,i64>(5)?,
                "changes":parse(6)?,"manifest":parse(7)?,"manifestHash":r.get::<_,String>(8)?,
                "dryRun":parse(9)?,"etag":r.get::<_,Option<String>>(10)?,
                "etagState":r.get::<_,String>(11)?,"transport":transport,
                "simulated":transport == "lab-simulated",
                "status":r.get::<_,String>(13)?,"changesetId":r.get::<_,Option<String>>(14)?,
                "compensationOf":r.get::<_,Option<String>>(15)?,
                "expiresAt":r.get::<_,String>(16)?,"createdBy":r.get::<_,String>(17)?,
                "createdAt":r.get::<_,String>(18)?}))
        }).map_err(|_| ApiError::validation(format!("writeback proposal not found: {id}")))
}

/// Validate desired changes against registry; returns sorted
/// [{field, from, to}] dry-run diff. No-op changes refused.
fn build_changes(e: &Engine, adapter_id: &str, external_type: &str,
                 desired: &Map<String, Value>, current: &Value)
    -> Result<Vec<Value>, ApiError> {
    if desired.is_empty() || desired.len() > 20 {
        return Err(ApiError::validation("changes must be 1..=20 molecule_* fields"));
    }
    let mut names: Vec<&String> = desired.keys().collect();
    names.sort();
    let mut out = Vec::new();
    for field in names {
        if !valid_field_name(field) {
            return Err(ApiError::validation(format!(
                "field {field} refused: T7 v1 writes allowlisted molecule_* custom fields only, never ordinary fields")));
        }
        let Some((value_type, enabled)) = registered_field(e, adapter_id, external_type, field) else {
            return Err(ApiError::validation(format!(
                "field {field} is not registered for {external_type} on this adapter (registered authority required)")));
        };
        if !enabled {
            return Err(ApiError::validation(format!("field {field} is registered but disabled")));
        }
        let to = &desired[field];
        if !valid_value_type(&value_type, to) {
            return Err(ApiError::validation(format!(
                "field {field} must be of registered type {value_type}")));
        }
        let from = current.get(field).cloned().unwrap_or(Value::Null);
        if &from == to {
            return Err(ApiError::validation(format!(
                "field {field} is already {to}; no-op writeback refused")));
        }
        out.push(json!({"field": field, "from": from, "to": to}));
    }
    Ok(out)
}

fn proposal_create_inner(e: &Engine, ctx: &SessionCtx, binding: &Value,
                         desired: &Map<String, Value>, compensation_of: Option<&str>,
                         lab_fault: Option<&str>) -> Result<Value, ApiError> {
    if binding["state"].as_str() != Some("active") {
        return Err(ApiError::conflict("binding is revoked; writeback refused"));
    }
    let adapter_id = binding["adapterId"].as_str().unwrap_or_default();
    let external_type = binding["externalType"].as_str().unwrap_or_default();
    let pk = binding["externalPk"].as_i64().unwrap_or_default();
    let obj = fetch_object_prove(e, adapter_id, external_type, pk, true)?;
    if obj["status"].as_i64() != Some(200) {
        return Err(ApiError::conflict(format!(
            "NetBox object {external_type} pk={pk} not readable (status {}); proposal refused",
            obj["status"])));
    }
    let changes = build_changes(e, adapter_id, external_type, desired, &obj["customFields"])?;
    let expires_at = expiry(APPROVAL_WINDOW_SECS);
    let manifest = json!({
        "driver": DRIVER, "adapterId": adapter_id, "bindingId": binding["id"],
        "deviceId": binding["entityId"], "externalType": external_type,
        "externalPk": pk, "changes": changes, "etag": obj["etag"],
        "etagState": obj["etagState"], "transport": obj["transport"],
        "compensationOf": compensation_of, "expiresAt": expires_at,
        "updateOnly": true, "singleObject": true});
    let manifest_hash = crate::sot::canonical_hash(&manifest);
    let dry_run = json!({"object": format!("{external_type} pk={pk}"),
        "diff": changes, "etag": obj["etag"], "etagState": obj["etagState"],
        "transport": obj["transport"], "simulated": obj["simulated"],
        "wouldPatch": {"custom_fields": desired}});
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO writeback_proposals(id,adapter_id,binding_id,device_id,external_type,external_pk,changes_json,manifest_json,manifest_hash,dry_run_json,etag,etag_state,transport,status,changeset_id,compensation_of,expires_at,created_by,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'draft',NULL,?14,?15,?16,?17)",
            params![id, adapter_id, binding["id"].as_str(), binding["entityId"].as_str(),
                    external_type, pk, json!(changes).to_string(), manifest.to_string(),
                    manifest_hash, dry_run.to_string(), obj["etag"].as_str(),
                    obj["etagState"].as_str(), obj["transport"].as_str(),
                    compensation_of, expires_at, ctx.username, now_str()])?;
        emit(e, ctx, "writeback.proposal.created", &id,
             json!({"state":"draft","manifestHash":manifest_hash}));
        Ok(())
    })?;
    // Governed path: one T2 changeset, single target, max-fail 0.
    let mut payload = json!({"proposalId": id, "manifestHash": manifest_hash,
                             "transport": obj["transport"]});
    if let Some(f) = lab_fault { payload["labFault"] = json!(f); }
    let cs = crate::spine::dispatch_as(e, "spine.changeset.create", &json!({
        "title": format!("NetBox writeback {external_type} pk={pk} ({} fields)", changes.len()),
        "driver": DRIVER, "maxFailPercent": 0,
        "templateRef": format!("writeback:{id}"),
        "vars": {"proposalId": id, "manifestHash": manifest_hash},
        "targets": [{"deviceId": binding["entityId"], "wave": 1, "payload": payload}],
        "idempotencyKey": format!("writeback-propose-{id}"),
    }), ctx.clone())?;
    let cs_id = cs["id"].as_str().unwrap_or_default().to_string();
    e.conn.execute(
        "UPDATE writeback_proposals SET changeset_id=?2,status='changeset_created' WHERE id=?1",
        params![id, cs_id])?;
    let mut out = proposal_row(e, &id)?;
    out["changeset"] = cs;
    Ok(out)
}
fn proposal_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "writeback.proposal.create", PERM_WRITE)?;
    reject_unknown(p, &["bindingId", "changes", "labFault"])?;
    crate::secret_scan::scan_json(p, "writeback.proposal.create")?;
    let binding = binding_row(e, &req(p, "bindingId")?)?;
    let desired = p.get("changes").and_then(|v| v.as_object()).cloned()
        .ok_or_else(|| ApiError::validation("changes {molecule_field: value} object required"))?;
    let lab_fault = s(p, "labFault");
    if let Some(f) = &lab_fault {
        if !matches!(f.as_str(), "timeout" | "conflict" | "readback-mismatch") {
            return Err(ApiError::validation("labFault: timeout|conflict|readback-mismatch"));
        }
    }
    let out = proposal_create_inner(e, &ctx, &binding, &desired, None, lab_fault.as_deref())?;
    let _ = e.audit(&ctx.username, "writeback.proposal.create",
                   out["id"].as_str().unwrap_or_default(), "success", "");
    Ok(out)
}
fn proposal_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "writeback.proposal.list", PERM_READ)?;
    reject_unknown(p, &["limit", "status", "deviceId"])?;
    let mut st = e.conn.prepare(
        "SELECT id FROM writeback_proposals WHERE (?2 IS NULL OR status=?2) AND (?3 IS NULL OR device_id=?3) ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let ids = st.query_map(params![limit(p)?, s(p, "status"), s(p, "deviceId")],
        |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    let items = ids.iter().map(|id| proposal_row(e, id)).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"items": items}))
}
fn proposal_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "writeback.proposal.get", PERM_READ)?;
    reject_unknown(p, &["id"])?;
    proposal_row(e, &req(p, "id")?)
}
/// Compensation: a NEW governed proposal reversing a prior
/// write (to -> from). Never an automatic rollback: it needs
/// its own dry-run, approval and read-back.
fn compensate(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "writeback.compensate", PERM_WRITE)?;
    reject_unknown(p, &["proposalId"])?;
    let orig = proposal_row(e, &req(p, "proposalId")?)?;
    if !matches!(orig["status"].as_str(),
                 Some("applied" | "conflict" | "unknown" | "readback_mismatch")) {
        return Err(ApiError::conflict(format!(
            "compensation requires an applied/conflict/unknown proposal, status is {}",
            orig["status"].as_str().unwrap_or("?"))));
    }
    let binding = binding_row(e, orig["bindingId"].as_str().unwrap_or_default())?;
    let mut desired = Map::new();
    for c in orig["changes"].as_array().cloned().unwrap_or_default() {
        desired.insert(c["field"].as_str().unwrap_or_default().into(), c["from"].clone());
    }
    let out = proposal_create_inner(e, &ctx, &binding, &desired,
                                    orig["id"].as_str(), None)?;
    let _ = e.audit(&ctx.username, "writeback.compensate",
                   out["id"].as_str().unwrap_or_default(), "success", "");
    Ok(out)
}

// ---------------------------------------------------------------- outbox
fn outbox_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "writeback.outbox.list", PERM_READ)?;
    reject_unknown(p, &["limit", "state", "proposalId"])?;
    let mut st = e.conn.prepare(
        "SELECT id,proposal_id,changeset_id,run_id,target_id,state,attempts,etag_before,etag_after,http_status,message,created_at,updated_at FROM writeback_outbox WHERE (?2 IS NULL OR state=?2) AND (?3 IS NULL OR proposal_id=?3) ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let rows = st.query_map(params![limit(p)?, s(p, "state"), s(p, "proposalId")], |r| Ok(json!({
        "id":r.get::<_,String>(0)?,"proposalId":r.get::<_,String>(1)?,
        "changesetId":r.get::<_,String>(2)?,"runId":r.get::<_,String>(3)?,
        "targetId":r.get::<_,String>(4)?,"state":r.get::<_,String>(5)?,
        "attempts":r.get::<_,i64>(6)?,"etagBefore":r.get::<_,Option<String>>(7)?,
        "etagAfter":r.get::<_,Option<String>>(8)?,"httpStatus":r.get::<_,Option<i64>>(9)?,
        "message":r.get::<_,String>(10)?,"createdAt":r.get::<_,String>(11)?,
        "updatedAt":r.get::<_,String>(12)?})))?;
    Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
}
fn outbox_set(e: &Engine, id: &str, state: &str, etag_after: Option<&str>,
              http_status: Option<i64>, message: &str) {
    let _ = e.conn.execute(
        "UPDATE writeback_outbox SET state=?2,etag_after=COALESCE(?3,etag_after),http_status=COALESCE(?4,http_status),message=?5,updated_at=?6 WHERE id=?1",
        params![id, state, etag_after, http_status, message, now_str()]);
}
fn proposal_status(e: &Engine, id: &str, status: &str) {
    let _ = e.conn.execute(
        "UPDATE writeback_proposals SET status=?2 WHERE id=?1", params![id, status]);
}

/// Reconcile an UNKNOWN outbox entry by independent read-back:
/// current == to => applied; == from => not applied (failed,
/// safe to re-propose); anything else => conflict. The spine
/// target still needs the operator verdict (spine.run.reconcile).
fn reconcile(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "writeback.reconcile", PERM_WRITE)?;
    reject_unknown(p, &["proposalId"])?;
    let proposal = proposal_row(e, &req(p, "proposalId")?)?;
    let obj = fetch_object(e, proposal["adapterId"].as_str().unwrap_or_default(),
        proposal["externalType"].as_str().unwrap_or_default(),
        proposal["externalPk"].as_i64().unwrap_or_default())?;
    if obj["status"].as_i64() != Some(200) {
        return Err(ApiError::conflict("read-back failed; outcome stays unknown"));
    }
    let changes = proposal["changes"].as_array().cloned().unwrap_or_default();
    let all_to = changes.iter().all(|c| {
        obj["customFields"].get(c["field"].as_str().unwrap_or_default())
            .cloned().unwrap_or(Value::Null) == c["to"] });
    let all_from = changes.iter().all(|c| {
        obj["customFields"].get(c["field"].as_str().unwrap_or_default())
            .cloned().unwrap_or(Value::Null) == c["from"] });
    let (state, status) = if all_to { ("readback_ok", "applied") }
        else if all_from { ("failed", "not_applied") }
        else { ("conflict", "conflict") };
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE writeback_outbox SET state=?2,message=?3,updated_at=?4 WHERE proposal_id=?1 AND state IN ('unknown','sending','sent')",
            params![proposal["id"].as_str(), state,
                    format!("reconciled by read-back: {status}"), now_str()])?;
        proposal_status(e, proposal["id"].as_str().unwrap_or_default(), status);
        emit(e, &ctx, "writeback.reconciled", proposal["id"].as_str().unwrap_or_default(),
             json!({"state": status}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "writeback.reconcile",
                   proposal["id"].as_str().unwrap_or_default(), "success", "");
    let mut out = proposal_row(e, proposal["id"].as_str().unwrap_or_default())?;
    out["reconciledState"] = json!(status);
    out["note"] = json!("spine target verdict still required via spine.run.reconcile");
    Ok(out)
}

// ---------------------------------------------------------------- execute
pub fn validate_create(max_fail: i64, payloads: &[Value]) -> Result<(), ApiError> {
    if max_fail != 0 {
        return Err(ApiError::validation(
            "netbox-writeback requires maxFailPercent=0 (single-object v1)"));
    }
    if payloads.len() != 1 {
        return Err(ApiError::validation(
            "netbox-writeback is single-object v1: exactly one target"));
    }
    let payload = &payloads[0];
    if payload.get("proposalId").and_then(|v| v.as_str()).unwrap_or_default().is_empty()
        || payload.get("manifestHash").and_then(|v| v.as_str())
            .map(|h| h.len() != 64).unwrap_or(true) {
        return Err(ApiError::validation(
            "writeback target payload needs proposalId + manifestHash (frozen T7 manifest)"));
    }
    if let Some(f) = payload.get("labFault").and_then(|v| v.as_str()) {
        if !matches!(f, "timeout" | "conflict" | "readback-mismatch") {
            return Err(ApiError::validation(
                "labFault: timeout|conflict|readback-mismatch"));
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

/// Execute the single writeback target. Called by spine AFTER
/// lease + write-ahead intent. Never returns Err.
pub fn execute(e: &Engine, ctx: &SessionCtx, cs: &Value, target: &Value,
               run_id: &str) -> Outcome {
    let cs_id = cs["id"].as_str().unwrap_or_default().to_string();
    let target_id = target["id"].as_str().unwrap_or_default().to_string();
    let payload = target["payload"].clone();
    let proposal_id = payload.get("proposalId").and_then(|v| v.as_str())
        .unwrap_or_default().to_string();
    let manifest_hash = payload.get("manifestHash").and_then(|v| v.as_str())
        .unwrap_or_default().to_string();
    let lab_fault = payload.get("labFault").and_then(|v| v.as_str())
        .unwrap_or_default().to_string();
    let fail = |code: &'static str, message: String| Outcome {
        state: "failed", code: Some(code), message,
        evidence: json!({"driver": DRIVER, "proposalId": proposal_id,
                         "manifestHash": manifest_hash, "sent": false}),
    };
    let proposal = match proposal_row(e, &proposal_id) {
        Ok(p) => p,
        Err(_) => return fail("ENVELOPE_PROPOSAL_NOT_FOUND",
            "envelope verify failed: writeback proposal not found; nothing sent".into()),
    };
    let simulated = proposal["simulated"].as_bool().unwrap_or(true);
    let evidence_base = json!({"driver": DRIVER, "proposalId": proposal_id,
        "manifestHash": manifest_hash, "transport": proposal["transport"],
        "simulated": simulated, "externalType": proposal["externalType"],
        "externalPk": proposal["externalPk"], "changes": proposal["changes"]});
    let fail2 = |code: &'static str, message: String| Outcome {
        state: "failed", code: Some(code), message,
        evidence: { let mut v = evidence_base.clone(); v["sent"] = json!(false); v },
    };
    if proposal["manifestHash"].as_str() != Some(manifest_hash.as_str()) {
        return fail2("ENVELOPE_HASH_MISMATCH",
            "envelope verify failed: manifestHash does not match frozen proposal; nothing sent".into());
    }
    if proposal["changesetId"].as_str() != Some(cs_id.as_str()) {
        return fail2("ENVELOPE_CHANGESET_MISMATCH",
            "envelope verify failed: proposal belongs to another changeset; nothing sent".into());
    }
    if is_expired(proposal["expiresAt"].as_str().unwrap_or_default()) {
        proposal_status(e, &proposal_id, "expired");
        return fail2("PROPOSAL_EXPIRED",
            "proposal expired (60-minute window); re-propose with fresh dry-run; nothing sent".into());
    }
    match cs["approvedAt"].as_str().and_then(age_secs) {
        Some(age) if age <= APPROVAL_WINDOW_SECS => {}
        _ => return fail2("APPROVAL_EXPIRED",
            "approval is older than 60 minutes (or unproven); re-approve; nothing sent".into()),
    }
    let binding = match binding_row(e, proposal["bindingId"].as_str().unwrap_or_default()) {
        Ok(b) => b,
        Err(_) => return fail2("BINDING_NOT_FOUND", "binding gone; nothing sent".into()),
    };
    if binding["state"].as_str() != Some("active") {
        return fail2("BINDING_REVOKED", "binding revoked since proposal; nothing sent".into());
    }
    // Fields must still be registered+enabled at execution.
    for c in proposal["changes"].as_array().cloned().unwrap_or_default() {
        let field = c["field"].as_str().unwrap_or_default();
        match registered_field(e, proposal["adapterId"].as_str().unwrap_or_default(),
                               proposal["externalType"].as_str().unwrap_or_default(), field) {
            Some((_, true)) => {}
            _ => return fail2("FIELD_UNREGISTERED",
                format!("field {field} no longer registered/enabled; nothing sent")),
        }
    }
    if !simulated {
        if let Err(msg) = crate::transport::gate(e, "netboxWriteback") {
            return fail2("TRANSPORT_GATED",
                format!("{msg}; NetBox writeback not sent (enable netboxWriteback, default off)"));
        }
    }
    if proposal["etagState"].as_str() != Some("proven") {
        proposal_status(e, &proposal_id, "blocked_etag_unproven");
        return fail2("ETAG_UNPROVEN",
            "ETag/If-Match CAS unproven for this NetBox; writeback blocked, nothing sent (changelog is not CAS)".into());
    }
    // Durable outbox BEFORE the PATCH (write-ahead).
    let outbox_id = uuid::Uuid::new_v4().to_string();
    let _ = crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO writeback_outbox(id,proposal_id,changeset_id,run_id,target_id,state,attempts,etag_before,message,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'sending',1,?6,'PATCH custom_fields with If-Match',?7,?7)",
            params![outbox_id, proposal_id, cs_id, run_id, target_id,
                    proposal["etag"].as_str(), now_str()])?;
        proposal_status(e, &proposal_id, "sending");
        emit(e, ctx, "writeback.attempt.sending", &proposal_id,
             json!({"state":"sending","manifestHash":manifest_hash}));
        Ok(())
    });
    let desired: Map<String, Value> = proposal["changes"].as_array().cloned()
        .unwrap_or_default().iter()
        .map(|c| (c["field"].as_str().unwrap_or_default().to_string(), c["to"].clone()))
        .collect();
    let adapter_id = proposal["adapterId"].as_str().unwrap_or_default().to_string();
    let external_type = proposal["externalType"].as_str().unwrap_or_default().to_string();
    let pk = proposal["externalPk"].as_i64().unwrap_or_default();
    let etag = proposal["etag"].as_str().unwrap_or_default().to_string();

    // ---- PATCH (real or lab-simulated CAS)
    let (http_status, new_etag, transport_error): (i64, Option<String>, Option<String>) =
        if simulated {
            match lab_fault.as_str() {
                "timeout" => (0, None, Some("lab-simulated PATCH timeout".into())),
                "conflict" => (412, None, None),
                _ => {
                    // CAS against lab store: etag must still match.
                    let cur = fetch_object(e, &adapter_id, &external_type, pk)
                        .unwrap_or_else(|_| json!({"status":0}));
                    if cur["etag"].as_str() != Some(etag.as_str()) {
                        (412, None, None)
                    } else {
                        let mut fields = cur["customFields"].as_object().cloned()
                            .unwrap_or_default();
                        for (k, v) in &desired { fields.insert(k.clone(), v.clone()); }
                        if lab_fault == "readback-mismatch" {
                            // Land a different value than approved.
                            if let Some((k, _)) = desired.iter().next() {
                                fields.insert(k.clone(), json!("__mismatch__"));
                            }
                        }
                        let _ = e.conn.execute(
                            "UPDATE writeback_lab_objects SET fields_json=?4,etag_counter=etag_counter+1,updated_at=?5 WHERE adapter_id=?1 AND external_type=?2 AND external_pk=?3",
                            params![adapter_id, external_type, pk,
                                    Value::Object(fields).to_string(), now_str()]);
                        let after = fetch_object(e, &adapter_id, &external_type, pk)
                            .unwrap_or_else(|_| json!({}));
                        (200, after["etag"].as_str().map(|t| t.to_string()), None)
                    }
                }
            }
        } else {
            let path = object_path(&external_type, pk).unwrap_or_default();
            match crate::adapters::netbox_patch_custom_fields(
                    e, &adapter_id, &path, &Value::Object(desired.clone()), &etag) {
                Ok(res) => (res["status"].as_i64().unwrap_or(0),
                            res["etag"].as_str().map(|t| t.to_string()), None),
                Err(err) => (0, None, Some(err.message)),
            }
        };

    if let Some(err) = transport_error {
        outbox_set(e, &outbox_id, "unknown", None, None,
                   &format!("transport error after sending; outcome unknown: {err}"));
        proposal_status(e, &proposal_id, "unknown");
        emit(e, ctx, "writeback.attempt.unknown", &proposal_id, json!({"state":"unknown"}));
        return Outcome { state: "unknown", code: Some("OUTCOME_UNKNOWN"),
            message: "PATCH outcome unknown (transport); lease retained, reconcile by read-back — never blind retry".into(),
            evidence: { let mut v = evidence_base; v["sent"] = json!(true);
                        v["outboxId"] = json!(outbox_id); v } };
    }
    if http_status == 412 || http_status == 409 {
        outbox_set(e, &outbox_id, "conflict", None, Some(http_status),
                   "If-Match failed: object changed since dry-run");
        proposal_status(e, &proposal_id, "conflict");
        emit(e, ctx, "writeback.attempt.conflict", &proposal_id, json!({"state":"conflict"}));
        return Outcome { state: "failed", code: Some("WRITEBACK_CONFLICT"),
            message: format!("NetBox CAS conflict (HTTP {http_status}): object changed since dry-run; nothing overwritten — re-propose or compensate"),
            evidence: { let mut v = evidence_base; v["sent"] = json!(true);
                        v["outboxId"] = json!(outbox_id); v["httpStatus"] = json!(http_status); v } };
    }
    if !(200..300).contains(&http_status) {
        outbox_set(e, &outbox_id, "failed", None, Some(http_status),
                   "PATCH refused by NetBox");
        proposal_status(e, &proposal_id, "failed");
        return Outcome { state: "failed", code: Some("WRITEBACK_REFUSED"),
            message: format!("NetBox PATCH refused (HTTP {http_status}); no write claimed"),
            evidence: { let mut v = evidence_base; v["sent"] = json!(true);
                        v["outboxId"] = json!(outbox_id); v["httpStatus"] = json!(http_status); v } };
    }
    outbox_set(e, &outbox_id, "sent", new_etag.as_deref(), Some(http_status),
               "PATCH accepted; verifying by independent read-back");
    // ---- independent read-back
    let after = fetch_object(e, &adapter_id, &external_type, pk)
        .unwrap_or_else(|_| json!({"status":0}));
    let verified = after["status"].as_i64() == Some(200)
        && desired.iter().all(|(k, v)| {
            after["customFields"].get(k).cloned().unwrap_or(Value::Null) == *v });
    if verified {
        outbox_set(e, &outbox_id, "readback_ok",
                   after["etag"].as_str(), Some(http_status),
                   "read-back matches approved manifest");
        proposal_status(e, &proposal_id, "applied");
        emit(e, ctx, "writeback.attempt.applied", &proposal_id,
             json!({"state":"applied","manifestHash":manifest_hash}));
        Outcome { state: "succeeded", code: None,
            message: format!("NetBox writeback applied + read-back verified ({}; {} fields{})",
                external_type, desired.len(),
                if simulated { ", lab-simulated" } else { "" }),
            evidence: { let mut v = evidence_base; v["sent"] = json!(true);
                        v["outboxId"] = json!(outbox_id);
                        v["etagAfter"] = after["etag"].clone(); v } }
    } else {
        outbox_set(e, &outbox_id, "unknown", after["etag"].as_str(), Some(http_status),
                   "read-back does not match approved manifest");
        proposal_status(e, &proposal_id, "readback_mismatch");
        emit(e, ctx, "writeback.attempt.unknown", &proposal_id,
             json!({"state":"readback_mismatch"}));
        Outcome { state: "unknown", code: Some("READBACK_MISMATCH"),
            message: "PATCH accepted but read-back does not match manifest; outcome unknown, reconcile/compensate — never blind retry".into(),
            evidence: { let mut v = evidence_base; v["sent"] = json!(true);
                        v["outboxId"] = json!(outbox_id);
                        v["readBack"] = after["customFields"].clone(); v } }
    }
}

// ---------------------------------------------------------------- RPC
fn status(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "writeback.status", PERM_READ)?;
    reject_unknown(p, &[])?;
    let mut adapters = Vec::new();
    if let Ok(mut st) = e.conn.prepare("SELECT id FROM adapters WHERE type='netbox' ORDER BY slug") {
        if let Ok(ids) = st.query_map([], |r| r.get::<_, String>(0)) {
            for id in ids.flatten() {
                if let Ok(t) = crate::adapters::netbox_transport(e, &id) { adapters.push(t); }
            }
        }
    }
    Ok(json!({
        "driver": DRIVER, "updateOnly": true, "singleObject": true,
        "objectTypes": OBJECT_TYPES.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
        "fieldAllowlist": "registered molecule_* custom fields only",
        "approvalWindowMinutes": 60, "maxFailPercent": 0,
        "etagCasRequired": true, "adapters": adapters,
        "etagNote": "proof-or-cut: conditional GET 304 + stale If-Match PATCH 412; unproven blocks (changelog is not CAS); real execute also requires netboxWriteback flag (default off) + kill switch released",
        "transports": [
            {"name":"netbox-adapter","simulated":false,
             "note":"real GET/PATCH via T3 adapter SSRF policy + vault-ref credential"},
            {"name":"lab-simulated","simulated":true,
             "note":"disabled adapter: seeded lab object store, records say simulated:true"},
        ],
        "outOfScope": ["create","delete","bulk","ordinary fields","nautobot",
            "github","gitlab","jira","servicenow","custom","auto-sync"],
    }))
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "writeback.status" => status(e, p),
        "writeback.field.register" => field_register(e, p),
        "writeback.field.list" => field_list(e, p),
        "writeback.binding.confirm" => binding_confirm(e, p),
        "writeback.binding.list" => binding_list(e, p),
        "writeback.binding.revoke" => binding_revoke(e, p),
        "writeback.probe" => probe(e, p),
        "writeback.labObject.upsert" => lab_upsert(e, p),
        "writeback.proposal.create" => proposal_create(e, p),
        "writeback.proposal.list" => proposal_list(e, p),
        "writeback.proposal.get" => proposal_get(e, p),
        "writeback.outbox.list" => outbox_list(e, p),
        "writeback.reconcile" => reconcile(e, p),
        "writeback.compensate" => compensate(e, p),
        _ => Err(ApiError::validation(format!("unknown writeback method {method}"))),
    }
}
