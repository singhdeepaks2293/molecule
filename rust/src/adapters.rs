//! #83 T3 adapters + NetBox read sync (3/3 agree v2): typed
//! adapter connections (NetBox/Nautobot/GitHub/GitLab/Jira/
//! ServiceNow/AWX/Custom), NOT a generic iPaaS. Invariants:
//! - credentials are vault REFERENCES only (`vaultRef` = secret
//!   id, bound to consumer `adapter:<id>`, resolved at use via
//!   the vault, never stored/returned/logged in plaintext);
//! - SSRF: http/https only, no URL credentials, redirects never
//!   followed, response size capped, pagination `next` must stay
//!   on the configured origin; private/loopback targets and
//!   plaintext http to non-loopback need explicit adapter:admin
//!   flags; link-local/metadata/multicast/unspecified always
//!   refused; hostnames are resolved and every address checked
//!   before each request (residual DNS-rebinding TOCTOU between
//!   check and connect is documented, not hidden);
//! - Custom adapter is HEALTH ONLY in T3 (one configured GET
//!   health path) — no generic request execution;
//! - NetBox sync is READ ONLY: external values land in the SoT
//!   sidecar (`sot_observed_values` source=external) + bindings,
//!   new entities import as `draft`, drift vs desired becomes an
//!   explicit conflict (accept external / keep desired), missing
//!   external objects mark the binding missing — desired state
//!   is never silently overwritten and nothing is written back.

use crate::engine::{now_str, Engine, SessionCtx};
use crate::error::ApiError;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};
use std::net::{IpAddr, ToSocketAddrs};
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

pub const PERM_READ: &str = "adapter:read";
pub const PERM_WRITE: &str = "adapter:write";
pub const PERM_ADMIN: &str = "adapter:admin";

pub struct TypeInfo {
    pub ty: &'static str,
    pub label: &'static str,
    pub capability: &'static str,
    pub health_path: &'static str,
    pub auth_schemes: &'static [&'static str],
    pub default_auth: &'static str,
    pub sync_supported: bool,
    pub description: &'static str,
}
pub const TYPES: &[TypeInfo] = &[
    TypeInfo { ty: "netbox", label: "NetBox", capability: "sot", health_path: "/api/status/",
        auth_schemes: &["token", "bearer"], default_auth: "token", sync_supported: true,
        description: "Source of truth; T3 read sync into local SoT (draft import, drift conflicts, no writeback)." },
    TypeInfo { ty: "nautobot", label: "Nautobot", capability: "sot", health_path: "/api/status/",
        auth_schemes: &["token", "bearer"], default_auth: "token", sync_supported: false,
        description: "Source of truth; connection + health in T3, sync in a later slice." },
    TypeInfo { ty: "netsot", label: "netsot (any vendor SoT)", capability: "sot", health_path: "/health",
        auth_schemes: &["none", "bearer", "api-key", "basic"], default_auth: "none", sync_supported: true,
        description: "#99 netsot canonical API: any-vendor SoT normalized into local SoT (draft import, drift conflicts, provenance, partial-read abort, no writeback)." },
    TypeInfo { ty: "itsm", label: "itsm-bridge (any vendor ITSM)", capability: "ticket", health_path: "/healthz",
        auth_schemes: &["none", "api-key", "bearer", "basic", "token"], default_auth: "api-key", sync_supported: true,
        description: "#100 itsm-bridge canonical API (e.g. http://host:18090, instanceId required): incident/change/approval normalized into external tickets GUI, staged approvals with SoD, gated comment/transition/approval writeback (approval-decide not live-verified). Bridge itself checks X-API-Key." },
    TypeInfo { ty: "github", label: "GitHub", capability: "git", health_path: "/rate_limit",
        auth_schemes: &["bearer"], default_auth: "bearer", sync_supported: false,
        description: "Git provider; connection + health in T3 (mirror/remote later)." },
    TypeInfo { ty: "gitlab", label: "GitLab", capability: "git", health_path: "/api/v4/version",
        auth_schemes: &["private-token", "bearer"], default_auth: "private-token", sync_supported: false,
        description: "Git provider; connection + health in T3 (mirror/remote later)." },
    TypeInfo { ty: "jira", label: "Jira", capability: "ticket", health_path: "/rest/api/3/myself",
        auth_schemes: &["bearer", "basic"], default_auth: "bearer", sync_supported: false,
        description: "Ticketing; connection + health in T3 (outbound ticket-on-event later)." },
    TypeInfo { ty: "servicenow", label: "ServiceNow", capability: "ticket",
        health_path: "/api/now/table/sys_user?sysparm_limit=1",
        auth_schemes: &["bearer", "basic"], default_auth: "bearer", sync_supported: false,
        description: "ITSM; connection + health in T3 (outbound ticket-on-event later)." },
    TypeInfo { ty: "awx", label: "AWX", capability: "execution", health_path: "/api/v2/ping/",
        auth_schemes: &["bearer", "basic"], default_auth: "bearer", sync_supported: false,
        description: "External Ansible AWX; connection + health in T3, job-template launch/poll in T6 (#83)." },
    TypeInfo { ty: "custom", label: "Custom API", capability: "custom", health_path: "/health",
        auth_schemes: &["none", "bearer", "token", "api-key"], default_auth: "none", sync_supported: false,
        description: "Constrained custom endpoint: T3 is health-only (one configured GET path), no generic request execution." },
];
fn type_info(ty: &str) -> Option<&'static TypeInfo> { TYPES.iter().find(|t| t.ty == ty) }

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
    let _ = crate::events::emit_aaa(e, event, "adapter", id, ctx, payload);
}
fn audit(e: &Engine, ctx: &SessionCtx, method: &str, id: &str) {
    let _ = e.audit(&ctx.username, method, id, "success", "");
}
fn limit(p: &Value) -> Result<i64, ApiError> {
    let n = p.get("limit").and_then(|v| v.as_i64()).unwrap_or(100);
    if !(1..=500).contains(&n) { return Err(ApiError::validation("limit must be 1..=500")); }
    Ok(n)
}
fn valid_slug(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64
        && v.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

// ---------------------------------------------------------------- SSRF
#[derive(Clone, Debug)]
pub struct ParsedUrl {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub base_path: String, // "" or "/prefix" (no trailing slash)
    pub normalized: String,
}
impl ParsedUrl {
    fn origin(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        format!("{}://{}:{}", self.scheme, host, self.port)
    }
    fn is_loopback_host(&self) -> bool {
        self.host == "localhost"
            || self.host.parse::<IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false)
    }
}
pub fn parse_base_url(raw: &str) -> Result<ParsedUrl, ApiError> {
    let url = raw.trim();
    if url.is_empty() || url.len() > 512
        || url.chars().any(|c| c.is_control() || c == ' ' || c == '\\') {
        return Err(ApiError::validation("baseUrl invalid"));
    }
    let (scheme, rest) = url.split_once("://")
        .ok_or_else(|| ApiError::validation("baseUrl must start with http:// or https://"))?;
    if scheme != "http" && scheme != "https" {
        return Err(ApiError::validation("baseUrl must use http:// or https://"));
    }
    if rest.contains('@') {
        return Err(ApiError::validation(
            "baseUrl must not contain credentials; use a vault reference (vaultRef)"));
    }
    if rest.contains('?') || rest.contains('#') {
        return Err(ApiError::validation("baseUrl must not contain a query string or fragment"));
    }
    let (hostport, path) = match rest.split_once('/') {
        Some((h, p)) => (h, format!("/{p}")),
        None => (rest, String::new()),
    };
    let base_path = path.trim_end_matches('/').to_string();
    if base_path.split('/').any(|seg| seg == ".." || seg == ".") {
        return Err(ApiError::validation("baseUrl path must not contain . or .. segments"));
    }
    let (host, port) = if let Some(rest6) = hostport.strip_prefix('[') {
        let (h, tail) = rest6.split_once(']')
            .ok_or_else(|| ApiError::validation("baseUrl IPv6 host malformed"))?;
        let port = if tail.is_empty() { None }
            else if let Some(p) = tail.strip_prefix(':') { Some(p) }
            else { return Err(ApiError::validation("baseUrl host malformed")); };
        (h.to_string(), port)
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) =>
                (h.to_string(), Some(p)),
            _ => (hostport.to_string(), None),
        }
    };
    if host.is_empty() {
        return Err(ApiError::validation("baseUrl has no host"));
    }
    let port: u16 = match port {
        Some(p) => p.parse().map_err(|_| ApiError::validation("baseUrl port invalid"))?,
        None => if scheme == "https" { 443 } else { 80 },
    };
    if port == 0 { return Err(ApiError::validation("baseUrl port invalid")); }
    // Host must be an IP literal or a plain DNS name.
    if host.parse::<IpAddr>().is_err() {
        let ok = host.len() <= 253 && host.split('.').all(|label| {
            !label.is_empty() && label.len() <= 63
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && !label.starts_with('-') && !label.ends_with('-')
        });
        if !ok { return Err(ApiError::validation("baseUrl host invalid")); }
    }
    let host_disp = if host.contains(':') { format!("[{host}]") } else { host.clone() };
    let default_port = if scheme == "https" { 443 } else { 80 };
    let normalized = if port == default_port {
        format!("{scheme}://{host_disp}{base_path}")
    } else {
        format!("{scheme}://{host_disp}:{port}{base_path}")
    };
    Ok(ParsedUrl { scheme: scheme.into(), host, port, base_path, normalized })
}

/// Always-refused address classes (no flag can allow these):
/// unspecified, multicast, link-local (incl. cloud metadata
/// 169.254.169.254), broadcast.
fn ip_always_blocked(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_unspecified() || a.is_multicast()
            || a.is_link_local() || a.is_broadcast(),
        IpAddr::V6(a) => a.is_unspecified() || a.is_multicast()
            || a.is_unicast_link_local(),
    }
}
/// Non-public classes that need the explicit allowPrivateNetwork
/// admin flag: loopback, RFC1918/ULA, CGNAT, documentation,
/// reserved/benchmarking ranges.
fn ip_needs_private_flag(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            a.is_loopback() || a.is_private() || a.is_documentation()
                || (o[0] == 100 && (64..=127).contains(&o[1])) // CGNAT
                || o[0] == 0 || o[0] >= 240
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // benchmarking
        }
        IpAddr::V6(a) => a.is_loopback() || a.is_unique_local()
            || a.segments()[..2] == [0x2001, 0x0db8], // documentation
    }
}
/// Policy check for one resolved/literal address.
pub fn check_ip(ip: &IpAddr, allow_private: bool) -> Result<(), ApiError> {
    // IPv6 forms embedding an IPv4 address must not bypass the
    // IPv4 policy (e.g. ::ffff:169.254.169.254, NAT64, 6to4).
    if let IpAddr::V6(a) = ip {
        let s = a.segments();
        let embedded = if s[..5] == [0, 0, 0, 0, 0] && (s[5] == 0xffff || s[5] == 0) {
            Some((s[6], s[7]))
        } else if s[..6] == [0x0064, 0xff9b, 0, 0, 0, 0] {
            Some((s[6], s[7])) // NAT64 well-known prefix
        } else if s[0] == 0x2002 {
            Some((s[1], s[2])) // 6to4
        } else { None };
        if let Some((hi, lo)) = embedded {
            let v4 = IpAddr::from([(hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8]);
            return check_ip(&v4, allow_private);
        }
        if s[..2] == [0x2001, 0x0000] {
            return Err(ApiError::validation(
                "SSRF_REFUSED: Teredo addresses are always refused"));
        }
    }
    if ip_always_blocked(ip) {
        return Err(ApiError::validation(format!(
            "SSRF_REFUSED: {ip} is link-local/multicast/unspecified and always refused")));
    }
    if ip_needs_private_flag(ip) && !allow_private {
        return Err(ApiError::validation(format!(
            "SSRF_REFUSED: {ip} is not a public address; an adapter:admin must set allowPrivateNetwork to reach it")));
    }
    Ok(())
}
/// Validate scheme/address policy. `resolve=false` skips DNS
/// (create-time when the name may not resolve yet from here);
/// request-time always resolves and checks EVERY address.
fn check_url_policy(u: &ParsedUrl, allow_private: bool, allow_insecure: bool,
                    resolve: bool) -> Result<(), ApiError> {
    if u.scheme == "http" && !u.is_loopback_host() && !allow_insecure {
        return Err(ApiError::validation(
            "plaintext http to a non-loopback adapter is refused; use https or an adapter:admin sets allowInsecureHttp"));
    }
    if let Ok(ip) = u.host.parse::<IpAddr>() {
        return check_ip(&ip, allow_private);
    }
    if u.host == "localhost" {
        return check_ip(&IpAddr::from([127, 0, 0, 1]), allow_private);
    }
    if resolve {
        let addrs: Vec<IpAddr> = (u.host.as_str(), u.port).to_socket_addrs()
            .map_err(|_| ApiError::validation(format!("adapter host does not resolve: {}", u.host)))?
            .map(|a| a.ip()).collect();
        if addrs.is_empty() {
            return Err(ApiError::validation(format!("adapter host does not resolve: {}", u.host)));
        }
        for ip in &addrs { check_ip(ip, allow_private)?; }
    }
    Ok(())
}
fn validate_health_path(path: &str) -> Result<String, ApiError> {
    let p = path.trim();
    if p.is_empty() || p.len() > 512 || !p.starts_with('/') || p.starts_with("//")
        || p.contains('\\') || p.contains('#')
        || p.chars().any(|c| c.is_control() || c == ' ')
        || p.split('/').any(|seg| seg == "..") {
        return Err(ApiError::validation(
            "healthPath must be a relative path starting with / (no scheme, host, .. or fragment)"));
    }
    Ok(p.to_string())
}

// ---------------------------------------------------------------- rows
fn adapter_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT id,slug,name,type,capability,base_url,vault_ref,auth_scheme,health_path,allow_private,allow_insecure,enabled,transport,instance_id,auto_create_endpoints,health_status,health_checked_at,health_message,last_sync_at,last_sync_status,version,created_at,created_by,updated_at,updated_by FROM adapters WHERE id=?1 OR slug=?1",
        params![id], |r| Ok(json!({
            "id":r.get::<_,String>(0)?,"slug":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,
            "type":r.get::<_,String>(3)?,"capability":r.get::<_,String>(4)?,
            "baseUrl":r.get::<_,String>(5)?,"vaultRef":r.get::<_,Option<String>>(6)?,
            "authScheme":r.get::<_,String>(7)?,"healthPath":r.get::<_,Option<String>>(8)?,
            "allowPrivateNetwork":r.get::<_,i64>(9)? != 0,
            "allowInsecureHttp":r.get::<_,i64>(10)? != 0,
            "enabled":r.get::<_,i64>(11)? != 0,
            "transport":r.get::<_,String>(12)?,
            "instanceId":r.get::<_,Option<String>>(13)?,
            "autoCreateEndpoints":r.get::<_,i64>(14)? != 0,
            "healthStatus":r.get::<_,String>(15)?,
            "healthCheckedAt":r.get::<_,Option<String>>(16)?,
            "healthMessage":r.get::<_,Option<String>>(17)?,
            "lastSyncAt":r.get::<_,Option<String>>(18)?,
            "lastSyncStatus":r.get::<_,Option<String>>(19)?,
            "version":r.get::<_,i64>(20)?,"createdAt":r.get::<_,String>(21)?,
            "createdBy":r.get::<_,String>(22)?,"updatedAt":r.get::<_,String>(23)?,
            "updatedBy":r.get::<_,String>(24)?})))
        .map_err(|_| ApiError::validation(format!("adapter not found: {id}")))
}
struct AdapterCfg {
    id: String, slug: String, ty: String, base: ParsedUrl,
    vault_ref: Option<String>, auth_scheme: String, health_path: Option<String>,
    allow_private: bool, allow_insecure: bool, enabled: bool, transport: String,
    instance_id: Option<String>, auto_create_endpoints: bool,
}
fn adapter_cfg(e: &Engine, id: &str) -> Result<AdapterCfg, ApiError> {
    let row = adapter_row(e, id)?;
    Ok(AdapterCfg {
        id: row["id"].as_str().unwrap_or_default().into(),
        slug: row["slug"].as_str().unwrap_or_default().into(),
        ty: row["type"].as_str().unwrap_or_default().into(),
        base: parse_base_url(row["baseUrl"].as_str().unwrap_or_default())?,
        vault_ref: row["vaultRef"].as_str().map(|x| x.to_string()),
        auth_scheme: row["authScheme"].as_str().unwrap_or("none").into(),
        health_path: row["healthPath"].as_str().map(|x| x.to_string()),
        allow_private: row["allowPrivateNetwork"].as_bool().unwrap_or(false),
        allow_insecure: row["allowInsecureHttp"].as_bool().unwrap_or(false),
        enabled: row["enabled"].as_bool().unwrap_or(false),
        transport: row["transport"].as_str().unwrap_or("direct").into(),
        instance_id: row["instanceId"].as_str().map(|x| x.to_string()),
        auto_create_endpoints: row["autoCreateEndpoints"].as_bool().unwrap_or(false),
    })
}

// ---------------------------------------------------------------- HTTP
/// One bounded GET. Redirects are never followed (a redirect to
/// an internal address is the classic SSRF hop), body capped,
/// auth header built from the vault-resolved value in memory
/// only. Returns (status, parsed JSON or Null).
fn http_get(e: &Engine, cfg: &AdapterCfg, path_and_query: &str,
            timeout_secs: u64) -> Result<(u16, Value), ApiError> {
    http_request(e, cfg, "GET", path_and_query, None, timeout_secs)
}
fn http_request(e: &Engine, cfg: &AdapterCfg, method: &str, path_and_query: &str,
                body: Option<&Value>, timeout_secs: u64)
    -> Result<(u16, Value), ApiError> {
    let (code, body, _etag) = http_request_h(e, cfg, method, path_and_query, body, timeout_secs, &[])?;
    Ok((code, body))
}
/// Like http_request plus caller headers (If-Match/If-None-Match)
/// and the response ETag (T7 writeback CAS). StatusCode errors
/// lose headers in ureq, so a 412 arrives with etag=None.
fn http_request_h(e: &Engine, cfg: &AdapterCfg, method: &str, path_and_query: &str,
                body: Option<&Value>, timeout_secs: u64,
                extra_headers: &[(String, String)])
    -> Result<(u16, Value, Option<String>), ApiError> {
    check_url_policy(&cfg.base, cfg.allow_private, cfg.allow_insecure, true)?;
    let url = format!("{}{}{}", cfg.base.origin(), cfg.base.base_path, path_and_query);
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .max_redirects(0)
        .build()
        .new_agent();
    let mut headers: Vec<(String, String)> =
        vec![("Accept".into(), "application/json".into())];
    if cfg.auth_scheme != "none" {
        let secret_id = cfg.vault_ref.as_deref().ok_or_else(|| ApiError::validation(
            "adapter has no vaultRef credential configured"))?;
        let bytes = crate::vault::resolve(e, &crate::vault::ResolveRequest {
            principal: "system:adapter",
            consumer_type: "adapter",
            consumer_id: &cfg.id,
            secret_ref: secret_id,
            by_name: false,
            lease_id: None,
            production_integration: false,
        }).map_err(|_| ApiError::validation(
            "adapter credential could not be resolved from the vault (check vaultRef binding)"))?;
        let value = String::from_utf8(bytes.to_vec())
            .map_err(|_| ApiError::validation("adapter credential is not valid UTF-8 text"))?;
        let value = value.trim().to_string();
        headers.push(match cfg.auth_scheme.as_str() {
            "token" => ("Authorization".into(), format!("Token {value}")),
            "bearer" => ("Authorization".into(), format!("Bearer {value}")),
            "private-token" => ("PRIVATE-TOKEN".into(), value),
            "api-key" => ("X-API-Key".into(), value),
            "basic" => {
                use data_encoding::BASE64;
                ("Authorization".into(), format!("Basic {}", BASE64.encode(value.as_bytes())))
            }
            _ => return Err(ApiError::validation("unknown authScheme")),
        });
    }
    headers.extend(extra_headers.iter().cloned());
    let result = if method == "POST" || method == "PATCH" {
        let mut req = if method == "PATCH" { agent.patch(&url) } else { agent.post(&url) }
            .header("Content-Type", "application/json");
        for (k, v) in &headers { req = req.header(k, v); }
        req.send(body.cloned().unwrap_or_else(|| json!({})).to_string().as_str())
    } else {
        let mut req = agent.get(&url);
        for (k, v) in &headers { req = req.header(k, v); }
        req.call()
    };
    match result {
        Ok(mut res) => {
            let status = res.status().as_u16();
            let bytes = res.body_mut().with_config().limit(5 * 1024 * 1024)
                .read_to_vec()
                .map_err(|err| ApiError::validation(format!("adapter response unreadable/too large: {err}")))?;
            let body = if bytes.is_empty() { Value::Null }
                else { serde_json::from_slice(&bytes).unwrap_or(Value::Null) };
            let etag = res.headers().get("etag")
                .and_then(|v| v.to_str().ok()).map(|v| v.to_string());
            Ok((status, body, etag))
        }
        Err(ureq::Error::StatusCode(code)) => Ok((code, Value::Null, None)),
        Err(err) => Err(ApiError::validation(format!("adapter request failed: {err}"))),
    }
}

/// #83 T7: is this adapter a real (enabled + credentialled)
/// NetBox connection? A disabled adapter is explicitly not
/// live: writeback uses the honest lab-simulated transport,
/// never a silent real write.
pub fn netbox_transport(e: &Engine, adapter_id: &str) -> Result<Value, ApiError> {
    let cfg = adapter_cfg(e, adapter_id)?;
    if cfg.ty != "netbox" {
        return Err(ApiError::validation("writeback v1 is NetBox only"));
    }
    let vault_ok = cfg.vault_ref.as_deref().map(|v| !v.trim().is_empty()).unwrap_or(false);
    let real = cfg.enabled && cfg.auth_scheme != "none" && vault_ok;
    let reason = if real { "enabled NetBox adapter with vault credential" }
        else if !cfg.enabled { "adapter disabled" }
        else if cfg.auth_scheme == "none" { "authScheme none: no credential for writeback" }
        else { "no vaultRef credential configured" };
    Ok(json!({"adapterId": cfg.id, "slug": cfg.slug, "enabled": cfg.enabled,
              "authScheme": cfg.auth_scheme, "vaultRefConfigured": vault_ok,
              "real": real, "reason": reason,
              "transport": if real { "netbox-adapter" } else { "lab-simulated" }}))
}
/// GET one NetBox object; returns {status, body, etag}.
pub fn netbox_get_object(e: &Engine, adapter_id: &str, path: &str,
                         if_none_match: Option<&str>) -> Result<Value, ApiError> {
    let cfg = adapter_cfg(e, adapter_id)?;
    let extra: Vec<(String,String)> = if_none_match
        .map(|t| vec![("If-None-Match".into(), t.to_string())]).unwrap_or_default();
    let (code, body, etag) = http_request_h(e, &cfg, "GET", path, None, 30, &extra)?;
    Ok(json!({"status": code, "body": body, "etag": etag}))
}
/// PATCH custom_fields only, with If-Match CAS. Transport error
/// is Err (caller maps to UNKNOWN: the write may have landed).
pub fn netbox_patch_custom_fields(e: &Engine, adapter_id: &str, path: &str,
                                  custom_fields: &Value, if_match: &str)
    -> Result<Value, ApiError> {
    let cfg = adapter_cfg(e, adapter_id)?;
    let (code, body, etag) = http_request_h(e, &cfg, "PATCH", path,
        Some(&json!({"custom_fields": custom_fields})), 30,
        &[("If-Match".into(), if_match.to_string())])?;
    Ok(json!({"status": code, "body": body, "etag": etag}))
}

/// #83 T6 AWX launch + poll through the adapter connection.
/// Returns an outcome object, never Err: launch HTTP refusal is
/// `launch-refused` (nothing launched), transport ambiguity
/// after the launch POST or during polling is `unknown` (a job
/// may exist — never blind retry), terminal job states map to
/// succeeded/failed, poll-budget exhaustion is `unknown`.
pub fn awx_launch_poll(e: &Engine, adapter_id: &str, job_template_id: i64,
                       extra_vars: &Value, poll_attempts: i64,
                       poll_interval_ms: i64) -> Value {
    let cfg = match adapter_cfg(e, adapter_id) {
        Ok(c) if c.ty == "awx" && c.enabled => c,
        Ok(_) => return json!({"outcome":"launch-refused","jobId":Value::Null,
            "jobStatus":"not-launched","polls":0,
            "message":"adapter is not an enabled AWX connection"}),
        Err(err) => return json!({"outcome":"launch-refused","jobId":Value::Null,
            "jobStatus":"not-launched","polls":0,"message":err.message}),
    };
    let launch_path = format!("/api/v2/job_templates/{job_template_id}/launch/");
    let (code, body) = match http_request(e, &cfg, "POST", &launch_path,
            Some(&json!({"extra_vars": extra_vars})), 30) {
        Ok(v) => v,
        Err(err) => return json!({"outcome":"unknown","jobId":Value::Null,
            "jobStatus":"unknown","polls":0,
            "message":format!("launch transport error, job may exist: {}", err.message)}),
    };
    if !(200..300).contains(&(code as i64)) {
        return json!({"outcome":"launch-refused","jobId":Value::Null,
            "jobStatus":"not-launched","polls":0,
            "message":format!("AWX launch HTTP {code}")});
    }
    let job_id = body.get("id").and_then(|v| v.as_i64())
        .or_else(|| body.get("job").and_then(|v| v.as_i64()));
    let Some(job_id) = job_id else {
        return json!({"outcome":"unknown","jobId":Value::Null,
            "jobStatus":"unknown","polls":0,
            "message":"AWX launch response carried no job id"});
    };
    for poll in 1..=poll_attempts {
        if poll > 1 && poll_interval_ms > 0 {
            std::thread::sleep(Duration::from_millis(poll_interval_ms as u64));
        }
        match http_get(e, &cfg, &format!("/api/v2/jobs/{job_id}/"), 30) {
            Ok((200, job)) => {
                let st = job.get("status").and_then(|v| v.as_str())
                    .unwrap_or("unknown").to_string();
                match st.as_str() {
                    "successful" => return json!({"outcome":"succeeded",
                        "jobId":job_id,"jobStatus":st,"polls":poll,"message":""}),
                    "failed" | "error" | "canceled" => return json!({"outcome":"failed",
                        "jobId":job_id,"jobStatus":st,"polls":poll,"message":""}),
                    "new" | "pending" | "waiting" | "running" => continue,
                    _ => return json!({"outcome":"unknown","jobId":job_id,
                        "jobStatus":st,"polls":poll,
                        "message":"unrecognized AWX job status"}),
                }
            }
            Ok((code, _)) => return json!({"outcome":"unknown","jobId":job_id,
                "jobStatus":"unknown","polls":poll,
                "message":format!("AWX poll HTTP {code}")}),
            Err(err) => return json!({"outcome":"unknown","jobId":job_id,
                "jobStatus":"unknown","polls":poll,
                "message":format!("AWX poll transport error: {}", err.message)}),
        }
    }
    json!({"outcome":"unknown","jobId":job_id,"jobStatus":"running",
        "polls":poll_attempts,
        "message":"AWX poll budget exhausted; job may still be running"})
}

// ---------------------------------------------------------------- CRUD
const FIELDS: &[&str] = &["slug", "name", "type", "baseUrl", "vaultRef", "authScheme",
    "healthPath", "allowPrivateNetwork", "allowInsecureHttp", "enabled", "transport", "instanceId", "autoCreateEndpoints", "proxyUrl", "method"];

struct Validated {
    slug: String, name: String, ty: &'static TypeInfo, base: ParsedUrl,
    vault_ref: Option<String>, auth_scheme: String, health_path: Option<String>,
    allow_private: bool, allow_insecure: bool, enabled: bool, transport: String,
    instance_id: Option<String>, auto_create_endpoints: bool,
}
fn validate_input(e: &Engine, ctx: &SessionCtx, p: &Value,
                  existing: Option<&Value>) -> Result<Validated, ApiError> {
    crate::secret_scan::scan_json(p, "adapter")?;
    if let Some(m) = s(p, "method") {
        if m.to_uppercase() != "GET" {
            return Err(ApiError::validation(
                "custom adapter is health-only in T3: only GET health checks, no generic request execution"));
        }
    }
    if s(p, "proxyUrl").map(|x| !x.trim().is_empty()).unwrap_or(false) {
        return Err(ApiError::validation(
            "proxyUrl is not supported in T3 (direct connection only); refusing to silently ignore it"));
    }
    let pick = |k: &str| -> Option<Value> {
        p.get(k).cloned().filter(|v| !v.is_null())
            .or_else(|| existing.and_then(|x| x.get(k).cloned()).filter(|v| !v.is_null()))
    };
    let ty_name = pick("type").and_then(|v| v.as_str().map(|x| x.to_string()))
        .ok_or_else(|| ApiError::validation("type required"))?;
    let ty = type_info(&ty_name).ok_or_else(|| ApiError::validation(format!(
        "type must be one of {}", TYPES.iter().map(|t| t.ty).collect::<Vec<_>>().join("|"))))?;
    if let Some(ex) = existing {
        if ex["type"].as_str() != Some(ty.ty) {
            return Err(ApiError::validation("adapter type is immutable; create a new adapter"));
        }
    }
    let slug = pick("slug").and_then(|v| v.as_str().map(|x| x.to_string()))
        .ok_or_else(|| ApiError::validation("slug required"))?;
    if !valid_slug(&slug) {
        return Err(ApiError::validation("slug must be lowercase slug (a-z0-9-_)"));
    }
    if let Some(ex) = existing {
        if ex["slug"].as_str() != Some(slug.as_str()) {
            return Err(ApiError::validation("adapter slug is immutable"));
        }
    }
    let name = pick("name").and_then(|v| v.as_str().map(|x| x.to_string()))
        .filter(|x| !x.trim().is_empty() && x.len() <= 200)
        .ok_or_else(|| ApiError::validation("name required (max 200)"))?;
    let base_raw = pick("baseUrl").and_then(|v| v.as_str().map(|x| x.to_string()))
        .ok_or_else(|| ApiError::validation("baseUrl required"))?;
    let base = parse_base_url(&base_raw)?;
    let auth_scheme = pick("authScheme").and_then(|v| v.as_str().map(|x| x.to_string()))
        .unwrap_or_else(|| ty.default_auth.into());
    if !ty.auth_schemes.contains(&auth_scheme.as_str()) {
        return Err(ApiError::validation(format!(
            "authScheme for {} must be one of {}", ty.ty, ty.auth_schemes.join("|"))));
    }
    let vault_ref = pick("vaultRef").and_then(|v| v.as_str().map(|x| x.trim().to_string()))
        .filter(|x| !x.is_empty());
    if auth_scheme != "none" && vault_ref.is_none() {
        return Err(ApiError::validation(
            "vaultRef (vault secret id) required for this authScheme; plaintext credentials are never accepted"));
    }
    if let Some(secret_id) = &vault_ref {
        let exists: i64 = e.conn.query_row(
            "SELECT COUNT(*) FROM secrets WHERE id=?1", params![secret_id], |r| r.get(0))?;
        if exists == 0 {
            return Err(ApiError::validation(format!(
                "vaultRef secret '{secret_id}' does not exist; create it via secrets.create first")));
        }
    }
    let health_path = match pick("healthPath").and_then(|v| v.as_str().map(|x| x.to_string()))
        .filter(|x| !x.trim().is_empty()) {
        Some(hp) => Some(validate_health_path(&hp)?),
        None => None,
    };
    let allow_private = pick("allowPrivateNetwork").and_then(|v| v.as_bool()).unwrap_or(false);
    let allow_insecure = pick("allowInsecureHttp").and_then(|v| v.as_bool()).unwrap_or(false);
    let was_private = existing.and_then(|x| x["allowPrivateNetwork"].as_bool()).unwrap_or(false);
    let was_insecure = existing.and_then(|x| x["allowInsecureHttp"].as_bool()).unwrap_or(false);
    if (allow_private && !was_private || allow_insecure && !was_insecure)
        && !ctx.has(PERM_ADMIN) {
        return Err(ApiError::denied(
            "allowPrivateNetwork/allowInsecureHttp require adapter:admin"));
    }
    // Create-time policy: literal/localhost checked always; DNS
    // names checked when they resolve here (request-time re-checks).
    let resolve = base.host.parse::<IpAddr>().is_err() && base.host != "localhost"
        && (base.host.as_str(), base.port).to_socket_addrs().is_ok();
    check_url_policy(&base, allow_private, allow_insecure, resolve)?;
    let enabled = pick("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let transport = pick("transport").and_then(|v| v.as_str().map(|x| x.to_string()))
        .unwrap_or_else(|| "direct".into());
    if !matches!(transport.as_str(), "direct" | "relay") {
        return Err(ApiError::validation("transport must be direct|relay"));
    }
    if transport == "relay" && ty.ty != "netsot" {
        return Err(ApiError::validation(
            "transport=relay is netsot only (#99 typed sot.fetch); other types stay direct"));
    }
    let instance_id = pick("instanceId").and_then(|v| v.as_str().map(|x| x.trim().to_string()))
        .filter(|x| !x.is_empty());
    if ty.ty == "itsm" {
        match &instance_id {
            Some(i) if valid_slug(i) => {}
            _ => return Err(ApiError::validation(
                "instanceId required for itsm (itsm-bridge instance, e.g. pdi-servicenow; lowercase slug)")),
        }
    } else if instance_id.is_some() {
        return Err(ApiError::validation("instanceId is itsm only (#100)"));
    }
    let auto_create_endpoints = pick("autoCreateEndpoints").and_then(|v| v.as_bool()).unwrap_or(false);
    if auto_create_endpoints && !matches!(ty.ty, "netbox" | "netsot") {
        return Err(ApiError::validation("autoCreateEndpoints is netbox/netsot sync only (#105)"));
    }
    Ok(Validated { slug, name, ty, base, vault_ref, auth_scheme, health_path,
                   allow_private, allow_insecure, enabled, transport, instance_id, auto_create_endpoints })
}
fn bind_vault(e: &Engine, ctx: &SessionCtx, adapter_id: &str,
              new_ref: Option<&str>, old_ref: Option<&str>) -> Result<(), ApiError> {
    crate::vault::check_migration_fence(&e.conn)?;
    if let Some(secret_id) = new_ref {
        let bound: i64 = e.conn.query_row(
            "SELECT COUNT(*) FROM secret_bindings WHERE secret_id=?1 AND consumer_type='adapter' AND consumer_id=?2",
            params![secret_id, adapter_id], |r| r.get(0))?;
        if bound == 0 {
            crate::vault::bind(e, &ctx.username, secret_id, "adapter", adapter_id)?;
        }
    }
    if let Some(prev) = old_ref {
        if Some(prev) != new_ref {
            crate::vault::unbind(e, &ctx.username, prev, "adapter", adapter_id)?;
        }
    }
    Ok(())
}
fn create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.create", PERM_WRITE)?;
    reject_unknown(p, FIELDS)?;
    let v = validate_input(e, &ctx, p, None)?;
    let id = uuid::Uuid::new_v4().to_string();
    // Bind the vault ref first: if binding is refused, no adapter
    // row (or created event) is left behind.
    bind_vault(e, &ctx, &id, v.vault_ref.as_deref(), None)?;
    let inserted = crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO adapters(id,slug,name,type,capability,base_url,vault_ref,auth_scheme,health_path,allow_private,allow_insecure,enabled,transport,instance_id,auto_create_endpoints,health_status,version,created_at,created_by,updated_at,updated_by) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,'unknown',1,?16,?17,?16,?17)",
            params![id, v.slug, v.name, v.ty.ty, v.ty.capability, v.base.normalized,
                    v.vault_ref, v.auth_scheme, v.health_path,
                    v.allow_private as i64, v.allow_insecure as i64, v.enabled as i64, v.transport, v.instance_id, v.auto_create_endpoints as i64,
                    now_str(), ctx.username])
            .map_err(|err| if err.to_string().contains("UNIQUE") {
                ApiError::conflict("adapter slug already exists")
            } else { ApiError::from(err) })?;
        emit(e, &ctx, "adapter.created", &id,
             json!({"adapterType": v.ty.ty, "slug": v.slug, "state": "unknown"}));
        Ok(())
    });
    if let Err(err) = inserted {
        if let Some(secret_id) = v.vault_ref.as_deref() {
            let _ = crate::vault::unbind(e, &ctx.username, secret_id, "adapter", &id);
        }
        return Err(err);
    }
    audit(e, &ctx, "adapter.create", &id);
    adapter_row(e, &id)
}
fn update(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.update", PERM_WRITE)?;
    let mut allowed: Vec<&str> = FIELDS.to_vec();
    allowed.extend(["id", "expectedVersion"]);
    reject_unknown(p, &allowed)?;
    let id = req(p, "id")?;
    let cur = adapter_row(e, &id)?;
    let real_id = cur["id"].as_str().unwrap_or_default().to_string();
    if let Some(exp) = p.get("expectedVersion").and_then(|x| x.as_i64()) {
        if cur["version"].as_i64() != Some(exp) {
            return Err(ApiError::conflict("VERSION_CONFLICT: adapter version conflict; re-read"));
        }
    }
    let v = validate_input(e, &ctx, p, Some(&cur))?;
    let old_ref = cur["vaultRef"].as_str().map(|x| x.to_string());
    // Bind the new ref before updating the row, so a refused
    // binding never leaves the row pointing at an unbound secret.
    bind_vault(e, &ctx, &real_id, v.vault_ref.as_deref(), None)?;
    let updated = crate::itsm::in_tx(e, |e| {
        let changed = e.conn.execute(
            "UPDATE adapters SET name=?2,base_url=?3,vault_ref=?4,auth_scheme=?5,health_path=?6,allow_private=?7,allow_insecure=?8,enabled=?9,transport=?10,instance_id=?11,auto_create_endpoints=?12,health_status='unknown',health_message=NULL,version=version+1,updated_at=?13,updated_by=?14 WHERE id=?1 AND version=?15",
            params![real_id, v.name, v.base.normalized, v.vault_ref, v.auth_scheme,
                    v.health_path, v.allow_private as i64, v.allow_insecure as i64,
                    v.enabled as i64, v.transport, v.instance_id, v.auto_create_endpoints as i64, now_str(), ctx.username, cur["version"].as_i64()])?;
        if changed == 0 {
            return Err(ApiError::conflict("VERSION_CONFLICT: adapter version conflict; re-read"));
        }
        emit(e, &ctx, "adapter.updated", &real_id,
             json!({"adapterType": v.ty.ty, "slug": v.slug, "state": "unknown"}));
        Ok(())
    });
    if let Err(err) = updated {
        if v.vault_ref.as_deref() != old_ref.as_deref() {
            if let Some(secret_id) = v.vault_ref.as_deref() {
                let _ = crate::vault::unbind(e, &ctx.username, secret_id, "adapter", &real_id);
            }
        }
        return Err(err);
    }
    // Row now points at the new ref; release the old binding.
    if let Some(prev) = old_ref.as_deref() {
        if Some(prev) != v.vault_ref.as_deref() {
            let _ = crate::vault::unbind(e, &ctx.username, prev, "adapter", &real_id);
        }
    }
    audit(e, &ctx, "adapter.update", &real_id);
    adapter_row(e, &real_id)
}
fn delete(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.delete", PERM_ADMIN)?;
    reject_unknown(p, &["id"])?;
    let cur = adapter_row(e, &req(p, "id")?)?;
    let id = cur["id"].as_str().unwrap_or_default().to_string();
    let old_ref = cur["vaultRef"].as_str().map(|x| x.to_string());
    let webhook_ref = webhook_secret_ref(e, &id);
    crate::itsm::in_tx(e, |e| {
        e.conn.execute("DELETE FROM adapter_webhook_events WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_webhooks WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_sync_crons WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_itsm_triggers WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_itsm_wirings WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_itsm_activities WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_itsm_approvals WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_itsm_tickets WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_conflicts WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_bindings WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_sync_runs WHERE adapter_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapters WHERE id=?1", params![id])?;
        emit(e, &ctx, "adapter.deleted", &id,
             json!({"adapterType": cur["type"], "slug": cur["slug"], "state": "deleted"}));
        Ok(())
    })?;
    if let Some(prev) = old_ref.as_deref() {
        let _ = crate::vault::unbind(e, &ctx.username, prev, "adapter", &id);
    }
    if let Some(prev) = webhook_ref.as_deref() {
        let _ = crate::vault::unbind(e, &ctx.username, prev,
                                      "adapter-webhook", &id);
        let _ = crate::vault::revoke_secret(e, &ctx.username, prev, None);
    }
    audit(e, &ctx, "adapter.delete", &id);
    Ok(json!({"deleted": true, "id": id}))
}

// ---------------------------------------------------------------- health
fn health_check(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.health.check", PERM_WRITE)?;
    reject_unknown(p, &["id"])?;
    let cfg = adapter_cfg(e, &req(p, "id")?)?;
    let ty = type_info(&cfg.ty).unwrap();
    let path = cfg.health_path.clone().unwrap_or_else(|| ty.health_path.into());
    let (status, message) = match http_get(e, &cfg, &path, 10) {
        Ok((code, _)) if (200..300).contains(&(code as i64)) =>
            ("healthy", format!("GET {path} -> {code}")),
        Ok((code, _)) => ("unhealthy", format!("GET {path} -> HTTP {code}")),
        Err(err) => ("unhealthy", err.message.clone()),
    };
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE adapters SET health_status=?2,health_checked_at=?3,health_message=?4,version=version+1,updated_at=?3,updated_by=?5 WHERE id=?1",
            params![cfg.id, status, now_str(), message, ctx.username])?;
        emit(e, &ctx, "adapter.health.checked", &cfg.id,
             json!({"adapterType": cfg.ty, "slug": cfg.slug, "state": status}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.health.check", &cfg.id);
    adapter_row(e, &cfg.id)
}

// ---------------------------------------------------------------- NetBox sync
fn netbox_status(v: &Value) -> Option<String> {
    let raw = v.get("status").and_then(|x| {
        x.as_str().map(|s| s.to_string())
            .or_else(|| x.get("value").and_then(|s| s.as_str()).map(|s| s.to_string()))
    })?;
    Some(match raw.as_str() {
        "active" => "active",
        "maintenance" | "staged" | "planned" => "maintenance",
        "deprecated" | "decommissioning" => "deprecated",
        "retired" | "offline" | "failed" => "retired",
        _ => "draft",
    }.into())
}
fn ext_str(item: &Value, path: &[&str]) -> Option<String> {
    let mut cur = item;
    for k in path { cur = cur.get(k)?; }
    cur.as_str().map(|x| x.trim().to_string()).filter(|x| !x.is_empty())
}
fn ext_id(item: &Value, path: &[&str]) -> Option<String> {
    let mut cur = item;
    for k in path { cur = cur.get(k)?; }
    match cur {
        Value::Number(n) => Some(n.to_string()),
        Value::String(t) if !t.trim().is_empty() => Some(t.trim().into()),
        _ => None,
    }
}
fn strip_len(addr: &str) -> String {
    addr.split('/').next().unwrap_or(addr).trim().to_string()
}
fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() { out.push(c); }
        else if !out.ends_with('-') && !out.is_empty() { out.push('-'); }
    }
    out.trim_matches('-').chars().take(64).collect()
}
fn binding_entity(e: &Engine, adapter_id: &str, kind: &str, external_id: &str)
    -> Option<String> {
    e.conn.query_row(
        "SELECT entity_id FROM adapter_bindings WHERE adapter_id=?1 AND external_type=?2 AND external_id=?3",
        params![adapter_id, kind, external_id], |r| r.get(0)).optional().ok().flatten()
}
fn resolve_ref(e: &Engine, adapter_id: &str, kind: &str, item: &Value, path: &[&str])
    -> Option<String> {
    ext_id(item, path).and_then(|xid| binding_entity(e, adapter_id, kind, &xid))
}

/// Map one NetBox object to SoT desired-field names. FK fields are
/// resolved through bindings; returns None (skip) when a required
/// parent is not imported yet.
fn map_netbox(e: &Engine, adapter_id: &str, kind: &str, item: &Value) -> Option<Map<String, Value>> {
    let mut m = Map::new();
    fn put(m: &mut Map<String, Value>, k: &str, v: Option<Value>) {
        if let Some(v) = v { if !v.is_null() { m.insert(k.into(), v); } }
    }
    let txt = |path: &[&str]| ext_str(item, path).map(Value::String);
    match kind {
        "vrf" => {
            put(&mut m, "name", txt(&["name"]));
            put(&mut m, "rd", txt(&["rd"]));
            put(&mut m, "description", txt(&["description"]));
        }
        "site" => {
            let name = ext_str(item, &["name"])?;
            put(&mut m, "slug", Some(json!(ext_str(item, &["slug"]).unwrap_or_else(|| slugify(&name)))));
            put(&mut m, "name", Some(json!(name)));
            put(&mut m, "region", txt(&["region", "name"]));
            put(&mut m, "description", txt(&["description"]));
        }
        "vlan" => {
            put(&mut m, "siteId", resolve_ref(e, adapter_id, "site", item, &["site", "id"]).map(Value::String));
            if !m.contains_key("siteId") { return None; }
            put(&mut m, "vid", item.get("vid").cloned());
            put(&mut m, "name", txt(&["name"]));
            put(&mut m, "description", txt(&["description"]));
        }
        "device" => {
            put(&mut m, "siteId", resolve_ref(e, adapter_id, "site", item, &["site", "id"]).map(Value::String));
            if !m.contains_key("siteId") { return None; }
            put(&mut m, "name", txt(&["name"]));
            put(&mut m, "role", txt(&["role", "name"]).or_else(|| txt(&["device_role", "name"])));
            put(&mut m, "vendor", txt(&["device_type", "manufacturer", "name"]));
            put(&mut m, "model", txt(&["device_type", "model"]));
            put(&mut m, "serial", txt(&["serial"]));
            put(&mut m, "managementIp", ext_str(item, &["primary_ip4", "address"])
                .or_else(|| ext_str(item, &["primary_ip6", "address"]))
                .map(|a| json!(strip_len(&a))));
            put(&mut m, "description", txt(&["description"]));
        }
        "interface" => {
            put(&mut m, "deviceId", resolve_ref(e, adapter_id, "device", item, &["device", "id"]).map(Value::String));
            if !m.contains_key("deviceId") { return None; }
            put(&mut m, "name", txt(&["name"]));
            put(&mut m, "type", txt(&["type", "value"]).or_else(|| txt(&["type", "label"])));
            put(&mut m, "enabled", item.get("enabled").cloned());
            put(&mut m, "mtu", item.get("mtu").cloned().filter(|v| v.as_i64().map(|n| n >= 68).unwrap_or(false)));
            put(&mut m, "mac", txt(&["mac_address"]));
            put(&mut m, "vlanId", resolve_ref(e, adapter_id, "vlan", item, &["untagged_vlan", "id"]).map(Value::String));
            put(&mut m, "description", txt(&["description"]));
        }
        "prefix" => {
            put(&mut m, "cidr", txt(&["prefix"]));
            put(&mut m, "vrfId", resolve_ref(e, adapter_id, "vrf", item, &["vrf", "id"]).map(Value::String));
            put(&mut m, "siteId", resolve_ref(e, adapter_id, "site", item, &["site", "id"]).map(Value::String));
            put(&mut m, "vlanId", resolve_ref(e, adapter_id, "vlan", item, &["vlan", "id"]).map(Value::String));
            put(&mut m, "role", txt(&["role", "name"]));
            put(&mut m, "description", txt(&["description"]));
        }
        "ip" => {
            put(&mut m, "address", ext_str(item, &["address"]).map(|a| json!(strip_len(&a))));
            put(&mut m, "vrfId", resolve_ref(e, adapter_id, "vrf", item, &["vrf", "id"]).map(Value::String));
            put(&mut m, "interfaceId", resolve_ref(e, adapter_id, "interface", item, &["assigned_object", "id"]).map(Value::String));
            put(&mut m, "deviceId", resolve_ref(e, adapter_id, "device", item, &["assigned_object", "device", "id"]).map(Value::String));
            put(&mut m, "dnsName", txt(&["dns_name"]));
            put(&mut m, "description", txt(&["description"]));
        }
        _ => return None,
    }
    if let Some(st) = netbox_status(item) { m.insert("status".into(), json!(st)); }
    Some(m)
}

/// #99 netsot canonical -> SoT fields. Refs are {entity_type,
/// external_id, natural_key}; resolve via this adapter's bindings,
/// falling back to natural keys for site (slug) / device (name).
fn netsot_ref(e: &Engine, adapter_id: &str, kind: &str, item: &Value, key: &str)
    -> Option<String> {
    let r = item.get(key)?;
    if let Some(xid) = ext_id(r, &["external_id"]) {
        if let Some(id) = binding_entity(e, adapter_id, kind, &xid) { return Some(id); }
    }
    let nk = ext_str(r, &["natural_key"])?;
    let sql = match kind {
        "site" => "SELECT id FROM sot_sites WHERE slug=?1 OR name=?1",
        "device" => "SELECT id FROM sot_devices WHERE name=?1",
        "vlan" => "SELECT id FROM sot_vlans WHERE name=?1",
        _ => return None,
    };
    e.conn.query_row(sql, params![nk], |row| row.get(0)).optional().ok().flatten()
}
fn netsot_external_id(kind: &str, item: &Value) -> Option<String> {
    if let Some(id) = ext_id(item, &["external_id"]) { return Some(id); }
    // Stable natural composite when vendor gives no external id.
    let g = |k: &str| ext_str(item, &[k]);
    match kind {
        "site" => g("slug").or_else(|| g("name")).map(|x| format!("site:{x}")),
        "device" => g("serial").or_else(|| g("name")).map(|x| format!("device:{x}")),
        "interface" => Some(format!("interface:{}:{}",
            item.get("device").and_then(|d| ext_str(d, &["natural_key"])
                .or_else(|| ext_id(d, &["external_id"]))).unwrap_or_default(),
            g("name")?)),
        "vlan" => Some(format!("vlan:{}:{}", g("name").unwrap_or_default(),
            item.get("vid")?.as_i64()?)),
        "prefix" => g("prefix").map(|x| format!("prefix:{x}")),
        "ip" => g("address").map(|x| format!("ip:{x}")),
        _ => None,
    }
}
fn map_netsot(e: &Engine, adapter_id: &str, kind: &str, item: &Value)
    -> Option<Map<String, Value>> {
    let mut m = Map::new();
    fn put(m: &mut Map<String, Value>, k: &str, v: Option<Value>) {
        if let Some(v) = v { if !v.is_null() { m.insert(k.into(), v); } }
    }
    let txt = |k: &str| ext_str(item, &[k]).map(Value::String);
    let refname = |k: &str| item.get(k)
        .and_then(|r| ext_str(r, &["natural_key"])).map(Value::String);
    match kind {
        "site" => {
            let name = ext_str(item, &["name"])?;
            put(&mut m, "slug", Some(json!(ext_str(item, &["slug"])
                .unwrap_or_else(|| slugify(&name)))));
            put(&mut m, "name", Some(json!(name)));
            put(&mut m, "description", txt("description"));
        }
        "vlan" => {
            put(&mut m, "siteId", netsot_ref(e, adapter_id, "site", item, "site").map(Value::String));
            if !m.contains_key("siteId") { return None; }
            put(&mut m, "vid", item.get("vid").cloned());
            put(&mut m, "name", txt("name").or_else(|| item.get("vid")
                .and_then(|v| v.as_i64()).map(|v| json!(format!("vlan-{v}")))));
            put(&mut m, "description", txt("description"));
        }
        "device" => {
            put(&mut m, "siteId", netsot_ref(e, adapter_id, "site", item, "site").map(Value::String));
            if !m.contains_key("siteId") { return None; }
            put(&mut m, "name", txt("name"));
            put(&mut m, "role", refname("role"));
            put(&mut m, "model", refname("device_type"));
            put(&mut m, "serial", txt("serial"));
            put(&mut m, "managementIp", item.get("primary_ip")
                .and_then(|r| ext_str(r, &["natural_key"]))
                .map(|a| json!(strip_len(&a))));
            put(&mut m, "description", txt("description"));
        }
        "interface" => {
            put(&mut m, "deviceId", netsot_ref(e, adapter_id, "device", item, "device").map(Value::String));
            if !m.contains_key("deviceId") { return None; }
            put(&mut m, "name", txt("name"));
            put(&mut m, "type", txt("type"));
            put(&mut m, "enabled", item.get("enabled").cloned());
            put(&mut m, "mtu", item.get("mtu").cloned()
                .filter(|v| v.as_i64().map(|n| n >= 68).unwrap_or(false)));
            put(&mut m, "mac", txt("mac_address"));
            put(&mut m, "vlanId", netsot_ref(e, adapter_id, "vlan", item, "vlan").map(Value::String));
            put(&mut m, "description", txt("description"));
        }
        "prefix" => {
            put(&mut m, "cidr", txt("prefix"));
            put(&mut m, "siteId", netsot_ref(e, adapter_id, "site", item, "site").map(Value::String));
            put(&mut m, "vlanId", netsot_ref(e, adapter_id, "vlan", item, "vlan").map(Value::String));
            put(&mut m, "description", txt("description"));
        }
        "ip" => {
            put(&mut m, "address", ext_str(item, &["address"])
                .map(|a| json!(strip_len(&a))));
            put(&mut m, "interfaceId", netsot_ref(e, adapter_id, "interface", item, "assigned_interface").map(Value::String));
            put(&mut m, "dnsName", txt("dns_name"));
            put(&mut m, "description", txt("description"));
        }
        _ => return None,
    }
    if let Some(st) = netbox_status(item) { m.insert("status".into(), json!(st)); }
    Some(m)
}
fn natural_match(e: &Engine, kind: &str, m: &Map<String, Value>) -> Option<String> {
    let g = |k: &str| m.get(k).and_then(|v| v.as_str()).map(|x| x.to_string());
    let q = |sql: &str, args: Vec<String>| -> Option<String> {
        let refs: Vec<&dyn rusqlite::ToSql> = args.iter().map(|x| x as &dyn rusqlite::ToSql).collect();
        e.conn.query_row(sql, refs.as_slice(), |r| r.get::<_, String>(0)).optional().ok().flatten()
    };
    match kind {
        "site" => q("SELECT id FROM sot_sites WHERE slug=?1", vec![g("slug")?]),
        "vrf" => q("SELECT id FROM sot_vrfs WHERE name=?1", vec![g("name")?]),
        "device" => g("serial")
            .and_then(|serial| q("SELECT id FROM sot_devices WHERE serial=?1", vec![serial]))
            .or_else(|| q("SELECT id FROM sot_devices WHERE site_id=?1 AND name=?2",
                          vec![g("siteId")?, g("name")?])),
        "vlan" => q("SELECT id FROM sot_vlans WHERE site_id=?1 AND vid=?2",
                    vec![g("siteId")?, m.get("vid")?.as_i64()?.to_string()]),
        "interface" => q("SELECT id FROM sot_interfaces WHERE device_id=?1 AND name=?2",
                         vec![g("deviceId")?, g("name")?]),
        "prefix" => {
            let cidr = crate::sot::parse_cidr(&g("cidr")?).ok()?.2;
            q("SELECT id FROM sot_prefixes WHERE cidr=?1 AND COALESCE(vrf_id,'')=?2",
              vec![cidr, g("vrfId").unwrap_or_default()])
        }
        "ip" => q("SELECT id FROM sot_ip_addresses WHERE address=?1 AND COALESCE(vrf_id,'')=?2",
                  vec![g("address")?, g("vrfId").unwrap_or_default()]),
        _ => None,
    }
}
fn sidecar(e: &Engine, ctx: &SessionCtx, adapter: &AdapterCfg, kind: &str,
           entity_id: &str, external_id: &str, field: &str, value: &Value)
    -> Result<(), ApiError> {
    let source_system = format!("adapter:{}", adapter.slug);
    let hash = crate::crypto::sha256_hex(&value.to_string());
    e.conn.execute(
        "INSERT INTO sot_observed_values(id,entity_type,entity_id,field,value_json,source,source_system,external_id,seen_at,recorded_by,hash) VALUES(?1,?2,?3,?4,?5,'external',?6,?7,?8,?9,?10)",
        params![uuid::Uuid::new_v4().to_string(), kind, entity_id, field, value.to_string(),
                source_system, external_id, now_str(), ctx.username, hash])?;
    e.conn.execute(
        "INSERT INTO sot_field_provenance(id,entity_type,entity_id,field,source,source_system,external_id,authority,last_seen_hash,updated_at,updated_by) VALUES(?1,?2,?3,?4,'external',?5,?6,'desired',?7,?8,?9) \
         ON CONFLICT(entity_type,entity_id,field,source,source_system) DO UPDATE SET external_id=excluded.external_id,last_seen_hash=excluded.last_seen_hash,updated_at=excluded.updated_at,updated_by=excluded.updated_by",
        params![uuid::Uuid::new_v4().to_string(), kind, entity_id, field, source_system,
                external_id, hash, now_str(), ctx.username])?;
    Ok(())
}
fn fetch_pages(e: &Engine, cfg: &AdapterCfg, first_path: &str)
    -> Result<Vec<Value>, ApiError> {
    let mut items = Vec::new();
    let mut path = format!("{first_path}?limit=200");
    for _page in 0..50 {
        let (code, body) = http_get(e, cfg, &path, 30)?;
        if !(200..300).contains(&(code as i64)) {
            return Err(ApiError::validation(format!(
                "NetBox GET {first_path} -> HTTP {code}")));
        }
        let results = body.get("results").and_then(|v| v.as_array()).cloned()
            .ok_or_else(|| ApiError::validation(format!(
                "NetBox GET {first_path}: response has no results[] (not a NetBox API?)")))?;
        items.extend(results);
        if items.len() > 10_000 {
            return Err(ApiError::validation("NetBox sync item cap exceeded (10000)"));
        }
        match body.get("next").and_then(|v| v.as_str()).filter(|x| !x.is_empty()) {
            None => return Ok(items),
            Some(next) => {
                // Pagination must stay on the configured origin.
                let (next_base, next_query) = match next.split_once('?') {
                    Some((b, q)) => (b, Some(q)),
                    None => (next, None),
                };
                let parsed = parse_base_url(next_base)?;
                if parsed.origin() != cfg.base.origin() {
                    return Err(ApiError::validation(
                        "SSRF_REFUSED: NetBox pagination next URL leaves the configured origin"));
                }
                // Keep the exact path (incl. trailing slash).
                let after_origin = next_base
                    .strip_prefix(&format!("{}://", parsed.scheme))
                    .and_then(|rest| rest.split_once('/').map(|(_, p)| format!("/{p}")))
                    .unwrap_or_else(|| "/".into());
                let full = format!("{}{}", after_origin,
                    next_query.map(|q| format!("?{q}")).unwrap_or_default());
                path = full.strip_prefix(&cfg.base.base_path)
                    .map(|x| x.to_string())
                    .filter(|x| x.starts_with('/'))
                    .ok_or_else(|| ApiError::validation(
                        "NetBox pagination next URL outside configured base path"))?;
            }
        }
    }
    Err(ApiError::validation("NetBox pagination page cap exceeded (50)"))
}


/// #99 netsot GET via configured transport. relay = typed
/// sot.fetch op (fail-closed, NO direct fallback); direct =
/// existing engine HTTP (lab transport).
fn netsot_get(e: &Engine, cfg: &AdapterCfg, path: &str, timeout: u64)
    -> Result<(u16, Value), ApiError> {
    if cfg.transport != "relay" {
        return http_get(e, cfg, path, timeout);
    }
    check_url_policy(&cfg.base, cfg.allow_private, cfg.allow_insecure, true)?;
    let credential = if cfg.auth_scheme == "none" { Value::Null } else {
        let secret_id = cfg.vault_ref.as_deref().ok_or_else(|| ApiError::validation(
            "adapter has no vaultRef credential configured"))?;
        let bytes = crate::vault::resolve(e, &crate::vault::ResolveRequest {
            principal: "system:adapter", consumer_type: "adapter",
            consumer_id: &cfg.id, secret_ref: secret_id, by_name: false,
            lease_id: None, production_integration: false,
        }).map_err(|_| ApiError::validation(
            "adapter credential could not be resolved from the vault"))?;
        json!(String::from_utf8(bytes.to_vec())
            .map_err(|_| ApiError::validation("adapter credential is not UTF-8"))?
            .trim().to_string())
    };
    let op = json!({"op": "sot.fetch",
        "baseUrl": format!("{}{}", cfg.base.origin(), cfg.base.base_path),
        "path": path, "authScheme": cfg.auth_scheme,
        "credential": credential,
        "allowPrivateNetwork": cfg.allow_private,
        "allowInsecureHttp": cfg.allow_insecure,
        "timeoutS": timeout});
    let facts = e.relay.lock()
        .map_err(|_| ApiError::unsupported("relay supervisor lock poisoned"))?
        .sot_fetch(e, op)?;
    let status = facts.get("status").and_then(|v| v.as_u64())
        .ok_or_else(|| ApiError::validation("relay sot.fetch facts missing status"))?;
    Ok((status as u16, facts.get("body").cloned().unwrap_or(Value::Null)))
}

fn sync_adapter(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.sync", PERM_WRITE)?;
    reject_unknown(p, &["id"])?;
    let cfg = adapter_cfg(e, &req(p, "id")?)?;
    if cfg.ty != "netbox" && cfg.ty != "netsot" && cfg.ty != "itsm" {
        return Err(ApiError::validation(format!(
            "sync is not supported for {} (NetBox + netsot SoT sync, itsm-bridge ticket sync; health/connection only for other types)", cfg.ty)));
    }
    if cfg.ty != "itsm" && !ctx.has("sot:write") {
        return Err(ApiError::denied("adapter.sync requires sot:write (draft import)"));
    }
    if !cfg.enabled {
        return Err(ApiError::validation("adapter is disabled; enable it before sync"));
    }
    if cfg.ty == "itsm" {
        return sync_itsm(e, &ctx, &cfg);
    }
    let run_id = uuid::Uuid::new_v4().to_string();
    e.conn.execute(
        "INSERT INTO adapter_sync_runs(id,adapter_id,status,counts_json,started_by,started_at) VALUES(?1,?2,'running','{}',?3,?4)",
        params![run_id, cfg.id, ctx.username, now_str()])?;
    let finish = |e: &Engine, status: &str, counts: &Value, error: Option<&str>|
        -> Result<Value, ApiError> {
        crate::itsm::in_tx(e, |e| {
            e.conn.execute(
                "UPDATE adapter_sync_runs SET status=?2,counts_json=?3,error=?4,finished_at=?5 WHERE id=?1",
                params![run_id, status, counts.to_string(), error, now_str()])?;
            e.conn.execute(
                "UPDATE adapters SET last_sync_at=?2,last_sync_status=?3,version=version+1,updated_at=?2,updated_by=?4 WHERE id=?1",
                params![cfg.id, now_str(), status, ctx.username])?;
            emit(e, &ctx,
                 if status == "completed" { "adapter.sync.completed" } else { "adapter.sync.failed" },
                 &cfg.id, json!({"adapterType": cfg.ty, "slug": cfg.slug, "state": status}));
            Ok(())
        })?;
        audit(e, &ctx, "adapter.sync", &cfg.id);
        Ok(json!({"id": run_id, "adapterId": cfg.id, "status": status,
                  "counts": counts, "error": error}))
    };
    // Fetch everything first: a fetch failure changes nothing and
    // never marks bindings missing.
    let mut vendor = cfg.ty.clone();
    let mut fetched: Vec<(&str, Vec<Value>)> = Vec::new();
    if cfg.ty == "netsot" {
        // #99: vendor identity from /health (best effort, honest
        // fallback = "netsot"); entities fetched ALL before any
        // write, completeness != complete aborts (partial reads
        // never reconcile/import).
        if let Ok((200, h)) = netsot_get(e, &cfg, "/health", 10) {
            for k in ["registry_id", "product", "vendor", "instance_id", "adapter"] {
                if let Some(v) = h.get("adapter").and_then(|a| a.get(k))
                    .and_then(|v| v.as_str()).filter(|x| !x.is_empty()) {
                    vendor = v.to_string(); break;
                }
            }
        }
        const NETSOT: &[(&str, &str)] = &[
            ("site", "site"), ("vlan", "vlan"), ("device", "device"),
            ("interface", "interface"), ("prefix", "prefix"), ("ip", "ipaddress"),
        ];
        for (kind, entity) in NETSOT {
            let path = format!("/entities/{entity}?limit=1000");
            match netsot_get(e, &cfg, &path, 30) {
                Ok((200, body)) => {
                    let completeness = body.get("completeness")
                        .and_then(|v| v.as_str()).unwrap_or("unknown");
                    if completeness != "complete" {
                        return finish(e, "failed", &json!({"seen": 0,
                            "source": "netsot", "transport": cfg.transport, "vendor": vendor}),
                            Some(&format!("netsot {entity} completeness={completeness}: partial read aborted, nothing imported")));
                    }
                    match body.get("items").and_then(|v| v.as_array()).cloned() {
                        Some(items) if items.len() <= 10_000 => fetched.push((kind, items)),
                        _ => return finish(e, "failed", &json!({"seen": 0,
                            "source": "netsot", "transport": cfg.transport, "vendor": vendor}),
                            Some(&format!("netsot {entity}: items[] missing or over cap"))),
                    }
                }
                Ok((code, _)) => return finish(e, "failed", &json!({"seen": 0,
                    "source": "netsot", "transport": cfg.transport, "vendor": vendor}),
                    Some(&format!("netsot GET {path} -> HTTP {code}"))),
                Err(err) => return finish(e, "failed", &json!({"seen": 0,
                    "source": "netsot", "transport": cfg.transport, "vendor": vendor}), Some(&err.message)),
            }
        }
    } else {
        const ENDPOINTS: &[(&str, &str)] = &[
            ("vrf", "/api/ipam/vrfs/"), ("site", "/api/dcim/sites/"),
            ("vlan", "/api/ipam/vlans/"), ("device", "/api/dcim/devices/"),
            ("interface", "/api/dcim/interfaces/"), ("prefix", "/api/ipam/prefixes/"),
            ("ip", "/api/ipam/ip-addresses/"),
        ];
        for (kind, path) in ENDPOINTS {
            match fetch_pages(e, &cfg, path) {
                Ok(items) => fetched.push((kind, items)),
                Err(err) => {
                    return finish(e, "failed", &json!({"seen": 0}), Some(&err.message));
                }
            }
        }
    }
    let (mut seen, mut created, mut matched, mut conflicts, mut skipped) = (0, 0, 0, 0, 0);
    let mut errors: Vec<String> = Vec::new();
    let mut seen_bindings: Vec<String> = Vec::new();
    for (kind, items) in &fetched {
        for item in items {
            seen += 1;
            let external_id = if cfg.ty == "netsot" {
                netsot_external_id(kind, item)
            } else { ext_id(item, &["id"]) };
            let Some(external_id) = external_id else {
                skipped += 1; continue;
            };
            let Some(fields) = (if cfg.ty == "netsot" { map_netsot(e, &cfg.id, kind, item) } else { map_netbox(e, &cfg.id, kind, item) }) else {
                skipped += 1;
                if errors.len() < 20 {
                    errors.push(format!("{kind} {external_id}: parent not imported, skipped"));
                }
                continue;
            };
            // Resolve entity: binding -> natural match -> draft create.
            let mut entity_id = binding_entity(e, &cfg.id, kind, &external_id);
            let mut is_new = false;
            if entity_id.is_none() {
                entity_id = natural_match(e, kind, &fields);
                if entity_id.is_some() { matched += 1; }
            }
            if entity_id.is_none() {
                let mut create_params = Value::Object(fields.clone());
                create_params["status"] = json!("draft");
                match crate::sot::dispatch_as(e, &format!("sot.{kind}.create"),
                                              &create_params, ctx.clone()) {
                    Ok(row) => {
                        entity_id = row["id"].as_str().map(|x| x.to_string());
                        created += 1; is_new = true;
                    }
                    Err(err) => {
                        skipped += 1;
                        if errors.len() < 20 {
                            errors.push(format!("{kind} {external_id}: {}", err.message));
                        }
                        continue;
                    }
                }
            }
            let Some(entity_id) = entity_id else { skipped += 1; continue; };
            let desired = match crate::sot::dispatch_as(
                e, &format!("sot.{kind}.get"), &json!({"id": entity_id}), ctx.clone()) {
                Ok(row) => row,
                Err(_) => { skipped += 1; continue; }
            };
            let ext_hash = crate::sot::canonical_hash(item);
            let binding_id = uuid::Uuid::new_v4().to_string();
            let apply = crate::itsm::in_tx(e, |e| {
                e.conn.execute(
                    "INSERT INTO adapter_bindings(id,adapter_id,entity_type,entity_id,external_type,external_id,external_hash,state,last_seen_at,created_at,updated_at) VALUES(?1,?2,?3,?4,?3,?5,?6,'active',?7,?7,?7) \
                     ON CONFLICT(adapter_id,external_type,external_id) DO UPDATE SET entity_id=excluded.entity_id,external_hash=excluded.external_hash,state='active',last_seen_at=excluded.last_seen_at,updated_at=excluded.updated_at",
                    params![binding_id, cfg.id, kind, entity_id, external_id, ext_hash, now_str()])?;
                let bid: String = e.conn.query_row(
                    "SELECT id FROM adapter_bindings WHERE adapter_id=?1 AND external_type=?2 AND external_id=?3",
                    params![cfg.id, kind, external_id], |r| r.get(0))?;
                seen_bindings.push(bid);
                // #99 M0 source-scoped custom fields: netsot
                // custom_fields land ONLY in observed/provenance
                // sidecar as custom.<key> (source adapter:<slug>);
                // Molecule desired customFields are never touched.
                if cfg.ty == "netsot" {
                    if let Some(cf) = item.get("custom_fields").and_then(|v| v.as_object()) {
                        for (k, v) in cf {
                            if !v.is_null() {
                                sidecar(e, &ctx, &cfg, kind, &entity_id,
                                        &external_id, &format!("custom.{k}"), v)?;
                            }
                        }
                    }
                }
                for (field, value) in &fields {
                    sidecar(e, &ctx, &cfg, kind, &entity_id, &external_id, field, value)?;
                    let desired_v = desired.get(field).cloned().unwrap_or(Value::Null);
                    let drift = &desired_v != value
                        && !(field == "status" && desired_v.as_str() == Some("draft"));
                    if drift && !is_new {
                        conflicts += 1;
                        e.conn.execute(
                            "INSERT INTO adapter_conflicts(id,adapter_id,entity_type,entity_id,field,desired_json,external_json,status,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,'open',?8,?8) \
                             ON CONFLICT(adapter_id,entity_type,entity_id,field) WHERE status='open' DO UPDATE SET desired_json=excluded.desired_json,external_json=excluded.external_json,updated_at=excluded.updated_at",
                            params![uuid::Uuid::new_v4().to_string(), cfg.id, kind, entity_id,
                                    field, desired_v.to_string(), value.to_string(), now_str()])?;
                    } else {
                        // In sync again: close any open conflict.
                        e.conn.execute(
                            "UPDATE adapter_conflicts SET status='resolved',resolution='in-sync',resolved_at=?5,updated_at=?5 WHERE adapter_id=?1 AND entity_type=?2 AND entity_id=?3 AND field=?4 AND status='open'",
                            params![cfg.id, kind, entity_id, field, now_str()])?;
                    }
                }
                Ok(())
            });
            if let Err(err) = apply {
                skipped += 1;
                if errors.len() < 20 {
                    errors.push(format!("{kind} {external_id}: {}", err.message));
                }
            }
        }
    }
    // Missing: active bindings not seen in this complete sync.
    let mut missing = 0;
    {
        let mut st = e.conn.prepare(
            "SELECT id FROM adapter_bindings WHERE adapter_id=?1 AND state='active'")?;
        let ids: Vec<String> = st.query_map(params![cfg.id], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(st);
        for bid in ids {
            if !seen_bindings.contains(&bid) {
                e.conn.execute(
                    "UPDATE adapter_bindings SET state='missing',updated_at=?2 WHERE id=?1",
                    params![bid, now_str()])?;
                missing += 1;
            }
        }
    }
    // #105: optional NetBox/netsot auto-create CI+Relay endpoints
    // for every SoT device with a management IP (dedupe by IP,
    // no credential profile; operator applies shared profile in
    // Discovery bulk import if wanted).
    let mut auto_endpoints = json!(null);
    if cfg.auto_create_endpoints {
        let mut st = e.conn.prepare(
            "SELECT name,vendor,management_ip FROM sot_devices WHERE management_ip IS NOT NULL AND management_ip != '' ORDER BY name LIMIT 1024")?;
        let devs: Vec<Value> = st.query_map([], |r| Ok(json!({
            "hostname": r.get::<_,String>(0)?, "vendor": r.get::<_,Option<String>>(1)?,
            "ip": r.get::<_,String>(2)?}))).map_err(ApiError::from)?
            .collect::<Result<Vec<_>,_>>().map_err(ApiError::from)?;
        drop(st);
        if !devs.is_empty() {
            auto_endpoints = crate::discovery::bulk_import_devices(e, &ctx, &devs, &json!({}))
                .unwrap_or_else(|err| json!({"error": err.message}));
        } else { auto_endpoints = json!({"devices": 0}); }
    }
    finish(e, "completed", &json!({"source": cfg.ty, "vendor": vendor, "autoEndpoints": auto_endpoints,
        "seen": seen, "createdDraft": created,
        "matched": matched, "conflicts": conflicts, "missing": missing,
        "skipped": skipped, "errors": errors}), None)
}


// ---------------------------------------------------------------- #100 itsm-bridge
/// External ITSM mirror. Molecule is authority for local staged
/// approvals (SoD + audit); itsm-bridge/vendor stays authority
/// for the external ticket. Sync never creates/overwrites native
/// ITSM records. Writeback is gated: explicit writeback=true +
/// enabled adapter + vault credential; dryRun previews via the
/// bridge. Approval-decide writeback is NOT live-verified.
fn itsm_instance(cfg: &AdapterCfg) -> Result<String, ApiError> {
    cfg.instance_id.clone().filter(|x| valid_slug(x))
        .ok_or_else(|| ApiError::validation("itsm adapter has no valid instanceId"))
}
fn person_str(v: &Value, k: &str) -> Option<String> {
    let o = v.get(k)?;
    if let Some(t) = o.as_str() { return Some(t.to_string()); }
    ["display", "username", "email", "account_id", "sys_id"].iter()
        .find_map(|f| ext_str(o, &[f]))
}
fn rich_str(v: &Value, k: &str) -> Option<String> {
    let o = v.get(k)?;
    o.as_str().map(|x| x.to_string())
        .or_else(|| ext_str(o, &["body"]))
}
fn itsm_ticket_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT id,adapter_id,entity_type,external_id,number,title,description,status,vendor_status,priority,impact,urgency,category,requester,assignee,assignment_group,approval_state,stage,subject_external_id,subject_entity,planned_start,planned_end,risk,change_type,custom_fields_json,state,version,first_seen_at,last_seen_at,updated_at FROM adapter_itsm_tickets WHERE id=?1",
        params![id], |r| Ok(json!({
            "id":r.get::<_,String>(0)?,"adapterId":r.get::<_,String>(1)?,
            "entityType":r.get::<_,String>(2)?,"externalId":r.get::<_,String>(3)?,
            "number":r.get::<_,Option<String>>(4)?,"title":r.get::<_,Option<String>>(5)?,
            "description":r.get::<_,Option<String>>(6)?,"status":r.get::<_,Option<String>>(7)?,
            "vendorStatus":r.get::<_,Option<String>>(8)?,"priority":r.get::<_,Option<i64>>(9)?,
            "impact":r.get::<_,Option<i64>>(10)?,"urgency":r.get::<_,Option<i64>>(11)?,
            "category":r.get::<_,Option<String>>(12)?,"requester":r.get::<_,Option<String>>(13)?,
            "assignee":r.get::<_,Option<String>>(14)?,"assignmentGroup":r.get::<_,Option<String>>(15)?,
            "approvalState":r.get::<_,Option<String>>(16)?,"stage":r.get::<_,Option<String>>(17)?,
            "subjectExternalId":r.get::<_,Option<String>>(18)?,"subjectEntity":r.get::<_,Option<String>>(19)?,
            "plannedStart":r.get::<_,Option<String>>(20)?,"plannedEnd":r.get::<_,Option<String>>(21)?,
            "risk":r.get::<_,Option<String>>(22)?,"changeType":r.get::<_,Option<String>>(23)?,
            "customFields":serde_json::from_str::<Value>(&r.get::<_,String>(24)?).unwrap_or(json!({})),
            "state":r.get::<_,String>(25)?,"version":r.get::<_,i64>(26)?,
            "firstSeenAt":r.get::<_,String>(27)?,"lastSeenAt":r.get::<_,String>(28)?,
            "updatedAt":r.get::<_,String>(29)?,
            "source":"itsm-bridge","verificationState":"approval-decide-not-live-verified"})))
        .map_err(|_| ApiError::validation(format!("itsm ticket not found: {id}")))
}
fn sync_itsm(e: &Engine, ctx: &SessionCtx, cfg: &AdapterCfg) -> Result<Value, ApiError> {
    let instance = itsm_instance(cfg)?;
    let run_id = uuid::Uuid::new_v4().to_string();
    e.conn.execute(
        "INSERT INTO adapter_sync_runs(id,adapter_id,status,counts_json,started_by,started_at) VALUES(?1,?2,'running','{}',?3,?4)",
        params![run_id, cfg.id, ctx.username, now_str()])?;
    let finish = |e: &Engine, status: &str, counts: &Value, error: Option<&str>|
        -> Result<Value, ApiError> {
        crate::itsm::in_tx(e, |e| {
            e.conn.execute("UPDATE adapter_sync_runs SET status=?2,counts_json=?3,error=?4,finished_at=?5 WHERE id=?1",
                params![run_id, status, counts.to_string(), error, now_str()])?;
            e.conn.execute("UPDATE adapters SET last_sync_at=?2,last_sync_status=?3,version=version+1,updated_at=?2,updated_by=?4 WHERE id=?1",
                params![cfg.id, now_str(), status, ctx.username])?;
            emit(e, ctx, if status == "completed" { "adapter.sync.completed" } else { "adapter.sync.failed" },
                 &cfg.id, json!({"adapterType": cfg.ty, "slug": cfg.slug, "state": status}));
            Ok(())
        })?;
        audit(e, ctx, "adapter.sync", &cfg.id);
        Ok(json!({"id": run_id, "adapterId": cfg.id, "status": status,
                  "counts": counts, "error": error}))
    };
    // Fetch ALL entities (paginated, #101) before any write:
    // partial read aborts, nothing imported, nothing marked
    // missing (netsot rule). Page size 200, offset walk until a
    // short page; per-entity cap 10000 (fail, never truncate).
    let mut fetched: Vec<(&str, Vec<Value>)> = Vec::new();
    for entity in ["incident", "change", "approval"] {
        let mut items: Vec<Value> = Vec::new();
        let mut offset = 0usize;
        loop {
            let path = format!("/v1/instances/{instance}/{entity}?limit=200&offset={offset}");
            match http_get(e, cfg, &path, 30) {
                Ok((200, body)) => match body.get("records").and_then(|v| v.as_array()).cloned() {
                    Some(page) => {
                        let page_len = page.len();
                        items.extend(page);
                        if items.len() > 10_000 {
                            return finish(e, "failed",
                                &json!({"seen":0,"source":"itsm-bridge","instance":instance}),
                                Some(&format!("itsm-bridge {entity}: over cap 10000")));
                        }
                        if page_len < 200 { break; }
                        offset += 200;
                    }
                    None => return finish(e, "failed",
                        &json!({"seen":0,"source":"itsm-bridge","instance":instance}),
                        Some(&format!("itsm-bridge {entity}: records[] missing"))),
                },
                Ok((code, _)) => return finish(e, "failed",
                    &json!({"seen":0,"source":"itsm-bridge","instance":instance}),
                    Some(&format!("itsm-bridge GET {entity} offset={offset} -> HTTP {code}"))),
                Err(err) => return finish(e, "failed",
                    &json!({"seen":0,"source":"itsm-bridge","instance":instance}), Some(&err.message)),
            }
        }
        fetched.push((entity, items));
    }
    // #101: ONE transaction for every upsert + missing marking
    // (was per-row tx: slow enough to blow the web proxy budget
    // on large mirrors). Seen ids in a HashSet for missing check.
    let (seen, created, updated, skipped, missing) = crate::itsm::in_tx(e, |e| {
        let (mut seen, mut created, mut updated, mut skipped) = (0, 0, 0, 0);
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (entity, items) in &fetched {
            for item in items {
                seen += 1;
                let Some(external_id) = ext_id(item, &["external_id"])
                    .or_else(|| ext_id(item, &["number"])) else { skipped += 1; continue; };
                let hash = crate::sot::canonical_hash(item);
                let existing: Option<(String, Option<String>)> = e.conn.query_row(
                    "SELECT id,external_hash FROM adapter_itsm_tickets WHERE adapter_id=?1 AND entity_type=?2 AND external_id=?3",
                    params![cfg.id, entity, external_id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                let tid = existing.as_ref().map(|x| x.0.clone())
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                if existing.is_none() { created += 1; }
                else if existing.as_ref().and_then(|x| x.1.clone()).as_deref() != Some(hash.as_str()) { updated += 1; }
                seen_ids.insert(tid.clone());
                let cf = item.get("custom_fields").cloned().unwrap_or_else(|| json!({}));
                e.conn.execute(
                    "INSERT INTO adapter_itsm_tickets(id,adapter_id,entity_type,external_id,number,title,description,status,vendor_status,priority,impact,urgency,category,requester,assignee,assignment_group,approval_state,stage,subject_external_id,subject_entity,planned_start,planned_end,risk,change_type,custom_fields_json,canonical_json,external_hash,state,version,first_seen_at,last_seen_at,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,'active',1,?28,?28,?28,?28) \
                     ON CONFLICT(adapter_id,entity_type,external_id) DO UPDATE SET number=excluded.number,title=excluded.title,description=excluded.description,status=excluded.status,vendor_status=excluded.vendor_status,priority=excluded.priority,impact=excluded.impact,urgency=excluded.urgency,category=excluded.category,requester=excluded.requester,assignee=excluded.assignee,assignment_group=excluded.assignment_group,approval_state=excluded.approval_state,stage=excluded.stage,subject_external_id=excluded.subject_external_id,subject_entity=excluded.subject_entity,planned_start=excluded.planned_start,planned_end=excluded.planned_end,risk=excluded.risk,change_type=excluded.change_type,custom_fields_json=excluded.custom_fields_json,canonical_json=excluded.canonical_json,external_hash=excluded.external_hash,state='active',version=version+1,last_seen_at=excluded.last_seen_at,updated_at=excluded.updated_at",
                    params![tid, cfg.id, entity, external_id,
                        ext_str(item, &["number"]), ext_str(item, &["title"]),
                        rich_str(item, "description"), ext_str(item, &["status"]),
                        ext_str(item, &["vendor_status"]),
                        item.get("priority").and_then(|v| v.as_i64()),
                        item.get("impact").and_then(|v| v.as_i64()),
                        item.get("urgency").and_then(|v| v.as_i64()),
                        ext_str(item, &["category"]), person_str(item, "requester"),
                        person_str(item, "assignee"),
                        item.get("assignment_group").and_then(|g| ext_str(g, &["name"])
                            .or_else(|| g.as_str().map(|x| x.to_string()))),
                        ext_str(item, &["approval_state"]), ext_str(item, &["stage"]),
                        ext_str(item, &["subject_external_id"]), ext_str(item, &["subject_entity"]),
                        ext_str(item, &["planned_start"]), ext_str(item, &["planned_end"]),
                        ext_str(item, &["risk"]), ext_str(item, &["change_type"]),
                        cf.to_string(), item.to_string(), hash, now_str()])?;
            }
        }
        let mut missing = 0;
        let ids: Vec<String> = {
            let mut st = e.conn.prepare(
                "SELECT id FROM adapter_itsm_tickets WHERE adapter_id=?1 AND state='active'")?;
            let rows = st.query_map(params![cfg.id], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };
        for tid in ids {
            if !seen_ids.contains(&tid) {
                e.conn.execute("UPDATE adapter_itsm_tickets SET state='missing',updated_at=?2 WHERE id=?1",
                    params![tid, now_str()])?;
                missing += 1;
            }
        }
        Ok((seen, created, updated, skipped, missing))
    })?;
    // #101: poll evaluation — implement-window triggers are
    // created (idempotent) and close-loop is checked after every
    // successful sync. Evaluation failure never rewrites the sync
    // result; it is reported in counts honestly.
    let mut counts = json!({"source":"itsm-bridge","instance":instance,
        "seen":seen,"created":created,"updated":updated,"missing":missing,"skipped":skipped});
    match evaluate_itsm_triggers(e, ctx, Some(&cfg.id)) {
        Ok(ev) => {
            counts["triggersCreated"] = ev["created"].clone();
            counts["closeLoopClosed"] = ev["closed"].clone();
        }
        Err(err) => { counts["triggersError"] = json!(err.message); }
    }
    finish(e, "completed", &counts, None)
}

/// Stage map: local staged-approval stage -> bridge canonical
/// target_status. Change: assess/authorize/scheduled (+implement/
/// review/closed/cancelled). Incident: ack->assigned,
/// in-progress->in_progress, resolve->resolved (+on_hold/closed/
/// cancelled). Unknown stage/entity fails closed.
fn itsm_stage_target(entity: &str, stage: &str) -> Option<&'static str> {
    Some(match (entity, stage) {
        ("change", "assess") => "assess",
        ("change", "authorize") => "authorize",
        ("change", "scheduled") => "scheduled",
        ("change", "implement") => "implement",
        ("change", "review") => "review",
        ("change", "closed") => "closed",
        ("change", "cancelled") => "cancelled",
        ("incident", "ack") => "assigned",
        ("incident", "in-progress") | ("incident", "in_progress") => "in_progress",
        ("incident", "resolve") => "resolved",
        ("incident", "on-hold") | ("incident", "on_hold") => "on_hold",
        ("incident", "closed") => "closed",
        ("incident", "cancelled") => "cancelled",
        _ => return None,
    })
}
fn itsm_writeback_gate(cfg: &AdapterCfg) -> Result<(), ApiError> {
    if !cfg.enabled {
        return Err(ApiError::validation("writeback refused: adapter disabled"));
    }
    if cfg.auth_scheme == "none" || cfg.vault_ref.as_deref().unwrap_or("").is_empty() {
        return Err(ApiError::validation(
            "writeback refused: no vault credential (authScheme none / no vaultRef)"));
    }
    Ok(())
}
fn itsm_post(e: &Engine, cfg: &AdapterCfg, path: &str, body: &Value)
    -> (String, String) {
    // (writeback_state, detail); transport error = unknown (may
    // have landed, never blind-retry), HTTP refusal = failed.
    match http_request(e, cfg, "POST", path, Some(body), 30) {
        Ok((code, _)) if (200..300).contains(&(code as i64)) =>
            (if body.get("dry_run").and_then(|v| v.as_bool()) == Some(true)
                { "dry-run".into() } else { "sent".into() },
             format!("itsm-bridge POST {path} -> {code}")),
        Ok((code, _)) => ("failed".into(), format!("itsm-bridge POST {path} -> HTTP {code}")),
        Err(err) => ("unknown".into(),
            format!("itsm-bridge POST {path} transport error, may have landed: {}", err.message)),
    }
}
fn itsm_stage_request(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.itsm.stage.request", PERM_WRITE)?;
    reject_unknown(p, &["ticketId", "stage", "reason"])?;
    crate::secret_scan::scan_json(p, "adapter.itsm.stage.request")?;
    let ticket = itsm_ticket_row(e, &req(p, "ticketId")?)?;
    let stage = req(p, "stage")?;
    let entity = ticket["entityType"].as_str().unwrap_or_default();
    let target = itsm_stage_target(entity, &stage).ok_or_else(|| ApiError::validation(
        format!("stage '{stage}' not allowed for {entity} (change: assess|authorize|scheduled|implement|review|closed|cancelled; incident: ack|in-progress|resolve|on-hold|closed|cancelled)")))?;
    if ticket["state"].as_str() != Some("active") {
        return Err(ApiError::conflict("ticket is missing externally; re-sync before staging"));
    }
    let pending: i64 = e.conn.query_row(
        "SELECT COUNT(*) FROM adapter_itsm_approvals WHERE ticket_id=?1 AND state='pending'",
        params![ticket["id"].as_str()], |r| r.get(0))?;
    if pending > 0 {
        return Err(ApiError::conflict("a staged approval is already pending for this ticket"));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let reason = s(p, "reason").unwrap_or_default();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO adapter_itsm_approvals(id,adapter_id,ticket_id,stage,state,requested_by,requested_at,reason,created_at,updated_at) VALUES(?1,?2,?3,?4,'pending',?5,?6,?7,?6,?6)",
            params![id, ticket["adapterId"].as_str(), ticket["id"].as_str(), stage,
                    ctx.username, now_str(), reason])?;
        emit(e, &ctx, "adapter.itsm.stage.requested", ticket["adapterId"].as_str().unwrap_or_default(),
             json!({"state":"pending","stage":stage,"targetStatus":target,
                    "entityType":entity,"number":ticket["number"]}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.itsm.stage.request", ticket["adapterId"].as_str().unwrap_or_default());
    Ok(json!({"id":id,"ticketId":ticket["id"],"stage":stage,"targetStatus":target,
              "state":"pending","requestedBy":ctx.username}))
}
fn itsm_stage_decide(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.itsm.stage.decide", PERM_READ)?;
    if !ctx.has("spine:approve") && !ctx.has(PERM_ADMIN) {
        return Err(ApiError::denied(
            "adapter.itsm.stage.decide requires spine:approve or adapter:admin"));
    }
    reject_unknown(p, &["approvalId", "decision", "reason", "writeback", "dryRun"])?;
    crate::secret_scan::scan_json(p, "adapter.itsm.stage.decide")?;
    let decision = req(p, "decision")?;
    if !matches!(decision.as_str(), "approved" | "rejected") {
        return Err(ApiError::validation("decision must be approved|rejected"));
    }
    let approval_id = req(p, "approvalId")?;
    let row: Option<(String, String, String, String, String)> = e.conn.query_row(
        "SELECT adapter_id,ticket_id,stage,state,requested_by FROM adapter_itsm_approvals WHERE id=?1",
        params![approval_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .optional()?;
    let Some((adapter_id, ticket_id, stage, state, requested_by)) = row else {
        return Err(ApiError::validation(format!("staged approval not found: {approval_id}")));
    };
    if state != "pending" {
        return Err(ApiError::conflict(format!("staged approval is {state}")));
    }
    if requested_by == ctx.username {
        return Err(ApiError::denied(
            "separation of duties: requester cannot decide their own staged approval"));
    }
    let ticket = itsm_ticket_row(e, &ticket_id)?;
    let entity = ticket["entityType"].as_str().unwrap_or_default().to_string();
    let target = itsm_stage_target(&entity, &stage)
        .ok_or_else(|| ApiError::validation("staged stage no longer valid"))?;
    let writeback = p.get("writeback").and_then(|v| v.as_bool()).unwrap_or(false);
    let dry_run = p.get("dryRun").and_then(|v| v.as_bool()).unwrap_or(false);
    let (mut wb_state, mut wb_detail) = ("local-only".to_string(),
        "recorded locally only; external status unchanged until writeback/sync".to_string());
    if decision == "approved" && writeback {
        let cfg = adapter_cfg(e, &adapter_id)?;
        itsm_writeback_gate(&cfg)?;
        let instance = itsm_instance(&cfg)?;
        let path = format!("/v1/instances/{instance}/{entity}/{}/transition",
            ticket["externalId"].as_str().unwrap_or_default());
        let (st, detail) = itsm_post(e, &cfg, &path,
            &json!({"target_status": target, "dry_run": dry_run}));
        wb_state = st; wb_detail = detail;
    }
    let reason = s(p, "reason").unwrap_or_default();
    crate::itsm::in_tx(e, |e| {
        let changed = e.conn.execute(
            "UPDATE adapter_itsm_approvals SET state=?2,decided_by=?3,decided_at=?4,decision_reason=?5,writeback_state=?6,writeback_detail=?7,updated_at=?4 WHERE id=?1 AND state='pending'",
            params![approval_id, decision, ctx.username, now_str(), reason, wb_state, wb_detail])?;
        if changed == 0 {
            return Err(ApiError::conflict("staged approval already decided"));
        }
        if decision == "approved" && wb_state == "sent" {
            e.conn.execute(
                "UPDATE adapter_itsm_tickets SET status=?2,version=version+1,updated_at=?3 WHERE id=?1",
                params![ticket_id, target, now_str()])?;
        }
        emit(e, &ctx, "adapter.itsm.stage.decided", &adapter_id,
             json!({"state":decision,"stage":stage,"targetStatus":target,
                    "writebackState":wb_state,"entityType":entity,"number":ticket["number"]}));
        if wb_state != "local-only" {
            emit(e, &ctx, "adapter.itsm.writeback", &adapter_id,
                 json!({"state":wb_state,"kind":"transition","stage":stage}));
        }
        Ok(())
    })?;
    audit(e, &ctx, "adapter.itsm.stage.decide", &adapter_id);
    Ok(json!({"id":approval_id,"ticketId":ticket_id,"stage":stage,"targetStatus":target,
              "state":decision,"decidedBy":ctx.username,
              "writebackState":wb_state,"writebackDetail":wb_detail}))
}
fn itsm_comment(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.itsm.comment", PERM_WRITE)?;
    reject_unknown(p, &["ticketId", "body", "visibility", "writeback", "dryRun"])?;
    crate::secret_scan::scan_json(p, "adapter.itsm.comment")?;
    let body = req(p, "body")?;
    if body.len() > 8000 {
        return Err(ApiError::validation("comment body max 8000 chars"));
    }
    let visibility = s(p, "visibility").unwrap_or_else(|| "internal".into());
    if !matches!(visibility.as_str(), "internal" | "public") {
        return Err(ApiError::validation("visibility must be internal|public"));
    }
    let ticket = itsm_ticket_row(e, &req(p, "ticketId")?)?;
    let adapter_id = ticket["adapterId"].as_str().unwrap_or_default().to_string();
    let writeback = p.get("writeback").and_then(|v| v.as_bool()).unwrap_or(false);
    let dry_run = p.get("dryRun").and_then(|v| v.as_bool()).unwrap_or(false);
    let (mut wb_state, mut wb_detail) = ("local-only".to_string(),
        "recorded locally only".to_string());
    if writeback {
        let cfg = adapter_cfg(e, &adapter_id)?;
        itsm_writeback_gate(&cfg)?;
        let instance = itsm_instance(&cfg)?;
        let path = format!("/v1/instances/{instance}/{}/{}/comments",
            ticket["entityType"].as_str().unwrap_or_default(),
            ticket["externalId"].as_str().unwrap_or_default());
        let (st, detail) = itsm_post(e, &cfg, &path,
            &json!({"body": body, "visibility": visibility, "dry_run": dry_run}));
        wb_state = st; wb_detail = detail;
    }
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO adapter_itsm_activities(id,adapter_id,ticket_id,kind,actor,body,visibility,writeback_state,writeback_detail,created_at) VALUES(?1,?2,?3,'comment',?4,?5,?6,?7,?8,?9)",
            params![id, adapter_id, ticket["id"].as_str(), ctx.username, body,
                    visibility, wb_state, wb_detail, now_str()])?;
        if wb_state != "local-only" {
            emit(e, &ctx, "adapter.itsm.writeback", &adapter_id,
                 json!({"state":wb_state,"kind":"comment"}));
        }
        Ok(())
    })?;
    audit(e, &ctx, "adapter.itsm.comment", &adapter_id);
    Ok(json!({"id":id,"ticketId":ticket["id"],"writebackState":wb_state,
              "writebackDetail":wb_detail}))
}
fn itsm_approval_decide(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    // External approval decide via itsm-bridge. NOT live-verified:
    // labelled in response, GUI and docs; dryRun previews first.
    let ctx = require(e, p, "adapter.itsm.approval.decide", PERM_READ)?;
    if !ctx.has("spine:approve") && !ctx.has(PERM_ADMIN) {
        return Err(ApiError::denied(
            "adapter.itsm.approval.decide requires spine:approve or adapter:admin"));
    }
    reject_unknown(p, &["ticketId", "decision", "comments", "dryRun"])?;
    crate::secret_scan::scan_json(p, "adapter.itsm.approval.decide")?;
    let decision = req(p, "decision")?;
    if !matches!(decision.as_str(), "approved" | "rejected") {
        return Err(ApiError::validation("decision must be approved|rejected"));
    }
    let ticket = itsm_ticket_row(e, &req(p, "ticketId")?)?;
    if ticket["entityType"].as_str() != Some("approval") {
        return Err(ApiError::validation("ticketId must be an imported approval record"));
    }
    let subject_entity = ticket["subjectEntity"].as_str().unwrap_or("change").to_string();
    let subject_id = ticket["subjectExternalId"].as_str()
        .ok_or_else(|| ApiError::validation(
            "approval record has no subject_external_id; cannot decide via bridge"))?
        .to_string();
    let adapter_id = ticket["adapterId"].as_str().unwrap_or_default().to_string();
    let cfg = adapter_cfg(e, &adapter_id)?;
    itsm_writeback_gate(&cfg)?;
    let instance = itsm_instance(&cfg)?;
    let dry_run = p.get("dryRun").and_then(|v| v.as_bool()).unwrap_or(false);
    let path = format!("/v1/instances/{instance}/{subject_entity}/{subject_id}/approvals/{}/decide",
        ticket["externalId"].as_str().unwrap_or_default());
    let (wb_state, wb_detail) = itsm_post(e, &cfg, &path,
        &json!({"decision": decision, "comments": s(p, "comments"), "dry_run": dry_run}));
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO adapter_itsm_activities(id,adapter_id,ticket_id,kind,actor,body,visibility,writeback_state,writeback_detail,created_at) VALUES(?1,?2,?3,'approval-decide',?4,?5,'internal',?6,?7,?8)",
            params![id, adapter_id, ticket["id"].as_str(), ctx.username,
                    format!("{decision}: {}", s(p, "comments").unwrap_or_default()),
                    wb_state, wb_detail, now_str()])?;
        emit(e, &ctx, "adapter.itsm.writeback", &adapter_id,
             json!({"state":wb_state,"kind":"approval-decide",
                    "verificationState":"not-live-verified"}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.itsm.approval.decide", &adapter_id);
    Ok(json!({"id":id,"ticketId":ticket["id"],"decision":decision,
              "writebackState":wb_state,"writebackDetail":wb_detail,
              "verificationState":"approval-decide-not-live-verified"}))
}

// ---------------------------------------------------------------- #101 auto-trigger
/// ITSM auto-trigger: an enabled wiring watches mirrored tickets
/// (one ticket, or every ticket of an entity type on the adapter).
/// When a ticket is in `implement` inside its planned window,
/// evaluation (on sync poll + adapter.itsm.trigger.tick) creates
/// ONE trigger per wiring:ticket:planned_start (idempotent).
/// A second user approves (SoD vs wiring creator; spine:approve
/// or adapter:admin, plus workflow:manage because approving
/// starts the workflow with the decider's session). Close-loop
/// (auto-close the external ticket after the workflow completes)
/// and comment writeback are per-wiring opt-ins, DEFAULT OFF:
/// with close_loop=0 the external ticket is never auto-closed.
fn wiring_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT id,adapter_id,ticket_id,entity_type,workflow_definition_id,script_name,input_json,enabled,close_loop,comment_writeback,created_by,created_at,updated_at FROM adapter_itsm_wirings WHERE id=?1",
        params![id], |r| Ok(json!({
            "id":r.get::<_,String>(0)?,"adapterId":r.get::<_,String>(1)?,
            "ticketId":r.get::<_,Option<String>>(2)?,"entityType":r.get::<_,String>(3)?,
            "workflowDefinitionId":r.get::<_,String>(4)?,"scriptName":r.get::<_,Option<String>>(5)?,
            "input":serde_json::from_str::<Value>(&r.get::<_,String>(6)?).unwrap_or(json!({})),
            "enabled":r.get::<_,i64>(7)? != 0,"closeLoop":r.get::<_,i64>(8)? != 0,
            "commentWriteback":r.get::<_,i64>(9)? != 0,"createdBy":r.get::<_,String>(10)?,
            "createdAt":r.get::<_,String>(11)?,"updatedAt":r.get::<_,String>(12)?})))
        .map_err(|_| ApiError::validation(format!("itsm wiring not found: {id}")))
}
fn trigger_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT t.id,t.wiring_id,t.ticket_id,t.adapter_id,t.idempotency_key,t.state,t.workflow_instance_id,t.decided_by,t.decided_at,t.detail,t.created_at,t.updated_at,k.number,k.entity_type,k.external_id,w.workflow_definition_id,w.close_loop,w.comment_writeback,w.created_by FROM adapter_itsm_triggers t LEFT JOIN adapter_itsm_tickets k ON k.id=t.ticket_id LEFT JOIN adapter_itsm_wirings w ON w.id=t.wiring_id WHERE t.id=?1",
        params![id], |r| Ok(json!({
            "id":r.get::<_,String>(0)?,"wiringId":r.get::<_,String>(1)?,
            "ticketId":r.get::<_,String>(2)?,"adapterId":r.get::<_,String>(3)?,
            "idempotencyKey":r.get::<_,String>(4)?,"state":r.get::<_,String>(5)?,
            "workflowInstanceId":r.get::<_,Option<String>>(6)?,
            "decidedBy":r.get::<_,Option<String>>(7)?,"decidedAt":r.get::<_,Option<String>>(8)?,
            "detail":r.get::<_,String>(9)?,"createdAt":r.get::<_,String>(10)?,
            "updatedAt":r.get::<_,String>(11)?,"ticketNumber":r.get::<_,Option<String>>(12)?,
            "entityType":r.get::<_,Option<String>>(13)?,"externalId":r.get::<_,Option<String>>(14)?,
            "workflowDefinitionId":r.get::<_,Option<String>>(15)?,
            "closeLoop":r.get::<_,Option<i64>>(16)?.unwrap_or(0) != 0,
            "commentWriteback":r.get::<_,Option<i64>>(17)?.unwrap_or(0) != 0,
            "wiringCreatedBy":r.get::<_,Option<String>>(18)?})))
        .map_err(|_| ApiError::validation(format!("itsm trigger not found: {id}")))
}
/// Planned window timestamps arrive canonical (RFC 3339) from
/// itsm-bridge; ServiceNow-style naive "YYYY-MM-DD HH:MM:SS" is
/// read as UTC. Unparseable = None (caller fails closed).
fn parse_planned(raw: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let t = raw.trim();
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(t) {
        return Some(dt.with_timezone(&chrono::Utc));
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d"] {
        if let Ok(nd) = chrono::NaiveDateTime::parse_from_str(t, fmt) {
            return Some(nd.and_utc());
        }
        if fmt == "%Y-%m-%d" {
            if let Ok(d) = chrono::NaiveDate::parse_from_str(t, fmt) {
                return Some(d.and_hms_opt(0, 0, 0)?.and_utc());
            }
        }
    }
    None
}
fn in_implement_window(status: Option<&str>, stage: Option<&str>,
                       planned_start: Option<&str>, planned_end: Option<&str>,
                       now: chrono::DateTime<chrono::Utc>) -> bool {
    let implement = [status, stage].iter().flatten()
        .any(|v| v.trim().eq_ignore_ascii_case("implement"));
    if !implement { return false; }
    // No planned_start: fire on implement. A planned_end that has
    // already passed still closes the window; unparseable bounds
    // fail closed (never fire on a window we cannot read).
    if let Some(start) = planned_start.filter(|x| !x.trim().is_empty()) {
        match parse_planned(start) {
            Some(t) if t <= now => {}
            _ => return false,
        }
    }
    if let Some(end) = planned_end.filter(|x| !x.trim().is_empty()) {
        match parse_planned(end) {
            Some(t) if t >= now => {}
            _ => return false,
        }
    }
    true
}
/// Detail is " | "-joined segments; replace the segment with the
/// given prefix (e.g. "close-loop:") so retries do not grow it.
fn detail_segment(detail: &str, prefix: &str, segment: &str) -> String {
    let mut parts: Vec<String> = detail.split(" | ")
        .filter(|p| !p.trim().is_empty() && !p.trim_start().starts_with(prefix))
        .map(|p| p.to_string()).collect();
    parts.push(segment.to_string());
    parts.join(" | ")
}
fn itsm_wiring_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.itsm.wiring.create", PERM_WRITE)?;
    reject_unknown(p, &["adapterId", "ticketId", "entityType", "workflowDefinitionId",
                        "scriptName", "input", "enabled", "closeLoop", "commentWriteback"])?;
    crate::secret_scan::scan_json(p, "adapter.itsm.wiring.create")?;
    let adapter = adapter_row(e, &req(p, "adapterId")?)?;
    if adapter["type"].as_str() != Some("itsm") {
        return Err(ApiError::validation("wiring adapter must be type itsm (itsm-bridge)"));
    }
    let adapter_id = adapter["id"].as_str().unwrap_or_default().to_string();
    let definition_id = req(p, "workflowDefinitionId")?;
    let def_enabled: Option<i64> = e.conn.query_row(
        "SELECT enabled FROM workflow_definitions WHERE id=?1 ORDER BY version DESC LIMIT 1",
        params![definition_id], |r| r.get(0)).optional()?;
    match def_enabled {
        None => return Err(ApiError::validation(format!(
            "workflow definition not found: {definition_id}"))),
        Some(0) => return Err(ApiError::validation(format!(
            "workflow definition '{definition_id}' is disabled"))),
        _ => {}
    }
    let ticket_id = s(p, "ticketId").filter(|x| !x.trim().is_empty());
    let mut entity_type = s(p, "entityType").unwrap_or_else(|| "change".into());
    if let Some(tid) = &ticket_id {
        let ticket = itsm_ticket_row(e, tid)?;
        if ticket["adapterId"].as_str() != Some(adapter_id.as_str()) {
            return Err(ApiError::validation("ticketId belongs to a different adapter"));
        }
        let ticket_entity = ticket["entityType"].as_str().unwrap_or_default().to_string();
        if s(p, "entityType").is_some() && entity_type != ticket_entity {
            return Err(ApiError::validation(
                "entityType does not match the selected ticket"));
        }
        entity_type = ticket_entity;
    }
    if !matches!(entity_type.as_str(), "incident" | "change" | "approval") {
        return Err(ApiError::validation("entityType must be incident|change|approval"));
    }
    let script_name = s(p, "scriptName").filter(|x| !x.trim().is_empty());
    if script_name.as_deref().map(|x| x.len() > 200).unwrap_or(false) {
        return Err(ApiError::validation("scriptName max 200 chars"));
    }
    let input = p.get("input").cloned().unwrap_or_else(|| json!({}));
    if !input.is_object() {
        return Err(ApiError::validation("input must be a JSON object"));
    }
    let enabled = p.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    // Default OFF, always: auto-close and comment writeback are
    // explicit opt-ins, never implied by creating a wiring.
    let close_loop = p.get("closeLoop").and_then(|v| v.as_bool()).unwrap_or(false);
    let comment_wb = p.get("commentWriteback").and_then(|v| v.as_bool()).unwrap_or(false);
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO adapter_itsm_wirings(id,adapter_id,ticket_id,entity_type,workflow_definition_id,script_name,input_json,enabled,close_loop,comment_writeback,created_by,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?12)",
            params![id, adapter_id, ticket_id, entity_type, definition_id, script_name,
                    input.to_string(), enabled as i64, close_loop as i64, comment_wb as i64,
                    ctx.username, now_str()])?;
        emit(e, &ctx, "adapter.itsm.wiring.created", &adapter_id,
             json!({"state":"created","wiringId":id,"entityType":entity_type,
                    "workflowDefinitionId":definition_id,"closeLoop":close_loop,
                    "commentWriteback":comment_wb}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.itsm.wiring.create", &adapter_id);
    wiring_row(e, &id)
}
fn itsm_wiring_delete(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.itsm.wiring.delete", PERM_WRITE)?;
    reject_unknown(p, &["id"])?;
    let wiring = wiring_row(e, &req(p, "id")?)?;
    let id = wiring["id"].as_str().unwrap_or_default().to_string();
    let adapter_id = wiring["adapterId"].as_str().unwrap_or_default().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute("DELETE FROM adapter_itsm_triggers WHERE wiring_id=?1", params![id])?;
        e.conn.execute("DELETE FROM adapter_itsm_wirings WHERE id=?1", params![id])?;
        emit(e, &ctx, "adapter.itsm.wiring.deleted", &adapter_id,
             json!({"state":"deleted","wiringId":id}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.itsm.wiring.delete", &adapter_id);
    Ok(json!({"deleted": true, "id": id}))
}

/// Close-loop for one completed trigger: transition the external
/// ticket to closed + comment, via the bridge, gated like every
/// writeback. Returns (closed_sent, detail segment). Only ever
/// called when wiring.close_loop=1.
fn itsm_close_loop(e: &Engine, ctx: &SessionCtx, trigger: &Value, ticket: &Value)
    -> (bool, String) {
    let adapter_id = trigger["adapterId"].as_str().unwrap_or_default().to_string();
    let entity = ticket["entityType"].as_str().unwrap_or_default().to_string();
    let Some(target) = itsm_stage_target(&entity, "closed") else {
        return (false, format!("close-loop: refused (no closed transition for {entity})"));
    };
    let cfg = match adapter_cfg(e, &adapter_id) {
        Ok(c) => c,
        Err(err) => return (false, format!("close-loop: refused ({})", err.message)),
    };
    if let Err(err) = itsm_writeback_gate(&cfg) {
        return (false, format!("close-loop: refused ({})", err.message));
    }
    let instance = match itsm_instance(&cfg) {
        Ok(i) => i,
        Err(err) => return (false, format!("close-loop: refused ({})", err.message)),
    };
    let external_id = ticket["externalId"].as_str().unwrap_or_default().to_string();
    let (wb_state, wb_detail) = itsm_post(e, &cfg,
        &format!("/v1/instances/{instance}/{entity}/{external_id}/transition"),
        &json!({"target_status": target, "dry_run": false}));
    let mut comment_state = "not-sent".to_string();
    if wb_state == "sent" {
        let body = format!(
            "Molecule workflow {} completed for {}; ticket closed by close-loop (trigger {}).",
            trigger["workflowInstanceId"].as_str().unwrap_or_default(),
            ticket["number"].as_str().unwrap_or(&external_id),
            trigger["id"].as_str().unwrap_or_default());
        let (cs, _cd) = itsm_post(e, &cfg,
            &format!("/v1/instances/{instance}/{entity}/{external_id}/comments"),
            &json!({"body": body, "visibility": "internal", "dry_run": false}));
        comment_state = cs;
    }
    let _ = crate::itsm::in_tx(e, |e| {
        if wb_state == "sent" {
            e.conn.execute(
                "UPDATE adapter_itsm_tickets SET status='closed',version=version+1,updated_at=?2 WHERE id=?1",
                params![ticket["id"].as_str(), now_str()])?;
        }
        e.conn.execute(
            "INSERT INTO adapter_itsm_activities(id,adapter_id,ticket_id,kind,actor,body,visibility,writeback_state,writeback_detail,created_at) VALUES(?1,?2,?3,'close-loop',?4,?5,'internal',?6,?7,?8)",
            params![uuid::Uuid::new_v4().to_string(), adapter_id, ticket["id"].as_str(),
                    ctx.username,
                    format!("close-loop transition to closed; comment {comment_state}"),
                    wb_state, wb_detail, now_str()])?;
        emit(e, ctx, "adapter.itsm.writeback", &adapter_id,
             json!({"state":wb_state,"kind":"close-loop","commentState":comment_state}));
        Ok(())
    });
    (wb_state == "sent",
     format!("close-loop: {wb_state} transition to closed, comment {comment_state}"))
}

/// Evaluate wirings: create pending-approval triggers for
/// implement-window tickets (idempotent), refresh trigger state
/// from workflow instances, and run close-loop where opted in.
fn evaluate_itsm_triggers(e: &Engine, ctx: &SessionCtx, adapter_id: Option<&str>)
    -> Result<Value, ApiError> {
    let now = chrono::Utc::now();
    let mut created = 0;
    let wirings: Vec<Value> = {
        let mut sql = "SELECT id FROM adapter_itsm_wirings WHERE enabled=1".to_string();
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(a) = adapter_id {
            args.push(a.to_string().into());
            sql += &format!(" AND adapter_id=?{}", args.len());
        }
        sql += " ORDER BY created_at,id";
        let mut st = e.conn.prepare(&sql)?;
        let ids: Vec<String> = st.query_map(
            rusqlite::params_from_iter(args.iter()), |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(st);
        ids.iter().map(|id| wiring_row(e, id)).collect::<Result<Vec<_>, _>>()?
    };
    for wiring in &wirings {
        let tickets: Vec<(String, Option<String>, Option<String>, Option<String>, Option<String>)> = {
            // Specific ticket, or every active ticket of the
            // wiring's entity type on the adapter.
            let (sql, args): (String, Vec<String>) = match wiring["ticketId"].as_str() {
                Some(tid) => ("SELECT id,status,stage,planned_start,planned_end FROM adapter_itsm_tickets WHERE id=?1 AND state='active'".to_string(),
                              vec![tid.to_string()]),
                None => ("SELECT id,status,stage,planned_start,planned_end FROM adapter_itsm_tickets WHERE adapter_id=?1 AND entity_type=?2 AND state='active'".to_string(),
                         vec![wiring["adapterId"].as_str().unwrap_or_default().to_string(),
                              wiring["entityType"].as_str().unwrap_or_default().to_string()]),
            };
            let mut st = e.conn.prepare(&sql)?;
            let rows = st.query_map(
                rusqlite::params_from_iter(args.iter()), |r| Ok((
                r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };
        for (ticket_id, status, stage, planned_start, planned_end) in tickets {
            if !in_implement_window(status.as_deref(), stage.as_deref(),
                                    planned_start.as_deref(), planned_end.as_deref(), now) {
                continue;
            }
            // Idempotency key: wiring:ticket:planned_start
            // (whitespace/case normalized so the same key is a
            // valid workflow.start idempotencyKey and reads as an
            // identifier, not a mixed-case token, to secret scan).
            let window = planned_start.as_deref().unwrap_or_default().trim()
                .replace(char::is_whitespace, "T").to_ascii_lowercase();
            let key = format!("{}:{}:{}", wiring["id"].as_str().unwrap_or_default(),
                              ticket_id, window);
            let trigger_id = uuid::Uuid::new_v4().to_string();
            let inserted = crate::itsm::in_tx(e, |e| {
                let changed = e.conn.execute(
                    "INSERT OR IGNORE INTO adapter_itsm_triggers(id,wiring_id,ticket_id,adapter_id,idempotency_key,state,detail,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'pending-approval',?6,?7,?7)",
                    params![trigger_id, wiring["id"].as_str(), ticket_id,
                            wiring["adapterId"].as_str(), key,
                            "implement window reached; awaiting approval", now_str()])?;
                if changed == 1 {
                    emit(e, ctx, "adapter.itsm.trigger.created",
                         wiring["adapterId"].as_str().unwrap_or_default(),
                         json!({"state":"pending-approval","triggerId":trigger_id,
                                "wiringId":wiring["id"],"ticketId":ticket_id}));
                }
                Ok(changed)
            })?;
            created += inserted;
        }
    }
    // Refresh running/completed triggers from their instances;
    // close-loop ONLY where the wiring opted in.
    let (mut closed, mut completed, mut failed) = (0, 0, 0);
    let trigger_ids: Vec<String> = {
        let mut sql = "SELECT id FROM adapter_itsm_triggers WHERE workflow_instance_id IS NOT NULL AND state IN ('approved','running','completed')".to_string();
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(a) = adapter_id {
            args.push(a.to_string().into());
            sql += &format!(" AND adapter_id=?{}", args.len());
        }
        sql += " ORDER BY created_at,id";
        let mut st = e.conn.prepare(&sql)?;
        let rows = st.query_map(rusqlite::params_from_iter(args.iter()),
            |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        rows
    };
    for tid in trigger_ids {
        let trigger = trigger_row(e, &tid)?;
        let instance_id = trigger["workflowInstanceId"].as_str().unwrap_or_default().to_string();
        let inst_status: Option<String> = e.conn.query_row(
            "SELECT status FROM workflow_instances WHERE id=?1",
            params![instance_id], |r| r.get(0)).optional()?;
        let mut detail = trigger["detail"].as_str().unwrap_or_default().to_string();
        let mut state = trigger["state"].as_str().unwrap_or_default().to_string();
        match inst_status.as_deref() {
            Some("completed") => {
                if state != "completed" { completed += 1; }
                state = "completed".into();
                if trigger["closeLoop"].as_bool() == Some(true) {
                    // Never blind-retry a close that may have
                    // landed (sent/unknown); HTTP refusal retries
                    // on a later tick.
                    if !detail.contains("close-loop: sent")
                        && !detail.contains("close-loop: unknown") {
                        let ticket = itsm_ticket_row(e, trigger["ticketId"].as_str().unwrap_or_default())?;
                        let (sent, segment) = itsm_close_loop(e, ctx, &trigger, &ticket);
                        if sent { closed += 1; }
                        detail = detail_segment(&detail, "close-loop:", &segment);
                    }
                } else if !detail.contains("close-loop:") {
                    detail = detail_segment(&detail, "close-loop:",
                        "close-loop: off (ticket not auto-closed)");
                }
            }
            Some("failed") | Some("cancelled") => {
                if state != "failed" { failed += 1; }
                state = "failed".into();
                detail = detail_segment(&detail, "workflow:",
                    &format!("workflow: instance {instance_id} {}", inst_status.as_deref().unwrap_or_default()));
            }
            Some(_) => { if state == "approved" { state = "running".into(); } }
            None => {
                state = "failed".into();
                detail = detail_segment(&detail, "workflow:",
                    &format!("workflow: instance {instance_id} not found"));
            }
        }
        if state != trigger["state"].as_str().unwrap_or_default()
            || detail != trigger["detail"].as_str().unwrap_or_default() {
            crate::itsm::in_tx(e, |e| {
                e.conn.execute(
                    "UPDATE adapter_itsm_triggers SET state=?2,detail=?3,updated_at=?4 WHERE id=?1",
                    params![tid, state, detail, now_str()])?;
                Ok(())
            })?;
        }
    }
    Ok(json!({"created": created, "closed": closed,
              "completed": completed, "failed": failed,
              "wiringsEvaluated": wirings.len()}))
}
fn itsm_trigger_decide(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.itsm.trigger.decide", PERM_READ)?;
    if !ctx.has("spine:approve") && !ctx.has(PERM_ADMIN) {
        return Err(ApiError::denied(
            "adapter.itsm.trigger.decide requires spine:approve or adapter:admin"));
    }
    reject_unknown(p, &["triggerId", "decision", "reason"])?;
    crate::secret_scan::scan_json(p, "adapter.itsm.trigger.decide")?;
    let decision = req(p, "decision")?;
    if !matches!(decision.as_str(), "approved" | "rejected") {
        return Err(ApiError::validation("decision must be approved|rejected"));
    }
    let trigger = trigger_row(e, &req(p, "triggerId")?)?;
    if trigger["state"].as_str() != Some("pending-approval") {
        return Err(ApiError::conflict(format!(
            "trigger is {}", trigger["state"].as_str().unwrap_or_default())));
    }
    if trigger["wiringCreatedBy"].as_str() == Some(ctx.username.as_str()) {
        return Err(ApiError::denied(
            "separation of duties: wiring creator cannot decide its trigger"));
    }
    // Approving starts the workflow with the decider's session,
    // and workflow.start requires workflow:manage. Refuse BEFORE
    // recording the decision so the trigger stays pending for a
    // decider who can actually start it (never burn the trigger).
    if decision == "approved" && !ctx.has("workflow:manage") {
        return Err(ApiError::denied(
            "approving starts the workflow and requires workflow:manage (Admin) in addition to spine:approve/adapter:admin; trigger left pending-approval"));
    }
    let trigger_id = trigger["id"].as_str().unwrap_or_default().to_string();
    let adapter_id = trigger["adapterId"].as_str().unwrap_or_default().to_string();
    let reason = s(p, "reason").unwrap_or_default();
    crate::itsm::in_tx(e, |e| {
        let changed = e.conn.execute(
            "UPDATE adapter_itsm_triggers SET state=?2,decided_by=?3,decided_at=?4,detail=?5,updated_at=?4 WHERE id=?1 AND state='pending-approval'",
            params![trigger_id, decision, ctx.username, now_str(),
                    if reason.is_empty() { format!("{decision} by {}", ctx.username) }
                    else { format!("{decision} by {}: {reason}", ctx.username) }])?;
        if changed == 0 {
            return Err(ApiError::conflict("trigger already decided"));
        }
        emit(e, &ctx, "adapter.itsm.trigger.decided", &adapter_id,
             json!({"state":decision,"triggerId":trigger_id,
                    "ticketNumber":trigger["ticketNumber"]}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.itsm.trigger.decide", &adapter_id);
    if decision == "rejected" {
        return trigger_row(e, &trigger_id);
    }
    // Start the workflow (decider session from this call).
    let wiring = wiring_row(e, trigger["wiringId"].as_str().unwrap_or_default())?;
    let ticket = itsm_ticket_row(e, trigger["ticketId"].as_str().unwrap_or_default())?;
    let mut input = wiring["input"].as_object().cloned().unwrap_or_default();
    input.insert("ticketNumber".into(), ticket["number"].clone());
    input.insert("externalId".into(), ticket["externalId"].clone());
    input.insert("adapterId".into(), json!(adapter_id));
    input.insert("ticketId".into(), ticket["id"].clone());
    input.insert("entityType".into(), ticket["entityType"].clone());
    input.insert("triggerId".into(), json!(trigger_id));
    if let Some(script) = wiring["scriptName"].as_str() {
        input.insert("scriptName".into(), json!(script));
    }
    let start_params = json!({
        "sessionId": p.get("sessionId").cloned().unwrap_or(Value::Null),
        "definitionId": wiring["workflowDefinitionId"],
        "idempotencyKey": trigger["idempotencyKey"],
        "input": Value::Object(input)});
    let (state, instance_id, mut detail) = match crate::workflow::start_instance(e, &start_params) {
        Ok(inst) => {
            let inst_status = inst["status"].as_str().unwrap_or_default().to_string();
            let state = match inst_status.as_str() {
                "completed" => "completed",
                "failed" | "cancelled" => "failed",
                _ => "running",
            }.to_string();
            (state, inst["id"].as_str().map(|x| x.to_string()),
             format!("approved by {}; workflow: instance {} {inst_status}",
                     ctx.username, inst["id"].as_str().unwrap_or_default()))
        }
        Err(err) => ("failed".to_string(), None,
                     format!("approved by {}; workflow: start failed: {}",
                             ctx.username, err.message)),
    };
    // Comment writeback (opt-in): tell the external ticket the
    // workflow started. Refusal/failure is recorded, never hidden,
    // and never un-starts the workflow.
    if wiring["commentWriteback"].as_bool() == Some(true) && instance_id.is_some() {
        let segment = match adapter_cfg(e, &adapter_id) {
            Ok(cfg) => match itsm_writeback_gate(&cfg).and_then(|_| itsm_instance(&cfg)) {
                Ok(instance) => {
                    let body = format!(
                        "Molecule workflow {} started for {} (trigger {}, approved by {}).",
                        instance_id.as_deref().unwrap_or_default(),
                        ticket["number"].as_str()
                            .unwrap_or_else(|| ticket["externalId"].as_str().unwrap_or_default()),
                        trigger_id, ctx.username);
                    let path = format!("/v1/instances/{instance}/{}/{}/comments",
                        ticket["entityType"].as_str().unwrap_or_default(),
                        ticket["externalId"].as_str().unwrap_or_default());
                    let (wb_state, wb_detail) = itsm_post(e, &cfg, &path,
                        &json!({"body": body, "visibility": "internal", "dry_run": false}));
                    let _ = crate::itsm::in_tx(e, |e| {
                        e.conn.execute(
                            "INSERT INTO adapter_itsm_activities(id,adapter_id,ticket_id,kind,actor,body,visibility,writeback_state,writeback_detail,created_at) VALUES(?1,?2,?3,'comment',?4,?5,'internal',?6,?7,?8)",
                            params![uuid::Uuid::new_v4().to_string(), adapter_id,
                                    ticket["id"].as_str(), ctx.username, body,
                                    wb_state, wb_detail, now_str()])?;
                        emit(e, &ctx, "adapter.itsm.writeback", &adapter_id,
                             json!({"state":wb_state,"kind":"comment"}));
                        Ok(())
                    });
                    format!("comment-writeback: {wb_state}")
                }
                Err(err) => format!("comment-writeback: refused ({})", err.message),
            },
            Err(err) => format!("comment-writeback: refused ({})", err.message),
        };
        detail = detail_segment(&detail, "comment-writeback:", &segment);
    }
    if state == "completed" && wiring["closeLoop"].as_bool() != Some(true) {
        detail = detail_segment(&detail, "close-loop:",
            "close-loop: off (ticket not auto-closed)");
    }
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE adapter_itsm_triggers SET state=?2,workflow_instance_id=?3,detail=?4,updated_at=?5 WHERE id=?1",
            params![trigger_id, state, instance_id, detail, now_str()])?;
        Ok(())
    })?;
    trigger_row(e, &trigger_id)
}
fn itsm_trigger_tick(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    // Scheduler entry point: same evaluation as the sync poll.
    let ctx = require(e, p, "adapter.itsm.trigger.tick", PERM_WRITE)?;
    reject_unknown(p, &["adapterId"])?;
    let adapter_id = match s(p, "adapterId").filter(|x| !x.trim().is_empty()) {
        Some(a) => Some(adapter_row(e, &a)?["id"].as_str().unwrap_or_default().to_string()),
        None => None,
    };
    let out = evaluate_itsm_triggers(e, &ctx, adapter_id.as_deref())?;
    audit(e, &ctx, "adapter.itsm.trigger.tick",
          adapter_id.as_deref().unwrap_or("all"));
    Ok(out)
}

fn conflict_resolve(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.conflict.resolve", PERM_WRITE)?;
    reject_unknown(p, &["id", "resolution"])?;
    let id = req(p, "id")?;
    let resolution = req(p, "resolution")?;
    if !matches!(resolution.as_str(), "accept" | "keep") {
        return Err(ApiError::validation("resolution must be accept|keep"));
    }
    let row: Option<(String, String, String, String, String, String)> = e.conn.query_row(
        "SELECT adapter_id,entity_type,entity_id,field,external_json,status FROM adapter_conflicts WHERE id=?1",
        params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
        .optional()?;
    let Some((adapter_id, kind, entity_id, field, external_json, status)) = row else {
        return Err(ApiError::validation(format!("conflict not found: {id}")));
    };
    if status != "open" {
        return Err(ApiError::conflict(format!("conflict is {status}, only open conflicts resolve")));
    }
    if resolution == "accept" {
        if !ctx.has("sot:write") {
            return Err(ApiError::denied("accepting external value requires sot:write"));
        }
        let desired = crate::sot::dispatch_as(
            e, &format!("sot.{kind}.get"), &json!({"id": entity_id}), ctx.clone())?;
        let external: Value = serde_json::from_str(&external_json).unwrap_or(Value::Null);
        let mut params = json!({"id": entity_id,
            "expectedVersion": desired["version"]});
        params[&field] = external;
        crate::sot::dispatch_as(e, &format!("sot.{kind}.update"), &params, ctx.clone())?;
    }
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE adapter_conflicts SET status='resolved',resolution=?2,resolved_by=?3,resolved_at=?4,updated_at=?4 WHERE id=?1 AND status='open'",
            params![id, resolution, ctx.username, now_str()])?;
        emit(e, &ctx, "adapter.conflict.resolved", &adapter_id,
             json!({"state": resolution, "field": field}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.conflict.resolve", &adapter_id);
    Ok(json!({"id": id, "status": "resolved", "resolution": resolution,
              "entityType": kind, "entityId": entity_id, "field": field}))
}


// ---------------------------------------------------------------- #102 sync cron
/// Adapter sync cron tasks: a user schedules adapter.sync with a
/// standard 5-field cron expression (minute hour day-of-month
/// month day-of-week), evaluated in UTC. "Sync now" on the
/// Adapters page stays manual; these tasks live in their own
/// Cron Tasks tab. The engine scheduler tick (main loop, every
/// 15 s) claims due tasks idempotently: one conditional UPDATE
/// stamps running + claim lease + the NEXT run before sync
/// starts, so a task can never overlap itself and a missed
/// window coalesces into one run (no catch-up burst). A claim
/// lease (30 min) lets a later tick reclaim a task whose engine
/// died mid-sync instead of leaving it "running" forever.
/// Scheduled runs execute as the least-privilege `system:cron`
/// identity (adapter:write + sot:write only — exactly what
/// adapter.sync checks); creating/editing/deleting/running a
/// task by hand requires adapter:admin, listing adapter:read.
pub struct CronExpr {
    minute: Vec<bool>, hour: Vec<bool>, dom: Vec<bool>,
    month: Vec<bool>, dow: Vec<bool>, // dow 0=Sunday..6
    dom_restricted: bool, dow_restricted: bool,
    pub normalized: String,
}
fn cron_field(raw: &str, lo: u32, hi: u32, name: &str)
    -> Result<Vec<bool>, ApiError> {
    let mut set = vec![false; (hi + 1) as usize];
    if raw.is_empty() {
        return Err(ApiError::validation(format!("cron {name} field is empty")));
    }
    for part in raw.split(',') {
        if part.is_empty() {
            return Err(ApiError::validation(format!(
                "cron {name} field '{raw}': empty list item")));
        }
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => {
                let step: u32 = s.parse().map_err(|_| ApiError::validation(
                    format!("cron {name} field '{part}': step must be a number")))?;
                if step == 0 {
                    return Err(ApiError::validation(format!(
                        "cron {name} field '{part}': step must be at least 1")));
                }
                (r, step)
            }
            None => (part, 1),
        };
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((x, y)) = range.split_once('-') {
            let a: u32 = x.parse().map_err(|_| ApiError::validation(
                format!("cron {name} field '{part}': '{x}' is not a number")))?;
            let b: u32 = y.parse().map_err(|_| ApiError::validation(
                format!("cron {name} field '{part}': '{y}' is not a number")))?;
            (a, b)
        } else {
            let a: u32 = range.parse().map_err(|_| ApiError::validation(
                format!("cron {name} field '{part}': use numbers, *, ranges (1-5), \
                         steps (*/15) and lists (1,15) — names are not supported")))?;
            // "a/n" means a..max step n (standard cron).
            if part.contains('/') { (a, hi) } else { (a, a) }
        };
        if a < lo || b > hi || a > b {
            return Err(ApiError::validation(format!(
                "cron {name} field '{part}': values must be {lo}-{hi} and start <= end")));
        }
        let mut v = a;
        while v <= b {
            set[v as usize] = true;
            v += step;
        }
    }
    Ok(set)
}
pub fn parse_cron(expr: &str) -> Result<CronExpr, ApiError> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(ApiError::validation(format!(
            "cron expression must have 5 fields \
             (minute hour day-of-month month day-of-week), got {}: '{expr}'",
            fields.len())));
    }
    let minute = cron_field(fields[0], 0, 59, "minute")?;
    let hour = cron_field(fields[1], 0, 23, "hour")?;
    let dom = cron_field(fields[2], 1, 31, "day-of-month")?;
    let month = cron_field(fields[3], 1, 12, "month")?;
    // Day-of-week accepts 0-7; both 0 and 7 are Sunday.
    let dow_raw = cron_field(fields[4], 0, 7, "day-of-week")?;
    let mut dow = vec![false; 7];
    for (i, on) in dow_raw.iter().enumerate() {
        if *on { dow[i % 7] = true; }
    }
    Ok(CronExpr {
        dom_restricted: fields[2] != "*",
        dow_restricted: fields[4] != "*",
        minute, hour, dom, month, dow,
        normalized: fields.join(" "),
    })
}
impl CronExpr {
    fn matches(&self, t: chrono::DateTime<chrono::Utc>) -> bool {
        use chrono::{Datelike, Timelike};
        if !self.minute[t.minute() as usize]
            || !self.hour[t.hour() as usize]
            || !self.month[t.month() as usize] {
            return false;
        }
        let dom_ok = self.dom[t.day() as usize];
        let dow_ok = self.dow[t.weekday().num_days_from_sunday() as usize];
        // Standard cron: when BOTH day fields are restricted a
        // day matches if EITHER matches; otherwise the restricted
        // one (if any) governs.
        match (self.dom_restricted, self.dow_restricted) {
            (true, true) => dom_ok || dow_ok,
            (true, false) => dom_ok,
            (false, true) => dow_ok,
            (false, false) => true,
        }
    }
    /// First run strictly after `from`, minute-aligned (UTC).
    /// None when nothing matches within 5 years (e.g. Feb 30) —
    /// callers refuse such expressions loudly at save time.
    pub fn next_after(&self, from: chrono::DateTime<chrono::Utc>)
        -> Option<chrono::DateTime<chrono::Utc>> {
        use chrono::Timelike;
        let mut t = from
            .with_second(0).and_then(|x| x.with_nanosecond(0))
            .unwrap_or(from)
            + chrono::Duration::minutes(1);
        let limit = from + chrono::Duration::days(5 * 366);
        while t <= limit {
            if self.matches(t) { return Some(t); }
            t += chrono::Duration::minutes(1);
        }
        None
    }
}
fn cron_fmt(t: chrono::DateTime<chrono::Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}
fn cron_next_str(expr: &CronExpr, from: chrono::DateTime<chrono::Utc>)
    -> Result<String, ApiError> {
    expr.next_after(from).map(cron_fmt).ok_or_else(|| ApiError::validation(
        format!("cron expression '{}' never runs in the next 5 years \
                 (check day/month, e.g. February 30 does not exist)",
                expr.normalized)))
}
fn cron_row(e: &Engine, id: &str) -> Result<Value, ApiError> {
    e.conn.query_row(
        "SELECT c.id,c.adapter_id,a.slug,a.name,a.type,c.name,c.cron_expr,c.enabled,c.last_run_at,c.last_status,c.last_error,c.next_run_at,c.created_by,c.created_at,c.updated_by,c.updated_at,w.enabled,w.last_received_at,w.last_status FROM adapter_sync_crons c JOIN adapters a ON a.id=c.adapter_id LEFT JOIN adapter_webhooks w ON w.adapter_id=c.adapter_id WHERE c.id=?1",
        params![id], |r| Ok(json!({
            "id":r.get::<_,String>(0)?,"adapterId":r.get::<_,String>(1)?,
            "adapterSlug":r.get::<_,String>(2)?,"adapterName":r.get::<_,String>(3)?,
            "adapterType":r.get::<_,String>(4)?,"name":r.get::<_,String>(5)?,
            "cronExpr":r.get::<_,String>(6)?,"enabled":r.get::<_,i64>(7)? != 0,
            "lastRunAt":r.get::<_,Option<String>>(8)?,
            "lastStatus":r.get::<_,String>(9)?,
            "lastError":r.get::<_,Option<String>>(10)?,
            "nextRunAt":r.get::<_,Option<String>>(11)?,
            "createdBy":r.get::<_,String>(12)?,"createdAt":r.get::<_,String>(13)?,
            "updatedBy":r.get::<_,String>(14)?,"updatedAt":r.get::<_,String>(15)?,
            "webhookEnabled":r.get::<_,Option<i64>>(16)?.map(|x| x != 0),
            "webhookLastReceivedAt":r.get::<_,Option<String>>(17)?,
            "webhookLastStatus":r.get::<_,Option<String>>(18)?,
            "timezone":"UTC"})))
        .map_err(|_| ApiError::validation(format!("cron task not found: {id}")))
}
fn cron_validate_adapter(e: &Engine, adapter_id: &str) -> Result<Value, ApiError> {
    let adapter = adapter_row(e, adapter_id)?;
    let ty = adapter["type"].as_str().unwrap_or_default();
    let info = type_info(ty).ok_or_else(|| ApiError::validation(
        format!("unknown adapter type: {ty}")))?;
    if !info.sync_supported {
        return Err(ApiError::validation(format!(
            "adapter '{}' ({ty}) does not support sync, so a cron sync task \
             cannot run it (sync types: netbox, netsot, itsm)",
            adapter["slug"].as_str().unwrap_or_default())));
    }
    Ok(adapter)
}
fn cron_name(p: &Value, fallback: Option<&str>) -> Result<String, ApiError> {
    match s(p, "name") {
        Some(n) => {
            let n = n.trim().to_string();
            if n.is_empty() || n.len() > 120 {
                return Err(ApiError::validation("name must be 1-120 chars"));
            }
            Ok(n)
        }
        None => fallback.map(|x| x.to_string())
            .ok_or_else(|| ApiError::validation("name required")),
    }
}
fn cron_create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.cron.create", PERM_ADMIN)?;
    reject_unknown(p, &["adapterId", "name", "cronExpr", "enabled"])?;
    let adapter = cron_validate_adapter(e, &req(p, "adapterId")?)?;
    let adapter_id = adapter["id"].as_str().unwrap_or_default().to_string();
    let name = cron_name(p, None)?;
    let expr = parse_cron(&req(p, "cronExpr")?)?;
    let enabled = p.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let next = if enabled {
        Some(cron_next_str(&expr, chrono::Utc::now())?)
    } else {
        // Still validate it can ever run, even while disabled.
        cron_next_str(&expr, chrono::Utc::now())?;
        None
    };
    let id = uuid::Uuid::new_v4().to_string();
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO adapter_sync_crons(id,adapter_id,name,cron_expr,enabled,last_status,next_run_at,created_by,created_at,updated_by,updated_at) VALUES(?1,?2,?3,?4,?5,'never',?6,?7,?8,?7,?8)",
            params![id, adapter_id, name, expr.normalized, enabled as i64,
                    next, ctx.username, now_str()])?;
        emit(e, &ctx, "adapter.cron.created", &adapter_id,
             json!({"state":"created","cronId":id,"cronExpr":expr.normalized,
                    "enabled":enabled,"nextRunAt":next}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.cron.create", &adapter_id);
    cron_row(e, &id)
}
fn cron_update(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.cron.update", PERM_ADMIN)?;
    reject_unknown(p, &["id", "adapterId", "name", "cronExpr", "enabled"])?;
    let cur = cron_row(e, &req(p, "id")?)?;
    let id = cur["id"].as_str().unwrap_or_default().to_string();
    if cur["lastStatus"].as_str() == Some("running") {
        return Err(ApiError::validation(
            "cron task is running now; wait for it to finish before editing"));
    }
    let adapter = match s(p, "adapterId") {
        Some(a) => cron_validate_adapter(e, &a)?,
        None => adapter_row(e, cur["adapterId"].as_str().unwrap_or_default())?,
    };
    let adapter_id = adapter["id"].as_str().unwrap_or_default().to_string();
    let name = cron_name(p, cur["name"].as_str())?;
    let expr_raw = s(p, "cronExpr")
        .unwrap_or_else(|| cur["cronExpr"].as_str().unwrap_or_default().to_string());
    let expr = parse_cron(&expr_raw)?;
    let enabled = p.get("enabled").and_then(|v| v.as_bool())
        .unwrap_or_else(|| cur["enabled"].as_bool().unwrap_or(true));
    let was_enabled = cur["enabled"].as_bool().unwrap_or(false);
    // Recompute next only when the schedule actually changes or
    // the task is (re-)enabled; a rename must not push the run out.
    let next = if !enabled {
        cron_next_str(&expr, chrono::Utc::now())?; // validate only
        None
    } else if !was_enabled || expr.normalized != cur["cronExpr"].as_str().unwrap_or_default() {
        Some(cron_next_str(&expr, chrono::Utc::now())?)
    } else {
        cur["nextRunAt"].as_str().map(|x| x.to_string())
    };
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE adapter_sync_crons SET adapter_id=?2,name=?3,cron_expr=?4,enabled=?5,next_run_at=?6,updated_by=?7,updated_at=?8 WHERE id=?1",
            params![id, adapter_id, name, expr.normalized, enabled as i64,
                    next, ctx.username, now_str()])?;
        emit(e, &ctx, "adapter.cron.updated", &adapter_id,
             json!({"state":"updated","cronId":id,"cronExpr":expr.normalized,
                    "enabled":enabled,"nextRunAt":next}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.cron.update", &adapter_id);
    cron_row(e, &id)
}
fn cron_delete(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.cron.delete", PERM_ADMIN)?;
    reject_unknown(p, &["id"])?;
    let cur = cron_row(e, &req(p, "id")?)?;
    let id = cur["id"].as_str().unwrap_or_default().to_string();
    let adapter_id = cur["adapterId"].as_str().unwrap_or_default().to_string();
    if cur["lastStatus"].as_str() == Some("running") {
        return Err(ApiError::validation(
            "cron task is running now; wait for it to finish before deleting"));
    }
    crate::itsm::in_tx(e, |e| {
        e.conn.execute("DELETE FROM adapter_sync_crons WHERE id=?1", params![id])?;
        emit(e, &ctx, "adapter.cron.deleted", &adapter_id,
             json!({"state":"deleted","cronId":id}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.cron.delete", &adapter_id);
    Ok(json!({"deleted": true, "id": id}))
}
fn cron_system_ctx() -> SessionCtx {
    SessionCtx {
        id: "system:cron".into(), username: "system:cron".into(),
        roles: vec!["cron".into()],
        permissions: vec![PERM_WRITE.into(), "sot:write".into()],
        mfa_verified: true,
    }
}
/// Claim + run one cron task. `due_next` is the next_run_at the
/// scheduler saw (None for a manual Run now): the claim UPDATE
/// only succeeds if the row still matches, so two ticks (or a
/// tick racing Run now) can never both run it. Returns None
/// when the claim was lost / task already running.
fn cron_run_claimed(e: &Engine, ctx: &SessionCtx, id: &str,
                    due_next: Option<&str>, manual: bool)
    -> Result<Option<Value>, ApiError> {
    let cur = cron_row(e, id)?;
    let adapter_id = cur["adapterId"].as_str().unwrap_or_default().to_string();
    let expr = parse_cron(cur["cronExpr"].as_str().unwrap_or_default())?;
    let now = chrono::Utc::now();
    let enabled = cur["enabled"].as_bool().unwrap_or(false);
    // Next run is computed from NOW (missed windows coalesce).
    let next = if enabled {
        Some(cron_next_str(&expr, now)?)
    } else { None };
    let lease = cron_fmt(now + chrono::Duration::minutes(30));
    let claimed = if manual {
        e.conn.execute(
            "UPDATE adapter_sync_crons SET last_status='running',last_run_at=?2,last_error=NULL,next_run_at=?3,claim_expires_at=?4,updated_at=?2 WHERE id=?1 AND (last_status!='running' OR claim_expires_at IS NULL OR claim_expires_at<?2)",
            params![id, cron_fmt(now), next, lease])?
    } else {
        e.conn.execute(
            "UPDATE adapter_sync_crons SET last_status='running',last_run_at=?2,last_error=NULL,next_run_at=?3,claim_expires_at=?4,updated_at=?2 WHERE id=?1 AND enabled=1 AND next_run_at=?5 AND (last_status!='running' OR claim_expires_at IS NULL OR claim_expires_at<?2)",
            params![id, cron_fmt(now), next, lease, due_next])?
    };
    if claimed == 0 { return Ok(None); }
    // Same sync path as the manual Sync now button.
    // Always the least-privilege system identity, manual or
    // scheduled: the admin who pressed Run now is in audit/event.
    let sync_ctx = cron_system_ctx();
    let result = dispatch_as(e, "adapter.sync",
                             &json!({"id": adapter_id}), sync_ctx);
    let (status, error, counts) = match &result {
        Ok(v) if v["status"].as_str() == Some("completed") =>
            ("completed", None, v["counts"].clone()),
        Ok(v) => ("failed",
                  v["error"].as_str().map(|x| x.to_string())
                      .or_else(|| Some(format!("sync {}", v["status"]))),
                  v["counts"].clone()),
        Err(err) => ("failed", Some(err.message.clone()), json!({})),
    };
    let _ = crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE adapter_sync_crons SET last_status=?2,last_error=?3,claim_expires_at=NULL,updated_at=?4 WHERE id=?1",
            params![id, status, error, now_str()])?;
        emit(e, ctx, "adapter.cron.run", &adapter_id,
             json!({"state":status,"cronId":id,"manual":manual,
                    "nextRunAt":next,"error":error}));
        Ok(())
    });
    let _ = e.audit(&ctx.username,
                    if manual { "adapter.cron.runNow" } else { "adapter.cron.run" },
                    &adapter_id, status,
                    &format!("cron {id} ({})", cur["name"].as_str().unwrap_or_default()));
    let mut row = cron_row(e, id)?;
    row["syncCounts"] = counts;
    Ok(Some(row))
}
fn cron_run_now(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.cron.runNow", PERM_ADMIN)?;
    reject_unknown(p, &["id"])?;
    let cur = cron_row(e, &req(p, "id")?)?;
    let id = cur["id"].as_str().unwrap_or_default().to_string();
    match cron_run_claimed(e, &ctx, &id, None, true)? {
        Some(row) => Ok(row),
        None => Err(ApiError::validation(
            "cron task is already running; wait for it to finish")),
    }
}
/// Scheduler tick, called from the engine main loop. Runs every
/// due enabled task once (claim-guarded). Skips while the
/// self-update gate is set, like every other write path.
pub fn cron_scheduler_tick(e: &Engine) -> Value {
    if e.is_gated() {
        return json!({"due": 0, "ran": 0, "skipped": "gated"});
    }
    let now = cron_fmt(chrono::Utc::now());
    let due: Vec<(String, String)> = {
        let Ok(mut st) = e.conn.prepare(
            "SELECT id,next_run_at FROM adapter_sync_crons \
             WHERE enabled=1 AND next_run_at IS NOT NULL AND next_run_at<=?1 \
             ORDER BY next_run_at,id LIMIT 50") else {
            return json!({"due": 0, "ran": 0, "skipped": "query-failed"});
        };
        let rows = st.query_map(params![now], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        });
        match rows {
            Ok(it) => it.collect::<Result<Vec<_>, _>>().unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    };
    let ctx = cron_system_ctx();
    let mut ran = 0;
    let mut failed = 0;
    for (id, due_next) in &due {
        match cron_run_claimed(e, &ctx, id, Some(due_next), false) {
            Ok(Some(row)) => {
                ran += 1;
                if row["lastStatus"].as_str() == Some("failed") { failed += 1; }
            }
            Ok(None) => {} // claim lost / already running: no double run
            Err(_) => { failed += 1; }
        }
    }
    json!({"due": due.len(), "ran": ran, "failed": failed})
}


// ---------------------------------------------------------------- #103 webhook pull
/// Inbound webhook per adapter: the external system pings
/// Molecule on change, Molecule pulls the same `adapter.sync`
/// cron/manual run. Cron (#102) stays the fallback if a webhook
/// is missed. The signing secret is generated here, stored ONLY
/// in the vault (bound to consumer `adapter-webhook:<adapterId>`),
/// shown ONCE in the create/rotate response, and never returned
/// by get/list, logged, or audited. Verification is HMAC over
/// the raw body: `X-Molecule-Signature: sha256=<hex>` (+
/// `X-Molecule-Timestamp` unix seconds or RFC3339, ±5 min), or
/// NetBox's native `X-Hook-Signature: <hex HMAC-SHA512>` (NetBox
/// sends no timestamp; replay is then bounded by the dedupe
/// table). Unknown adapter / no webhook / disabled / bad
/// signature all fail with the same generic "webhook rejected".
/// Valid events debounce/coalesce for 10 s per adapter (first
/// event sets the due time; later events in the window join the
/// same pending sync, they do not push it out), then the
/// scheduler tick claims and runs the sync as `system:webhook`.
/// The engine dispatch is single-threaded/serial, so a webhook
/// sync can never overlap a cron or manual sync; the claim lease
/// covers an engine crash mid-sync (expired lease is retried).
pub const WEBHOOK_DEBOUNCE_SECS: i64 = 10;
const WEBHOOK_TIMESTAMP_WINDOW_SECS: i64 = 300;
const WEBHOOK_DEDUPE_RETENTION_SECS: i64 = 900;
const WEBHOOK_BODY_CAP: usize = 1024 * 1024;

fn webhook_rejected() -> ApiError {
    ApiError::validation("webhook rejected")
}
fn webhook_system_ctx() -> SessionCtx {
    SessionCtx {
        id: "system:webhook".into(), username: "system:webhook".into(),
        roles: vec!["webhook".into()],
        permissions: vec![PERM_WRITE.into(), "sot:write".into()],
        mfa_verified: true,
    }
}
fn webhook_url_path(slug: &str) -> String {
    format!("/webhooks/adapters/{slug}")
}
/// Row for GUI/RPC. Never carries the secret or its vault ref.
fn webhook_row(e: &Engine, adapter: &Value) -> Result<Value, ApiError> {
    let adapter_id = adapter["id"].as_str().unwrap_or_default();
    let slug = adapter["slug"].as_str().unwrap_or_default();
    let row = e.conn.query_row(
        "SELECT enabled,pending,pending_due_at,last_received_at,last_event_type,last_status,last_error,last_sync_at,received_count,sync_count,created_by,created_at,updated_by,updated_at FROM adapter_webhooks WHERE adapter_id=?1",
        params![adapter_id], |r| Ok(json!({
            "configured": true,
            "adapterId": adapter_id, "adapterSlug": slug,
            "adapterName": adapter["name"], "adapterType": adapter["type"],
            "urlPath": webhook_url_path(slug),
            "enabled": r.get::<_,i64>(0)? != 0,
            "pending": r.get::<_,i64>(1)? != 0,
            "pendingDueAt": r.get::<_,Option<String>>(2)?,
            "lastReceivedAt": r.get::<_,Option<String>>(3)?,
            "lastEventType": r.get::<_,Option<String>>(4)?,
            "lastStatus": r.get::<_,String>(5)?,
            "lastError": r.get::<_,Option<String>>(6)?,
            "lastSyncAt": r.get::<_,Option<String>>(7)?,
            "receivedCount": r.get::<_,i64>(8)?,
            "syncCount": r.get::<_,i64>(9)?,
            "createdBy": r.get::<_,String>(10)?,
            "createdAt": r.get::<_,String>(11)?,
            "updatedBy": r.get::<_,String>(12)?,
            "updatedAt": r.get::<_,String>(13)?,
            "debounceSeconds": WEBHOOK_DEBOUNCE_SECS})))
        .optional()?;
    Ok(row.unwrap_or_else(|| json!({
        "configured": false,
        "adapterId": adapter_id, "adapterSlug": slug,
        "adapterName": adapter["name"], "adapterType": adapter["type"],
        "urlPath": webhook_url_path(slug),
        "enabled": false, "pending": false, "pendingDueAt": Value::Null,
        "lastReceivedAt": Value::Null, "lastEventType": Value::Null,
        "lastStatus": "never", "lastError": Value::Null,
        "lastSyncAt": Value::Null, "receivedCount": 0, "syncCount": 0,
        "debounceSeconds": WEBHOOK_DEBOUNCE_SECS})))
}
fn webhook_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    require(e, p, "adapter.webhook.get", PERM_READ)?;
    reject_unknown(p, &["adapterId"])?;
    let adapter = adapter_row(e, &req(p, "adapterId")?)?;
    webhook_row(e, &adapter)
}
fn webhook_secret_ref(e: &Engine, adapter_id: &str) -> Option<String> {
    e.conn.query_row(
        "SELECT vault_ref FROM adapter_webhooks WHERE adapter_id=?1",
        params![adapter_id], |r| r.get::<_, String>(0))
        .optional().ok().flatten()
}
fn webhook_resolve_secret(e: &Engine, adapter_id: &str, vault_ref: &str)
    -> Result<String, ApiError> {
    let bytes = crate::vault::resolve(e, &crate::vault::ResolveRequest {
        principal: "system:webhook",
        consumer_type: "adapter-webhook",
        consumer_id: adapter_id,
        secret_ref: vault_ref,
        by_name: false,
        lease_id: None,
        production_integration: false,
    }).map_err(|_| webhook_rejected())?;
    String::from_utf8(bytes.to_vec()).map_err(|_| webhook_rejected())
}
fn webhook_create_or_rotate(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.webhook.createOrRotate", PERM_ADMIN)?;
    reject_unknown(p, &["adapterId"])?;
    let adapter = cron_validate_adapter(e, &req(p, "adapterId")?)?;
    let adapter_id = adapter["id"].as_str().unwrap_or_default().to_string();
    let slug = adapter["slug"].as_str().unwrap_or_default().to_string();
    crate::vault::check_migration_fence(&e.conn)?;
    let old_ref = webhook_secret_ref(e, &adapter_id);
    let secret = crate::crypto::new_token();
    let meta = crate::vault::create_secret(
        e, &ctx.username,
        &format!("adapter-webhook-{slug}-{}", &uuid::Uuid::new_v4().to_string()[..8]),
        "webhook-secret", &slug, secret.as_bytes(), None, false)?;
    let new_ref = meta["id"].as_str().unwrap_or_default().to_string();
    let cleanup_new = |e: &Engine| {
        let _ = crate::vault::unbind(e, &ctx.username, &new_ref,
                                      "adapter-webhook", &adapter_id);
        let _ = crate::vault::revoke_secret(e, &ctx.username, &new_ref, None);
    };
    if let Err(err) = crate::vault::bind(e, &ctx.username, &new_ref,
                                         "adapter-webhook", &adapter_id) {
        cleanup_new(e);
        return Err(err);
    }
    let now = now_str();
    let stored = crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "INSERT INTO adapter_webhooks(id,adapter_id,enabled,vault_ref,last_status,created_by,created_at,updated_by,updated_at) VALUES(?1,?2,1,?3,'never',?4,?5,?4,?5) \
             ON CONFLICT(adapter_id) DO UPDATE SET enabled=1,vault_ref=excluded.vault_ref,pending=0,pending_due_at=NULL,claim_expires_at=NULL,last_error=NULL,updated_by=excluded.updated_by,updated_at=excluded.updated_at",
            params![uuid::Uuid::new_v4().to_string(), adapter_id, new_ref,
                    ctx.username, now])?;
        emit(e, &ctx,
             if old_ref.is_some() { "adapter.webhook.rotated" }
             else { "adapter.webhook.created" },
             &adapter_id, json!({"adapterType": adapter["type"], "slug": slug,
                                  "state": "enabled"}));
        Ok(())
    });
    if let Err(err) = stored {
        cleanup_new(e);
        return Err(err);
    }
    // Old secret dies only after the row points at the new one.
    if let Some(prev) = old_ref.as_deref() {
        if prev != new_ref {
            let _ = crate::vault::unbind(e, &ctx.username, prev,
                                          "adapter-webhook", &adapter_id);
            let _ = crate::vault::revoke_secret(e, &ctx.username, prev, None);
        }
    }
    audit(e, &ctx, "adapter.webhook.createOrRotate", &adapter_id);
    let mut row = webhook_row(e, &adapter)?;
    // Shown ONCE, here only. Copy it into the external system now;
    // get/list never return it again (rotate to mint a new one).
    row["secret"] = json!(secret);
    row["secretShownOnce"] = json!(true);
    row["signatureHeader"] = json!("X-Molecule-Signature: sha256=<hex HMAC-SHA256 of raw body>");
    row["timestampHeader"] = json!("X-Molecule-Timestamp: <unix seconds>");
    Ok(row)
}
fn webhook_disable(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.webhook.disable", PERM_ADMIN)?;
    reject_unknown(p, &["adapterId"])?;
    let adapter = adapter_row(e, &req(p, "adapterId")?)?;
    let adapter_id = adapter["id"].as_str().unwrap_or_default().to_string();
    if webhook_secret_ref(e, &adapter_id).is_none() {
        return Err(ApiError::validation(
            "no webhook configured for this adapter; create one first"));
    }
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "UPDATE adapter_webhooks SET enabled=0,pending=0,pending_due_at=NULL,last_status='disabled',updated_by=?2,updated_at=?3 WHERE adapter_id=?1",
            params![adapter_id, ctx.username, now_str()])?;
        emit(e, &ctx, "adapter.webhook.disabled", &adapter_id,
             json!({"slug": adapter["slug"], "state": "disabled"}));
        Ok(())
    })?;
    audit(e, &ctx, "adapter.webhook.disable", &adapter_id);
    webhook_row(e, &adapter)
}
fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    // Length is not secret (fixed digest sizes); content compare
    // has no early exit.
    if a.len() != b.len() { return false; }
    let mut diff = 0u8;
    for i in 0..a.len() { diff |= a[i] ^ b[i]; }
    diff == 0
}
fn hmac_sha512(key: &[u8], msg: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha512};
    let mut block = [0u8; 128];
    if key.len() > 128 {
        block[..64].copy_from_slice(&Sha512::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let ipad: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
    let opad: Vec<u8> = block.iter().map(|b| b ^ 0x5c).collect();
    let mut inner = Sha512::new();
    inner.update(&ipad);
    inner.update(msg);
    let inner_hash = inner.finalize();
    let mut outer = Sha512::new();
    outer.update(&opad);
    outer.update(inner_hash);
    outer.finalize().to_vec()
}
/// Verify a presented signature against the secret. Molecule
/// form `sha256=<hex>` (bare hex also accepted) is HMAC-SHA256;
/// NetBox form is bare hex HMAC-SHA512. Constant-time compare.
fn webhook_verify(secret: &str, body: &[u8],
                  molecule_sig: Option<&str>, netbox_sig: Option<&str>) -> bool {
    if let Some(sig) = molecule_sig.filter(|x| !x.trim().is_empty()) {
        let hex = sig.trim().strip_prefix("sha256=").unwrap_or(sig.trim());
        let Some(presented) = hex_decode(hex) else { return false };
        let expected = crate::crypto::hmac_sha256(secret.as_bytes(), body);
        return ct_eq(&presented, &expected);
    }
    if let Some(sig) = netbox_sig.filter(|x| !x.trim().is_empty()) {
        let Some(presented) = hex_decode(sig) else { return false };
        let expected = hmac_sha512(secret.as_bytes(), body);
        return ct_eq(&presented, &expected);
    }
    false
}
fn webhook_timestamp_ok(raw: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    let raw = raw.trim();
    let ts = raw.parse::<i64>().ok()
        .and_then(|secs| chrono::DateTime::from_timestamp(secs, 0))
        .or_else(|| chrono::DateTime::parse_from_rfc3339(raw)
            .ok().map(|t| t.with_timezone(&chrono::Utc)));
    match ts {
        Some(t) => (now - t).num_seconds().abs() <= WEBHOOK_TIMESTAMP_WINDOW_SECS,
        None => false,
    }
}
fn webhook_event_type(p: &Value, body: &str) -> Option<String> {
    let clean = |v: &str| -> Option<String> {
        let v: String = v.trim().chars().take(64)
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
            .collect();
        if v.is_empty() { None } else { Some(v) }
    };
    if let Some(v) = s(p, "eventType").and_then(|x| clean(&x)) {
        return Some(v);
    }
    // NetBox body: {"event":"created","model":"device",...};
    // generic senders often use {"eventType":...} / {"type":...}.
    let parsed: Value = serde_json::from_str(body).ok()?;
    for key in ["event", "eventType", "type", "model"] {
        if let Some(v) = parsed.get(key).and_then(|x| x.as_str())
            .and_then(clean) {
            return Some(v);
        }
    }
    None
}
/// Inbound receive. No session: the HMAC signature IS the auth.
/// Called by the web server's POST /webhooks/adapters/<slug>
/// route (blocked on the browser /api/rpc route there).
fn webhook_receive(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    reject_unknown(p, &["adapterId", "body", "signature", "netboxSignature",
                        "timestamp", "eventId", "eventType"])?;
    let body = p.get("body").and_then(|v| v.as_str())
        .ok_or_else(webhook_rejected)?;
    if body.len() > WEBHOOK_BODY_CAP { return Err(webhook_rejected()); }
    let adapter_key = s(p, "adapterId").filter(|x| !x.trim().is_empty())
        .ok_or_else(webhook_rejected)?;
    let adapter = adapter_row(e, &adapter_key).map_err(|_| webhook_rejected())?;
    let adapter_id = adapter["id"].as_str().unwrap_or_default().to_string();
    let (enabled, vault_ref): (i64, String) = e.conn.query_row(
        "SELECT enabled,vault_ref FROM adapter_webhooks WHERE adapter_id=?1",
        params![adapter_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?.ok_or_else(webhook_rejected)?;
    if enabled == 0 { return Err(webhook_rejected()); }
    let molecule_sig = s(p, "signature");
    let netbox_sig = s(p, "netboxSignature");
    let now = chrono::Utc::now();
    // Molecule-signed senders must send a fresh timestamp;
    // NetBox sends none, so it is optional there (dedupe bounds
    // replay instead). A presented timestamp is always checked.
    match s(p, "timestamp").filter(|x| !x.trim().is_empty()) {
        Some(ts) if !webhook_timestamp_ok(&ts, now) => {
            return Err(webhook_rejected());
        }
        None if molecule_sig.as_deref().map(|x| !x.trim().is_empty())
            .unwrap_or(false) => return Err(webhook_rejected()),
        _ => {}
    }
    let secret = webhook_resolve_secret(e, &adapter_id, &vault_ref)?;
    if !webhook_verify(&secret, body.as_bytes(),
                       molecule_sig.as_deref(), netbox_sig.as_deref()) {
        return Err(webhook_rejected());
    }
    // Signature is valid from here: recording status is safe.
    let event_type = webhook_event_type(p, body);
    if adapter["enabled"].as_bool() != Some(true) {
        let _ = e.conn.execute(
            "UPDATE adapter_webhooks SET last_received_at=?2,last_event_type=?3,last_status='failed',last_error='adapter is disabled; enable it before webhook sync',received_count=received_count+1,updated_at=?2 WHERE adapter_id=?1",
            params![adapter_id, now_str(), event_type]);
        return Err(webhook_rejected());
    }
    // Replay dedupe: hashed event id when the sender provides
    // one, else the hashed signature (identical body+secret).
    let dedupe_source = s(p, "eventId").filter(|x| !x.trim().is_empty())
        .map(|id| format!("event:{id}"))
        .unwrap_or_else(|| format!("sig:{}",
            molecule_sig.as_deref().unwrap_or_else(
                || netbox_sig.as_deref().unwrap_or_default())));
    let dedupe_key = crate::crypto::sha256_hex(&dedupe_source);
    let prune_before = cron_fmt(
        now - chrono::Duration::seconds(WEBHOOK_DEDUPE_RETENTION_SECS));
    let ctx = webhook_system_ctx();
    let mut duplicate = false;
    let mut pending_due: Option<String> = None;
    crate::itsm::in_tx(e, |e| {
        e.conn.execute(
            "DELETE FROM adapter_webhook_events WHERE received_at<?1",
            params![prune_before])?;
        let inserted = e.conn.execute(
            "INSERT OR IGNORE INTO adapter_webhook_events(id,adapter_id,dedupe_key,received_at) VALUES(?1,?2,?3,?4)",
            params![uuid::Uuid::new_v4().to_string(), adapter_id,
                    dedupe_key, now_str()])?;
        if inserted == 0 {
            duplicate = true;
            e.conn.execute(
                "UPDATE adapter_webhooks SET last_received_at=?2,last_event_type=?3,last_status='duplicate',received_count=received_count+1,updated_at=?2 WHERE adapter_id=?1",
                params![adapter_id, now_str(), event_type])?;
            return Ok(());
        }
        // Debounce: first event sets the due time; events inside
        // the window coalesce into that same pending sync.
        let due = cron_fmt(now + chrono::Duration::seconds(WEBHOOK_DEBOUNCE_SECS));
        e.conn.execute(
            "UPDATE adapter_webhooks SET pending=1,pending_due_at=COALESCE(pending_due_at,?2),last_received_at=?3,last_event_type=?4,last_status='queued',last_error=NULL,received_count=received_count+1,updated_at=?3 WHERE adapter_id=?1",
            params![adapter_id, due, now_str(), event_type])?;
        pending_due = e.conn.query_row(
            "SELECT pending_due_at FROM adapter_webhooks WHERE adapter_id=?1",
            params![adapter_id], |r| r.get::<_, Option<String>>(0))?;
        emit(e, &ctx, "adapter.webhook.received", &adapter_id,
             json!({"slug": adapter["slug"], "eventType": event_type,
                    "state": "queued", "pendingDueAt": pending_due}));
        Ok(())
    })?;
    let _ = e.audit("system:webhook", "adapter.webhook.receive",
                    &adapter_id, if duplicate { "duplicate" } else { "success" },
                    event_type.as_deref().unwrap_or(""));
    Ok(json!({"accepted": true, "duplicate": duplicate,
              "adapterId": adapter_id, "adapterSlug": adapter["slug"],
              "pendingDueAt": pending_due,
              "debounceSeconds": WEBHOOK_DEBOUNCE_SECS}))
}
/// Admin self-test: signs a test event with the stored secret
/// (never exposed) and runs it through the real receive path,
/// so HMAC + debounce + sync are proven end to end.
fn webhook_test(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = require(e, p, "adapter.webhook.test", PERM_ADMIN)?;
    reject_unknown(p, &["adapterId"])?;
    let adapter = adapter_row(e, &req(p, "adapterId")?)?;
    let adapter_id = adapter["id"].as_str().unwrap_or_default().to_string();
    let vault_ref = webhook_secret_ref(e, &adapter_id).ok_or_else(||
        ApiError::validation("no webhook configured for this adapter; create one first"))?;
    let secret = webhook_resolve_secret(e, &adapter_id, &vault_ref)
        .map_err(|_| ApiError::validation(
            "webhook secret could not be resolved from the vault"))?;
    let body = json!({"event": "test", "source": "molecule-webhook-test"})
        .to_string();
    let sig = crate::crypto::hmac_sha256_hex(secret.as_bytes(), body.as_bytes());
    let out = webhook_receive(e, &json!({
        "adapterId": adapter_id, "body": body,
        "signature": format!("sha256={sig}"),
        "timestamp": chrono::Utc::now().timestamp().to_string(),
        "eventId": uuid::Uuid::new_v4().to_string(),
        "eventType": "test"}))?;
    audit(e, &ctx, "adapter.webhook.test", &adapter_id);
    let mut row = webhook_row(e, &adapter)?;
    row["test"] = out;
    Ok(row)
}
/// Scheduler tick for due webhook syncs (engine main loop,
/// every 2 s so the 10 s debounce stays near-real-time; cron
/// keeps its 15 s tick). Claim-guarded like cron; an expired
/// running claim (engine died mid-sync) is retried once.
pub fn webhook_scheduler_tick(e: &Engine) -> Value {
    if e.is_gated() {
        return json!({"due": 0, "ran": 0, "skipped": "gated"});
    }
    let now = cron_fmt(chrono::Utc::now());
    let due: Vec<String> = {
        let Ok(mut st) = e.conn.prepare(
            "SELECT adapter_id FROM adapter_webhooks \
             WHERE enabled=1 AND ((pending=1 AND pending_due_at IS NOT NULL \
                    AND pending_due_at<=?1) \
                OR (last_status='running' AND claim_expires_at IS NOT NULL \
                    AND claim_expires_at<?1)) \
             ORDER BY pending_due_at,adapter_id LIMIT 50") else {
            return json!({"due": 0, "ran": 0, "skipped": "query-failed"});
        };
        let rows = st.query_map(params![now], |r| r.get::<_, String>(0));
        match rows {
            Ok(it) => it.collect::<Result<Vec<_>, _>>().unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    };
    let ctx = webhook_system_ctx();
    let mut ran = 0;
    let mut failed = 0;
    for adapter_id in &due {
        let lease = cron_fmt(chrono::Utc::now()
            + chrono::Duration::minutes(30));
        let claimed = e.conn.execute(
            "UPDATE adapter_webhooks SET pending=0,pending_due_at=NULL,last_status='running',last_error=NULL,claim_expires_at=?2,updated_at=?3 \
             WHERE adapter_id=?1 AND enabled=1 AND ((pending=1 AND pending_due_at<=?3) \
                OR (last_status='running' AND claim_expires_at<?3))",
            params![adapter_id, lease, now]).unwrap_or(0);
        if claimed == 0 { continue; } // claim lost: no double run
        // Same sync path as Sync now / cron, least-privilege
        // system identity. Serial engine dispatch means this
        // cannot overlap a cron/manual sync.
        let result = dispatch_as(e, "adapter.sync",
                                 &json!({"id": adapter_id}), ctx.clone());
        let (status, error, counts) = match &result {
            Ok(v) if v["status"].as_str() == Some("completed") =>
                ("completed", None, v["counts"].clone()),
            Ok(v) => ("failed",
                      v["error"].as_str().map(|x| x.to_string())
                          .or_else(|| Some(format!("sync {}", v["status"]))),
                      v["counts"].clone()),
            Err(err) => ("failed", Some(err.message.clone()), json!({})),
        };
        let _ = crate::itsm::in_tx(e, |e| {
            // A webhook that arrived while this sync ran has set
            // pending again; keep its queued status/due time.
            e.conn.execute(
                "UPDATE adapter_webhooks SET last_status=CASE WHEN pending=1 THEN 'queued' ELSE ?2 END,last_error=?3,last_sync_at=?4,sync_count=sync_count+1,claim_expires_at=NULL,updated_at=?4 WHERE adapter_id=?1",
                params![adapter_id, status, error, now_str()])?;
            emit(e, &ctx, "adapter.webhook.sync", adapter_id,
                 json!({"state": status, "error": error, "counts": counts}));
            Ok(())
        });
        let _ = e.audit("system:webhook", "adapter.webhook.sync",
                        adapter_id, status, "");
        ran += 1;
        if status == "failed" { failed += 1; }
    }
    json!({"due": due.len(), "ran": ran, "failed": failed})
}


pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "adapter.type.list" => {
            require(e, p, method, PERM_READ)?;
            Ok(json!({"items": TYPES.iter().map(|t| json!({
                "type": t.ty, "label": t.label, "capability": t.capability,
                "defaultHealthPath": t.health_path, "authSchemes": t.auth_schemes,
                "defaultAuthScheme": t.default_auth, "syncSupported": t.sync_supported,
                "description": t.description})).collect::<Vec<_>>()}))
        }
        "adapter.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["type", "limit"])?;
            let mut sql = "SELECT id FROM adapters WHERE 1=1".to_string();
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(ty) = s(p, "type") {
                args.push(ty.into());
                sql += &format!(" AND type=?{}", args.len());
            }
            sql += &format!(" ORDER BY type,slug LIMIT {}", limit(p)?);
            let mut st = e.conn.prepare(&sql)?;
            let ids: Vec<String> = st.query_map(
                rusqlite::params_from_iter(args.iter()), |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let items = ids.iter().map(|id| adapter_row(e, id))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"items": items, "nextCursor": Value::Null}))
        }
        "adapter.get" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["id"])?;
            adapter_row(e, &req(p, "id")?)
        }
        "adapter.create" => create(e, p),
        "adapter.update" => update(e, p),
        "adapter.delete" => delete(e, p),
        "adapter.health.check" => health_check(e, p),
        "adapter.sync" => sync_adapter(e, p),
        "adapter.binding.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["adapterId", "limit"])?;
            let adapter = adapter_row(e, &req(p, "adapterId")?)?;
            let mut st = e.conn.prepare(&format!(
                "SELECT id,entity_type,entity_id,external_type,external_id,external_hash,state,last_seen_at FROM adapter_bindings WHERE adapter_id=?1 ORDER BY entity_type,external_id LIMIT {}",
                limit(p)?))?;
            let rows = st.query_map(params![adapter["id"].as_str()], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"entityType":r.get::<_,String>(1)?,
                    "entityId":r.get::<_,String>(2)?,"externalType":r.get::<_,String>(3)?,
                    "externalId":r.get::<_,String>(4)?,"externalHash":r.get::<_,Option<String>>(5)?,
                    "state":r.get::<_,String>(6)?,"lastSeenAt":r.get::<_,Option<String>>(7)?}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        "adapter.conflict.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["adapterId", "status", "limit"])?;
            let mut sql = "SELECT id,adapter_id,entity_type,entity_id,field,desired_json,external_json,status,resolution,resolved_by,created_at,updated_at FROM adapter_conflicts WHERE 1=1".to_string();
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(a) = s(p, "adapterId") {
                let row = adapter_row(e, &a)?;
                args.push(row["id"].as_str().unwrap_or_default().to_string().into());
                sql += &format!(" AND adapter_id=?{}", args.len());
            }
            if let Some(st) = s(p, "status") {
                args.push(st.into());
                sql += &format!(" AND status=?{}", args.len());
            }
            sql += &format!(" ORDER BY created_at,id LIMIT {}", limit(p)?);
            let mut st = e.conn.prepare(&sql)?;
            let rows = st.query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"adapterId":r.get::<_,String>(1)?,
                    "entityType":r.get::<_,String>(2)?,"entityId":r.get::<_,String>(3)?,
                    "field":r.get::<_,String>(4)?,
                    "desired":serde_json::from_str::<Value>(&r.get::<_,String>(5)?).unwrap_or(Value::Null),
                    "external":serde_json::from_str::<Value>(&r.get::<_,String>(6)?).unwrap_or(Value::Null),
                    "status":r.get::<_,String>(7)?,"resolution":r.get::<_,Option<String>>(8)?,
                    "resolvedBy":r.get::<_,Option<String>>(9)?,
                    "createdAt":r.get::<_,String>(10)?,"updatedAt":r.get::<_,String>(11)?}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        "adapter.conflict.resolve" => conflict_resolve(e, p),
        "adapter.customFieldRegistry.list" => {
            // #99 CF registry: source-scoped external CFs observed
            // in sidecar (custom.*), grouped; never Molecule desired
            // definitions. Type inferred from observed values.
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["adapterId", "limit"])?;
            let mut sql = "SELECT source_system,entity_type,field,value_json,seen_at FROM sot_observed_values WHERE field LIKE 'custom.%'".to_string();
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(a) = s(p, "adapterId") {
                let row = adapter_row(e, &a)?;
                args.push(format!("adapter:{}", row["slug"].as_str().unwrap_or_default()).into());
                sql += &format!(" AND source_system=?{}", args.len());
            }
            sql += " ORDER BY source_system,entity_type,field,seen_at";
            let mut st = e.conn.prepare(&sql)?;
            let rows = st.query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?,
                    r.get::<_,String>(3)?, r.get::<_,String>(4)?))
            })?.collect::<Result<Vec<_>, _>>()?;
            let mut groups: std::collections::BTreeMap<(String,String,String), Value> = Default::default();
            for (src, kind, field, vj, seen) in rows {
                let v: Value = serde_json::from_str(&vj).unwrap_or(Value::Null);
                let ty = match &v { Value::Bool(_) => "boolean", Value::Number(_) => "number",
                    Value::String(_) => "text", Value::Array(_) => "multi", _ => "json" };
                let key = field.trim_start_matches("custom.").to_string();
                let g = groups.entry((src.clone(), kind.clone(), key.clone())).or_insert_with(|| json!({
                    "sourceSystem": src, "entityType": kind, "key": key,
                    "field": field, "valueType": ty, "values": 0,
                    "lastSeenAt": seen, "scope": "source", "editable": false}));
                g["values"] = json!(g["values"].as_i64().unwrap_or(0) + 1);
                if seen > g["lastSeenAt"].as_str().unwrap_or_default().to_string() {
                    g["lastSeenAt"] = json!(seen);
                }
            }
            let items: Vec<Value> = groups.into_values().take(limit(p)? as usize).collect();
            Ok(json!({"items": items}))
        }

        "adapter.itsm.ticket.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["adapterId", "entityType", "limit"])?;
            let adapter = adapter_row(e, &req(p, "adapterId")?)?;
            let mut sql = "SELECT id FROM adapter_itsm_tickets WHERE adapter_id=?1".to_string();
            let mut args: Vec<rusqlite::types::Value> =
                vec![adapter["id"].as_str().unwrap_or_default().to_string().into()];
            if let Some(et) = s(p, "entityType") {
                if !matches!(et.as_str(), "incident" | "change" | "approval") {
                    return Err(ApiError::validation("entityType must be incident|change|approval"));
                }
                args.push(et.into());
                sql += &format!(" AND entity_type=?{}", args.len());
            }
            sql += &format!(" ORDER BY entity_type,number,external_id LIMIT {}", limit(p)?);
            let mut st = e.conn.prepare(&sql)?;
            let ids: Vec<String> = st.query_map(
                rusqlite::params_from_iter(args.iter()), |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(st);
            let items = ids.iter().map(|id| itsm_ticket_row(e, id))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"items": items}))
        }
        "adapter.itsm.ticket.get" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["id"])?;
            itsm_ticket_row(e, &req(p, "id")?)
        }
        "adapter.itsm.approval.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["adapterId", "ticketId", "limit"])?;
            let mut sql = "SELECT id,adapter_id,ticket_id,stage,state,requested_by,requested_at,reason,decided_by,decided_at,decision_reason,writeback_state,writeback_detail FROM adapter_itsm_approvals WHERE 1=1".to_string();
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(a) = s(p, "adapterId") {
                let row = adapter_row(e, &a)?;
                args.push(row["id"].as_str().unwrap_or_default().to_string().into());
                sql += &format!(" AND adapter_id=?{}", args.len());
            }
            if let Some(t) = s(p, "ticketId") {
                args.push(t.into());
                sql += &format!(" AND ticket_id=?{}", args.len());
            }
            sql += &format!(" ORDER BY requested_at DESC,id DESC LIMIT {}", limit(p)?);
            let mut st = e.conn.prepare(&sql)?;
            let rows = st.query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"adapterId":r.get::<_,String>(1)?,
                    "ticketId":r.get::<_,String>(2)?,"stage":r.get::<_,String>(3)?,
                    "state":r.get::<_,String>(4)?,"requestedBy":r.get::<_,String>(5)?,
                    "requestedAt":r.get::<_,String>(6)?,"reason":r.get::<_,String>(7)?,
                    "decidedBy":r.get::<_,Option<String>>(8)?,"decidedAt":r.get::<_,Option<String>>(9)?,
                    "decisionReason":r.get::<_,String>(10)?,"writebackState":r.get::<_,String>(11)?,
                    "writebackDetail":r.get::<_,String>(12)?}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        "adapter.itsm.activity.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["ticketId", "limit"])?;
            let mut st = e.conn.prepare(&format!(
                "SELECT id,ticket_id,kind,actor,body,visibility,writeback_state,writeback_detail,created_at FROM adapter_itsm_activities WHERE ticket_id=?1 ORDER BY created_at DESC,id DESC LIMIT {}",
                limit(p)?))?;
            let rows = st.query_map(params![req(p, "ticketId")?], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"ticketId":r.get::<_,String>(1)?,
                    "kind":r.get::<_,String>(2)?,"actor":r.get::<_,String>(3)?,
                    "body":r.get::<_,String>(4)?,"visibility":r.get::<_,String>(5)?,
                    "writebackState":r.get::<_,String>(6)?,"writebackDetail":r.get::<_,String>(7)?,
                    "createdAt":r.get::<_,String>(8)?}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        "adapter.itsm.wiring.create" => itsm_wiring_create(e, p),
        "adapter.itsm.wiring.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["adapterId", "limit"])?;
            let mut sql = "SELECT id FROM adapter_itsm_wirings WHERE 1=1".to_string();
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(a) = s(p, "adapterId") {
                let row = adapter_row(e, &a)?;
                args.push(row["id"].as_str().unwrap_or_default().to_string().into());
                sql += &format!(" AND adapter_id=?{}", args.len());
            }
            sql += &format!(" ORDER BY created_at,id LIMIT {}", limit(p)?);
            let mut st = e.conn.prepare(&sql)?;
            let ids: Vec<String> = st.query_map(
                rusqlite::params_from_iter(args.iter()), |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(st);
            let items = ids.iter().map(|id| wiring_row(e, id))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"items": items}))
        }
        "adapter.itsm.wiring.delete" => itsm_wiring_delete(e, p),
        "adapter.itsm.trigger.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["adapterId", "wiringId", "state", "limit"])?;
            let mut sql = "SELECT id FROM adapter_itsm_triggers WHERE 1=1".to_string();
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(a) = s(p, "adapterId") {
                let row = adapter_row(e, &a)?;
                args.push(row["id"].as_str().unwrap_or_default().to_string().into());
                sql += &format!(" AND adapter_id=?{}", args.len());
            }
            if let Some(w) = s(p, "wiringId") {
                args.push(w.into());
                sql += &format!(" AND wiring_id=?{}", args.len());
            }
            if let Some(st) = s(p, "state") {
                if !matches!(st.as_str(), "pending-approval" | "approved" | "rejected"
                             | "running" | "completed" | "failed") {
                    return Err(ApiError::validation(
                        "state must be pending-approval|approved|rejected|running|completed|failed"));
                }
                args.push(st.into());
                sql += &format!(" AND state=?{}", args.len());
            }
            sql += &format!(" ORDER BY created_at DESC,id DESC LIMIT {}", limit(p)?);
            let mut st = e.conn.prepare(&sql)?;
            let ids: Vec<String> = st.query_map(
                rusqlite::params_from_iter(args.iter()), |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(st);
            let items = ids.iter().map(|id| trigger_row(e, id))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"items": items}))
        }
        "adapter.itsm.trigger.decide" => itsm_trigger_decide(e, p),
        "adapter.itsm.trigger.tick" => itsm_trigger_tick(e, p),
        "adapter.itsm.stage.request" => itsm_stage_request(e, p),
        "adapter.itsm.stage.decide" => itsm_stage_decide(e, p),
        "adapter.itsm.comment" => itsm_comment(e, p),
        "adapter.itsm.approval.decide" => itsm_approval_decide(e, p),
        "adapter.cron.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["adapterId", "limit"])?;
            let mut sql = "SELECT c.id FROM adapter_sync_crons c WHERE 1=1".to_string();
            let mut args: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(a) = s(p, "adapterId") {
                let row = adapter_row(e, &a)?;
                args.push(row["id"].as_str().unwrap_or_default().to_string().into());
                sql += &format!(" AND c.adapter_id=?{}", args.len());
            }
            sql += &format!(" ORDER BY c.created_at,c.id LIMIT {}", limit(p)?);
            let mut st = e.conn.prepare(&sql)?;
            let ids: Vec<String> = st.query_map(
                rusqlite::params_from_iter(args.iter()), |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(st);
            let items = ids.iter().map(|id| cron_row(e, id))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"items": items}))
        }
        "adapter.webhook.get" => webhook_get(e, p),
        "adapter.webhook.createOrRotate" => webhook_create_or_rotate(e, p),
        "adapter.webhook.disable" => webhook_disable(e, p),
        "adapter.webhook.test" => webhook_test(e, p),
        "adapter.webhook.receive" => webhook_receive(e, p),
        "adapter.cron.create" => cron_create(e, p),
        "adapter.cron.update" => cron_update(e, p),
        "adapter.cron.delete" => cron_delete(e, p),
        "adapter.cron.runNow" => cron_run_now(e, p),
        "adapter.syncRun.list" => {
            require(e, p, method, PERM_READ)?;
            reject_unknown(p, &["adapterId", "limit"])?;
            let adapter = adapter_row(e, &req(p, "adapterId")?)?;
            let mut st = e.conn.prepare(&format!(
                "SELECT id,status,counts_json,error,started_by,started_at,finished_at FROM adapter_sync_runs WHERE adapter_id=?1 ORDER BY started_at DESC,id DESC LIMIT {}",
                limit(p)?))?;
            let rows = st.query_map(params![adapter["id"].as_str()], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"status":r.get::<_,String>(1)?,
                    "counts":serde_json::from_str::<Value>(&r.get::<_,String>(2)?).unwrap_or(Value::Null),
                    "error":r.get::<_,Option<String>>(3)?,"startedBy":r.get::<_,String>(4)?,
                    "startedAt":r.get::<_,String>(5)?,"finishedAt":r.get::<_,Option<String>>(6)?}))
            })?;
            Ok(json!({"items": rows.collect::<Result<Vec<_>, _>>()?}))
        }
        _ => Err(ApiError::validation("unknown adapter method")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ssrf_policy() {
        // metadata/link-local always refused, even with flag
        assert!(check_ip(&"169.254.169.254".parse().unwrap(), true).is_err());
        assert!(check_ip(&"fe80::1".parse().unwrap(), true).is_err());
        assert!(check_ip(&"::ffff:169.254.169.254".parse().unwrap(), true).is_err());
        assert!(check_ip(&"64:ff9b::a9fe:a9fe".parse().unwrap(), true).is_err());
        assert!(check_ip(&"::ffff:192.168.1.18".parse().unwrap(), false).is_err());
        assert!(check_ip(&"::ffff:8.8.8.8".parse().unwrap(), false).is_ok());
        assert!(check_ip(&"0.0.0.0".parse().unwrap(), true).is_err());
        // private/loopback need flag
        assert!(check_ip(&"192.168.1.18".parse().unwrap(), false).is_err());
        assert!(check_ip(&"192.168.1.18".parse().unwrap(), true).is_ok());
        assert!(check_ip(&"127.0.0.1".parse().unwrap(), false).is_err());
        assert!(check_ip(&"100.64.1.1".parse().unwrap(), false).is_err());
        // public ok
        assert!(check_ip(&"8.8.8.8".parse().unwrap(), false).is_ok());
        // url rules
        assert!(parse_base_url("https://user:pw@example.com").is_err());
        assert!(parse_base_url("ftp://example.com").is_err());
        assert!(parse_base_url("https://example.com/../etc").is_err());
        let u = parse_base_url("http://192.168.1.18:50034/").unwrap();
        assert!(check_url_policy(&u, false, false, false).is_err());
        assert!(check_url_policy(&u, true, false, false).is_err()); // http non-loopback
        assert!(check_url_policy(&u, true, true, false).is_ok());
        let u = parse_base_url("http://127.0.0.1:8080").unwrap();
        assert!(check_url_policy(&u, true, false, false).is_ok());
        assert!(validate_health_path("//evil.example/x").is_err());
        assert!(validate_health_path("/../etc").is_err());
        assert!(validate_health_path("/api/status/").is_ok());
        // #99 netsot external id fallback
        assert_eq!(netsot_external_id("site", &json!({"slug":"pune"})).unwrap(), "site:pune");
        assert_eq!(netsot_external_id("device", &json!({"external_id":"d1"})).unwrap(), "d1");
        assert!(netsot_external_id("prefix", &json!({})).is_none());
        // #100 itsm stage map
        assert_eq!(itsm_stage_target("change", "assess"), Some("assess"));
        assert_eq!(itsm_stage_target("change", "authorize"), Some("authorize"));
        assert_eq!(itsm_stage_target("change", "scheduled"), Some("scheduled"));
        assert_eq!(itsm_stage_target("incident", "ack"), Some("assigned"));
        assert_eq!(itsm_stage_target("incident", "in-progress"), Some("in_progress"));
        assert_eq!(itsm_stage_target("incident", "resolve"), Some("resolved"));
        assert!(itsm_stage_target("incident", "assess").is_none());
        assert!(itsm_stage_target("approval", "approved").is_none());
    }
    #[test]
    fn cron_parser_and_next() {
        let at = |s: &str| parse_planned(s).unwrap();
        let next = |expr: &str, from: &str| {
            parse_cron(expr).unwrap().next_after(at(from))
                .map(cron_fmt)
        };
        // presets + strictly-after, minute aligned
        assert_eq!(next("*/5 * * * *", "2026-12-17T12:02:30Z").as_deref(),
                   Some("2026-12-17T12:05:00Z"));
        assert_eq!(next("*/15 * * * *", "2026-12-17T12:15:00Z").as_deref(),
                   Some("2026-12-17T12:30:00Z"));
        assert_eq!(next("0 * * * *", "2026-12-17T12:00:00Z").as_deref(),
                   Some("2026-12-17T13:00:00Z"));
        assert_eq!(next("30 2 * * *", "2026-12-17T12:00:00Z").as_deref(),
                   Some("2026-12-18T02:30:00Z"));
        // lists, ranges, range-step, a/n
        assert_eq!(next("0,30 9-17 * * 1-5", "2026-12-19T12:00:00Z").as_deref(),
                   Some("2026-12-21T09:00:00Z")); // Sat -> Mon
        assert_eq!(next("0 9-17/2 * * *", "2026-12-17T10:00:00Z").as_deref(),
                   Some("2026-12-17T11:00:00Z"));
        assert_eq!(next("5/20 * * * *", "2026-12-17T12:06:00Z").as_deref(),
                   Some("2026-12-17T12:25:00Z"));
        // Sunday as 0 and 7; month/day, leap day
        assert_eq!(next("0 0 * * 0", "2026-12-17T12:00:00Z").as_deref(),
                   Some("2026-12-20T00:00:00Z"));
        assert_eq!(next("0 0 * * 7", "2026-12-17T12:00:00Z").as_deref(),
                   Some("2026-12-20T00:00:00Z"));
        assert_eq!(next("0 0 29 2 *", "2027-03-01T00:00:00Z").as_deref(),
                   Some("2028-02-29T00:00:00Z"));
        // dom+dow both restricted = OR (1st of month OR Monday)
        assert_eq!(next("0 0 1 * 1", "2026-12-17T12:00:00Z").as_deref(),
                   Some("2026-12-21T00:00:00Z"));
        // impossible date parses but never runs
        assert_eq!(next("0 0 30 2 *", "2026-12-17T12:00:00Z"), None);
        // loud validation
        for bad in ["* * * *", "* * * * * *", "60 * * * *", "* 24 * * *",
                    "* * 0 * *", "* * * 13 *", "* * * * 8", "*/0 * * * *",
                    "5-1 * * * *", "a * * * *", "1,,2 * * * *",
                    "*/x * * * *", "1- * * * *", ""] {
            assert!(parse_cron(bad).is_err(), "should reject: {bad}");
        }
        assert_eq!(parse_cron("  */5   * * * * ").unwrap().normalized,
                   "*/5 * * * *");
    }
    #[test]
    fn itsm_implement_window() {
        let now = parse_planned("2026-12-17T12:00:00Z").unwrap();
        // implement + open window fires; no planned_start fires too
        assert!(in_implement_window(Some("implement"), None,
            Some("2026-12-17T00:00:00Z"), Some("2026-12-18T00:00:00Z"), now));
        assert!(in_implement_window(None, Some("implement"), None, None, now));
        assert!(in_implement_window(Some("implement"), None, None,
            Some("2026-12-18 00:00:00"), now)); // naive = UTC
        // not implement / window not open / window closed / unreadable
        assert!(!in_implement_window(Some("scheduled"), None, None, None, now));
        assert!(!in_implement_window(Some("implement"), None,
            Some("2026-12-18T00:00:00Z"), None, now));
        assert!(!in_implement_window(Some("implement"), None,
            Some("2026-12-16T00:00:00Z"), Some("2026-12-17T00:00:00Z"), now));
        assert!(!in_implement_window(Some("implement"), None,
            Some("not-a-date"), None, now));
        // detail segments replace, never grow
        let d = detail_segment("approved by a | close-loop: failed x",
                               "close-loop:", "close-loop: sent y");
        assert_eq!(d, "approved by a | close-loop: sent y");
    }
    #[test]
    fn webhook_hmac_and_timestamp() {
        // Independent vectors (python hmac): secret "secret",
        // body {"event":"created"}.
        let body = br#"{"event":"created"}"#;
        let sha256 = "74e1c80b3590da2bf380221609511ac0d4c3401a4aaa4c14dae3f899ee6f9bd0";
        let sha512 = "9991f540238f51a6b3e398b2c407d68e43f19b32b71457a4726343927db78ce2bce3e498410b6446d4525e0d92c6d93d6c42a08d887bea11ed8117fe2006534d";
        assert!(webhook_verify("secret", body,
            Some(&format!("sha256={sha256}")), None));
        assert!(webhook_verify("secret", body, Some(sha256), None));
        // NetBox native X-Hook-Signature (HMAC-SHA512 hex)
        assert!(webhook_verify("secret", body, None, Some(sha512)));
        // bad secret / tampered body / garbage / missing all fail
        assert!(!webhook_verify("wrong", body,
            Some(&format!("sha256={sha256}")), None));
        assert!(!webhook_verify("secret", br#"{"event":"deleted"}"#,
            Some(&format!("sha256={sha256}")), None));
        assert!(!webhook_verify("secret", body, Some("sha256=zz"), None));
        assert!(!webhook_verify("secret", body, Some("sha256=abcd"), None));
        assert!(!webhook_verify("secret", body, None, Some(sha256)));
        assert!(!webhook_verify("secret", body, None, None));
        assert!(!webhook_verify("secret", body, Some(""), Some("")));
        // timestamp window +-5 min, unix + RFC3339
        let now = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        assert!(webhook_timestamp_ok("1800000000", now));
        assert!(webhook_timestamp_ok("1799999700", now)); // -300s edge
        assert!(webhook_timestamp_ok("1800000300", now)); // +300s edge
        assert!(!webhook_timestamp_ok("1799999699", now));
        assert!(!webhook_timestamp_ok("1800000301", now));
        assert!(webhook_timestamp_ok(&now.to_rfc3339(), now));
        assert!(!webhook_timestamp_ok("not-a-time", now));
        assert!(!webhook_timestamp_ok("", now));
        // event type extraction + sanitising
        assert_eq!(webhook_event_type(&json!({}),
            r#"{"event":"created","model":"device"}"#).as_deref(),
            Some("created"));
        assert_eq!(webhook_event_type(&json!({"eventType":"change.updated"}),
            "{}").as_deref(), Some("change.updated"));
        assert_eq!(webhook_event_type(&json!({}), "not json"), None);
    }
}
