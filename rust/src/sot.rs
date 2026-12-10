//! #83 T1: canonical lightweight Source of Truth (SoT) core.
//!
//! Canonical rows are the DESIRED state. Observed/external values
//! land in `sot_observed_values` (+ `sot_field_provenance`) and
//! NEVER overwrite desired fields; which source is authoritative
//! per field is explicit provenance config (`authority`), changed
//! only by `sot:admin`. External adapters (NetBox/Nautobot/…),
//! discovery and config rendering are later #83 slices — this is
//! the canonical model they will map onto, nothing more.
//!
//! Permissions: `sot:read` / `sot:write` / `sot:admin`
//! (Admin all, Operator read+write, Read-Only read, Approver read).
//! Custom-field definitions and field-authority config are admin;
//! ordinary entity/tag/observed/snapshot writes are write.

use crate::engine::{now_str, Engine, SessionCtx};
use crate::error::ApiError;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};
use std::net::IpAddr;

/// Token-actor override for the public REST API: the engine is
/// single-threaded, and `dispatch_as` installs the verified token
/// actor (permissions = token scopes ONLY, never the owner's role)
/// for exactly one dispatch. Session RPCs never set it.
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

pub const PERM_READ: &str = "sot:read";
pub const PERM_WRITE: &str = "sot:write";
pub const PERM_ADMIN: &str = "sot:admin";

pub const ENTITY_TYPES: &[&str] =
    &["site", "device", "interface", "prefix", "ip", "vlan", "vrf"];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    OptText,
    Int,
    OptInt,
    Bool,
}
struct Field {
    json: &'static str,
    col: &'static str,
    kind: Kind,
    required: bool,
    default: Option<&'static str>,
}
const fn f(json: &'static str, col: &'static str, kind: Kind, required: bool) -> Field {
    Field { json, col, kind, required, default: None }
}
const fn fd(json: &'static str, col: &'static str, kind: Kind, default: &'static str) -> Field {
    Field { json, col, kind, required: false, default: Some(default) }
}

pub struct Entity {
    pub kind: &'static str,
    pub table: &'static str,
    fields: &'static [Field],
}

const SITE_FIELDS: &[Field] = &[
    f("slug", "slug", Kind::Text, true),
    f("name", "name", Kind::Text, true),
    f("region", "region", Kind::OptText, false),
    f("country", "country", Kind::OptText, false),
    fd("status", "status", Kind::Text, "active"),
    f("description", "description", Kind::OptText, false),
];
const DEVICE_FIELDS: &[Field] = &[
    f("siteId", "site_id", Kind::Text, true),
    f("name", "name", Kind::Text, true),
    f("role", "role", Kind::OptText, false),
    f("vendor", "vendor", Kind::OptText, false),
    f("model", "model", Kind::OptText, false),
    f("serial", "serial", Kind::OptText, false),
    f("managementIp", "management_ip", Kind::OptText, false),
    fd("status", "status", Kind::Text, "active"),
    f("description", "description", Kind::OptText, false),
];
const INTERFACE_FIELDS: &[Field] = &[
    f("deviceId", "device_id", Kind::Text, true),
    f("name", "name", Kind::Text, true),
    f("type", "interface_type", Kind::OptText, false),
    fd("enabled", "enabled", Kind::Bool, "true"),
    f("mtu", "mtu", Kind::OptInt, false),
    f("mac", "mac", Kind::OptText, false),
    f("vlanId", "vlan_id", Kind::OptText, false),
    fd("status", "status", Kind::Text, "active"),
    f("description", "description", Kind::OptText, false),
];
const PREFIX_FIELDS: &[Field] = &[
    f("cidr", "cidr", Kind::Text, true),
    f("vrfId", "vrf_id", Kind::OptText, false),
    f("siteId", "site_id", Kind::OptText, false),
    f("vlanId", "vlan_id", Kind::OptText, false),
    f("role", "role", Kind::OptText, false),
    fd("status", "status", Kind::Text, "active"),
    f("description", "description", Kind::OptText, false),
];
const IP_FIELDS: &[Field] = &[
    f("address", "address", Kind::Text, true),
    f("prefixId", "prefix_id", Kind::OptText, false),
    f("vrfId", "vrf_id", Kind::OptText, false),
    f("interfaceId", "interface_id", Kind::OptText, false),
    f("deviceId", "device_id", Kind::OptText, false),
    f("dnsName", "dns_name", Kind::OptText, false),
    fd("status", "status", Kind::Text, "active"),
    f("description", "description", Kind::OptText, false),
];
const VLAN_FIELDS: &[Field] = &[
    f("siteId", "site_id", Kind::Text, true),
    f("vid", "vid", Kind::Int, true),
    f("name", "name", Kind::Text, true),
    fd("status", "status", Kind::Text, "active"),
    f("description", "description", Kind::OptText, false),
];
const VRF_FIELDS: &[Field] = &[
    f("name", "name", Kind::Text, true),
    f("rd", "rd", Kind::OptText, false),
    fd("status", "status", Kind::Text, "active"),
    f("description", "description", Kind::OptText, false),
];

pub fn entity(kind: &str) -> Option<Entity> {
    Some(match kind {
        "site" => Entity { kind: "site", table: "sot_sites", fields: SITE_FIELDS },
        "device" => Entity { kind: "device", table: "sot_devices", fields: DEVICE_FIELDS },
        "interface" => {
            Entity { kind: "interface", table: "sot_interfaces", fields: INTERFACE_FIELDS }
        }
        "prefix" => Entity { kind: "prefix", table: "sot_prefixes", fields: PREFIX_FIELDS },
        "ip" => Entity { kind: "ip", table: "sot_ip_addresses", fields: IP_FIELDS },
        "vlan" => Entity { kind: "vlan", table: "sot_vlans", fields: VLAN_FIELDS },
        "vrf" => Entity { kind: "vrf", table: "sot_vrfs", fields: VRF_FIELDS },
        _ => return None,
    })
}

fn s(p: &Value, k: &str) -> Option<String> {
    p.get(k).and_then(|v| v.as_str()).map(|x| x.to_string())
}
fn req(p: &Value, k: &str) -> Result<String, ApiError> {
    s(p, k)
        .filter(|x| !x.trim().is_empty())
        .ok_or_else(|| ApiError::validation(format!("{k} required")))
}
fn valid_slug(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && v.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}
fn hash_json(v: &Value) -> String {
    crate::crypto::sha256_hex(&v.to_string())
}

/// Parse + normalize a CIDR (v4/v6): host bits are masked off, the
/// stored form is the canonical network address/prefix-length.
pub fn parse_cidr(v: &str) -> Result<(IpAddr, u8, String), ApiError> {
    let (addr, len) = v
        .split_once('/')
        .ok_or_else(|| ApiError::validation(format!("cidr must be address/prefix-length: {v}")))?;
    let ip: IpAddr = addr
        .trim()
        .parse()
        .map_err(|_| ApiError::validation(format!("invalid cidr address: {v}")))?;
    let len: u8 = len
        .trim()
        .parse()
        .map_err(|_| ApiError::validation(format!("invalid cidr prefix length: {v}")))?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    if len > max {
        return Err(ApiError::validation(format!("cidr prefix length > {max}: {v}")));
    }
    let net = mask_ip(ip, len);
    Ok((net, len, format!("{net}/{len}")))
}
fn mask_ip(ip: IpAddr, len: u8) -> IpAddr {
    match ip {
        IpAddr::V4(a) => {
            let bits = u32::from(a);
            let mask = if len == 0 { 0 } else { u32::MAX << (32 - len) };
            IpAddr::V4((bits & mask).into())
        }
        IpAddr::V6(a) => {
            let bits = u128::from(a);
            let mask = if len == 0 { 0 } else { u128::MAX << (128 - len) };
            IpAddr::V6((bits & mask).into())
        }
    }
}
fn ip_in_cidr(ip: IpAddr, cidr: &str) -> bool {
    match parse_cidr(cidr) {
        Ok((net, len, _)) => net.is_ipv4() == ip.is_ipv4() && mask_ip(ip, len) == net,
        Err(_) => false,
    }
}

fn exists(e: &Engine, table: &str, id: &str) -> Result<bool, ApiError> {
    let n: i64 = e.conn.query_row(
        &format!("SELECT COUNT(*) FROM {table} WHERE id=?1"),
        params![id],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}
fn fk(e: &Engine, table: &str, id: Option<&str>, label: &str) -> Result<(), ApiError> {
    match id {
        Some(id) if !exists(e, table, id)? => {
            Err(ApiError::validation(format!("{label} not found: {id}")))
        }
        _ => Ok(()),
    }
}
fn col_of(e: &Engine, table: &str, col: &str, id: &str) -> Option<String> {
    e.conn
        .query_row(&format!("SELECT {col} FROM {table} WHERE id=?1"), params![id], |r| {
            r.get::<_, Option<String>>(0)
        })
        .optional()
        .ok()
        .flatten()
        .flatten()
}

/// Domain validation over the merged (create input / update merge)
/// field map. Referential integrity + format rules live here; the
/// DB UNIQUE/FK constraints are the backstop, mapped to CONFLICT.
fn validate(e: &Engine, ent: &Entity, m: &Map<String, Value>) -> Result<Map<String, Value>, ApiError> {
    let mut out = m.clone();
    fn get(out: &Map<String, Value>, k: &str) -> Option<String> {
        out.get(k).and_then(|v| v.as_str()).map(|x| x.to_string())
    }
    // Draft is a first-class status (discovery/migration land as
    // draft until reviewed); unknown statuses are refused.
    if let Some(status) = get(&out, "status") {
        if !["draft", "active", "maintenance", "deprecated", "retired"].contains(&status.as_str()) {
            return Err(ApiError::validation(
                "status must be draft|active|maintenance|deprecated|retired",
            ));
        }
    }
    match ent.kind {
        "site" => {
            if !valid_slug(&get(&out, "slug").unwrap_or_default()) {
                return Err(ApiError::validation("slug must be lowercase slug (a-z0-9-_)"));
            }
        }
        "device" => {
            fk(e, "sot_sites", get(&out, "siteId").as_deref(), "site")?;
            if let Some(ip) = get(&out, "managementIp") {
                let parsed: IpAddr = ip
                    .parse()
                    .map_err(|_| ApiError::validation("managementIp must be a valid IP"))?;
                out.insert("managementIp".into(), json!(parsed.to_string()));
            }
        }
        "interface" => {
            fk(e, "sot_devices", get(&out, "deviceId").as_deref(), "device")?;
            fk(e, "sot_vlans", get(&out, "vlanId").as_deref(), "vlan")?;
            if let Some(mtu) = out.get("mtu").and_then(|v| v.as_i64()) {
                if !(68..=65535).contains(&mtu) {
                    return Err(ApiError::validation("mtu must be 68..=65535"));
                }
            }
            if let Some(mac) = get(&out, "mac") {
                let parts: Vec<&str> = mac.split([':', '-']).collect();
                if parts.len() != 6
                    || parts.iter().any(|p| p.len() != 2 || !p.chars().all(|c| c.is_ascii_hexdigit()))
                {
                    return Err(ApiError::validation("mac must be six hex octets"));
                }
                out.insert("mac".into(), json!(mac.to_lowercase().replace('-', ":")));
            }
            if let (Some(dev), Some(vlan)) = (get(&out, "deviceId"), get(&out, "vlanId")) {
                let dev_site = col_of(e, "sot_devices", "site_id", &dev);
                let vlan_site = col_of(e, "sot_vlans", "site_id", &vlan);
                if dev_site.is_some() && vlan_site.is_some() && dev_site != vlan_site {
                    return Err(ApiError::validation(
                        "interface vlan belongs to a different site than its device",
                    ));
                }
            }
        }
        "prefix" => {
            let (_, _, normalized) = parse_cidr(&get(&out, "cidr").unwrap_or_default())?;
            out.insert("cidr".into(), json!(normalized));
            fk(e, "sot_vrfs", get(&out, "vrfId").as_deref(), "vrf")?;
            fk(e, "sot_sites", get(&out, "siteId").as_deref(), "site")?;
            fk(e, "sot_vlans", get(&out, "vlanId").as_deref(), "vlan")?;
            if let (Some(site), Some(vlan)) = (get(&out, "siteId"), get(&out, "vlanId")) {
                if col_of(e, "sot_vlans", "site_id", &vlan).as_deref() != Some(site.as_str()) {
                    return Err(ApiError::validation("prefix vlan belongs to a different site"));
                }
            }
        }
        "ip" => {
            let addr: IpAddr = get(&out, "address")
                .unwrap_or_default()
                .parse()
                .map_err(|_| ApiError::validation("address must be a valid IPv4/IPv6 address"))?;
            out.insert("address".into(), json!(addr.to_string()));
            fk(e, "sot_prefixes", get(&out, "prefixId").as_deref(), "prefix")?;
            fk(e, "sot_vrfs", get(&out, "vrfId").as_deref(), "vrf")?;
            fk(e, "sot_interfaces", get(&out, "interfaceId").as_deref(), "interface")?;
            fk(e, "sot_devices", get(&out, "deviceId").as_deref(), "device")?;
            if let Some(pid) = get(&out, "prefixId") {
                if let Some(cidr) = col_of(e, "sot_prefixes", "cidr", &pid) {
                    if !ip_in_cidr(addr, &cidr) {
                        return Err(ApiError::validation(format!(
                            "address {addr} is not inside prefix {cidr}"
                        )));
                    }
                }
            }
            // VRF namespace: an IP inherits its prefix's VRF; an
            // explicit vrfId must agree, and is filled from the
            // prefix when omitted so uniqueness is per-VRF.
            if let Some(pid) = get(&out, "prefixId") {
                let prefix_vrf = col_of(e, "sot_prefixes", "vrf_id", &pid);
                match (get(&out, "vrfId"), &prefix_vrf) {
                    (Some(v), Some(pv)) if &v != pv => {
                        return Err(ApiError::validation(
                            "vrfId disagrees with the prefix's VRF",
                        ))
                    }
                    (None, Some(pv)) => {
                        out.insert("vrfId".into(), json!(pv));
                    }
                    _ => {}
                }
            }
            if let (Some(iface), Some(dev)) = (get(&out, "interfaceId"), get(&out, "deviceId")) {
                if col_of(e, "sot_interfaces", "device_id", &iface).as_deref()
                    != Some(dev.as_str())
                {
                    return Err(ApiError::validation(
                        "interface belongs to a different device than deviceId",
                    ));
                }
            }
        }
        "vlan" => {
            fk(e, "sot_sites", get(&out, "siteId").as_deref(), "site")?;
            let vid = out.get("vid").and_then(|v| v.as_i64()).unwrap_or(0);
            if !(1..=4094).contains(&vid) {
                return Err(ApiError::validation("vid must be 1..=4094"));
            }
        }
        _ => {}
    }
    Ok(out)
}

/// Coerce/check one input value against its field kind. `None`
/// (absent) and explicit null both mean "no value" for optional
/// fields; required fields refuse both.
fn coerce(field: &Field, v: Option<&Value>) -> Result<Value, ApiError> {
    let v = match v {
        None | Some(Value::Null) => {
            if let Some(d) = field.default {
                return Ok(match field.kind {
                    Kind::Bool => json!(d == "true"),
                    _ => json!(d),
                });
            }
            if field.required {
                return Err(ApiError::validation(format!("{} required", field.json)));
            }
            return Ok(Value::Null);
        }
        Some(v) => v,
    };
    match field.kind {
        Kind::Text | Kind::OptText => {
            let t = v
                .as_str()
                .ok_or_else(|| ApiError::validation(format!("{} must be a string", field.json)))?;
            if field.required && t.trim().is_empty() {
                return Err(ApiError::validation(format!("{} required", field.json)));
            }
            if t.len() > 512 {
                return Err(ApiError::validation(format!("{} too long (max 512)", field.json)));
            }
            Ok(json!(t))
        }
        Kind::Int | Kind::OptInt => v
            .as_i64()
            .map(|n| json!(n))
            .ok_or_else(|| ApiError::validation(format!("{} must be an integer", field.json))),
        Kind::Bool => v
            .as_bool()
            .map(|b| json!(b))
            .ok_or_else(|| ApiError::validation(format!("{} must be a boolean", field.json))),
    }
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

fn row_to_json(ent: &Entity, row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let mut o = Map::new();
    o.insert("id".into(), json!(row.get::<_, String>(0)?));
    o.insert("entityType".into(), json!(ent.kind));
    for (i, field) in ent.fields.iter().enumerate() {
        let idx = i + 1;
        let v = match field.kind {
            Kind::Int | Kind::OptInt => row.get::<_, Option<i64>>(idx)?.map(|n| json!(n)),
            Kind::Bool => row.get::<_, Option<i64>>(idx)?.map(|n| json!(n != 0)),
            _ => row.get::<_, Option<String>>(idx)?.map(|t| json!(t)),
        };
        o.insert(field.json.into(), v.unwrap_or(Value::Null));
    }
    let base = ent.fields.len() + 1;
    o.insert("version".into(), json!(row.get::<_, i64>(base)?));
    o.insert("createdAt".into(), json!(row.get::<_, String>(base + 1)?));
    o.insert("createdBy".into(), json!(row.get::<_, String>(base + 2)?));
    o.insert("updatedAt".into(), json!(row.get::<_, String>(base + 3)?));
    o.insert("updatedBy".into(), json!(row.get::<_, String>(base + 4)?));
    Ok(Value::Object(o))
}
fn cols(ent: &Entity) -> String {
    let mut c = vec!["id".to_string()];
    c.extend(ent.fields.iter().map(|f| f.col.to_string()));
    c.extend(["version", "created_at", "created_by", "updated_at", "updated_by"].map(String::from));
    c.join(",")
}
fn get_row(e: &Engine, ent: &Entity, id: &str) -> Result<Value, ApiError> {
    e.conn
        .query_row(
            &format!("SELECT {} FROM {} WHERE id=?1", cols(ent), ent.table),
            params![id],
            |r| row_to_json(ent, r),
        )
        .map_err(|_| ApiError::validation(format!("{} not found: {id}", ent.kind)))
}
fn tags_of(e: &Engine, kind: &str, id: &str) -> Value {
    let mut out = Vec::new();
    if let Ok(mut st) = e.conn.prepare(
        "SELECT t.id,t.slug,t.name FROM sot_tag_links l JOIN sot_tags t ON t.id=l.tag_id \
         WHERE l.entity_type=?1 AND l.entity_id=?2 ORDER BY t.slug",
    ) {
        if let Ok(rows) = st.query_map(params![kind, id], |r| {
            Ok(json!({"id":r.get::<_,String>(0)?,"slug":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?}))
        }) {
            out = rows.flatten().collect();
        }
    }
    json!(out)
}
fn custom_values_of(e: &Engine, kind: &str, id: &str) -> Value {
    let mut o = Map::new();
    if let Ok(mut st) = e.conn.prepare(
        "SELECT d.key,v.value_json FROM sot_custom_values v \
         JOIN sot_custom_field_defs d ON d.id=v.definition_id \
         WHERE v.entity_type=?1 AND v.entity_id=?2 ORDER BY d.key",
    ) {
        if let Ok(rows) = st.query_map(params![kind, id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            for (k, v) in rows.flatten() {
                o.insert(k, serde_json::from_str(&v).unwrap_or(Value::Null));
            }
        }
    }
    Value::Object(o)
}
fn decorate(e: &Engine, ent: &Entity, mut v: Value) -> Value {
    let id = v["id"].as_str().unwrap_or_default().to_string();
    v["tags"] = tags_of(e, ent.kind, &id);
    v["customFields"] = custom_values_of(e, ent.kind, &id);
    v
}

fn emit(e: &Engine, ctx: &SessionCtx, event: &str, kind: &str, id: &str, extra: Value) {
    let mut payload = json!({"entityKind": kind});
    if let (Some(o), Some(x)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, v) in x {
            o.insert(k.clone(), v.clone());
        }
    }
    let _ = crate::events::emit_aaa(e, event, &format!("sot_{kind}"), id, ctx, payload);
}

fn upsert_provenance(
    e: &Engine,
    kind: &str,
    id: &str,
    field: &str,
    source: &str,
    source_system: &str,
    external_id: Option<&str>,
    authority: Option<&str>,
    value: &Value,
    actor: &str,
) -> Result<(), ApiError> {
    // Authority is config: an existing row keeps its authority
    // unless an admin explicitly sets one (authority=Some).
    e.conn.execute(
        "INSERT INTO sot_field_provenance(id,entity_type,entity_id,field,source,source_system,external_id,authority,last_seen_hash,updated_at,updated_by) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) \
         ON CONFLICT(entity_type,entity_id,field,source,source_system) DO UPDATE SET \
           external_id=COALESCE(excluded.external_id, sot_field_provenance.external_id), \
           authority=CASE WHEN ?12 THEN excluded.authority ELSE sot_field_provenance.authority END, \
           last_seen_hash=excluded.last_seen_hash, updated_at=excluded.updated_at, updated_by=excluded.updated_by",
        params![
            uuid::Uuid::new_v4().to_string(), kind, id, field, source, source_system,
            external_id, authority.unwrap_or("desired"), hash_json(value), now_str(), actor,
            authority.is_some() as i64
        ],
    )?;
    Ok(())
}

fn map_db_err(err: rusqlite::Error, what: &str) -> ApiError {
    let msg = err.to_string();
    if msg.contains("UNIQUE constraint") {
        ApiError::conflict(format!("{what} already exists (uniqueness)"))
    } else if msg.contains("FOREIGN KEY constraint") {
        ApiError::conflict(format!("{what} is referenced by other SoT records"))
    } else {
        ApiError::from(err)
    }
}

fn create(e: &Engine, ent: &Entity, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, &format!("sot.{}.create", ent.kind), PERM_WRITE)?;
    let mut allowed: Vec<&str> = ent.fields.iter().map(|f| f.json).collect();
    allowed.push("customFields");
    reject_unknown(p, &allowed)?;
    crate::secret_scan::scan_json(p, "sot.create")?;
    let mut m = Map::new();
    for field in ent.fields {
        m.insert(field.json.into(), coerce(field, p.get(field.json))?);
    }
    let m = validate(e, ent, &m)?;
    let custom = p.get("customFields").cloned().unwrap_or(json!({}));
    let custom = check_custom_fields(e, ent.kind, &custom, true)?;
    let id = uuid::Uuid::new_v4().to_string();
    let t = now_str();
    crate::itsm::in_tx(e, |e| {
        let col_names: Vec<&str> = ent.fields.iter().map(|f| f.col).collect();
        let placeholders: Vec<String> = (0..ent.fields.len()).map(|i| format!("?{}", i + 2)).collect();
        let sql = format!(
            "INSERT INTO {}(id,{},version,created_at,created_by,updated_at,updated_by) \
             VALUES(?1,{},1,?{},?{},?{},?{})",
            ent.table,
            col_names.join(","),
            placeholders.join(","),
            ent.fields.len() + 2,
            ent.fields.len() + 3,
            ent.fields.len() + 4,
            ent.fields.len() + 5
        );
        let mut args: Vec<rusqlite::types::Value> = vec![id.clone().into()];
        for field in ent.fields {
            args.push(json_to_sql(&m[field.json]));
        }
        args.extend([t.clone().into(), ctx.username.clone().into(), t.clone().into(), ctx.username.clone().into()]);
        e.conn
            .execute(&sql, rusqlite::params_from_iter(args.iter()))
            .map_err(|err| map_db_err(err, ent.kind))?;
        for field in ent.fields {
            if !m[field.json].is_null() {
                upsert_provenance(e, ent.kind, &id, field.json, "desired", "molecule", None, None, &m[field.json], &ctx.username)?;
            }
        }
        apply_custom_fields(e, ent.kind, &id, &custom, &ctx.username)?;
        emit(e, &ctx, "sot.entity.created", ent.kind, &id, json!({}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, &format!("sot.{}.create", ent.kind), &id, "success", "");
    Ok(decorate(e, ent, get_row(e, ent, &id)?))
}

fn json_to_sql(v: &Value) -> rusqlite::types::Value {
    match v {
        Value::Null => rusqlite::types::Value::Null,
        Value::Bool(b) => (*b as i64).into(),
        Value::Number(n) => n.as_i64().map(Into::into).unwrap_or_else(|| n.as_f64().unwrap_or(0.0).into()),
        Value::String(t) => t.clone().into(),
        other => other.to_string().into(),
    }
}

fn update(e: &Engine, ent: &Entity, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, &format!("sot.{}.update", ent.kind), PERM_WRITE)?;
    let mut allowed: Vec<&str> = ent.fields.iter().map(|f| f.json).collect();
    allowed.extend(["id", "version", "expectedVersion", "customFields"]);
    reject_unknown(p, &allowed)?;
    crate::secret_scan::scan_json(p, "sot.update")?;
    let id = req(p, "id")?;
    let expected = p
        .get("expectedVersion")
        .or_else(|| p.get("version"))
        .and_then(|v| v.as_i64())
        .ok_or_else(|| ApiError::validation("expectedVersion required (optimistic concurrency)"))?;
    let cur = get_row(e, ent, &id)?;
    if cur["version"].as_i64() != Some(expected) {
        return Err(ApiError::conflict(format!(
            "VERSION_CONFLICT: {} is at version {}, you sent {expected}; re-read",
            ent.kind, cur["version"]
        )));
    }
    let mut m = Map::new();
    for field in ent.fields {
        let v = if p.get(field.json).is_some() {
            coerce(field, p.get(field.json))?
        } else {
            cur[field.json].clone()
        };
        m.insert(field.json.into(), v);
    }
    let m = validate(e, ent, &m)?;
    let custom = match p.get("customFields") {
        Some(c) => Some(check_custom_fields(e, ent.kind, c, false)?),
        None => None,
    };
    crate::itsm::in_tx(e, |e| {
        let sets: Vec<String> = ent
            .fields
            .iter()
            .enumerate()
            .map(|(i, f)| format!("{}=?{}", f.col, i + 2))
            .collect();
        let n = ent.fields.len();
        let sql = format!(
            "UPDATE {} SET {},version=version+1,updated_at=?{},updated_by=?{} WHERE id=?1 AND version=?{}",
            ent.table,
            sets.join(","),
            n + 2,
            n + 3,
            n + 4
        );
        let mut args: Vec<rusqlite::types::Value> = vec![id.clone().into()];
        for field in ent.fields {
            args.push(json_to_sql(&m[field.json]));
        }
        args.extend([now_str().into(), ctx.username.clone().into(), expected.into()]);
        let changed = e
            .conn
            .execute(&sql, rusqlite::params_from_iter(args.iter()))
            .map_err(|err| map_db_err(err, ent.kind))?;
        if changed == 0 {
            return Err(ApiError::conflict("VERSION_CONFLICT: stale version; re-read"));
        }
        for field in ent.fields {
            if m[field.json] != cur[field.json] && !m[field.json].is_null() {
                upsert_provenance(e, ent.kind, &id, field.json, "desired", "molecule", None, None, &m[field.json], &ctx.username)?;
            }
        }
        if let Some(custom) = &custom {
            apply_custom_fields(e, ent.kind, &id, custom, &ctx.username)?;
        }
        emit(e, &ctx, "sot.entity.updated", ent.kind, &id, json!({"version": expected + 1}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, &format!("sot.{}.update", ent.kind), &id, "success", "");
    Ok(decorate(e, ent, get_row(e, ent, &id)?))
}

fn dependents(e: &Engine, ent: &Entity, id: &str) -> Result<i64, ApiError> {
    let checks: &[(&str, &str)] = match ent.kind {
        "site" => &[("sot_devices", "site_id"), ("sot_vlans", "site_id"), ("sot_prefixes", "site_id")],
        "device" => &[("sot_interfaces", "device_id"), ("sot_ip_addresses", "device_id")],
        "interface" => &[("sot_ip_addresses", "interface_id")],
        "prefix" => &[("sot_ip_addresses", "prefix_id")],
        "vlan" => &[("sot_interfaces", "vlan_id"), ("sot_prefixes", "vlan_id")],
        "vrf" => &[("sot_prefixes", "vrf_id"), ("sot_ip_addresses", "vrf_id")],
        _ => &[],
    };
    let mut total = 0;
    for (table, col) in checks {
        let n: i64 = e.conn.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE {col}=?1"),
            params![id],
            |r| r.get(0),
        )?;
        total += n;
    }
    Ok(total)
}

fn delete(e: &Engine, ent: &Entity, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, &format!("sot.{}.delete", ent.kind), PERM_WRITE)?;
    reject_unknown(p, &["id"])?;
    let id = req(p, "id")?;
    get_row(e, ent, &id)?;
    crate::itsm::in_tx(e, |e| {
        if dependents(e, ent, &id)? > 0 {
            return Err(ApiError::conflict(format!(
                "{} is still referenced by other SoT records; remove dependents first",
                ent.kind
            )));
        }
        for table in ["sot_tag_links", "sot_custom_values", "sot_field_provenance", "sot_observed_values"] {
            e.conn.execute(
                &format!("DELETE FROM {table} WHERE entity_type=?1 AND entity_id=?2"),
                params![ent.kind, id],
            )?;
        }
        e.conn
            .execute(&format!("DELETE FROM {} WHERE id=?1", ent.table), params![id])
            .map_err(|err| map_db_err(err, ent.kind))?;
        emit(e, &ctx, "sot.entity.deleted", ent.kind, &id, json!({"deleted": true}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, &format!("sot.{}.delete", ent.kind), &id, "success", "");
    Ok(json!({"deleted": true, "id": id}))
}

fn list(e: &Engine, ent: &Entity, p: &Value) -> Result<Value, ApiError> {
    require(e, p, &format!("sot.{}.list", ent.kind), PERM_READ)?;
    let mut allowed: Vec<&str> = ent.fields.iter().map(|f| f.json).collect();
    allowed.extend(["limit", "cursor"]);
    reject_unknown(p, &allowed)?;
    let limit = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return Err(ApiError::validation("limit must be 1..=200"));
    }
    let cursor = s(p, "cursor").unwrap_or_default();
    let mut sql = format!("SELECT {} FROM {} WHERE id>?1", cols(ent), ent.table);
    let mut args: Vec<rusqlite::types::Value> = vec![cursor.into()];
    for field in ent.fields {
        if let Some(v) = p.get(field.json) {
            args.push(json_to_sql(v));
            sql += &format!(" AND {}=?{}", field.col, args.len());
        }
    }
    sql += &format!(" ORDER BY id LIMIT {}", limit + 1);
    let mut st = e.conn.prepare(&sql)?;
    let rows = st.query_map(rusqlite::params_from_iter(args.iter()), |r| row_to_json(ent, r))?;
    let items: Vec<Value> = rows.collect::<Result<_, _>>()?;
    let next = if items.len() as i64 > limit {
        items[limit as usize - 1]["id"].as_str().map(|x| x.to_string())
    } else {
        None
    };
    let items: Vec<Value> = items
        .into_iter()
        .take(limit as usize)
        .map(|v| decorate(e, ent, v))
        .collect();
    Ok(json!({"items": items, "nextCursor": next}))
}

fn get_one(e: &Engine, ent: &Entity, p: &Value) -> Result<Value, ApiError> {
    require(e, p, &format!("sot.{}.get", ent.kind), PERM_READ)?;
    reject_unknown(p, &["id"])?;
    Ok(decorate(e, ent, get_row(e, ent, &req(p, "id")?)?))
}

// ---------------------------------------------------------------------------
// Custom fields (#32 typed, applies to SoT entity types)
// ---------------------------------------------------------------------------

const FIELD_TYPES: &[&str] = &["text", "number", "boolean", "select", "date", "ip"];

fn def_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?, "key": r.get::<_, String>(1)?,
        "label": r.get::<_, String>(2)?, "fieldType": r.get::<_, String>(3)?,
        "appliesTo": r.get::<_, String>(4)?, "required": r.get::<_, i64>(5)? != 0,
        "choices": serde_json::from_str::<Value>(&r.get::<_, String>(6)?).unwrap_or(json!([])),
        "validation": serde_json::from_str::<Value>(&r.get::<_, String>(7)?).unwrap_or(json!({})),
        "defaultValue": r.get::<_, Option<String>>(8)?.and_then(|t| serde_json::from_str::<Value>(&t).ok()),
        "description": r.get::<_, Option<String>>(9)?,
        "version": r.get::<_, i64>(10)?,
        "createdAt": r.get::<_, String>(11)?, "createdBy": r.get::<_, String>(12)?,
        "updatedAt": r.get::<_, String>(13)?, "updatedBy": r.get::<_, String>(14)?,
    }))
}
const DEF_COLS: &str = "id,key,label,field_type,applies_to,required,choices_json,validation_json,default_json,description,version,created_at,created_by,updated_at,updated_by";

fn get_def(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn
        .query_row(&format!("SELECT {DEF_COLS} FROM sot_custom_field_defs WHERE id=?1"), params![id], def_row)
        .map_err(|_| ApiError::validation(format!("custom field definition not found: {id}")))
}
fn defs_for(e: &Engine, applies_to: &str) -> Result<Vec<Value>, ApiError> {
    let mut st = e.conn.prepare(&format!(
        "SELECT {DEF_COLS} FROM sot_custom_field_defs WHERE applies_to=?1 ORDER BY key"
    ))?;
    let rows = st.query_map(params![applies_to], def_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Typed validation of one custom-field value against its definition.
pub fn validate_custom_value(def: &Value, value: &Value) -> Result<Value, ApiError> {
    let key = def["key"].as_str().unwrap_or("?");
    let ty = def["fieldType"].as_str().unwrap_or("");
    let validation = &def["validation"];
    let err = |m: String| ApiError::validation(format!("custom field {key}: {m}"));
    if value.is_null() {
        if def["required"].as_bool() == Some(true) {
            return Err(err("required, null refused".into()));
        }
        return Ok(Value::Null);
    }
    match ty {
        "text" => {
            let t = value.as_str().ok_or_else(|| err("must be text".into()))?;
            if let Some(min) = validation.get("minLength").and_then(|v| v.as_u64()) {
                if (t.chars().count() as u64) < min {
                    return Err(err(format!("shorter than minLength {min}")));
                }
            }
            if let Some(max) = validation.get("maxLength").and_then(|v| v.as_u64()) {
                if (t.chars().count() as u64) > max {
                    return Err(err(format!("longer than maxLength {max}")));
                }
            }
            if let Some(pattern) = validation.get("pattern").and_then(|v| v.as_str()) {
                let re = regex::Regex::new(pattern).map_err(|_| err("invalid pattern in definition".into()))?;
                if !re.is_match(t) {
                    return Err(err("does not match pattern".into()));
                }
            }
            Ok(json!(t))
        }
        "number" => {
            let n = value.as_f64().ok_or_else(|| err("must be a number".into()))?;
            if let Some(min) = validation.get("min").and_then(|v| v.as_f64()) {
                if n < min {
                    return Err(err(format!("below min {min}")));
                }
            }
            if let Some(max) = validation.get("max").and_then(|v| v.as_f64()) {
                if n > max {
                    return Err(err(format!("above max {max}")));
                }
            }
            Ok(value.clone())
        }
        "boolean" => value
            .as_bool()
            .map(|b| json!(b))
            .ok_or_else(|| err("must be boolean".into())),
        "select" => {
            let t = value.as_str().ok_or_else(|| err("must be a string choice".into()))?;
            let choices = def["choices"].as_array().cloned().unwrap_or_default();
            if !choices.iter().any(|c| c.as_str() == Some(t)) {
                return Err(err(format!("must be one of {choices:?}")));
            }
            Ok(json!(t))
        }
        "date" => {
            let t = value.as_str().ok_or_else(|| err("must be a date string".into()))?;
            chrono::NaiveDate::parse_from_str(t, "%Y-%m-%d")
                .map_err(|_| err("must be a valid YYYY-MM-DD date".into()))?;
            Ok(json!(t))
        }
        "ip" => {
            let t = value.as_str().ok_or_else(|| err("must be an IP string".into()))?;
            let parsed: IpAddr = t.parse().map_err(|_| err("must be a valid IPv4/IPv6 address".into()))?;
            Ok(json!(parsed.to_string()))
        }
        _ => Err(err(format!("unknown fieldType {ty}"))),
    }
}

/// Validate a `customFields` object for an entity type; returns
/// (definition, normalized value) pairs. On create, required
/// definitions must be present (or carry a default).
fn check_custom_fields(
    e: &Engine,
    kind: &str,
    input: &Value,
    is_create: bool,
) -> Result<Vec<(Value, Value)>, ApiError> {
    let obj = input
        .as_object()
        .ok_or_else(|| ApiError::validation("customFields must be an object"))?;
    let defs = defs_for(e, kind)?;
    let mut out = Vec::new();
    for (k, v) in obj {
        let def = defs
            .iter()
            .find(|d| d["key"].as_str() == Some(k.as_str()))
            .ok_or_else(|| ApiError::validation(format!("unknown custom field for {kind}: {k}")))?;
        out.push((def.clone(), validate_custom_value(def, v)?));
    }
    if is_create {
        for def in &defs {
            if def["required"].as_bool() == Some(true)
                && !obj.contains_key(def["key"].as_str().unwrap_or(""))
            {
                match &def["defaultValue"] {
                    Value::Null => {
                        return Err(ApiError::validation(format!(
                            "custom field {} is required for {kind}",
                            def["key"]
                        )))
                    }
                    d => out.push((def.clone(), validate_custom_value(def, d)?)),
                }
            }
        }
    }
    Ok(out)
}

fn apply_custom_fields(
    e: &Engine,
    kind: &str,
    id: &str,
    values: &[(Value, Value)],
    actor: &str,
) -> Result<(), ApiError> {
    for (def, value) in values {
        let key = def["key"].as_str().unwrap_or("");
        if value.is_null() {
            e.conn.execute(
                "DELETE FROM sot_custom_values WHERE definition_id=?1 AND entity_type=?2 AND entity_id=?3",
                params![def["id"].as_str(), kind, id],
            )?;
        } else {
            e.conn.execute(
                "INSERT INTO sot_custom_values(definition_id,entity_type,entity_id,value_json,updated_at,updated_by) \
                 VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(definition_id,entity_type,entity_id) \
                 DO UPDATE SET value_json=excluded.value_json,updated_at=excluded.updated_at,updated_by=excluded.updated_by",
                params![def["id"].as_str(), kind, id, value.to_string(), now_str(), actor],
            )?;
            upsert_provenance(e, kind, id, key, "desired", "molecule", None, None, value, actor)?;
        }
    }
    Ok(())
}

fn def_input(e: &Engine, p: &Value, cur: Option<&Value>) -> Result<Value, ApiError> {
    reject_unknown(
        p,
        &["id", "version", "expectedVersion", "key", "label", "fieldType", "appliesTo", "required", "choices", "validation", "defaultValue", "description"],
    )?;
    let pick = |k: &str| p.get(k).cloned().or_else(|| cur.map(|c| c[k].clone()));
    let key = pick("key").and_then(|v| v.as_str().map(|x| x.to_string())).unwrap_or_default();
    if !valid_slug(&key) {
        return Err(ApiError::validation("key must be lowercase slug (a-z0-9-_)"));
    }
    let label = pick("label").and_then(|v| v.as_str().map(|x| x.to_string())).unwrap_or_default();
    if label.trim().is_empty() {
        return Err(ApiError::validation("label required"));
    }
    let field_type = pick("fieldType").and_then(|v| v.as_str().map(|x| x.to_string())).unwrap_or_default();
    if !FIELD_TYPES.contains(&field_type.as_str()) {
        return Err(ApiError::validation(format!("fieldType must be one of {FIELD_TYPES:?}")));
    }
    let applies_to = pick("appliesTo").and_then(|v| v.as_str().map(|x| x.to_string())).unwrap_or_default();
    if entity(&applies_to).is_none() {
        return Err(ApiError::validation(format!("appliesTo must be one of {ENTITY_TYPES:?}")));
    }
    let choices = pick("choices").unwrap_or(json!([]));
    if field_type == "select" {
        let arr = choices.as_array().filter(|a| !a.is_empty() && a.iter().all(|c| c.is_string()));
        if arr.is_none() {
            return Err(ApiError::validation("select fieldType requires non-empty string choices"));
        }
    } else if !choices.as_array().map(|a| a.is_empty()).unwrap_or(false) {
        return Err(ApiError::validation("choices only allowed for select fieldType"));
    }
    let validation = pick("validation").unwrap_or(json!({}));
    if !validation.is_object() {
        return Err(ApiError::validation("validation must be an object"));
    }
    if let Some(pattern) = validation.get("pattern").and_then(|v| v.as_str()) {
        regex::Regex::new(pattern)
            .map_err(|_| ApiError::validation("validation.pattern is not a valid regex"))?;
    }
    let _ = e;
    let mut def = json!({
        "key": key, "label": label, "fieldType": field_type, "appliesTo": applies_to,
        "required": pick("required").and_then(|v| v.as_bool()).unwrap_or(false),
        "choices": choices, "validation": validation,
        "defaultValue": pick("defaultValue").unwrap_or(Value::Null),
        "description": pick("description").unwrap_or(Value::Null),
    });
    if !def["defaultValue"].is_null() {
        let normalized = validate_custom_value(&def, &def["defaultValue"].clone())?;
        def["defaultValue"] = normalized;
    }
    Ok(def)
}

fn custom_field_dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "sot.customField.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["appliesTo"])?;
            let items = match s(p, "appliesTo") {
                Some(a) => defs_for(e, &a)?,
                None => {
                    let mut st = e.conn.prepare(&format!(
                        "SELECT {DEF_COLS} FROM sot_custom_field_defs ORDER BY applies_to,key"
                    ))?;
                    let rows = st.query_map([], def_row)?;
                    rows.collect::<Result<Vec<_>, _>>()?
                }
            };
            Ok(json!({"items": items}))
        }
        "sot.customField.get" => {
            require(e, p, method, PERM_READ)?;
            get_def(e, &req(p, "id")?)
        }
        "sot.customField.create" => {
            let ctx = require(e, p, method, PERM_ADMIN)?;
            let def = def_input(e, p, None)?;
            let id = uuid::Uuid::new_v4().to_string();
            let t = now_str();
            e.conn
                .execute(
                    "INSERT INTO sot_custom_field_defs(id,key,label,field_type,applies_to,required,choices_json,validation_json,default_json,description,version,created_at,created_by,updated_at,updated_by) \
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,1,?11,?12,?11,?12)",
                    params![
                        id, def["key"].as_str(), def["label"].as_str(), def["fieldType"].as_str(),
                        def["appliesTo"].as_str(), def["required"].as_bool().unwrap_or(false) as i64,
                        def["choices"].to_string(), def["validation"].to_string(),
                        if def["defaultValue"].is_null() { None } else { Some(def["defaultValue"].to_string()) },
                        def["description"].as_str(), t, ctx.username
                    ],
                )
                .map_err(|err| map_db_err(err, "custom field definition"))?;
            emit(e, &ctx, "sot.custom_field.defined", def["appliesTo"].as_str().unwrap_or(""), &id, json!({"field": def["key"]}));
            let _ = e.audit(&ctx.username, method, &id, "success", "");
            get_def(e, &id)
        }
        "sot.customField.update" => {
            let ctx = require(e, p, method, PERM_ADMIN)?;
            let id = req(p, "id")?;
            let cur = get_def(e, &id)?;
            let expected = p
                .get("expectedVersion")
                .or_else(|| p.get("version"))
                .and_then(|v| v.as_i64())
                .ok_or_else(|| ApiError::validation("expectedVersion required"))?;
            if cur["version"].as_i64() != Some(expected) {
                return Err(ApiError::conflict("VERSION_CONFLICT: stale version; re-read"));
            }
            let def = def_input(e, p, Some(&cur))?;
            // Changing type/appliesTo under existing values would
            // silently reinterpret them — refuse while values exist.
            if def["fieldType"] != cur["fieldType"] || def["appliesTo"] != cur["appliesTo"] {
                let n: i64 = e.conn.query_row(
                    "SELECT COUNT(*) FROM sot_custom_values WHERE definition_id=?1",
                    params![id],
                    |r| r.get(0),
                )?;
                if n > 0 {
                    return Err(ApiError::conflict(
                        "fieldType/appliesTo cannot change while values exist",
                    ));
                }
            }
            let changed = e
                .conn
                .execute(
                    "UPDATE sot_custom_field_defs SET key=?2,label=?3,field_type=?4,applies_to=?5,required=?6,choices_json=?7,validation_json=?8,default_json=?9,description=?10,version=version+1,updated_at=?11,updated_by=?12 WHERE id=?1 AND version=?13",
                    params![
                        id, def["key"].as_str(), def["label"].as_str(), def["fieldType"].as_str(),
                        def["appliesTo"].as_str(), def["required"].as_bool().unwrap_or(false) as i64,
                        def["choices"].to_string(), def["validation"].to_string(),
                        if def["defaultValue"].is_null() { None } else { Some(def["defaultValue"].to_string()) },
                        def["description"].as_str(), now_str(), ctx.username, expected
                    ],
                )
                .map_err(|err| map_db_err(err, "custom field definition"))?;
            if changed == 0 {
                return Err(ApiError::conflict("VERSION_CONFLICT: stale version; re-read"));
            }
            let _ = e.audit(&ctx.username, method, &id, "success", "");
            get_def(e, &id)
        }
        "sot.customField.delete" => {
            let ctx = require(e, p, method, PERM_ADMIN)?;
            let id = req(p, "id")?;
            get_def(e, &id)?;
            let n: i64 = e.conn.query_row(
                "SELECT COUNT(*) FROM sot_custom_values WHERE definition_id=?1",
                params![id],
                |r| r.get(0),
            )?;
            if n > 0 {
                return Err(ApiError::conflict(
                    "custom field definition still has values; clear them first",
                ));
            }
            e.conn.execute("DELETE FROM sot_custom_field_defs WHERE id=?1", params![id])?;
            let _ = e.audit(&ctx.username, method, &id, "success", "");
            Ok(json!({"deleted": true, "id": id}))
        }
        "sot.customField.setValue" => {
            let ctx = require(e, p, method, PERM_WRITE)?;
            reject_unknown(p, &["entityType", "entityId", "key", "definitionId", "value"])?;
            let kind = req(p, "entityType")?;
            let ent = entity(&kind)
                .ok_or_else(|| ApiError::validation(format!("entityType must be one of {ENTITY_TYPES:?}")))?;
            let entity_id = req(p, "entityId")?;
            get_row(e, &ent, &entity_id)?;
            let def = match (s(p, "definitionId"), s(p, "key")) {
                (Some(id), _) => get_def(e, &id)?,
                (None, Some(key)) => defs_for(e, &kind)?
                    .into_iter()
                    .find(|d| d["key"].as_str() == Some(key.as_str()))
                    .ok_or_else(|| ApiError::validation(format!("unknown custom field for {kind}: {key}")))?,
                _ => return Err(ApiError::validation("key or definitionId required")),
            };
            if def["appliesTo"].as_str() != Some(kind.as_str()) {
                return Err(ApiError::validation("custom field does not apply to this entityType"));
            }
            let value = p.get("value").cloned().unwrap_or(Value::Null);
            crate::secret_scan::scan_json(&value, "sot.customField.value")?;
            let normalized = validate_custom_value(&def, &value)?;
            crate::itsm::in_tx(e, |e| {
                apply_custom_fields(e, &kind, &entity_id, &[(def.clone(), normalized.clone())], &ctx.username)?;
                emit(e, &ctx, "sot.custom_value.set", &kind, &entity_id, json!({"field": def["key"]}));
                Ok(())
            })?;
            let _ = e.audit(&ctx.username, method, &entity_id, "success", "");
            Ok(decorate(e, &ent, get_row(e, &ent, &entity_id)?))
        }
        "sot.customField.listValues" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["entityType", "entityId"])?;
            let kind = req(p, "entityType")?;
            let ent = entity(&kind)
                .ok_or_else(|| ApiError::validation(format!("entityType must be one of {ENTITY_TYPES:?}")))?;
            let entity_id = req(p, "entityId")?;
            get_row(e, &ent, &entity_id)?;
            Ok(json!({"entityType": kind, "entityId": entity_id, "values": custom_values_of(e, &kind, &entity_id)}))
        }
        _ => Err(ApiError::validation("unknown sot customField method")),
    }
}

// ---------------------------------------------------------------------------
// Tags
// ---------------------------------------------------------------------------

fn tag_dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "sot.tag.list" => {
            require(e, p, method, PERM_READ)?;
            let mut st = e.conn.prepare(
                "SELECT t.id,t.slug,t.name,t.color,t.description,t.version,t.created_at,t.updated_at,\
                 (SELECT COUNT(*) FROM sot_tag_links l WHERE l.tag_id=t.id) FROM sot_tags t ORDER BY t.slug",
            )?;
            let rows = st.query_map([], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"slug":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,
                    "color":r.get::<_,Option<String>>(3)?,"description":r.get::<_,Option<String>>(4)?,
                    "version":r.get::<_,i64>(5)?,"createdAt":r.get::<_,String>(6)?,"updatedAt":r.get::<_,String>(7)?,
                    "assignments":r.get::<_,i64>(8)?}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        "sot.tag.create" => {
            let ctx = require(e, p, method, PERM_WRITE)?;
            reject_unknown(p, &["slug", "name", "color", "description"])?;
            let slug = req(p, "slug")?;
            if !valid_slug(&slug) {
                return Err(ApiError::validation("slug must be lowercase slug (a-z0-9-_)"));
            }
            let id = uuid::Uuid::new_v4().to_string();
            let t = now_str();
            e.conn
                .execute(
                    "INSERT INTO sot_tags(id,slug,name,color,description,version,created_at,created_by,updated_at,updated_by) VALUES(?1,?2,?3,?4,?5,1,?6,?7,?6,?7)",
                    params![id, slug, req(p, "name")?, s(p, "color"), s(p, "description"), t, ctx.username],
                )
                .map_err(|err| map_db_err(err, "tag"))?;
            let _ = e.audit(&ctx.username, method, &id, "success", "");
            Ok(json!({"id": id, "slug": slug, "name": req(p, "name")?, "version": 1}))
        }
        "sot.tag.delete" => {
            let ctx = require(e, p, method, PERM_WRITE)?;
            let id = resolve_tag(e, p)?;
            crate::itsm::in_tx(e, |e| {
                e.conn.execute("DELETE FROM sot_tag_links WHERE tag_id=?1", params![id])?;
                e.conn.execute("DELETE FROM sot_tags WHERE id=?1", params![id])?;
                Ok(())
            })?;
            let _ = e.audit(&ctx.username, method, &id, "success", "");
            Ok(json!({"deleted": true, "id": id}))
        }
        "sot.tag.assign" | "sot.tag.unassign" => {
            let ctx = require(e, p, method, PERM_WRITE)?;
            reject_unknown(p, &["entityType", "entityId", "tagId", "slug", "id"])?;
            let kind = req(p, "entityType")?;
            let ent = entity(&kind)
                .ok_or_else(|| ApiError::validation(format!("entityType must be one of {ENTITY_TYPES:?}")))?;
            let entity_id = req(p, "entityId")?;
            get_row(e, &ent, &entity_id)?;
            let tag_id = resolve_tag(e, p)?;
            crate::itsm::in_tx(e, |e| {
                if method.ends_with("assign") && !method.ends_with("unassign") {
                    e.conn.execute(
                        "INSERT OR IGNORE INTO sot_tag_links(tag_id,entity_type,entity_id,created_at,created_by) VALUES(?1,?2,?3,?4,?5)",
                        params![tag_id, kind, entity_id, now_str(), ctx.username],
                    )?;
                    emit(e, &ctx, "sot.tag.assigned", &kind, &entity_id, json!({"tagId": tag_id}));
                } else {
                    e.conn.execute(
                        "DELETE FROM sot_tag_links WHERE tag_id=?1 AND entity_type=?2 AND entity_id=?3",
                        params![tag_id, kind, entity_id],
                    )?;
                    emit(e, &ctx, "sot.tag.unassigned", &kind, &entity_id, json!({"tagId": tag_id}));
                }
                Ok(())
            })?;
            let _ = e.audit(&ctx.username, method, &entity_id, "success", "");
            Ok(decorate(e, &ent, get_row(e, &ent, &entity_id)?))
        }
        _ => Err(ApiError::validation("unknown sot tag method")),
    }
}
fn resolve_tag(e: &Engine, p: &Value) -> Result<String, ApiError> {
    let ident = s(p, "tagId")
        .or_else(|| s(p, "slug"))
        .or_else(|| s(p, "id"))
        .filter(|x| !x.trim().is_empty())
        .ok_or_else(|| ApiError::validation("tagId or slug required"))?;
    e.conn
        .query_row("SELECT id FROM sot_tags WHERE id=?1 OR slug=?1", params![ident], |r| {
            r.get::<_, String>(0)
        })
        .map_err(|_| ApiError::validation(format!("tag not found: {ident}")))
}

// ---------------------------------------------------------------------------
// Provenance + observed (never overwrite desired)
// ---------------------------------------------------------------------------

fn known_field(e: &Engine, kind: &str, field: &str) -> Result<(), ApiError> {
    let ent = entity(kind)
        .ok_or_else(|| ApiError::validation(format!("entityType must be one of {ENTITY_TYPES:?}")))?;
    if ent.fields.iter().any(|f| f.json == field) {
        return Ok(());
    }
    if defs_for(e, kind)?.iter().any(|d| d["key"].as_str() == Some(field)) {
        return Ok(());
    }
    Err(ApiError::validation(format!("unknown field for {kind}: {field}")))
}

fn provenance_dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "sot.provenance.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["entityType", "entityId", "field", "source"])?;
            let mut sql = "SELECT id,entity_type,entity_id,field,source,source_system,external_id,authority,last_seen_hash,updated_at,updated_by FROM sot_field_provenance WHERE 1=1".to_string();
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            for (key, col) in [("entityType", "entity_type"), ("entityId", "entity_id"), ("field", "field"), ("source", "source")] {
                if let Some(v) = s(p, key) {
                    args.push(v.into());
                    sql += &format!(" AND {col}=?{}", args.len());
                }
            }
            sql += " ORDER BY entity_type,entity_id,field,source LIMIT 500";
            let mut st = e.conn.prepare(&sql)?;
            let rows = st.query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"entityType":r.get::<_,String>(1)?,"entityId":r.get::<_,String>(2)?,
                    "field":r.get::<_,String>(3)?,"source":r.get::<_,String>(4)?,"sourceSystem":r.get::<_,String>(5)?,
                    "externalId":r.get::<_,Option<String>>(6)?,"authority":r.get::<_,String>(7)?,
                    "lastSeenHash":r.get::<_,Option<String>>(8)?,"updatedAt":r.get::<_,String>(9)?,"updatedBy":r.get::<_,String>(10)?}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        "sot.provenance.setAuthority" => {
            let ctx = require(e, p, method, PERM_ADMIN)?;
            reject_unknown(p, &["entityType", "entityId", "field", "authority", "source", "sourceSystem", "externalId"])?;
            let kind = req(p, "entityType")?;
            let ent = entity(&kind)
                .ok_or_else(|| ApiError::validation(format!("entityType must be one of {ENTITY_TYPES:?}")))?;
            let entity_id = req(p, "entityId")?;
            let cur = get_row(e, &ent, &entity_id)?;
            let field = req(p, "field")?;
            known_field(e, &kind, &field)?;
            let authority = req(p, "authority")?;
            if !["desired", "observed", "external"].contains(&authority.as_str()) {
                return Err(ApiError::validation("authority must be desired|observed|external"));
            }
            let source = s(p, "source").unwrap_or_else(|| "desired".into());
            if !["desired", "observed", "external"].contains(&source.as_str()) {
                return Err(ApiError::validation("source must be desired|observed|external"));
            }
            let source_system = s(p, "sourceSystem").unwrap_or_else(|| "molecule".into());
            let value = cur.get(&field).cloned().unwrap_or(Value::Null);
            crate::itsm::in_tx(e, |e| {
                upsert_provenance(
                    e, &kind, &entity_id, &field, &source, &source_system,
                    s(p, "externalId").as_deref(), Some(&authority), &value, &ctx.username,
                )?;
                emit(e, &ctx, "sot.provenance.changed", &kind, &entity_id, json!({"field": field, "source": source}));
                Ok(())
            })?;
            let _ = e.audit(&ctx.username, method, &entity_id, "success", "");
            provenance_dispatch(e, "sot.provenance.list", &json!({
                "sessionId": p.get("sessionId"), "entityType": kind, "entityId": entity_id, "field": field
            }))
        }
        _ => Err(ApiError::validation("unknown sot provenance method")),
    }
}

fn observed_dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "sot.observed.record" => {
            let ctx = require(e, p, method, PERM_WRITE)?;
            reject_unknown(p, &["entityType", "entityId", "field", "value", "source", "sourceSystem", "externalId", "seenAt"])?;
            let kind = req(p, "entityType")?;
            let ent = entity(&kind)
                .ok_or_else(|| ApiError::validation(format!("entityType must be one of {ENTITY_TYPES:?}")))?;
            let entity_id = req(p, "entityId")?;
            get_row(e, &ent, &entity_id)?;
            let field = req(p, "field")?;
            known_field(e, &kind, &field)?;
            let value = p.get("value").cloned().ok_or_else(|| ApiError::validation("value required"))?;
            if value.to_string().len() > 16384 {
                return Err(ApiError::validation("observed value too large (max 16 KiB)"));
            }
            crate::secret_scan::scan_json(&value, "sot.observed.value")?;
            let source = s(p, "source").unwrap_or_else(|| "observed".into());
            if !["observed", "external"].contains(&source.as_str()) {
                return Err(ApiError::validation(
                    "source must be observed|external (desired is written via entity update)",
                ));
            }
            let source_system = s(p, "sourceSystem").unwrap_or_else(|| "discovery".into());
            let seen_at = s(p, "seenAt").unwrap_or_else(now_str);
            let id = uuid::Uuid::new_v4().to_string();
            crate::itsm::in_tx(e, |e| {
                e.conn.execute(
                    "INSERT INTO sot_observed_values(id,entity_type,entity_id,field,value_json,source,source_system,external_id,seen_at,recorded_by,hash) \
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                    params![id, kind, entity_id, field, value.to_string(), source, source_system,
                            s(p, "externalId"), seen_at, ctx.username, hash_json(&value)],
                )?;
                // Provenance records that we SAW it; authority stays
                // whatever config says (default desired) — the
                // desired row itself is not touched.
                upsert_provenance(
                    e, &kind, &entity_id, &field, &source, &source_system,
                    s(p, "externalId").as_deref(), None, &value, &ctx.username,
                )?;
                emit(e, &ctx, "sot.observed.recorded", &kind, &entity_id,
                     json!({"field": field, "source": source, "sourceSystem": source_system}));
                Ok(())
            })?;
            let _ = e.audit(&ctx.username, method, &entity_id, "success", "");
            Ok(json!({"id": id, "entityType": kind, "entityId": entity_id, "field": field,
                      "value": value, "source": source, "sourceSystem": source_system, "seenAt": seen_at,
                      "desiredUnchanged": true}))
        }
        "sot.observed.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["entityType", "entityId", "field"])?;
            let mut sql = "SELECT id,entity_type,entity_id,field,value_json,source,source_system,external_id,seen_at,recorded_by,hash FROM sot_observed_values WHERE 1=1".to_string();
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            for (key, col) in [("entityType", "entity_type"), ("entityId", "entity_id"), ("field", "field")] {
                if let Some(v) = s(p, key) {
                    args.push(v.into());
                    sql += &format!(" AND {col}=?{}", args.len());
                }
            }
            sql += " ORDER BY seen_at DESC, id DESC LIMIT 500";
            let mut st = e.conn.prepare(&sql)?;
            let rows = st.query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"entityType":r.get::<_,String>(1)?,"entityId":r.get::<_,String>(2)?,
                    "field":r.get::<_,String>(3)?,
                    "value":serde_json::from_str::<Value>(&r.get::<_,String>(4)?).unwrap_or(Value::Null),
                    "source":r.get::<_,String>(5)?,"sourceSystem":r.get::<_,String>(6)?,
                    "externalId":r.get::<_,Option<String>>(7)?,"seenAt":r.get::<_,String>(8)?,
                    "recordedBy":r.get::<_,String>(9)?,"hash":r.get::<_,String>(10)?}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        _ => Err(ApiError::validation("unknown sot observed method")),
    }
}

// ---------------------------------------------------------------------------
// Export + immutable snapshots
// ---------------------------------------------------------------------------

fn all_rows(e: &Engine, ent: &Entity) -> Result<Vec<Value>, ApiError> {
    let mut st = e.conn.prepare(&format!("SELECT {} FROM {} ORDER BY id", cols(ent), ent.table))?;
    let rows = st.query_map([], |r| row_to_json(ent, r))?;
    Ok(rows
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|v| decorate(e, ent, v))
        .collect())
}


/// Canonical snapshot policy (V2): the hash covers SEMANTIC desired
/// state only — object keys sorted recursively, arrays kept in
/// their deterministic query order, volatile fields (exportedAt,
/// created/updated at/by, version) stripped. Two snapshots of the
/// same desired state hash identically even at different times or
/// after a no-op version bump; any semantic change changes it.
pub fn canonical_json(v: &Value) -> String {
    fn canon(v: &Value) -> Value {
        match v {
            Value::Object(o) => {
                let mut keys: Vec<&String> = o.keys().filter(|k| !matches!(k.as_str(),
                    "exportedAt" | "createdAt" | "updatedAt" | "createdBy" | "updatedBy" | "version")).collect();
                keys.sort();
                Value::Object(keys.into_iter().map(|k| (k.clone(), canon(&o[k]))).collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(canon).collect()),
            other => other.clone(),
        }
    }
    canon(v).to_string()
}
pub fn canonical_hash(v: &Value) -> String { crate::crypto::sha256_hex(&canonical_json(v)) }

pub fn export_value(e: &Engine) -> Result<Value, ApiError> {
    let mut out = Map::new();
    out.insert("format".into(), json!("molecule-sot/1"));
    out.insert("exportedAt".into(), json!(now_str()));
    out.insert("policy".into(), json!({
        "canonicalHash": "sha256 over canonical_json: sorted keys, volatile fields (exportedAt/createdAt/updatedAt/createdBy/updatedBy/version) stripped",
        "desiredOnly": true, "observedIncluded": false,
        "naturalKeys": "site slug; device (site,name)+serial; interface (device,name); prefix (cidr,vrf); ip (address,vrf); vlan (site,vid); vrf name; tag slug; custom field (appliesTo,key)",
    }));
    for (kind, key) in [
        ("site", "sites"), ("device", "devices"), ("interface", "interfaces"),
        ("prefix", "prefixes"), ("ip", "ips"), ("vlan", "vlans"), ("vrf", "vrfs"),
    ] {
        out.insert(key.into(), json!(all_rows(e, &entity(kind).unwrap())?));
    }
    let mut st = e.conn.prepare("SELECT id,slug,name,color,description FROM sot_tags ORDER BY slug")?;
    let tags = st.query_map([], |r| {
        Ok(json!({"id":r.get::<_,String>(0)?,"slug":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,
                  "color":r.get::<_,Option<String>>(3)?,"description":r.get::<_,Option<String>>(4)?}))
    })?;
    out.insert("tags".into(), json!(tags.collect::<Result<Vec<_>, _>>()?));
    let mut st = e.conn.prepare("SELECT tag_id,entity_type,entity_id FROM sot_tag_links ORDER BY tag_id,entity_type,entity_id")?;
    let links = st.query_map([], |r| {
        Ok(json!({"tagId":r.get::<_,String>(0)?,"entityType":r.get::<_,String>(1)?,"entityId":r.get::<_,String>(2)?}))
    })?;
    out.insert("tagLinks".into(), json!(links.collect::<Result<Vec<_>, _>>()?));
    let mut st = e.conn.prepare(&format!("SELECT {DEF_COLS} FROM sot_custom_field_defs ORDER BY applies_to,key"))?;
    let defs = st.query_map([], def_row)?;
    out.insert("customFieldDefs".into(), json!(defs.collect::<Result<Vec<_>, _>>()?));
    let mut st = e.conn.prepare(
        "SELECT definition_id,entity_type,entity_id,value_json FROM sot_custom_values ORDER BY definition_id,entity_type,entity_id",
    )?;
    let values = st.query_map([], |r| {
        Ok(json!({"definitionId":r.get::<_,String>(0)?,"entityType":r.get::<_,String>(1)?,"entityId":r.get::<_,String>(2)?,
                  "value":serde_json::from_str::<Value>(&r.get::<_,String>(3)?).unwrap_or(Value::Null)}))
    })?;
    out.insert("customValues".into(), json!(values.collect::<Result<Vec<_>, _>>()?));
    let mut st = e.conn.prepare(
        "SELECT entity_type,entity_id,field,source,source_system,external_id,authority,last_seen_hash FROM sot_field_provenance ORDER BY entity_type,entity_id,field,source,source_system",
    )?;
    let prov = st.query_map([], |r| {
        Ok(json!({"entityType":r.get::<_,String>(0)?,"entityId":r.get::<_,String>(1)?,"field":r.get::<_,String>(2)?,
                  "source":r.get::<_,String>(3)?,"sourceSystem":r.get::<_,String>(4)?,"externalId":r.get::<_,Option<String>>(5)?,
                  "authority":r.get::<_,String>(6)?,"lastSeenHash":r.get::<_,Option<String>>(7)?}))
    })?;
    out.insert("provenance".into(), json!(prov.collect::<Result<Vec<_>, _>>()?));
    Ok(Value::Object(out))
}


fn csv_cell(v: &Value) -> String {
    let t = match v { Value::Null => String::new(), Value::String(x) => x.clone(), other => other.to_string() };
    if t.contains([',', '"', '\n', '\r']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t }
}
pub fn export_csv(e: &Engine, ent: &Entity) -> Result<String, ApiError> {
    let mut cols: Vec<&str> = vec!["id"];
    cols.extend(ent.fields.iter().map(|f| f.json));
    cols.extend(["tags", "customFields", "version", "createdAt", "updatedAt"]);
    let mut out = cols.join(",") + "\r\n";
    for row in all_rows(e, ent)? {
        out += &cols.iter().map(|c| csv_cell(&row[*c])).collect::<Vec<_>>().join(",");
        out += "\r\n";
    }
    Ok(out)
}

fn snapshot_dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "sot.snapshot.create" => {
            let ctx = require(e, p, method, PERM_WRITE)?;
            reject_unknown(p, &["name"])?;
            let export = export_value(e)?;
            let text = canonical_json(&export);
            let hash = crate::crypto::sha256_hex(&text);
            let id = uuid::Uuid::new_v4().to_string();
            let name = s(p, "name").unwrap_or_else(|| format!("snapshot-{}", &hash[..8]));
            crate::itsm::in_tx(e, |e| {
                e.conn.execute(
                    "INSERT INTO sot_snapshots(id,name,export_json,hash,created_by,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![id, name, text, hash, ctx.username, now_str()],
                )?;
                emit(e, &ctx, "sot.snapshot.created", "snapshot", &id, json!({"hash": hash}));
                Ok(())
            })?;
            let _ = e.audit(&ctx.username, method, &id, "success", "");
            snapshot_dispatch(e, "sot.snapshot.get", &json!({"sessionId": p.get("sessionId"), "id": id}))
        }
        "sot.snapshot.list" => {
            require(e, p, method, PERM_READ)?;
            let mut st = e.conn.prepare(
                "SELECT id,name,hash,created_by,created_at,LENGTH(export_json) FROM sot_snapshots ORDER BY created_at DESC,id DESC LIMIT 200",
            )?;
            let rows = st.query_map([], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"hash":r.get::<_,String>(2)?,
                          "createdBy":r.get::<_,String>(3)?,"createdAt":r.get::<_,String>(4)?,"bytes":r.get::<_,i64>(5)?,
                          "immutable":true}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        "sot.snapshot.get" => {
            require(e, p, method, PERM_READ)?;
            let id = req(p, "id")?;
            let row = e
                .conn
                .query_row(
                    "SELECT id,name,export_json,hash,created_by,created_at FROM sot_snapshots WHERE id=?1",
                    params![id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?,
                        ))
                    },
                )
                .map_err(|_| ApiError::validation(format!("snapshot not found: {id}")))?;
            // Immutability is verified, not assumed: a tampered or
            // corrupted stored export fails its hash and is refused.
            if crate::crypto::sha256_hex(&row.2) != row.3 {
                return Err(ApiError::unknown("snapshot hash mismatch; stored export is corrupt"));
            }
            Ok(json!({"id": row.0, "name": row.1, "hash": row.3, "createdBy": row.4,
                      "createdAt": row.5, "immutable": true,
                      "export": serde_json::from_str::<Value>(&row.2).unwrap_or(Value::Null)}))
        }
        _ => Err(ApiError::validation("unknown sot snapshot method")),
    }
}

/// Search document source (names only): title/body/status/version/
/// timestamps for one SoT record, or None when gone.
pub fn search_doc(
    conn: &rusqlite::Connection,
    kind: &str,
    id: &str,
) -> Option<(String, String, Option<String>, Option<i64>, String, String)> {
    let ent = entity(kind)?;
    let title_col = match kind {
        "site" => "name",
        "prefix" => "cidr",
        "ip" => "address",
        _ => "name",
    };
    let (title, status, version, created, updated): (String, Option<String>, i64, String, String) =
        conn.query_row(
            &format!(
                "SELECT {title_col},status,version,created_at,updated_at FROM {} WHERE id=?1",
                ent.table
            ),
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .ok()?;
    // Body: the record's own name-ish fields + tag slugs. Never
    // custom values, observed values, or descriptions of secrets —
    // descriptions are operator text and stay out, like git contents.
    let mut parts = vec![kind.to_string(), title.clone()];
    for field in ent.fields {
        if matches!(field.json, "slug" | "role" | "vendor" | "model" | "dnsName" | "rd" | "type") {
            if let Ok(Some(v)) = conn.query_row(
                &format!("SELECT {} FROM {} WHERE id=?1", field.col, ent.table),
                params![id],
                |r| r.get::<_, Option<String>>(0),
            ) {
                parts.push(v);
            }
        }
    }
    if let Ok(mut st) = conn.prepare(
        "SELECT t.slug FROM sot_tag_links l JOIN sot_tags t ON t.id=l.tag_id WHERE l.entity_type=?1 AND l.entity_id=?2",
    ) {
        if let Ok(rows) = st.query_map(params![kind, id], |r| r.get::<_, String>(0)) {
            parts.extend(rows.flatten());
        }
    }
    Some((title, parts.join(" "), status, Some(version), created, updated))
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    if method == "sot.export" {
        require(e, p, method, PERM_READ)?;
        reject_unknown(p, &["format", "entity"])?;
        match s(p, "format").as_deref() {
            None | Some("json") => {
                let export = export_value(e)?;
                return Ok(json!({"format": "json", "hash": canonical_hash(&export), "export": export}));
            }
            // CSV export is P0 (V2): one entity table per file,
            // RFC-4180 quoting, tags/customFields as JSON cells.
            Some("csv") => {
                let kind = req(p, "entity")?;
                let ent = entity(&kind).ok_or_else(|| ApiError::validation(format!("entity must be one of {ENTITY_TYPES:?}")))?;
                let csv = export_csv(e, &ent)?;
                return Ok(json!({"format": "csv", "entity": kind,
                    "contentType": "text/csv; charset=utf-8",
                    "filename": format!("sot-{kind}.csv"),
                    "hash": crate::crypto::sha256_hex(&csv), "csv": csv}));
            }
            Some(other) => return Err(ApiError::validation(format!("format must be json|csv, got {other}"))),
        }
    }
    if method.starts_with("sot.customField.") {
        return custom_field_dispatch(e, method, p);
    }
    if method.starts_with("sot.tag.") {
        return tag_dispatch(e, method, p);
    }
    if method.starts_with("sot.provenance.") {
        return provenance_dispatch(e, method, p);
    }
    if method.starts_with("sot.observed.") {
        return observed_dispatch(e, method, p);
    }
    if method.starts_with("sot.snapshot.") {
        return snapshot_dispatch(e, method, p);
    }
    // sot.<entity>.<verb>
    let parts: Vec<&str> = method.split('.').collect();
    if parts.len() == 3 {
        if let Some(ent) = entity(parts[1]) {
            return match parts[2] {
                "list" => list(e, &ent, p),
                "get" => get_one(e, &ent, p),
                "create" => create(e, &ent, p),
                "update" => update(e, &ent, p),
                "delete" => delete(e, &ent, p),
                _ => Err(ApiError::validation("unknown sot method")),
            };
        }
    }
    Err(ApiError::validation("unknown sot method"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cidr_normalizes_and_contains() {
        assert_eq!(parse_cidr("10.0.0.5/24").unwrap().2, "10.0.0.0/24");
        assert_eq!(parse_cidr("2001:db8::1/32").unwrap().2, "2001:db8::/32");
        assert!(parse_cidr("10.0.0.0/33").is_err());
        assert!(parse_cidr("10.0.0.0").is_err());
        assert!(ip_in_cidr("10.0.0.9".parse().unwrap(), "10.0.0.0/24"));
        assert!(!ip_in_cidr("10.0.1.9".parse().unwrap(), "10.0.0.0/24"));
        assert!(ip_in_cidr("2001:db8::5".parse().unwrap(), "2001:db8::/32"));
    }
    #[test]
    fn custom_value_typing() {
        let def = json!({"key":"rack","fieldType":"number","required":true,"choices":[],"validation":{"min":1,"max":50}});
        assert!(validate_custom_value(&def, &json!(12)).is_ok());
        assert!(validate_custom_value(&def, &json!("12")).is_err());
        assert!(validate_custom_value(&def, &json!(99)).is_err());
        assert!(validate_custom_value(&def, &Value::Null).is_err());
        let def = json!({"key":"env","fieldType":"select","required":false,"choices":["prod","lab"],"validation":{}});
        assert!(validate_custom_value(&def, &json!("prod")).is_ok());
        assert!(validate_custom_value(&def, &json!("stage")).is_err());
        let def = json!({"key":"d","fieldType":"date","required":false,"choices":[],"validation":{}});
        assert!(validate_custom_value(&def, &json!("2026-02-29")).is_err());
        assert!(validate_custom_value(&def, &json!("2024-02-29")).is_ok());
    }
}
