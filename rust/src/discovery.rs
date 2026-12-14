//! #83 T8 discovery v1 (3/3 agree v2): signed frozen scope,
//! <=256 literal RFC1918/ULA addresses, SSH:22 host-key OOB pin
//! + SNMPv3 authPriv only, vault-ref credentials (<=2 auth
//! attempts), facts only (no running-config/pcap/SNMPv1v2/
//! neighbor crawl/schedule), draft facts 7d, separation-of-
//! duties promotion into SoT draft, caps + circuit breaker,
//! unknown stays unknown.
//!
//! Transport mode (#86 phase 1) is frozen into the signed
//! scope: `simulated` = T8 lab behaviour (seeded lab targets,
//! simulated:true; real targets banner-probed, facts unknown);
//! `shadow`/`real` = real SSH collection behind the transport
//! enable flag + kill switch (pinned host key, vault-ref auth,
//! fixed commands — see transport.rs), shadow drafts never
//! promote. SNMPv3 authPriv real collection (snmp.rs) runs
//! behind snmpv3Discovery flag + kill switch; gated = unknown.

use crate::engine::{now_str, Engine, SessionCtx};
use crate::error::ApiError;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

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

pub const PERM_READ: &str = "discovery:read";
pub const PERM_WRITE: &str = "discovery:write";
pub const PERM_ADMIN: &str = "discovery:admin";
pub const MAX_ADDRESSES: usize = 256;
pub const MAX_AUTH_ATTEMPTS: usize = 2;
pub const BREAKER_THRESHOLD: usize = 5;
pub const DRAFT_TTL_DAYS: i64 = 7;
pub const MAX_INTERFACES: usize = 128;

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
    let _ = crate::events::emit_aaa(e, event, "discovery", id, ctx, payload.clone());
    crate::queen::publish_internal(e, event, "discovery", id, &payload);
}
fn limit(p: &Value) -> Result<i64, ApiError> {
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(50);
    if !(1..=200).contains(&n) { return Err(ApiError::validation("limit must be 1..=200")); }
    Ok(n)
}
fn expiry_days(days: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::days(days)).to_rfc3339()
}
fn is_expired(ts: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(ts)
        .map(|t| t.with_timezone(&chrono::Utc) <= chrono::Utc::now())
        .unwrap_or(true)
}

// ---------------------------------------------------------------- scope
fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
        }
        IpAddr::V6(a) => (a.segments()[0] & 0xfe00) == 0xfc00, // ULA fc00::/7
    }
}
/// Expand literal IPs/CIDRs (no DNS names ever) to a sorted,
/// deduped address list, capped at MAX_ADDRESSES. Every
/// address must be RFC1918/ULA.
fn expand_targets(targets: &[String]) -> Result<Vec<IpAddr>, ApiError> {
    if targets.is_empty() || targets.len() > 64 {
        return Err(ApiError::validation("targets must be 1..=64 literal IPs/CIDRs"));
    }
    let mut out: Vec<IpAddr> = Vec::new();
    for t in targets {
        let t = t.trim();
        if let Some((addr, len)) = t.split_once('/') {
            let ip: IpAddr = addr.parse().map_err(|_| ApiError::validation(format!(
                "target {t}: literal IP/CIDR only, DNS names refused")))?;
            let len: u32 = len.parse().map_err(|_| ApiError::validation(format!(
                "target {t}: bad prefix length")))?;
            let max = if ip.is_ipv4() { 32 } else { 128 };
            if len > max {
                return Err(ApiError::validation(format!("target {t}: prefix length > {max}")));
            }
            let count: u128 = 1u128.checked_shl(max - len).unwrap_or(u128::MAX);
            if count > MAX_ADDRESSES as u128 {
                return Err(ApiError::validation(format!(
                    "target {t} expands to {count} addresses; scope cap is {MAX_ADDRESSES}")));
            }
            match ip {
                IpAddr::V4(a) => {
                    let mask = if len == 0 { 0 } else { u32::MAX << (32 - len) };
                    let base = u32::from(a) & mask;
                    for i in 0..count as u32 {
                        out.push(IpAddr::V4(Ipv4Addr::from(base + i)));
                    }
                }
                IpAddr::V6(a) => {
                    let mask = if len == 0 { 0 } else { u128::MAX << (128 - len) };
                    let base = u128::from(a) & mask;
                    for i in 0..count {
                        out.push(IpAddr::V6(Ipv6Addr::from(base + i)));
                    }
                }
            }
        } else {
            let ip: IpAddr = t.parse().map_err(|_| ApiError::validation(format!(
                "target {t}: literal IP/CIDR only, DNS names refused")))?;
            out.push(ip);
        }
        if out.len() > MAX_ADDRESSES * 2 {
            return Err(ApiError::validation(format!(
                "scope exceeds {MAX_ADDRESSES} addresses")));
        }
    }
    out.sort();
    out.dedup();
    if out.len() > MAX_ADDRESSES {
        return Err(ApiError::validation(format!(
            "scope expands to {} addresses; cap is {MAX_ADDRESSES}", out.len())));
    }
    for ip in &out {
        if !is_private(*ip) {
            return Err(ApiError::validation(format!(
                "target {ip} refused: discovery scope is RFC1918/ULA only")));
        }
    }
    Ok(out)
}

fn validate_collectors(p: &Value, addrs: &[IpAddr]) -> Result<Value, ApiError> {
    let cols = p.get("collectors").and_then(|v| v.as_array()).cloned()
        .ok_or_else(|| ApiError::validation("collectors [ssh|snmpv3] required"))?;
    if cols.is_empty() || cols.len() > 2 {
        return Err(ApiError::validation("collectors must be 1..=2 typed collectors"));
    }
    let mut seen = Vec::new();
    for c in &cols {
        let kind = c.get("kind").and_then(|v| v.as_str()).unwrap_or_default();
        if seen.contains(&kind) {
            return Err(ApiError::validation(format!("duplicate collector {kind}")));
        }
        seen.push(kind);
        match kind {
            "ssh" => {
                let port = c.get("port").and_then(|v| v.as_i64()).unwrap_or(22);
                if port != 22 {
                    return Err(ApiError::validation("ssh collector port must be 22"));
                }
                // Host-key OOB pin required for every target.
                let pins = c.get("hostKeyPins").and_then(|v| v.as_object())
                    .ok_or_else(|| ApiError::validation(
                        "ssh.hostKeyPins {ip: \"SHA256:...\"} required (OOB pin, never TOFU)"))?;
                if let Some(u) = c.get("username") {
                    let u = u.as_str().unwrap_or_default();
                    if u.trim().is_empty() || u.len() > 128 {
                        return Err(ApiError::validation("ssh username must be 1..=128 chars"));
                    }
                }
                for ip in addrs {
                    let pin = pins.get(&ip.to_string()).and_then(|v| v.as_str())
                        .ok_or_else(|| ApiError::validation(format!(
                            "ssh host-key pin missing for {ip}")))?;
                    if !pin.starts_with("SHA256:") || pin.len() < 20 || pin.len() > 128 {
                        return Err(ApiError::validation(format!(
                            "ssh host-key pin for {ip} must be SHA256:<fingerprint>")));
                    }
                }
            }
            "snmpv3" => {
                let port = c.get("port").and_then(|v| v.as_i64()).unwrap_or(161);
                if port != 161 {
                    return Err(ApiError::validation("snmpv3 collector port must be 161"));
                }
                if c.get("securityLevel").and_then(|v| v.as_str()) != Some("authPriv") {
                    return Err(ApiError::validation(
                        "snmpv3 securityLevel must be authPriv (v1/v2c/noAuth refused)"));
                }
                let auth = c.get("authProtocol").and_then(|v| v.as_str()).unwrap_or_default();
                if !matches!(auth, "sha1" | "sha256" | "sha512") {
                    return Err(ApiError::validation("snmpv3 authProtocol must be sha1|sha256|sha512"));
                }
                let privp = c.get("privProtocol").and_then(|v| v.as_str()).unwrap_or_default();
                if !matches!(privp, "aes128" | "aes256") {
                    return Err(ApiError::validation("snmpv3 privProtocol must be aes128|aes256"));
                }
                if c.get("username").and_then(|v| v.as_str())
                    .map(|u| u.trim().is_empty()).unwrap_or(true) {
                    return Err(ApiError::validation("snmpv3 username required"));
                }
            }
            other => return Err(ApiError::validation(format!(
                "collector {other} refused: typed ssh|snmpv3 only (no running-config/pcap/neighbor crawl)"))),
        }
    }
    Ok(json!(cols))
}

fn scope_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT id,name,site_id,targets_json,addresses_json,collectors_json,credential_refs_json,scope_json,scope_hash,status,signed_by,signed_at,signature,created_by,created_at FROM discovery_scopes WHERE id=?1",
        params![id], |r| {
            let parse = |i: usize| -> rusqlite::Result<Value> {
                Ok(serde_json::from_str(&r.get::<_, String>(i)?).unwrap_or(Value::Null))
            };
            Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,
                "siteId":r.get::<_,String>(2)?,"targets":parse(3)?,"addresses":parse(4)?,
                "collectors":parse(5)?,"credentialRefs":parse(6)?,"scope":parse(7)?,
                "scopeHash":r.get::<_,String>(8)?,"status":r.get::<_,String>(9)?,
                "signedBy":r.get::<_,Option<String>>(10)?,"signedAt":r.get::<_,Option<String>>(11)?,
                "signature":r.get::<_,Option<String>>(12)?,
                "createdBy":r.get::<_,String>(13)?,"createdAt":r.get::<_,String>(14)?,
                "transportMode":parse(7)?["transportMode"].as_str().unwrap_or("simulated")}))
        }).map_err(|_| ApiError::validation(format!("discovery scope not found: {id}")))
}

/// Bind each credentialRef to consumer discovery:<scopeId> so
/// vault resolve (binding enforcement on) can release it at run
/// time. Without this, scope_secrets resolves nothing and a
/// flag-enabled shadow/real run sends NO packets, reporting
/// unknown/vault-credential — the flag gate was never the
/// blocker. Idempotent; mirrors adapters::bind_vault.
fn bind_scope_secrets(e: &Engine, actor: &str, scope_id: &str, refs: &[String])
    -> Result<(), ApiError> {
    crate::vault::check_migration_fence(&e.conn)?;
    for secret_id in refs {
        let bound: i64 = e.conn.query_row(
            "SELECT COUNT(*) FROM secret_bindings WHERE secret_id=?1 AND consumer_type='discovery' AND consumer_id=?2",
            params![secret_id, scope_id], |r| r.get(0))?;
        if bound == 0 {
            crate::vault::bind(e, actor, secret_id, "discovery", scope_id)?;
        }
    }
    Ok(())
}

fn scope_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "discovery.scope.create", PERM_WRITE)?;
    reject_unknown(p, &["name", "siteId", "targets", "collectors", "credentialRefs", "transportMode"])?;
    crate::secret_scan::scan_json(p, "discovery.scope.create")?;
    let name = req(p, "name")?;
    if name.len() > 120 { return Err(ApiError::validation("name <= 120 chars")); }
    let site_id = req(p, "siteId")?;
    let site_ok: i64 = e.conn.query_row(
        "SELECT COUNT(*) FROM sot_sites WHERE id=?1", params![site_id], |r| r.get(0))?;
    if site_ok == 0 {
        return Err(ApiError::validation(format!("site not found: {site_id}")));
    }
    let targets: Vec<String> = p.get("targets").and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::validation("targets [literal IP/CIDR] required"))?
        .iter().map(|v| v.as_str().map(|x| x.to_string())
            .ok_or_else(|| ApiError::validation("targets must be strings")))
        .collect::<Result<_, _>>()?;
    let addrs = expand_targets(&targets)?;
    let collectors = validate_collectors(p, &addrs)?;
    // Vault refs only, <=2 (auth attempt cap). Plaintext refused
    // by secret_scan + existence check against vault secrets.
    let refs: Vec<String> = p.get("credentialRefs").and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::validation("credentialRefs [vault secret ids] required"))?
        .iter().map(|v| v.as_str().map(|x| x.to_string())
            .ok_or_else(|| ApiError::validation("credentialRefs must be vault secret id strings")))
        .collect::<Result<_, _>>()?;
    if refs.is_empty() || refs.len() > MAX_AUTH_ATTEMPTS {
        return Err(ApiError::validation(format!(
            "credentialRefs must be 1..={MAX_AUTH_ATTEMPTS} vault refs (auth cap)")));
    }
    for r in &refs {
        let exists: i64 = e.conn.query_row(
            "SELECT COUNT(*) FROM secrets WHERE id=?1", params![r], |row| row.get(0))?;
        if exists == 0 {
            return Err(ApiError::validation(format!(
                "credentialRef '{r}' is not a vault secret; plaintext credentials refused")));
        }
    }
    let addresses: Vec<String> = addrs.iter().map(|a| a.to_string()).collect();
    // Transport mode frozen into the signed scope (#86): explicit
    // at create, else the global default at create time. Later
    // global changes never alter this scope/run.
    let transport_mode = match s(p, "transportMode") {
        Some(m) if crate::transport::MODES.contains(&m.as_str()) => m,
        Some(_) => return Err(ApiError::validation(
            "transportMode must be simulated|shadow|real")),
        None => crate::transport::settings(e).default_mode,
    };
    // Frozen scope document: hash binds every execution input.
    let scope = json!({"name": name, "siteId": site_id, "targets": targets,
        "addresses": addresses, "collectors": collectors, "credentialRefs": refs,
        "maxAddresses": MAX_ADDRESSES, "maxAuthAttempts": MAX_AUTH_ATTEMPTS,
        "factsOnly": true, "transportMode": transport_mode});
    let scope_hash = crate::sot::canonical_hash(&scope);
    let id = uuid::Uuid::new_v4().to_string();
    // Bind vault refs first (adapter pattern): if binding is
    // refused, no scope row is left behind.
    bind_scope_secrets(e, &ctx.username, &id, &refs)?;
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO discovery_scopes(id,name,site_id,targets_json,addresses_json,collectors_json,credential_refs_json,scope_json,scope_hash,status,created_by,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'draft',?10,?11)",
            params![id, name, site_id, json!(targets).to_string(),
                    json!(addresses).to_string(), collectors.to_string(),
                    json!(refs).to_string(), scope.to_string(), scope_hash,
                    ctx.username, now_str()])?;
        emit(e, &ctx, "discovery.scope.created", &id,
             json!({"state":"draft","scopeHash":scope_hash,"addresses":addresses.len()}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "discovery.scope.create", &id, "success", "");
    scope_row(e, &id)
}
fn scope_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "discovery.scope.list", PERM_READ)?;
    reject_unknown(p, &["limit", "status"])?;
    let mut st = e.conn.prepare(
        "SELECT id FROM discovery_scopes WHERE (?2 IS NULL OR status=?2) ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let ids = st.query_map(params![limit(p)?, s(p, "status")],
        |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    let items = ids.iter().map(|id| scope_row(e, id)).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"items": items}))
}
fn scope_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "discovery.scope.get", PERM_READ)?;
    reject_unknown(p, &["id"])?;
    scope_row(e, &req(p, "id")?)
}
/// Sign = freeze. Signer must differ from creator (SoD) and
/// confirm the exact scope hash. Signature binds hash+signer+time.
fn scope_sign(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "discovery.scope.sign", PERM_ADMIN)?;
    reject_unknown(p, &["id", "scopeHash", "confirm"])?;
    if p.get("confirm").and_then(|v| v.as_bool()) != Some(true) {
        return Err(ApiError::validation("confirm:true required to sign/freeze scope"));
    }
    let scope = scope_row(e, &req(p, "id")?)?;
    if scope["status"].as_str() != Some("draft") {
        return Err(ApiError::conflict("scope already signed/frozen; create a new scope to change it"));
    }
    if scope["createdBy"].as_str() == Some(ctx.username.as_str()) {
        return Err(ApiError::denied(
            "separation of duties: scope creator cannot sign their own scope"));
    }
    let hash = req(p, "scopeHash")?;
    if scope["scopeHash"].as_str() != Some(hash.as_str()) {
        return Err(ApiError::conflict("scopeHash does not match frozen scope document"));
    }
    if crate::sot::canonical_hash(&scope["scope"]) != hash {
        return Err(ApiError::conflict("scope document tampered: hash mismatch"));
    }
    let signed_at = now_str();
    let signature = crate::crypto::sha256_hex(
        &format!("discovery-scope-v1:{hash}:{}:{signed_at}", ctx.username));
    let id = scope["id"].as_str().unwrap_or_default().to_string();
    // Scopes created before auto-binding: signer (SoD approver
    // of the exact frozen refs) binds them at sign time.
    let refs: Vec<String> = scope["credentialRefs"].as_array().cloned().unwrap_or_default()
        .iter().filter_map(|v| v.as_str().map(|x| x.to_string())).collect();
    bind_scope_secrets(e, &ctx.username, &id, &refs)?;
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE discovery_scopes SET status='signed',signed_by=?2,signed_at=?3,signature=?4 WHERE id=?1 AND status='draft'",
            params![id, ctx.username, signed_at, signature])?;
        emit(e, &ctx, "discovery.scope.signed", &id,
             json!({"state":"signed","scopeHash":hash}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "discovery.scope.sign", &id, "success", "");
    scope_row(e, &id)
}

// ---------------------------------------------------------------- lab
fn lab_upsert(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "discovery.labTarget.upsert", PERM_ADMIN)?;
    reject_unknown(p, &["address", "facts", "fault"])?;
    let addr: IpAddr = req(p, "address")?.parse()
        .map_err(|_| ApiError::validation("address must be a literal IP"))?;
    if !is_private(addr) {
        return Err(ApiError::validation("lab target must be RFC1918/ULA"));
    }
    let facts = p.get("facts").cloned().unwrap_or_else(|| json!({}));
    validate_facts(&facts)?;
    let fault = s(p, "fault");
    if let Some(f) = &fault {
        if !matches!(f.as_str(), "timeout" | "auth-failed" | "hostkey-mismatch") {
            return Err(ApiError::validation("fault: timeout|auth-failed|hostkey-mismatch"));
        }
    }
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO discovery_lab_targets(address,facts_json,fault,updated_by,updated_at) VALUES(?1,?2,?3,?4,?5) \
             ON CONFLICT(address) DO UPDATE SET facts_json=excluded.facts_json,fault=excluded.fault,updated_by=excluded.updated_by,updated_at=excluded.updated_at",
            params![addr.to_string(), facts.to_string(), fault, ctx.username, now_str()])?;
        Ok(())
    })?;
    Ok(json!({"address": addr.to_string(), "simulated": true,
              "transport": "lab-simulated", "facts": facts, "fault": fault}))
}
/// Typed facts only. No running-config, no free-form blobs.
fn validate_facts(f: &Value) -> Result<(), ApiError> {
    let obj = f.as_object()
        .ok_or_else(|| ApiError::validation("facts must be an object"))?;
    for k in obj.keys() {
        if !matches!(k.as_str(),
            "hostname" | "vendor" | "model" | "serial" | "osVersion" | "interfaces") {
            return Err(ApiError::validation(format!(
                "fact {k} refused: typed facts only (no running-config)")));
        }
    }
    for k in ["hostname", "vendor", "model", "serial", "osVersion"] {
        if let Some(v) = obj.get(k) {
            let v = v.as_str().ok_or_else(|| ApiError::validation(format!("facts.{k} must be a string")))?;
            if v.len() > 256 {
                return Err(ApiError::validation(format!("facts.{k} > 256 chars")));
            }
        }
    }
    if let Some(ifs) = obj.get("interfaces") {
        let ifs = ifs.as_array()
            .ok_or_else(|| ApiError::validation("facts.interfaces must be an array"))?;
        if ifs.len() > MAX_INTERFACES {
            return Err(ApiError::validation(format!("facts.interfaces > {MAX_INTERFACES} cap")));
        }
        for i in ifs {
            let i = i.as_object()
                .ok_or_else(|| ApiError::validation("interface fact must be an object"))?;
            for k in i.keys() {
                if !matches!(k.as_str(), "name" | "mac" | "mtu" | "enabled" | "description") {
                    return Err(ApiError::validation(format!("interface fact {k} refused")));
                }
            }
            if i.get("name").and_then(|v| v.as_str()).map(|n| n.is_empty() || n.len() > 128).unwrap_or(true) {
                return Err(ApiError::validation("interface fact name required (<=128)"));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- runs
fn run_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    let mut run = e.conn.query_row(
        "SELECT id,scope_id,scope_hash,status,total,discovered,unknown,failed,breaker_open,simulated,created_by,created_at,finished_at,transport_mode FROM discovery_runs WHERE id=?1",
        params![id], |r| Ok(json!({"id":r.get::<_,String>(0)?,"scopeId":r.get::<_,String>(1)?,
            "scopeHash":r.get::<_,String>(2)?,"status":r.get::<_,String>(3)?,
            "total":r.get::<_,i64>(4)?,"discovered":r.get::<_,i64>(5)?,
            "unknown":r.get::<_,i64>(6)?,"failed":r.get::<_,i64>(7)?,
            "breakerOpen":r.get::<_,i64>(8)? != 0,"simulated":r.get::<_,i64>(9)? != 0,
            "createdBy":r.get::<_,String>(10)?,"createdAt":r.get::<_,String>(11)?,
            "finishedAt":r.get::<_,Option<String>>(12)?,
            "transportMode":r.get::<_,String>(13)?})))
        .map_err(|_| ApiError::validation(format!("discovery run not found: {id}")))?;
    let mut st = e.conn.prepare(
        "SELECT address,state,collector,transport,simulated,auth_attempts,message,draft_id FROM discovery_run_targets WHERE run_id=?1 ORDER BY address")?;
    let targets = st.query_map(params![id], |r| Ok(json!({
        "address":r.get::<_,String>(0)?,"state":r.get::<_,String>(1)?,
        "collector":r.get::<_,String>(2)?,"transport":r.get::<_,String>(3)?,
        "simulated":r.get::<_,i64>(4)? != 0,"authAttempts":r.get::<_,i64>(5)?,
        "message":r.get::<_,String>(6)?,"draftId":r.get::<_,Option<String>>(7)?})))?
        .collect::<Result<Vec<_>, _>>()?;
    run["targets"] = json!(targets);
    Ok(run)
}
fn run_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "discovery.run.list", PERM_READ)?;
    reject_unknown(p, &["limit", "scopeId"])?;
    let mut st = e.conn.prepare(
        "SELECT id FROM discovery_runs WHERE (?2 IS NULL OR scope_id=?2) ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let ids = st.query_map(params![limit(p)?, s(p, "scopeId")],
        |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    let items = ids.iter().map(|id| run_row(e, id)).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"items": items}))
}
fn run_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "discovery.run.get", PERM_READ)?;
    reject_unknown(p, &["id"])?;
    run_row(e, &req(p, "id")?)
}

/// Bounded SSH banner probe. Facts are NEVER derived from it:
/// without an SSH client + pinned host key verification, the
/// honest result is unknown/collector_unavailable.
fn probe_banner(ip: IpAddr) -> String {
    let addr = SocketAddr::new(ip, 22);
    match TcpStream::connect_timeout(&addr, Duration::from_millis(1500)) {
        Ok(mut stream) => {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
            let mut buf = [0u8; 128];
            match stream.read(&mut buf) {
                Ok(n) if n > 0 => {
                    let banner = String::from_utf8_lossy(&buf[..n]);
                    let banner: String = banner.chars()
                        .filter(|c| !c.is_control()).take(80).collect();
                    format!("tcp/22 reachable, banner '{banner}'; simulated mode does not collect — use shadow/real scope, facts unknown")
                }
                _ => "tcp/22 reachable, no banner; facts unknown".into(),
            }
        }
        Err(err) => format!("tcp/22 unreachable ({err}); outcome unknown"),
    }
}

/// Vault secrets for a scope (consumer discovery:<scopeId>,
/// bind via vault.bindings.bind); unresolvable refs are never
/// guessed and plaintext never leaves memory. Cap = auth cap.
fn scope_secrets(e: &Engine, scope: &Value) -> Vec<String> {
    let scope_id = scope["id"].as_str().unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for r in scope["credentialRefs"].as_array().cloned().unwrap_or_default() {
        let Some(secret_id) = r.as_str() else { continue };
        if let Ok(bytes) = crate::vault::resolve(e, &crate::vault::ResolveRequest {
            principal: "system:discovery", consumer_type: "discovery",
            consumer_id: scope_id, secret_ref: secret_id, by_name: false,
            lease_id: None, production_integration: false,
        }) {
            if let Ok(pw) = String::from_utf8(bytes.to_vec()) {
                out.push(pw.trim().to_string());
            }
        }
        if out.len() >= MAX_AUTH_ATTEMPTS { break; }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn persist_draft(e: &Engine, ctx: &SessionCtx, scope: &Value, run_id: &str,
    addr_str: &str, mode: &str, collector: &'static str,
    state: &'static str, attempts: i64, message: String, facts: Option<Value>,
) -> (&'static str, &'static str, bool, i64, String, Option<String>) {
    let Some(facts) = facts else {
        return (state, collector, false, attempts, message, None);
    };
    let scope_id = scope["id"].as_str().unwrap_or_default();
    let draft_id = uuid::Uuid::new_v4().to_string();
    let facts_hash = crate::sot::canonical_hash(&facts);
    let inserted = crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO discovery_drafts(id,run_id,scope_id,site_id,address,collector,facts_json,facts_hash,simulated,status,expires_at,created_by,created_at,transport_mode) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,'draft',?9,?10,?11,?12)",
            params![draft_id, run_id, scope_id, scope["siteId"].as_str(),
                    addr_str, collector, facts.to_string(), facts_hash,
                    expiry_days(DRAFT_TTL_DAYS), ctx.username, now_str(), mode])?;
        emit(e, ctx, "discovery.draft.created", &draft_id,
             json!({"state":"draft","address":addr_str,"simulated":false,
                    "transportMode":mode,"collector":collector}));
        Ok(())
    });
    match inserted {
        Ok(()) => ("discovered", collector, false, attempts,
            format!("{message} (mode {mode})"), Some(draft_id)),
        Err(err) => ("unknown", collector, false, attempts,
            format!("facts collected but draft persist failed ({}); outcome unknown",
                    err.message), None),
    }
}

/// Shadow/real collection for one target (#86). Gate first
/// (kill switch / enable flag / capability): a gated target
/// makes NO connection. SSH (pinned host key, fixed command)
/// and SNMPv3 authPriv (fixed OIDs) are the real clients;
/// when a scope carries both, SSH is tried and SNMPv3 is the
/// fallback only if SSH produced no facts. Shadow drafts can
/// never be promoted; real drafts promote via SoD (canary
/// cohort cap enforced at run creation).
#[allow(clippy::too_many_arguments)]
fn real_collect(
    e: &Engine, ctx: &SessionCtx, scope: &Value, run_id: &str,
    collectors: &[Value], addr_str: &str, ip: IpAddr, mode: &str,
) -> (&'static str, &'static str, bool, i64, String, Option<String>) {
    let secrets = scope_secrets(e, scope);
    let ssh = collectors.iter().find(|c| c["kind"].as_str() == Some("ssh"));
    let snmp = collectors.iter().find(|c| c["kind"].as_str() == Some("snmpv3"));
    let mut ssh_result = None;
    if let Some(ssh) = ssh {
        if let Err(msg) = crate::transport::gate(e, "sshDiscovery") {
            ssh_result = Some(("unknown", "ssh-gated", false, 0, msg, None));
        } else {
            let username = ssh["username"].as_str().unwrap_or_default();
            if username.trim().is_empty() {
                ssh_result = Some(("unknown", "ssh", false, 0,
                    "ssh collector username missing in frozen scope; facts unknown".into(), None));
            } else if secrets.is_empty() {
                ssh_result = Some(("unknown", "ssh", false, 0,
                    "no vault credential resolved for discovery:<scopeId> binding; facts unknown".into(), None));
            } else {
                let pin = ssh["hostKeyPins"][addr_str].as_str().unwrap_or_default();
                let outcome = crate::transport::ssh_collect(
                    SocketAddr::new(ip, 22), pin, username, &secrets);
                let r = persist_draft(e, ctx, scope, run_id, addr_str, mode, "ssh",
                    outcome.state, outcome.auth_attempts, outcome.message, outcome.facts);
                if r.0 == "discovered" || snmp.is_none() { return r; }
                ssh_result = Some(r);
            }
        }
        if snmp.is_none() { return ssh_result.unwrap(); }
    }
    let Some(snmp) = snmp else {
        return ssh_result.unwrap_or(("unknown", "none", false, 0,
            "no ssh/snmpv3 collector in frozen scope; outcome unknown".into(), None));
    };
    if let Err(msg) = crate::transport::gate(e, "snmpv3Discovery") {
        return ("unknown", "snmpv3-gated", false, 0, msg, None);
    }
    let (Some(auth), Some(privp)) = (
        crate::snmp::AuthProto::parse(snmp["authProtocol"].as_str().unwrap_or_default()),
        crate::snmp::PrivProto::parse(snmp["privProtocol"].as_str().unwrap_or_default()),
    ) else {
        return ("unknown", "snmpv3", false, 0,
            "snmpv3 auth/priv protocol missing in frozen scope; facts unknown".into(), None);
    };
    if secrets.is_empty() {
        return ("unknown", "snmpv3", false, 0,
            "no vault credential resolved for discovery:<scopeId> binding; facts unknown".into(), None);
    }
    let outcome = crate::snmp::snmp_collect(
        SocketAddr::new(ip, 161), snmp["username"].as_str().unwrap_or_default(),
        auth, privp, &secrets);
    persist_draft(e, ctx, scope, run_id, addr_str, mode, "snmpv3",
        outcome.state, outcome.auth_attempts, outcome.message, outcome.facts)
}

fn run_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "discovery.run.create", PERM_WRITE)?;
    reject_unknown(p, &["scopeId"])?;
    let scope = scope_row(e, &req(p, "scopeId")?)?;
    if scope["status"].as_str() != Some("signed") {
        return Err(ApiError::conflict(
            "scope is not signed/frozen; discovery run refused"));
    }
    // Frozen-scope integrity: document must still hash to the
    // signed hash, signature must still bind signer+time.
    let hash = scope["scopeHash"].as_str().unwrap_or_default();
    if crate::sot::canonical_hash(&scope["scope"]) != hash {
        return Err(ApiError::conflict("scope document tampered since signing; run refused"));
    }
    let expect_sig = crate::crypto::sha256_hex(&format!(
        "discovery-scope-v1:{hash}:{}:{}",
        scope["signedBy"].as_str().unwrap_or_default(),
        scope["signedAt"].as_str().unwrap_or_default()));
    if scope["signature"].as_str() != Some(expect_sig.as_str()) {
        return Err(ApiError::conflict("scope signature invalid; run refused"));
    }
    let addresses: Vec<String> = scope["addresses"].as_array().cloned().unwrap_or_default()
        .iter().filter_map(|v| v.as_str().map(|x| x.to_string())).collect();
    // Canary cohort bound (#86): real-mode discovery is a canary
    // first — at most 8 targets per signed scope; shadow (read-
    // only, non-promotable) may cover the full signed scope.
    if scope["scope"]["transportMode"].as_str() == Some("real") && addresses.len() > 8 {
        return Err(ApiError::validation(
            "real-mode discovery canary cohort is at most 8 targets per scope; split the scope or run shadow first"));
    }
    let collectors = scope["collectors"].as_array().cloned().unwrap_or_default();
    let collector_kinds: Vec<String> = collectors.iter()
        .filter_map(|c| c["kind"].as_str().map(|x| x.to_string())).collect();
    // Frozen transport mode from the signed scope document.
    let transport_mode = scope["scope"]["transportMode"].as_str()
        .unwrap_or("simulated").to_string();
    let run_id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO discovery_runs(id,scope_id,scope_hash,status,total,created_by,created_at,transport_mode) VALUES(?1,?2,?3,'running',?4,?5,?6,?7)",
            params![run_id, scope["id"].as_str(), hash, addresses.len() as i64,
                    ctx.username, now_str(), transport_mode])?;
        emit(e, &ctx, "discovery.run.started", &run_id,
             json!({"state":"running","scopeHash":hash,"total":addresses.len(),"transportMode":transport_mode}));
        Ok(())
    })?;

    let (mut discovered, mut unknown, mut failed) = (0i64, 0i64, 0i64);
    let mut consecutive_failures = 0usize;
    let mut breaker_open = false;
    let mut any_simulated = false;
    for addr_str in &addresses {
        let ip: IpAddr = addr_str.parse().unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
        let (state, transport, simulated, auth_attempts, message, draft_id) =
            if breaker_open {
                unknown += 1;
                ("unknown", "none", false, 0,
                 format!("circuit breaker open after {BREAKER_THRESHOLD} consecutive failures; not attempted, outcome unknown"),
                 None)
            } else if transport_mode != "simulated" {
                let out = real_collect(e, &ctx, &scope, &run_id, &collectors,
                                       addr_str, ip, &transport_mode);
                match out.0 {
                    "discovered" => { discovered += 1; consecutive_failures = 0; }
                    "failed" => { failed += 1; consecutive_failures += 1; }
                    _ => { unknown += 1; consecutive_failures += 1; }
                }
                out
            } else {
                let lab: Option<(String, Option<String>)> = e.conn.query_row(
                    "SELECT facts_json,fault FROM discovery_lab_targets WHERE address=?1",
                    params![addr_str], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                match lab {
                    Some((facts_json, fault)) => {
                        any_simulated = true;
                        match fault.as_deref() {
                            Some("timeout") => {
                                unknown += 1; consecutive_failures += 1;
                                ("unknown", "lab-simulated", true, 1,
                                 "lab-simulated collector timeout; outcome unknown".into(), None)
                            }
                            Some("auth-failed") => {
                                failed += 1; consecutive_failures += 1;
                                ("failed", "lab-simulated", true, MAX_AUTH_ATTEMPTS as i64,
                                 format!("lab-simulated auth failed after {MAX_AUTH_ATTEMPTS} vault-ref attempts (cap)"), None)
                            }
                            Some("hostkey-mismatch") => {
                                failed += 1; consecutive_failures += 1;
                                ("failed", "lab-simulated", true, 0,
                                 "lab-simulated SSH host key does not match OOB pin; refused before auth".into(), None)
                            }
                            _ => {
                                let facts: Value = serde_json::from_str(&facts_json)
                                    .unwrap_or_else(|_| json!({}));
                                let draft_id = uuid::Uuid::new_v4().to_string();
                                let facts_hash = crate::sot::canonical_hash(&facts);
                                let _ = crate::itsm::in_tx(e, |e| {
                                    e.conn.execute(
                                        "INSERT INTO discovery_drafts(id,run_id,scope_id,site_id,address,collector,facts_json,facts_hash,simulated,status,expires_at,created_by,created_at,transport_mode) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1,'draft',?9,?10,?11,'simulated')",
                                        params![draft_id, run_id, scope["id"].as_str(),
                                                scope["siteId"].as_str(), addr_str,
                                                collector_kinds.join("+"), facts.to_string(),
                                                facts_hash, expiry_days(DRAFT_TTL_DAYS),
                                                ctx.username, now_str()])?;
                                    emit(e, &ctx, "discovery.draft.created", &draft_id,
                                         json!({"state":"draft","address":addr_str,"simulated":true}));
                                    Ok(())
                                });
                                discovered += 1; consecutive_failures = 0;
                                ("discovered", "lab-simulated", true, 1,
                                 "lab-simulated typed facts collected; draft pending SoD promotion".into(),
                                 Some(draft_id))
                            }
                        }
                    }
                    None => {
                        // Real target: bounded probe only, facts unknown.
                        unknown += 1; consecutive_failures += 1;
                        let msg = if collector_kinds.iter().any(|k| k == "ssh") {
                            probe_banner(ip)
                        } else {
                            "simulated mode: SNMPv3 not collected; use shadow/real scope for authPriv collection, facts unknown".into()
                        };
                        ("unknown", "real-probe", false, 0, msg, None)
                    }
                }
            };
        if consecutive_failures >= BREAKER_THRESHOLD { breaker_open = true; }
        let _ = e.conn.execute(
            "INSERT INTO discovery_run_targets(run_id,address,state,collector,transport,simulated,auth_attempts,message,draft_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![run_id, addr_str, state, collector_kinds.join("+"), transport,
                    simulated as i64, auth_attempts, message, draft_id]);
    }
    let status = if breaker_open { "partial" }
        else if unknown > 0 || failed > 0 { "partial" } else { "completed" };
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE discovery_runs SET status=?2,discovered=?3,unknown=?4,failed=?5,breaker_open=?6,simulated=?7,finished_at=?8 WHERE id=?1",
            params![run_id, status, discovered, unknown, failed,
                    breaker_open as i64, any_simulated as i64, now_str()])?;
        emit(e, &ctx, "discovery.run.finished", &run_id,
             json!({"state":status,"discovered":discovered,"unknown":unknown,"failed":failed}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "discovery.run.create", &run_id, "success", "");
    run_row(e, &run_id)
}

// ---------------------------------------------------------------- drafts
fn draft_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    let mut d = e.conn.query_row(
        "SELECT id,run_id,scope_id,site_id,address,collector,facts_json,facts_hash,simulated,status,expires_at,promoted_device_id,promoted_by,promoted_at,created_by,created_at,transport_mode FROM discovery_drafts WHERE id=?1",
        params![id], |r| Ok(json!({"id":r.get::<_,String>(0)?,"runId":r.get::<_,String>(1)?,
            "scopeId":r.get::<_,String>(2)?,"siteId":r.get::<_,String>(3)?,
            "address":r.get::<_,String>(4)?,"collector":r.get::<_,String>(5)?,
            "facts":serde_json::from_str::<Value>(&r.get::<_,String>(6)?).unwrap_or(Value::Null),
            "factsHash":r.get::<_,String>(7)?,"simulated":r.get::<_,i64>(8)? != 0,
            "status":r.get::<_,String>(9)?,"expiresAt":r.get::<_,String>(10)?,
            "promotedDeviceId":r.get::<_,Option<String>>(11)?,
            "promotedBy":r.get::<_,Option<String>>(12)?,
            "promotedAt":r.get::<_,Option<String>>(13)?,
            "createdBy":r.get::<_,String>(14)?,"createdAt":r.get::<_,String>(15)?,
            "transportMode":r.get::<_,String>(16)?,
            "shadow":r.get::<_,String>(16)? == "shadow"})))
        .map_err(|_| ApiError::validation(format!("discovery draft not found: {id}")))?;
    if d["status"].as_str() == Some("draft")
        && is_expired(d["expiresAt"].as_str().unwrap_or_default()) {
        let _ = e.conn.execute(
            "UPDATE discovery_drafts SET status='expired' WHERE id=?1 AND status='draft'",
            params![id]);
        d["status"] = json!("expired");
    }
    Ok(d)
}
fn draft_list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "discovery.draft.list", PERM_READ)?;
    reject_unknown(p, &["limit", "status", "runId"])?;
    let mut st = e.conn.prepare(
        "SELECT id FROM discovery_drafts WHERE (?2 IS NULL OR status=?2) AND (?3 IS NULL OR run_id=?3) ORDER BY created_at DESC,id DESC LIMIT ?1")?;
    let ids = st.query_map(params![limit(p)?, s(p, "status"), s(p, "runId")],
        |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    let items = ids.iter().map(|id| draft_row(e, id)).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"items": items}))
}
fn draft_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "discovery.draft.get", PERM_READ)?;
    reject_unknown(p, &["id"])?;
    draft_row(e, &req(p, "id")?)
}
/// Promote draft facts into SoT as a DRAFT device (+ draft
/// interfaces). SoD: promoter != run creator. Expired/rejected/
/// promoted drafts refuse. Never creates active SoT records.
fn draft_promote(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "discovery.draft.promote", PERM_WRITE)?;
    reject_unknown(p, &["id", "confirm"])?;
    if p.get("confirm").and_then(|v| v.as_bool()) != Some(true) {
        return Err(ApiError::validation("confirm:true required to promote draft facts"));
    }
    let draft = draft_row(e, &req(p, "id")?)?;
    if draft["status"].as_str() != Some("draft") {
        return Err(ApiError::conflict(format!(
            "draft is {}; only unexpired draft facts promote", draft["status"])));
    }
    if draft["transportMode"].as_str() == Some("shadow") {
        return Err(ApiError::denied(
            "shadow-mode draft facts can never be promoted; re-run in real mode to collect promotable facts"));
    }
    if draft["createdBy"].as_str() == Some(ctx.username.as_str()) {
        return Err(ApiError::denied(
            "separation of duties: run creator cannot promote their own discovery drafts"));
    }
    let facts = &draft["facts"];
    let hostname = facts["hostname"].as_str()
        .map(|h| h.trim().to_string()).filter(|h| !h.is_empty())
        .unwrap_or_else(|| format!("discovered-{}", draft["address"].as_str().unwrap_or_default()));
    let device = crate::sot::dispatch_as(e, "sot.device.create", &json!({
        "siteId": draft["siteId"], "name": hostname,
        "vendor": facts["vendor"], "model": facts["model"],
        "serial": facts["serial"], "managementIp": draft["address"],
        "status": "draft",
        "description": format!("discovery draft {} (facts {}, simulated={})",
            draft["id"].as_str().unwrap_or_default(),
            draft["factsHash"].as_str().unwrap_or_default(), draft["simulated"]),
    }), ctx.clone())?;
    let device_id = device["id"].as_str().unwrap_or_default().to_string();
    let mut interfaces = Vec::new();
    for iface in facts["interfaces"].as_array().cloned().unwrap_or_default() {
        let created = crate::sot::dispatch_as(e, "sot.interface.create", &json!({
            "deviceId": device_id, "name": iface["name"], "mac": iface["mac"],
            "mtu": iface["mtu"], "enabled": iface["enabled"].as_bool().unwrap_or(true),
            "status": "draft", "description": iface["description"],
        }), ctx.clone());
        match created {
            Ok(v) => interfaces.push(v),
            Err(err) => interfaces.push(json!({"name": iface["name"],
                "error": err.message, "state": "unknown"})),
        }
    }
    let id = draft["id"].as_str().unwrap_or_default().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE discovery_drafts SET status='promoted',promoted_device_id=?2,promoted_by=?3,promoted_at=?4 WHERE id=?1 AND status='draft'",
            params![id, device_id, ctx.username, now_str()])?;
        emit(e, &ctx, "discovery.draft.promoted", &id,
             json!({"state":"promoted","deviceId":device_id}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "discovery.draft.promote", &id, "success", "");
    let mut out = draft_row(e, &id)?;
    out["device"] = device;
    out["interfaces"] = json!(interfaces);
    Ok(out)
}
fn draft_reject(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "discovery.draft.reject", PERM_WRITE)?;
    reject_unknown(p, &["id"])?;
    let draft = draft_row(e, &req(p, "id")?)?;
    if draft["status"].as_str() != Some("draft") {
        return Err(ApiError::conflict(format!("draft is {}", draft["status"])));
    }
    let id = draft["id"].as_str().unwrap_or_default().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE discovery_drafts SET status='rejected' WHERE id=?1 AND status='draft'",
            params![id])?;
        emit(e, &ctx, "discovery.draft.rejected", &id, json!({"state":"rejected"}));
        Ok(())
    })?;
    let _ = e.audit(&ctx.username, "discovery.draft.reject", &id, "success", "");
    draft_row(e, &id)
}

// ---------------------------------------------------------------- RPC
fn status(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "discovery.status", PERM_READ)?;
    reject_unknown(p, &[])?;
    Ok(json!({
        "maxAddresses": MAX_ADDRESSES, "scope": "literal RFC1918/ULA only, signed+frozen hash",
        "collectors": [
            {"kind":"ssh","port":22,"hostKeyPin":"OOB SHA256 required, never TOFU"},
            {"kind":"snmpv3","port":161,"securityLevel":"authPriv only"},
        ],
        "maxAuthAttempts": MAX_AUTH_ATTEMPTS, "credentialRefs": "vault secret ids only",
        "factsOnly": true, "draftTtlDays": DRAFT_TTL_DAYS,
        "promotion": "SoD (promoter != run creator) into SoT draft",
        "breakerThreshold": BREAKER_THRESHOLD,
        "transportMode": "frozen into signed scope (simulated|shadow|real); shadow drafts never promote",
        "transports": [
            {"name":"lab-simulated","simulated":true,"mode":"simulated",
             "note":"seeded lab target, records say simulated:true"},
            {"name":"real-probe","simulated":false,"mode":"simulated",
             "note":"simulated mode, non-lab target: bounded TCP banner probe only, facts unknown"},
            {"name":"ssh","simulated":false,"mode":"shadow|real",
             "note":"real SSH client behind transport enable flag + kill switch; pinned host key, fixed commands"},
            {"name":"snmpv3","simulated":false,"mode":"shadow|real",
             "note":"real SNMPv3 authPriv client (SHA1/256/512 + AES128/256) behind snmpv3Discovery flag + kill switch; fixed OIDs only"},
        ],
        "outOfScope": ["running-config","pcap","snmpv1","snmpv2c","neighbor-crawl",
            "schedule","dns-names","public-addresses","auto-promotion"],
    }))
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "discovery.status" => status(e, p),
        "discovery.scope.create" => scope_create(e, p),
        "discovery.scope.list" => scope_list(e, p),
        "discovery.scope.get" => scope_get(e, p),
        "discovery.scope.sign" => scope_sign(e, p),
        "discovery.labTarget.upsert" => lab_upsert(e, p),
        "discovery.run.create" => run_create(e, p),
        "discovery.run.list" => run_list(e, p),
        "discovery.run.get" => run_get(e, p),
        "discovery.draft.list" => draft_list(e, p),
        "discovery.draft.get" => draft_get(e, p),
        "discovery.draft.promote" => draft_promote(e, p),
        "discovery.draft.reject" => draft_reject(e, p),
        _ => Err(ApiError::validation(format!("unknown discovery method {method}"))),
    }
}
