//! #83 T4 bulk Jinja config render + drift (3/3 agree v2).
//! Invariants:
//! - template comes from the lightweight Git module at a PINNED
//!   full commit sha only (`git::read_pinned`); branch names are
//!   refused, so a render is reproducible forever;
//! - variables resolve global -> country -> site -> role ->
//!   device (tags are selectors, never precedence). A key a
//!   var set marks `protectedKeys` cannot be overridden by any
//!   more-specific layer; the blocked override is recorded in
//!   provenance, never silently applied. Reserved context keys
//!   (device/site/tags) cannot be set by var sets at all, and
//!   secret-looking keys/values are refused (secrets resolve at
//!   execution time in later slices, never in a render artifact);
//! - the selector is AND across every provided criterion and is
//!   FROZEN at render time: the resolved device ids, the SoT
//!   snapshot hash and the var-set hash are stored with the
//!   render, so later SoT/var changes never mutate an artifact;
//! - rendering is strict + sandboxed (minijinja: Strict
//!   undefined, no loader so include/extends fail, no globals,
//!   fuel + recursion caps, template/output size caps). Any
//!   device failing strict render fails the WHOLE render — no
//!   partial artifact set is ever stored;
//! - drift compares the rendered artifact (managed desired)
//!   against caller-supplied observed running config text.
//!   Observed text is hashed + diffed, never persisted (it may
//!   contain secrets; secret-looking diff lines are redacted).
//!   A device with no observed input is `unknown`, never clean.
//!   Remediation is a governed spine changeset proposal only —
//!   T4 never pushes anything to a device.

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

pub const PERM_READ: &str = "config:read";
pub const PERM_WRITE: &str = "config:write";
pub const PERM_ADMIN: &str = "config:admin";
const SCOPES: &[&str] = &["global", "country", "site", "role", "device"];
const RESERVED: &[&str] = &["device", "site", "tags"];
const MAX_TEMPLATE: usize = 256 * 1024;
const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_DEVICES: usize = 500;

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
    let _ = crate::events::emit_aaa(e, event, "config", id, ctx, payload);
}
fn audit(e: &Engine, ctx: &SessionCtx, method: &str, id: &str) {
    let _ = e.audit(&ctx.username, method, id, "success", "");
}
fn limit(p: &Value) -> Result<i64, ApiError> {
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&n) { return Err(ApiError::validation("limit must be 1..=200")); }
    Ok(n)
}
fn str_list(v: Option<&Value>, field: &str) -> Result<Vec<String>, ApiError> {
    match v {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::Array(a)) => {
            if a.len() > 200 { return Err(ApiError::validation(format!("{field} too many entries"))); }
            a.iter().map(|x| x.as_str().filter(|t| !t.trim().is_empty()).map(|t| t.to_string())
                .ok_or_else(|| ApiError::validation(format!("{field} must be strings")))).collect()
        }
        _ => Err(ApiError::validation(format!("{field} must be an array"))),
    }
}

// ---------------------------------------------------------------- var sets
fn validate_vars(vars: &Value, protected: &[String]) -> Result<(), ApiError> {
    let obj = vars.as_object()
        .ok_or_else(|| ApiError::validation("vars must be an object"))?;
    if obj.len() > 500 { return Err(ApiError::validation("vars too many keys")); }
    for k in obj.keys() {
        if RESERVED.contains(&k.as_str()) {
            return Err(ApiError::validation(format!(
                "vars key {k} is reserved (injected from SoT, cannot be overridden)")));
        }
        if !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || k.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(true) {
            return Err(ApiError::validation(format!("vars key {k} is not a valid identifier")));
        }
    }
    for k in protected {
        if !obj.contains_key(k) {
            return Err(ApiError::validation(format!(
                "protectedKeys entry {k} is not present in vars")));
        }
    }
    crate::secret_scan::scan_json(vars, "config.vars")?;
    Ok(())
}
fn var_set_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT id,name,scope_type,scope_key,vars_json,protected_json,version,created_by,created_at,updated_at FROM config_var_sets WHERE id=?1",
        params![id], |r| Ok(json!({
            "id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,
            "scopeType":r.get::<_,String>(2)?,"scopeKey":r.get::<_,String>(3)?,
            "vars":serde_json::from_str::<Value>(&r.get::<_,String>(4)?).unwrap_or(json!({})),
            "protectedKeys":serde_json::from_str::<Value>(&r.get::<_,String>(5)?).unwrap_or(json!([])),
            "version":r.get::<_,i64>(6)?,"createdBy":r.get::<_,String>(7)?,
            "createdAt":r.get::<_,String>(8)?,"updatedAt":r.get::<_,String>(9)?})))
        .map_err(|_| ApiError::validation(format!("var set not found: {id}")))
}
fn var_set_params(p: &Value) -> Result<(String, String, String, Value, Vec<String>), ApiError> {
    let name = req(p, "name")?;
    if name.len() > 200 { return Err(ApiError::validation("name too long")); }
    let scope = req(p, "scopeType")?;
    if !SCOPES.contains(&scope.as_str()) {
        return Err(ApiError::validation(format!("scopeType must be one of {}", SCOPES.join("/"))));
    }
    let key = if scope == "global" { String::new() } else { req(p, "scopeKey")? };
    if scope == "country" && !(key.len() == 2 && key.chars().all(|c| c.is_ascii_uppercase())) {
        return Err(ApiError::validation("country scopeKey must be ISO 3166 alpha-2 uppercase"));
    }
    let vars = p.get("vars").cloned().unwrap_or_else(|| json!({}));
    let protected = str_list(p.get("protectedKeys"), "protectedKeys")?;
    validate_vars(&vars, &protected)?;
    Ok((name, scope, key, vars, protected))
}
fn var_set_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "config.varSet.create", PERM_WRITE)?;
    reject_unknown(p, &["name", "scopeType", "scopeKey", "vars", "protectedKeys"])?;
    let (name, scope, key, vars, protected) = var_set_params(p)?;
    let dupe: i64 = e.conn.query_row(
        "SELECT COUNT(*) FROM config_var_sets WHERE scope_type=?1 AND scope_key=?2",
        params![scope, key], |r| r.get(0))?;
    if dupe > 0 {
        return Err(ApiError::conflict(format!(
            "a var set already exists for {scope}:{key}; update it instead")));
    }
    let id = uuid::Uuid::new_v4().to_string();
    e.conn.execute(
        "INSERT INTO config_var_sets(id,name,scope_type,scope_key,vars_json,protected_json,version,created_by,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,1,?7,?8,?8)",
        params![id, name, scope, key, vars.to_string(), json!(protected).to_string(),
                ctx.username, now_str()])?;
    emit(e, &ctx, "config.varset.created", &id, json!({"state": scope}));
    audit(e, &ctx, "config.varSet.create", &id);
    var_set_row(e, &id)
}
fn var_set_update(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "config.varSet.update", PERM_WRITE)?;
    reject_unknown(p, &["id", "name", "scopeType", "scopeKey", "vars", "protectedKeys", "expectedVersion"])?;
    let id = req(p, "id")?;
    let cur = var_set_row(e, &id)?;
    if let Some(v) = p.get("expectedVersion").and_then(|x| x.as_i64()) {
        if v != cur["version"].as_i64().unwrap_or(0) {
            return Err(ApiError::conflict("VERSION_CONFLICT: var set version conflict; re-read"));
        }
    }
    let (name, scope, key, vars, protected) = var_set_params(p)?;
    let dupe: i64 = e.conn.query_row(
        "SELECT COUNT(*) FROM config_var_sets WHERE scope_type=?1 AND scope_key=?2 AND id<>?3",
        params![scope, key, id], |r| r.get(0))?;
    if dupe > 0 { return Err(ApiError::conflict("another var set owns that scope")); }
    e.conn.execute(
        "UPDATE config_var_sets SET name=?2,scope_type=?3,scope_key=?4,vars_json=?5,protected_json=?6,version=version+1,updated_at=?7 WHERE id=?1",
        params![id, name, scope, key, vars.to_string(), json!(protected).to_string(), now_str()])?;
    emit(e, &ctx, "config.varset.updated", &id, json!({"state": scope}));
    audit(e, &ctx, "config.varSet.update", &id);
    var_set_row(e, &id)
}
fn var_set_delete(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "config.varSet.delete", PERM_ADMIN)?;
    reject_unknown(p, &["id"])?;
    let id = req(p, "id")?;
    let _ = var_set_row(e, &id)?;
    e.conn.execute("DELETE FROM config_var_sets WHERE id=?1", params![id])?;
    emit(e, &ctx, "config.varset.deleted", &id, json!({"state": "deleted"}));
    audit(e, &ctx, "config.varSet.delete", &id);
    Ok(json!({"id": id, "deleted": true}))
}
fn var_set_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let _ctx = require(e, p, "config.varSet.list", PERM_READ)?;
    reject_unknown(p, &["limit"])?;
    let mut st = e.conn.prepare(
        "SELECT id FROM config_var_sets ORDER BY scope_type,scope_key LIMIT ?1")?;
    let ids: Vec<String> = st.query_map(params![limit(p)?], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut items = Vec::new();
    for id in ids { items.push(var_set_row(e, &id)?); }
    Ok(json!({"items": items}))
}

// ---------------------------------------------------------------- selector
struct Device {
    id: String, name: String, role: Option<String>, vendor: Option<String>,
    model: Option<String>, serial: Option<String>, mgmt: Option<String>,
    status: String, site_id: String, site_slug: String, site_name: String,
    country: Option<String>, region: Option<String>, tags: Vec<String>,
}
fn load_devices(e: &Engine) -> Result<Vec<Device>, ApiError> {
    let mut st = e.conn.prepare(
        "SELECT d.id,d.name,d.role,d.vendor,d.model,d.serial,d.management_ip,d.status,d.site_id,s.slug,s.name,s.country,s.region FROM sot_devices d JOIN sot_sites s ON s.id=d.site_id ORDER BY d.name,d.id")?;
    let rows = st.query_map([], |r| Ok(Device {
        id: r.get(0)?, name: r.get(1)?, role: r.get(2)?, vendor: r.get(3)?,
        model: r.get(4)?, serial: r.get(5)?, mgmt: r.get(6)?, status: r.get(7)?,
        site_id: r.get(8)?, site_slug: r.get(9)?, site_name: r.get(10)?,
        country: r.get(11)?, region: r.get(12)?, tags: vec![],
    }))?;
    let mut out: Vec<Device> = rows.collect::<Result<_, _>>()?;
    for d in &mut out {
        let mut st = e.conn.prepare(
            "SELECT t.slug FROM sot_tag_links l JOIN sot_tags t ON t.id=l.tag_id WHERE l.entity_type='device' AND l.entity_id=?1 ORDER BY t.slug")?;
        d.tags = st.query_map(params![d.id], |r| r.get(0))?.collect::<Result<_, _>>()?;
    }
    Ok(out)
}
/// AND selector: every provided criterion must match; tagsAll
/// requires ALL listed tags. At least one criterion is required
/// so an empty selector can never bulk-render the whole estate.
fn select_devices(e: &Engine, sel: &Value) -> Result<Vec<Device>, ApiError> {
    let obj = sel.as_object()
        .ok_or_else(|| ApiError::validation("selector must be an object"))?;
    for k in obj.keys() {
        if !["siteIds", "countries", "roles", "tagsAll", "deviceIds", "statuses"].contains(&k.as_str()) {
            return Err(ApiError::validation(format!("unknown selector field: {k}")));
        }
    }
    let sites = str_list(sel.get("siteIds"), "selector.siteIds")?;
    let countries = str_list(sel.get("countries"), "selector.countries")?;
    let roles = str_list(sel.get("roles"), "selector.roles")?;
    let tags = str_list(sel.get("tagsAll"), "selector.tagsAll")?;
    let ids = str_list(sel.get("deviceIds"), "selector.deviceIds")?;
    let mut statuses = str_list(sel.get("statuses"), "selector.statuses")?;
    if statuses.is_empty() { statuses = vec!["active".into()]; }
    if sites.is_empty() && countries.is_empty() && roles.is_empty()
        && tags.is_empty() && ids.is_empty() && sel.get("statuses").is_none() {
        return Err(ApiError::validation(
            "selector needs at least one criterion (siteIds/countries/roles/tagsAll/deviceIds/statuses)"));
    }
    let picked: Vec<Device> = load_devices(e)?.into_iter().filter(|d| {
        (sites.is_empty() || sites.contains(&d.site_id) || sites.contains(&d.site_slug))
            && (countries.is_empty() || d.country.as_ref().map(|c| countries.contains(c)).unwrap_or(false))
            && (roles.is_empty() || d.role.as_ref().map(|r| roles.contains(r)).unwrap_or(false))
            && tags.iter().all(|t| d.tags.contains(t))
            && (ids.is_empty() || ids.contains(&d.id))
            && statuses.contains(&d.status)
    }).collect();
    if picked.is_empty() {
        return Err(ApiError::validation("selector matched no devices"));
    }
    if picked.len() > MAX_DEVICES {
        return Err(ApiError::validation(format!("selector matched >{MAX_DEVICES} devices")));
    }
    Ok(picked)
}
fn custom_values(e: &Engine, entity_type: &str, entity_id: &str) -> Result<Value, ApiError> {
    let mut st = e.conn.prepare(
        "SELECT d.key,v.value_json FROM sot_custom_values v JOIN sot_custom_field_defs d ON d.id=v.definition_id WHERE v.entity_type=?1 AND v.entity_id=?2 ORDER BY d.key")?;
    let rows = st.query_map(params![entity_type, entity_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut map = Map::new();
    for row in rows {
        let (k, v) = row?;
        map.insert(k, serde_json::from_str(&v).unwrap_or(Value::Null));
    }
    Ok(Value::Object(map))
}

/// Resolve vars for one device. Returns (context, provenance).
fn resolve_vars(e: &Engine, d: &Device) -> Result<(Value, Value), ApiError> {
    let layers: Vec<(&str, Vec<String>)> = vec![
        ("global", vec![String::new()]),
        ("country", d.country.clone().into_iter().collect()),
        ("site", vec![d.site_id.clone(), d.site_slug.clone()]),
        ("role", d.role.clone().into_iter().collect()),
        ("device", vec![d.id.clone(), d.name.clone()]),
    ];
    let mut merged = Map::new();
    let mut provenance = Map::new();
    let mut protected: std::collections::HashSet<String> = Default::default();
    for (scope, keys) in layers {
        for key in keys {
            let row: Option<(String, String, String)> = e.conn.query_row(
                "SELECT id,vars_json,protected_json FROM config_var_sets WHERE scope_type=?1 AND scope_key=?2",
                params![scope, key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?;
            let Some((set_id, vars_json, prot_json)) = row else { continue };
            let vars: Value = serde_json::from_str(&vars_json).unwrap_or(json!({}));
            let prot: Vec<String> = serde_json::from_str(&prot_json).unwrap_or_default();
            if let Some(obj) = vars.as_object() {
                for (k, v) in obj {
                    if protected.contains(k) {
                        if let Some(p) = provenance.get_mut(k).and_then(|x| x.as_object_mut()) {
                            let blocked = p.entry("blockedOverrides".to_string())
                                .or_insert_with(|| json!([]));
                            if let Some(a) = blocked.as_array_mut() {
                                a.push(json!({"scope": scope, "scopeKey": key, "varSetId": set_id}));
                            }
                        }
                        continue;
                    }
                    merged.insert(k.clone(), v.clone());
                    provenance.insert(k.clone(), json!({
                        "scope": scope, "scopeKey": key, "varSetId": set_id,
                        "protected": prot.contains(k)}));
                }
            }
            for k in prot { protected.insert(k); }
        }
    }
    let mut ctx = merged;
    ctx.insert("device".into(), json!({
        "id": d.id, "name": d.name, "role": d.role, "vendor": d.vendor,
        "model": d.model, "serial": d.serial, "managementIp": d.mgmt,
        "status": d.status, "custom": custom_values(e, "device", &d.id)?}));
    ctx.insert("site".into(), json!({
        "id": d.site_id, "slug": d.site_slug, "name": d.site_name,
        "country": d.country, "region": d.region,
        "custom": custom_values(e, "site", &d.site_id)?}));
    ctx.insert("tags".into(), json!(d.tags));
    Ok((Value::Object(ctx), Value::Object(provenance)))
}

fn render_template(template: &str, context: &Value) -> Result<String, ApiError> {
    if template.len() > MAX_TEMPLATE {
        return Err(ApiError::validation("template exceeds 256 KiB cap"));
    }
    let mut env = minijinja::Environment::new();
    env.set_undefined_behavior(minijinja::UndefinedBehavior::Strict);
    env.set_auto_escape_callback(|_| minijinja::AutoEscape::None);
    env.set_fuel(Some(100_000));
    env.set_recursion_limit(50);
    // Sandbox: no loader is ever set (include/extends/import
    // fail), and the default globals are removed so a template
    // can only see the resolved context + standard filters/tests.
    for g in ["range", "dict", "lipsum", "cycler", "joiner", "namespace"] {
        env.remove_global(g);
    }
    let out = env.render_str(template, minijinja::value::Serde(context.clone()))
        .map_err(|err| ApiError::validation(format!("template render failed: {err}")))?;
    if out.len() > MAX_OUTPUT {
        return Err(ApiError::validation("rendered output exceeds 1 MiB cap"));
    }
    Ok(out)
}

// ---------------------------------------------------------------- renders
fn render_row(e: &Engine, id: &str, with_artifacts: bool) -> Result<Value, ApiError> {
    let mut row = e.conn.query_row(
        "SELECT id,name,repo,commit_sha,path,template_hash,selector_json,frozen_ids_json,snapshot_hash,var_sets_hash,status,created_by,created_at FROM config_renders WHERE id=?1",
        params![id], |r| Ok(json!({
            "id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,
            "repo":r.get::<_,String>(2)?,"commit":r.get::<_,String>(3)?,
            "path":r.get::<_,String>(4)?,"templateHash":r.get::<_,String>(5)?,
            "selector":serde_json::from_str::<Value>(&r.get::<_,String>(6)?).unwrap_or(json!({})),
            "frozenDeviceIds":serde_json::from_str::<Value>(&r.get::<_,String>(7)?).unwrap_or(json!([])),
            "snapshotHash":r.get::<_,String>(8)?,"varSetsHash":r.get::<_,String>(9)?,
            "status":r.get::<_,String>(10)?,"createdBy":r.get::<_,String>(11)?,
            "createdAt":r.get::<_,String>(12)?})))
        .map_err(|_| ApiError::validation(format!("render not found: {id}")))?;
    if with_artifacts {
        let mut st = e.conn.prepare(
            "SELECT id,device_id,device_name,vars_json,vars_hash,provenance_json,content,artifact_hash FROM config_artifacts WHERE render_id=?1 ORDER BY device_name,device_id")?;
        let rows = st.query_map(params![id], |r| Ok(json!({
            "id":r.get::<_,String>(0)?,"deviceId":r.get::<_,String>(1)?,
            "deviceName":r.get::<_,String>(2)?,
            "vars":serde_json::from_str::<Value>(&r.get::<_,String>(3)?).unwrap_or(json!({})),
            "varsHash":r.get::<_,String>(4)?,
            "provenance":serde_json::from_str::<Value>(&r.get::<_,String>(5)?).unwrap_or(json!({})),
            "content":r.get::<_,String>(6)?,"artifactHash":r.get::<_,String>(7)?})))?;
        row["artifacts"] = json!(rows.collect::<Result<Vec<_>, _>>()?);
    }
    Ok(row)
}
fn render_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "config.render.create", PERM_WRITE)?;
    reject_unknown(p, &["name", "repo", "commit", "path", "selector"])?;
    let name = req(p, "name")?;
    if name.len() > 200 { return Err(ApiError::validation("name too long")); }
    let repo = req(p, "repo")?;
    let commit = req(p, "commit")?;
    let path = req(p, "path")?;
    let selector = p.get("selector").cloned().unwrap_or_else(|| json!({}));
    // Pinned git template only: read_pinned refuses non-40-hex.
    let file = crate::git::read_pinned(e, &repo, &commit, &path)?;
    let template = file["content"].as_str().unwrap_or_default().to_string();
    let template_hash = crate::crypto::sha256_hex(&template);
    let devices = select_devices(e, &selector)?;
    // Render everything BEFORE any write: strict failure on one
    // device refuses the whole batch (no partial artifacts).
    let mut artifacts = Vec::new();
    for d in &devices {
        let (context, provenance) = resolve_vars(e, d)?;
        let content = render_template(&template, &context)
            .map_err(|err| ApiError::validation(format!("device {}: {}", d.name, err.message)))?;
        artifacts.push(json!({
            "deviceId": d.id, "deviceName": d.name, "vars": context,
            "varsHash": crate::sot::canonical_hash(&context),
            "provenance": provenance, "content": content,
            "artifactHash": crate::crypto::sha256_hex(&content)}));
    }
    let snapshot_hash = crate::sot::canonical_hash(&crate::sot::export_value(e)?);
    let mut st = e.conn.prepare(
        "SELECT id,scope_type,scope_key,vars_json,protected_json,version FROM config_var_sets ORDER BY scope_type,scope_key")?;
    let sets: Vec<Value> = st.query_map([], |r| Ok(json!({
        "id":r.get::<_,String>(0)?,"scopeType":r.get::<_,String>(1)?,
        "scopeKey":r.get::<_,String>(2)?,"vars":r.get::<_,String>(3)?,
        "protected":r.get::<_,String>(4)?,"version":r.get::<_,i64>(5)?})))?
        .collect::<Result<_, _>>()?;
    let var_sets_hash = crate::sot::canonical_hash(&json!(sets));
    let frozen: Vec<String> = devices.iter().map(|d| d.id.clone()).collect();
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO config_renders(id,name,repo,commit_sha,path,template_hash,selector_json,frozen_ids_json,snapshot_hash,var_sets_hash,status,created_by,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'rendered',?11,?12)",
            params![id, name, repo, commit, path, template_hash, selector.to_string(),
                    json!(frozen).to_string(), snapshot_hash, var_sets_hash,
                    ctx.username, now_str()])?;
        for a in &artifacts {
            e.conn.execute(
                "INSERT INTO config_artifacts(id,render_id,device_id,device_name,vars_json,vars_hash,provenance_json,content,artifact_hash) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![uuid::Uuid::new_v4().to_string(), id,
                        a["deviceId"].as_str(), a["deviceName"].as_str(),
                        a["vars"].to_string(), a["varsHash"].as_str(),
                        a["provenance"].to_string(), a["content"].as_str(),
                        a["artifactHash"].as_str()])?;
        }
        emit(e, &ctx, "config.render.created", &id,
             json!({"state": "rendered", "manifestHash": template_hash}));
        Ok(())
    })?;
    audit(e, &ctx, "config.render.create", &id);
    render_row(e, &id, true)
}
fn render_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let _ctx = require(e, p, "config.render.list", PERM_READ)?;
    reject_unknown(p, &["limit"])?;
    let mut st = e.conn.prepare(
        "SELECT id FROM config_renders ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let ids: Vec<String> = st.query_map(params![limit(p)?], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut items = Vec::new();
    for id in ids { items.push(render_row(e, &id, false)?); }
    Ok(json!({"items": items}))
}
fn render_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let _ctx = require(e, p, "config.render.get", PERM_READ)?;
    reject_unknown(p, &["id"])?;
    render_row(e, &req(p, "id")?, true)
}

// ---------------------------------------------------------------- drift
fn normalize(text: &str) -> Vec<String> {
    text.lines().map(|l| l.trim_end().to_string())
        .filter(|l| !l.trim().is_empty()).collect()
}
fn redact(line: &str) -> String {
    let low = line.to_lowercase();
    if ["password", "secret", "token", "community", "key "].iter().any(|k| low.contains(k)) {
        "<redacted secret-looking line>".into()
    } else { line.to_string() }
}
/// Line diff (LCS) of managed desired vs observed. `-` = in
/// desired, missing on device; `+` = on device, not in desired.
fn diff_lines(desired: &[String], observed: &[String]) -> String {
    let (n, m) = (desired.len(), observed.len());
    if n > 5000 || m > 5000 {
        return "<diff too large; compare hashes>".into();
    }
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if desired[i] == observed[j] { dp[i + 1][j + 1] + 1 }
                else { dp[i + 1][j].max(dp[i][j + 1]) };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if desired[i] == observed[j] { i += 1; j += 1; }
        else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(format!("- {}", redact(&desired[i]))); i += 1;
        } else {
            out.push(format!("+ {}", redact(&observed[j]))); j += 1;
        }
    }
    while i < n { out.push(format!("- {}", redact(&desired[i]))); i += 1; }
    while j < m { out.push(format!("+ {}", redact(&observed[j]))); j += 1; }
    out.join("\n")
}
fn drift_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    let mut row = e.conn.query_row(
        "SELECT id,render_id,status,changeset_id,created_by,created_at FROM config_drift_reports WHERE id=?1",
        params![id], |r| Ok(json!({
            "id":r.get::<_,String>(0)?,"renderId":r.get::<_,String>(1)?,
            "status":r.get::<_,String>(2)?,"changesetId":r.get::<_,Option<String>>(3)?,
            "createdBy":r.get::<_,String>(4)?,"createdAt":r.get::<_,String>(5)?})))
        .map_err(|_| ApiError::validation(format!("drift report not found: {id}")))?;
    let mut st = e.conn.prepare(
        "SELECT device_id,device_name,status,artifact_hash,observed_hash,diff FROM config_drift_items WHERE report_id=?1 ORDER BY device_name,device_id")?;
    let rows = st.query_map(params![id], |r| Ok(json!({
        "deviceId":r.get::<_,String>(0)?,"deviceName":r.get::<_,String>(1)?,
        "status":r.get::<_,String>(2)?,"artifactHash":r.get::<_,String>(3)?,
        "observedHash":r.get::<_,Option<String>>(4)?,"diff":r.get::<_,String>(5)?})))?;
    row["items"] = json!(rows.collect::<Result<Vec<_>, _>>()?);
    Ok(row)
}
fn drift_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "config.drift.create", PERM_WRITE)?;
    reject_unknown(p, &["renderId", "observed"])?;
    let render_id = req(p, "renderId")?;
    let render = render_row(e, &render_id, true)?;
    let observed = p.get("observed").and_then(|v| v.as_object()).cloned()
        .ok_or_else(|| ApiError::validation(
            "observed must be an object mapping deviceId to running config text"))?;
    for (k, v) in &observed {
        if !v.is_string() {
            return Err(ApiError::validation(format!("observed[{k}] must be config text")));
        }
        if v.as_str().map(|t| t.len() > MAX_OUTPUT).unwrap_or(false) {
            return Err(ApiError::validation(format!("observed[{k}] exceeds 1 MiB cap")));
        }
    }
    let mut items = Vec::new();
    let mut overall = "clean";
    for a in render["artifacts"].as_array().cloned().unwrap_or_default() {
        let device_id = a["deviceId"].as_str().unwrap_or_default().to_string();
        let (status, observed_hash, diff) = match observed.get(&device_id).and_then(|v| v.as_str()) {
            None => ("unknown", None, String::new()),
            Some(text) => {
                let desired = normalize(a["content"].as_str().unwrap_or_default());
                let seen = normalize(text);
                let diff = diff_lines(&desired, &seen);
                (if diff.is_empty() { "clean" } else { "drifted" },
                 Some(crate::crypto::sha256_hex(text)), diff)
            }
        };
        if status == "drifted" { overall = "drifted"; }
        else if status == "unknown" && overall == "clean" { overall = "unknown"; }
        items.push(json!({"deviceId": device_id, "deviceName": a["deviceName"],
            "status": status, "artifactHash": a["artifactHash"],
            "observedHash": observed_hash, "diff": diff}));
    }
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO config_drift_reports(id,render_id,status,created_by,created_at) VALUES(?1,?2,?3,?4,?5)",
            params![id, render_id, overall, ctx.username, now_str()])?;
        for it in &items {
            e.conn.execute(
                "INSERT INTO config_drift_items(id,report_id,device_id,device_name,status,artifact_hash,observed_hash,diff) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![uuid::Uuid::new_v4().to_string(), id,
                        it["deviceId"].as_str(), it["deviceName"].as_str(),
                        it["status"].as_str(), it["artifactHash"].as_str(),
                        it["observedHash"].as_str(), it["diff"].as_str()])?;
        }
        emit(e, &ctx, "config.drift.checked", &id, json!({"state": overall}));
        Ok(())
    })?;
    audit(e, &ctx, "config.drift.create", &id);
    drift_row(e, &id)
}
fn drift_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let _ctx = require(e, p, "config.drift.list", PERM_READ)?;
    reject_unknown(p, &["limit", "renderId"])?;
    let mut st = e.conn.prepare(
        "SELECT id FROM config_drift_reports WHERE (?2 IS NULL OR render_id=?2) ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let ids: Vec<String> = st.query_map(params![limit(p)?, s(p, "renderId")], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut items = Vec::new();
    for id in ids { items.push(drift_row(e, &id)?); }
    Ok(json!({"items": items}))
}
fn drift_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let _ctx = require(e, p, "config.drift.get", PERM_READ)?;
    reject_unknown(p, &["id"])?;
    drift_row(e, &req(p, "id")?)
}

/// Remediation proposal: a governed spine changeset (draft)
/// carrying the frozen artifact envelope for the T5 config-push
/// driver (EOS full / IOS degraded-ack / FortiOS refused at run;
/// lab-simulated transport only). Approval binds the envelope.
fn propose(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "config.propose", PERM_WRITE)?;
    reject_unknown(p, &["driftId", "title", "platform", "mode", "acknowledgeDegraded"])?;
    let platform = s(p, "platform").unwrap_or_else(|| "eos".into());
    if !crate::push::PLATFORMS.contains(&platform.as_str()) {
        return Err(ApiError::validation("platform must be eos|ios|fortios"));
    }
    let mode = s(p, "mode").unwrap_or_else(|| "apply".into());
    if !matches!(mode.as_str(), "dryrun" | "apply") {
        return Err(ApiError::validation("mode must be dryrun|apply"));
    }
    let ack = p.get("acknowledgeDegraded").and_then(|v| v.as_bool()).unwrap_or(false);
    let drift_id = req(p, "driftId")?;
    let drift = drift_row(e, &drift_id)?;
    if drift["changesetId"].is_string() {
        return Err(ApiError::conflict("drift report already has a proposal changeset"));
    }
    let render = render_row(e, drift["renderId"].as_str().unwrap_or_default(), true)?;
    let targets: Vec<Value> = drift["items"].as_array().cloned().unwrap_or_default()
        .into_iter().filter(|it| it["status"] != "clean")
        .map(|it| json!({"deviceId": it["deviceId"], "wave": 1, "payload": {
            "configRenderId": render["id"], "artifactHash": it["artifactHash"],
            "platform": platform, "transport": crate::push::TRANSPORT,
            "acknowledgeDegraded": ack,
            "driftStatus": it["status"]}}))
        .collect();
    if targets.is_empty() {
        return Err(ApiError::validation("no drifted/unknown devices to propose remediation for"));
    }
    let title = s(p, "title").unwrap_or_else(|| format!(
        "Config remediation: {} ({} devices)", render["name"].as_str().unwrap_or("render"), targets.len()));
    let cs = crate::spine::dispatch_as(e, "spine.changeset.create", &json!({
        "title": title, "driver": "config-push", "maxFailPercent": 0,
        "templateRef": format!("{} @ {} : {}",
            render["repo"].as_str().unwrap_or_default(),
            render["commit"].as_str().unwrap_or_default(),
            render["path"].as_str().unwrap_or_default()),
        "vars": {"configRenderId": render["id"], "templateHash": render["templateHash"],
                 "driftReportId": drift_id, "mode": mode},
        "targets": targets,
        "idempotencyKey": format!("config-propose-{drift_id}"),
    }), ctx.clone())?;
    let changeset_id = cs["id"].as_str().unwrap_or_default().to_string();
    e.conn.execute(
        "UPDATE config_drift_reports SET changeset_id=?2 WHERE id=?1",
        params![drift_id, changeset_id])?;
    emit(e, &ctx, "config.proposed", &drift_id, json!({"state": "proposed"}));
    audit(e, &ctx, "config.propose", &drift_id);
    Ok(json!({"changesetId": changeset_id, "drift": drift_row(e, &drift_id)?}))
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "config.varSet.list" => var_set_list(e, p),
        "config.varSet.create" => var_set_create(e, p),
        "config.varSet.update" => var_set_update(e, p),
        "config.varSet.delete" => var_set_delete(e, p),
        "config.render.create" => render_create(e, p),
        "config.render.list" => render_list(e, p),
        "config.render.get" => render_get(e, p),
        "config.drift.create" => drift_create(e, p),
        "config.drift.list" => drift_list(e, p),
        "config.drift.get" => drift_get(e, p),
        "config.propose" => propose(e, p),
        _ => Err(ApiError::validation(format!("unknown config method {method}"))),
    }
}
