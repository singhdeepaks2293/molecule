//! #34 T1: API token core (plan v2 §6). One token system for Git
//! smart-HTTP (T2) and the public REST API (T3+); T1 ships issuance,
//! hashing, verification, revocation, expiry, quarantine, policy,
//! rate-limit substrate and GUI management — **no transport is
//! enabled** (git HTTP flag stays off, no `/api/v1` listener yet).
//!
//! Invariants: deny-by-default Rust allowlist (23 scopes, read/run +
//! `git:write`/`sot:write` write exceptions; `sot:admin` never); secret shown once, stored as
//! SHA-256(salt:secret) with per-token salt, constant-time compare;
//! scopes intersected with the owner's *live* permissions at mint
//! and at every verify; expiry mandatory (default 90 d, max 365 d);
//! revocation immediate; audit carries token id + prefix only, never
//! secret/hash/salt. Token auth is refused on session surfaces by
//! construction (a `mol_…` value never matches a session hash), and
//! token management requires a session — a token can never mint,
//! manage or widen tokens, including itself.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::crypto;
use crate::engine::{now_str, Engine};
use crate::error::{ApiError, ErrorCode};

pub const PERM_API_ADMIN: &str = "api:admin";

/// Plan v2 §6.3 normative table: exactly 23 grantable scopes.
/// Anything not listed is denied, including permissions added to
/// `ALL_PERMISSIONS` later and read-suffix scopes such as
/// `audit:read` / `secret:reference:read`. Adding a scope requires
/// a reviewed plan version + this const + docs in one commit.
pub const TOKEN_GRANTABLE_PERMISSIONS: &[&str] = &[
    "aaa.intent:read",
    "device:backup:read",
    "itsm.incident:read",
    "itsm.change:read",
    "itsm.problem:read",
    "itsm.request:read",
    "itsm.cmdb:read",
    "itsm.catalog:read",
    "itsm.sla:read",
    "itsm.knowledge:read",
    "itsm.approval:read",
    "events:read",
    "workflow:read",
    "relay:read",
    "checks:read",
    "qapp:read",
    "qapp:run",
    "assurance:read",
    "assurance:run",
    "git:read",
    "git:write",
    // #83 T1 SoT (V2 token scopes): read + write; sot:admin is
    // NEVER grantable (custom-field defs / field authority stay
    // session-Admin only).
    "sot:read",
    "sot:write",
    // #83 T2 spine: read+write; spine:approve/admin NEVER grantable.
    "spine:read",
    "spine:write",
    // #83 T3 adapters: read ONLY grantable (write can trigger
    // outbound requests/sync; adapter:write/admin session-only).
    "adapter:read",
    // #83 T4 config: read ONLY grantable (render/drift/propose
    // are session-only writes; config:write/admin never grantable).
    "config:read",
    "push:read",
    "automation:read",
    // #83 T7 writeback: read ONLY grantable.
    "writeback:read",
    // #83 T8 discovery: read ONLY grantable (run probes network).
    "discovery:read",
    // #83 T9 queen: read ONLY grantable (publish/claim session-only).
    "queen:read",
    // #86 transports: read ONLY grantable (settings/kill-switch session-Admin only).
    "transport:read",
];

pub const DEFAULT_EXPIRY_DAYS: i64 = 90;
pub const HARD_MAX_EXPIRY_DAYS: i64 = 365;
pub const HARD_MAX_TOKENS_PER_USER: i64 = 20;
pub const MAX_NAME_CHARS: usize = 80;
pub const MAX_REPO_ALLOWLIST: usize = 100;
pub const RATE_READ_PER_MIN: i64 = 600;
pub const RATE_RUN_PER_MIN: i64 = 120;
pub const RATE_GIT_PER_MIN: i64 = 60;
/// Durable auth-failure lockout (T2 enable gate): this many
/// failures for one (source, prefix) inside the window locks
/// further verifies for that pair until `locked_until_at`.
/// Persisted in `api_auth_failures` (v39) — restart does not
/// reset it. A success clears the row. Failures while locked do
/// not extend the lock (no attacker-driven lock extension).
pub const AUTH_FAILURE_LIMIT: i64 = 20;
pub const AUTH_FAILURE_WINDOW_SECS: i64 = 15 * 60;
pub const AUTH_LOCKOUT_SECS: i64 = 15 * 60;

fn s(p: &Value, k: &str) -> Option<String> {
    p.get(k).and_then(|v| v.as_str()).map(|x| x.to_string())
}
fn arr_str(p: &Value, k: &str) -> Option<Vec<String>> {
    p.get(k).and_then(|v| v.as_array()).map(|a| {
        a.iter()
            .filter_map(|v| v.as_str().map(|x| x.to_string()))
            .collect()
    })
}
fn parse_time(v: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(v)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}
fn fmt(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}
fn invalid() -> ApiError {
    // Indistinguishable for unknown/revoked/expired/quarantined/
    // bad-secret/owner-disabled (plan §6.2): no oracle.
    ApiError::new(ErrorCode::InvalidCredentials, "invalid token")
}

// ---------------------------------------------------------------------------
// Rate-limit substrate (§6.5): in-memory fixed-window buckets
// for successful-token throughput (restart resets buckets,
// documented). Auth-failure lockout is separate and durable
// (api_auth_failures, v39) — see record_auth_failure.
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct RateLimiter {
    buckets: HashMap<String, (i64, u32)>, // key -> (window start unix, count)
}

impl RateLimiter {
    /// Ok(remaining) or Err(retry_after_seconds).
    pub fn check(&mut self, key: &str, limit: u32, now_unix: i64) -> Result<u32, i64> {
        let window = now_unix - now_unix.rem_euclid(60);
        let entry = self.buckets.entry(key.to_string()).or_insert((window, 0));
        if entry.0 != window {
            *entry = (window, 0);
        }
        if entry.1 >= limit {
            return Err(window + 60 - now_unix);
        }
        entry.1 += 1;
        Ok(limit - entry.1)
    }
}

fn limiter() -> &'static Mutex<RateLimiter> {
    static L: OnceLock<Mutex<RateLimiter>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(RateLimiter::default()))
}

fn rate_check(key: &str, limit: i64) -> Result<(), ApiError> {
    let now_unix = Utc::now().timestamp();
    let mut l = limiter().lock().unwrap_or_else(|p| p.into_inner());
    match l.check(key, limit.max(1) as u32, now_unix) {
        Ok(_) => Ok(()),
        Err(retry) => Err(ApiError::new(
            ErrorCode::RateLimited,
            format!("rate limit exceeded; retry after {retry}s"),
        )),
    }
}

// ---------------------------------------------------------------------------
// Durable auth-failure lockout (v39)
// ---------------------------------------------------------------------------

/// True when (source, prefix) is currently locked out. Read-only;
/// a missing table/row is "not locked" (pre-v39 DBs in tests).
fn auth_locked(e: &Engine, source: &str, prefix: &str, now: DateTime<Utc>) -> bool {
    e.conn
        .query_row(
            "SELECT locked_until_at FROM api_auth_failures WHERE source=?1 AND prefix=?2",
            params![source, prefix],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .ok()
        .flatten()
        .flatten()
        .and_then(|v| parse_time(&v))
        .map(|until| until > now)
        .unwrap_or(false)
}

/// Record one verify failure durably; returns true when this
/// failure engaged (or the pair was already under) a lock.
/// Windowed count: failures older than the window restart the
/// count at 1. While locked, failures are not counted and the
/// lock is never extended.
fn record_auth_failure(e: &Engine, source: &str, prefix: &str, now: DateTime<Utc>) -> bool {
    if e.is_gated() {
        return auth_locked(e, source, prefix, now);
    }
    let row = e
        .conn
        .query_row(
            "SELECT fail_count,window_start_at,locked_until_at FROM api_auth_failures WHERE source=?1 AND prefix=?2",
            params![source, prefix],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()
        .ok()
        .flatten();
    let (count, window_start, locked_until) = match row {
        Some((c, w, l)) => {
            let locked = l.as_deref().and_then(parse_time).filter(|u| *u > now);
            if locked.is_some() {
                return true; // already locked; never extend
            }
            let w = parse_time(&w).unwrap_or(now);
            if (now - w).num_seconds() >= AUTH_FAILURE_WINDOW_SECS {
                (1, now, None)
            } else {
                (c + 1, w, None)
            }
        }
        None => (1, now, None),
    };
    let locked_until = if count >= AUTH_FAILURE_LIMIT {
        Some(fmt(now + Duration::seconds(AUTH_LOCKOUT_SECS)))
    } else {
        locked_until
    };
    let engaged = locked_until.is_some();
    let _ = e.conn.execute(
        "INSERT INTO api_auth_failures(source,prefix,fail_count,window_start_at,locked_until_at,last_failure_at) VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(source,prefix) DO UPDATE SET fail_count=?3,window_start_at=?4,locked_until_at=?5,last_failure_at=?6",
        params![source, prefix, count, fmt(window_start), locked_until, fmt(now)],
    );
    engaged
}

fn clear_auth_failures(e: &Engine, source: &str, prefix: &str) {
    if !e.is_gated() {
        let _ = e.conn.execute(
            "DELETE FROM api_auth_failures WHERE source=?1 AND prefix=?2",
            params![source, prefix],
        );
    }
}

// ---------------------------------------------------------------------------
// Policy + posture
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Policy {
    max_expiry_days: i64,
    max_tokens_per_user: i64,
    rate_read: i64,
    rate_run: i64,
    rate_git: i64,
}

fn policy(e: &Engine) -> Result<Policy, ApiError> {
    let row = e
        .conn
        .query_row(
            "SELECT max_expiry_days,max_tokens_per_user,rate_read_per_min,rate_run_per_min,rate_git_per_min FROM api_token_policy WHERE id=1",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    Ok(match row {
        Some((a, b, c, d, f)) => Policy {
            max_expiry_days: a.min(HARD_MAX_EXPIRY_DAYS),
            max_tokens_per_user: b.min(HARD_MAX_TOKENS_PER_USER),
            rate_read: c.min(RATE_READ_PER_MIN),
            rate_run: d.min(RATE_RUN_PER_MIN),
            rate_git: f.min(RATE_GIT_PER_MIN),
        },
        None => Policy {
            max_expiry_days: HARD_MAX_EXPIRY_DAYS,
            max_tokens_per_user: HARD_MAX_TOKENS_PER_USER,
            rate_read: RATE_READ_PER_MIN,
            rate_run: RATE_RUN_PER_MIN,
            rate_git: RATE_GIT_PER_MIN,
        },
    })
}

pub struct PostureRow {
    pub enabled: bool,
    pub ack_expires_at: Option<String>,
    pub ack_cidr: Option<String>,
    pub ack_by: Option<String>,
}

pub fn posture_row(e: &Engine, surface: &str) -> PostureRow {
    e.conn
        .query_row(
            "SELECT enabled,ack_expires_at,ack_cidr,ack_by FROM api_posture WHERE surface=?1",
            params![surface],
            |r| {
                Ok(PostureRow {
                    enabled: r.get::<_, i64>(0)? != 0,
                    ack_expires_at: r.get(1)?,
                    ack_cidr: r.get(2)?,
                    ack_by: r.get(3)?,
                })
            },
        )
        .unwrap_or(PostureRow {
            enabled: false,
            ack_expires_at: None,
            ack_cidr: None,
            ack_by: None,
        })
}

fn posture(e: &Engine) -> Value {
    let one = |surface: &str| {
        let r = posture_row(e, surface);
        json!({
            "enabled": r.enabled,
            "plaintextAckExpiresAt": r.ack_expires_at,
            "ackExpiresAt": r.ack_expires_at,
            "ackCidr": r.ack_cidr,
            "ackBy": r.ack_by,
        })
    };
    json!({"api": one("api"), "git": one("git")})
}

/// CIDR match for the plaintext-ack source scope (plan v2 §5.3).
/// IPv4 and IPv6; a bare IP is treated as a host route. Invalid
/// input never matches (fail closed).
pub fn ip_in_cidr(ip: &str, cidr: &str) -> bool {
    use std::net::IpAddr;
    let ip: IpAddr = match ip.trim().trim_start_matches("::ffff:").parse() {
        Ok(v) => v,
        Err(_) => return false,
    };
    let (net_s, prefix) = match cidr.trim().split_once('/') {
        Some((n, p)) => match p.parse::<u32>() {
            Ok(v) => (n, Some(v)),
            Err(_) => return false,
        },
        None => (cidr.trim(), None),
    };
    let net: IpAddr = match net_s.trim_start_matches("::ffff:").parse() {
        Ok(v) => v,
        Err(_) => return false,
    };
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let bits = prefix.unwrap_or(32);
            if bits > 32 {
                return false;
            }
            if bits == 0 {
                return true;
            }
            let mask = u32::MAX << (32 - bits);
            (u32::from(a) & mask) == (u32::from(b) & mask)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let bits = prefix.unwrap_or(128);
            if bits > 128 {
                return false;
            }
            if bits == 0 {
                return true;
            }
            let mask = u128::MAX << (128 - bits);
            (u128::from(a) & mask) == (u128::from(b) & mask)
        }
        _ => false,
    }
}

pub fn valid_cidr(cidr: &str) -> bool {
    // A CIDR is valid iff its network address is inside itself.
    let net = cidr.trim().split('/').next().unwrap_or("");
    !net.is_empty() && ip_in_cidr(net, cidr)
}

pub fn is_loopback_ip(ip: &str) -> bool {
    use std::net::IpAddr;
    ip.trim()
        .trim_start_matches("::ffff:")
        .parse::<IpAddr>()
        .map(|a| a.is_loopback())
        .unwrap_or(false)
}

fn policy_json(p: &Policy) -> Value {
    json!({
        "maxExpiryDays": p.max_expiry_days,
        "defaultExpiryDays": DEFAULT_EXPIRY_DAYS.min(p.max_expiry_days),
        "maxTokensPerUser": p.max_tokens_per_user,
        "rateReadPerMin": p.rate_read,
        "rateRunPerMin": p.rate_run,
        "rateGitPerMin": p.rate_git,
    })
}

// ---------------------------------------------------------------------------
// Token rows
// ---------------------------------------------------------------------------

struct TokenRow {
    id: String,
    prefix: String,
    secret_hash: Option<String>,
    salt: Option<String>,
    owner: String,
    name: String,
    scopes: Vec<String>,
    repo_allowlist: Vec<String>,
    status: String,
    created_by: String,
    created_at: String,
    expires_at: String,
    last_used_at: Option<String>,
    revoked_at: Option<String>,
    instance_id: Option<String>,
}

fn row_from(r: &rusqlite::Row) -> rusqlite::Result<TokenRow> {
    let scopes_json: String = r.get(6)?;
    let repos_json: String = r.get(7)?;
    Ok(TokenRow {
        id: r.get(0)?,
        prefix: r.get(1)?,
        secret_hash: r.get(2)?,
        salt: r.get(3)?,
        owner: r.get(4)?,
        name: r.get(5)?,
        scopes: serde_json::from_str(&scopes_json).unwrap_or_default(),
        repo_allowlist: serde_json::from_str(&repos_json).unwrap_or_default(),
        status: r.get(8)?,
        created_by: r.get(9)?,
        created_at: r.get(10)?,
        expires_at: r.get(11)?,
        last_used_at: r.get(12)?,
        revoked_at: r.get(13)?,
        instance_id: r.get(14)?,
    })
}

const COLS: &str = "id,prefix,secret_hash,salt,owner_username,name,scopes_json,repo_allowlist_json,status,created_by,created_at,expires_at,last_used_at,revoked_at,instance_id";

fn effective_status(t: &TokenRow, now: DateTime<Utc>) -> &'static str {
    if t.status == "revoked" {
        "revoked"
    } else if t.status == "quarantined" {
        "quarantined"
    } else if parse_time(&t.expires_at).map(|x| now >= x).unwrap_or(true) {
        "expired"
    } else {
        "active"
    }
}

fn token_json(t: &TokenRow, now: DateTime<Utc>) -> Value {
    let status = effective_status(t, now);
    let expires = parse_time(&t.expires_at);
    let days_left = expires.map(|x| (x - now).num_days());
    let stale = match &t.last_used_at {
        None => parse_time(&t.created_at)
            .map(|c| (now - c).num_days() > 90)
            .unwrap_or(false),
        Some(u) => parse_time(u)
            .map(|x| (now - x).num_days() > 90)
            .unwrap_or(false),
    };
    json!({
        "id": t.id,
        "prefix": t.prefix,
        "name": t.name,
        "ownerUsername": t.owner,
        "scopes": t.scopes,
        "repoAllowlist": t.repo_allowlist,
        "status": status,
        "createdBy": t.created_by,
        "createdAt": t.created_at,
        "expiresAt": t.expires_at,
        "lastUsedAt": t.last_used_at,
        "revokedAt": t.revoked_at,
        "neverUsed": t.last_used_at.is_none(),
        "stale": stale,
        "expiringSoon": status == "active" && days_left.map(|d| d <= 14).unwrap_or(false),
        "daysToExpiry": days_left,
    })
}

fn owner_permissions(e: &Engine, username: &str) -> Result<Option<Vec<String>>, ApiError> {
    let user = e.get_user(username).map_err(ApiError::from)?;
    match user {
        Some(u) if u.status == "active" => Ok(Some(
            e.permissions_for_roles(&u.roles).map_err(ApiError::from)?,
        )),
        _ => Ok(None),
    }
}

fn audit(e: &Engine, actor: &str, action: &str, t: &TokenRow, result: &str, extra: &str) {
    // Prefix + scopes + expiry are the maximum (plan §12): never
    // secret, hash or salt.
    let reason = format!(
        "prefix={} owner={} scopes={} expires={} {}",
        t.prefix,
        t.owner,
        t.scopes.join(","),
        t.expires_at,
        extra
    );
    let _ = e.audit(actor, action, &t.id, result, reason.trim());
}

// ---------------------------------------------------------------------------
// RPC handlers (session-only management; verify internal)
// ---------------------------------------------------------------------------

fn create(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "api.token.create", None)?;
    let name = s(p, "name").unwrap_or_default();
    let name = name.trim().to_string();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(ApiError::validation(format!(
            "name required, at most {MAX_NAME_CHARS} characters"
        )));
    }
    let mut scopes = arr_str(p, "scopes").unwrap_or_default();
    scopes.sort();
    scopes.dedup();
    if scopes.is_empty() {
        return Err(ApiError::validation("at least one scope required"));
    }
    for scope in &scopes {
        if !TOKEN_GRANTABLE_PERMISSIONS.contains(&scope.as_str()) {
            return Err(ApiError::validation(format!(
                "scope not grantable to API tokens: {scope}"
            )));
        }
    }
    let repos = arr_str(p, "repoAllowlist").unwrap_or_default();
    if repos.len() > MAX_REPO_ALLOWLIST
        || repos.iter().any(|r| {
            r.is_empty()
                || r.len() > 128
                || !r
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        })
    {
        return Err(ApiError::validation(
            "repoAllowlist: at most 100 repo slugs/ids",
        ));
    }
    // Self-mint is the normal path. Minting for another user needs
    // api:admin AND an explicit service-account attestation (plan
    // §6.4b/OD-7: restricted-role users, no new identity type; the
    // engine cannot distinguish a service account from a human, so
    // the attestation is recorded via created_by + audit).
    let owner = s(p, "ownerUsername").unwrap_or_else(|| ctx.username.clone());
    if owner != ctx.username {
        if !ctx.has(PERM_API_ADMIN) {
            return Err(ApiError::denied(
                "minting a token for another user requires api:admin",
            ));
        }
        if p.get("serviceAccount").and_then(|v| v.as_bool()) != Some(true) {
            return Err(ApiError::validation(
                "minting for another user is only for service accounts (serviceAccount=true); human users self-mint",
            ));
        }
    }
    let owner_perms = owner_permissions(e, &owner)?
        .ok_or_else(|| ApiError::validation(format!("owner not an active user: {owner}")))?;
    for scope in &scopes {
        if !owner_perms.iter().any(|x| x == scope) {
            return Err(ApiError::denied(format!(
                "scope exceeds owner's live permissions: {scope}"
            )));
        }
    }
    let pol = policy(e)?;
    let expiry_days = p
        .get("expiryDays")
        .and_then(|v| v.as_i64())
        .unwrap_or(DEFAULT_EXPIRY_DAYS.min(pol.max_expiry_days));
    if expiry_days < 1 || expiry_days > pol.max_expiry_days {
        return Err(ApiError::validation(format!(
            "expiryDays must be 1..={} (mandatory expiry, no never-expires)",
            pol.max_expiry_days
        )));
    }
    let now = Utc::now();
    let active: i64 = e
        .conn
        .query_row(
            "SELECT COUNT(*) FROM api_tokens WHERE owner_username=?1 AND status='active' AND expires_at>?2",
            params![owner, fmt(now)],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if active >= pol.max_tokens_per_user {
        return Err(ApiError::conflict(format!(
            "active token limit reached for {owner} ({}); revoke one first",
            pol.max_tokens_per_user
        )));
    }
    // mol_<prefix>_<secret>: prefix clear for lookup/display,
    // secret 256-bit hex shown once, salted SHA-256 at rest.
    let prefix = hex(&crypto::random_bytes::<8>());
    let secret = hex(&crypto::random_bytes::<32>());
    let salt = hex(&crypto::random_bytes::<16>());
    let hash = token_digest(&salt, &secret);
    let id = crypto::new_uuid();
    let expires = now + Duration::days(expiry_days);
    e.conn
        .execute(
            "INSERT INTO api_tokens(id,prefix,secret_hash,salt,owner_username,name,scopes_json,repo_allowlist_json,status,created_by,created_at,expires_at,instance_id) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'active',?9,?10,?11,?12)",
            params![
                id,
                prefix,
                hash,
                salt,
                owner,
                name,
                serde_json::to_string(&scopes).unwrap(),
                serde_json::to_string(&repos).unwrap(),
                ctx.username,
                fmt(now),
                fmt(expires),
                e.instance_id,
            ],
        )
        .map_err(ApiError::from)?;
    let row = TokenRow {
        id: id.clone(),
        prefix: prefix.clone(),
        secret_hash: None,
        salt: None,
        owner: owner.clone(),
        name,
        scopes,
        repo_allowlist: repos,
        status: "active".into(),
        created_by: ctx.username.clone(),
        created_at: fmt(now),
        expires_at: fmt(expires),
        last_used_at: None,
        revoked_at: None,
        instance_id: Some(e.instance_id.clone()),
    };
    audit(e, &ctx.username, "api.token.create", &row, "success", "");
    Ok(json!({
        "token": format!("mol_{prefix}_{secret}"),
        "shownOnce": true,
        "warning": "Copy this token now — it is shown once and cannot be recovered. Git smart HTTP uses this token as the Basic-auth password when an Admin enables it; over plain HTTP on a LAN, tokens are sniffable by anyone on the segment — use loopback or a reverse-proxy HTTPS origin.",
        "record": token_json(&row, now),
    }))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn token_digest(salt_hex: &str, secret: &str) -> String {
    let mut h = Sha256::new();
    h.update(salt_hex.as_bytes());
    h.update(b":");
    h.update(secret.as_bytes());
    hex(&h.finalize())
}

fn digest_eq(stored_hex: &str, presented_hex: &str) -> bool {
    // Constant-time over the 32 digest bytes; malformed stored
    // material denies, never guess-verifies (plan §6.6).
    let decode = |v: &str| -> Option<[u8; 32]> {
        if v.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for i in 0..32 {
            out[i] = u8::from_str_radix(&v[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(out)
    };
    match (decode(stored_hex), decode(presented_hex)) {
        (Some(a), Some(b)) => crypto::ct_eq_32(&a, &b),
        _ => false,
    }
}

fn list(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "api.token.list", None)?;
    let all = p.get("all").and_then(|v| v.as_bool()) == Some(true);
    if all && !ctx.has(PERM_API_ADMIN) {
        return Err(ApiError::denied(
            "listing other users' tokens requires api:admin",
        ));
    }
    let sql = if all {
        format!("SELECT {COLS} FROM api_tokens ORDER BY created_at DESC")
    } else {
        format!("SELECT {COLS} FROM api_tokens WHERE owner_username=?1 ORDER BY created_at DESC")
    };
    let mut stmt = e.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows: Vec<TokenRow> = if all {
        stmt.query_map([], row_from)
            .map_err(ApiError::from)?
            .collect::<Result<_, _>>()
            .map_err(ApiError::from)?
    } else {
        stmt.query_map(params![ctx.username], row_from)
            .map_err(ApiError::from)?
            .collect::<Result<_, _>>()
            .map_err(ApiError::from)?
    };
    let now = Utc::now();
    let grantable_for_me: Vec<&str> = TOKEN_GRANTABLE_PERMISSIONS
        .iter()
        .copied()
        .filter(|scope| ctx.has(scope))
        .collect();
    Ok(json!({
        "tokens": rows.iter().map(|t| token_json(t, now)).collect::<Vec<_>>(),
        "grantableScopes": TOKEN_GRANTABLE_PERMISSIONS,
        "grantableForMe": grantable_for_me,
        "policy": policy_json(&policy(e)?),
        "posture": posture(e),
        "transportEnabled": crate::git::http_enabled_flag() && posture_row(e, "git").enabled,
        "isApiAdmin": ctx.has(PERM_API_ADMIN),
    }))
}

fn get_token(e: &Engine, id: &str) -> Result<Option<TokenRow>, ApiError> {
    e.conn
        .query_row(
            &format!("SELECT {COLS} FROM api_tokens WHERE id=?1"),
            params![id],
            row_from,
        )
        .optional()
        .map_err(ApiError::from)
}

fn revoke(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "api.token.revoke", None)?;
    let id = s(p, "id").ok_or_else(|| ApiError::validation("id required"))?;
    let t = get_token(e, &id)?.ok_or_else(|| ApiError::validation("token not found"))?;
    if t.owner != ctx.username && !ctx.has(PERM_API_ADMIN) {
        return Err(ApiError::denied(
            "revoking another user's token requires api:admin",
        ));
    }
    if t.status != "revoked" {
        e.conn
            .execute(
                "UPDATE api_tokens SET status='revoked',revoked_at=?1,revoked_by=?2 WHERE id=?3",
                params![now_str(), ctx.username, id],
            )
            .map_err(ApiError::from)?;
        audit(e, &ctx.username, "api.token.revoke", &t, "success", "");
    }
    let t = get_token(e, &id)?.unwrap();
    Ok(json!({"record": token_json(&t, Utc::now())}))
}

fn revoke_all(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "api.token.revokeAll", None)?;
    let owner = s(p, "ownerUsername").unwrap_or_else(|| ctx.username.clone());
    if owner != ctx.username && !ctx.has(PERM_API_ADMIN) {
        return Err(ApiError::denied(
            "revoking another user's tokens requires api:admin",
        ));
    }
    let n = e
        .conn
        .execute(
            "UPDATE api_tokens SET status='revoked',revoked_at=?1,revoked_by=?2 WHERE owner_username=?3 AND status!='revoked'",
            params![now_str(), ctx.username, owner],
        )
        .map_err(ApiError::from)?;
    let _ = e.audit(
        &ctx.username,
        "api.token.revokeAll",
        &owner,
        "success",
        &format!("revoked={n}"),
    );
    Ok(json!({"revoked": n, "ownerUsername": owner}))
}

fn release_quarantine(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "api.token.releaseQuarantine", Some(PERM_API_ADMIN))?;
    let id = s(p, "id").ok_or_else(|| ApiError::validation("id required"))?;
    let t = get_token(e, &id)?.ok_or_else(|| ApiError::validation("token not found"))?;
    if effective_status(&t, Utc::now()) != "quarantined" {
        return Err(ApiError::conflict("token is not quarantined"));
    }
    e.conn
        .execute(
            "UPDATE api_tokens SET status='active',instance_id=?1 WHERE id=?2",
            params![e.instance_id, id],
        )
        .map_err(ApiError::from)?;
    audit(
        e,
        &ctx.username,
        "api.token.releaseQuarantine",
        &t,
        "success",
        "",
    );
    let t = get_token(e, &id)?.unwrap();
    Ok(json!({"record": token_json(&t, Utc::now())}))
}

/// Verified token identity for transports (T2 git / T3 REST).
pub struct VerifiedToken {
    pub id: String,
    pub prefix: String,
    pub owner: String,
    pub scopes: Vec<String>,
    pub repo_allowlist: Vec<String>,
    pub expires_at: String,
    /// Owner's live permissions (for actor-kind decisions, e.g.
    /// git:admin holder pushing protected main). Never grantable
    /// scopes — this is revalidation data, not token authority.
    pub owner_permissions: Vec<String>,
}

/// The one verification path (plan v2 §6.1). Callable only from
/// inside the engine: the session-gated `api.token.verify` RPC and
/// the git transport (dedicated socket channel, never browser RPC).
/// Failures are oracle-free `invalid token` except documented
/// 403-after-auth scope/repo denials.
#[allow(clippy::too_many_arguments)]
pub fn verify_token(
    e: &Engine,
    presented: &str,
    username: Option<&str>,
    required_scope: Option<&str>,
    repo: Option<&str>,
    source: &str,
    bucket: &str,
) -> Result<VerifiedToken, ApiError> {
    let fail = |e: &Engine, prefix: &str| -> ApiError {
        let locked = record_auth_failure(e, source, prefix, Utc::now());
        let _ = e.audit(
            "api-token:unknown",
            "api.token.verify",
            prefix,
            "denied",
            &format!("source={source} locked={locked}"),
        );
        invalid()
    };
    let parts: Vec<&str> = presented.split('_').collect();
    if parts.len() != 3 || parts[0] != "mol" || parts[1].len() != 16 || parts[2].len() != 64 {
        return Err(fail(e, "malformed"));
    }
    let (prefix, secret) = (parts[1], parts[2]);
    if auth_locked(e, source, prefix, Utc::now()) {
        let _ = e.audit(
            &("api-token:".to_string() + prefix),
            "api.token.verify",
            prefix,
            "denied",
            &format!("source={source} locked=true"),
        );
        return Err(invalid());
    }
    let t = e
        .conn
        .query_row(
            &format!("SELECT {COLS} FROM api_tokens WHERE prefix=?1"),
            params![prefix],
            row_from,
        )
        .optional()
        .map_err(ApiError::from)?;
    let t = match t {
        Some(t) => t,
        None => return Err(fail(e, prefix)),
    };
    // Username binding for Git Basic (plan §6.1): mismatch is the
    // same indistinguishable 401.
    if let Some(username) = username {
        if username != t.owner {
            return Err(fail(e, prefix));
        }
    }
    let now = Utc::now();
    if effective_status(&t, now) != "active" {
        return Err(fail(e, prefix));
    }
    // Restored/cloned onto a different instance: quarantine, deny.
    if t.instance_id.as_deref() != Some(e.instance_id.as_str()) {
        let _ = e.conn.execute(
            "UPDATE api_tokens SET status='quarantined' WHERE id=?1",
            params![t.id],
        );
        audit(
            e,
            "system",
            "api.token.quarantine",
            &t,
            "denied",
            "instance mismatch",
        );
        return Err(fail(e, prefix));
    }
    let (stored, salt) = match (&t.secret_hash, &t.salt) {
        (Some(h), Some(salt)) => (h.clone(), salt.clone()),
        _ => return Err(fail(e, prefix)),
    };
    if !digest_eq(&stored, &token_digest(&salt, secret)) {
        return Err(fail(e, prefix));
    }
    let owner_perms = match owner_permissions(e, &t.owner)? {
        Some(perms) => perms,
        None => return Err(fail(e, prefix)),
    };
    // Effective scopes: stored ∩ allowlist ∩ owner's live perms.
    let effective: Vec<String> = t
        .scopes
        .iter()
        .filter(|scope| {
            TOKEN_GRANTABLE_PERMISSIONS.contains(&scope.as_str())
                && owner_perms.iter().any(|x| x == *scope)
        })
        .cloned()
        .collect();
    if let Some(required) = required_scope {
        if !effective.iter().any(|x| x == required) {
            audit(
                e,
                &format!("api-token:{}", t.id),
                "api.token.verify",
                &t,
                "denied",
                &format!("requiredScope={required}"),
            );
            return Err(ApiError::denied(format!(
                "token scope does not allow: {required}"
            )));
        }
    }
    if let Some(repo) = repo {
        if !t.repo_allowlist.is_empty() && !t.repo_allowlist.iter().any(|r| r == repo) {
            return Err(ApiError::denied(
                "token repo allowlist does not include this repo",
            ));
        }
    }
    clear_auth_failures(e, source, prefix);
    let pol = policy(e)?;
    let limit = match bucket {
        "run" => pol.rate_run,
        "git" => pol.rate_git,
        _ => pol.rate_read,
    };
    rate_check(&format!("token:{}:{bucket}", t.id), limit)?;
    // Last-used at minute granularity (write-amplification bound).
    let due = t
        .last_used_at
        .as_deref()
        .and_then(parse_time)
        .map(|u| (now - u).num_seconds() >= 60)
        .unwrap_or(true);
    if due && !e.is_gated() {
        let _ = e.conn.execute(
            "UPDATE api_tokens SET last_used_at=?1 WHERE id=?2",
            params![fmt(now), t.id],
        );
    }
    audit(
        e,
        &format!("api-token:{}", t.id),
        "api.token.verify",
        &t,
        "success",
        &format!("bucket={bucket} source={source}"),
    );
    Ok(VerifiedToken {
        id: t.id.clone(),
        prefix: t.prefix.clone(),
        owner: t.owner.clone(),
        scopes: effective,
        repo_allowlist: t.repo_allowlist.clone(),
        expires_at: t.expires_at.clone(),
        owner_permissions: owner_perms,
    })
}

/// Session-gated verify RPC (diagnostics/tests). The web bridge
/// cannot use it as a token oracle without a session; transports
/// call `verify_token` in-engine via their own channel.
fn verify(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let _ctx = e.require_session(p, "api.token.verify", None)?;
    let v = verify_token(
        e,
        &s(p, "token").unwrap_or_default(),
        s(p, "username").as_deref(),
        s(p, "requiredScope").as_deref(),
        s(p, "repo").as_deref(),
        &s(p, "sourceIp").unwrap_or_else(|| "unknown".into()),
        s(p, "bucket").as_deref().unwrap_or("read"),
    )?;
    Ok(json!({
        "valid": true,
        "tokenId": v.id,
        "prefix": v.prefix,
        "actor": format!("api-token:{}", v.id),
        "ownerUsername": v.owner,
        "scopes": v.scopes,
        "repoAllowlist": v.repo_allowlist,
        "expiresAt": v.expires_at,
    }))
}

// ---------------------------------------------------------------------------
// Posture (plan v2 §5): per-surface enable + plaintext ack are two
// distinct audited acts; neither implies the other. Ack max 30 d,
// optional source CIDR, Admin (api:admin) session only, never token.
// ---------------------------------------------------------------------------

fn posture_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "api.posture.get", None)?;
    Ok(json!({
        "posture": posture(e),
        "httpFlagSet": crate::git::http_enabled_flag(),
        "transportEnabled": crate::git::http_enabled_flag() && posture_row(e, "git").enabled,
        "isApiAdmin": ctx.has(PERM_API_ADMIN),
    }))
}

fn posture_set(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "api.posture.set", Some(PERM_API_ADMIN))?;
    let surface = s(p, "surface").unwrap_or_else(|| "git".into());
    if surface != "git" && surface != "api" {
        return Err(ApiError::validation("surface must be api or git"));
    }
    let cur = posture_row(e, &surface);
    let enabled = p
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(cur.enabled);
    let mut ack_expires = cur.ack_expires_at.clone();
    let mut ack_cidr = cur.ack_cidr.clone();
    let mut ack_by = cur.ack_by.clone();
    if p.get("revokeAck").and_then(|v| v.as_bool()) == Some(true) {
        ack_expires = None;
        ack_cidr = None;
        ack_by = None;
    }
    if let Some(days) = p.get("ackPlaintextDays").and_then(|v| v.as_i64()) {
        if !(1..=30).contains(&days) {
            return Err(ApiError::validation(
                "ackPlaintextDays must be 1..=30 (no permanent plaintext acknowledgement)",
            ));
        }
        ack_expires = Some(fmt(Utc::now() + Duration::days(days)));
        ack_by = Some(ctx.username.clone());
        ack_cidr = match s(p, "ackCidr").filter(|x| !x.trim().is_empty()) {
            Some(c) if valid_cidr(c.trim()) => Some(c.trim().to_string()),
            Some(_) => return Err(ApiError::validation("ackCidr is not a valid CIDR")),
            None => None,
        };
    }
    e.conn
        .execute(
            "INSERT INTO api_posture(surface,enabled,ack_expires_at,ack_by,ack_cidr,updated_by,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(surface) DO UPDATE SET enabled=?2,ack_expires_at=?3,ack_by=?4,ack_cidr=?5,updated_by=?6,updated_at=?7",
            params![surface, enabled as i64, ack_expires, ack_by, ack_cidr, ctx.username, now_str()],
        )
        .map_err(ApiError::from)?;
    let _ = e.audit(
        &ctx.username,
        "api.posture.set",
        &surface,
        "success",
        &format!(
            "enabled={enabled} ackExpiresAt={} ackCidr={}",
            ack_expires.as_deref().unwrap_or("-"),
            ack_cidr.as_deref().unwrap_or("-")
        ),
    );
    Ok(json!({"posture": posture(e), "httpFlagSet": crate::git::http_enabled_flag()}))
}

fn policy_get(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "api.token.policy.get", None)?;
    Ok(json!({
        "policy": policy_json(&policy(e)?),
        "posture": posture(e),
        "transportEnabled": crate::git::http_enabled_flag() && posture_row(e, "git").enabled,
        "httpFlagSet": crate::git::http_enabled_flag(),
        "isApiAdmin": ctx.has(PERM_API_ADMIN),
    }))
}

fn policy_set(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "api.token.policy.set", Some(PERM_API_ADMIN))?;
    let cur = policy(e)?;
    // Policy may only tighten plan bounds, never widen them.
    let pick = |k: &str, cur_v: i64, hard: i64| -> Result<i64, ApiError> {
        match p.get(k).and_then(|v| v.as_i64()) {
            None => Ok(cur_v),
            Some(v) if (1..=hard).contains(&v) => Ok(v),
            Some(_) => Err(ApiError::validation(format!("{k} must be 1..={hard}"))),
        }
    };
    let next = Policy {
        max_expiry_days: pick("maxExpiryDays", cur.max_expiry_days, HARD_MAX_EXPIRY_DAYS)?,
        max_tokens_per_user: pick(
            "maxTokensPerUser",
            cur.max_tokens_per_user,
            HARD_MAX_TOKENS_PER_USER,
        )?,
        rate_read: pick("rateReadPerMin", cur.rate_read, RATE_READ_PER_MIN)?,
        rate_run: pick("rateRunPerMin", cur.rate_run, RATE_RUN_PER_MIN)?,
        rate_git: pick("rateGitPerMin", cur.rate_git, RATE_GIT_PER_MIN)?,
    };
    e.conn
        .execute(
            "INSERT INTO api_token_policy(id,max_expiry_days,max_tokens_per_user,rate_read_per_min,rate_run_per_min,rate_git_per_min,updated_by,updated_at) VALUES (1,?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(id) DO UPDATE SET max_expiry_days=?1,max_tokens_per_user=?2,rate_read_per_min=?3,rate_run_per_min=?4,rate_git_per_min=?5,updated_by=?6,updated_at=?7",
            params![next.max_expiry_days, next.max_tokens_per_user, next.rate_read, next.rate_run, next.rate_git, ctx.username, now_str()],
        )
        .map_err(ApiError::from)?;
    let _ = e.audit(
        &ctx.username,
        "api.token.policy.set",
        "api_token_policy",
        "success",
        &format!(
            "maxExpiryDays={} maxTokensPerUser={} rateRead={} rateRun={} rateGit={}",
            next.max_expiry_days,
            next.max_tokens_per_user,
            next.rate_read,
            next.rate_run,
            next.rate_git
        ),
    );
    Ok(json!({"policy": policy_json(&next), "posture": posture(e)}))
}

/// Maintenance sweep (§6.6): wipe hash/salt of revoked/expired
/// tokens after 30 d, purge tombstones after 1 y, expire plaintext
/// acks. Idempotent; audited in aggregate counts only.
fn sweep(e: &Engine, p: &Value) -> Result<Value, ApiError> {
    let ctx = e.require_session(p, "api.token.sweep", Some(PERM_API_ADMIN))?;
    let now = Utc::now();
    let wipe_before = fmt(now - Duration::days(30));
    let purge_before = fmt(now - Duration::days(365));
    let wiped = e
        .conn
        .execute(
            "UPDATE api_tokens SET secret_hash=NULL,salt=NULL WHERE secret_hash IS NOT NULL AND ((status='revoked' AND revoked_at<?1) OR expires_at<?1)",
            params![wipe_before],
        )
        .map_err(ApiError::from)?;
    let purged = e
        .conn
        .execute(
            "DELETE FROM api_tokens WHERE (status='revoked' AND revoked_at<?1) OR expires_at<?1",
            params![purge_before],
        )
        .map_err(ApiError::from)?;
    let acks_expired = e
        .conn
        .execute(
            "UPDATE api_posture SET ack_expires_at=NULL,ack_by=NULL,ack_cidr=NULL WHERE ack_expires_at IS NOT NULL AND ack_expires_at<?1",
            params![fmt(now)],
        )
        .map_err(ApiError::from)?;
    let idempotency_pruned = e.conn.execute("DELETE FROM api_idempotency WHERE expires_at<?1", params![fmt(now)]).unwrap_or(0);
    let failures_pruned = e
        .conn
        .execute(
            "DELETE FROM api_auth_failures WHERE last_failure_at<?1 AND (locked_until_at IS NULL OR locked_until_at<?2)",
            params![fmt(now - Duration::days(1)), fmt(now)],
        )
        .unwrap_or(0);
    let _ = e.audit(
        &ctx.username,
        "api.token.sweep",
        "api_tokens",
        "success",
        &format!("wiped={wiped} purged={purged} acksExpired={acks_expired} failuresPruned={failures_pruned} idempotencyPruned={idempotency_pruned}"),
    );
    Ok(
        json!({"wiped": wiped, "purged": purged, "acksExpired": acks_expired, "failuresPruned": failures_pruned, "idempotencyPruned": idempotency_pruned}),
    )
}

pub fn dispatch(e: &Engine, method: &str, p: &Value) -> Result<Value, ApiError> {
    match method {
        "api.token.create" => create(e, p),
        "api.token.list" => list(e, p),
        "api.token.revoke" => revoke(e, p),
        "api.token.revokeAll" => revoke_all(e, p),
        "api.token.releaseQuarantine" => release_quarantine(e, p),
        "api.token.verify" => verify(e, p),
        "api.token.policy.get" => policy_get(e, p),
        "api.token.policy.set" => policy_set(e, p),
        "api.token.sweep" => sweep(e, p),
        "api.posture.get" => posture_get(e, p),
        "api.posture.set" => posture_set(e, p),
        _ => Err(ApiError::validation("unknown api token method")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_is_exactly_28_and_excludes_dangerous() {
        assert_eq!(TOKEN_GRANTABLE_PERMISSIONS.len(), 33); // 32 + transport:read (#86)
        for banned in [
            "api:admin",
            "sot:admin",
            "spine:approve",
            "spine:admin",
            "adapter:write",
            "adapter:admin",
            "config:write",
            "config:admin",
            "git:admin",
            "audit:read",
            "secret:reference:read",
            "vault:use",
            "update:admin",
            "user:admin",
            "events:manage",
            "workflow:signal",
            "relay:evidence_read",
            "itsm.approval:decide",
        ] {
            assert!(!TOKEN_GRANTABLE_PERMISSIONS.contains(&banned), "{banned}");
        }
        // Every grantable scope is a real permission.
        for scope in TOKEN_GRANTABLE_PERMISSIONS {
            assert!(
                crate::engine::ALL_PERMISSIONS.contains(scope),
                "{scope} not in ALL_PERMISSIONS"
            );
        }
        // git:write + sot:write + spine:write are the only write exceptions.
        let writes: Vec<_> = TOKEN_GRANTABLE_PERMISSIONS
            .iter()
            .filter(|s| s.ends_with(":write"))
            .collect();
        assert_eq!(writes, vec![&"git:write", &"sot:write", &"spine:write"]);
    }

    #[test]
    fn rate_limiter_window() {
        let mut l = RateLimiter::default();
        assert!(l.check("k", 2, 120).is_ok());
        assert!(l.check("k", 2, 121).is_ok());
        assert_eq!(l.check("k", 2, 122), Err(58));
        assert!(l.check("k", 2, 180).is_ok(), "new window resets");
        assert!(l.check("other", 1, 122).is_ok());
    }

    #[test]
    fn digest_constant_time_shape() {
        let h = token_digest("abcd", "secret");
        assert!(digest_eq(&h, &h));
        assert!(!digest_eq(&h, &token_digest("abcd", "other")));
        assert!(!digest_eq("not-hex", &h));
        assert!(!digest_eq(&h, "short"));
    }
}
