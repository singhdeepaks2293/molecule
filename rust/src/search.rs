//! ITSM Step 6 — global search: SQLite FTS5 provider + event-driven
//! indexer (Track A).
//!
//! Design (forced by the Step 6 brief + the governing docs):
//!
//! * FTS5 spec Design B: ONE FTS5 table `search_documents_fts` +
//!   companion `search_documents`; standalone FTS5 + worker sync; NO
//!   SQLite triggers anywhere. Tokenizer `unicode61 remove_diacritics
//!   2`, `prefix='2 3 4'`, BM25 ranking with title weight 10.0 / body
//!   1.0, unquoted multi-word input = implicit AND, quoted input =
//!   phrase query, no trigram tokenizer, no stop-word list.
//! * The indexer is a registered local consumer of the Step 5
//!   dispatcher named `search-indexer` (see `crate::events`). It
//!   reuses the existing per-consumer delivery tracking, exponential
//!   backoff + jitter, max-10-attempts, and DLQ machinery. Redaction
//!   failure is a TERMINAL delivery outcome (dead-letter immediately,
//!   never index unredacted). Version-aware: the indexer re-fetches
//!   the authoritative record on every event (never trusts the outbox
//!   payload as content); applies only if the re-fetched record
//!   version is newer than the indexed version; `*.deleted` events
//!   and soft-deleted records (`deleted_at` set) remove the index
//!   row; deletes win over earlier upserts.
//! * Freshness: `search.query` performs a BOUNDED synchronous
//!   catch-up (process pending search-consumer deliveries, cap 200
//!   events per call, reusing the same delivery-status transitions
//!   as dispatch) before executing the FTS5 query, and returns the
//!   remaining `lag` (pending search-consumer events) in the response
//!   metadata so staleness is always visible, never hidden. Audit
//!   rows have no events: they are indexed by a sweep in the same
//!   catch-up (audit is append-only; the last-indexed audit row id
//!   is tracked in `search_index_state`). That is a documented
//!   deviation from pure event-driven indexing.
//! * Three-layer query path (provider pre-filter → engine re-fetch
//!   by Molecule ID → permission revalidation with the same check as
//!   a direct read). Candidates that fail re-fetch/revalidation are
//!   dropped SILENTLY (no hidden-result counts — decided behaviour,
//!   not a gap). Snippets are built from the re-fetched record's
//!   permitted fields only, never from raw index content; snippet
//!   length is bounded; content is escaped.
//! * Permissions: `search:admin` (Admin only) gates reindex /
//!   reconcile / mapping updates. Search itself requires NO new
//!   permission — it is gated by each record class's existing `:read`
//!   permission (there is NO `search:read` permission).
//! * Redaction is FAIL-CLOSED with a versioned pattern list (see
//!   `REDACTION_VERSION` + `docs/itsm/MOLECULE_ITSM_SEARCH_MAPPINGS_V1.md`).
//!   A redaction failure dead-letters the event. Indexing errors log
//!   record ID + type + reason only — never record content.
//! * Provider interface: the FTS5 provider implements
//!   [`SearchProvider`]; the Elasticsearch provider is implemented
//!   in Step 11 (`crate::elasticsearch`) behind the same interface:
//!   ES primary when configured, FTS5 fallback with the D-10
//!   visible "search degraded — Elasticsearch unavailable" notice,
//!   never stale ES results as current, both indexes maintained
//!   while ES is configured. See `MOLECULE_ITSM_SEARCH_MAPPINGS_V1.md`
//!   §7 and `docs/itsm/MOLECULE_ITSM_ELASTICSEARCH_PROVIDER_STEP11.md`.
//!
//! No new crates (FTS5 comes with rusqlite bundled); the Step 11 ES
//! results/freshness/availability; no secrets in the DB or index
//! (metadata only); no tokens/secrets in renderer state, logs, or
//! events.

// Row tuples from rusqlite are inherently 11–13 elements wide (one
// per selected column); spelling each as a named alias would
// duplicate every SELECT without adding safety.
#![allow(clippy::type_complexity)]

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::{
    engine::{now_str, Engine, SessionCtx},
    error::ApiError,
    events::OutboxRow,
    itsm::{p_opt_i64, p_opt_str, p_str},
};

/// Admin-only search administration (rebuild, reconcile, provider
/// and mapping management). Seeded in `engine.rs` `ALL_PERMISSIONS`
/// exactly the way Step 5 seeded `events:read` / `events:manage`.
pub const PERM_SEARCH_ADMIN: &str = "search:admin";

/// The search-indexer consumer name in the Step 5 dispatcher
/// registry (see `crate::events::consumers_for`).
pub const CONSUMER_SEARCH_INDEXER: &str = "search-indexer";

/// Bounded synchronous catch-up: max search-consumer deliveries
/// processed per `search.query` call.
pub const SEARCH_CATCHUP_CAP: i64 = 200;
/// Max audit rows indexed per catch-up sweep.
pub const SEARCH_AUDIT_SWEEP_CAP: i64 = 200;
/// Max domain records indexed per catch-up backfill call.
pub const SEARCH_BACKFILL_BATCH: i64 = 500;
/// Max records rebuilt per `search.reindex` call (#79). Reindex is
/// chunked/resumable so one call can never wedge the single-threaded
/// engine for a whole-corpus rebuild; callers repeat until the
/// result status is no longer `running`.
pub const SEARCH_REINDEX_CHUNK: i64 = 200;
/// #79 follow-up: `search.status` is polled by the shell badge, so
/// its drain is tiny in count AND time. The first status fix reused
/// the query catch-up (200 deliveries + 200 audit + 500 backfill,
/// each an autocommit write): with 121 pending events on a slow
/// disk one poll indexed ~570 records, exceeded the RPC timeout,
/// and queued polls wedged the single-threaded engine. Repeated
/// polls now work lag down 25 events at a time within 250ms.
pub const SEARCH_STATUS_DRAIN_CAP: i64 = 25;
pub const SEARCH_STATUS_BUDGET_MS: u64 = 250;
/// Query catch-up keeps its larger caps but gains a hard deadline
/// checked between items in every phase.
pub const SEARCH_QUERY_BUDGET_MS: u64 = 1_500;
/// Max FTS5 candidates examined per query (corpora are small;
/// re-fetch + revalidation runs over all of them).
pub const MAX_CANDIDATES: i64 = 1000;
/// Max terms in a parsed MATCH query (extras are dropped).
pub const MAX_QUERY_TERMS: usize = 10;
/// Snippet length bound (characters).
pub const SNIPPET_MAX_CHARS: usize = 200;
/// Redaction pattern-list version (see the mappings doc).
pub const REDACTION_VERSION: i64 = 1;
/// FTS5 provider schema version (see `search_schema_versions`).
pub const FTS_SCHEMA_VERSION: i64 = 1;
/// BM25 column weights: title 10.0, body 1.0, UNINDEXED columns 0.0
/// (one weight per FTS5 column, in table order).
pub const BM25_WEIGHTS: &str = "10.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0";

/// Record types the global search can return (v1). `role` is an
/// 11th type: the brief requires roles indexed from role events;
/// Track B's `SearchRecordType` union gains it by the same additive
/// change (see docs/phase-c-contract.md Step 6 reconciliation note).
/// Step 17 adds three more (v19): check packs (name/description
/// only), check runs (check name, verdict, record reference only)
/// and TextFSM template names — never template bodies or payloads.
pub const RECORD_TYPES: &[&str] = &[
    "incident",
    "change",
    "problem",
    "request",
    "cmdb",
    "knowledge",
    "audit",
    "user",
    "device",
    "secret",
    "role",
    "check_pack",
    "check_run",
    "textfsm_template",
    // Git #78: names only (slug/display/description/ref names).
    "git_repo",
    // SoT #83 T1: names only, sot:read gated.
    "sot_site", "sot_device", "sot_interface", "sot_prefix",
    "sot_ip", "sot_vlan", "sot_vrf",
];

/// The `:read` permission that gates a record class in search, or
/// `None` where the gate is an any-of (see [`can_read`]). There is
/// deliberately NO `search:read` permission.
pub fn read_permission(record_type: &str) -> Option<&'static str> {
    match record_type {
        "incident" => Some(crate::itsm::PERM_INCIDENT_READ),
        "change" => Some(crate::itsm::PERM_CHANGE_READ),
        "problem" => Some(crate::itsm::PERM_PROBLEM_READ),
        "request" => Some(crate::itsm::PERM_REQUEST_READ),
        "cmdb" => Some(crate::itsm::PERM_CMDB_READ),
        "knowledge" => Some(crate::itsm::PERM_KNOWLEDGE_READ),
        "audit" => Some("audit:read"),
        "secret" => Some("secret:reference:read"),
        // Step 17 (§11): check packs, check runs and TextFSM
        // template names are gated on checks:read.
        "check_pack" | "check_run" | "textfsm_template" => Some("checks:read"),
        "git_repo" => Some("git:read"),
        "sot_site" | "sot_device" | "sot_interface" | "sot_prefix" | "sot_ip"
        | "sot_vlan" | "sot_vrf" => Some("sot:read"),
        _ => None,
    }
}

/// The same permission check as a direct read of the record class.
/// `user` mirrors `users.list` (`user:admin` or `aaa.intent:read`);
/// `device` mirrors `aaa.*.listClients` (`service:admin` or
/// `aaa.intent:read`); `role` mirrors `roles.list` (`role:admin` or
/// `aaa.intent:read`). Unknown types are never readable.
pub fn can_read(ctx: &SessionCtx, record_type: &str) -> bool {
    match record_type {
        "user" => ctx.has("user:admin") || ctx.has("aaa.intent:read"),
        "device" => ctx.has("service:admin") || ctx.has("aaa.intent:read"),
        "role" => ctx.has("role:admin") || ctx.has("aaa.intent:read"),
        _ => read_permission(record_type)
            .map(|p| ctx.has(p))
            .unwrap_or(false),
    }
}

/// Indexing failure kinds. `Retryable` goes through the dispatcher's
/// bounded retry (max 10 attempts, then DLQ); `Terminal` dead-letters
/// immediately — redaction failure is always terminal.
#[derive(Debug, Clone)]
pub enum SearchIndexError {
    Retryable(String),
    Terminal(String),
}

impl SearchIndexError {
    pub fn message(&self) -> String {
        match self {
            SearchIndexError::Retryable(m) | SearchIndexError::Terminal(m) => m.clone(),
        }
    }
}

impl From<rusqlite::Error> for SearchIndexError {
    fn from(e: rusqlite::Error) -> Self {
        SearchIndexError::Retryable(format!("database error: {e}"))
    }
}

impl From<ApiError> for SearchIndexError {
    fn from(e: ApiError) -> Self {
        SearchIndexError::Retryable(e.message)
    }
}

impl From<SearchIndexError> for ApiError {
    fn from(e: SearchIndexError) -> Self {
        // Search failures surface as unknown errors; the message
        // never carries record content (see the redaction rules).
        ApiError::unknown(e.message())
    }
}

// ---------------------------------------------------------------------------
// Redaction (fail-closed, versioned pattern list v1)
// ---------------------------------------------------------------------------

/// Secret-shaped key names for `key = value` / `key: value` redaction
/// (case-insensitive, matched anywhere in the text).
const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "token",
    "api_key",
    "apikey",
    "api-key",
    "secret",
    "auth",
    "access_token",
    "refresh_token",
    "client_secret",
    "private_key",
    "session_token",
    "bearer",
];

/// Known credential prefixes whose following token is redacted
/// whole (prefix + the token characters that follow it).
const SECRET_PREFIXES: &[&str] = &[
    "AKIA",        // AWS access key id
    "ghp_",        // GitHub personal access token
    "gho_",        // GitHub OAuth token
    "ghu_",        // GitHub user-to-server token
    "ghs_",        // GitHub server-to-server token
    "ghr_",        // GitHub refresh token
    "github_pat_", // GitHub fine-grained token
    "sk-",         // Stripe / OpenAI-style secret key
    "sk_live_",    // Stripe live secret key
    "sk_test_",    // Stripe test secret key
    "xoxb-",       // Slack bot token
    "xoxp-",       // Slack user token
    "xoxa-",       // Slack app token
    "xoxr-",       // Slack refresh token
    "xoxs-",       // Slack session token
    "AIza",        // Google API key
    "SG.",         // SendGrid API key
];

/// Redact secret-shaped content from one text field. Redacted content
/// is ABSENT (replaced with `[REDACTED]`), not masked in place.
/// Fails closed: an unterminated PEM block is a redaction failure
/// (`Err`), so the caller dead-letters the event instead of indexing
/// unredacted text. Never logs or returns the input.
pub fn redact_text(input: &str) -> Result<String, SearchIndexError> {
    let mut out = redact_pem_blocks(input)?;
    out = redact_key_values(&out);
    out = redact_bearer_tokens(&out);
    out = redact_prefixed_tokens(&out);
    out = redact_high_entropy_tokens(&out);
    out = redact_totp_lines(&out);
    Ok(out)
}

/// Replace `-----BEGIN ...-----` … `-----END ...-----` blocks.
/// Unterminated BEGIN (no matching END) is a redaction failure.
fn redact_pem_blocks(input: &str) -> Result<String, SearchIndexError> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        let Some(begin) = rest.find("-----BEGIN ") else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..begin]);
        let after_begin = &rest[begin..];
        let Some(end) = after_begin.find("-----END ") else {
            return Err(SearchIndexError::Terminal(
                "redaction failed: unterminated PEM block (BEGIN without END); document not indexed"
                    .to_string(),
            ));
        };
        let Some(end_close) = after_begin[end..].find("-----") else {
            return Err(SearchIndexError::Terminal(
                "redaction failed: unterminated PEM block (malformed END line); document not indexed"
                    .to_string(),
            ));
        };
        let end_pos = end + end_close + 5;
        out.push_str("[REDACTED]");
        rest = &after_begin[end_pos..];
    }
    Ok(out)
}

/// `key = value` / `key: value` anywhere in the text: the value
/// (quoted or bare, to end of line / whitespace / `,` / `;`) is
/// replaced with `[REDACTED]`; the key itself is kept so the field
/// stays searchable by name.
fn redact_key_values(input: &str) -> String {
    let lower = input.to_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let bytes = input.as_bytes();
    while i < input.len() {
        // Earliest key/value match at or after `i` across ALL keys
        // (list order must not let a later secret shadow an earlier
        // one — that would leave the earlier value unredacted).
        let mut matched: Option<(usize, usize)> = None; // (key_start, value_start)
        for key in SECRET_KEYS {
            if let Some(pos) = lower[i..].find(key) {
                let key_start = i + pos;
                // The key must start at a word boundary (start, space,
                // quote, `?`, `&`, `=`-adjacent separators).
                let boundary_ok = key_start == 0
                    || matches!(
                        bytes[key_start - 1],
                        b' ' | b'\t' | b'\n' | b'"' | b'\'' | b'?' | b'&' | b'(' | b'[' | b'{'
                    );
                if !boundary_ok {
                    continue;
                }
                let mut j = key_start + key.len();
                while j < input.len() && matches!(bytes[j], b' ' | b'\t') {
                    j += 1;
                }
                if j < input.len() && (bytes[j] == b'=' || bytes[j] == b':') {
                    j += 1;
                    while j < input.len() && matches!(bytes[j], b' ' | b'\t') {
                        j += 1;
                    }
                    if j < input.len()
                        && !matches!(bytes[j], b'\n' | b'\r' | b',' | b';' | b' ' | b'\t')
                        && matched.map(|(best, _)| key_start < best).unwrap_or(true)
                    {
                        matched = Some((key_start, j));
                    }
                }
            }
        }
        match matched {
            None => {
                out.push_str(&input[i..]);
                break;
            }
            Some((_key_start, value_start)) => {
                out.push_str(&input[i..value_start]);
                // Consume the value: quoted string, or a bare run to
                // whitespace / `,` / `;` / end of line.
                let mut j = value_start;
                if j < input.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    j += 1;
                    while j < input.len() && bytes[j] != quote && bytes[j] != b'\n' {
                        j += 1;
                    }
                    if j < input.len() && bytes[j] == quote {
                        j += 1;
                    }
                } else {
                    while j < input.len()
                        && !matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r' | b',' | b';')
                    {
                        j += 1;
                    }
                }
                out.push_str("[REDACTED]");
                i = j;
            }
        }
    }
    out
}

/// `Bearer <token>` (any case) — the token is replaced. (The
/// key/value pass already covers `Authorization: Bearer …` at line
/// level; this covers bare `Bearer …` mentions.)
fn redact_bearer_tokens(input: &str) -> String {
    let lower = input.to_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while let Some(pos) = lower[i..].find("bearer") {
        let start = i + pos;
        let boundary_ok = start == 0
            || matches!(
                input.as_bytes()[start - 1],
                b' ' | b'\t' | b'\n' | b'"' | b'\'' | b'(' | b'[' | b':'
            );
        if !boundary_ok {
            out.push_str(&input[i..start + 6]);
            i = start + 6;
            continue;
        }
        let mut j = start + 6;
        let bytes = input.as_bytes();
        while j < input.len() && matches!(bytes[j], b' ' | b'\t') {
            j += 1;
        }
        if j >= input.len() || matches!(bytes[j], b'\n' | b'\r' | b',' | b';' | b' ' | b'\t') {
            out.push_str(&input[i..j]);
            i = j;
            continue;
        }
        out.push_str(&input[i..j]);
        while j < input.len() && !matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r' | b',' | b';') {
            j += 1;
        }
        out.push_str("[REDACTED]");
        i = j;
    }
    out.push_str(&input[i..]);
    out
}

/// Known credential prefixes: redact the prefix plus the token
/// characters that follow it (`[A-Za-z0-9_.-]`, at least 8 chars).
fn redact_prefixed_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let mut hit: Option<usize> = None; // token end
        for prefix in SECRET_PREFIXES {
            if input[i..].starts_with(prefix) {
                let mut j = i + prefix.len();
                let bytes = input.as_bytes();
                while j < input.len()
                    && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'_' | b'-' | b'.'))
                {
                    j += 1;
                }
                if j - i >= prefix.len() + 8 {
                    hit = Some(j);
                    break;
                }
            }
        }
        match hit {
            Some(end) => {
                out.push_str("[REDACTED]");
                i = end;
            }
            None => {
                // Copy one char (UTF-8 aware) and advance.
                let ch_len = input[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                out.push_str(&input[i..i + ch_len]);
                i += ch_len;
            }
        }
    }
    out
}

/// High-entropy tokens: a whitespace-delimited token of length ≥ 20
/// using at least 3 of the 4 classes (upper, lower, digit, symbol)
/// is treated as credential-like and redacted. Ordinary long words
/// (single class) and URLs' host parts are left alone.
fn redact_high_entropy_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for word in input.split_inclusive(|c: char| c.is_whitespace()) {
        let core = word.trim_end_matches(|c: char| c.is_whitespace());
        let trail: String = word[core.len()..].to_string();
        let stripped = core.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '-');
        if stripped.starts_with("SHA256:") { out.push_str(word); continue; }
        if stripped.len() >= 20 {
            let mut classes = 0u8;
            if stripped.chars().any(|c| c.is_ascii_uppercase()) {
                classes += 1;
            }
            if stripped.chars().any(|c| c.is_ascii_lowercase()) {
                classes += 1;
            }
            if stripped.chars().any(|c| c.is_ascii_digit()) {
                classes += 1;
            }
            if stripped.chars().any(|c| !c.is_alphanumeric()) {
                classes += 1;
            }
            if classes >= 3
                && stripped.chars().any(|c| c.is_ascii_alphabetic())
                && stripped.chars().any(|c| c.is_ascii_digit())
            {
                let lead: String = core
                    .chars()
                    .take_while(|c| !c.is_alphanumeric() && *c != '_' && *c != '-')
                    .collect();
                let tail: String = core
                    .chars()
                    .rev()
                    .take_while(|c| !c.is_alphanumeric() && *c != '_' && *c != '-')
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                out.push_str(&lead);
                out.push_str("[REDACTED]");
                out.push_str(&tail);
                out.push_str(&trail);
                continue;
            }
        }
        out.push_str(word);
    }
    out
}

/// TOTP / recovery-code shapes: on a line mentioning totp, otp, or a
/// recovery code, redact standalone 6-digit codes and
/// `XXXX-XXXX-XXXX` grouped codes. (Long random strings anywhere are
/// already caught by the high-entropy pass.)
fn redact_totp_lines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.split_inclusive('\n') {
        let lower = line.to_lowercase();
        if lower.contains("totp")
            || lower.contains("otp")
            || lower.contains("recovery code")
            || lower.contains("recovery-code")
        {
            out.push_str(&redact_codes_in_line(line));
        } else {
            out.push_str(line);
        }
    }
    out
}

fn redact_codes_in_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < line.len() {
        // Grouped code XXXX-XXXX-XXXX (alphanumeric groups of 4).
        if i + 14 <= line.len() {
            let seg = &line[i..i + 14];
            let chars: Vec<char> = seg.chars().collect();
            if chars.len() == 14
                && chars[4] == '-'
                && chars[9] == '-'
                && chars[..4].iter().all(|c| c.is_alphanumeric())
                && chars[5..9].iter().all(|c| c.is_alphanumeric())
                && chars[10..].iter().all(|c| c.is_alphanumeric())
            {
                out.push_str("[REDACTED]");
                i += 14;
                continue;
            }
        }
        // Standalone 6-digit code.
        if i + 6 <= line.len() {
            let seg = &line[i..i + 6];
            let before_ok = i == 0 || !bytes[i - 1].is_ascii_digit();
            let after_ok = i + 6 >= line.len() || !bytes[i + 6].is_ascii_digit();
            if seg.bytes().all(|b| b.is_ascii_digit()) && before_ok && after_ok {
                out.push_str("[REDACTED]");
                i += 6;
                continue;
            }
        }
        let ch_len = line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&line[i..i + ch_len]);
        i += ch_len;
    }
    out
}

// ---------------------------------------------------------------------------
// Query parsing (FTS5 MATCH construction — user input is never
// interpolated into MATCH syntax; the builder parses it into a
// structured query and binds the constructed MATCH string as a
// parameter).
// ---------------------------------------------------------------------------

/// A parsed user query: the bound MATCH expression plus the plain
/// terms (for snippet building).
#[derive(Debug, Clone, Default)]
pub struct ParsedQuery {
    pub match_expr: String,
    pub terms: Vec<String>,
    /// The user's quoted phrases, in order (kept separate so the
    /// Elasticsearch provider can serve them as `match_phrase`).
    pub phrases: Vec<String>,
}

/// FTS5 operator words: emitted quoted so they match literally
/// instead of acting as query operators.
fn is_operator_word(term: &str) -> bool {
    matches!(term, "or" | "and" | "not" | "near")
}

fn emit_term(parts: &mut Vec<String>, clean: &str) {
    let lower = clean.to_lowercase();
    if is_operator_word(&lower) {
        parts.push(format!("\"{lower}\""));
    } else if clean.chars().count() >= 2 {
        parts.push(format!("{clean}*"));
    } else {
        parts.push(clean.to_string());
    }
}

/// Sanitise one query word: split on non-alphanumeric characters
/// (mirroring how FTS5 `unicode61` tokenises the indexed text) and
/// keep the alphanumeric pieces. A hyphenated word such as
/// `quokka-secret` must become TWO terms (`quokka`, `secret`) —
/// deleting the hyphen would join them into `quokkasecret`, a token
/// that matches nothing in the index.
fn split_query_word(word: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut cur = String::new();
    for ch in word.chars() {
        if ch.is_alphanumeric() {
            cur.push(ch);
        } else if !cur.is_empty() {
            pieces.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        pieces.push(cur);
    }
    pieces
}
/// Parse user input into an FTS5 MATCH expression:
/// * quoted input (`"bgp flap"`) → phrase query `"bgp flap"`;
/// * unquoted words → implicit AND, each word ≥ 2 chars as a prefix
///   term (`word*`), 1-char words as plain terms;
/// * FTS5 syntax characters in user input are literal text (they are
///   stripped by sanitisation unless the UI constructs an operator —
///   it never does in v1);
/// * at most [`MAX_QUERY_TERMS`] terms; extras are dropped.
pub fn build_match_query(input: &str) -> ParsedQuery {
    let mut parts: Vec<String> = Vec::new();
    let mut terms: Vec<String> = Vec::new();
    let mut phrases: Vec<String> = Vec::new();
    let mut chars = input.chars().peekable();
    let mut bare = String::new();
    let flush_bare = |bare: &mut String, parts: &mut Vec<String>, terms: &mut Vec<String>| {
        for word in bare.split_whitespace() {
            for clean in split_query_word(word) {
                if terms.len() >= MAX_QUERY_TERMS {
                    break;
                }
                terms.push(clean.to_lowercase());
                emit_term(parts, &clean);
            }
        }
        bare.clear();
    };
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                flush_bare(&mut bare, &mut parts, &mut terms);
                let mut phrase = String::new();
                for pc in chars.by_ref() {
                    if pc == '"' {
                        break;
                    }
                    phrase.push(pc);
                }
                let words: Vec<String> = phrase
                    .split_whitespace()
                    .flat_map(split_query_word)
                    .collect();
                if !words.is_empty() && terms.len() < MAX_QUERY_TERMS {
                    // The normalised phrase (same tokens as the FTS5
                    // phrase) is what the ES provider matches with
                    // `match_phrase`.
                    phrases.push(words.join(" "));
                    for w in &words {
                        if terms.len() < MAX_QUERY_TERMS {
                            terms.push(w.to_lowercase());
                        }
                    }
                    if words.len() == 1 {
                        let w = &words[0];
                        emit_term(&mut parts, w);
                    } else {
                        parts.push(format!("\"{}\"", words.join(" ")));
                    }
                }
            }
            c if c.is_whitespace() => {
                flush_bare(&mut bare, &mut parts, &mut terms);
            }
            _ => bare.push(c),
        }
    }
    flush_bare(&mut bare, &mut parts, &mut terms);
    ParsedQuery {
        match_expr: parts.join(" "),
        terms,
        phrases,
    }
}

// ---------------------------------------------------------------------------
// Search provider interface (provider architecture doc §4.1)
// ---------------------------------------------------------------------------

/// One ranked FTS5 candidate (pre-filter only — the caller
/// re-fetches and revalidates before showing it).
#[derive(Debug, Clone)]
pub struct Candidate {
    pub molecule_id: String,
    pub record_type: String,
    /// Normalised relevance: `-bm25(...)`, higher = more relevant.
    pub rank: f64,
}

/// The provider interface every search provider implements, in Rust,
/// behind the engine's JSON-RPC boundary. FTS5 is the default; the
/// Elasticsearch provider is implemented in Step 11
/// (`crate::elasticsearch`). Methods take the Engine (not a bare
/// Connection) because the ES provider needs it to read its API key
/// from the secret store; the FTS5 provider uses `engine.conn`.
pub trait SearchProvider {
    fn provider_id(&self) -> &'static str;
    fn capabilities(&self) -> Value;
    fn index_document(
        &self,
        engine: &Engine,
        doc: &SearchDocument,
    ) -> Result<bool, SearchIndexError>;
    fn delete_document(
        &self,
        engine: &Engine,
        molecule_id: &str,
        record_version: Option<i64>,
    ) -> Result<(), SearchIndexError>;
    fn search_candidates(
        &self,
        engine: &Engine,
        parsed: &ParsedQuery,
        record_types: &[String],
        filters: &SearchFilters,
    ) -> Result<Vec<Candidate>, SearchIndexError>;
    fn health(&self, conn: &Connection) -> Value;
}

/// Filter values for a search (all optional; applied on the
/// companion table's filter columns, parameterised).
#[derive(Debug, Clone, Default)]
pub struct SearchFilters {
    pub state: Option<String>,
    pub assignee: Option<String>,
    pub owner: Option<String>,
    pub category: Option<String>,
    pub date_from: Option<String>,
    pub date_to: Option<String>,
}

/// The SQLite FTS5 provider (default, local, offline).
pub struct Fts5Provider;

impl SearchProvider for Fts5Provider {
    fn provider_id(&self) -> &'static str {
        "fts5"
    }

    fn capabilities(&self) -> Value {
        json!({
            "providerId": "fts5",
            "prefixSearch": true,
            "phraseSearch": true,
            "faceting": true,
            "rankingModel": "bm25",
            "bm25TitleWeight": 10.0,
            "bm25BodyWeight": 1.0,
            "fuzzyMatching": false,
            "languages": ["en"],
        })
    }

    fn index_document(
        &self,
        engine: &Engine,
        doc: &SearchDocument,
    ) -> Result<bool, SearchIndexError> {
        upsert_document(&engine.conn, doc)
    }

    fn delete_document(
        &self,
        engine: &Engine,
        molecule_id: &str,
        _record_version: Option<i64>,
    ) -> Result<(), SearchIndexError> {
        delete_document(&engine.conn, molecule_id)
    }

    fn search_candidates(
        &self,
        engine: &Engine,
        parsed: &ParsedQuery,
        record_types: &[String],
        filters: &SearchFilters,
    ) -> Result<Vec<Candidate>, SearchIndexError> {
        search_candidates(&engine.conn, parsed, record_types, filters)
    }

    fn health(&self, conn: &Connection) -> Value {
        fts5_health(conn)
    }
}

/// The Elasticsearch provider (Step 11, `crate::elasticsearch`).
/// It is a real provider behind the same interface: when ES is not
/// configured every operation is an honest no-op / refusal (the
/// indexer never fails for want of ES); when configured, indexing
/// and search go to the cluster with the D-10 dual-write and
/// fallback rules. The provider never fakes availability: `health`
/// reports the cached last-known state, and a live failure surfaces
/// through the query fallback, never as a served stale result.
pub struct ElasticsearchProvider;

impl SearchProvider for ElasticsearchProvider {
    fn provider_id(&self) -> &'static str {
        "elasticsearch"
    }

    fn capabilities(&self) -> Value {
        json!({
            "providerId": "elasticsearch",
            "prefixSearch": false,
            "phraseSearch": true,
            "faceting": true,
            "rankingModel": "elasticsearch-bm25",
            "bm25TitleWeight": 10.0,
            "bm25BodyWeight": 1.0,
            "fuzzyMatching": true,
            "languages": ["en"],
            "indexName": crate::elasticsearch::ES_INDEX_NAME,
            "schemaVersion": crate::elasticsearch::ES_SCHEMA_VERSION,
            "pinnedVersion": crate::elasticsearch::ES_PINNED_VERSION,
        })
    }

    fn index_document(
        &self,
        engine: &Engine,
        doc: &SearchDocument,
    ) -> Result<bool, SearchIndexError> {
        // `true` = the document reached ES; `false` = queued (ES
        // down), skipped by the version guard, or not configured.
        // A queued document never fails the caller's FTS5 write.
        match crate::elasticsearch::mirror_upsert(engine, doc)? {
            crate::elasticsearch::EsMirror::Applied => Ok(true),
            _ => Ok(false),
        }
    }

    fn delete_document(
        &self,
        engine: &Engine,
        molecule_id: &str,
        record_version: Option<i64>,
    ) -> Result<(), SearchIndexError> {
        // The record type is needed for the ES document id; it is
        // read from the version table when the caller does not know
        // it (the apply_record path passes it explicitly via
        // mirror_delete instead).
        let record_type: Option<String> = engine
            .conn
            .query_row(
                "SELECT record_type FROM search_es_doc_versions WHERE molecule_id = ?1",
                params![molecule_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(record_type) = record_type {
            crate::elasticsearch::mirror_delete(engine, molecule_id, &record_type, record_version)?;
        }
        Ok(())
    }

    fn search_candidates(
        &self,
        engine: &Engine,
        parsed: &ParsedQuery,
        record_types: &[String],
        filters: &SearchFilters,
    ) -> Result<Vec<Candidate>, SearchIndexError> {
        let cfg = crate::elasticsearch::load_config(&engine.conn);
        let client = crate::elasticsearch::EsClient::from_config(engine, &cfg)
            .map_err(SearchIndexError::from)?;
        let Some(client) = client else {
            return Err(SearchIndexError::Terminal(
                "Elasticsearch is not configured".to_string(),
            ));
        };
        let size = MAX_CANDIDATES as usize;
        client
            .search(parsed, record_types, filters, size)
            .map_err(SearchIndexError::from)
    }

    fn health(&self, conn: &Connection) -> Value {
        crate::elasticsearch::health_json(conn)
    }
}

/// The local provider: always FTS5. Elasticsearch is selected
/// per-query in `search_query` (primary when configured, with the
/// D-10 fallback) and mirrored per-write in `apply_record` — it is
/// never the "active provider" that replaces FTS5, because FTS5 is
/// always maintained alongside it.
pub fn active_provider() -> Fts5Provider {
    Fts5Provider
}

/// Elasticsearch honest state (shared by `search.status` and health).
pub fn elasticsearch_health(conn: &Connection) -> Value {
    ElasticsearchProvider.health(conn)
}

// ---------------------------------------------------------------------------
// Search documents — built ONLY from the authoritative record, via
// the versioned allow-list field mappings (mappings doc v1). A field
// not on the allow-list is never indexed. All text is redacted
// before it is stored (fail-closed).
// ---------------------------------------------------------------------------

/// One indexed document. `molecule_id` is the stable key
/// (INC-000001, CHG-000001, …, username, secret name, client id);
/// `source_id` is the internal id used to re-fetch the record
/// (UUID, username, role name); `number` is the human number where
/// the type has one, else `None`. Rowids are never exposed.
#[derive(Debug, Clone)]
pub struct SearchDocument {
    pub molecule_id: String,
    pub source_id: String,
    pub record_type: String,
    pub record_version: Option<i64>,
    pub number: Option<String>,
    pub title: String,
    pub body: String,
    pub status: Option<String>,
    pub assignee: Option<String>,
    pub owner: Option<String>,
    pub category: Option<String>,
    /// Extra filter fields as JSON (risk, service, priority, CI ids,
    /// catalog item, tags, …) — stored, not tokenised.
    pub filters_json: String,
    pub created_at: String,
    pub updated_at: String,
    pub schema_version: i64,
}

fn mapping_version(conn: &Connection, record_type: &str) -> Result<i64, SearchIndexError> {
    let v: Option<i64> = conn
        .query_row(
            "SELECT mapping_version FROM search_mappings WHERE record_type = ?1",
            params![record_type],
            |r| r.get(0),
        )
        .optional()?;
    Ok(v.unwrap_or(1))
}

/// Build the search document for a record by re-fetching the
/// authoritative row. Returns `Ok(None)` when the record is gone or
/// soft-deleted (`deleted_at` set) — the caller then removes the
/// index row (deletes win over earlier upserts). Returns `Err` on a
/// redaction failure (terminal) or a database error (retryable).
/// The outbox payload is NEVER used as content.
pub fn build_document(
    conn: &Connection,
    record_type: &str,
    source_id: &str,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let schema_version = mapping_version(conn, record_type)?;
    match record_type {
        "incident" => build_incident(conn, source_id, schema_version),
        "change" => build_change(conn, source_id, schema_version),
        "problem" => build_problem(conn, source_id, schema_version),
        "request" => build_request(conn, source_id, schema_version),
        "cmdb" => build_ci(conn, source_id, schema_version),
        "knowledge" => build_knowledge(conn, source_id, schema_version),
        "audit" => build_audit(conn, source_id, schema_version),
        "user" => build_user(conn, source_id, schema_version),
        "device" => build_client(conn, source_id, schema_version),
        "secret" => build_secret(conn, source_id, schema_version),
        "role" => build_role(conn, source_id, schema_version),
        // Step 17 (§11): check packs, check runs, TextFSM templates.
        "check_pack" => build_check_pack(conn, source_id, schema_version),
        "check_run" => build_check_run(conn, source_id, schema_version),
        "textfsm_template" => build_textfsm_template(conn, source_id, schema_version),
        "git_repo" => build_git_repo(conn, source_id, schema_version),
        "sot_site" | "sot_device" | "sot_interface" | "sot_prefix" | "sot_ip"
        | "sot_vlan" | "sot_vrf" => build_sot(conn, record_type, source_id, schema_version),
        _ => Ok(None),
    }
}

/// `finish_doc` takes the full document field list (same convention
/// as the `too_many_arguments` allows elsewhere in this codebase).
#[allow(clippy::too_many_arguments)]
fn finish_doc(
    molecule_id: String,
    source_id: &str,
    record_type: &str,
    record_version: Option<i64>,
    number: Option<String>,
    title: &str,
    body: &str,
    status: Option<String>,
    assignee: Option<String>,
    owner: Option<String>,
    category: Option<String>,
    filters_json: String,
    created_at: String,
    updated_at: String,
    schema_version: i64,
) -> Result<SearchDocument, SearchIndexError> {
    Ok(SearchDocument {
        molecule_id,
        source_id: source_id.to_string(),
        record_type: record_type.to_string(),
        record_version,
        number,
        title: redact_text(title)?,
        body: redact_text(body)?,
        status,
        assignee,
        owner,
        category,
        filters_json,
        created_at,
        updated_at,
        schema_version,
    })
}

fn build_incident(
    conn: &Connection,
    id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(
        String,
        i64,
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        String,
        Option<String>,
    )> = conn
        .query_row(
            "SELECT number, version, title, description, lifecycle_state, priority, category, service, assignee_id, reporter_id, created_at, updated_at, deleted_at FROM itsm_incidents WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                ))
            },
        )
        .optional()?;
    let Some((
        number,
        version,
        title,
        description,
        state,
        priority,
        category,
        service,
        assignee,
        reporter,
        created_at,
        updated_at,
        deleted_at,
    )) = row
    else {
        return Ok(None);
    };
    if deleted_at.is_some() {
        return Ok(None);
    }
    let filters = json!({"priority": priority, "service": service});
    finish_doc(
        number.clone(),
        id,
        "incident",
        Some(version),
        Some(number),
        &title,
        &description,
        Some(state),
        assignee,
        reporter,
        Some(category),
        filters.to_string(),
        created_at,
        updated_at,
        schema_version,
    )
    .map(Some)
}

fn build_change(
    conn: &Connection,
    id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(
        String,
        i64,
        String,
        String,
        String,
        String,
        Option<String>,
        String,
        String,
        String,
        String,
        Option<String>,
    )> = conn
        .query_row(
            "SELECT number, version, title, description, change_type, lifecycle_state, risk_level, requester_id, configuration_item_ids_json, created_at, updated_at, deleted_at FROM itsm_changes WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                ))
            },
        )
        .optional()?;
    let Some((
        number,
        version,
        title,
        description,
        change_type,
        state,
        risk,
        requester,
        ci_ids_json,
        created_at,
        updated_at,
        deleted_at,
    )) = row
    else {
        return Ok(None);
    };
    if deleted_at.is_some() {
        return Ok(None);
    }
    let ci_ids: Vec<String> = serde_json::from_str(&ci_ids_json).unwrap_or_default();
    let filters = json!({"type": change_type, "risk": risk, "configurationItemIds": ci_ids});
    finish_doc(
        number.clone(),
        id,
        "change",
        Some(version),
        Some(number),
        &title,
        &description,
        Some(state),
        None,
        Some(requester),
        Some(change_type),
        filters.to_string(),
        created_at,
        updated_at,
        schema_version,
    )
    .map(Some)
}

fn build_problem(
    conn: &Connection,
    id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    // `known_error` is an INTEGER flag in itsm_problems, not text;
    // the known-error *text* lives in root_cause / workaround.
    let row: Option<(
        String,
        i64,
        String,
        String,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        String,
        String,
        Option<String>,
    )> = conn
        .query_row(
            "SELECT number, version, title, description, root_cause, workaround, lifecycle_state, cause_category, owner_id, created_at, updated_at, deleted_at FROM itsm_problems WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                ))
            },
        )
        .optional()?;
    let Some((
        number,
        version,
        title,
        description,
        root_cause,
        workaround,
        state,
        cause_category,
        owner,
        created_at,
        updated_at,
        deleted_at,
    )) = row
    else {
        return Ok(None);
    };
    if deleted_at.is_some() {
        return Ok(None);
    }
    let mut body = description;
    for text in [root_cause, workaround].into_iter().flatten() {
        if !text.trim().is_empty() {
            body.push('\n');
            body.push_str(&text);
        }
    }
    finish_doc(
        number.clone(),
        id,
        "problem",
        Some(version),
        Some(number),
        &title,
        &body,
        Some(state),
        None,
        owner,
        cause_category,
        json!({}).to_string(),
        created_at,
        updated_at,
        schema_version,
    )
    .map(Some)
}

fn build_request(
    conn: &Connection,
    id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(
        String,
        i64,
        String,
        String,
        Option<String>,
        String,
        String,
        Option<String>,
        String,
        String,
        String,
        Option<String>,
    )> = conn
        .query_row(
            "SELECT number, version, title, description, catalog_item_id, lifecycle_state, request_type, assignee_id, requester_id, created_at, updated_at, deleted_at FROM itsm_requests WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                ))
            },
        )
        .optional()?;
    let Some((
        number,
        version,
        title,
        description,
        catalog_item_id,
        state,
        request_type,
        assignee,
        requester,
        created_at,
        updated_at,
        deleted_at,
    )) = row
    else {
        return Ok(None);
    };
    if deleted_at.is_some() {
        return Ok(None);
    }
    // Catalog item name (allow-listed "catalog item" text field).
    let mut body = description;
    let mut catalog_name: Option<String> = None;
    if let Some(item_id) = &catalog_item_id {
        let name: Option<String> = conn
            .query_row(
                "SELECT name FROM itsm_catalog_items WHERE id = ?1",
                params![item_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(name) = name {
            body.push('\n');
            body.push_str(&name);
            catalog_name = Some(name);
        }
    }
    let filters = json!({"catalogItemId": catalog_item_id, "catalogItemName": catalog_name});
    finish_doc(
        number.clone(),
        id,
        "request",
        Some(version),
        Some(number),
        &title,
        &body,
        Some(state),
        assignee,
        Some(requester),
        Some(request_type),
        filters.to_string(),
        created_at,
        updated_at,
        schema_version,
    )
    .map(Some)
}

/// CI attributes: only scalar values under non-secret keys are
/// indexed (secret-named attribute keys are dropped whole — see the
/// mappings doc `neverIndexed` glob list).
fn ci_attribute_text(attributes_json: &str) -> String {
    let parsed: Value = serde_json::from_str(attributes_json).unwrap_or(Value::Null);
    let mut parts: Vec<String> = Vec::new();
    if let Value::Object(map) = parsed {
        for (key, value) in map {
            let lower = key.to_lowercase();
            if lower.contains("password")
                || lower.contains("secret")
                || lower.contains("token")
                || lower.contains("credential")
                || lower.contains("community")
                || lower.contains("private")
                || lower.ends_with("_key")
                || lower == "key"
            {
                continue;
            }
            match value {
                Value::String(s) => parts.push(format!("{key}: {s}")),
                Value::Number(n) => parts.push(format!("{key}: {n}")),
                Value::Bool(b) => parts.push(format!("{key}: {b}")),
                _ => {}
            }
        }
    }
    parts.join("\n")
}

fn build_ci(
    conn: &Connection,
    id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(
        String,
        i64,
        String,
        Option<String>,
        Option<String>,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        String,
        String,
        Option<String>,
    )> = conn
        .query_row(
            "SELECT number, version, name, display_name, description, ci_class, status, owner_id, site, criticality, attributes_json, created_at, updated_at, deleted_at FROM itsm_cmdb_cis WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                    r.get(13)?,
                ))
            },
        )
        .optional()?;
    let Some((
        number,
        version,
        name,
        display_name,
        description,
        ci_class,
        status,
        owner,
        site,
        criticality,
        attributes_json,
        created_at,
        updated_at,
        deleted_at,
    )) = row
    else {
        return Ok(None);
    };
    if deleted_at.is_some() {
        return Ok(None);
    }
    // Relationship names (both directions) — allow-listed text.
    let mut rel_names: Vec<String> = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT c.name FROM itsm_cmdb_rels r JOIN itsm_cmdb_cis c ON c.id = CASE WHEN r.from_ci_id = ?1 THEN r.to_ci_id ELSE r.from_ci_id END WHERE (r.from_ci_id = ?1 OR r.to_ci_id = ?1) AND c.deleted_at IS NULL ORDER BY c.name ASC",
    )?;
    let names = stmt.query_map(params![id], |r| r.get::<_, String>(0))?;
    for n in names {
        rel_names.push(n?);
    }
    let title = display_name
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| name.clone());
    let mut body = description.unwrap_or_default();
    let attr_text = ci_attribute_text(&attributes_json);
    if !attr_text.is_empty() {
        body.push('\n');
        body.push_str(&attr_text);
    }
    if !rel_names.is_empty() {
        body.push('\n');
        body.push_str(&rel_names.join("\n"));
    }
    let filters = json!({"ciClass": ci_class, "site": site, "criticality": criticality});
    finish_doc(
        number.clone(),
        id,
        "cmdb",
        Some(version),
        Some(number),
        &title,
        &body,
        Some(status),
        None,
        owner,
        Some(ci_class),
        filters.to_string(),
        created_at,
        updated_at,
        schema_version,
    )
    .map(Some)
}

fn build_knowledge(
    conn: &Connection,
    id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let article: Option<(
        String,
        i64,
        String,
        String,
        String,
        String,
        String,
        Option<String>,
    )> = conn
        .query_row(
            "SELECT number, current_version, state, visibility, created_by, created_at, updated_at, deleted_at FROM itsm_knowledge_articles WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((
        number,
        current_version,
        state,
        visibility,
        _created_by,
        created_at,
        updated_at,
        deleted_at,
    )) = article
    else {
        return Ok(None);
    };
    if deleted_at.is_some() {
        return Ok(None);
    }
    // Current revision carries title/body/tags/category/author.
    let revision: Option<(String, String, Option<String>, String, Option<String>)> = conn
        .query_row(
            "SELECT title, body, category, tags_json, author_id FROM itsm_knowledge_revisions WHERE article_id = ?1 ORDER BY version DESC LIMIT 1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((title, body_text, category, tags_json, author)) = revision else {
        return Ok(None);
    };
    let mut body = body_text;
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    if !tags.is_empty() {
        body.push('\n');
        body.push_str(&tags.join(" "));
    }
    let filters = json!({"visibility": visibility, "tags": tags});
    finish_doc(
        number.clone(),
        id,
        "knowledge",
        Some(current_version),
        Some(number),
        &title,
        &body,
        Some(state),
        None,
        author,
        category,
        filters.to_string(),
        created_at,
        updated_at,
        schema_version,
    )
    .map(Some)
}

fn build_audit(
    conn: &Connection,
    id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    // Audit is append-only; the rowid is the version proxy.
    let row: Option<(i64, String, String, String, String)> = conn
        .query_row(
            "SELECT rowid, actor, action, resource, timestamp FROM audit WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((rowid, actor, action, resource, timestamp)) = row else {
        return Ok(None);
    };
    // Action/actor/record reference ONLY — never payloads (audit rows
    // carry no payload column; `reason` is deliberately excluded).
    let body = format!("{actor} {resource}");
    finish_doc(
        id.to_string(),
        id,
        "audit",
        Some(rowid),
        None,
        &action,
        &body,
        Some(action.clone()),
        Some(actor.clone()),
        Some(actor),
        Some("audit".to_string()),
        json!({}).to_string(),
        timestamp.clone(),
        timestamp,
        schema_version,
    )
    .map(Some)
}

fn build_user(
    conn: &Connection,
    username: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(String, String, String, String)> = conn
        .query_row(
            "SELECT username, display_name, status, created_at FROM users WHERE username = ?1",
            params![username],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((name, display_name, status, created_at)) = row else {
        return Ok(None);
    };
    // Display name + username ONLY (no credential fields, no roles).
    finish_doc(
        name.clone(),
        username,
        "user",
        None,
        None,
        &display_name,
        &name,
        Some(status),
        None,
        Some(name.clone()),
        None,
        json!({}).to_string(),
        created_at.clone(),
        created_at,
        schema_version,
    )
    .map(Some)
}

fn build_client(
    conn: &Connection,
    id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(String, String, String, String, i64, String, String)> = conn
        .query_row(
            "SELECT id, service, name, address, enabled, created_at, updated_at FROM clients WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((client_id, service, name, address, enabled, created_at, updated_at)) = row else {
        return Ok(None);
    };
    // Hostname, address, client name — the shared secret
    // (`secret_enc`) is never read here.
    let body = format!("{service} {address}");
    finish_doc(
        client_id.clone(),
        id,
        "device",
        None,
        None,
        &name,
        &body,
        Some(if enabled != 0 { "enabled" } else { "disabled" }.to_string()),
        None,
        None,
        Some(service),
        json!({}).to_string(),
        created_at,
        updated_at,
        schema_version,
    )
    .map(Some)
}

fn build_secret(
    conn: &Connection,
    id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(String, String, String, String, String, String, String)> = conn
        .query_row(
            "SELECT id, name, kind, reference, created_by, created_at, updated_at FROM secrets WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((secret_id, name, kind, reference, created_by, created_at, updated_at)) = row else {
        return Ok(None);
    };
    // Metadata ONLY (name, kind, reference) — the value (`value_enc`)
    // is never read here and never indexed.
    let body = format!("{kind} {reference}");
    finish_doc(
        name.clone(),
        &secret_id,
        "secret",
        None,
        None,
        &name,
        &body,
        Some("active".to_string()),
        None,
        Some(created_by),
        Some(kind),
        json!({}).to_string(),
        created_at,
        updated_at,
        schema_version,
    )
    .map(Some)
}

fn build_role(
    conn: &Connection,
    name: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT name, description FROM roles WHERE name = ?1",
            params![name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((role_name, description)) = row else {
        return Ok(None);
    };
    // Name + description only (the permission list is not indexed).
    finish_doc(
        role_name.clone(),
        name,
        "role",
        None,
        None,
        &role_name,
        &description,
        Some("active".to_string()),
        None,
        None,
        None,
        json!({}).to_string(),
        now_str(),
        now_str(),
        schema_version,
    )
    .map(Some)
}

// ---------------------------------------------------------------------------
// ITSM Step 17 (§11): check packs, check runs, TextFSM templates.
// Only the allow-listed fields are indexed: pack name/description,
// run check name + verdict + record reference, template name.
// Template BODIES and check payloads are never indexed.
// ---------------------------------------------------------------------------

fn build_check_pack(
    conn: &Connection,
    source_id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(String, String, String, String, i64, String, String)> = conn
        .query_row(
            "SELECT id, name, change_type, platform, current_version, created_by, created_at FROM check_packs WHERE id = ?1",
            params![source_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((id, name, change_type, platform, current_version, created_by, created_at)) = row
    else {
        return Ok(None);
    };
    let _ = id;
    finish_doc(
        source_id.to_string(),
        source_id,
        "check_pack",
        Some(current_version),
        None,
        &name,
        &format!("{change_type} check pack for {platform}"),
        None,
        None,
        Some(created_by),
        Some(platform),
        json!({}).to_string(),
        created_at.clone(),
        created_at,
        schema_version,
    )
    .map(Some)
}

fn build_check_run(
    conn: &Connection,
    source_id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(String, String, i64, String, Option<String>, String)> = conn
        .query_row(
            "SELECT id, pack_id, pack_version, phase, verdict, started_at FROM check_runs WHERE id = ?1",
            params![source_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((id, pack_id, pack_version, phase, verdict, started_at)) = row else {
        return Ok(None);
    };
    let _ = id;
    // Check names + verdict only (the record reference is the run
    // id itself); expected/observed values are never indexed.
    let names: Vec<String> = conn
        .prepare("SELECT check_name FROM check_results WHERE run_id = ?1 ORDER BY rowid ASC")?
        .query_map(params![source_id], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    finish_doc(
        source_id.to_string(),
        source_id,
        "check_run",
        Some(pack_version),
        None,
        &format!(
            "check run {phase} ({})",
            verdict.clone().unwrap_or_default()
        ),
        &format!(
            "pack {pack_id} v{pack_version} {phase}: {}",
            names.join(", ")
        ),
        verdict,
        None,
        None,
        Some(phase),
        json!({}).to_string(),
        started_at.clone(),
        started_at,
        schema_version,
    )
    .map(Some)
}

fn build_textfsm_template(
    conn: &Connection,
    source_id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    let row: Option<(String, String, String, String, String, i64, String, String)> = conn
        .query_row(
            "SELECT id, name, platform, command, scope, current_version, created_by, created_at FROM textfsm_templates WHERE id = ?1",
            params![source_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((id, name, platform, command, scope, current_version, created_by, created_at)) = row
    else {
        return Ok(None);
    };
    let _ = id;
    // Name only — the template body is never indexed.
    finish_doc(
        source_id.to_string(),
        source_id,
        "textfsm_template",
        Some(current_version),
        None,
        &name,
        &format!("TextFSM template for {platform} {command} ({scope})"),
        None,
        None,
        Some(created_by),
        Some(platform),
        json!({}).to_string(),
        created_at.clone(),
        created_at,
        schema_version,
    )
    .map(Some)
}

fn build_git_repo(
    conn: &Connection,
    source_id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    // Names only (§9): slug, display name, description, branch/tag
    // names. Never file contents, commit messages or diffs.
    let Some((slug, display, desc, state, ref_names)) = crate::git::search_names(conn, source_id)
    else {
        return Ok(None);
    };
    let (created_at, updated_at): (String, String) = conn
        .query_row(
            "SELECT COALESCE(created_at,''), COALESCE(updated_at,'') FROM git_repos WHERE id=?1",
            params![source_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or_default();
    finish_doc(
        source_id.to_string(),
        source_id,
        "git_repo",
        None,
        Some(slug.clone()),
        &display,
        &format!("{slug} {desc} {ref_names}"),
        Some(state),
        None,
        None,
        Some("git".to_string()),
        json!({}).to_string(),
        created_at,
        updated_at,
        schema_version,
    )
    .map(Some)
}

fn build_sot(
    conn: &Connection,
    record_type: &str,
    source_id: &str,
    schema_version: i64,
) -> Result<Option<SearchDocument>, SearchIndexError> {
    // Names only (sot::search_doc): never custom/observed values,
    // serials, MACs or descriptions.
    let kind = record_type.trim_start_matches("sot_");
    let Some((title, body, status, version, created, updated)) =
        crate::sot::search_doc(conn, kind, source_id)
    else {
        return Ok(None);
    };
    finish_doc(
        source_id.to_string(), source_id, record_type, version, None,
        &title, &body, status, None, None, Some("sot".to_string()),
        json!({}).to_string(), created, updated, schema_version,
    ).map(Some)
}

// ---------------------------------------------------------------------------
// Index writes (single writer: the indexer. Companion + FTS5 rows are
// written in one savepoint transaction so the two can never diverge
// by a partial write.)
// ---------------------------------------------------------------------------

fn in_search_tx<T, F: FnOnce(&Connection) -> Result<T, SearchIndexError>>(
    conn: &Connection,
    f: F,
) -> Result<T, SearchIndexError> {
    conn.execute_batch("SAVEPOINT search_txn")
        .map_err(SearchIndexError::from)?;
    match f(conn) {
        Ok(v) => {
            conn.execute_batch("RELEASE SAVEPOINT search_txn")
                .map_err(SearchIndexError::from)?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn
                .execute_batch("ROLLBACK TO SAVEPOINT search_txn; RELEASE SAVEPOINT search_txn");
            Err(e)
        }
    }
}

/// Version-aware upsert. Returns `Ok(true)` when the document was
/// (re)written, `Ok(false)` when the indexed version is already
/// newer-or-equal (out-of-order redelivery is a no-op). Records
/// without a version column (`user`, `device`, `secret`, `role`)
/// always overwrite — the write is idempotent.
pub fn upsert_document(conn: &Connection, doc: &SearchDocument) -> Result<bool, SearchIndexError> {
    in_search_tx(conn, |conn| {
        let existing: Option<(i64, Option<i64>)> = conn
            .query_row(
                "SELECT id, record_version FROM search_documents WHERE molecule_id = ?1",
                params![doc.molecule_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((old_id, Some(old_version))) = existing {
            if let Some(new_version) = doc.record_version {
                if old_version >= new_version {
                    return Ok(false);
                }
            }
            conn.execute(
                "DELETE FROM search_documents_fts WHERE rowid = ?1",
                params![old_id],
            )?;
            conn.execute(
                "DELETE FROM search_documents WHERE id = ?1",
                params![old_id],
            )?;
        } else if let Some((old_id, None)) = existing {
            conn.execute(
                "DELETE FROM search_documents_fts WHERE rowid = ?1",
                params![old_id],
            )?;
            conn.execute(
                "DELETE FROM search_documents WHERE id = ?1",
                params![old_id],
            )?;
        }
        conn.execute(
            "INSERT INTO search_documents(molecule_id, source_id, record_type, record_version, number, title, body, status, assignee, owner, category, filters_json, created_at, updated_at, indexed_at, schema_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                doc.molecule_id,
                doc.source_id,
                doc.record_type,
                doc.record_version,
                doc.number,
                doc.title,
                doc.body,
                doc.status,
                doc.assignee,
                doc.owner,
                doc.category,
                doc.filters_json,
                doc.created_at,
                doc.updated_at,
                now_str(),
                doc.schema_version,
            ],
        )?;
        let rowid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO search_documents_fts(rowid, title, body, record_type, status, assignee, owner, category) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                rowid,
                doc.title,
                doc.body,
                doc.record_type,
                doc.status,
                doc.assignee,
                doc.owner,
                doc.category,
            ],
        )?;
        Ok(true)
    })
}

/// Remove a document from both tables (companion + FTS5), in one
/// transaction. Missing rows are a no-op.
pub fn delete_document(conn: &Connection, molecule_id: &str) -> Result<(), SearchIndexError> {
    in_search_tx(conn, |conn| {
        let id: Option<i64> = conn
            .query_row(
                "SELECT id FROM search_documents WHERE molecule_id = ?1",
                params![molecule_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = id {
            conn.execute(
                "DELETE FROM search_documents_fts WHERE rowid = ?1",
                params![id],
            )?;
            conn.execute("DELETE FROM search_documents WHERE id = ?1", params![id])?;
        }
        Ok(())
    })
}

/// FTS5 candidate search (provider pre-filter layer): MATCH + the
/// caller's readable record types + companion-table filters.
/// Returns candidates ordered by normalised BM25 rank (best first).
fn search_candidates(
    conn: &Connection,
    parsed: &ParsedQuery,
    record_types: &[String],
    filters: &SearchFilters,
) -> Result<Vec<Candidate>, SearchIndexError> {
    if parsed.match_expr.is_empty() || record_types.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = record_types
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(", ");
    let mut sql = format!(
        "SELECT d.molecule_id, d.record_type, -bm25(search_documents_fts, {BM25_WEIGHTS}) AS rank FROM search_documents_fts JOIN search_documents d ON d.rowid = search_documents_fts.rowid WHERE search_documents_fts MATCH ?1 AND d.record_type IN ({placeholders})"
    );
    let mut args: Vec<String> = vec![parsed.match_expr.clone()];
    for t in record_types {
        args.push(t.clone());
    }
    if let Some(state) = &filters.state {
        sql.push_str(" AND d.status = ?");
        args.push(state.clone());
    }
    if let Some(assignee) = &filters.assignee {
        sql.push_str(" AND d.assignee = ?");
        args.push(assignee.clone());
    }
    if let Some(owner) = &filters.owner {
        sql.push_str(" AND d.owner = ?");
        args.push(owner.clone());
    }
    if let Some(category) = &filters.category {
        sql.push_str(" AND d.category = ?");
        args.push(category.clone());
    }
    if let Some(from) = &filters.date_from {
        sql.push_str(" AND d.created_at >= ?");
        args.push(from.clone());
    }
    if let Some(to) = &filters.date_to {
        sql.push_str(" AND d.created_at <= ?");
        args.push(to.clone());
    }
    sql.push_str(&format!(" ORDER BY rank DESC LIMIT {MAX_CANDIDATES}"));
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(&arg_refs[..], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, f64>(2)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (molecule_id, record_type, rank) = row?;
        out.push(Candidate {
            molecule_id,
            record_type,
            rank,
        });
    }
    Ok(out)
}

/// FTS5 `integrity-check`: returns `Ok` when the table is clean,
/// or the first problem line. (Runs on `search.status` / health /
/// reconcile; corpora are small.)
pub fn fts5_integrity(conn: &Connection) -> Result<(), String> {
    // The FTS5 integrity-check is issued as a special INSERT whose
    // result set carries one row per problem (empty = clean).
    let mut stmt = match conn
        .prepare("INSERT INTO search_documents_fts(search_documents_fts) VALUES('integrity-check')")
    {
        Ok(s) => s,
        Err(e) => return Err(format!("integrity-check failed to run: {e}")),
    };
    let rows = stmt.query_map([], |r| r.get::<_, String>(0));
    match rows {
        Ok(mut rows) => match rows.next() {
            Some(Ok(problem)) => Err(problem),
            Some(Err(e)) => Err(format!("integrity-check read error: {e}")),
            None => Ok(()),
        },
        Err(e) => Err(format!("integrity-check failed: {e}")),
    }
}

fn fts5_health(conn: &Connection) -> Value {
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM search_documents", [], |r| r.get(0))
        .unwrap_or(0);
    match fts5_integrity(conn) {
        Ok(()) => json!({"state": "running", "documents": count, "integrity": "ok"}),
        Err(problem) => json!({"state": "degraded", "documents": count, "integrity": problem}),
    }
}

// ---------------------------------------------------------------------------
// Indexer (consumer `search-indexer`): one event → one index effect.
// ---------------------------------------------------------------------------

/// Map an outbox event to the (record type, source id) it indexes.
/// Returns `None` for event families with no searchable record in
/// v1 (SLA, approvals, catalog, notifications, integrations, sync,
/// login/session AAA events, …) — those deliveries succeed as
/// no-ops, never dead-letter. Verified against the registry:
/// `molecule.security.user_created/updated` and
/// `molecule.security.role_created/updated/deleted` exist (Step 5);
/// `molecule.network.aaa_client_changed` exists and IS emitted by
/// the client add/update/disable/rotate paths; secrets emit
/// `molecule.security.secret_created/deleted`. There is NO
/// `molecule.security.user_deleted` event (no `users.delete`
/// method exists) — user removal cannot happen, so no tombstone
/// path is needed for users.
fn route_event(row: &OutboxRow) -> Option<(&'static str, String)> {
    let entity_id = row.entity_id.clone();
    match row.entity_type.as_str() {
        "incident" => Some(("incident", entity_id)),
        "change" => Some(("change", entity_id)),
        "problem" => Some(("problem", entity_id)),
        "request" => Some(("request", entity_id)),
        "ci" => Some(("cmdb", entity_id)),
        "knowledge" => Some(("knowledge", entity_id)),
        "user" => Some(("user", entity_id)),
        "role" => Some(("role", entity_id)),
        "secret" => Some(("secret", entity_id)),
        "aaa-client" => Some(("device", entity_id)),
        "git_repo" => Some(("git_repo", entity_id)),
        "sot_site" => Some(("sot_site", entity_id)),
        "sot_device" => Some(("sot_device", entity_id)),
        "sot_interface" => Some(("sot_interface", entity_id)),
        "sot_prefix" => Some(("sot_prefix", entity_id)),
        "sot_ip" => Some(("sot_ip", entity_id)),
        "sot_vlan" => Some(("sot_vlan", entity_id)),
        "sot_vrf" => Some(("sot_vrf", entity_id)),
        _ => None,
    }
}

/// Apply one outbox event to the index. Re-fetches the authoritative
/// record (never trusts the payload); a missing or soft-deleted
/// record removes the index row. Redaction failure is terminal;
/// database errors are retryable. Called by the dispatcher's
/// `search-indexer` delivery arm. Step 11: the FTS5 write is
/// mirrored to ES (dual-write); the ES last-indexed event id is
/// advanced only when the mirror effect is provably in place.
pub fn apply_event(engine: &Engine, row: &OutboxRow) -> Result<(), SearchIndexError> {
    let Some((record_type, source_id)) = route_event(row) else {
        return Ok(());
    };
    apply_record(engine, record_type, &source_id)?;
    set_last_indexed_event(&engine.conn, &row.event_id)?;
    let _ = crate::elasticsearch::sync_event_indexed(
        &engine.conn,
        &row.event_id,
        record_type,
        &source_id,
    );
    Ok(())
}

/// Index (or de-index) one record by re-fetching it. Shared by the
/// event path, the audit sweep, the backfill, reindex, and
/// reconcile — there is exactly one indexing path. Step 11: every
/// FTS5 write is mirrored to ES when configured (dual-write, D-10);
/// an ES failure queues the document for the bounded drain and
/// never fails this call.
pub fn apply_record(
    engine: &Engine,
    record_type: &str,
    source_id: &str,
) -> Result<bool, SearchIndexError> {
    let conn = &engine.conn;
    match build_document(conn, record_type, source_id)? {
        Some(doc) => {
            let written = active_provider().index_document(engine, &doc)?;
            if crate::elasticsearch::es_configured(conn) {
                let _ = ElasticsearchProvider.index_document(engine, &doc)?;
            }
            Ok(written)
        }
        None => {
            // Gone or soft-deleted: remove whatever the index holds.
            // The molecule_id for a gone record is derived from the
            // source id where they coincide, else looked up by
            // source_id in the companion table. The record version
            // is read BEFORE the FTS5 delete — the ES mirror needs
            // it for the version guard (a stale delete must not
            // remove a newer indexed version).
            let molecule_ids: Vec<(String, Option<i64>)> = {
                let mut stmt = conn.prepare(
                    "SELECT molecule_id, record_version FROM search_documents WHERE source_id = ?1 AND record_type = ?2",
                )?;
                let rows = stmt.query_map(params![source_id, record_type], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
                })?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                out
            };
            for (molecule_id, version) in molecule_ids {
                active_provider().delete_document(engine, &molecule_id, version)?;
                if crate::elasticsearch::es_configured(conn) {
                    let _ = crate::elasticsearch::mirror_delete(
                        engine,
                        &molecule_id,
                        record_type,
                        version,
                    )?;
                }
            }
            Ok(false)
        }
    }
}

/// Pending search-consumer events (the `lag` signal): deliveries
/// for `search-indexer` in `pending` or `failed` status.
/// Pending search work ("lag"): outbox events with no `dispatched`
/// `search-indexer` delivery yet. (The delivery success status is
/// `dispatched`, not `delivered` — see `dispatch_events`.) This
/// counts from the outbox, not from the deliveries table —
/// deliveries are created lazily by the dispatcher, so counting
/// deliveries alone reports lag 0 for events that were emitted but
/// never dispatched. A dead-lettered event stays counted: its
/// record is genuinely missing from the index, and the lag makes
/// that visible instead of hiding it.
pub fn pending_search_events(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM itsm_outbox o WHERE NOT EXISTS (SELECT 1 FROM event_deliveries d WHERE d.event_id = o.event_id AND d.consumer = 'search-indexer' AND d.status = 'dispatched')",
        [],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

fn set_last_indexed_event(conn: &Connection, event_id: &str) -> Result<(), SearchIndexError> {
    conn.execute(
        "UPDATE search_index_state SET last_indexed_event_id = ?1, updated_at = ?2 WHERE id = 'search-indexer'",
        params![event_id, now_str()],
    )?;
    Ok(())
}

fn get_index_state(
    conn: &Connection,
) -> Result<(Option<String>, i64, i64, i64, i64, Option<String>), SearchIndexError> {
    let row: Option<(Option<String>, i64, i64, i64, i64, Option<String>)> = conn
        .query_row(
            "SELECT last_indexed_event_id, last_audit_rowid, backfill_done, backfill_total, backfill_indexed, last_reconcile_json FROM search_index_state WHERE id = 'search-indexer'",
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    Ok(row.unwrap_or((None, 0, 0, 0, 0, None)))
}

// ---------------------------------------------------------------------------
// Catch-up: bounded synchronous freshness for `search.query`.
// ---------------------------------------------------------------------------

/// Run the bounded catch-up: (1) dispatch pending search-indexer
/// deliveries (cap [`SEARCH_CATCHUP_CAP`], same delivery-status
/// transitions as `itsm.outbox.dispatch`, no audit row — a query
/// must not flood the audit log); (2) sweep new audit rows into
/// the index (audit has no events — documented deviation); (3)
/// backfill unindexed domain records in ID order, one batch per
/// call, until complete; (4) Step 11: drain the ES pending queue
/// (bounded, [`ES_DRAIN_CAP`]) so a recovered cluster catches up
/// on the next query. Returns the remaining FTS5 lag afterwards.
pub fn catch_up(engine: &Engine) -> Result<i64, ApiError> {
    catch_up_budget(
        engine,
        SEARCH_CATCHUP_CAP,
        SEARCH_AUDIT_SWEEP_CAP,
        SEARCH_BACKFILL_BATCH,
        crate::elasticsearch::ES_DRAIN_CAP,
        SEARCH_QUERY_BUDGET_MS,
    )
}

/// Small, deadline-bounded drain for `search.status` polls (#79).
/// No ES pending-queue drain here: status must never do network
/// work beyond at most one short-timeout mirror attempt inside a
/// delivery, and the circuit breaker queues the rest.
pub fn catch_up_status(engine: &Engine) -> Result<i64, ApiError> {
    catch_up_budget(
        engine,
        SEARCH_STATUS_DRAIN_CAP,
        SEARCH_STATUS_DRAIN_CAP,
        SEARCH_STATUS_DRAIN_CAP,
        0,
        SEARCH_STATUS_BUDGET_MS,
    )
}

fn catch_up_budget(
    engine: &Engine,
    dispatch_cap: i64,
    audit_cap: i64,
    backfill_cap: i64,
    es_drain_cap: i64,
    budget_ms: u64,
) -> Result<i64, ApiError> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(budget_ms);
    // One transaction for the whole drain when ES is not configured
    // (no network inside): per-document savepoints nest, and we pay
    // one fsync instead of one per record — the slow-disk wedge.
    let wrap_tx = !crate::elasticsearch::es_configured(&engine.conn)
        && engine.conn.is_autocommit();
    if wrap_tx {
        let _ = engine.conn.execute_batch("BEGIN IMMEDIATE");
    }
    let result = (|| -> Result<(), ApiError> {
        crate::events::dispatch_for_consumer_deadline(
            engine,
            dispatch_cap,
            CONSUMER_SEARCH_INDEXER,
            deadline,
        )?;
        if std::time::Instant::now() < deadline {
            sweep_audit(engine, audit_cap, deadline)?;
        }
        if std::time::Instant::now() < deadline {
            backfill_batch(engine, backfill_cap, deadline)?;
        }
        Ok(())
    })();
    if wrap_tx {
        let _ = engine.conn.execute_batch(if result.is_ok() {
            "COMMIT"
        } else {
            "ROLLBACK"
        });
    }
    result?;
    if es_drain_cap > 0
        && std::time::Instant::now() < deadline
        && crate::elasticsearch::es_configured(&engine.conn)
    {
        let _ = crate::elasticsearch::drain_pending_deadline(
            engine,
            es_drain_cap,
            Some(deadline),
        );
    }
    Ok(pending_search_events(&engine.conn))
}

/// Index audit rows with `rowid` greater than the last swept rowid.
/// Audit is append-only, so a high-water mark is exact. Only
/// action/actor/record reference are indexed (see `build_audit`).
fn sweep_audit(engine: &Engine, cap: i64, deadline: std::time::Instant) -> Result<i64, SearchIndexError> {
    let conn = &engine.conn;
    let (_, last_rowid, _, _, _, _) = get_index_state(conn)?;
    let ids: Vec<(i64, String)> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT rowid, id FROM audit WHERE rowid > ?1 ORDER BY rowid ASC LIMIT {cap}"
        ))?;
        let rows = stmt.query_map(params![last_rowid], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        out
    };
    let mut last = last_rowid;
    for (rowid, id) in &ids {
        if std::time::Instant::now() >= deadline {
            break;
        }
        // Audit text is engine-generated (action/actor/resource);
        // redaction still runs inside build_document.
        let _ = apply_record(engine, "audit", id)?;
        last = *rowid;
    }
    if last != last_rowid {
        conn.execute(
            "UPDATE search_index_state SET last_audit_rowid = ?1, updated_at = ?2 WHERE id = 'search-indexer'",
            params![last, now_str()],
        )?;
    }
    Ok(ids.len() as i64)
}

/// Total domain records that the backfill must cover (all
/// non-deleted records of every indexed type, plus users / roles /
/// clients / secrets / audit rows).
fn backfill_total(conn: &Connection) -> Result<i64, SearchIndexError> {
    let count =
        |sql: &str| -> Result<i64, SearchIndexError> { Ok(conn.query_row(sql, [], |r| r.get(0))?) };
    let mut total = 0;
    total += count("SELECT COUNT(*) FROM itsm_incidents WHERE deleted_at IS NULL")?;
    total += count("SELECT COUNT(*) FROM itsm_changes WHERE deleted_at IS NULL")?;
    total += count("SELECT COUNT(*) FROM itsm_problems WHERE deleted_at IS NULL")?;
    total += count("SELECT COUNT(*) FROM itsm_requests WHERE deleted_at IS NULL")?;
    total += count("SELECT COUNT(*) FROM itsm_cmdb_cis WHERE deleted_at IS NULL")?;
    total += count("SELECT COUNT(*) FROM itsm_knowledge_articles WHERE deleted_at IS NULL")?;
    total += count("SELECT COUNT(*) FROM users")?;
    total += count("SELECT COUNT(*) FROM roles")?;
    total += count("SELECT COUNT(*) FROM clients")?;
    total += count("SELECT COUNT(*) FROM secrets")?;
    total += count("SELECT COUNT(*) FROM audit")?;
    total += count("SELECT COUNT(*) FROM check_packs")?;
    total += count("SELECT COUNT(*) FROM check_runs")?;
    total += count("SELECT COUNT(*) FROM textfsm_templates")?;
    total += count("SELECT COUNT(*) FROM git_repos WHERE state != 'quarantined'")?;
    for t in ["sot_sites","sot_devices","sot_interfaces","sot_prefixes","sot_ip_addresses","sot_vlans","sot_vrfs"] {
        total += count(&format!("SELECT COUNT(*) FROM {t}"))?;
    }
    Ok(total)
}

/// One backfill batch: index domain records in ID order through the
/// same normalise/redact path as events. Progress is recorded in
/// `search_index_state` so health can report it and a later call
/// resumes where this one stopped. The backfill is idempotent (it
/// re-indexes through `apply_record`, which is version-aware), so
/// re-running it after an interruption is safe.
fn backfill_batch(engine: &Engine, batch: i64, deadline: std::time::Instant) -> Result<i64, SearchIndexError> {
    let conn = &engine.conn;
    let (_, _, done, total, _, _) = get_index_state(conn)?;
    if done != 0 {
        return Ok(0);
    }
    let total = if total == 0 {
        let t = backfill_total(conn)?;
        conn.execute(
            "UPDATE search_index_state SET backfill_total = ?1, updated_at = ?2 WHERE id = 'search-indexer'",
            params![t, now_str()],
        )?;
        t
    } else {
        total
    };
    // The backfill walks the companion table's complement: records
    // with no search_documents row yet, oldest first, across all
    // types. One UNION query keeps the batch bounded and ordered.
    let sql = format!("{} ORDER BY 1, 2 LIMIT {batch}", backfill_union_sql());
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut pending: Vec<(String, String)> = Vec::new();
    for r in rows {
        pending.push(r?);
    }
    let n = pending.len() as i64;
    for (record_type, source_id) in &pending {
        if std::time::Instant::now() >= deadline {
            break;
        }
        // A redaction failure on one backfill record must not abort
        // the whole backfill: skip it (it stays unindexed and visible
        // as drift in reconcile) and continue. The failure is
        // recorded only as a count — never with record content.
        if let Err(e) = apply_record(engine, record_type, source_id) {
            let _ = e;
            continue;
        }
    }
    // Progress is measured against what is LEFT, not against the
    // rows this batch happened to touch: records indexed by the
    // event path in the same catch-up are not in this batch, so
    // `indexed + n` undercounts and backfill would never report
    // done. (Defect found by the Step 6 integration tests.)
    let remaining: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM ({})", backfill_union_sql()),
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let indexed = (total - remaining).max(0);
    let finished = remaining == 0;
    conn.execute(
        "UPDATE search_index_state SET backfill_indexed = ?1, backfill_done = ?2, updated_at = ?3 WHERE id = 'search-indexer'",
        params![indexed, if finished { 1 } else { 0 }, now_str()],
    )?;
    Ok(n)
}

/// The backfill's complement query: every live domain record with
/// no `search_documents` row yet. (No ORDER BY / LIMIT: the batch
/// and the remaining-count both build on it.)
fn backfill_union_sql() -> String {
    "SELECT 'incident' AS rt, id FROM itsm_incidents WHERE deleted_at IS NULL AND number NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'incident') \
     UNION ALL SELECT 'change', id FROM itsm_changes WHERE deleted_at IS NULL AND number NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'change') \
     UNION ALL SELECT 'problem', id FROM itsm_problems WHERE deleted_at IS NULL AND number NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'problem') \
     UNION ALL SELECT 'request', id FROM itsm_requests WHERE deleted_at IS NULL AND number NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'request') \
     UNION ALL SELECT 'cmdb', id FROM itsm_cmdb_cis WHERE deleted_at IS NULL AND number NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'cmdb') \
     UNION ALL SELECT 'knowledge', id FROM itsm_knowledge_articles WHERE deleted_at IS NULL AND number NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'knowledge') \
     UNION ALL SELECT 'audit', id FROM audit WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'audit') \
     UNION ALL SELECT 'user', username FROM users WHERE username NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'user') \
     UNION ALL SELECT 'device', id FROM clients WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'device') \
     UNION ALL SELECT 'secret', id FROM secrets WHERE name NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'secret') \
     UNION ALL SELECT 'role', name FROM roles WHERE name NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'role') \
     UNION ALL SELECT 'check_pack', id FROM check_packs WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'check_pack') \
     UNION ALL SELECT 'check_run', id FROM check_runs WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'check_run') \
     UNION ALL SELECT 'textfsm_template', id FROM textfsm_templates WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'textfsm_template') \
     UNION ALL SELECT 'git_repo', id FROM git_repos WHERE state != 'quarantined' AND id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'git_repo') \
     UNION ALL SELECT 'sot_site', id FROM sot_sites WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'sot_site') \
     UNION ALL SELECT 'sot_device', id FROM sot_devices WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'sot_device') \
     UNION ALL SELECT 'sot_interface', id FROM sot_interfaces WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'sot_interface') \
     UNION ALL SELECT 'sot_prefix', id FROM sot_prefixes WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'sot_prefix') \
     UNION ALL SELECT 'sot_ip', id FROM sot_ip_addresses WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'sot_ip') \
     UNION ALL SELECT 'sot_vlan', id FROM sot_vlans WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'sot_vlan') \
     UNION ALL SELECT 'sot_vrf', id FROM sot_vrfs WHERE id NOT IN (SELECT molecule_id FROM search_documents WHERE record_type = 'sot_vrf')"
        .to_string()
}

/// Backfill progress for health/status: (done, indexed, total).
pub fn backfill_progress(conn: &Connection) -> (bool, i64, i64) {
    match get_index_state(conn) {
        Ok((_, _, done, total, indexed, _)) => (done != 0, indexed, total),
        Err(_) => (false, 0, 0),
    }
}

// ---------------------------------------------------------------------------
// Snippets — built from the re-fetched record's permitted fields
// only (the rebuilt document, already redacted), never from raw
// index content. Bounded length; HTML-escaped for display.
// ---------------------------------------------------------------------------

/// Escape text for display (snippets are rendered as text, never
/// HTML — this is defence in depth for any consumer that does
/// inject them into markup).
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Build a snippet from a document's title + body: the window
/// around the first occurrence of any query term, bounded to
/// [`SNIPPET_MAX_CHARS`] characters, HTML-escaped. Falls back to
/// the start of the body (or the title) when no term occurs in the
/// re-fetched text (e.g. the match was on a filter field).
pub fn build_snippet(doc: &SearchDocument, terms: &[String]) -> String {
    let haystack = format!("{} {}", doc.title, doc.body);
    let lower = haystack.to_lowercase();
    let mut start = 0usize;
    for term in terms {
        if term.len() < 2 {
            continue;
        }
        if let Some(pos) = lower.find(term.as_str()) {
            start = pos.saturating_sub(40);
            break;
        }
    }
    // Snap the window start to a char boundary, then to a word
    // boundary when cheap.
    while start > 0 && !haystack.is_char_boundary(start) {
        start += 1;
    }
    let mut end = start;
    for (count, (idx, _)) in haystack[start..].char_indices().enumerate() {
        if count >= SNIPPET_MAX_CHARS {
            break;
        }
        end = start + idx;
    }
    if end < haystack.len() {
        // Extend to the end of the current char.
        let mut e = end;
        while e < haystack.len() && !haystack.is_char_boundary(e) {
            e += 1;
        }
        end = e;
    } else {
        end = haystack.len();
    }
    // Trim to a word boundary at the end when the window was cut.
    let mut text: String = haystack[start..end].chars().collect();
    if end < haystack.len() {
        if let Some(space) = text.rfind(' ') {
            text.truncate(space);
        }
        text.push('…');
    }
    if start > 0 {
        text = format!("…{text}");
    }
    escape_html(text.trim())
}

// ---------------------------------------------------------------------------
// Handlers (apiVersion 1, additive)
// ---------------------------------------------------------------------------

fn p_opt_string_array(params: &Value, key: &str) -> Option<Vec<String>> {
    params.get(key).and_then(|v| v.as_array()).map(|a| {
        a.iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect()
    })
}

fn read_types_for(ctx: &SessionCtx, requested: Option<Vec<String>>) -> Vec<String> {
    let wanted: Vec<String> = match requested {
        Some(list) => list
            .into_iter()
            .filter(|t| RECORD_TYPES.contains(&t.as_str()))
            .collect(),
        None => RECORD_TYPES.iter().map(|s| s.to_string()).collect(),
    };
    wanted.into_iter().filter(|t| can_read(ctx, t)).collect()
}

/// `search.query` — permission-aware global search. Any signed-in
/// caller may call it; the engine returns only record types the
/// caller may read, and only records that re-fetch + revalidate.
/// A bounded catch-up runs first; the remaining `lag` is reported.
pub fn search_query(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "search.query", None)?;
    // An empty/missing query is a valid query with no results (not
    // a validation error): the catch-up still runs so lag is fresh.
    let query_raw = params
        .get("query")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let requested = p_opt_string_array(params, "recordTypes");
    let filters = SearchFilters {
        state: p_opt_str(params, "state").map(|s| s.to_string()),
        assignee: p_opt_str(params, "assignee").map(|s| s.to_string()),
        owner: p_opt_str(params, "owner").map(|s| s.to_string()),
        category: p_opt_str(params, "category").map(|s| s.to_string()),
        date_from: p_opt_str(params, "dateFrom").map(|s| s.to_string()),
        date_to: p_opt_str(params, "dateTo").map(|s| s.to_string()),
    };
    let limit = p_opt_i64(params, "limit").unwrap_or(20).clamp(1, 100);
    let offset = p_opt_i64(params, "offset").unwrap_or(0).max(0);

    // Bounded synchronous catch-up first (freshness is visible via
    // `lag`, never hidden). The query string itself is never logged.
    let lag = catch_up(engine)?;

    let parsed = build_match_query(&query_raw);
    // Step 11 provider routing (D-10): ES primary when configured;
    // on ANY ES failure fall back to FTS5 with the visible notice —
    // never serve stale ES results as current (there is no ES
    // result cache anywhere, and every candidate is re-fetched +
    // permission-revalidated below either way). When ES is not
    // configured, FTS5 is simply the provider, not a fallback.
    let mut provider = "fts5";
    let mut degraded = false;
    let mut degradation_notice: Option<String> = None;
    let mut es_candidates: Option<Vec<Candidate>> = None;
    match crate::elasticsearch::client_for_query(engine) {
        crate::elasticsearch::EsQueryState::NotConfigured => {}
        crate::elasticsearch::EsQueryState::Unavailable(reason) => {
            degraded = true;
            degradation_notice = Some(crate::elasticsearch::ES_DEGRADED_NOTICE.to_string());
            let _ = reason;
        }
        crate::elasticsearch::EsQueryState::Available(client) => {
            let readable_probe = read_types_for(&ctx, requested.clone());
            match client.search(&parsed, &readable_probe, &filters, MAX_CANDIDATES as usize) {
                Ok(candidates) => {
                    crate::elasticsearch::note_query_success(&engine.conn);
                    provider = "elasticsearch";
                    es_candidates = Some(candidates);
                }
                Err(e) => {
                    degradation_notice = Some(crate::elasticsearch::note_query_failure(
                        &engine.conn,
                        &e.message(),
                    ));
                    degraded = true;
                }
            }
        }
    }
    if parsed.match_expr.is_empty() {
        return Ok(json!({
            "results": [],
            "total": 0,
            "lag": lag,
            "provider": provider,
            "degraded": degraded,
            "degradationNotice": degradation_notice,
        }));
    }
    let readable = read_types_for(&ctx, requested);
    let candidates = match es_candidates {
        Some(candidates) => candidates,
        None => active_provider().search_candidates(engine, &parsed, &readable, &filters)?,
    };
    // Layer 2 (re-fetch) + layer 3 (permission revalidation):
    // rebuild each candidate from the authoritative record and
    // re-check the caller's permission with the same check as a
    // direct read. Failures drop SILENTLY (no hidden-result counts).
    let mut visible: Vec<Value> = Vec::new();
    for candidate in candidates {
        if !can_read(&ctx, &candidate.record_type) {
            continue;
        }
        let source_id = match engine.conn.query_row(
            "SELECT source_id FROM search_documents WHERE molecule_id = ?1",
            params![candidate.molecule_id],
            |r| r.get::<_, String>(0),
        ) {
            Ok(id) => id,
            Err(_) => continue,
        };
        let doc = match build_document(&engine.conn, &candidate.record_type, &source_id) {
            Ok(Some(doc)) => doc,
            // Gone / soft-deleted / redaction failure on re-fetch:
            // drop silently; the indexer removes/repairs the row
            // on its next pass.
            _ => continue,
        };
        // The re-fetched version must match the indexed version;
        // otherwise the candidate is stale and is dropped (the
        // catch-up normally prevents this; the check is the guard).
        let indexed_version: Option<Option<i64>> = engine
            .conn
            .query_row(
                "SELECT record_version FROM search_documents WHERE molecule_id = ?1",
                params![candidate.molecule_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        if let (Some(Some(indexed)), Some(current)) = (indexed_version, doc.record_version) {
            if indexed != current {
                continue;
            }
        }
        let snippet = build_snippet(&doc, &parsed.terms);
        visible.push(json!({
            "recordType": doc.record_type,
            "recordId": doc.source_id,
            "number": doc.number,
            "title": doc.title,
            "snippet": snippet,
            "state": doc.status,
            "rank": (candidate.rank * 10000.0).round() / 10000.0,
            "updatedAt": doc.updated_at,
        }));
    }
    let total = visible.len() as i64;
    let page: Vec<Value> = visible
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect();
    Ok(json!({
        "results": page,
        "total": total,
        "lag": lag,
        "provider": provider,
        "degraded": degraded,
        "degradationNotice": degradation_notice,
    }))
}

/// Per-type index counts (companion table, the source of truth for
/// "what is indexed").
fn index_counts(conn: &Connection) -> Map<String, Value> {
    let mut counts = Map::new();
    for record_type in RECORD_TYPES {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM search_documents WHERE record_type = ?1",
                params![record_type],
                |r| r.get(0),
            )
            .unwrap_or(0);
        counts.insert(record_type.to_string(), json!(n));
    }
    counts
}

/// `search.status` — provider, Elasticsearch honesty, counts, lag,
/// integrity, schema + mapping versions. Any signed-in caller may
/// call it; counts for record types the caller may NOT read are
/// `null` (a count would otherwise leak the existence of records).
pub fn search_status(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "search.status", None)?;
    // #79: status is what the shell badge and Search Index page
    // poll, but it never drained the indexer — lag ("Degraded —
    // N behind") persisted until someone ran a search. Drain the
    // same bounded catch-up `search.query` runs, then report the
    // remaining lag honestly. A catch-up failure must not fail the
    // status read itself; the lag number shows it.
    let _ = catch_up_status(engine);
    let counts_all = index_counts(&engine.conn);
    let mut counts = Map::new();
    for record_type in RECORD_TYPES {
        let value = if can_read(&ctx, record_type) {
            counts_all.get(*record_type).cloned().unwrap_or(json!(0))
        } else {
            Value::Null
        };
        counts.insert(record_type.to_string(), value);
    }
    let (last_event, _, backfill_done, backfill_total, backfill_indexed, _) =
        get_index_state(&engine.conn).unwrap_or((None, 0, 0, 0, 0, None));
    let lag = pending_search_events(&engine.conn);
    let integrity = match fts5_integrity(&engine.conn) {
        Ok(()) => "ok".to_string(),
        Err(problem) => format!("failed: {problem}"),
    };
    let schema_version: Option<i64> = engine
        .conn
        .query_row(
            "SELECT schema_version FROM search_schema_versions WHERE provider = 'fts5'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .flatten();
    let mut mapping_versions = Map::new();
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT record_type, mapping_version FROM search_mappings ORDER BY record_type ASC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map_err(ApiError::from)?;
    for row in rows {
        let (record_type, version) = row.map_err(ApiError::from)?;
        mapping_versions.insert(record_type, json!(version));
    }
    // Rows on an old mapping version are a visible drift signal.
    let stale_mappings: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM search_documents d JOIN search_mappings m ON m.record_type = d.record_type WHERE d.schema_version != m.mapping_version",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    // Step 11 (D-10): searches degrade to FTS5 exactly when ES is
    // configured but unavailable. `search.query` reports the same
    // flag per call; this is the standing state.
    let es_health = elasticsearch_health(&engine.conn);
    let es_degraded = es_health["state"].as_str() == Some("unavailable");
    Ok(json!({
        "provider": active_provider().provider_id(),
        "capabilities": active_provider().capabilities(),
        "elasticsearch": es_health,
        "counts": counts,
        "lastIndexedEventId": last_event,
        "pendingEvents": lag,
        "lag": lag,
        "integrity": integrity,
        "schemaVersion": schema_version,
        "schemaCurrent": schema_version == Some(FTS_SCHEMA_VERSION),
        "redactionVersion": REDACTION_VERSION,
        "sqliteVersion": sqlite_version(&engine.conn),
        "mappingVersions": mapping_versions,
        "backfill": {"done": backfill_done != 0, "indexed": backfill_indexed, "total": backfill_total},
        "staleMappingRows": stale_mappings,
        "degraded": es_degraded,
        "degradationNotice": if es_degraded { Some(crate::elasticsearch::ES_DEGRADED_NOTICE) } else { None },
    }))
}

/// All authoritative records of one type (source ids, in ID order)
/// — the reindex / reconcile enumeration. `None` = every type.
/// Shared with the Step 11 ES rebuild/reconcile (same enumeration,
/// same source of truth).
pub(crate) fn authoritative_ids(
    conn: &Connection,
    record_type: Option<&str>,
) -> Result<Vec<(String, String)>, SearchIndexError> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut push = |conn: &Connection, rt: &str, sql: &str| -> Result<(), SearchIndexError> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for r in rows {
            out.push((rt.to_string(), r?));
        }
        Ok(())
    };
    let want = |rt: &str| record_type.map(|t| t == rt).unwrap_or(true);
    if want("incident") {
        push(
            conn,
            "incident",
            "SELECT id FROM itsm_incidents WHERE deleted_at IS NULL ORDER BY id ASC",
        )?;
    }
    if want("change") {
        push(
            conn,
            "change",
            "SELECT id FROM itsm_changes WHERE deleted_at IS NULL ORDER BY id ASC",
        )?;
    }
    if want("problem") {
        push(
            conn,
            "problem",
            "SELECT id FROM itsm_problems WHERE deleted_at IS NULL ORDER BY id ASC",
        )?;
    }
    if want("request") {
        push(
            conn,
            "request",
            "SELECT id FROM itsm_requests WHERE deleted_at IS NULL ORDER BY id ASC",
        )?;
    }
    if want("cmdb") {
        push(
            conn,
            "cmdb",
            "SELECT id FROM itsm_cmdb_cis WHERE deleted_at IS NULL ORDER BY id ASC",
        )?;
    }
    if want("knowledge") {
        push(
            conn,
            "knowledge",
            "SELECT id FROM itsm_knowledge_articles WHERE deleted_at IS NULL ORDER BY id ASC",
        )?;
    }
    if want("audit") {
        push(conn, "audit", "SELECT id FROM audit ORDER BY rowid ASC")?;
    }
    if want("user") {
        push(
            conn,
            "user",
            "SELECT username FROM users ORDER BY username ASC",
        )?;
    }
    if want("device") {
        push(conn, "device", "SELECT id FROM clients ORDER BY id ASC")?;
    }
    if want("secret") {
        push(conn, "secret", "SELECT id FROM secrets ORDER BY id ASC")?;
    }
    if want("role") {
        push(conn, "role", "SELECT name FROM roles ORDER BY name ASC")?;
    }
    if want("check_pack") {
        push(
            conn,
            "check_pack",
            "SELECT id FROM check_packs ORDER BY id ASC",
        )?;
    }
    if want("check_run") {
        push(
            conn,
            "check_run",
            "SELECT id FROM check_runs ORDER BY id ASC",
        )?;
    }
    if want("textfsm_template") {
        push(
            conn,
            "textfsm_template",
            "SELECT id FROM textfsm_templates ORDER BY id ASC",
        )?;
    }
    if want("git_repo") {
        push(
            conn,
            "git_repo",
            "SELECT id FROM git_repos WHERE state != 'quarantined' ORDER BY id ASC",
        )?;
    }
    for (rt, table) in [("sot_site","sot_sites"),("sot_device","sot_devices"),("sot_interface","sot_interfaces"),("sot_prefix","sot_prefixes"),("sot_ip","sot_ip_addresses"),("sot_vlan","sot_vlans"),("sot_vrf","sot_vrfs")] {
        if want(rt) {
            push(conn, rt, &format!("SELECT id FROM {table} ORDER BY id ASC"))?;
        }
    }
    Ok(out)
}

/// `search.reindex` — audited, `search:admin`-gated full reindex
/// (per provider and optionally per record type), resumable, and
/// verified by a post-rebuild drift check before completion.
///
/// #79: this used to rebuild the WHOLE corpus synchronously in one
/// RPC (delete all, re-index every record with a commit per
/// document, then reconcile + verify each rebuilding every document
/// again, then FTS5 OPTIMIZE). The engine serves RPCs
/// single-threaded, so one reindex wedged every other call for its
/// whole duration — and with Elasticsearch configured but down,
/// each document additionally paid a network timeout in the mirror
/// path, turning 668 audit documents into an apparent hang.
///
/// Now each call processes at most [`SEARCH_REINDEX_CHUNK`] records
/// in one transaction and returns `status: "running"` with
/// `remaining > 0`; the caller repeats the call (the UI loops) and
/// other RPCs interleave between chunks. Progress (cursor +
/// cumulative counts) is recorded in
/// `search_index_state.reindex_state_json`; the cursor is the last
/// processed (record type, source id) in enumeration order, so
/// resume is exact across types. The final chunk verifies drift by
/// set difference (authoritative ids vs indexed ids) — no document
/// rebuilds — and only then marks completion.
pub fn search_reindex(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "search.reindex", Some(PERM_SEARCH_ADMIN))?;
    let record_type = p_opt_str(params, "recordType").map(|s| s.to_string());
    if let Some(t) = &record_type {
        if !RECORD_TYPES.contains(&t.as_str()) {
            return Err(ApiError::validation(format!("Unknown record type: {t}")));
        }
    }
    let chunk = p_opt_i64(params, "chunkSize")
        .unwrap_or(SEARCH_REINDEX_CHUNK)
        .clamp(1, SEARCH_REINDEX_CHUNK);
    let started = std::time::Instant::now();
    let scope_key = record_type.as_deref().unwrap_or("__all__").to_string();

    // Resume state for this scope, if a previous chunk stopped
    // mid-way. A different scope (or a completed run) starts fresh:
    // the scope's index rows are cleared on the first chunk so a
    // re-run cannot leave stale rows behind.
    let prior: Option<Value> = engine
        .conn
        .query_row(
            "SELECT reindex_state_json FROM search_index_state WHERE id = 'search-indexer'",
            [],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok());
    let resuming = prior.as_ref().is_some_and(|v| {
        v.get("scope").and_then(|x| x.as_str()) == Some(scope_key.as_str())
            && v.get("status").and_then(|x| x.as_str()) == Some("running")
    });
    let (mut indexed, mut skipped, cursor) = if resuming {
        let v = prior.as_ref().unwrap();
        (
            v.get("indexed").and_then(|x| x.as_i64()).unwrap_or(0),
            v.get("skipped").and_then(|x| x.as_i64()).unwrap_or(0),
            match (
                v.get("lastRecordType").and_then(|x| x.as_str()),
                v.get("lastSourceId").and_then(|x| x.as_str()),
            ) {
                (Some(rt), Some(id)) => Some((rt.to_string(), id.to_string())),
                _ => None,
            },
        )
    } else {
        (0, 0, None)
    };

    let ids = authoritative_ids(&engine.conn, record_type.as_deref()).map_err(ApiError::from)?;
    let total = ids.len() as i64;
    // Position after the cursor in enumeration order. If the cursor
    // record vanished mid-reindex, restart the scope rather than
    // silently skipping records.
    let start_at = match &cursor {
        None => 0,
        Some((rt, id)) => match ids.iter().position(|(t, s)| t == rt && s == id) {
            Some(pos) => pos + 1,
            None => {
                indexed = 0;
                skipped = 0;
                0
            }
        },
    };
    let fresh = start_at == 0 && !resuming || (cursor.is_some() && start_at == 0);
    let end_at = (start_at + chunk as usize).min(ids.len());
    let batch = &ids[start_at..end_at];
    let remaining = (ids.len() - end_at) as i64;
    let mut last: Option<(String, String)> = cursor.clone();

    // One transaction per chunk: per-document savepoints nest inside
    // it, so a chunk costs one commit/fsync, not one per document.
    engine
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(ApiError::from)?;
    let chunk_result = (|| -> Result<(), ApiError> {
        if fresh {
            match &record_type {
                Some(t) => {
                    engine
                        .conn
                        .execute(
                            "DELETE FROM search_documents_fts WHERE rowid IN (SELECT id FROM search_documents WHERE record_type = ?1)",
                            params![t],
                        )
                        .map_err(ApiError::from)?;
                    engine
                        .conn
                        .execute(
                            "DELETE FROM search_documents WHERE record_type = ?1",
                            params![t],
                        )
                        .map_err(ApiError::from)?;
                }
                None => {
                    engine
                        .conn
                        .execute("DELETE FROM search_documents_fts", [])
                        .map_err(ApiError::from)?;
                    engine
                        .conn
                        .execute("DELETE FROM search_documents", [])
                        .map_err(ApiError::from)?;
                }
            }
        }
        for (rt, source_id) in batch {
            match apply_record(engine, rt, source_id) {
                Ok(_) => indexed += 1,
                Err(e) => {
                    // A redaction failure (terminal) or persistent DB
                    // error on one record must not abort the rebuild:
                    // the record stays unindexed and the final drift
                    // check reports it. Only id/type/reason recorded.
                    skipped += 1;
                    let _ = engine.audit(
                        &ctx.username,
                        "search.reindex.skip",
                        source_id,
                        "failure",
                        &format!("record type {rt}: {}", e.message()),
                    );
                }
            }
            last = Some((rt.clone(), source_id.clone()));
        }
        let state = json!({
            "scope": scope_key,
            "recordType": record_type,
            "status": if remaining > 0 { "running" } else { "verifying" },
            "lastRecordType": last.as_ref().map(|(rt, _)| rt.clone()),
            "lastSourceId": last.as_ref().map(|(_, id)| id.clone()),
            "indexed": indexed,
            "skipped": skipped,
            "total": total,
        });
        engine
            .conn
            .execute(
                "UPDATE search_index_state SET reindex_state_json = ?1, updated_at = ?2 WHERE id = 'search-indexer'",
                params![state.to_string(), now_str()],
            )
            .map_err(ApiError::from)?;
        Ok(())
    })();
    match chunk_result {
        Ok(()) => engine
            .conn
            .execute_batch("COMMIT")
            .map_err(ApiError::from)?,
        Err(e) => {
            let _ = engine.conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }

    let duration_ms = started.elapsed().as_millis() as i64;
    if remaining > 0 {
        // Bounded chunk done; engine is free for other RPCs until
        // the caller asks for the next chunk.
        return Ok(json!({
            "recordType": record_type,
            "indexed": indexed,
            "durationMs": duration_ms,
            "total": total,
            "skipped": skipped,
            "drift": Value::Null,
            "remaining": remaining,
            "status": "running",
            "elasticsearch": Value::Null,
        }));
    }

    // Final chunk: cheap drift verification by set difference —
    // authoritative ids vs indexed ids in scope, plus orphan FTS5
    // rows. No document is rebuilt here (the old reconcile+verify
    // rebuilt every document twice more inside the same RPC).
    let drift = reindex_drift(engine, &ids, record_type.as_deref())?;
    let (status, result) = if drift == 0 && skipped == 0 {
        ("completed", "success")
    } else {
        ("completed-with-drift", "failure")
    };
    // Step 11 (D-10): while ES is configured, the FTS5 rebuild is
    // mirrored by an ES rebuild of the same scope, so both indexes
    // stay in step. An unreachable cluster is reported honestly in
    // the result (never as a silent success) and the ES documents
    // are queued for the bounded drain via the normal mirror path.
    // (Per-document mirroring already happened chunk by chunk; this
    // rebuild is bulk-batched and probe-gated in `rebuild_es`.)
    let mut es_rebuild: Value = Value::Null;
    if crate::elasticsearch::es_configured(&engine.conn) {
        match crate::elasticsearch::rebuild_es(engine, record_type.as_deref()) {
            Ok(v) => es_rebuild = v,
            Err(e) => {
                es_rebuild = json!({
                    "status": "deferred",
                    "note": format!("Elasticsearch rebuild deferred: {}", e.message),
                });
            }
        }
    }
    let _ = engine.conn.execute(
        "UPDATE search_index_state SET reindex_state_json = ?1, updated_at = ?2 WHERE id = 'search-indexer'",
        params![
            json!({"scope": scope_key, "recordType": record_type, "status": status, "lastRecordType": last.as_ref().map(|(rt, _)| rt.clone()), "lastSourceId": last.as_ref().map(|(_, id)| id.clone()), "indexed": indexed, "skipped": skipped, "total": total, "drift": drift}).to_string(),
            now_str(),
        ],
    );
    let _ = engine.audit(
        &ctx.username,
        "search.reindex",
        record_type.as_deref().unwrap_or("all"),
        result,
        &format!("indexed {indexed}/{total} records, skipped {skipped}, post-rebuild drift {drift}, {duration_ms}ms"),
    );
    Ok(json!({
        "recordType": record_type,
        "indexed": indexed,
        "durationMs": duration_ms,
        "total": total,
        "skipped": skipped,
        "drift": drift,
        "remaining": 0,
        "status": status,
        "elasticsearch": es_rebuild,
    }))
}

/// Post-rebuild drift by set difference: authoritative records with
/// no index row, index rows in scope with no authoritative record,
/// and orphan FTS5 rows. SQL/id sets only — never rebuilds a
/// document, so verifying 668 audit documents is milliseconds.
fn reindex_drift(
    engine: &Engine,
    ids: &[(String, String)],
    record_type: Option<&str>,
) -> Result<i64, ApiError> {
    let authoritative: std::collections::HashSet<(&str, &str)> =
        ids.iter().map(|(rt, id)| (rt.as_str(), id.as_str())).collect();
    let indexed_rows: Vec<(String, String)> = {
        let mut sql =
            "SELECT record_type, source_id FROM search_documents WHERE 1=1".to_string();
        let mut args: Vec<String> = Vec::new();
        if let Some(t) = record_type {
            sql.push_str(" AND record_type = ?");
            args.push(t.to_string());
        }
        let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
        let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
            .iter()
            .map(|a| a as &dyn rusqlite::types::ToSql)
            .collect();
        let rows = stmt
            .query_map(&arg_refs[..], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(ApiError::from)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(ApiError::from)?);
        }
        out
    };
    let indexed: std::collections::HashSet<(&str, &str)> = indexed_rows
        .iter()
        .map(|(rt, id)| (rt.as_str(), id.as_str()))
        .collect();
    let missing = authoritative.difference(&indexed).count() as i64;
    let orphans = indexed.difference(&authoritative).count() as i64;
    let orphan_fts: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM search_documents_fts WHERE rowid NOT IN (SELECT id FROM search_documents)",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(missing + orphans + orphan_fts)
}

/// Reconciliation core (shared by `search.reconcile` and the
/// post-rebuild check): compare the companion table with the
/// authoritative record set; re-queue missing/stale rows through
/// the worker path (re-index here, synchronously); remove rows
/// whose record no longer exists or is soft-deleted; verify FTS5
/// integrity. Returns `{checked, missing, stale, removed, failed,
/// drift}` where `failed` counts records whose document could not
/// be built at all (e.g. redaction failure — unindexable, left as
/// drift, never aborting the run) and `drift` is the REMAINING drift
/// after repair (0 = clean).
/// The run is recorded in `search_index_state.last_reconcile_json`
/// and visible in health.
fn reconcile_internal(engine: &Engine, record_type: Option<&str>) -> Result<Value, ApiError> {
    let ids = authoritative_ids(&engine.conn, record_type).map_err(ApiError::from)?;
    let checked = ids.len() as i64;
    let mut missing: i64 = 0;
    let mut stale: i64 = 0;
    // Records whose document cannot be built at all (e.g. a redaction
    // failure on an unterminated PEM block) are unindexable, not
    // repairable: count them and continue — one poison record must
    // never abort the whole reconciliation (or the post-rebuild check
    // inside search.reindex). They stay visible as remaining drift.
    let mut failed: i64 = 0;
    for (rt, source_id) in &ids {
        let indexed: Option<(Option<i64>, i64)> = engine
            .conn
            .query_row(
                "SELECT record_version, schema_version FROM search_documents WHERE record_type = ?1 AND source_id = ?2",
                params![rt, source_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(ApiError::from)?;
        let current = match build_document(&engine.conn, rt, source_id) {
            Ok(doc) => doc,
            Err(_) => {
                missing += 1;
                failed += 1;
                continue;
            }
        };
        match (indexed, current) {
            (None, Some(_)) => {
                missing += 1;
                let _ = apply_record(engine, rt, source_id);
            }
            (Some((indexed_version, indexed_schema)), Some(doc)) => {
                let current_mapping = mapping_version(&engine.conn, rt).map_err(ApiError::from)?;
                let version_stale = match (indexed_version, doc.record_version) {
                    (Some(i), Some(c)) => i != c,
                    _ => false,
                };
                if version_stale || indexed_schema != current_mapping {
                    stale += 1;
                    let _ = apply_record(engine, rt, source_id);
                }
            }
            (_, None) => {
                // build_document returned None for an authoritative
                // id — cannot happen for the enumerated set (they
                // are non-deleted by construction); treat as stale.
                stale += 1;
            }
        }
    }
    // Orphan index rows: indexed but no longer authoritative.
    let mut removed: i64 = 0;
    let indexed_rows: Vec<(String, String, String)> = {
        let mut sql = "SELECT molecule_id, record_type, source_id FROM search_documents WHERE 1=1"
            .to_string();
        let mut args: Vec<String> = Vec::new();
        if let Some(t) = record_type {
            sql.push_str(" AND record_type = ?");
            args.push(t.to_string());
        }
        sql.push_str(" ORDER BY record_type ASC, molecule_id ASC");
        let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
        let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
            .iter()
            .map(|a| a as &dyn rusqlite::types::ToSql)
            .collect();
        let rows = stmt
            .query_map(&arg_refs[..], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(ApiError::from)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(ApiError::from)?);
        }
        out
    };
    let authoritative: std::collections::HashSet<(String, String)> = ids.into_iter().collect();
    for (_molecule_id, rt, source_id) in &indexed_rows {
        if !authoritative.contains(&(rt.clone(), source_id.clone())) {
            // Confirm the record is really gone / soft-deleted
            // (not an enumeration miss): re-fetch decides. A build
            // failure means the record exists but is unbuildable —
            // leave the index row alone and continue, never abort.
            let gone = match build_document(&engine.conn, rt, source_id) {
                Ok(doc) => doc.is_none(),
                Err(_) => false,
            };
            if gone {
                removed += 1;
                // One path: apply_record deletes from FTS5 and
                // mirrors the delete to ES when configured.
                let _ = apply_record(engine, rt, source_id);
            }
        }
    }
    // FTS5 rows must match companion rows exactly (no orphans).
    let orphan_fts: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM search_documents_fts WHERE rowid NOT IN (SELECT id FROM search_documents)",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if orphan_fts > 0 {
        engine
            .conn
            .execute(
                "DELETE FROM search_documents_fts WHERE rowid NOT IN (SELECT id FROM search_documents)",
                [],
            )
            .map_err(ApiError::from)?;
        removed += orphan_fts;
    }
    // Verify the repair: re-count drift (missing/stale/orphan).
    let remaining = verify_drift(engine, record_type)?;
    let result = json!({
        "checked": checked,
        "missing": missing,
        "stale": stale,
        "removed": removed,
        "failed": failed,
        "drift": remaining,
    });
    let _ = engine.conn.execute(
        "UPDATE search_index_state SET last_reconcile_json = ?1, updated_at = ?2 WHERE id = 'search-indexer'",
        params![result.to_string(), now_str()],
    );
    Ok(result)
}

/// Remaining drift after a repair pass: authoritative records with
/// no index row or a wrong version, plus orphan index rows.
fn verify_drift(engine: &Engine, record_type: Option<&str>) -> Result<i64, ApiError> {
    let ids = authoritative_ids(&engine.conn, record_type).map_err(ApiError::from)?;
    let mut drift: i64 = 0;
    for (rt, source_id) in &ids {
        let indexed: Option<Option<i64>> = engine
            .conn
            .query_row(
                "SELECT record_version FROM search_documents WHERE record_type = ?1 AND source_id = ?2",
                params![rt, source_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        match indexed {
            None => drift += 1,
            Some(indexed_version) => {
                // An unbuildable record cannot be version-checked:
                // its indexed copy (if any) is unverifiable drift.
                let doc = match build_document(&engine.conn, rt, source_id) {
                    Ok(doc) => doc,
                    Err(_) => {
                        drift += 1;
                        continue;
                    }
                };
                if let Some(doc) = doc {
                    if let (Some(i), Some(c)) = (indexed_version, doc.record_version) {
                        if i != c {
                            drift += 1;
                        }
                    }
                }
            }
        }
    }
    let orphans: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM search_documents d WHERE NOT EXISTS (SELECT 1 FROM search_documents_fts f WHERE f.rowid = d.id)",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    drift += orphans;
    Ok(drift)
}

/// `search.reconcile` — audited, `search:admin`-gated on-demand
/// reconciliation. A reconciliation finding of unexplained drift is
/// security-relevant and is audited with the counts.
pub fn search_reconcile(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "search.reconcile", Some(PERM_SEARCH_ADMIN))?;
    let result = reconcile_internal(engine, None)?;
    let drift = result["drift"].as_i64().unwrap_or(-1);
    let _ = engine.audit(
        &ctx.username,
        "search.reconcile",
        "search-index",
        if drift == 0 { "success" } else { "failure" },
        &format!(
            "checked {}, missing {}, stale {}, removed {}, failed {}, remaining drift {}",
            result["checked"],
            result["missing"],
            result["stale"],
            result["removed"],
            result["failed"],
            drift
        ),
    );
    Ok(result)
}

/// `search.mappings.list` — the versioned allow-list mappings.
/// Session-only (mappings are schema metadata, not record content).
pub fn search_mappings_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "search.mappings.list", None)?;
    let mut stmt = engine
        .conn
        .prepare("SELECT record_type, mapping_version, text_fields_json, filter_fields_json, never_indexed_json FROM search_mappings ORDER BY record_type ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (record_type, version, text_fields, filter_fields, never_indexed) =
            row.map_err(ApiError::from)?;
        let parse = |s: &str| -> Vec<String> { serde_json::from_str(s).unwrap_or_default() };
        out.push(json!({
            "recordType": record_type,
            "mappingVersion": version,
            "textFields": parse(&text_fields),
            "filterFields": parse(&filter_fields),
            "neverIndexed": parse(&never_indexed),
        }));
    }
    Ok(Value::Array(out))
}

/// Known source fields per record type (the allow-list universe a
/// mapping update may draw from). A field outside this list is
/// refused — a mapping change is a reviewed operation, not a way to
/// smuggle an unreviewed field into the index.
fn known_fields(record_type: &str) -> &'static [&'static str] {
    match record_type {
        "incident" => &[
            "title",
            "description",
            "category",
            "subcategory",
            "service",
            "priority",
            "status",
            "assignee",
            "created_at",
        ],
        "change" => &[
            "title",
            "description",
            "type",
            "risk",
            "status",
            "configuration_item_ids",
        ],
        "problem" => &[
            "title",
            "description",
            "known_error",
            "status",
            "category",
            "owner",
            "created_at",
        ],
        "request" => &[
            "title",
            "description",
            "catalog_item",
            "status",
            "type",
            "assignee",
            "created_at",
        ],
        "cmdb" => &[
            "name",
            "type",
            "attributes",
            "relationship_names",
            "status",
            "owner",
            "site",
            "criticality",
        ],
        "knowledge" => &[
            "title",
            "body",
            "tags",
            "summary",
            "status",
            "category",
            "visibility",
            "created_at",
        ],
        "audit" => &["action", "actor", "record_reference", "created_at"],
        "user" => &["display_name", "username", "status", "created_at"],
        "device" => &[
            "hostname",
            "address",
            "client_name",
            "status",
            "service",
            "created_at",
        ],
        "secret" => &["name", "description", "references", "kind", "created_at"],
        "role" => &["name", "description", "created_at"],
        "check_pack" => &[
            "name",
            "description",
            "platform",
            "status",
            "created_at",
            "parameters_json",
            "pre_json",
            "post_json",
            "source_yaml",
        ],
        "check_run" => &[
            "check_name",
            "verdict",
            "phase",
            "created_at",
            "expected_json",
            "observed_json",
            "evidence_ids_json",
        ],
        "textfsm_template" => &["name", "platform", "command", "scope", "created_at", "body"],
        "git_repo" => &["slug", "display_name", "description", "ref_names", "state", "created_at", "file_contents", "commit_messages", "diffs"],
        "sot_site" => &["name", "slug", "region", "country", "tags", "status", "created_at", "description", "custom_values", "observed_values"],
        "sot_device" => &["name", "role", "vendor", "model", "tags", "status", "created_at", "description", "serial", "custom_values", "observed_values"],
        "sot_interface" => &["name", "interface_type", "tags", "status", "created_at", "description", "mac", "custom_values", "observed_values"],
        "sot_prefix" => &["cidr", "role", "tags", "status", "created_at", "description", "custom_values", "observed_values"],
        "sot_ip" => &["address", "dns_name", "tags", "status", "created_at", "description", "custom_values", "observed_values"],
        "sot_vlan" => &["name", "tags", "status", "created_at", "description", "custom_values", "observed_values"],
        "sot_vrf" => &["name", "rd", "tags", "status", "created_at", "description", "custom_values", "observed_values"],
        _ => &[],
    }
}

/// `search.mappings.update` — audited, `search:admin`-gated. Bumps
/// the mapping version; rows on the old version become a visible
/// drift signal in health/status until reindex/reconcile re-indexes
/// them (the bump itself marks the documents stale — no separate
/// flag is needed).
pub fn search_mappings_update(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "search.mappings.update", Some(PERM_SEARCH_ADMIN))?;
    let record_type = p_str(params, "recordType")?.to_string();
    if !RECORD_TYPES.contains(&record_type.as_str()) {
        return Err(ApiError::validation(format!(
            "Unknown record type: {record_type}"
        )));
    }
    let known = known_fields(&record_type);
    let check_fields = |fields: &Option<Vec<String>>, kind: &str| -> Result<(), ApiError> {
        if let Some(list) = fields {
            for f in list {
                if !known.contains(&f.as_str()) {
                    return Err(ApiError::validation(format!(
                        "Unknown {kind} field for {record_type}: {f} (mapping changes may only use reviewed fields)"
                    )));
                }
            }
        }
        Ok(())
    };
    let text_fields = p_opt_string_array(params, "textFields");
    let filter_fields = p_opt_string_array(params, "filterFields");
    let never_indexed = p_opt_string_array(params, "neverIndexed");
    check_fields(&text_fields, "text")?;
    check_fields(&filter_fields, "filter")?;
    // `neverIndexed` may name glob patterns (e.g. CMDB attribute
    // globs) as well as plain fields; only plain field names are
    // validated against the known list.
    if let Some(list) = &never_indexed {
        for f in list {
            if !f.contains('*') && !known.contains(&f.as_str()) {
                return Err(ApiError::validation(format!(
                    "Unknown neverIndexed field for {record_type}: {f}"
                )));
            }
        }
    }
    if text_fields.is_none() && filter_fields.is_none() && never_indexed.is_none() {
        return Err(ApiError::validation(
            "Nothing to update: pass textFields, filterFields, or neverIndexed",
        ));
    }
    let current: (i64, String, String, String) = engine
        .conn
        .query_row(
            "SELECT mapping_version, text_fields_json, filter_fields_json, never_indexed_json FROM search_mappings WHERE record_type = ?1",
            params![record_type],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("No mapping for {record_type}")))?;
    let (version, cur_text, cur_filters, cur_never) = current;
    let new_version = version + 1;
    let text_json = text_fields
        .map(|l| serde_json::to_string(&l).unwrap_or_default())
        .unwrap_or(cur_text);
    let filter_json = filter_fields
        .map(|l| serde_json::to_string(&l).unwrap_or_default())
        .unwrap_or(cur_filters);
    let never_json = never_indexed
        .map(|l| serde_json::to_string(&l).unwrap_or_default())
        .unwrap_or(cur_never);
    engine
        .conn
        .execute(
            "UPDATE search_mappings SET mapping_version = ?1, text_fields_json = ?2, filter_fields_json = ?3, never_indexed_json = ?4, updated_at = ?5, updated_by = ?6 WHERE record_type = ?7",
            params![new_version, text_json, filter_json, never_json, now_str(), ctx.username, record_type],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "search.mappings.update",
        &record_type,
        "success",
        &format!("mapping version {version} -> {new_version}; indexed rows on the old version are stale until reindex/reconcile"),
    );
    Ok(json!({
        "recordType": record_type,
        "mappingVersion": new_version,
        "textFields": serde_json::from_str::<Vec<String>>(&text_json).unwrap_or_default(),
        "filterFields": serde_json::from_str::<Vec<String>>(&filter_json).unwrap_or_default(),
        "neverIndexed": serde_json::from_str::<Vec<String>>(&never_json).unwrap_or_default(),
    }))
}

// ---------------------------------------------------------------------------
// Health
// ---------------------------------------------------------------------------

/// `search-index` health entry for `health.list`: running when the
/// FTS5 table is intact and the backfill is complete; degraded
/// when integrity fails, the backfill is incomplete, mapping drift
/// is present, or search-consumer lag is high. Detail carries
/// counts + lag + last indexed event (coarse totals only — no
/// per-type breakdown on the unauthenticated health surface).
pub fn search_health_entry(conn: &Connection) -> Value {
    let provider_health = Fts5Provider.health(conn);
    let total: i64 = provider_health["documents"].as_i64().unwrap_or(0);
    let integrity_ok = provider_health["integrity"].as_str() == Some("ok");
    let integrity_problem = if integrity_ok {
        None
    } else {
        Some(
            provider_health["integrity"]
                .as_str()
                .unwrap_or("unknown")
                .to_string(),
        )
    };
    let lag = pending_search_events(conn);
    let (done, indexed, total_records) = backfill_progress(conn);
    let stale_mappings: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM search_documents d JOIN search_mappings m ON m.record_type = d.record_type WHERE d.schema_version != m.mapping_version",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let last_event = get_index_state(conn)
        .map(|(e, _, _, _, _, _)| e)
        .unwrap_or(None);
    let mut problems: Vec<String> = Vec::new();
    if let Some(p) = &integrity_problem {
        problems.push(format!("FTS5 integrity check failed: {p}"));
    }
    if !done {
        problems.push(format!(
            "backfill in progress: {indexed}/{total_records} records indexed"
        ));
    }
    if stale_mappings > 0 {
        problems.push(format!(
            "{stale_mappings} documents on an old mapping version (stale until reindex)"
        ));
    }
    if lag > 100 {
        problems.push(format!("search index lag: {lag} pending events"));
    }
    let (state, detail) = if problems.is_empty() {
        (
            "running",
            format!(
                "FTS5 search index: {total} documents indexed, lag {lag} events, integrity ok. Last indexed event: {}.",
                last_event.as_deref().unwrap_or("none")
            ),
        )
    } else {
        (
            "degraded",
            format!(
                "FTS5 search index: {total} documents indexed, lag {lag} events. {}",
                problems.join("; ")
            ),
        )
    };
    json!({
        "service": "search-index",
        "state": state,
        "detail": detail,
        "lastCheckedAt": now_str(),
    })
}

/// Bundled SQLite version (recorded by the FTS5 smoke test; the
/// FTS5 spec §2 assumption is verified at runtime, not assumed).
pub fn sqlite_version(conn: &Connection) -> String {
    conn.query_row("SELECT sqlite_version()", [], |r| r.get::<_, String>(0))
        .unwrap_or_else(|_| "unknown".to_string())
}

// ---------------------------------------------------------------------------
// Unit tests (redaction fixtures, query builder, FTS smoke, snippets).
// Integration behaviour (event → index, permissions, reindex,
// migration) is covered by rust/tests/itsm_step6_tests.rs over the
// real stdio transport.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&mut conn).unwrap();
        conn
    }

    #[test]
    fn fts5_available_with_bundled_sqlite() {
        let conn = test_conn();
        // FTS5 spec §2 assumption, verified: the bundled SQLite has
        // FTS5 with the unicode61 tokenizer.
        let version = sqlite_version(&conn);
        assert!(version.starts_with("3."), "sqlite_version: {version}");
        conn.execute(
            "INSERT INTO search_documents_fts(title, body) VALUES ('café bgp', 'core link down')",
            [],
        )
        .unwrap();
        // Diacritics removed (unicode61 remove_diacritics 2): "cafe"
        // matches "café".
        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM search_documents_fts WHERE search_documents_fts MATCH 'cafe'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
        let prefix: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM search_documents_fts WHERE search_documents_fts MATCH 'bg*'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(prefix, 1);
        assert!(fts5_integrity(&conn).is_ok());
    }

    #[test]
    fn redaction_removes_secret_shapes() {
        // Realistic secrets pasted into ticket text (fixtures).
        let text = "The deploy failed. password=hunter2 and the token is \
            Bearer abc.def.ghi1234567890abcdef. AWS key AKIAIOSFODNN7EXAMPLE \
            is in the runbook. GitHub token ghp_abcdefghij1234567890abcdefghij12 \
            was rotated. TOTP for the jump host is 123456, recovery code \
            ABCD-EFGH-IJKL. OpenAI key sk-proj-abcdefghij1234567890.";
        let redacted = redact_text(text).unwrap();
        for secret in [
            "hunter2",
            "abc.def.ghi1234567890abcdef",
            "AKIAIOSFODNN7EXAMPLE",
            "ghp_abcdefghij1234567890abcdefghij12",
            "123456",
            "ABCD-EFGH-IJKL",
            "sk-proj-abcdefghij1234567890",
        ] {
            assert!(
                !redacted.contains(secret),
                "secret leaked into redacted text: {secret} in {redacted}"
            );
        }
        assert!(redacted.contains("[REDACTED]"));
        // Ordinary words survive redaction.
        assert!(redacted.contains("deploy failed"));
        assert!(redacted.contains("runbook"));
    }

    #[test]
    fn redaction_pem_blocks_and_unterminated_pem_fails_closed() {
        let pem = "key:\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA7\n-----END RSA PRIVATE KEY-----\nend";
        let redacted = redact_text(pem).unwrap();
        assert!(!redacted.contains("MIIEowIBAAKCAQEA7"));
        assert!(redacted.contains("[REDACTED]"));
        // Unterminated PEM: fail-closed, never indexed unredacted.
        let bad = "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA7\n";
        let err = redact_text(bad).unwrap_err();
        assert!(matches!(err, SearchIndexError::Terminal(_)));
    }

    #[test]
    fn redaction_key_value_variants() {
        let text = "token: abc123XYZ789\napi_key=\"sk_live_abcdefghij1234567890\"\nPassword : hunter2\nnormal text stays";
        let redacted = redact_text(text).unwrap();
        assert!(!redacted.contains("abc123XYZ789"));
        assert!(!redacted.contains("sk_live_abcdefghij1234567890"));
        assert!(!redacted.contains("hunter2"));
        assert!(redacted.contains("normal text stays"));
        // Keys themselves are kept (searchable by name).
        assert!(redacted.to_lowercase().contains("token:"));
    }

    #[test]
    fn redaction_leaves_clean_text_untouched() {
        let text = "BGP flapping on core-01, OSPF neighbour down, check the fibre.";
        assert_eq!(redact_text(text).unwrap(), text);
    }

    #[test]
    fn query_builder_and_phrase_and_prefix() {
        let q = build_match_query("bgp flap");
        assert_eq!(q.match_expr, "bgp* flap*");
        assert_eq!(q.terms, vec!["bgp", "flap"]);
        let q = build_match_query("\"bgp flap\" core");
        assert_eq!(q.match_expr, "\"bgp flap\" core*");
        // FTS5 syntax characters are literal text, never operators.
        let q = build_match_query("bgp OR flap* (core)");
        assert!(!q.match_expr.contains(" OR "));
        assert!(!q.match_expr.contains('('));
        assert_eq!(q.match_expr, "bgp* \"or\" flap* core*");

        // Hyphenated input splits into separate terms, mirroring
        // FTS5 tokenisation of the indexed text.
        let q = build_match_query("quokka-secret");
        assert_eq!(q.match_expr, "quokka* secret*");
        assert_eq!(q.terms, vec!["quokka", "secret"]);
        let q = build_match_query("\"quokka-secret\"");
        assert_eq!(q.match_expr, "\"quokka secret\"");
        let q = build_match_query("users.create");
        assert_eq!(q.match_expr, "users* create*");
        // Empty / punctuation-only input parses to no terms.
        let q = build_match_query("  \"\"  *** ");
        assert!(q.match_expr.is_empty());
        assert!(q.terms.is_empty());
    }

    #[test]
    fn snippet_is_bounded_and_escaped() {
        let doc = SearchDocument {
            molecule_id: "INC-000001".to_string(),
            source_id: "inc-1".to_string(),
            record_type: "incident".to_string(),
            record_version: Some(1),
            number: Some("INC-000001".to_string()),
            title: "BGP flap <script>alert(1)</script>".to_string(),
            body: "The core link went down at 03:00 and bgp kept flapping all night long with errors everywhere in the log file.".to_string(),
            status: Some("new".to_string()),
            assignee: None,
            owner: None,
            category: None,
            filters_json: "{}".to_string(),
            created_at: "2026-12-01T00:00:00Z".to_string(),
            updated_at: "2026-12-01T00:00:00Z".to_string(),
            schema_version: 1,
        };
        let snippet = build_snippet(&doc, &["bgp".to_string()]);
        assert!(!snippet.contains("<script>"));
        assert!(snippet.contains("&lt;script&gt;") || !snippet.contains("script"));
        assert!(snippet.chars().count() <= SNIPPET_MAX_CHARS + 2);
        assert!(snippet.to_lowercase().contains("bgp"));
    }

    #[test]
    fn upsert_is_version_aware_and_delete_wins() {
        let conn = test_conn();
        let mut doc = SearchDocument {
            molecule_id: "INC-000001".to_string(),
            source_id: "inc-1".to_string(),
            record_type: "incident".to_string(),
            record_version: Some(1),
            number: Some("INC-000001".to_string()),
            title: "First".to_string(),
            body: "bgp down".to_string(),
            status: Some("new".to_string()),
            assignee: None,
            owner: None,
            category: None,
            filters_json: "{}".to_string(),
            created_at: "2026-12-01T00:00:00Z".to_string(),
            updated_at: "2026-12-01T00:00:00Z".to_string(),
            schema_version: 1,
        };
        assert!(upsert_document(&conn, &doc).unwrap());
        // Older version is a no-op.
        doc.record_version = Some(1);
        doc.title = "Stale".to_string();
        assert!(!upsert_document(&conn, &doc).unwrap());
        let title: String = conn
            .query_row(
                "SELECT title FROM search_documents WHERE molecule_id = 'INC-000001'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "First");
        // Newer version overwrites.
        doc.record_version = Some(2);
        doc.title = "Second".to_string();
        assert!(upsert_document(&conn, &doc).unwrap());
        // Delete removes both tables.
        delete_document(&conn, "INC-000001").unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM search_documents WHERE molecule_id = 'INC-000001'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
        let fts: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM search_documents_fts WHERE search_documents_fts MATCH 'bgp'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts, 0);
    }

    #[test]
    fn bm25_title_outranks_body() {
        let conn = test_conn();
        let body_doc = SearchDocument {
            molecule_id: "INC-000001".to_string(),
            source_id: "inc-1".to_string(),
            record_type: "incident".to_string(),
            record_version: Some(1),
            number: Some("INC-000001".to_string()),
            title: "Unrelated title".to_string(),
            body: "bgp flap everywhere".to_string(),
            status: Some("new".to_string()),
            assignee: None,
            owner: None,
            category: None,
            filters_json: "{}".to_string(),
            created_at: "2026-12-01T00:00:00Z".to_string(),
            updated_at: "2026-12-01T00:00:00Z".to_string(),
            schema_version: 1,
        };
        let title_doc = SearchDocument {
            molecule_id: "INC-000002".to_string(),
            source_id: "inc-2".to_string(),
            record_type: "incident".to_string(),
            record_version: Some(1),
            number: Some("INC-000002".to_string()),
            title: "bgp flap".to_string(),
            body: "something else entirely".to_string(),
            status: Some("new".to_string()),
            assignee: None,
            owner: None,
            category: None,
            filters_json: "{}".to_string(),
            created_at: "2026-12-01T00:00:00Z".to_string(),
            updated_at: "2026-12-01T00:00:00Z".to_string(),
            schema_version: 1,
        };
        upsert_document(&conn, &body_doc).unwrap();
        upsert_document(&conn, &title_doc).unwrap();
        let parsed = build_match_query("bgp");
        let found = search_candidates(
            &conn,
            &parsed,
            &["incident".to_string()],
            &SearchFilters::default(),
        )
        .unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].molecule_id, "INC-000002");
        assert!(found[0].rank > found[1].rank);
    }
}
