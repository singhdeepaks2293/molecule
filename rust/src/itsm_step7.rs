//! ITSM Step 7 — adapter framework (Track C).
//!
//! Rust engine implementation of the adapter framework
//! (`docs/itsm/MOLECULE_ITSM_ADAPTER_FRAMEWORK.md`), canonical
//! normalization (`MOLECULE_ITSM_CANONICAL_NORMALIZATION.md`), the
//! synchronization engine (`MOLECULE_ITSM_SYNCHRONIZATION_ENGINE.md`)
//! and the generic REST/OpenAPI adapter
//! (`MOLECULE_ITSM_GENERIC_REST_OPENAPI_ADAPTER.md`), migration v9.
//!
//! Rules enforced here (all engine-side, never UI-only):
//!
//! * **Registry first.** No adapter runs without registration. The
//!   v9 migration seeds all 10 platforms; only `generic-rest` is
//!   `implemented` in Step 7. The 8 platform adapters are registered
//!   as `not-implemented` (Step 8, D-12 order) and refuse every
//!   operation with a typed `unsupported` error naming Step 8.
//!   Step 8 (`rust/src/itsm_step8.rs`, migration v10) flips 7 of
//!   them to `implemented`; SMAX stays gated (S-08, no pinnable
//!   version) and keeps refusing with its gate reason.
//! * **No bypass.** Adapters never write canonical records, SQLite,
//!   the audit chain, or the outbox directly. The sync engine
//!   normalizes through the mapping, then writes mirrors with the
//!   engine's own domain operations (direct incident-row insert with
//!   external ownership, the same shape Step 2 seeded for mirrors).
//!   All writes go through this module's permission checks.
//! * **Ownership (S-01).** Imported records are external-owned
//!   read-only mirrors (inbound only). The mapper rejects at
//!   validation time any declaration routing writes into a field the
//!   target does not own. Ownership changes require explicit
//!   confirmation and are audited.
//! * **Manual review by default (S-02).** The trusted-instance list
//!   starts empty. Only `Fully normalized` records from a trusted
//!   instance auto-import; everything else lands in the review queue.
//!   Trusted auto-import is an explicit, audited, Admin opt-in that
//!   additionally requires an approved mapping and a successful
//!   tenant verification.
//! * **Closed by default (S-03).** A field with no declared
//!   direction is `disabled`. Approval/execution/verification state
//!   is never inbound-updatable.
//! * **No global last-write-wins (S-04).** Owner-wins per field,
//!   safe merge of disjoint fields, contested same-field with no
//!   ownership rule goes to manual review.
//! * **Attachments by reference only (S-05).** Never bulk-downloaded
//!   into events or the outbox; fetched on demand (not implemented
//!   in Step 7 — references are stored, contents are never fetched).
//! * **Polling/outbound-only (D-13).** No inbound webhook listener
//!   ships in v1. The listener's security design is a document
//!   (`docs/itsm/MOLECULE_ITSM_STEP7_WEBHOOK_DESIGN.md`), not code.
//! * **Plaintext HTTP only to loopback (D-18),** behind an explicit
//!   permission-gated per-instance setting naming the endpoint.
//!   Standard CA validation, no TLS pinning (D-14) — and no TLS at
//!   all in this build: there is no TLS client crate in the approved
//!   list, so `https:` URLs are refused with a typed `unsupported`
//!   error (OPEN-7-1) instead of being fetched insecurely. Every
//!   verifiable Step 7 connection therefore runs against a loopback
//!   stub in tests. Nothing here connects to a real tenant.
//! * **No numeric quota is coded against any platform** — the
//!   research found none verifiable. Rate limiting honours
//!   `Retry-After` / 429 with backoff; the sender backs off the
//!   instance, never hammers it.
//! * **No secrets in events, logs, or audit.** Credential values
//!   live only in the engine secret store (AES-256-GCM); instances
//!   hold a secret reference. Event payloads carry ids, states,
//!   codes, and counts only.
//! * **Outbound writes do not exist in Step 7.** The poller is
//!   inbound-only. Reverse transformation exists as a dry-run
//!   preview in the generic adapter; no outbound send path ships.
//!   (OPEN-7-4.)

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::{
    crypto,
    engine::{now_str, Engine, SessionCtx},
    error::{ApiError, ErrorCode},
    itsm,
};

/// Step 7 permissions (D-01 minimal additive set; assignment in the
/// permission matrix note, Step 7 section).
pub const PERM_INTEGRATION_ADMIN: &str = "integration:admin";
pub const PERM_SYNC_MANAGE: &str = "itsm.sync:manage";

/// Capability dimensions (adapter framework §3.1).
pub const CAPABILITIES: &[&str] = &[
    "incidents.read",
    "incidents.write",
    "changes.read",
    "changes.write",
    "problems.read",
    "problems.write",
    "requests.read",
    "requests.write",
    "cmdb.read",
    "cmdb.write",
    "comments",
    "worklogs",
    "attachments",
    "webhooks",
    "incremental_poll",
    "bulk_import",
    "bulk_export",
    "sla.read",
    "approvals.read",
    "approvals.write",
    "knowledge.read",
    "users.read",
    "groups.read",
];

/// Capability states (spec §6.2 verbatim).
pub const CAPABILITY_STATES: &[&str] = &[
    "supported_verified",
    "supported_untested",
    "unsupported",
    "permission_denied",
    "not_configured",
    "temporarily_unavailable",
    "unknown",
];

/// Aggregates the mapping/normalization model covers.
pub const AGGREGATES: &[&str] = &[
    "incident",
    "change",
    "problem",
    "request",
    "ci",
    "knowledge",
];

/// Canonical fields that may be mapped, per aggregate (normalization
/// doc §2 Layer 1, proposed cores). Approval/execution/verification
/// state are deliberately absent: they are never inbound-updatable
/// (S-03) and any mapping naming them is refused.
pub(crate) fn canonical_fields(aggregate: &str) -> &'static [&'static str] {
    match aggregate {
        "incident" => &[
            "title",
            "description",
            "priority",
            "urgency",
            "impact",
            "category",
            "lifecycleState",
            "assignee",
            "reporter",
            "ciIds",
            "createdAt",
            "updatedAt",
        ],
        "change" => &[
            "title",
            "description",
            "type",
            "risk",
            "lifecycleState",
            "createdAt",
            "updatedAt",
        ],
        "problem" => &[
            "title",
            "description",
            "category",
            "lifecycleState",
            "createdAt",
            "updatedAt",
        ],
        "request" => &[
            "title",
            "description",
            "priority",
            "lifecycleState",
            "createdAt",
            "updatedAt",
        ],
        "ci" => &[
            "name",
            "ciType",
            "status",
            "owner",
            "createdAt",
            "updatedAt",
        ],
        "knowledge" => &["title", "body", "category", "createdAt", "updatedAt"],
        _ => &[],
    }
}

/// Canonical fields that are never inbound-updatable under any mapping
/// (S-03): approval/execution/verification state and audit fields.
const NEVER_INBOUND: &[&str] = &[
    "approvalState",
    "executionState",
    "verificationState",
    "createdBy",
    "updatedBy",
    "audit",
];

/// Directions (synchronization doc §2.2). Field level wins over record
/// level; undeclared = `disabled`.
const DIRECTIONS: &[&str] = &[
    "inbound",
    "outbound",
    "bidirectional",
    "read-only-mirror",
    "disabled",
];

/// Event payload cap for snapshots (normalization doc §2: same 256 KiB
/// discipline as events).
const MAX_SNAPSHOT_BYTES: usize = 256 * 1024;
/// OpenAPI document cap (generic adapter doc §2: 5 MiB proposed).
const MAX_OPENAPI_BYTES: usize = 5 * 1024 * 1024;
/// OpenAPI parser bounds (generic adapter doc §4.4: depth 50, nodes
/// 100k proposed).
const MAX_OPENAPI_DEPTH: usize = 50;
const MAX_OPENAPI_NODES: usize = 100_000;
/// Poller bounds (adapter framework §5: bounded, paged, loop-safe).
const MAX_PAGES_PER_RUN: usize = 100;
const MAX_RECORDS_PER_RUN: usize = 10_000;
/// HTTP timeouts (generic adapter doc §4.2: connect 10 s, read 30 s).
const HTTP_CONNECT_TIMEOUT_MS: u64 = 10_000;
const HTTP_READ_TIMEOUT_MS: u64 = 30_000;
/// Default backoff when a platform sends 429 without Retry-After.
pub(crate) const DEFAULT_RETRY_AFTER_SECS: u64 = 60;
/// Loop circuit breaker (sync doc §6: 3 cycles in 5 min proposed).
const LOOP_SUSPECT_THRESHOLD: i64 = 3;

// ---------------------------------------------------------------------------
// Typed adapter errors (adapter framework §5.4 / §6.3)
// ---------------------------------------------------------------------------

/// Typed adapter error. Never a bare string: the code is the contract
/// and `retryable` is part of the type.
#[derive(Debug, Clone)]
pub enum AdapterError {
    Connection(String),
    Auth(String),
    Version(String),
    Validation(String),
    RateLimited {
        retry_after_secs: u64,
        message: String,
    },
    NotFound(String),
    Conflict(String),
    UnsupportedCapability(String),
    Timeout(String),
    Unknown(String),
}

impl AdapterError {
    pub fn code(&self) -> &'static str {
        match self {
            AdapterError::Connection(_) => "connection_failed",
            AdapterError::Auth(_) => "auth_failed",
            AdapterError::Version(_) => "version_unsupported",
            AdapterError::Validation(_) => "validation_failed",
            AdapterError::RateLimited { .. } => "rate_limited",
            AdapterError::NotFound(_) => "not_found",
            AdapterError::Conflict(_) => "conflict",
            AdapterError::UnsupportedCapability(_) => "unsupported_capability",
            AdapterError::Timeout(_) => "timeout",
            AdapterError::Unknown(_) => "unknown",
        }
    }

    pub fn message(&self) -> String {
        match self {
            AdapterError::Connection(m)
            | AdapterError::Auth(m)
            | AdapterError::Version(m)
            | AdapterError::Validation(m)
            | AdapterError::NotFound(m)
            | AdapterError::Conflict(m)
            | AdapterError::UnsupportedCapability(m)
            | AdapterError::Timeout(m)
            | AdapterError::Unknown(m) => m.clone(),
            AdapterError::RateLimited { message, .. } => message.clone(),
        }
    }

    pub fn retryable(&self) -> bool {
        matches!(
            self,
            AdapterError::Connection(_)
                | AdapterError::RateLimited { .. }
                | AdapterError::Timeout(_)
        )
    }

    pub fn to_api_error(&self) -> ApiError {
        match self {
            AdapterError::UnsupportedCapability(_) => {
                ApiError::new(ErrorCode::UnsupportedCapability, self.message())
            }
            AdapterError::Conflict(_) => ApiError::new(ErrorCode::Conflict, self.message()),
            AdapterError::Validation(_) => ApiError::validation(self.message()),
            _ => ApiError::unknown(format!("{}: {}", self.code(), self.message())),
        }
    }
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn p_limit(params: &Value) -> i64 {
    params
        .get("limit")
        .and_then(|v| v.as_i64())
        .filter(|n| (1..=200).contains(n))
        .unwrap_or(50)
}

fn p_offset(params: &Value) -> i64 {
    params
        .get("offset")
        .and_then(|v| v.as_i64())
        .filter(|n| *n >= 0)
        .unwrap_or(0)
}

fn has_perm(ctx: &SessionCtx, perm: &str) -> bool {
    ctx.permissions.iter().any(|p| p == perm)
}

/// Read-level access to integration configuration: `integration:admin`
/// or `itsm.sync:manage`.
fn require_integration_read(
    engine: &Engine,
    params: &Value,
    method: &str,
) -> Result<SessionCtx, ApiError> {
    let ctx = engine.require_session(params, method, None)?;
    if has_perm(&ctx, PERM_INTEGRATION_ADMIN) || has_perm(&ctx, PERM_SYNC_MANAGE) {
        Ok(ctx)
    } else {
        Err(ApiError::denied(format!(
            "Missing permission: {PERM_INTEGRATION_ADMIN} or {PERM_SYNC_MANAGE}"
        )))
    }
}

fn audit_integration(
    engine: &Engine,
    ctx: &SessionCtx,
    action: &str,
    resource: &str,
    result: &str,
    reason: &str,
) {
    let _ = engine.audit(&ctx.username, action, resource, result, reason);
}

/// Emit one Step 7 integration/sync event inside the caller's
/// transaction. Payloads carry ids, states, codes, and counts only.
#[allow(clippy::too_many_arguments)]
fn emit_integration(
    engine: &Engine,
    event_type: &str,
    entity_type: &str,
    entity_id: &str,
    ctx: &SessionCtx,
    payload: Value,
) -> Result<String, ApiError> {
    itsm::enqueue_event_for(
        &engine.conn,
        &engine.instance_id,
        entity_type,
        event_type,
        entity_id,
        entity_id,
        ctx,
        None,
        None,
        payload,
    )
}

fn row_json(row: &rusqlite::Row, cols: &[&str]) -> rusqlite::Result<Value> {
    let mut map = Map::new();
    for (i, col) in cols.iter().enumerate() {
        let v: rusqlite::types::Value = row.get(i)?;
        map.insert(
            col.to_string(),
            match v {
                rusqlite::types::Value::Null => Value::Null,
                rusqlite::types::Value::Integer(n) => json!(n),
                rusqlite::types::Value::Real(f) => json!(f),
                rusqlite::types::Value::Text(s) => Value::String(s),
                rusqlite::types::Value::Blob(b) => {
                    Value::String(String::from_utf8_lossy(&b).into_owned())
                }
            },
        );
    }
    Ok(Value::Object(map))
}

/// Compare dotted versions. `floor` may be `3.x` (major match),
/// `odatav2` (Ivanti alias for v2), or a plain dotted version.
/// Returns true when `candidate` is at or above `floor`.
fn version_gte(candidate: &str, floor: &str) -> bool {
    if floor.is_empty() {
        return false; // No floor pinned (SMAX, S-08): nothing is accepted.
    }
    let norm = |v: &str| -> String {
        let v = v.trim().to_ascii_lowercase();
        let v = v.strip_prefix('v').unwrap_or(&v);
        let v = v.strip_prefix("odata").unwrap_or(v);
        v.strip_prefix('v').unwrap_or(v).to_string()
    };
    let c = norm(candidate);
    let f = norm(floor);
    if let Some(major) = f.strip_suffix(".x") {
        return c.split('.').next() == Some(major);
    }
    let parse = |v: &str| -> Vec<u64> {
        v.split(['.', '-', '_'])
            .filter_map(|p| p.parse::<u64>().ok())
            .collect()
    };
    let (cv, fv) = (parse(&c), parse(&f));
    if cv.is_empty() || fv.is_empty() {
        return c == f;
    }
    let len = cv.len().max(fv.len());
    for i in 0..len {
        let (a, b) = (
            cv.get(i).copied().unwrap_or(0),
            fv.get(i).copied().unwrap_or(0),
        );
        if a != b {
            return a > b;
        }
    }
    true
}

/// Parse an RFC 3339 timestamp; returns None when unparseable.
fn parse_ts(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&chrono::Utc))
}

// ---------------------------------------------------------------------------
// Minimal std-only HTTP client (no new crates)
//
// Only `http:` is supported in this build: there is no TLS client crate
// in the approved list, so `https:` is refused with a typed
// `unsupported_capability` error (OPEN-7-1) rather than fetched
// insecurely. Plaintext HTTP is refused unless the resolved address is
// loopback AND the instance allows plaintext loopback (D-18). DNS is
// resolved by the engine and the resolved address is checked and
// connected to (SSRF defence: resolve -> validate -> connect).
// ---------------------------------------------------------------------------

pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn retry_after_secs(&self) -> Option<u64> {
        self.header("retry-after")
            .and_then(|v| v.trim().parse::<u64>().ok())
    }
}

struct ParsedUrl {
    host: String,
    port: u16,
    path: String,
}

fn parse_http_url(url: &str) -> Result<ParsedUrl, AdapterError> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| {
            if url.starts_with("https://") {
                AdapterError::UnsupportedCapability(
                    "https connections are not supported in this build: no TLS client crate is approved yet (OPEN-7-1); refusing rather than fetching over TLS without verification"
                        .to_string(),
                )
            } else {
                AdapterError::Validation(format!(
                    "Only http:// URLs are supported by this build; refusing '{url}'"
                ))
            }
        })?;
    if rest.contains('@') {
        return Err(AdapterError::Validation(
            "Credentials in URLs are forbidden; use the engine secret store".to_string(),
        ));
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() {
        return Err(AdapterError::Validation("URL has no host".to_string()));
    }
    let (host, port) = match authority.rfind(':') {
        Some(i)
            if !authority[i + 1..].is_empty()
                && authority[i + 1..].chars().all(|c| c.is_ascii_digit()) =>
        {
            (
                authority[..i].to_string(),
                authority[i + 1..]
                    .parse::<u16>()
                    .map_err(|_| AdapterError::Validation("Bad port in URL".to_string()))?,
            )
        }
        _ => (authority.to_string(), 80u16),
    };
    if host.is_empty() {
        return Err(AdapterError::Validation("URL has no host".to_string()));
    }
    Ok(ParsedUrl {
        host,
        port,
        path: if path.is_empty() {
            "/".to_string()
        } else {
            path
        },
    })
}

/// One HTTP request. `allow_loopback_plaintext` is the instance's
/// D-18 setting; the host must resolve to loopback for plaintext.
/// `accept` overrides the default `Accept: application/json` header
/// (SolarWinds versions via `Accept: application/vnd.samanage.v2.1+json`).
fn http_request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    allow_loopback_plaintext: bool,
) -> Result<HttpResponse, AdapterError> {
    http_request_accept(method, url, headers, body, allow_loopback_plaintext, None)
}

fn http_request_accept(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    allow_loopback_plaintext: bool,
    accept: Option<&str>,
) -> Result<HttpResponse, AdapterError> {
    let parsed = parse_http_url(url)?;
    // Resolve and validate BEFORE connecting (DNS rebinding defence).
    let addrs: Vec<std::net::SocketAddr> = format!("{}:{}", parsed.host, parsed.port)
        .to_socket_addrs()
        .map_err(|e| {
            AdapterError::Connection(format!("DNS resolution failed for '{}': {e}", parsed.host))
        })?
        .collect();
    let addr = addrs.into_iter().next().ok_or_else(|| {
        AdapterError::Connection(format!("No address resolved for '{}'", parsed.host))
    })?;
    let ip = addr.ip();
    if !ip.is_loopback() {
        return Err(AdapterError::Connection(format!(
            "Plaintext HTTP refused: '{}' resolves to {ip}, which is not loopback (D-18: plaintext HTTP only to 127.0.0.1/::1)",
            parsed.host
        )));
    }
    if !allow_loopback_plaintext {
        return Err(AdapterError::Connection(format!(
            "Plaintext HTTP to loopback '{}' refused: the instance does not allow plaintext loopback (D-18 setting allowPlaintextLoopback is off)",
            parsed.host
        )));
    }
    let connect_timeout = Duration::from_millis(HTTP_CONNECT_TIMEOUT_MS);
    let mut stream = TcpStream::connect_timeout(&addr, connect_timeout).map_err(|e| {
        AdapterError::Connection(format!("Connection to {} failed: {e}", parsed.host))
    })?;
    stream
        .set_read_timeout(Some(Duration::from_millis(HTTP_READ_TIMEOUT_MS)))
        .map_err(|e| AdapterError::Unknown(format!("Failed to set read timeout: {e}")))?;
    stream
        .set_write_timeout(Some(Duration::from_millis(HTTP_READ_TIMEOUT_MS)))
        .map_err(|e| AdapterError::Unknown(format!("Failed to set write timeout: {e}")))?;
    let mut req = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept: {}\r\n",
        parsed.path,
        parsed.host,
        accept.unwrap_or("application/json")
    );
    for (k, v) in headers {
        // Header values are never logged; values here come only from the
        // secret store or fixed strings, never from URL query params.
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
        req.push_str("Content-Type: application/json\r\n");
    }
    req.push_str("\r\n");
    stream
        .write_all(req.as_bytes())
        .map_err(|e| AdapterError::Connection(format!("Failed to send request: {e}")))?;
    if let Some(b) = body {
        stream
            .write_all(b)
            .map_err(|e| AdapterError::Connection(format!("Failed to send request body: {e}")))?;
    }
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| AdapterError::Timeout(format!("Read timed out or failed: {e}")))?;
    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> Result<HttpResponse, AdapterError> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| {
            AdapterError::Validation("Malformed HTTP response (no header terminator)".to_string())
        })?;
    let (head, body) = raw.split_at(split);
    let body = &body[4..];
    let head_text = String::from_utf8_lossy(head).into_owned();
    let mut lines = head_text.lines();
    let status_line = lines.next().ok_or_else(|| {
        AdapterError::Validation("Malformed HTTP response (no status line)".to_string())
    })?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| {
            AdapterError::Validation(format!("Malformed HTTP status line: '{status_line}'"))
        })?;
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let resp = HttpResponse {
        status,
        headers,
        body: body.to_vec(),
    };
    // Chunked transfer decoding (minimal, bounded).
    if resp
        .header("transfer-encoding")
        .map(|v| v.to_ascii_lowercase().contains("chunked"))
        .unwrap_or(false)
    {
        let decoded = decode_chunked(&resp.body)?;
        return Ok(HttpResponse {
            status: resp.status,
            headers: resp.headers,
            body: decoded,
        });
    }
    Ok(resp)
}

fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, AdapterError> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let end = body[pos..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| AdapterError::Validation("Malformed chunked body".to_string()))?
            + pos;
        let size_str = String::from_utf8_lossy(&body[pos..end]).into_owned();
        let size = usize::from_str_radix(size_str.trim(), 16).map_err(|_| {
            AdapterError::Validation("Malformed chunk size in chunked body".to_string())
        })?;
        if size == 0 {
            break;
        }
        if out.len() + size > MAX_SNAPSHOT_BYTES * 4 {
            return Err(AdapterError::Validation(
                "Chunked response exceeds the bounded size".to_string(),
            ));
        }
        let start = end + 2;
        if start + size > body.len() {
            return Err(AdapterError::Validation(
                "Truncated chunked body".to_string(),
            ));
        }
        out.extend_from_slice(&body[start..start + size]);
        pos = start + size + 2;
        if pos > body.len() {
            break;
        }
    }
    Ok(out)
}

/// Map an HTTP status to the typed adapter error (never string-matched
/// by callers: the code is the contract). Shared with Step 8, which
/// adds per-platform specials (e.g. SolarWinds 406) on top.
pub(crate) fn http_status_error(status: u16, body_excerpt: &str) -> AdapterError {
    match status {
        401 | 403 => {
            AdapterError::Auth(format!("Platform rejected the credentials (HTTP {status})"))
        }
        404 => AdapterError::NotFound(format!("Platform returned 404: {body_excerpt}")),
        409 => AdapterError::Conflict(format!("Platform returned 409: {body_excerpt}")),
        429 => AdapterError::RateLimited {
            retry_after_secs: DEFAULT_RETRY_AFTER_SECS,
            message: "Platform rate-limited the request (HTTP 429)".to_string(),
        },
        400..=499 => {
            AdapterError::Validation(format!("Platform returned HTTP {status}: {body_excerpt}"))
        }
        500..=599 => {
            AdapterError::Connection(format!("Platform returned HTTP {status}: {body_excerpt}"))
        }
        _ => AdapterError::Unknown(format!("Platform returned HTTP {status}")),
    }
}

fn body_excerpt(resp: &HttpResponse) -> String {
    let t = resp.body_text();
    let t: String = t.chars().take(200).collect();
    t.replace(['\n', '\r'], " ")
}

// ---------------------------------------------------------------------------
// Adapter registry + instances
// ---------------------------------------------------------------------------

const ADAPTER_COLS: &[&str] = &[
    "adapter_key",
    "name",
    "platform",
    "adapter_version",
    "api_versions_json",
    "min_api_version",
    "capabilities_json",
    "event_types_json",
    "implementation",
    "notes",
    "created_at",
];

fn adapter_row_to_json(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let raw = row_json(row, ADAPTER_COLS)?;
    let mut obj = raw.as_object().unwrap().clone();
    for key in ["api_versions_json", "capabilities_json", "event_types_json"] {
        let v: Value = obj
            .get(key)
            .and_then(|s| s.as_str())
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Array(vec![]));
        let camel = match key {
            "api_versions_json" => "apiVersions",
            "capabilities_json" => "capabilities",
            _ => "eventTypes",
        };
        obj.insert(camel.to_string(), v);
        obj.remove(key);
    }
    obj.insert(
        "adapterKey".to_string(),
        obj.get("adapter_key").cloned().unwrap_or(Value::Null),
    );
    obj.insert(
        "adapterVersion".to_string(),
        obj.get("adapter_version").cloned().unwrap_or(Value::Null),
    );
    obj.insert(
        "minApiVersion".to_string(),
        obj.get("min_api_version").cloned().unwrap_or(Value::Null),
    );
    obj.remove("adapter_key");
    obj.remove("adapter_version");
    obj.remove("min_api_version");
    obj.remove("created_at");
    Ok(Value::Object(obj))
}

/// `integration.adapters.list` — the versioned adapter registry. No
/// adapter runs without registration; platform adapters registered as
/// `not-implemented` are listed honestly as such.
pub fn adapters_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "integration.adapters.list", None)?;
    let mut stmt = engine.conn.prepare(
        "SELECT adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at FROM integration_adapters ORDER BY adapter_key ASC",
    ).map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], adapter_row_to_json)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({ "adapters": out }))
}

fn get_adapter(conn: &Connection, key: &str) -> Result<Value, ApiError> {
    let row = conn
        .query_row(
            "SELECT adapter_key, name, platform, adapter_version, api_versions_json, min_api_version, capabilities_json, event_types_json, implementation, notes, created_at FROM integration_adapters WHERE adapter_key = ?1",
            params![key],
            adapter_row_to_json,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::validation(format!("Unknown adapter '{key}': not registered"))
        })?;
    Ok(row)
}

fn require_implemented(adapter: &Value) -> Result<(), ApiError> {
    if adapter.get("implementation").and_then(|v| v.as_str()) != Some("implemented") {
        let key = adapter
            .get("adapterKey")
            .and_then(|v| v.as_str())
            .unwrap_or("?");
        if key == "smax" {
            return Err(ApiError::unsupported(
                "Adapter 'smax' (OpenText SMAX) is gated (S-08): no version floor can be pinned from verified docs, so no operations are available until a version is pinned from verified docs + tenant test".to_string(),
            ));
        }
        return Err(ApiError::unsupported(format!(
            "Adapter '{key}' is registered but not implemented in this build; no operations are available until its build lands"
        )));
    }
    Ok(())
}

const INSTANCE_COLS: &[&str] = &[
    "id",
    "adapter_key",
    "display_name",
    "base_url",
    "api_version",
    "deployment",
    "auth_method",
    "auth_secret_id",
    "enabled",
    "allow_plaintext_loopback",
    "trusted_auto_import",
    "direction_defaults_json",
    "ownership_json",
    "health_state",
    "last_tested_at",
    "last_test_result_json",
    "rate_limit_until",
    "consecutive_429",
    "created_by",
    "created_at",
    "updated_by",
    "updated_at",
    "deleted_at",
    "deleted_by",
];

fn instance_row_to_json(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let raw = row_json(row, INSTANCE_COLS)?;
    let obj = raw.as_object().unwrap().clone();
    let mut out = Map::new();
    let get = |k: &str| obj.get(k).cloned().unwrap_or(Value::Null);
    let parse_json = |k: &str| -> Value {
        get(k)
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null)
    };
    out.insert("id".to_string(), get("id"));
    out.insert("adapterKey".to_string(), get("adapter_key"));
    out.insert("displayName".to_string(), get("display_name"));
    out.insert("baseUrl".to_string(), get("base_url"));
    out.insert("apiVersion".to_string(), get("api_version"));
    out.insert("deployment".to_string(), get("deployment"));
    out.insert("authMethod".to_string(), get("auth_method"));
    // Secret reference only — never a value.
    out.insert("authSecretId".to_string(), get("auth_secret_id"));
    out.insert(
        "enabled".to_string(),
        json!(get("enabled").as_i64().unwrap_or(0) != 0),
    );
    out.insert(
        "allowPlaintextLoopback".to_string(),
        json!(get("allow_plaintext_loopback").as_i64().unwrap_or(0) != 0),
    );
    out.insert(
        "trustedAutoImport".to_string(),
        json!(get("trusted_auto_import").as_i64().unwrap_or(0) != 0),
    );
    out.insert(
        "directionDefaults".to_string(),
        parse_json("direction_defaults_json"),
    );
    out.insert("ownership".to_string(), parse_json("ownership_json"));
    out.insert("healthState".to_string(), get("health_state"));
    out.insert("lastTestedAt".to_string(), get("last_tested_at"));
    out.insert(
        "lastTestResult".to_string(),
        parse_json("last_test_result_json"),
    );
    out.insert("rateLimitUntil".to_string(), get("rate_limit_until"));
    out.insert("consecutive429".to_string(), get("consecutive_429"));
    out.insert("createdBy".to_string(), get("created_by"));
    out.insert("createdAt".to_string(), get("created_at"));
    out.insert("updatedBy".to_string(), get("updated_by"));
    out.insert("updatedAt".to_string(), get("updated_at"));
    out.insert("deletedAt".to_string(), get("deleted_at"));
    out.insert("deletedBy".to_string(), get("deleted_by"));
    Ok(Value::Object(out))
}

fn get_instance(conn: &Connection, id: &str) -> Result<Value, ApiError> {
    conn.query_row(
        "SELECT id, adapter_key, display_name, base_url, api_version, deployment, auth_method, auth_secret_id, enabled, allow_plaintext_loopback, trusted_auto_import, direction_defaults_json, ownership_json, health_state, last_tested_at, last_test_result_json, rate_limit_until, consecutive_429, created_by, created_at, updated_by, updated_at, deleted_at, deleted_by FROM integration_instances WHERE id = ?1",
        params![id],
        instance_row_to_json,
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Unknown integration instance '{id}'")))
}

fn get_live_instance(conn: &Connection, id: &str) -> Result<Value, ApiError> {
    let inst = get_instance(conn, id)?;
    if !inst.get("deletedAt").map(|v| v.is_null()).unwrap_or(false) {
        return Err(ApiError::validation(format!(
            "Integration instance '{id}' is deleted (tombstoned)"
        )));
    }
    Ok(inst)
}

/// Read the credential value for an instance from the engine secret
/// store. The value is used to build one request header and is never
/// stored, logged, or returned.
fn read_auth_secret(
    engine: &Engine,
    instance_id: &str,
    secret_id: &str,
) -> Result<zeroize::Zeroizing<String>, ApiError> {
    // Vault Phase 1: engine-determined consumer identity (the
    // integration instance row), binding checked at every use,
    // audit attempt durable before decryption, Zeroizing end to
    // end (the previous plain-String return is fixed).
    let bytes = crate::vault::resolve(engine, &crate::vault::ResolveRequest {
        principal: "system:integration",
        consumer_type: "integration",
        consumer_id: instance_id,
        secret_ref: secret_id,
        by_name: false,
        lease_id: None,
        production_integration: true,
    }).map_err(|_| {
        ApiError::validation(
            "Auth secret could not be resolved (binding, revocation, expiry, degraded-mode policy, or audit state)"
                .to_string(),
        )
    })?;
    let text = String::from_utf8(bytes.to_vec())
        .map_err(|_| ApiError::validation("Auth secret is not valid UTF-8 text".to_string()))?;
    Ok(zeroize::Zeroizing::new(text))
}

/// Build the auth header for an instance. Generic instances use
/// `api-key` (X-Api-Key), `bearer` (Authorization: Bearer), `basic`
/// (secret value must be `user:password`, Base64-encoded). Platform
/// instances (Step 8) delegate to their adapter profile, which owns
/// the per-platform header shape (`authtoken`, `AR-JWT`,
/// `rest_api_key=`, `X-Samanage-Authorization`, …).
fn auth_header(engine: &Engine, inst: &Value) -> Result<(String, String), ApiError> {
    let secret_id = inst
        .get("authSecretId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let method = inst
        .get("authMethod")
        .and_then(|v| v.as_str())
        .unwrap_or("api-key");
    let adapter_key = inst
        .get("adapterKey")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if let Some(profile) = crate::itsm_step8::profile(adapter_key) {
        let id = secret_id.ok_or_else(|| {
            ApiError::validation(
                "Instance has no auth secret configured (authSecretId); store a credential via secrets.create and set it on the instance first".to_string(),
            )
        })?;
        let instance_id = inst.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let value = read_auth_secret(engine, instance_id, id)?;
        return crate::itsm_step8::platform_auth_header(&profile, method, &value)
            .map_err(|e| e.to_api_error());
    }
    match secret_id {
        None => Err(ApiError::validation(
            "Instance has no auth secret configured (authSecretId); store a credential via secrets.create and set it on the instance first".to_string(),
        )),
        Some(id) => {
            let instance_id = inst.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let value = read_auth_secret(engine, instance_id, id)?;
            match method {
                "api-key" => Ok(("X-Api-Key".to_string(), value.to_string())),
                "bearer" => Ok(("Authorization".to_string(), format!("Bearer {}", *value))),
                "basic" => {
                    if !value.contains(':') {
                        return Err(ApiError::validation(
                            "Basic-auth secret must have the form 'user:password'".to_string(),
                        ));
                    }
                    Ok((
                        "Authorization".to_string(),
                        format!("Basic {}", data_encoding::BASE64.encode(value.as_bytes())),
                    ))
                }
                other => Err(ApiError::validation(format!(
                    "Unknown auth method '{other}' (expected api-key, bearer, or basic)"
                ))),
            }
        }
    }
}

/// `integration.instance.create` — Admin only (credentials involved).
/// The instance starts `unknown` health with no verified connection;
/// nothing about it is treated as verified until a connection test
/// passes. `baseUrl` must be an `http://` loopback URL in this build
/// (https refused — OPEN-7-1); non-loopback plaintext is refused.
pub fn instance_create(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "integration.instance.create",
        Some(PERM_INTEGRATION_ADMIN),
    )?;
    let adapter_key = itsm::p_str(params, "adapterKey")?.to_string();
    let adapter = get_adapter(&engine.conn, &adapter_key)?;
    require_implemented(&adapter)?;
    let display_name = itsm::valid_text(itsm::p_str(params, "displayName")?, "displayName", 128)?;
    let base_url = itsm::p_str(params, "baseUrl")?.trim().to_string();
    let parsed = parse_http_url(&base_url).map_err(|e| e.to_api_error())?;
    if !parsed.host.eq_ignore_ascii_case("localhost")
        && parsed.host != "127.0.0.1"
        && parsed.host != "::1"
    {
        return Err(ApiError::validation(format!(
            "baseUrl host '{}' is not loopback: this build only connects to loopback stubs (no TLS client crate yet — OPEN-7-1; plaintext HTTP to a non-loopback host is refused under D-18)",
            parsed.host
        )));
    }
    let api_version = itsm::p_str(params, "apiVersion")?.trim().to_string();
    let min_version = adapter
        .get("minApiVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !version_gte(&api_version, min_version) {
        return Err(ApiError::validation(format!(
            "API version '{api_version}' is below the reviewed floor '{min_version}' for this adapter (S-08); unsupported versions are refused at connect time"
        )));
    }
    let auth_method = itsm::p_opt_str(params, "authMethod").unwrap_or("api-key");
    if ![
        "api-key",
        "bearer",
        "basic",
        "ar-jwt",
        "rest-api-key",
        "samanage",
    ]
    .contains(&auth_method)
    {
        return Err(ApiError::validation(format!(
            "Unknown auth method '{auth_method}' (expected api-key, bearer, basic, ar-jwt, rest-api-key, or samanage)"
        )));
    }
    // Step 8: the auth method must be one the adapter actually
    // supports (per its dossier). Generic-rest keeps api-key /
    // bearer / basic.
    if let Some(profile) = crate::itsm_step8::profile(&adapter_key) {
        if !profile.auth_methods.iter().any(|m| m.method == auth_method) {
            let allowed: Vec<&str> = profile.auth_methods.iter().map(|m| m.method).collect();
            return Err(ApiError::validation(format!(
                "Adapter '{adapter_key}' does not support auth method '{auth_method}' (supported: {})",
                allowed.join(", ")
            )));
        }
    } else if adapter_key == "generic-rest"
        && !["api-key", "bearer", "basic"].contains(&auth_method)
    {
        return Err(ApiError::validation(format!(
            "Adapter 'generic-rest' does not support auth method '{auth_method}' (supported: api-key, bearer, basic)"
        )));
    }
    if let Some(secret_id) = itsm::p_opt_str(params, "authSecretId") {
        // Reference must exist; the value is never read here.
        let exists: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM secrets WHERE id = ?1",
                params![secret_id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if exists == 0 {
            return Err(ApiError::validation(format!(
                "Auth secret '{secret_id}' does not exist; create it via secrets.create first"
            )));
        }
    }
    let deployment = itsm::p_opt_str(params, "deployment").unwrap_or("cloud");
    if !["cloud", "on-prem", "hybrid"].contains(&deployment) {
        return Err(ApiError::validation(format!(
            "Unknown deployment '{deployment}' (expected cloud, on-prem, or hybrid)"
        )));
    }
    let allow_plaintext = itsm::p_bool(params, "allowPlaintextLoopback", false);
    let id = format!("inst_{}", crypto::new_uuid());
    let now = now_str();
    itsm::in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO integration_instances(id, adapter_key, display_name, base_url, api_version, deployment, auth_method, auth_secret_id, enabled, allow_plaintext_loopback, trusted_auto_import, direction_defaults_json, ownership_json, health_state, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, 0, '{}', '{}', 'unknown', ?10, ?11, ?10, ?11)",
                params![id, adapter_key, display_name, base_url, api_version, deployment, auth_method, itsm::p_opt_str(params, "authSecretId"), allow_plaintext as i64, ctx.username, now],
            )
            .map_err(ApiError::from)?;
        emit_integration(
            engine,
            "itsm.integration.connected",
            "integration_instance",
            &id,
            &ctx,
            json!({"instanceId": id, "adapterKey": adapter_key, "vendor": adapter_key, "product": adapter.get("name"), "deployment": deployment, "apiVersion": api_version, "outcome": "created-unverified"}),
        )?;
        Ok(())
    })?;
    // Vault binding for the new instance consumer.
    if let Some(secret_id) = itsm::p_opt_str(params, "authSecretId") {
        crate::vault::bind(engine, &ctx.username, secret_id, "integration", &id)?;
    }
    audit_integration(
        engine,
        &ctx,
        "integration.instance.create",
        &id,
        "success",
        &format!("adapter {adapter_key} version {api_version}"),
    );
    get_instance(&engine.conn, &id)
}

/// `integration.instance.list` — Admin or sync operator. Secret
/// references are listed; values never are.
pub fn instance_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.instance.list")?;
    let include_deleted = itsm::p_bool(params, "includeDeleted", false);
    let sql = if include_deleted {
        "SELECT id, adapter_key, display_name, base_url, api_version, deployment, auth_method, auth_secret_id, enabled, allow_plaintext_loopback, trusted_auto_import, direction_defaults_json, ownership_json, health_state, last_tested_at, last_test_result_json, rate_limit_until, consecutive_429, created_by, created_at, updated_by, updated_at, deleted_at, deleted_by FROM integration_instances ORDER BY created_at ASC"
    } else {
        "SELECT id, adapter_key, display_name, base_url, api_version, deployment, auth_method, auth_secret_id, enabled, allow_plaintext_loopback, trusted_auto_import, direction_defaults_json, ownership_json, health_state, last_tested_at, last_test_result_json, rate_limit_until, consecutive_429, created_by, created_at, updated_by, updated_at, deleted_at, deleted_by FROM integration_instances WHERE deleted_at IS NULL ORDER BY created_at ASC"
    };
    let mut stmt = engine.conn.prepare(sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], instance_row_to_json)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({ "instances": out }))
}

/// `integration.instance.get`
pub fn instance_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.instance.get")?;
    get_instance(&engine.conn, itsm::p_str(params, "instanceId")?)
}

/// `integration.instance.update` — sync operator for ordinary fields;
/// `allowPlaintextLoopback`, `trustedAutoImport`, and `authSecretId`
/// changes require `integration:admin` (D-18 setting, S-02 Admin
/// opt-in, credential reference).
pub fn instance_update(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "integration.instance.update", None)?;
    let id = itsm::p_str(params, "instanceId")?.to_string();
    let inst = get_live_instance(&engine.conn, &id)?;
    let wants_admin = params.get("allowPlaintextLoopback").is_some()
        || params.get("trustedAutoImport").is_some()
        || params.get("authSecretId").is_some();
    if wants_admin && !has_perm(&ctx, PERM_INTEGRATION_ADMIN) {
        return Err(ApiError::denied(format!(
            "Missing permission: {PERM_INTEGRATION_ADMIN} (required to change the plaintext-loopback setting, trusted auto-import, or the auth secret reference)"
        )));
    }
    if !wants_admin && !has_perm(&ctx, PERM_INTEGRATION_ADMIN) && !has_perm(&ctx, PERM_SYNC_MANAGE)
    {
        return Err(ApiError::denied(format!(
            "Missing permission: {PERM_INTEGRATION_ADMIN} or {PERM_SYNC_MANAGE}"
        )));
    }
    // Kafka expansion (2026-12-02): the field updates and the
    // itsm.integration.instance_updated event commit or roll back
    // together (same-transaction rule). Previously each UPDATE ran in
    // its own autocommit and a later validation failure left earlier
    // field changes applied; the transaction also fixes that. No event
    // was emitted here before, so there is no double-emission.
    let adapter_key = inst
        .get("adapterKey")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let changes = itsm::in_tx(engine, |engine| {
        let mut changes: Vec<String> = Vec::new();
        if let Some(name) = params.get("displayName").and_then(|v| v.as_str()) {
            let name = itsm::valid_text(name, "displayName", 128)?;
            engine.conn.execute(
                "UPDATE integration_instances SET display_name = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![name, ctx.username, now_str(), id],
            ).map_err(ApiError::from)?;
            changes.push("displayName".to_string());
        }
        if let Some(enabled) = params.get("enabled").and_then(|v| v.as_bool()) {
            engine.conn.execute(
                "UPDATE integration_instances SET enabled = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![enabled as i64, ctx.username, now_str(), id],
            ).map_err(ApiError::from)?;
            changes.push(if enabled {
                "enabled".to_string()
            } else {
                "disabled".to_string()
            });
        }
        if let Some(v) = params
            .get("allowPlaintextLoopback")
            .and_then(|v| v.as_bool())
        {
            engine.conn.execute(
                "UPDATE integration_instances SET allow_plaintext_loopback = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![v as i64, ctx.username, now_str(), id],
            ).map_err(ApiError::from)?;
            changes.push(format!("allowPlaintextLoopback={v}"));
        }
        if let Some(v) = params.get("trustedAutoImport").and_then(|v| v.as_bool()) {
            if v {
                // S-02 trust criteria: named instance + approved versioned
                // mapping + successful tenant verification + recorded
                // opt-in. The opt-in itself is this call; the other three
                // are checked here.
                let tested_ok = inst
                    .get("lastTestResult")
                    .and_then(|r| r.get("outcome"))
                    .and_then(|o| o.as_str())
                    == Some("success");
                if !tested_ok {
                    return Err(ApiError::validation(
                        "Trusted auto-import requires a successful tenant verification first (S-02): run integration.instance.testConnection until it succeeds".to_string(),
                    ));
                }
                let mapping: i64 = engine.conn.query_row(
                    "SELECT COUNT(*) FROM integration_mappings WHERE instance_id = ?1 AND status = 'active'",
                    params![id],
                    |r| r.get(0),
                ).map_err(ApiError::from)?;
                if mapping == 0 {
                    return Err(ApiError::validation(
                        "Trusted auto-import requires an approved, active mapping version first (S-02)"
                            .to_string(),
                    ));
                }
            }
            engine.conn.execute(
                "UPDATE integration_instances SET trusted_auto_import = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![v as i64, ctx.username, now_str(), id],
            ).map_err(ApiError::from)?;
            changes.push(format!("trustedAutoImport={v}"));
        }
        if let Some(secret_id) = params.get("authSecretId").and_then(|v| v.as_str()) {
            crate::vault::check_migration_fence(&engine.conn)?;
            let exists: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM secrets WHERE id = ?1",
                    params![secret_id],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            if exists == 0 {
                return Err(ApiError::validation(format!(
                    "Auth secret '{secret_id}' does not exist"
                )));
            }
            engine.conn.execute(
                "UPDATE integration_instances SET auth_secret_id = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![secret_id, ctx.username, now_str(), id],
            ).map_err(ApiError::from)?;
            changes.push("authSecretId".to_string());
            crate::vault::bind(engine, &ctx.username, secret_id, "integration", &id)?;
        }
        if changes.is_empty() {
            return Err(ApiError::validation(
                "Nothing to update: supply displayName, enabled, allowPlaintextLoopback, trustedAutoImport, or authSecretId".to_string(),
            ));
        }
        emit_integration(
            engine,
            "itsm.integration.instance_updated",
            "integration_instance",
            &id,
            &ctx,
            json!({"instanceId": id, "adapterKey": adapter_key, "changes": changes}),
        )?;
        Ok(changes)
    })?;
    audit_integration(
        engine,
        &ctx,
        "integration.instance.update",
        &id,
        "success",
        &changes.join(", "),
    );
    get_instance(&engine.conn, &id)
}

/// `integration.instance.delete` — Admin only. Tombstones the
/// instance; correlations become `disabled` with reason; credentials
/// are NOT deleted here (the secret lifecycle owns them — the
/// reference is dropped, the secret itself must be revoked via
/// secrets management so a shared secret is never destroyed under
/// another instance).
pub fn instance_delete(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "integration.instance.delete",
        Some(PERM_INTEGRATION_ADMIN),
    )?;
    let id = itsm::p_str(params, "instanceId")?.to_string();
    let _inst = get_live_instance(&engine.conn, &id)?;
    let now = now_str();
    itsm::in_tx(engine, |engine| {
        engine.conn.execute(
            "UPDATE integration_instances SET deleted_at = ?1, deleted_by = ?2, enabled = 0, updated_at = ?1 WHERE id = ?3",
            params![now, ctx.username, id],
        ).map_err(ApiError::from)?;
        engine.conn.execute(
            "UPDATE integration_correlations SET sync_state = 'disabled', disabled_reason = 'instance deleted', updated_at = ?1 WHERE instance_id = ?2 AND sync_state != 'disabled'",
            params![now, id],
        ).map_err(ApiError::from)?;
        emit_integration(
            engine,
            "itsm.integration.disconnected",
            "integration_instance",
            &id,
            &ctx,
            json!({"instanceId": id, "reason": "instance deleted (tombstoned; correlations disabled)"}),
        )?;
        Ok(())
    })?;
    audit_integration(
        engine,
        &ctx,
        "integration.instance.delete",
        &id,
        "success",
        "tombstoned; correlations disabled",
    );
    Ok(json!({ "deleted": true, "instanceId": id }))
}

// ---------------------------------------------------------------------------
// Connection test + capabilities
// ---------------------------------------------------------------------------

/// The typed connection-test report (not a bare boolean): what worked,
/// what did not, and the basis. Recorded, never faked as verified.
fn connection_test_report(
    reachable: bool,
    auth_ok: bool,
    version_ok: bool,
    version_reported: Option<String>,
    latency_ms: u128,
    error: Option<&AdapterError>,
) -> Value {
    let outcome = if reachable && auth_ok && version_ok {
        "success"
    } else {
        "failed"
    };
    let mut report = json!({
        "outcome": outcome,
        "reachable": reachable,
        "authOk": auth_ok,
        "versionOk": version_ok,
        "versionReported": version_reported,
        "latencyMs": latency_ms,
    });
    if let Some(e) = error {
        report["errorCode"] = json!(e.code());
        report["errorMessage"] = json!(e.message());
        report["retryable"] = json!(e.retryable());
        if let AdapterError::RateLimited {
            retry_after_secs, ..
        } = e
        {
            report["retryAfterSeconds"] = json!(retry_after_secs);
        }
    }
    report
}

/// Run the tenant verification against an instance: reachability +
/// auth + version check. The test endpoint is the instance's
/// `testPath` (default `/health`) resolved against `baseUrl`.
/// No network call is ever reported as verified without a real
/// response.
pub fn instance_test_connection(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "integration.instance.testConnection",
        Some(PERM_INTEGRATION_ADMIN),
    )?;
    let id = itsm::p_str(params, "instanceId")?.to_string();
    let inst = get_live_instance(&engine.conn, &id)?;
    let adapter = get_adapter(
        &engine.conn,
        inst.get("adapterKey")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    )?;
    require_implemented(&adapter)?;
    if inst.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
        return Err(ApiError::validation(
            "Instance is disabled; enable it before testing the connection".to_string(),
        ));
    }
    let base_url = inst
        .get("baseUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // Step 8: a platform instance tests its own list endpoint by
    // default (a 1-row list proves reachability + auth + version in
    // one call); an explicit testPath still wins.
    let profile = crate::itsm_step8::profile(
        inst.get("adapterKey")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    );
    let default_test_path = profile.as_ref().map(|p| p.test_path).unwrap_or("/health");
    let test_path = itsm::p_opt_str(params, "testPath").unwrap_or(default_test_path);
    let url = format!("{}{}", base_url.trim_end_matches('/'), test_path);
    let allow_plaintext = inst
        .get("allowPlaintextLoopback")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let accept = profile.as_ref().and_then(|p| p.accept_header);
    let (auth_name, auth_value) = auth_header(engine, &inst)?;
    let started = Instant::now();
    let result = http_request_accept(
        "GET",
        &url,
        &[(auth_name, auth_value)],
        None,
        allow_plaintext,
        accept,
    );
    let latency_ms = started.elapsed().as_millis();
    let min_version = adapter
        .get("minApiVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let declared_version = inst
        .get("apiVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let (report, health_state): (Value, &str) = match &result {
        Ok(resp) => {
            if resp.status == 401 || resp.status == 403 {
                let e = AdapterError::Auth(format!(
                    "Platform rejected the credentials (HTTP {})",
                    resp.status
                ));
                (
                    connection_test_report(true, false, false, None, latency_ms, Some(&e)),
                    "auth_failed",
                )
            } else if resp.status == 429 {
                let retry = resp.retry_after_secs().unwrap_or(DEFAULT_RETRY_AFTER_SECS);
                let e = AdapterError::RateLimited {
                    retry_after_secs: retry,
                    message: "Platform rate-limited the connection test (HTTP 429)".to_string(),
                };
                (
                    connection_test_report(true, true, false, None, latency_ms, Some(&e)),
                    "rate_limited",
                )
            } else if !(200..300).contains(&resp.status) {
                // Step 8: a platform instance maps the status through
                // its own profile first (SolarWinds 406 is a version
                // error, never retried); generic instances keep the
                // shared mapping.
                let e = match &profile {
                    Some(p) => crate::itsm_step8::platform_http_error(
                        p,
                        resp.status,
                        &body_excerpt(resp),
                        resp.retry_after_secs(),
                    ),
                    None => http_status_error(resp.status, &body_excerpt(resp)),
                };
                let health: &str = match &e {
                    AdapterError::Version(_) => "version_unsupported",
                    AdapterError::Auth(_) => "auth_failed",
                    AdapterError::RateLimited { .. } => "rate_limited",
                    _ => "unreachable",
                };
                (
                    connection_test_report(true, false, false, None, latency_ms, Some(&e)),
                    health,
                )
            } else {
                // 2xx: version check. Prefer the reported version; fall
                // back to the declared instance version (already
                // floor-checked at create time).
                let body: Value = serde_json::from_str(&resp.body_text()).unwrap_or(Value::Null);
                let reported = body
                    .get("version")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| resp.header("x-api-version").map(|s| s.to_string()));
                let version_ok = match &reported {
                    Some(v) => version_gte(v, &min_version),
                    None => version_gte(&declared_version, &min_version),
                };
                if !version_ok {
                    let e = AdapterError::Version(format!(
                        "Platform reported version '{}' which is below the reviewed floor '{}' (S-08); refused",
                        reported.clone().unwrap_or_default(), min_version
                    ));
                    (
                        connection_test_report(true, true, false, reported, latency_ms, Some(&e)),
                        "version_unsupported",
                    )
                } else {
                    (
                        connection_test_report(true, true, true, reported, latency_ms, None),
                        "healthy",
                    )
                }
            }
        }
        Err(e) => (
            connection_test_report(false, false, false, None, latency_ms, Some(e)),
            "unreachable",
        ),
    };
    let outcome = report
        .get("outcome")
        .and_then(|v| v.as_str())
        .unwrap_or("failed")
        .to_string();
    let now = now_str();
    let test_id = format!("test_{}", crypto::new_uuid());
    itsm::in_tx(engine, |engine| {
        engine.conn.execute(
            "INSERT INTO integration_connection_tests(id, instance_id, tested_at, tested_by, outcome, checks_json, error_code, error_message, latency_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![test_id, id, now, ctx.username, outcome, report.to_string(), report.get("errorCode").and_then(|v| v.as_str()), report.get("errorMessage").and_then(|v| v.as_str()), latency_ms as i64],
        ).map_err(ApiError::from)?;
        engine.conn.execute(
            "UPDATE integration_instances SET last_tested_at = ?1, last_test_result_json = ?2, health_state = ?3, updated_at = ?1 WHERE id = ?4",
            params![now, report.to_string(), health_state, id],
        ).map_err(ApiError::from)?;
        emit_integration(
            engine,
            "itsm.integration.connection_tested",
            "integration_instance",
            &id,
            &ctx,
            json!({"instanceId": id, "outcome": outcome, "reachable": report.get("reachable"), "authOk": report.get("authOk"), "versionOk": report.get("versionOk"), "versionReported": report.get("versionReported"), "latencyMs": latency_ms as i64, "errorCode": report.get("errorCode")}),
        )?;
        Ok(())
    })?;
    audit_integration(
        engine,
        &ctx,
        "integration.instance.testConnection",
        &id,
        &outcome,
        report
            .get("errorMessage")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    );
    let mut out = report;
    out["instanceId"] = json!(id);
    out["testId"] = json!(test_id);
    out["healthState"] = json!(health_state);
    Ok(out)
}

/// `integration.capabilities.list` — per-instance capability states
/// (spec §6.2). Instances with no discovery yet report `unknown`.
pub fn capabilities_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.capabilities.list")?;
    let id = itsm::p_str(params, "instanceId")?;
    let _inst = get_instance(&engine.conn, id)?;
    let mut stmt = engine.conn.prepare(
        "SELECT instance_id, capability, state, limits_json, verified_at, basis, updated_at FROM integration_capabilities WHERE instance_id = ?1 ORDER BY capability ASC",
    ).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![id], |r| {
            let limits: String = r.get(3)?;
            Ok(json!({
                "instanceId": r.get::<_, String>(0)?,
                "capability": r.get::<_, String>(1)?,
                "state": r.get::<_, String>(2)?,
                "limits": serde_json::from_str::<Value>(&limits).unwrap_or(json!([])),
                "verifiedAt": r.get::<_, Option<String>>(4)?,
                "basis": r.get::<_, String>(5)?,
                "updatedAt": r.get::<_, String>(6)?,
            }))
        })
        .map_err(ApiError::from)?;
    let mut stored: HashMap<String, Value> = HashMap::new();
    for row in rows {
        let v = row.map_err(ApiError::from)?;
        stored.insert(
            v.get("capability")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string(),
            v,
        );
    }
    // Capabilities never discovered report `unknown` — never `supported`.
    let mut out = Vec::new();
    for cap in CAPABILITIES {
        if let Some(v) = stored.get(*cap) {
            out.push(v.clone());
        } else {
            out.push(json!({
                "instanceId": id,
                "capability": cap,
                "state": "unknown",
                "limits": [],
                "verifiedAt": null,
                "basis": "discovery has not run",
                "updatedAt": null,
            }));
        }
    }
    Ok(json!({ "instanceId": id, "capabilities": out }))
}

/// `integration.capabilities.discover` — probes the instance. For the
/// generic adapter the list-operation probe verifies `incidents.read`
/// (and, by endpoint selection, the other read capabilities the
/// definition declares); write capabilities stay
/// `supported_untested` until a first successful use or an explicit
/// test promotes them. For a Step 8 platform adapter the probe is the
/// profile's list endpoint (page size 1) and the other capabilities
/// are declared from the adapter profile (dossier states).
pub fn capabilities_discover(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "integration.capabilities.discover",
        Some(PERM_SYNC_MANAGE),
    )?;
    let id = itsm::p_str(params, "instanceId")?.to_string();
    let inst = get_live_instance(&engine.conn, &id)?;
    let adapter = get_adapter(
        &engine.conn,
        inst.get("adapterKey")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    )?;
    require_implemented(&adapter)?;
    // Step 8: platform instances probe their own list endpoint and
    // declare capabilities from the adapter profile (dossier states;
    // a successful probe promotes incidents.read to
    // supported_verified). Generic instances keep the Step 7 probe.
    let mut discovered: Vec<(String, String, String, Vec<String>)> = Vec::new(); // (capability, state, basis, limits)
    let base_url = inst
        .get("baseUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let allow_plaintext = inst
        .get("allowPlaintextLoopback")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let (auth_name, auth_value) = auth_header(engine, &inst)?;
    if let Some(profile) = crate::itsm_step8::profile(
        inst.get("adapterKey")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    ) {
        // Probe the platform's list endpoint at page size 1 (the
        // profile test path). A 2xx promotes incidents.read to
        // supported_verified; every other capability keeps its
        // dossier state.
        let probe_url = format!("{}{}", base_url.trim_end_matches('/'), profile.test_path);
        let resp = http_request_accept(
            "GET",
            &probe_url,
            &[(auth_name, auth_value)],
            None,
            allow_plaintext,
            profile.accept_header,
        );
        let probe = match &resp {
            Ok(r) if (200..300).contains(&r.status) => crate::itsm_step8::ProbeOutcome::Ok,
            Ok(r) if r.status == 401 || r.status == 403 => {
                crate::itsm_step8::ProbeOutcome::PermissionDenied(r.status)
            }
            Ok(r) if r.status == 429 => crate::itsm_step8::ProbeOutcome::TemporarilyUnavailable(
                "probe rate-limited (HTTP 429)".to_string(),
            ),
            Ok(r) => crate::itsm_step8::ProbeOutcome::TemporarilyUnavailable(format!(
                "probe returned HTTP {}",
                r.status
            )),
            Err(e) => crate::itsm_step8::ProbeOutcome::TemporarilyUnavailable(e.message()),
        };
        discovered = crate::itsm_step8::discovered_capabilities(&profile, &probe);
    } else {
        // The probe is the generic definition's list operation when one
        // is active; otherwise the /health endpoint proves
        // reachability only.
        let def = active_generic_definition(&engine.conn, &id)?;
        let mut probe_url = format!("{}{}", base_url.trim_end_matches('/'), "/health");
        let mut probe_cap = "incidents.read".to_string();
        if let Some(d) = &def {
            if let Some(op) = list_operation(d) {
                probe_url = format!(
                    "{}{}",
                    base_url.trim_end_matches('/'),
                    op.get("path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("/incidents")
                );
                probe_cap = op
                    .get("capability")
                    .and_then(|v| v.as_str())
                    .unwrap_or("incidents.read")
                    .to_string();
            }
        }
        let resp = http_request(
            "GET",
            &probe_url,
            &[(auth_name, auth_value)],
            None,
            allow_plaintext,
        );
        match &resp {
            Ok(r) if (200..300).contains(&r.status) => {
                discovered.push((
                    probe_cap.clone(),
                    "supported_verified".to_string(),
                    "live probe against this instance".to_string(),
                    Vec::new(),
                ));
            }
            Ok(r) if r.status == 401 || r.status == 403 => {
                discovered.push((
                    probe_cap.clone(),
                    "permission_denied".to_string(),
                    format!("probe returned HTTP {}", r.status),
                    Vec::new(),
                ));
            }
            Ok(r) if r.status == 429 => {
                discovered.push((
                    probe_cap.clone(),
                    "temporarily_unavailable".to_string(),
                    "probe rate-limited (HTTP 429)".to_string(),
                    Vec::new(),
                ));
            }
            Ok(r) => {
                discovered.push((
                    probe_cap.clone(),
                    "temporarily_unavailable".to_string(),
                    format!("probe returned HTTP {}", r.status),
                    Vec::new(),
                ));
            }
            Err(e) => {
                discovered.push((
                    probe_cap.clone(),
                    "temporarily_unavailable".to_string(),
                    e.message(),
                    Vec::new(),
                ));
            }
        }
        // Declared-but-unprobed capabilities from the definition: the
        // adapter implements them, the platform documents them, this
        // instance has not verified them.
        if let Some(d) = &def {
            let allow_write = d
                .get("allowWrite")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            for ep in d
                .get("selectedEndpoints")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default()
            {
                let cap = ep
                    .get("capability")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if cap.is_empty() || cap == probe_cap {
                    continue;
                }
                let is_write = cap.ends_with(".write");
                if is_write && !allow_write {
                    discovered.push((
                        cap,
                        "not_configured".to_string(),
                        "write capability selected but allowWrite is off in the connector definition"
                            .to_string(),
                        Vec::new(),
                    ));
                } else {
                    discovered.push((cap, "supported_untested".to_string(), "declared by the adapter and selected in the connector definition; not probed on this instance".to_string(), Vec::new()));
                }
            }
        }
    }
    let now = now_str();
    itsm::in_tx(engine, |engine| {
        for (cap, state, basis, limits) in &discovered {
            debug_assert!(
                CAPABILITY_STATES.contains(&state.as_str()),
                "discovered capability state '{state}' is not a spec §6.2 state"
            );
            let prev: Option<String> = engine.conn.query_row(
                "SELECT state FROM integration_capabilities WHERE instance_id = ?1 AND capability = ?2",
                params![id, cap],
                |r| r.get(0),
            ).optional().map_err(ApiError::from)?;
            engine.conn.execute(
                "INSERT INTO integration_capabilities(instance_id, capability, state, limits_json, verified_at, basis, updated_at) VALUES (?1, ?2, ?3, ?6, ?4, ?5, ?7) ON CONFLICT(instance_id, capability) DO UPDATE SET state = excluded.state, limits_json = excluded.limits_json, verified_at = excluded.verified_at, basis = excluded.basis, updated_at = excluded.updated_at",
                params![id, cap, state, if state == "supported_verified" { Some(now.clone()) } else { None::<String> }, basis, serde_json::to_string(limits).unwrap_or_else(|_| "[]".to_string()), now],
            ).map_err(ApiError::from)?;
            if prev.as_deref() != Some(state.as_str()) {
                emit_integration(
                    engine,
                    "itsm.integration.capability_changed",
                    "integration_instance",
                    &id,
                    &ctx,
                    json!({"instanceId": id, "capability": cap, "fromState": prev, "toState": state}),
                )?;
            }
        }
        emit_integration(
            engine,
            "itsm.integration.capabilities_discovered",
            "integration_instance",
            &id,
            &ctx,
            json!({"instanceId": id, "capabilities": discovered.iter().map(|(c, s, _, _)| json!({"capability": c, "state": s})).collect::<Vec<_>>()}),
        )?;
        Ok(())
    })?;
    audit_integration(
        engine,
        &ctx,
        "integration.capabilities.discover",
        &id,
        "success",
        &format!("{} capabilities discovered", discovered.len()),
    );
    capabilities_list(
        engine,
        &json!({"sessionId": params.get("sessionId"), "instanceId": id}),
    )
}

// ---------------------------------------------------------------------------
// Mappings + canonical normalization
// ---------------------------------------------------------------------------

/// Validate a mapping definition (S-01/S-03). This is the gate: a
/// declaration routing writes into a field the target does not own is
/// refused here, at validation time, never at sync time.
fn validate_mapping_definition(def: &Value, platform: &str) -> Result<(), ApiError> {
    let obj = def.as_object().ok_or_else(|| {
        ApiError::validation("Mapping definition must be a JSON object".to_string())
    })?;
    let aggregate = obj
        .get("aggregate")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::validation("Mapping must declare an aggregate".to_string()))?;
    if !AGGREGATES.contains(&aggregate) {
        return Err(ApiError::validation(format!(
            "Unknown aggregate '{aggregate}' (expected one of {})",
            AGGREGATES.join(", ")
        )));
    }
    let fields = obj
        .get("fields")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            ApiError::validation("Mapping must declare a non-empty 'fields' array".to_string())
        })?;
    if fields.is_empty() {
        return Err(ApiError::validation(
            "Mapping must declare at least one field".to_string(),
        ));
    }
    let allowed = canonical_fields(aggregate);
    let mut seen_canonical: Vec<String> = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        let fo = f
            .as_object()
            .ok_or_else(|| ApiError::validation(format!("Mapping field {i} must be an object")))?;
        let source = fo
            .get("source")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ApiError::validation(format!(
                    "Mapping field {i} must declare a non-empty 'source' path"
                ))
            })?;
        let canonical = fo
            .get("canonical")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ApiError::validation(format!(
                    "Mapping field {i} must declare a non-empty 'canonical' field"
                ))
            })?;
        let transform = fo
            .get("transform")
            .and_then(|v| v.as_str())
            .unwrap_or("copy");
        if !["copy", "enum", "constant", "ignore"].contains(&transform) {
            return Err(ApiError::validation(format!(
                "Mapping field {i} ({source} -> {canonical}): unknown transform '{transform}'"
            )));
        }
        let direction = fo
            .get("direction")
            .and_then(|v| v.as_str())
            .unwrap_or("inbound");
        if !DIRECTIONS.contains(&direction) {
            return Err(ApiError::validation(format!(
                "Mapping field {i} ({source} -> {canonical}): unknown direction '{direction}'"
            )));
        }
        let owner = fo
            .get("owner")
            .and_then(|v| v.as_str())
            .unwrap_or("external");
        if !["external", "molecule"].contains(&owner) {
            return Err(ApiError::validation(format!(
                "Mapping field {i} ({source} -> {canonical}): unknown owner '{owner}'"
            )));
        }
        // Extension targets must be namespaced `<platform>.<field>`.
        if canonical == "extensions" {
            let key = fo
                .get("extensionKey")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !key.starts_with(&format!("{platform}.")) || key.len() <= platform.len() + 1 {
                return Err(ApiError::validation(format!(
                    "Mapping field {i}: extension keys must be namespaced '<platform>.<field>' (got '{key}')"
                )));
            }
        } else {
            // S-03 first: approval/execution/verification state is never
            // inbound-updatable, and naming it must say so (rather than
            // reporting it as an unknown field).
            if NEVER_INBOUND.contains(&canonical)
                && (direction == "inbound" || direction == "bidirectional")
            {
                return Err(ApiError::validation(format!(
                    "Mapping field {i}: canonical field '{canonical}' is never inbound-updatable (S-03)"
                )));
            }
            if !allowed.contains(&canonical) {
                return Err(ApiError::validation(format!(
                    "Mapping field {i}: canonical field '{canonical}' is not a canonical field of aggregate '{aggregate}'"
                )));
            }
            if seen_canonical.contains(&canonical.to_string()) {
                return Err(ApiError::validation(format!(
                    "Mapping field {i}: canonical field '{canonical}' is mapped twice; one source per canonical field"
                )));
            }
            seen_canonical.push(canonical.to_string());
            // S-01: writes may only be routed into a field the target
            // owns. Outbound/bidirectional writes target Molecule-owned
            // fields; inbound writes target external-owned fields.
            if (direction == "outbound" || direction == "bidirectional") && owner != "molecule" {
                return Err(ApiError::validation(format!(
                    "Mapping field {i} ({source} -> {canonical}): direction '{direction}' routes writes into a field owned by '{owner}', but only Molecule-owned fields may receive outbound writes (S-01)"
                )));
            }
            if (direction == "inbound" || direction == "bidirectional") && owner != "external" {
                return Err(ApiError::validation(format!(
                    "Mapping field {i} ({source} -> {canonical}): direction '{direction}' routes inbound writes into a field owned by '{owner}', but only external-owned fields may receive inbound writes (S-01)"
                )));
            }
            if direction == "read-only-mirror" && owner != "external" {
                return Err(ApiError::validation(format!(
                    "Mapping field {i} ({source} -> {canonical}): a read-only mirror field must be external-owned (S-01)"
                )));
            }
        }
        if transform == "enum" {
            let map = fo.get("enumMap").and_then(|v| v.as_object());
            if map.map(|m| m.is_empty()).unwrap_or(true) {
                return Err(ApiError::validation(format!(
                    "Mapping field {i} ({source} -> {canonical}): enum transform requires a non-empty 'enumMap'"
                )));
            }
            let unmapped = fo
                .get("unmappedBehaviour")
                .and_then(|v| v.as_str())
                .unwrap_or("flag");
            if unmapped != "flag" {
                return Err(ApiError::validation(format!(
                    "Mapping field {i}: unmapped enum values must be flagged, never guessed (unmappedBehaviour must be 'flag')"
                )));
            }
        }
        if transform == "constant" && !fo.contains_key("constant") {
            return Err(ApiError::validation(format!(
                "Mapping field {i} ({source} -> {canonical}): constant transform requires a 'constant' value"
            )));
        }
        if transform == "ignore" && direction != "disabled" {
            return Err(ApiError::validation(format!(
                "Mapping field {i}: 'ignore' transform requires direction 'disabled'"
            )));
        }
    }
    if let Some(required) = obj.get("requiredCanonical").and_then(|v| v.as_array()) {
        for r in required {
            let name = r.as_str().unwrap_or("");
            if !seen_canonical.contains(&name.to_string()) && name != "extensions" {
                return Err(ApiError::validation(format!(
                    "requiredCanonical field '{name}' has no mapping"
                )));
            }
        }
    }
    Ok(())
}

/// `integration.mapping.create` — creates a new draft mapping version.
/// A mapping change is a versioned operation, never silent.
pub fn mapping_create(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "integration.mapping.create", Some(PERM_SYNC_MANAGE))?;
    let instance_id = itsm::p_str(params, "instanceId")?.to_string();
    let inst = get_live_instance(&engine.conn, &instance_id)?;
    let platform = inst
        .get("adapterKey")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let definition = params
        .get("definition")
        .cloned()
        .ok_or_else(|| ApiError::validation("Missing parameter: definition".to_string()))?;
    validate_mapping_definition(&definition, &platform)?;
    let aggregate = definition
        .get("aggregate")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let next_version: i64 = engine.conn.query_row(
        "SELECT COALESCE(MAX(version), 0) + 1 FROM integration_mappings WHERE instance_id = ?1 AND aggregate = ?2",
        params![instance_id, aggregate],
        |r| r.get(0),
    ).map_err(ApiError::from)?;
    let id = format!("map_{}", crypto::new_uuid());
    let now = now_str();
    engine.conn.execute(
        "INSERT INTO integration_mappings(id, instance_id, aggregate, version, status, definition_json, created_by, created_at) VALUES (?1, ?2, ?3, ?4, 'draft', ?5, ?6, ?7)",
        params![id, instance_id, aggregate, next_version, definition.to_string(), ctx.username, now],
    ).map_err(ApiError::from)?;
    audit_integration(
        engine,
        &ctx,
        "integration.mapping.create",
        &id,
        "success",
        &format!("instance {instance_id} aggregate {aggregate} version {next_version} (draft)"),
    );
    mapping_get_by_id(engine, &id)
}

fn mapping_row_to_json(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let definition: String = row.get(5)?;
    Ok(json!({
        "id": row.get::<_, String>(0)?,
        "instanceId": row.get::<_, String>(1)?,
        "aggregate": row.get::<_, String>(2)?,
        "version": row.get::<_, i64>(3)?,
        "status": row.get::<_, String>(4)?,
        "definition": serde_json::from_str::<Value>(&definition).unwrap_or(Value::Null),
        "createdBy": row.get::<_, String>(6)?,
        "createdAt": row.get::<_, String>(7)?,
        "approvedBy": row.get::<_, Option<String>>(8)?,
        "approvedAt": row.get::<_, Option<String>>(9)?,
        "supersededAt": row.get::<_, Option<String>>(10)?,
    }))
}

fn mapping_get_by_id(engine: &Engine, id: &str) -> Result<Value, ApiError> {
    engine.conn.query_row(
        "SELECT id, instance_id, aggregate, version, status, definition_json, created_by, created_at, approved_by, approved_at, superseded_at FROM integration_mappings WHERE id = ?1",
        params![id],
        mapping_row_to_json,
    ).optional().map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Unknown mapping '{id}'")))
}

/// `integration.mapping.list`
pub fn mapping_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.mapping.list")?;
    let instance_id = itsm::p_str(params, "instanceId")?;
    let aggregate = itsm::p_opt_str(params, "aggregate");
    let (sql, args): (&str, Vec<String>) = match aggregate {
        Some(a) => ("SELECT id, instance_id, aggregate, version, status, definition_json, created_by, created_at, approved_by, approved_at, superseded_at FROM integration_mappings WHERE instance_id = ?1 AND aggregate = ?2 ORDER BY version DESC", vec![instance_id.to_string(), a.to_string()]),
        None => ("SELECT id, instance_id, aggregate, version, status, definition_json, created_by, created_at, approved_by, approved_at, superseded_at FROM integration_mappings WHERE instance_id = ?1 ORDER BY aggregate ASC, version DESC", vec![instance_id.to_string()]),
    };
    let mut stmt = engine.conn.prepare(sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), mapping_row_to_json)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({ "mappings": out }))
}

/// `integration.mapping.get`
pub fn mapping_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.mapping.get")?;
    mapping_get_by_id(engine, itsm::p_str(params, "mappingId")?)
}

/// `integration.mapping.activate` — approves a draft version: the old
/// active version is superseded (kept, still attached to the sync runs
/// that used it), the new version becomes active. Requires a reason.
pub fn mapping_activate(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "integration.mapping.activate",
        Some(PERM_SYNC_MANAGE),
    )?;
    let id = itsm::p_str(params, "mappingId")?.to_string();
    let reason = itsm::valid_text(itsm::p_str(params, "reason")?, "reason", 500)?;
    let mapping = mapping_get_by_id(engine, &id)?;
    if mapping.get("status").and_then(|v| v.as_str()) != Some("draft") {
        return Err(ApiError::validation(format!(
            "Only a draft mapping can be activated (status is '{}')",
            mapping
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
        )));
    }
    let instance_id = mapping
        .get("instanceId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let aggregate = mapping
        .get("aggregate")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let version = mapping.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    let now = now_str();
    itsm::in_tx(engine, |engine| {
        engine.conn.execute(
            "UPDATE integration_mappings SET status = 'superseded', superseded_at = ?1 WHERE instance_id = ?2 AND aggregate = ?3 AND status = 'active'",
            params![now, instance_id, aggregate],
        ).map_err(ApiError::from)?;
        engine.conn.execute(
            "UPDATE integration_mappings SET status = 'active', approved_by = ?1, approved_at = ?2 WHERE id = ?3",
            params![ctx.username, now, id],
        ).map_err(ApiError::from)?;
        emit_integration(
            engine,
            "itsm.integration.mapping_changed",
            "integration_instance",
            &instance_id,
            &ctx,
            json!({"instanceId": instance_id, "mappingId": id, "mappingVersion": version, "fromState": "draft", "toState": "active", "reason": reason}),
        )?;
        Ok(())
    })?;
    audit_integration(
        engine,
        &ctx,
        "integration.mapping.activate",
        &id,
        "success",
        &format!("instance {instance_id} aggregate {aggregate} version {version}: {reason}"),
    );
    mapping_get_by_id(engine, &id)
}

/// `integration.mapping.validate` — validates a mapping definition
/// without storing it (dry-run for the mapping editor).
pub fn mapping_validate(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.mapping.validate")?;
    let instance_id = itsm::p_str(params, "instanceId")?;
    let inst = get_live_instance(&engine.conn, instance_id)?;
    let platform = inst
        .get("adapterKey")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let definition = params
        .get("definition")
        .cloned()
        .ok_or_else(|| ApiError::validation("Missing parameter: definition".to_string()))?;
    match validate_mapping_definition(&definition, &platform) {
        Ok(()) => Ok(json!({ "valid": true, "errors": [] })),
        Err(e) => Ok(json!({ "valid": false, "errors": [e.message] })),
    }
}

fn active_mapping(
    conn: &Connection,
    instance_id: &str,
    aggregate: &str,
) -> Result<Option<Value>, ApiError> {
    conn.query_row(
        "SELECT id, instance_id, aggregate, version, status, definition_json, created_by, created_at, approved_by, approved_at, superseded_at FROM integration_mappings WHERE instance_id = ?1 AND aggregate = ?2 AND status = 'active' ORDER BY version DESC LIMIT 1",
        params![instance_id, aggregate],
        mapping_row_to_json,
    ).optional().map_err(ApiError::from)
}

// ---------------------------------------------------------------------------
// Normalization (the 14-step inbound pipeline, steps 6-11, engine side)
// ---------------------------------------------------------------------------

pub struct NormalizedRecord {
    pub canonical: Map<String, Value>,
    pub extensions: Map<String, Value>,
    pub unmapped_fields: Vec<String>,
    pub flags: Vec<String>,
    pub outcome: String,
    pub external_version: String,
}

/// Apply a versioned mapping to one raw external record. Unknown
/// fields are returned (quarantined), never silently dropped and never
/// auto-imported.
fn normalize_record(mapping_def: &Value, aggregate: &str, raw: &Value) -> NormalizedRecord {
    let mut canonical = Map::new();
    let mut extensions = Map::new();
    let mut flags: Vec<String> = Vec::new();
    let mut unmapped_fields: Vec<String> = Vec::new();
    let mut outcome = "fully_normalized".to_string();
    let raw_obj = raw.as_object().cloned().unwrap_or_default();
    let mut mapped_sources: Vec<String> = Vec::new();
    let fields = mapping_def
        .get("fields")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for f in &fields {
        let source = f.get("source").and_then(|v| v.as_str()).unwrap_or("");
        let target = f.get("canonical").and_then(|v| v.as_str()).unwrap_or("");
        let transform = f
            .get("transform")
            .and_then(|v| v.as_str())
            .unwrap_or("copy");
        let direction = f
            .get("direction")
            .and_then(|v| v.as_str())
            .unwrap_or("inbound");
        if transform == "ignore" || direction == "disabled" {
            continue;
        }
        mapped_sources.push(source.to_string());
        let raw_value = raw_obj.get(source).cloned().unwrap_or(Value::Null);
        if raw_value.is_null() {
            continue; // Absent source value: no guess, no default.
        }
        match transform {
            "copy" => {
                if target == "extensions" {
                    let key = f
                        .get("extensionKey")
                        .and_then(|v| v.as_str())
                        .unwrap_or(source);
                    extensions.insert(key.to_string(), raw_value);
                } else {
                    canonical.insert(target.to_string(), raw_value);
                }
            }
            "constant" => {
                let c = f.get("constant").cloned().unwrap_or(Value::Null);
                if target == "extensions" {
                    let key = f
                        .get("extensionKey")
                        .and_then(|v| v.as_str())
                        .unwrap_or(source);
                    extensions.insert(key.to_string(), c);
                } else {
                    canonical.insert(target.to_string(), c);
                    flags.push(format!("{target} defaulted by mapping constant"));
                    outcome = "partially_normalized".to_string();
                }
            }
            "enum" => {
                let map = f
                    .get("enumMap")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                let key = match &raw_value {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                match map.get(&key) {
                    Some(mapped) => {
                        canonical.insert(target.to_string(), mapped.clone());
                    }
                    None => {
                        flags.push(format!(
                            "unmapped enum value '{key}' for {target} (source field '{source}')"
                        ));
                        outcome = "needs_review".to_string();
                    }
                }
            }
            _ => {}
        }
    }
    // Unknown/unmapped external fields are quarantined: visible, never
    // silently dropped, never auto-imported (S-02).
    for key in raw_obj.keys() {
        if !mapped_sources.contains(key)
            && ![
                "id",
                "number",
                "externalId",
                "updatedAt",
                "updated_at",
                "version",
                "attachments",
            ]
            .contains(&key.as_str())
        {
            unmapped_fields.push(key.clone());
        }
    }
    // Required-field policy.
    let required = mapping_def
        .get("requiredCanonical")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for r in &required {
        let name = r.as_str().unwrap_or("");
        if !canonical.contains_key(name) {
            flags.push(format!("required canonical field '{name}' is missing"));
            outcome = "blocked".to_string();
        }
    }
    // Canonical enum validation: priority / lifecycle must be closed-set
    // values; anything else is flagged, never silently coerced.
    if let Some(p) = canonical.get("priority").and_then(|v| v.as_str()) {
        if !["critical", "high", "medium", "low"].contains(&p) {
            flags.push(format!("priority '{p}' is not a canonical value"));
            outcome = "needs_review".to_string();
        }
    }
    if let Some(l) = canonical.get("lifecycleState").and_then(|v| v.as_str()) {
        let legal: &[&str] = match aggregate {
            "incident" => &[
                "new",
                "triaged",
                "in-progress",
                "pending",
                "resolved",
                "closed",
                "cancelled",
            ],
            "change" => &[
                "draft",
                "submitted",
                "scheduled",
                "in-progress",
                "executed",
                "verified",
                "closed",
                "cancelled",
            ],
            _ => &["new", "in-progress", "resolved", "closed", "cancelled"],
        };
        if !legal.contains(&l) {
            flags.push(format!(
                "lifecycle state '{l}' is not a canonical value for {aggregate}"
            ));
            outcome = "needs_review".to_string();
        }
    }
    // Category must be a managed category for incidents (domain model
    // §1.3); an unmapped category is a review item, not a guess.
    if aggregate == "incident" {
        if let Some(c) = canonical.get("category").and_then(|v| v.as_str()) {
            if !itsm::CATEGORIES.contains(&c) {
                flags.push(format!("category '{c}' is not a managed incident category"));
                outcome = "needs_review".to_string();
            }
        }
    }
    let external_version = raw_obj
        .get("updatedAt")
        .or_else(|| raw_obj.get("updated_at"))
        .or_else(|| raw_obj.get("version"))
        .map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_else(|| crypto::sha256_hex(&Value::Object(canonical.clone()).to_string()));
    NormalizedRecord {
        canonical,
        extensions,
        unmapped_fields,
        flags,
        outcome,
        external_version,
    }
}

/// Reverse transformation (normalization doc §6) — dry-run preview
/// only in Step 7. Builds the outbound payload from canonical +
/// extensions + last known external state, validated before any send.
/// There is no send path in Step 7 (OPEN-7-4).
fn reverse_transform(
    mapping_def: &Value,
    canonical: &Map<String, Value>,
    extensions: &Map<String, Value>,
    last_external: &Value,
) -> Value {
    let mut out = Map::new();
    // Fields the external platform owns are sent from Layer 3 (last
    // known external value), not re-derived from Layer 1.
    if let Some(obj) = last_external.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    let fields = mapping_def
        .get("fields")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for f in &fields {
        let source = f.get("source").and_then(|v| v.as_str()).unwrap_or("");
        let target = f.get("canonical").and_then(|v| v.as_str()).unwrap_or("");
        let direction = f
            .get("direction")
            .and_then(|v| v.as_str())
            .unwrap_or("inbound");
        let owner = f
            .get("owner")
            .and_then(|v| v.as_str())
            .unwrap_or("external");
        // Only Molecule-owned, outbound-eligible fields are written out.
        if direction != "outbound" && direction != "bidirectional" {
            continue;
        }
        if owner != "molecule" {
            continue;
        }
        if target == "extensions" {
            continue; // Extensions are data, never logic inputs; a field
                      // with no reverse mapping is omitted outbound (declared).
        }
        if let Some(v) = canonical.get(target) {
            // Reverse enum maps are part of the same versioned mapping.
            let transform = f
                .get("transform")
                .and_then(|v| v.as_str())
                .unwrap_or("copy");
            if transform == "enum" {
                let map = f
                    .get("enumMap")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                let want = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let reversed = map
                    .iter()
                    .find(|(_, mv)| mv.as_str().map(|s| s == want).unwrap_or(false));
                if let Some((src, _)) = reversed {
                    out.insert(source.to_string(), Value::String(src.clone()));
                }
                // No reverse mapping: omitted outbound (declared).
            } else {
                out.insert(source.to_string(), v.clone());
            }
        }
    }
    let _ = extensions;
    Value::Object(out)
}

// ---------------------------------------------------------------------------
// Correlations, snapshots, review queue
// ---------------------------------------------------------------------------

fn correlation_row_to_json(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let field_dir: String = row.get(7)?;
    let ownership: String = row.get(8)?;
    let last_synced: String = row.get(12)?;
    Ok(json!({
        "id": row.get::<_, String>(0)?,
        "instanceId": row.get::<_, String>(1)?,
        "recordType": row.get::<_, String>(2)?,
        "moleculeId": row.get::<_, String>(3)?,
        "externalId": row.get::<_, String>(4)?,
        "externalUrl": row.get::<_, Option<String>>(5)?,
        "direction": row.get::<_, String>(6)?,
        "fieldDirection": serde_json::from_str::<Value>(&field_dir).unwrap_or(json!({})),
        "ownership": serde_json::from_str::<Value>(&ownership).unwrap_or(json!({})),
        "syncState": row.get::<_, String>(9)?,
        "lastSyncAt": row.get::<_, Option<String>>(10)?,
        "lastExternalVersion": row.get::<_, Option<String>>(11)?,
        "lastSynced": serde_json::from_str::<Value>(&last_synced).unwrap_or(json!({})),
        "loopCount": row.get::<_, i64>(13)?,
        "createdBy": row.get::<_, String>(14)?,
        "createdAt": row.get::<_, String>(15)?,
        "updatedAt": row.get::<_, String>(16)?,
        "disabledReason": row.get::<_, Option<String>>(17)?,
    }))
}

const CORR_SQL: &str = "SELECT id, instance_id, record_type, molecule_id, external_id, external_url, direction, field_direction_json, ownership_json, sync_state, last_sync_at, last_external_version, last_synced_json, loop_count, created_by, created_at, updated_at, disabled_reason FROM integration_correlations";

/// `integration.correlation.list` — 1:1 per instance (S-01).
pub fn correlation_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.correlation.list")?;
    let instance_id = itsm::p_opt_str(params, "instanceId");
    let record_type = itsm::p_opt_str(params, "recordType");
    let mut sql = format!("{CORR_SQL} WHERE 1=1");
    let mut args: Vec<String> = Vec::new();
    if let Some(i) = instance_id {
        sql.push_str(" AND instance_id = ?");
        args.push(i.to_string());
    }
    if let Some(r) = record_type {
        sql.push_str(" AND record_type = ?");
        args.push(r.to_string());
    }
    sql.push_str(" ORDER BY created_at ASC");
    let limit = p_limit(params);
    let offset = p_offset(params);
    sql.push_str(&format!(" LIMIT {limit} OFFSET {offset}"));
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(args.iter()),
            correlation_row_to_json,
        )
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({ "correlations": out }))
}

/// `integration.correlation.link` — manual linking (sync doc §2.1):
/// a user links a Molecule record to an external record. Audited,
/// permission-checked, explicit — never fuzzy matching on titles.
/// The linked Molecule record keeps its ownership; direction defaults
/// to `inbound` with per-field direction from the active mapping.
pub fn correlation_link(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "integration.correlation.link",
        Some(PERM_SYNC_MANAGE),
    )?;
    let instance_id = itsm::p_str(params, "instanceId")?.to_string();
    let record_type = itsm::p_str(params, "recordType")?.to_string();
    let molecule_id = itsm::p_str(params, "moleculeId")?.to_string();
    let external_id = itsm::p_str(params, "externalId")?.to_string();
    if record_type != "incident" {
        return Err(ApiError::unsupported(format!(
            "Manual linking in Step 7 supports incidents only (got '{record_type}')"
        )));
    }
    let _inst = get_live_instance(&engine.conn, &instance_id)?;
    // The Molecule record must exist.
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM itsm_incidents WHERE id = ?1 AND deleted_at IS NULL",
            params![molecule_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if exists == 0 {
        return Err(ApiError::validation(format!(
            "No live incident '{molecule_id}' to link"
        )));
    }
    // 1:1 per instance, both directions.
    let clash: i64 = engine.conn.query_row(
        "SELECT COUNT(*) FROM integration_correlations WHERE instance_id = ?1 AND record_type = ?2 AND (external_id = ?3 OR molecule_id = ?4)",
        params![instance_id, record_type, external_id, molecule_id],
        |r| r.get(0),
    ).map_err(ApiError::from)?;
    if clash > 0 {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!("Correlation already exists for instance '{instance_id}' with external id '{external_id}' or molecule id '{molecule_id}' (1:1 per instance, S-01)"),
        ));
    }
    let id = format!("corr_{}", crypto::new_uuid());
    let now = now_str();
    let external_url = itsm::p_opt_str(params, "externalUrl")
        .unwrap_or("")
        .to_string();
    // Seed the common ancestor from the current Molecule record: a
    // manual link starts from what Molecule holds now, so only changes
    // after the link count as changes on either side (otherwise every
    // field would look contested on the first poll).
    let (title, priority_code, category): (String, String, String) = engine
        .conn
        .query_row(
            "SELECT title, priority, category FROM itsm_incidents WHERE id = ?1",
            params![molecule_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(ApiError::from)?;
    let ancestor = json!({
        "title": title,
        "priority": pcode_to_canonical_priority(&priority_code),
        "category": category,
    })
    .to_string();
    itsm::in_tx(engine, |engine| {
        engine.conn.execute(
            "INSERT INTO integration_correlations(id, instance_id, record_type, molecule_id, external_id, external_url, direction, field_direction_json, ownership_json, sync_state, last_synced_json, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'inbound', '{}', '{}', 'in_sync', ?7, ?8, ?9, ?8)",
            params![id, instance_id, record_type, molecule_id, external_id, external_url, ancestor, ctx.username, now],
        ).map_err(ApiError::from)?;
        Ok(())
    })?;
    audit_integration(
        engine,
        &ctx,
        "integration.correlation.link",
        &id,
        "success",
        &format!("instance {instance_id} incident {molecule_id} <-> external {external_id}"),
    );
    engine
        .conn
        .query_row(
            &format!("{CORR_SQL} WHERE id = ?1"),
            params![id],
            correlation_row_to_json,
        )
        .map_err(ApiError::from)
}

/// `integration.snapshot.get` — Layer-3 source snapshots are
/// access-controlled like secrets (normalization doc §2): Admin only,
/// never in events or logs, never in list responses.
pub fn snapshot_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "integration.snapshot.get",
        Some(PERM_INTEGRATION_ADMIN),
    )?;
    let id = itsm::p_str(params, "snapshotId")?;
    let row = engine.conn.query_row(
        "SELECT id, correlation_id, instance_id, external_id, record_type, fetched_at, fetch_method, payload_json, payload_bytes, created_at FROM integration_snapshots WHERE id = ?1",
        params![id],
        |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "correlationId": r.get::<_, Option<String>>(1)?,
                "instanceId": r.get::<_, String>(2)?,
                "externalId": r.get::<_, String>(3)?,
                "recordType": r.get::<_, String>(4)?,
                "fetchedAt": r.get::<_, String>(5)?,
                "fetchMethod": r.get::<_, String>(6)?,
                "payload": serde_json::from_str::<Value>(&r.get::<_, String>(7)?).unwrap_or(Value::Null),
                "payloadBytes": r.get::<_, i64>(8)?,
                "createdAt": r.get::<_, String>(9)?,
            }))
        },
    ).optional().map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Unknown snapshot '{id}'")))?;
    audit_integration(
        engine,
        &ctx,
        "integration.snapshot.get",
        id,
        "success",
        "Layer-3 snapshot read (Admin only)",
    );
    Ok(row)
}

fn review_row_to_json(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let parse = |i: usize| -> Value {
        let s: Option<String> = row.get(i).unwrap_or(None);
        s.and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null)
    };
    Ok(json!({
        "id": row.get::<_, String>(0)?,
        "instanceId": row.get::<_, String>(1)?,
        "recordType": row.get::<_, String>(2)?,
        "moleculeId": row.get::<_, Option<String>>(3)?,
        "externalId": row.get::<_, Option<String>>(4)?,
        "kind": row.get::<_, String>(5)?,
        "field": row.get::<_, Option<String>>(6)?,
        "oldValue": parse(7),
        "incomingValue": parse(8),
        "currentValue": parse(9),
        "ownership": row.get::<_, Option<String>>(10)?,
        "proposedResolution": row.get::<_, Option<String>>(11)?,
        "reason": row.get::<_, String>(12)?,
        "status": row.get::<_, String>(13)?,
        "syncRunId": row.get::<_, Option<String>>(14)?,
        "snapshotId": row.get::<_, Option<String>>(15)?,
        "createdAt": row.get::<_, String>(16)?,
        "resolvedBy": row.get::<_, Option<String>>(17)?,
        "resolvedAt": row.get::<_, Option<String>>(18)?,
        "resolution": row.get::<_, Option<String>>(19)?,
        "resolutionNote": row.get::<_, Option<String>>(20)?,
    }))
}

const REVIEW_SQL: &str = "SELECT id, instance_id, record_type, molecule_id, external_id, kind, field_name, old_value_json, incoming_value_json, current_value_json, ownership, proposed_resolution, reason, status, sync_run_id, snapshot_id, created_at, resolved_by, resolved_at, resolution, resolution_note FROM integration_review_queue";

// 15 arguments: one per review-queue column. A parameter struct
// would just rename the columns; the call sites pass literals, so
// keep the flat signature and silence the lint explicitly.
#[allow(clippy::too_many_arguments)]
fn insert_review(
    conn: &Connection,
    instance_id: &str,
    record_type: &str,
    molecule_id: Option<&str>,
    external_id: Option<&str>,
    kind: &str,
    field: Option<&str>,
    old: Option<&Value>,
    incoming: Option<&Value>,
    current: Option<&Value>,
    ownership: Option<&str>,
    proposed: Option<&str>,
    reason: &str,
    sync_run_id: Option<&str>,
    snapshot_id: Option<&str>,
) -> Result<String, ApiError> {
    let id = format!("rev_{}", crypto::new_uuid());
    conn.execute(
        "INSERT INTO integration_review_queue(id, instance_id, record_type, molecule_id, external_id, kind, field_name, old_value_json, incoming_value_json, current_value_json, ownership, proposed_resolution, reason, status, sync_run_id, snapshot_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'open', ?14, ?15, ?16)",
        params![id, instance_id, record_type, molecule_id, external_id, kind, field, old.map(|v| v.to_string()), incoming.map(|v| v.to_string()), current.map(|v| v.to_string()), ownership, proposed, reason, sync_run_id, snapshot_id, now_str()],
    ).map_err(ApiError::from)?;
    Ok(id)
}

/// `integration.review.list` — the manual-review queue (sync doc §5:
/// old / incoming / current / ownership / proposed resolution, all
/// five, always).
pub fn review_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.review.list")?;
    let status = itsm::p_opt_str(params, "status").unwrap_or("open");
    let instance_id = itsm::p_opt_str(params, "instanceId");
    let mut sql = format!("{REVIEW_SQL} WHERE status = ?1");
    let mut args: Vec<String> = vec![status.to_string()];
    if let Some(i) = instance_id {
        sql.push_str(" AND instance_id = ?2");
        args.push(i.to_string());
    }
    sql.push_str(" ORDER BY created_at ASC");
    let limit = p_limit(params);
    let offset = p_offset(params);
    sql.push_str(&format!(" LIMIT {limit} OFFSET {offset}"));
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), review_row_to_json)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({ "reviews": out }))
}

// ---------------------------------------------------------------------------
// Sync engine: polling / inbound-only (D-13)
// ---------------------------------------------------------------------------

/// P-code -> canonical priority name (domain model §1.4 matrix,
/// reversed). The sync engine compares local values against the last
/// synced ancestor in canonical vocabulary; comparing a P-code
/// against a canonical name would report every field as changed.
fn pcode_to_canonical_priority(p: &str) -> &'static str {
    match p {
        "P1" => "critical",
        "P2" => "high",
        "P3" => "medium",
        _ => "low",
    }
}

/// Canonical priority -> impact/urgency for the derived P1-P5 priority
/// (domain model §1.4 matrix).
fn priority_to_impact_urgency(priority: &str) -> (i64, i64) {
    match priority {
        "critical" => (1, 1),
        "high" => (1, 2),
        "medium" => (2, 2),
        "low" => (3, 3),
        _ => (2, 2),
    }
}

fn canonical_lifecycle(aggregate: &str, value: Option<&str>) -> &'static str {
    match (aggregate, value) {
        ("incident", Some("triaged")) => "triaged",
        ("incident", Some("in-progress")) => "in-progress",
        ("incident", Some("pending")) => "pending",
        ("incident", Some("resolved")) => "resolved",
        ("incident", Some("closed")) => "closed",
        ("incident", Some("cancelled")) => "cancelled",
        _ => "new",
    }
}

/// Create an external-owned read-only mirror incident from a fully
/// normalized record. Emits `itsm.incident.created` + `itsm.sync.record_created`.
#[allow(clippy::too_many_arguments)]
fn create_mirror_incident(
    engine: &Engine,
    ctx: &SessionCtx,
    inst: &Value,
    mapping_version: i64,
    external_id: &str,
    norm: &NormalizedRecord,
    snapshot_id: &str,
    run_id: &str,
) -> Result<String, ApiError> {
    let title = norm
        .canonical
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Untitled imported incident")
        .to_string();
    let description = norm
        .canonical
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let category = norm
        .canonical
        .get("category")
        .and_then(|v| v.as_str())
        .unwrap_or("other")
        .to_string();
    let priority_name = norm
        .canonical
        .get("priority")
        .and_then(|v| v.as_str())
        .unwrap_or("medium");
    let (impact, urgency) = priority_to_impact_urgency(priority_name);
    let priority = itsm::derive_priority(impact, urgency)?;
    let lifecycle = canonical_lifecycle(
        "incident",
        norm.canonical
            .get("lifecycleState")
            .and_then(|v| v.as_str()),
    );
    let id = format!("inc_{}", crypto::new_uuid());
    let number = itsm::next_incident_number(&engine.conn)?;
    let now = now_str();
    let instance_id = inst.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let platform = inst
        .get("adapterKey")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let sync_state = json!({
        "syncState": "in_sync",
        "instanceId": instance_id,
        "externalId": external_id,
        "mappingVersion": mapping_version,
        "snapshotId": snapshot_id,
    })
    .to_string();
    engine.conn.execute(
        "INSERT INTO itsm_incidents(id, number, version, title, description, category, subcategory, service, configuration_item_id, sla_policy_id, impact, urgency, priority, reporter_id, reported_for_id, assignee_id, assignment_group, lifecycle_state, approval_state, execution_state, verification_state, sync_state_json, reopen_count, major_incident, tags_json, source, external_id, origin_system, origin_instance, ownership, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, '', '', '', NULL, ?6, ?7, ?8, 'system', '', '', '', ?9, 'not-required', 'not-applicable', 'not-applicable', ?10, 0, 0, '[]', 'adapter', ?11, ?12, ?13, 'external', 'system', ?14, 'system', ?14)",
        params![id, number, title, description, category, impact, urgency, priority, lifecycle, sync_state, external_id, platform, instance_id, now],
    ).map_err(ApiError::from)?;
    let corr_id = format!("corr_{}", crypto::new_uuid());
    engine.conn.execute(
        "INSERT INTO integration_correlations(id, instance_id, record_type, molecule_id, external_id, direction, field_direction_json, ownership_json, sync_state, last_sync_at, last_external_version, last_synced_json, created_by, created_at, updated_at) VALUES (?1, ?2, 'incident', ?3, ?4, 'inbound', '{}', '{\"__aggregate__\":\"external\"}', 'in_sync', ?5, ?6, ?7, 'system', ?5, ?5)",
        params![corr_id, instance_id, id, external_id, now, norm.external_version, serde_json::to_string(&norm.canonical).unwrap_or_else(|_| "{}".to_string())],
    ).map_err(ApiError::from)?;
    itsm::enqueue_event_for(
        &engine.conn,
        &engine.instance_id,
        "incident",
        "itsm.incident.created",
        &id,
        &id,
        ctx,
        None,
        None,
        json!({"number": number, "title": title, "category": category, "priority": priority, "externalRef": external_id}),
    )?;
    itsm::enqueue_event_for(
        &engine.conn,
        &engine.instance_id,
        "integration_instance",
        "itsm.sync.record_created",
        &id,
        &id,
        ctx,
        None,
        None,
        json!({"instanceId": instance_id, "recordId": id, "externalId": external_id, "direction": "inbound", "mappingVersion": mapping_version, "syncRunId": run_id}),
    )?;
    Ok(id)
}

/// Apply an inbound refresh to an existing mirror (S-01: a mirror is a
/// cache, not a merge participant — external-owned fields refresh by
/// overwrite, audited with old/new). Returns the fields applied.
fn refresh_mirror_incident(
    engine: &Engine,
    ctx: &SessionCtx,
    molecule_id: &str,
    norm: &NormalizedRecord,
    run_id: &str,
    instance_id: &str,
    external_id: &str,
) -> Result<Vec<String>, ApiError> {
    // Current values for the change map (title/priority/category/
    // lifecycle only — description bodies are never emitted).
    let current: (String, String, String, String, i64, i64) = engine.conn.query_row(
        "SELECT title, priority, category, lifecycle_state, impact, urgency FROM itsm_incidents WHERE id = ?1",
        params![molecule_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    ).map_err(ApiError::from)?;
    let mut applied: Vec<String> = Vec::new();
    let mut changes = Map::new();
    let mut sets: Vec<String> = Vec::new();
    let mut args: Vec<String> = Vec::new();
    let mut push_change = |field: &str, old: Value, new: Value| {
        let mut m = Map::new();
        m.insert("old".to_string(), old);
        m.insert("new".to_string(), new);
        changes.insert(field.to_string(), Value::Object(m));
    };
    if let Some(t) = norm.canonical.get("title").and_then(|v| v.as_str()) {
        if t != current.0 {
            push_change("title", json!(current.0), json!(t));
            sets.push("title = ?".to_string());
            args.push(t.to_string());
            applied.push("title".to_string());
        }
    }
    if let Some(d) = norm.canonical.get("description").and_then(|v| v.as_str()) {
        sets.push("description = ?".to_string());
        args.push(d.to_string());
        applied.push("description".to_string());
    }
    if let Some(c) = norm.canonical.get("category").and_then(|v| v.as_str()) {
        if c != current.2 {
            push_change("category", json!(current.2), json!(c));
            sets.push("category = ?".to_string());
            args.push(c.to_string());
            applied.push("category".to_string());
        }
    }
    if let Some(p) = norm.canonical.get("priority").and_then(|v| v.as_str()) {
        let (impact, urgency) = priority_to_impact_urgency(p);
        let derived = itsm::derive_priority(impact, urgency)?;
        if derived != current.1 {
            push_change("priority", json!(current.1), json!(derived));
            sets.push("impact = ?".to_string());
            args.push(impact.to_string());
            sets.push("urgency = ?".to_string());
            args.push(urgency.to_string());
            sets.push("priority = ?".to_string());
            args.push(derived.to_string());
            applied.push("priority".to_string());
        }
    }
    if let Some(l) = norm
        .canonical
        .get("lifecycleState")
        .and_then(|v| v.as_str())
    {
        let target = canonical_lifecycle("incident", Some(l));
        if target != current.3 {
            let from = itsm::IncidentState::from_str(&current.3).ok_or_else(|| {
                ApiError::validation(format!(
                    "Stored lifecycle state '{}' is not a known state",
                    current.3
                ))
            })?;
            let to = itsm::IncidentState::from_str(target).ok_or_else(|| {
                ApiError::validation(format!(
                    "Incoming lifecycle state '{target}' is not a known state"
                ))
            })?;
            if from.allowed_next().contains(&to) {
                push_change("lifecycleState", json!(current.3), json!(target));
                sets.push("lifecycle_state = ?".to_string());
                args.push(target.to_string());
                applied.push("lifecycleState".to_string());
            } else {
                // Illegal proposed transition: needs review, never
                // forced (normalization doc §4).
                insert_review(
                    &engine.conn,
                    instance_id,
                    "incident",
                    Some(molecule_id),
                    Some(external_id),
                    "needs_review",
                    Some("lifecycleState"),
                    Some(&json!(current.3)),
                    Some(&json!(target)),
                    Some(&json!(current.3)),
                    Some("external"),
                    Some("manual"),
                    &format!("Illegal lifecycle transition {} -> {target} proposed by the external record; the state machine refused it", current.3),
                    Some(run_id),
                    None,
                )?;
            }
        }
    }
    if !sets.is_empty() {
        sets.push("version = version + 1".to_string());
        sets.push("updated_at = ?".to_string());
        args.push(now_str());
        let sql = format!("UPDATE itsm_incidents SET {} WHERE id = ?", sets.join(", "));
        let mut stmt_args: Vec<String> = args.clone();
        stmt_args.push(molecule_id.to_string());
        engine
            .conn
            .execute(&sql, rusqlite::params_from_iter(stmt_args.iter()))
            .map_err(ApiError::from)?;
    }
    if !changes.is_empty() {
        itsm::enqueue_event_for(
            &engine.conn,
            &engine.instance_id,
            "incident",
            "itsm.incident.updated",
            molecule_id,
            molecule_id,
            ctx,
            None,
            None,
            json!({"changes": changes}),
        )?;
    }
    itsm::enqueue_event_for(
        &engine.conn,
        &engine.instance_id,
        "integration_instance",
        "itsm.sync.record_synchronized",
        molecule_id,
        molecule_id,
        ctx,
        None,
        None,
        json!({"instanceId": instance_id, "recordId": molecule_id, "externalId": external_id, "direction": "inbound", "changedFields": applied, "syncRunId": run_id}),
    )?;
    Ok(applied)
}

/// Extract the record list from a platform list response. Accepts a
/// bare array, or an object with `records` / `items` / `value` /
/// `result` arrays. Anything else is a terminal error for the run —
/// never a cue to guess a new shape mid-run (generic adapter §3).
fn extract_records(body: &Value) -> Result<Vec<Value>, AdapterError> {
    if let Some(arr) = body.as_array() {
        return Ok(arr.clone());
    }
    if let Some(obj) = body.as_object() {
        for key in ["records", "items", "value", "result"] {
            if let Some(arr) = obj.get(key).and_then(|v| v.as_array()) {
                return Ok(arr.clone());
            }
        }
    }
    Err(AdapterError::Validation(
        "List response is neither an array nor an object with a records/items/value/result array"
            .to_string(),
    ))
}

fn next_link(body: &Value) -> Option<String> {
    body.as_object()
        .and_then(|o| {
            o.get("next")
                .or_else(|| o.get("nextLink"))
                .or_else(|| o.get("next_link"))
        })
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

/// `integration.sync.run` — one poll cycle (inbound only, D-13).
/// Reads external records through the generic adapter's list
/// operation, or — for a Step 8 platform instance — through the
/// adapter profile's list endpoint + pagination, normalizes each
/// through the active mapping, and applies it per the
/// ownership/conflict rules. The run is recorded with counts and
/// per-record outcomes; nothing is auto-applied that the rules do
/// not permit.
pub fn sync_run(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "integration.sync.run", Some(PERM_SYNC_MANAGE))?;
    let instance_id = itsm::p_str(params, "instanceId")?.to_string();
    let aggregate = itsm::p_opt_str(params, "aggregate")
        .unwrap_or("incident")
        .to_string();
    let inst = get_live_instance(&engine.conn, &instance_id)?;
    let adapter = get_adapter(
        &engine.conn,
        inst.get("adapterKey")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    )?;
    let run_id = format!("run_{}", crypto::new_uuid());
    let started_at = now_str();
    let started_instant = Instant::now();
    // Record the run first so a failure mid-poll is still visible.
    engine.conn.execute(
        "INSERT INTO integration_sync_runs(id, instance_id, kind, direction, status, started_at, started_by) VALUES (?1, ?2, 'poll', 'inbound', 'running', ?3, ?4)",
        params![run_id, instance_id, started_at, ctx.username],
    ).map_err(ApiError::from)?;
    let finish = |engine: &Engine,
                  status: &str,
                  counts: &Value,
                  err: Option<&AdapterError>|
     -> Result<(), ApiError> {
        engine.conn.execute(
            "UPDATE integration_sync_runs SET status = ?1, finished_at = ?2, counts_json = ?3, error_code = ?4, error_message = ?5, duration_ms = ?6 WHERE id = ?7",
            params![status, now_str(), counts.to_string(), err.map(|e| e.code()), err.map(|e| e.message()), started_instant.elapsed().as_millis() as i64, run_id],
        ).map_err(ApiError::from)?;
        Ok(())
    };
    // Gate checks (fail the run, don't pretend it ran).
    let fail_with = |engine: &Engine, e: AdapterError| -> Result<Value, ApiError> {
        let counts = json!({"imported": 0, "updated": 0, "skipped": 0, "conflicts": 0, "needsReview": 0, "blocked": 0, "rejected": 0, "quarantinedFields": 0});
        finish(engine, "failed", &counts, Some(&e))?;
        audit_integration(
            engine,
            &ctx,
            "integration.sync.run",
            &run_id,
            "failed",
            &e.message(),
        );
        Ok(
            json!({"runId": run_id, "instanceId": instance_id, "status": "failed", "errorCode": e.code(), "errorMessage": e.message(), "counts": counts}),
        )
    };
    if inst.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
        return fail_with(
            engine,
            AdapterError::Validation("Instance is disabled; sync refuses to run".to_string()),
        );
    }
    if let Err(e) = require_implemented(&adapter) {
        return fail_with(
            engine,
            AdapterError::UnsupportedCapability(e.message.clone()),
        );
    }
    if aggregate != "incident" {
        return fail_with(engine, AdapterError::UnsupportedCapability(format!(
            "Step 7 imports incidents only; aggregate '{aggregate}' sync is not implemented (its mapping can still be defined and validated)"
        )));
    }
    // Rate-limit gate: the sender backs off the instance, never hammers it.
    if let Some(until) = inst.get("rateLimitUntil").and_then(|v| v.as_str()) {
        if parse_ts(until)
            .map(|t| t > chrono::Utc::now())
            .unwrap_or(false)
        {
            return fail_with(
                engine,
                AdapterError::RateLimited {
                    retry_after_secs: 0,
                    message: format!(
                        "Instance is in rate-limit backoff until {until}; sync refused until then"
                    ),
                },
            );
        }
    }
    let mapping = match active_mapping(&engine.conn, &instance_id, &aggregate)? {
        Some(m) => m,
        None => {
            return fail_with(engine, AdapterError::Validation(format!(
                "No active mapping for aggregate '{aggregate}' on this instance; create and activate one first"
            )));
        }
    };
    let mapping_def = mapping.get("definition").cloned().unwrap_or(Value::Null);
    let mapping_version = mapping.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    // Step 8: platform instances list through their adapter profile;
    // generic instances keep the OpenAPI definition + list operation.
    let adapter_key = inst
        .get("adapterKey")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let platform_profile = crate::itsm_step8::profile(&adapter_key);
    let list_op: Option<Value> = if platform_profile.is_some() {
        None
    } else {
        match active_generic_definition(&engine.conn, &instance_id)? {
            Some(d) => list_operation(&d),
            None => {
                return fail_with(engine, AdapterError::Validation(
                    "No active generic connector definition on this instance; import an OpenAPI document first".to_string(),
                ));
            }
        }
    };
    if platform_profile.is_none() && list_op.is_none() {
        return fail_with(engine, AdapterError::Validation(
            "The active connector definition selects no list operation for incidents; select one first".to_string(),
        ));
    }
    let base_url = inst
        .get("baseUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let allow_plaintext = inst
        .get("allowPlaintextLoopback")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let (auth_name, auth_value) = match auth_header(engine, &inst) {
        Ok(h) => h,
        Err(e) => return fail_with(engine, AdapterError::Validation(e.message.clone())),
    };
    let mut counts = json!({"imported": 0, "updated": 0, "skipped": 0, "conflicts": 0, "needsReview": 0, "blocked": 0, "rejected": 0, "quarantinedFields": 0});
    let bump = |counts: &mut Value, key: &str, n: i64| {
        let cur = counts.get(key).and_then(|v| v.as_i64()).unwrap_or(0);
        counts[key] = json!(cur + n);
    };
    // Emit sync_started (transactional with the run row is impossible
    // here — the run spans HTTP calls — so the event is emitted in its
    // own savepoint; the run row is the durable record).
    {
        let _ = emit_integration(
            engine,
            "itsm.integration.sync_started",
            "integration_instance",
            &instance_id,
            &ctx,
            json!({"instanceId": instance_id, "syncRunId": run_id, "direction": "inbound", "scope": aggregate}),
        );
    }
    let mut page: usize = 0;
    let mut url = match &platform_profile {
        Some(p) => crate::itsm_step8::list_url(p, &base_url, 0),
        None => format!(
            "{}{}",
            base_url.trim_end_matches('/'),
            list_op
                .as_ref()
                .and_then(|o| o.get("path"))
                .and_then(|v| v.as_str())
                .unwrap_or("/incidents")
        ),
    };
    let mut pages = 0usize;
    let mut total_records = 0usize;
    let mut run_error: Option<AdapterError> = None;
    'pages: while pages < MAX_PAGES_PER_RUN && total_records < MAX_RECORDS_PER_RUN {
        pages += 1;
        let accept = platform_profile.as_ref().and_then(|p| p.accept_header);
        let resp = match http_request_accept(
            "GET",
            &url,
            &[(auth_name.clone(), auth_value.clone())],
            None,
            allow_plaintext,
            accept,
        ) {
            Ok(r) => r,
            Err(e) => {
                run_error = Some(e);
                break 'pages;
            }
        };
        if resp.status == 429 {
            let retry = resp.retry_after_secs().unwrap_or(
                platform_profile
                    .as_ref()
                    .map(|p| p.default_retry_after_secs)
                    .unwrap_or(DEFAULT_RETRY_AFTER_SECS),
            );
            let until = chrono::Utc::now() + chrono::Duration::seconds(retry as i64);
            let _ = engine.conn.execute(
                "UPDATE integration_instances SET rate_limit_until = ?1, consecutive_429 = consecutive_429 + 1, updated_at = ?2 WHERE id = ?3",
                params![until.to_rfc3339(), now_str(), instance_id],
            );
            run_error = Some(AdapterError::RateLimited {
                retry_after_secs: retry,
                message: format!(
                    "Platform rate-limited the poll (HTTP 429); backing off until {}",
                    until.to_rfc3339()
                ),
            });
            break 'pages;
        }
        if !(200..300).contains(&resp.status) {
            run_error = Some(match &platform_profile {
                Some(p) => crate::itsm_step8::platform_http_error(
                    p,
                    resp.status,
                    &body_excerpt(&resp),
                    resp.retry_after_secs(),
                ),
                None => http_status_error(resp.status, &body_excerpt(&resp)),
            });
            break 'pages;
        }
        // A 2xx clears the backoff.
        let _ = engine.conn.execute(
            "UPDATE integration_instances SET rate_limit_until = NULL, consecutive_429 = 0 WHERE id = ?1",
            params![instance_id],
        );
        let body: Value = match serde_json::from_str(&resp.body_text()) {
            Ok(v) => v,
            Err(_) => {
                run_error = Some(AdapterError::Validation(
                    "List response is not valid JSON".to_string(),
                ));
                break 'pages;
            }
        };
        let records = match &platform_profile {
            Some(p) => crate::itsm_step8::extract_platform_records(p, &body),
            None => extract_records(&body),
        };
        let records = match records {
            Ok(r) => r,
            Err(e) => {
                run_error = Some(e);
                break 'pages;
            }
        };
        let page_records = records.len();
        for raw in &records {
            total_records += 1;
            if total_records > MAX_RECORDS_PER_RUN {
                break;
            }
            let external_id = raw
                .get("id")
                .or_else(|| raw.get("number"))
                .or_else(|| raw.get("externalId"))
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                });
            let external_id = match external_id {
                Some(e) if !e.is_empty() => e,
                _ => {
                    bump(&mut counts, "blocked", 1);
                    continue;
                }
            };
            let norm = normalize_record(&mapping_def, &aggregate, raw);
            // Layer 3 snapshot (bounded; oversize = blocked, never
            // truncated silently).
            let payload_str = raw.to_string();
            if payload_str.len() > MAX_SNAPSHOT_BYTES {
                bump(&mut counts, "blocked", 1);
                continue;
            }
            let snapshot_id = format!("snap_{}", crypto::new_uuid());
            let corr_id: Option<String> = engine.conn.query_row(
                "SELECT id FROM integration_correlations WHERE instance_id = ?1 AND record_type = ?2 AND external_id = ?3",
                params![instance_id, aggregate, external_id],
                |r| r.get(0),
            ).optional().map_err(ApiError::from)?;
            let corr_molecule: Option<(String, String, String)> = corr_id.as_ref().and_then(|cid| {
                engine.conn.query_row(
                    "SELECT molecule_id, sync_state, last_external_version FROM integration_correlations WHERE id = ?1",
                    params![cid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2).unwrap_or_default())),
                ).ok()
            });
            let save = itsm::in_tx(engine, |engine| {
                engine.conn.execute(
                    "INSERT INTO integration_snapshots(id, correlation_id, instance_id, external_id, record_type, fetched_at, fetch_method, payload_json, payload_bytes, created_at) VALUES (?1, ?2, ?3, ?4, 'incident', ?5, 'poll', ?6, ?7, ?5)",
                    params![snapshot_id, corr_id, instance_id, external_id, now_str(), payload_str, payload_str.len() as i64],
                ).map_err(ApiError::from)?;
                // Quarantined unknown fields: visible, never dropped.
                for field in &norm.unmapped_fields {
                    let qid = format!("q_{}", crypto::new_uuid());
                    engine.conn.execute(
                        "INSERT INTO integration_quarantine(id, instance_id, external_id, record_type, field_name, field_value_json, reason, sync_run_id, status, created_at) VALUES (?1, ?2, ?3, 'incident', ?4, ?5, 'unknown field: no mapping declares it (S-02: quarantined, never auto-imported)', ?6, 'open', ?7)",
                        params![qid, instance_id, external_id, field, raw.get(field).map(|v| v.to_string()), run_id, now_str()],
                    ).map_err(ApiError::from)?;
                }
                Ok(())
            });
            if let Err(e) = save {
                bump(&mut counts, "blocked", 1);
                let _ = e;
                continue;
            }
            bump(
                &mut counts,
                "quarantinedFields",
                norm.unmapped_fields.len() as i64,
            );
            match norm.outcome.as_str() {
                "blocked" => {
                    bump(&mut counts, "blocked", 1);
                    let _ = insert_review(
                        &engine.conn,
                        &instance_id,
                        "incident",
                        None,
                        Some(&external_id),
                        "blocked",
                        None,
                        None,
                        None,
                        None,
                        None,
                        Some("manual"),
                        &format!("Import blocked: {}", norm.flags.join("; ")),
                        Some(&run_id),
                        Some(&snapshot_id),
                    );
                }
                "needs_review" => {
                    bump(&mut counts, "needsReview", 1);
                    let review_id = insert_review(
                        &engine.conn,
                        &instance_id,
                        "incident",
                        None,
                        Some(&external_id),
                        "needs_review",
                        None,
                        None,
                        None,
                        None,
                        None,
                        Some("manual"),
                        &format!("Needs review: {}", norm.flags.join("; ")),
                        Some(&run_id),
                        Some(&snapshot_id),
                    )
                    .unwrap_or_default();
                    let _ = emit_integration(
                        engine,
                        "itsm.integration.review_required",
                        "integration_instance",
                        &instance_id,
                        &ctx,
                        json!({"instanceId": instance_id, "reviewId": review_id, "externalId": external_id, "kind": "needs_review", "syncRunId": run_id}),
                    );
                }
                "fully_normalized" | "partially_normalized" => {
                    // Trusted auto-import (S-02) — only fully normalized
                    // records from trusted instances auto-import.
                    let trusted = inst
                        .get("trustedAutoImport")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                        && norm.outcome == "fully_normalized";
                    match corr_molecule {
                        None => {
                            if trusted {
                                match itsm::in_tx(engine, |engine| {
                                    create_mirror_incident(
                                        engine,
                                        &ctx,
                                        &inst,
                                        mapping_version,
                                        &external_id,
                                        &norm,
                                        &snapshot_id,
                                        &run_id,
                                    )
                                }) {
                                    Ok(_) => bump(&mut counts, "imported", 1),
                                    Err(_) => bump(&mut counts, "blocked", 1),
                                }
                            } else {
                                bump(&mut counts, "needsReview", 1);
                                let review_id = insert_review(
                                    &engine.conn, &instance_id, "incident", None, Some(&external_id),
                                    "import", None, None, Some(&json!(norm.canonical)), None, Some("external"), Some("import"),
                                    "Fully normalized record held for manual review: instance is not trusted for auto-import (S-02)",
                                    Some(&run_id), Some(&snapshot_id),
                                ).unwrap_or_default();
                                let _ = emit_integration(
                                    engine,
                                    "itsm.integration.review_required",
                                    "integration_instance",
                                    &instance_id,
                                    &ctx,
                                    json!({"instanceId": instance_id, "reviewId": review_id, "externalId": external_id, "kind": "import", "syncRunId": run_id}),
                                );
                            }
                        }
                        Some((molecule_id, sync_state, last_version)) => {
                            if sync_state == "conflict" || sync_state == "quarantined" {
                                // Held until the conflict resolves — not
                                // applied, not lost.
                                bump(&mut counts, "skipped", 1);
                                continue;
                            }
                            if last_version == norm.external_version {
                                // Same version token: normally an echo /
                                // unchanged record (acknowledged, not
                                // re-applied). But the same token with
                                // different canonical content is the echo
                                // loop signature (sync §6): count it, and
                                // quarantine at the threshold.
                                let last_synced_now: Value = engine.conn.query_row(
                                    "SELECT last_synced_json FROM integration_correlations WHERE instance_id = ?1 AND record_type = 'incident' AND external_id = ?2",
                                    params![instance_id, external_id],
                                    |r| r.get::<_, String>(0),
                                ).optional().map_err(ApiError::from)?
                                .and_then(|s| serde_json::from_str(&s).ok())
                                .unwrap_or(Value::Null);
                                if last_synced_now.as_object() == Some(&norm.canonical) {
                                    bump(&mut counts, "skipped", 1);
                                    continue;
                                }
                                let loop_count: i64 = engine.conn.query_row(
                                    "SELECT loop_count FROM integration_correlations WHERE instance_id = ?1 AND record_type = 'incident' AND external_id = ?2",
                                    params![instance_id, external_id],
                                    |r| r.get(0),
                                ).optional().map_err(ApiError::from)?.unwrap_or(0);
                                let loop_count = loop_count + 1;
                                let _ = engine.conn.execute(
                                    "UPDATE integration_correlations SET loop_count = ?1, updated_at = ?2 WHERE instance_id = ?3 AND record_type = 'incident' AND external_id = ?4",
                                    params![loop_count, now_str(), instance_id, external_id],
                                );
                                if loop_count >= LOOP_SUSPECT_THRESHOLD {
                                    let _ = engine.conn.execute(
                                        "UPDATE integration_correlations SET sync_state = 'quarantined', updated_at = ?1 WHERE instance_id = ?2 AND record_type = 'incident' AND external_id = ?3",
                                        params![now_str(), instance_id, external_id],
                                    );
                                    let _ = insert_review(
                                        &engine.conn, &instance_id, "incident", Some(&molecule_id), Some(&external_id),
                                        "loop_suspected", Some("sync"), None, None, None, None, Some("manual"),
                                        &format!("Loop suspected: the same external version arrived {loop_count} times with different content; automatic sync stopped for this record (sync §6 circuit breaker)"),
                                        Some(&run_id), Some(&snapshot_id),
                                    );
                                    let _ = emit_integration(
                                        engine,
                                        "itsm.sync.quarantined",
                                        "integration_instance",
                                        &instance_id,
                                        &ctx,
                                        json!({"instanceId": instance_id, "recordId": molecule_id, "externalId": external_id, "reason": "loop_suspected", "syncRunId": run_id}),
                                    );
                                    bump(&mut counts, "conflicts", 1);
                                } else {
                                    bump(&mut counts, "skipped", 1);
                                }
                                continue;
                            }
                            // Compare against the last synced ancestor.
                            let last_synced: Value = engine.conn.query_row(
                                "SELECT last_synced_json FROM integration_correlations WHERE instance_id = ?1 AND record_type = 'incident' AND external_id = ?2",
                                params![instance_id, external_id],
                                |r| r.get::<_, String>(0),
                            ).optional().map_err(ApiError::from)?
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or(Value::Null);
                            let last_map = last_synced.as_object().cloned().unwrap_or_default();
                            // Local changes = current incident values vs
                            // ancestor (mirrors cannot be edited via the
                            // API, but a Molecule-owned linked record can).
                            let local: (String, String, String) = engine.conn.query_row(
                                "SELECT title, priority, category FROM itsm_incidents WHERE id = ?1",
                                params![molecule_id],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            ).map_err(ApiError::from)?;
                            let mut incoming_changed: Vec<String> = Vec::new();
                            let mut local_changed: Vec<String> = Vec::new();
                            for (k, v) in &norm.canonical {
                                let old = last_map.get(k);
                                if old != Some(v) {
                                    incoming_changed.push(k.clone());
                                }
                            }
                            let local_priority = pcode_to_canonical_priority(&local.1).to_string();
                            let local_map = json!({"title": local.0, "priority": local_priority, "category": local.2});
                            for (k, v) in [
                                ("title", local.0.clone()),
                                ("priority", local_priority.clone()),
                                ("category", local.2.clone()),
                            ] {
                                let old = last_map.get(k).and_then(|x| x.as_str()).unwrap_or("");
                                if old != v {
                                    local_changed.push(k.to_string());
                                }
                            }
                            let _ = local_map;
                            // Ownership for this correlation: mirrors are
                            // external-owned; linked Molecule-owned
                            // records keep their ownership.
                            let ownership: String = engine
                                .conn
                                .query_row(
                                    "SELECT ownership FROM itsm_incidents WHERE id = ?1",
                                    params![molecule_id],
                                    |r| r.get(0),
                                )
                                .map_err(ApiError::from)?;
                            let contested: Vec<String> = incoming_changed
                                .iter()
                                .filter(|f| local_changed.contains(f))
                                .cloned()
                                .collect();
                            if ownership == "external" {
                                // S-01: inbound refresh overwrites
                                // mirror values (a mirror is a cache).
                                // Loop guard: same version token but
                                // different canonical = echo loop.
                                if last_version == norm.external_version {
                                    bump(&mut counts, "skipped", 1);
                                    continue;
                                }
                                match itsm::in_tx(engine, |engine| {
                                    let applied = refresh_mirror_incident(
                                        engine,
                                        &ctx,
                                        &molecule_id,
                                        &norm,
                                        &run_id,
                                        &instance_id,
                                        &external_id,
                                    )?;
                                    engine.conn.execute(
                                        "UPDATE integration_correlations SET sync_state = 'in_sync', last_sync_at = ?1, last_external_version = ?2, last_synced_json = ?3, loop_count = 0, updated_at = ?1 WHERE instance_id = ?4 AND record_type = 'incident' AND external_id = ?5",
                                        params![now_str(), norm.external_version, serde_json::to_string(&norm.canonical).unwrap_or_else(|_| "{}".to_string()), instance_id, external_id],
                                    ).map_err(ApiError::from)?;
                                    Ok(applied)
                                }) {
                                    Ok(applied) => {
                                        if applied.is_empty() {
                                            bump(&mut counts, "skipped", 1);
                                        } else {
                                            bump(&mut counts, "updated", 1);
                                        }
                                    }
                                    Err(_) => bump(&mut counts, "blocked", 1),
                                }
                            } else if contested.is_empty() {
                                // Safe merge: disjoint fields apply.
                                match itsm::in_tx(engine, |engine| {
                                    let applied = refresh_mirror_incident(
                                        engine,
                                        &ctx,
                                        &molecule_id,
                                        &norm,
                                        &run_id,
                                        &instance_id,
                                        &external_id,
                                    )?;
                                    engine.conn.execute(
                                        "UPDATE integration_correlations SET sync_state = 'in_sync', last_sync_at = ?1, last_external_version = ?2, last_synced_json = ?3, updated_at = ?1 WHERE instance_id = ?4 AND record_type = 'incident' AND external_id = ?5",
                                        params![now_str(), norm.external_version, serde_json::to_string(&norm.canonical).unwrap_or_else(|_| "{}".to_string()), instance_id, external_id],
                                    ).map_err(ApiError::from)?;
                                    Ok(applied)
                                }) {
                                    Ok(applied) => {
                                        if applied.is_empty() {
                                            bump(&mut counts, "skipped", 1);
                                        } else {
                                            bump(&mut counts, "updated", 1);
                                        }
                                    }
                                    Err(_) => bump(&mut counts, "blocked", 1),
                                }
                            } else {
                                // Contested same-field, no ownership
                                // rule: manual review, never
                                // auto-resolved (S-04).
                                bump(&mut counts, "conflicts", 1);
                                for field in &contested {
                                    let old = last_map.get(field).cloned().unwrap_or(Value::Null);
                                    let incoming =
                                        norm.canonical.get(field).cloned().unwrap_or(Value::Null);
                                    let current = match field.as_str() {
                                        "title" => json!(local.0),
                                        "priority" => json!(pcode_to_canonical_priority(&local.1)),
                                        "category" => json!(local.2),
                                        _ => Value::Null,
                                    };
                                    let _ = insert_review(
                                        &engine.conn, &instance_id, "incident", Some(&molecule_id), Some(&external_id),
                                        "conflict", Some(field), Some(&old), Some(&incoming), Some(&current), None, Some("manual"),
                                        &format!("Same field '{field}' changed on both sides with no ownership rule (S-04)"),
                                        Some(&run_id), Some(&snapshot_id),
                                    );
                                }
                                let _ = engine.conn.execute(
                                    "UPDATE integration_correlations SET sync_state = 'conflict', updated_at = ?1 WHERE instance_id = ?2 AND record_type = 'incident' AND external_id = ?3",
                                    params![now_str(), instance_id, external_id],
                                );
                                let _ = emit_integration(
                                    engine,
                                    "itsm.integration.sync_conflict",
                                    "integration_instance",
                                    &instance_id,
                                    &ctx,
                                    json!({"instanceId": instance_id, "recordId": molecule_id, "externalId": external_id, "field": contested.join(","), "ownership": Value::Null, "proposedResolution": "manual", "syncRunId": run_id}),
                                );
                            }
                        }
                    }
                }
                _ => {
                    bump(&mut counts, "blocked", 1);
                }
            }
        }
        // Pagination: platform instances advance the profile's
        // paging parameters (offset / start / $skip / page, or the
        // envelope's has-more flag); generic instances follow the
        // platform's next link on the same host only.
        match &platform_profile {
            Some(p) => {
                if crate::itsm_step8::has_more_pages(p, &body, page_records) {
                    page += 1;
                    url = crate::itsm_step8::list_url(p, &base_url, page);
                } else {
                    break 'pages;
                }
            }
            None => match next_link(&body) {
                Some(next) => {
                    if next.starts_with('/') {
                        url = format!("{}{}", base_url.trim_end_matches('/'), next);
                    } else if next.starts_with(&base_url) {
                        url = next;
                    } else {
                        run_error = Some(AdapterError::Validation(
                            "List response paginates to a different host; refusing to follow (SSRF defence)".to_string(),
                        ));
                        break 'pages;
                    }
                }
                None => break 'pages,
            },
        }
    }
    let status = if let Some(e) = &run_error {
        if matches!(e, AdapterError::RateLimited { .. }) {
            "rate_limited"
        } else {
            "failed"
        }
    } else {
        "completed"
    };
    finish(engine, status, &counts, run_error.as_ref())?;
    let _ = engine.conn.execute(
        "UPDATE integration_instances SET health_state = ?1, updated_at = ?2 WHERE id = ?3",
        params![
            if status == "completed" {
                "healthy"
            } else if status == "rate_limited" {
                "rate_limited"
            } else {
                "degraded"
            },
            now_str(),
            instance_id
        ],
    );
    let event = match status {
        "completed" => "itsm.integration.sync_completed",
        _ => "itsm.integration.sync_failed",
    };
    let mut payload = json!({"instanceId": instance_id, "syncRunId": run_id, "counts": counts, "durationMs": started_instant.elapsed().as_millis() as i64});
    if let Some(e) = &run_error {
        payload["errorCode"] = json!(e.code());
        payload["errorMessage"] = json!(e.message());
        payload["retryable"] = json!(e.retryable());
    }
    let _ = emit_integration(
        engine,
        event,
        "integration_instance",
        &instance_id,
        &ctx,
        payload,
    );
    audit_integration(
        engine,
        &ctx,
        "integration.sync.run",
        &run_id,
        status,
        &format!("instance {instance_id} aggregate {aggregate}"),
    );
    Ok(json!({
        "runId": run_id,
        "instanceId": instance_id,
        "status": status,
        "counts": counts,
        "errorCode": run_error.as_ref().map(|e| e.code()),
        "errorMessage": run_error.as_ref().map(|e| e.message()),
    }))
}

/// `integration.sync.listRuns`
pub fn sync_list_runs(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.sync.listRuns")?;
    let instance_id = itsm::p_str(params, "instanceId")?;
    let limit = p_limit(params);
    let offset = p_offset(params);
    let mut stmt = engine.conn.prepare(
        "SELECT id, instance_id, kind, direction, status, mapping_version, definition_version, started_at, finished_at, counts_json, error_code, error_message, duration_ms, started_by FROM integration_sync_runs WHERE instance_id = ?1 ORDER BY started_at DESC LIMIT ?2 OFFSET ?3",
    ).map_err(ApiError::from)?;
    let rows = stmt.query_map(params![instance_id, limit, offset], |r| {
        Ok(json!({
            "id": r.get::<_, String>(0)?,
            "instanceId": r.get::<_, String>(1)?,
            "kind": r.get::<_, String>(2)?,
            "direction": r.get::<_, String>(3)?,
            "status": r.get::<_, String>(4)?,
            "mappingVersion": r.get::<_, Option<i64>>(5)?,
            "definitionVersion": r.get::<_, Option<i64>>(6)?,
            "startedAt": r.get::<_, String>(7)?,
            "finishedAt": r.get::<_, Option<String>>(8)?,
            "counts": serde_json::from_str::<Value>(&r.get::<_, String>(9)?).unwrap_or(json!({})),
            "errorCode": r.get::<_, Option<String>>(10)?,
            "errorMessage": r.get::<_, Option<String>>(11)?,
            "durationMs": r.get::<_, Option<i64>>(12)?,
            "startedBy": r.get::<_, String>(13)?,
        }))
    }).map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({ "runs": out }))
}

/// `integration.sync.getRun`
pub fn sync_get_run(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.sync.getRun")?;
    let id = itsm::p_str(params, "runId")?;
    engine.conn.query_row(
        "SELECT id, instance_id, kind, direction, status, mapping_version, definition_version, started_at, finished_at, counts_json, error_code, error_message, duration_ms, started_by FROM integration_sync_runs WHERE id = ?1",
        params![id],
        |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "instanceId": r.get::<_, String>(1)?,
                "kind": r.get::<_, String>(2)?,
                "direction": r.get::<_, String>(3)?,
                "status": r.get::<_, String>(4)?,
                "mappingVersion": r.get::<_, Option<i64>>(5)?,
                "definitionVersion": r.get::<_, Option<i64>>(6)?,
                "startedAt": r.get::<_, String>(7)?,
                "finishedAt": r.get::<_, Option<String>>(8)?,
                "counts": serde_json::from_str::<Value>(&r.get::<_, String>(9)?).unwrap_or(json!({})),
                "errorCode": r.get::<_, Option<String>>(10)?,
                "errorMessage": r.get::<_, Option<String>>(11)?,
                "durationMs": r.get::<_, Option<i64>>(12)?,
                "startedBy": r.get::<_, String>(13)?,
            }))
        },
    ).optional().map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Unknown sync run '{id}'")))
}

/// `integration.review.resolve` — resolves one review item. The
/// resolution writes a new common ancestor, so resolving a conflict
/// does not re-trigger the same conflict (sync doc §5).
pub fn review_resolve(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "integration.review.resolve", Some(PERM_SYNC_MANAGE))?;
    let id = itsm::p_str(params, "reviewId")?.to_string();
    let resolution = itsm::p_str(params, "resolution")?.to_string();
    let note = itsm::valid_text(itsm::p_str(params, "reason")?, "reason", 500)?;
    if !["keep-local", "take-incoming", "merged", "import", "discard"]
        .contains(&resolution.as_str())
    {
        return Err(ApiError::validation(format!(
            "Unknown resolution '{resolution}' (expected keep-local, take-incoming, merged, import, or discard)"
        )));
    }
    let item: Value = engine
        .conn
        .query_row(
            &format!("{REVIEW_SQL} WHERE id = ?1"),
            params![id],
            review_row_to_json,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Unknown review item '{id}'")))?;
    if item.get("status").and_then(|v| v.as_str()) != Some("open") {
        return Err(ApiError::validation(format!(
            "Review item '{id}' is already '{}'",
            item.get("status").and_then(|v| v.as_str()).unwrap_or("?")
        )));
    }
    let kind = item
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let instance_id = item
        .get("instanceId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    match (kind.as_str(), resolution.as_str()) {
        ("import", "import") => {
            // Re-normalize the snapshot under the current active mapping
            // and create the mirror.
            let snapshot_id = item
                .get("snapshotId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let payload: Value = engine
                .conn
                .query_row(
                    "SELECT payload_json FROM integration_snapshots WHERE id = ?1",
                    params![snapshot_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(ApiError::from)?
                .and_then(|s| serde_json::from_str(&s).ok())
                .ok_or_else(|| {
                    ApiError::validation(
                        "The import snapshot is gone; the record cannot be imported".to_string(),
                    )
                })?;
            let mapping =
                active_mapping(&engine.conn, &instance_id, "incident")?.ok_or_else(|| {
                    ApiError::validation("No active incident mapping on this instance".to_string())
                })?;
            let mapping_def = mapping.get("definition").cloned().unwrap_or(Value::Null);
            let mapping_version = mapping.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
            let norm = normalize_record(&mapping_def, "incident", &payload);
            if norm.outcome == "blocked" {
                return Err(ApiError::validation(format!(
                    "Still blocked under the current mapping: {}",
                    norm.flags.join("; ")
                )));
            }
            let external_id = item
                .get("externalId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let inst = get_live_instance(&engine.conn, &instance_id)?;
            let molecule_id = itsm::in_tx(engine, |engine| {
                create_mirror_incident(
                    engine,
                    &ctx,
                    &inst,
                    mapping_version,
                    &external_id,
                    &norm,
                    &snapshot_id,
                    "manual-review",
                )
            })?;
            let _ = molecule_id;
        }
        ("conflict", "keep-local") | ("conflict", "take-incoming") | ("conflict", "merged") => {
            let molecule_id = item
                .get("moleculeId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let external_id = item
                .get("externalId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let field = item
                .get("field")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let chosen: Value = match resolution.as_str() {
                "keep-local" => item.get("currentValue").cloned().unwrap_or(Value::Null),
                "take-incoming" => item.get("incomingValue").cloned().unwrap_or(Value::Null),
                "merged" => params.get("value").cloned().ok_or_else(|| {
                    ApiError::validation(
                        "resolution 'merged' requires a 'value' parameter".to_string(),
                    )
                })?,
                _ => unreachable!(),
            };
            // Apply the chosen value through the mirror refresh path
            // (only title/category/priority/lifecycle are resolvable
            // per field in Step 7).
            if ["title", "category", "priority", "lifecycleState"].contains(&field.as_str()) {
                let mut canon = Map::new();
                let v = match field.as_str() {
                    "priority" => {
                        // Incoming/local values are P-codes here; map
                        // back to a canonical priority name.
                        let code = chosen.as_str().unwrap_or("");
                        let name = match code {
                            "P1" => "critical",
                            "P2" => "high",
                            "P3" => "medium",
                            _ => "low",
                        };
                        Value::String(name.to_string())
                    }
                    _ => chosen.clone(),
                };
                canon.insert(field.clone(), v);
                let norm = NormalizedRecord {
                    canonical: canon,
                    extensions: Map::new(),
                    unmapped_fields: vec![],
                    flags: vec![],
                    outcome: "fully_normalized".to_string(),
                    external_version: item
                        .get("incomingValue")
                        .map(|v| v.to_string())
                        .unwrap_or_default(),
                };
                let _ = itsm::in_tx(engine, |engine| {
                    refresh_mirror_incident(
                        engine,
                        &ctx,
                        &molecule_id,
                        &norm,
                        "manual-review",
                        &instance_id,
                        &external_id,
                    )
                })?;
            }
            // New common ancestor: record the resolved values as synced
            // AND the incoming external version as seen (sync doc §5:
            // resolving a conflict must not re-trigger the same
            // conflict — the next comparison starts from the resolved
            // state). The version token comes from the review item's
            // snapshot, the same way the poller computes it.
            let last_synced: Value = engine.conn.query_row(
                "SELECT last_synced_json FROM integration_correlations WHERE instance_id = ?1 AND record_type = 'incident' AND external_id = ?2",
                params![instance_id, external_id],
                |r| r.get::<_, String>(0),
            ).optional().map_err(ApiError::from)?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(json!({}));
            let mut ancestor = last_synced.as_object().cloned().unwrap_or_default();
            ancestor.insert(field.clone(), chosen);
            let snapshot_id = item
                .get("snapshotId")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let resolved_version: Option<String> = engine
                .conn
                .query_row(
                    "SELECT payload_json FROM integration_snapshots WHERE id = ?1",
                    params![snapshot_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(ApiError::from)?
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .map(|raw| {
                    raw.get("updatedAt")
                        .or_else(|| raw.get("updated_at"))
                        .or_else(|| raw.get("version"))
                        .map(|v| match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .unwrap_or_else(|| crypto::sha256_hex(&raw.to_string()))
                });
            match resolved_version {
                Some(token) => {
                    engine.conn.execute(
                        "UPDATE integration_correlations SET sync_state = 'in_sync', last_synced_json = ?1, last_external_version = ?2, last_sync_at = ?3, updated_at = ?3 WHERE instance_id = ?4 AND record_type = 'incident' AND external_id = ?5",
                        params![Value::Object(ancestor.clone()).to_string(), token, now_str(), instance_id, external_id],
                    ).map_err(ApiError::from)?;
                }
                None => {
                    engine.conn.execute(
                        "UPDATE integration_correlations SET sync_state = 'in_sync', last_synced_json = ?1, last_sync_at = ?2, updated_at = ?2 WHERE instance_id = ?3 AND record_type = 'incident' AND external_id = ?4",
                        params![Value::Object(ancestor.clone()).to_string(), now_str(), instance_id, external_id],
                    ).map_err(ApiError::from)?;
                }
            }
            let _ = emit_integration(
                engine,
                "itsm.sync.conflict_resolved",
                "integration_instance",
                &instance_id,
                &ctx,
                json!({"instanceId": instance_id, "recordId": molecule_id, "externalId": external_id, "field": field, "resolution": resolution, "resolvedBy": ctx.username}),
            );
        }
        ("needs_review", "discard") | ("blocked", "discard") | ("import", "discard") => {
            // Discard: the external record is not imported; the decision
            // is audited and the snapshot is kept (retention follows the
            // record class; no record was created).
        }
        _ => {
            return Err(ApiError::validation(format!(
                "Resolution '{resolution}' is not valid for review kind '{kind}'"
            )));
        }
    }
    let now = now_str();
    engine.conn.execute(
        "UPDATE integration_review_queue SET status = 'resolved', resolved_by = ?1, resolved_at = ?2, resolution = ?3, resolution_note = ?4 WHERE id = ?5",
        params![ctx.username, now, resolution, note, id],
    ).map_err(ApiError::from)?;
    audit_integration(
        engine,
        &ctx,
        "integration.review.resolve",
        &id,
        "success",
        &format!("{kind} resolved as {resolution}: {note}"),
    );
    engine
        .conn
        .query_row(
            &format!("{REVIEW_SQL} WHERE id = ?1"),
            params![id],
            review_row_to_json,
        )
        .map_err(ApiError::from)
}

/// `integration.health.list` — per-instance health (connection, last
/// sync, error counts, open review/quarantine counts). The outbox DLQ
/// is global in Step 5 (no per-instance column), so the DLQ figure is
/// reported as a global total with its scope named, never attributed
/// to one instance (OPEN-7-3).
pub fn health_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.health.list")?;
    let dlq_total: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM itsm_outbox WHERE status = 'dead_letter'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let instances: Vec<Value> = {
        let mut stmt = engine.conn.prepare(
            "SELECT id, adapter_key, display_name, health_state, last_tested_at, last_test_result_json, rate_limit_until, consecutive_429 FROM integration_instances WHERE deleted_at IS NULL ORDER BY created_at ASC",
        ).map_err(ApiError::from)?;
        let rows = stmt.query_map([], |r| {
            Ok(json!({
                "instanceId": r.get::<_, String>(0)?,
                "adapterKey": r.get::<_, String>(1)?,
                "displayName": r.get::<_, String>(2)?,
                "healthState": r.get::<_, String>(3)?,
                "lastTestedAt": r.get::<_, Option<String>>(4)?,
                "lastTestResult": serde_json::from_str::<Value>(&r.get::<_, Option<String>>(5)?.unwrap_or_else(|| "null".to_string())).unwrap_or(Value::Null),
                "rateLimitUntil": r.get::<_, Option<String>>(6)?,
                "consecutive429": r.get::<_, i64>(7)?,
            }))
        }).map_err(ApiError::from)?;
        let mut v = Vec::new();
        for row in rows {
            v.push(row.map_err(ApiError::from)?);
        }
        v
    };
    let mut out = Vec::new();
    for inst in instances {
        let id = inst
            .get("instanceId")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let last_sync: Option<String> = engine.conn.query_row(
            "SELECT MAX(started_at) FROM integration_sync_runs WHERE instance_id = ?1 AND status = 'completed'",
            params![id],
            |r| r.get(0),
        ).optional().map_err(ApiError::from)?.flatten();
        let failed_runs: i64 = engine.conn.query_row(
            "SELECT COUNT(*) FROM integration_sync_runs WHERE instance_id = ?1 AND status IN ('failed', 'rate_limited')",
            params![id],
            |r| r.get(0),
        ).map_err(ApiError::from)?;
        let open_reviews: i64 = engine.conn.query_row(
            "SELECT COUNT(*) FROM integration_review_queue WHERE instance_id = ?1 AND status = 'open'",
            params![id],
            |r| r.get(0),
        ).map_err(ApiError::from)?;
        let open_quarantine: i64 = engine.conn.query_row(
            "SELECT COUNT(*) FROM integration_quarantine WHERE instance_id = ?1 AND status = 'open'",
            params![id],
            |r| r.get(0),
        ).map_err(ApiError::from)?;
        let mut h = inst.as_object().unwrap().clone();
        h.insert("lastSyncAt".to_string(), json!(last_sync));
        h.insert("failedRuns".to_string(), json!(failed_runs));
        h.insert("openReviews".to_string(), json!(open_reviews));
        h.insert("openQuarantine".to_string(), json!(open_quarantine));
        h.insert("outboxDeadLetterTotal".to_string(), json!(dlq_total));
        h.insert("outboxDeadLetterScope".to_string(), json!("global"));
        out.push(Value::Object(h));
    }
    Ok(json!({ "health": out }))
}

// ---------------------------------------------------------------------------
// Generic REST / OpenAPI adapter (S-09 escape hatch; roadmap Step 7)
// ---------------------------------------------------------------------------

fn generic_def_row_to_json(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let parse = |i: usize| -> Value {
        let s: String = row.get(i).unwrap_or_default();
        serde_json::from_str(&s).unwrap_or(Value::Null)
    };
    Ok(json!({
        "id": row.get::<_, String>(0)?,
        "instanceId": row.get::<_, String>(1)?,
        "version": row.get::<_, i64>(2)?,
        "status": row.get::<_, String>(3)?,
        "openapiHash": row.get::<_, String>(4)?,
        "openapiVersion": row.get::<_, String>(5)?,
        "selectedEndpoints": parse(7),
        "allowlist": parse(8),
        "allowWrite": row.get::<_, i64>(9)? != 0,
        "allowDelete": row.get::<_, i64>(10)? != 0,
        "pagination": parse(11),
        "rateLimit": parse(12),
        "createdBy": row.get::<_, String>(13)?,
        "createdAt": row.get::<_, String>(14)?,
        "testedAt": row.get::<_, Option<String>>(15)?,
        "testedBy": row.get::<_, Option<String>>(16)?,
        "supersededAt": row.get::<_, Option<String>>(17)?,
    }))
}

const GENERIC_SQL: &str = "SELECT id, instance_id, version, status, openapi_hash, openapi_version, document_json, selected_endpoints_json, allowlist_json, allow_write, allow_delete, pagination_json, rate_limit_json, created_by, created_at, tested_at, tested_by, superseded_at FROM integration_generic_definitions";

fn active_generic_definition(
    conn: &Connection,
    instance_id: &str,
) -> Result<Option<Value>, ApiError> {
    conn.query_row(
        &format!("{GENERIC_SQL} WHERE instance_id = ?1 AND status IN ('active', 'tested') ORDER BY version DESC LIMIT 1"),
        params![instance_id],
        generic_def_row_to_json,
    ).optional().map_err(ApiError::from)
}

fn generic_definition_by_id(conn: &Connection, id: &str) -> Result<Value, ApiError> {
    conn.query_row(
        &format!("{GENERIC_SQL} WHERE id = ?1"),
        params![id],
        generic_def_row_to_json,
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Unknown connector definition '{id}'")))
}

/// The list operation for an aggregate: the selected endpoint whose
/// capability is `<aggregate>.read` (incidents.read first).
fn list_operation(def: &Value) -> Option<Value> {
    let endpoints = def.get("selectedEndpoints").and_then(|v| v.as_array())?;
    endpoints
        .iter()
        .find(|e| e.get("capability").and_then(|v| v.as_str()) == Some("incidents.read"))
        .cloned()
        .or_else(|| {
            endpoints
                .iter()
                .find(|e| {
                    e.get("capability")
                        .and_then(|v| v.as_str())
                        .map(|c| c.ends_with(".read"))
                        .unwrap_or(false)
                })
                .cloned()
        })
}

fn count_json_nodes(v: &Value, depth: usize) -> Result<usize, AdapterError> {
    if depth > MAX_OPENAPI_DEPTH {
        return Err(AdapterError::Validation(format!(
            "OpenAPI document exceeds the nesting depth bound ({MAX_OPENAPI_DEPTH})"
        )));
    }
    Ok(match v {
        Value::Object(map) => {
            let mut n = 1usize;
            for value in map.values() {
                n += count_json_nodes(value, depth + 1)?;
                if n > MAX_OPENAPI_NODES {
                    return Err(AdapterError::Validation(format!(
                        "OpenAPI document exceeds the node bound ({MAX_OPENAPI_NODES})"
                    )));
                }
            }
            n
        }
        Value::Array(items) => {
            let mut n = 1usize;
            for value in items {
                n += count_json_nodes(value, depth + 1)?;
                if n > MAX_OPENAPI_NODES {
                    return Err(AdapterError::Validation(format!(
                        "OpenAPI document exceeds the node bound ({MAX_OPENAPI_NODES})"
                    )));
                }
            }
            n
        }
        _ => 1,
    })
}

fn find_remote_refs(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if k == "$ref" {
                    if let Some(s) = val.as_str() {
                        if s.starts_with("http://")
                            || s.starts_with("https://")
                            || s.starts_with("file:")
                        {
                            out.push(s.to_string());
                        }
                    }
                }
                find_remote_refs(val, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                find_remote_refs(item, out);
            }
        }
        _ => {}
    }
}

/// Validate a pasted OpenAPI document (generic adapter doc §2).
/// OpenAPI 3.x only (2.0/Swagger refused); size/depth/node bounds;
/// no remote `$ref` fetching; nothing in the document is executed.
fn validate_openapi_document(document_str: &str) -> Result<Value, AdapterError> {
    if document_str.len() > MAX_OPENAPI_BYTES {
        return Err(AdapterError::Validation(format!(
            "OpenAPI document is {} bytes, over the 5 MiB cap",
            document_str.len()
        )));
    }
    let doc: Value = serde_json::from_str(document_str).map_err(|e| {
        AdapterError::Validation(format!("OpenAPI document is not valid JSON: {e}"))
    })?;
    count_json_nodes(&doc, 0)?;
    let version = doc.get("openapi").and_then(|v| v.as_str()).ok_or_else(|| {
        AdapterError::Validation("OpenAPI document has no 'openapi' version field".to_string())
    })?;
    if version.starts_with("2.") || doc.get("swagger").is_some() {
        return Err(AdapterError::Validation(
            "OpenAPI 2.0 / Swagger documents are refused in Step 7 (3.x only)".to_string(),
        ));
    }
    if !version.starts_with("3.") {
        return Err(AdapterError::Validation(format!(
            "Unsupported OpenAPI version '{version}' (3.x only in Step 7)"
        )));
    }
    let mut remote = Vec::new();
    find_remote_refs(&doc, &mut remote);
    if !remote.is_empty() {
        return Err(AdapterError::Validation(format!(
            "Remote $ref values are refused (SSRF/exfiltration vector): {}",
            remote.join(", ")
        )));
    }
    let paths = doc
        .get("paths")
        .and_then(|v| v.as_object())
        .ok_or_else(|| {
            AdapterError::Validation("OpenAPI document has no 'paths' object".to_string())
        })?;
    if paths.is_empty() {
        return Err(AdapterError::Validation(
            "OpenAPI document declares no paths".to_string(),
        ));
    }
    Ok(doc)
}

/// Extract the declared operations (method + path + operationId) from
/// a validated OpenAPI document.
fn openapi_operations(doc: &Value) -> Vec<Value> {
    let mut ops = Vec::new();
    if let Some(paths) = doc.get("paths").and_then(|v| v.as_object()) {
        for (path, item) in paths {
            if let Some(methods) = item.as_object() {
                for (method, op) in methods {
                    if !["get", "post", "put", "patch", "delete", "head"].contains(&method.as_str())
                    {
                        continue;
                    }
                    if let Some(op_obj) = op.as_object() {
                        ops.push(json!({
                            "method": method.to_uppercase(),
                            "path": path,
                            "operationId": op_obj.get("operationId").and_then(|v| v.as_str()).unwrap_or(""),
                        }));
                    }
                }
            }
        }
    }
    ops
}

/// Extract the server hosts from an OpenAPI document (the allowlist
/// source). Wildcards are refused. `https:` hosts are recorded in the
/// allowlist as hosts — the *call* refuses them later with a typed
/// `unsupported` error until a TLS client crate is approved
/// (OPEN-7-1); recording the host is not a call.
fn openapi_allowlist(doc: &Value) -> Result<Vec<String>, AdapterError> {
    let mut hosts = Vec::new();
    if let Some(servers) = doc.get("servers").and_then(|v| v.as_array()) {
        for server in servers {
            if let Some(url) = server.get("url").and_then(|v| v.as_str()) {
                if url.contains('*') {
                    return Err(AdapterError::Validation(
                        "Wildcards are not allowed in the host allowlist".to_string(),
                    ));
                }
                let after_scheme = url
                    .strip_prefix("https://")
                    .or_else(|| url.strip_prefix("http://"));
                if let Some(rest) = after_scheme {
                    let host = rest.split(['/', ':', '?']).next().unwrap_or("").to_string();
                    if !host.is_empty() && !hosts.contains(&host) {
                        hosts.push(host);
                    }
                }
                // Relative server URLs ("/v1") add no host.
            }
        }
    }
    Ok(hosts)
}

/// `integration.generic.importOpenApi` — paste a document (file upload
/// / text paste is the preferred path; URL fetch is refused in Step 7
/// — fetching a document from a URL is itself a network call to a
/// user-named host and needs its own opt-in, OPEN-7-5). The import
/// result is a versioned connector definition, status `draft`.
/// Endpoint selection defaults to none: there is no "import all
/// endpoints" button.
pub fn generic_import_openapi(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "integration.generic.importOpenApi",
        Some(PERM_INTEGRATION_ADMIN),
    )?;
    let instance_id = itsm::p_str(params, "instanceId")?.to_string();
    let inst = get_live_instance(&engine.conn, &instance_id)?;
    if inst.get("adapterKey").and_then(|v| v.as_str()) != Some("generic-rest") {
        return Err(ApiError::validation(
            "OpenAPI import applies only to generic-rest instances".to_string(),
        ));
    }
    if params.get("url").is_some() {
        return Err(ApiError::unsupported(
            "Fetching an OpenAPI document from a URL is not implemented in Step 7 (paste the document instead; URL fetch needs its own opt-in — OPEN-7-5)".to_string(),
        ));
    }
    let document_str = itsm::p_str(params, "document")?.to_string();
    let doc = validate_openapi_document(&document_str).map_err(|e| e.to_api_error())?;
    let openapi_version = doc
        .get("openapi")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let operations = openapi_operations(&doc);
    // Selected endpoints: explicit, per operation, default none.
    let selected_raw = params
        .get("selectedEndpoints")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut selected: Vec<Value> = Vec::new();
    for sel in &selected_raw {
        let method = sel
            .get("method")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_uppercase();
        let path = sel.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let capability = sel.get("capability").and_then(|v| v.as_str()).unwrap_or("");
        if method.is_empty() || path.is_empty() || capability.is_empty() {
            return Err(ApiError::validation(
                "Each selected endpoint needs method, path, and capability".to_string(),
            ));
        }
        if !operations.iter().any(|o| {
            o.get("method").and_then(|v| v.as_str()) == Some(method.as_str())
                && o.get("path").and_then(|v| v.as_str()) == Some(path)
        }) {
            return Err(ApiError::validation(format!(
                "Selected endpoint {method} {path} is not declared in the OpenAPI document"
            )));
        }
        if !CAPABILITIES.contains(&capability) {
            return Err(ApiError::validation(format!(
                "Unknown capability '{capability}' for selected endpoint {method} {path}"
            )));
        }
        if method != "GET"
            && !params
                .get("allowWrite")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        {
            return Err(ApiError::validation(format!(
                "Selected endpoint {method} {path} is mutating but allowWrite is off; a connector without allowWrite cannot send a mutating request"
            )));
        }
        selected.push(json!({
            "method": method,
            "path": path,
            "operationId": sel.get("operationId").and_then(|v| v.as_str()).unwrap_or(""),
            "capability": capability,
        }));
    }
    let allowlist = openapi_allowlist(&doc).map_err(|e| e.to_api_error())?;
    if allowlist.is_empty() {
        return Err(ApiError::validation(
            "The OpenAPI document declares no servers with a host: the connector definition needs an explicit host allowlist".to_string(),
        ));
    }
    let allow_write = itsm::p_bool(params, "allowWrite", false);
    let allow_delete = itsm::p_bool(params, "allowDelete", false);
    if allow_delete && !allow_write {
        return Err(ApiError::validation(
            "allowDelete requires allowWrite".to_string(),
        ));
    }
    let next_version: i64 = engine.conn.query_row(
        "SELECT COALESCE(MAX(version), 0) + 1 FROM integration_generic_definitions WHERE instance_id = ?1",
        params![instance_id],
        |r| r.get(0),
    ).map_err(ApiError::from)?;
    let id = format!("gendef_{}", crypto::new_uuid());
    let now = now_str();
    let hash = crypto::sha256_hex(&document_str);
    let pagination = params
        .get("pagination")
        .cloned()
        .unwrap_or(json!({"type": "next-link", "maxPages": 100}));
    let rate_limit = params
        .get("rateLimit")
        .cloned()
        .unwrap_or(json!({"requestsPerMinute": 60}));
    engine.conn.execute(
        "INSERT INTO integration_generic_definitions(id, instance_id, version, status, openapi_hash, openapi_version, document_json, selected_endpoints_json, allowlist_json, allow_write, allow_delete, pagination_json, rate_limit_json, created_by, created_at) VALUES (?1, ?2, ?3, 'draft', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![id, instance_id, next_version, hash, openapi_version, document_str, serde_json::to_string(&selected).unwrap(), serde_json::to_string(&allowlist).unwrap(), allow_write as i64, allow_delete as i64, pagination.to_string(), rate_limit.to_string(), ctx.username, now],
    ).map_err(ApiError::from)?;
    audit_integration(engine, &ctx, "integration.generic.importOpenApi", &id, "success", &format!("instance {instance_id} version {next_version} openapi {openapi_version} endpoints selected: {}", selected.len()));
    let mut def = generic_definition_by_id(&engine.conn, &id)?;
    def["availableOperations"] = json!(operations);
    Ok(def)
}

/// `integration.generic.listDefinitions`
pub fn generic_list_definitions(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.generic.listDefinitions")?;
    let instance_id = itsm::p_str(params, "instanceId")?;
    let mut stmt = engine
        .conn
        .prepare(&format!(
            "{GENERIC_SQL} WHERE instance_id = ?1 ORDER BY version DESC"
        ))
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![instance_id], generic_def_row_to_json)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({ "definitions": out }))
}

/// `integration.generic.getDefinition` — the document itself is
/// returned (it is data, rendered escaped in the UI, never executed).
pub fn generic_get_definition(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.generic.getDefinition")?;
    let id = itsm::p_str(params, "definitionId")?;
    let mut def = generic_definition_by_id(&engine.conn, id)?;
    let document: String = engine
        .conn
        .query_row(
            "SELECT document_json FROM integration_generic_definitions WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    def["document"] = serde_json::from_str::<Value>(&document).unwrap_or(Value::Null);
    Ok(def)
}

/// `integration.generic.testConnection` — a read-only probe against a
/// user-chosen selected endpoint. A definition that has never passed
/// a connection test cannot sync; passing promotes `draft` -> `tested`.
pub fn generic_test_connection(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "integration.generic.testConnection",
        Some(PERM_INTEGRATION_ADMIN),
    )?;
    let definition_id = itsm::p_str(params, "definitionId")?.to_string();
    let operation_id = itsm::p_str(params, "operationId")?.to_string();
    let def = generic_definition_by_id(&engine.conn, &definition_id)?;
    let instance_id = def
        .get("instanceId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let inst = get_live_instance(&engine.conn, &instance_id)?;
    let endpoint = def
        .get("selectedEndpoints")
        .and_then(|v| v.as_array())
        .and_then(|eps| {
            eps.iter().find(|e| {
                e.get("operationId").and_then(|v| v.as_str()) == Some(operation_id.as_str())
            })
        })
        .cloned()
        .ok_or_else(|| ApiError::validation(format!(
            "Operation '{operation_id}' is not a selected endpoint of this definition; only selected endpoints are callable"
        )))?;
    let method = endpoint
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("GET");
    if method != "GET" {
        return Err(ApiError::validation(
            "Connection tests are read-only: only GET endpoints may be probed".to_string(),
        ));
    }
    let base_url = inst
        .get("baseUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let path = endpoint.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let url = format!("{}{}", base_url.trim_end_matches('/'), path);
    // Allowlist check: the call must stay on an allowlisted host.
    let host = parse_http_url(&url).map_err(|e| e.to_api_error())?.host;
    let allowlist: Vec<String> = def
        .get("allowlist")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if !allowlist.iter().any(|h| h == &host) {
        return Err(ApiError::validation(format!(
            "Host '{host}' is not in the connector definition's allowlist; refusing the call"
        )));
    }
    let allow_plaintext = inst
        .get("allowPlaintextLoopback")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let (auth_name, auth_value) = auth_header(engine, &inst)?;
    let started = Instant::now();
    let result = http_request(
        "GET",
        &url,
        &[(auth_name, auth_value)],
        None,
        allow_plaintext,
    );
    let latency_ms = started.elapsed().as_millis();
    let (outcome, error): (String, Option<AdapterError>) = match &result {
        Ok(resp) if (200..300).contains(&resp.status) => ("success".to_string(), None),
        Ok(resp) => (
            "failed".to_string(),
            Some(http_status_error(resp.status, &body_excerpt(resp))),
        ),
        Err(e) => ("failed".to_string(), Some(e.clone())),
    };
    let now = now_str();
    let report = connection_test_report(
        result.is_ok(),
        !matches!(&error, Some(AdapterError::Auth(_))),
        true,
        None,
        latency_ms,
        error.as_ref(),
    );
    if outcome == "success" {
        // A successful generic test is a tenant verification of the
        // instance itself (S-02 trust criteria): record it on the
        // instance row and emit the connection-tested event, exactly
        // as integration.instance.testConnection does.
        let test_id = format!("test_{}", crypto::new_uuid());
        itsm::in_tx(engine, |engine| {
            engine.conn.execute(
                "INSERT INTO integration_connection_tests(id, instance_id, tested_at, tested_by, outcome, checks_json, error_code, error_message, latency_ms) VALUES (?1, ?2, ?3, ?4, 'success', ?5, NULL, NULL, ?6)",
                params![test_id, instance_id, now, ctx.username, report.to_string(), latency_ms as i64],
            ).map_err(ApiError::from)?;
            engine.conn.execute(
                "UPDATE integration_instances SET last_tested_at = ?1, last_test_result_json = ?2, health_state = 'healthy', updated_at = ?1 WHERE id = ?3",
                params![now, report.to_string(), instance_id],
            ).map_err(ApiError::from)?;
            emit_integration(
                engine,
                "itsm.integration.connection_tested",
                "integration_instance",
                &instance_id,
                &ctx,
                json!({"instanceId": instance_id, "outcome": "success", "reachable": true, "authOk": true, "versionOk": true, "versionReported": Value::Null, "latencyMs": latency_ms as i64}),
            )?;
            Ok(())
        })?;
        let status = def.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if status == "draft" {
            engine.conn.execute(
                "UPDATE integration_generic_definitions SET status = 'tested', tested_at = ?1, tested_by = ?2 WHERE id = ?3",
                params![now, ctx.username, definition_id],
            ).map_err(ApiError::from)?;
        }
        // Activating the definition: supersede the old active one.
        if itsm::p_bool(params, "activate", false) {
            itsm::in_tx(engine, |engine| {
                engine.conn.execute(
                    "UPDATE integration_generic_definitions SET status = 'superseded', superseded_at = ?1 WHERE instance_id = ?2 AND status = 'active'",
                    params![now, instance_id],
                ).map_err(ApiError::from)?;
                engine.conn.execute(
                    "UPDATE integration_generic_definitions SET status = 'active' WHERE id = ?1",
                    params![definition_id],
                ).map_err(ApiError::from)?;
                Ok(())
            })?;
        }
    }
    audit_integration(
        engine,
        &ctx,
        "integration.generic.testConnection",
        &definition_id,
        &outcome,
        &format!("operation {operation_id}"),
    );
    let mut out = report;
    out["definitionId"] = json!(definition_id);
    out["operationId"] = json!(operation_id);
    out["status"] = json!(generic_definition_by_id(&engine.conn, &definition_id)?.get("status"));
    Ok(out)
}

/// `integration.generic.dryRun` — show the exact request that *would*
/// be sent and the exact canonical record the response *would*
/// produce, without sending anything or writing anything. Dry-run is
/// mandatory before enabling outbound writes for a new connector
/// definition version (and outbound writes do not exist in Step 7).
pub fn generic_dry_run(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_integration_read(engine, params, "integration.generic.dryRun")?;
    let definition_id = itsm::p_str(params, "definitionId")?;
    let operation_id = itsm::p_str(params, "operationId")?;
    let def = generic_definition_by_id(&engine.conn, definition_id)?;
    let instance_id = def
        .get("instanceId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let inst = get_live_instance(&engine.conn, &instance_id)?;
    let endpoint = def
        .get("selectedEndpoints")
        .and_then(|v| v.as_array())
        .and_then(|eps| {
            eps.iter()
                .find(|e| e.get("operationId").and_then(|v| v.as_str()) == Some(operation_id))
        })
        .cloned()
        .ok_or_else(|| {
            ApiError::validation(format!(
                "Operation '{operation_id}' is not a selected endpoint of this definition"
            ))
        })?;
    let sample = params.get("sampleResponse").cloned().unwrap_or(Value::Null);
    let base_url = inst
        .get("baseUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let path = endpoint.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let method = endpoint
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("GET");
    // The request preview never includes the credential value: the
    // header is shown redacted.
    let request = json!({
        "method": method,
        "url": format!("{}{}", base_url.trim_end_matches('/'), path),
        "headers": [{"name": "Authorization", "value": "<redacted>"}],
        "body": null,
    });
    // The canonical record the response would produce, via the active
    // mapping for the endpoint's capability aggregate.
    let capability = endpoint
        .get("capability")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let aggregate = capability.split('.').next().unwrap_or("incident");
    let aggregate = match aggregate {
        "incidents" => "incident",
        "changes" => "change",
        "problems" => "problem",
        "requests" => "request",
        "cmdb" => "ci",
        _ => "incident",
    };
    let would_produce = match active_mapping(&engine.conn, &instance_id, aggregate)? {
        Some(mapping) => {
            let def_json = mapping.get("definition").cloned().unwrap_or(Value::Null);
            let norm = normalize_record(&def_json, aggregate, &sample);
            let reverse = reverse_transform(&def_json, &norm.canonical, &norm.extensions, &sample);
            json!({
                "aggregate": aggregate,
                "mappingVersion": mapping.get("version"),
                "canonical": norm.canonical,
                "extensions": norm.extensions,
                "unmappedFields": norm.unmapped_fields,
                "flags": norm.flags,
                "outcome": norm.outcome,
                "reversePreview": reverse,
            })
        }
        None => json!({
            "aggregate": aggregate,
            "error": format!("No active mapping for aggregate '{aggregate}' on this instance; the response would not produce a canonical record"),
        }),
    };
    Ok(json!({
        "definitionId": definition_id,
        "operationId": operation_id,
        "request": request,
        "wouldProduce": would_produce,
        "note": "Dry-run only: nothing was sent and nothing was written. Outbound writes do not exist in Step 7.",
    }))
}
