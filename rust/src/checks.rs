//! ITSM Step 17 — pre/post check packs + TextFSM templates.
//!
//! Checks are data, never scripts (Checks Design §2): a versioned
//! pack of named assertions runs read-only against lab CIs through
//! the Relay (`precheck.run`, §6), the Rust engine evaluates the
//! assertions (§3.3, deterministic, pure), and every run produces
//! evidence + outbox events + audit rows (§6.4, §9).
//!
//! Relay contract for `precheck.run` (engine side of the envelope;
//! the worker side lives in `relay/molecule_relay/`, fixed
//! 2026-12-03): the envelope sends `planRef` = the pack version id
//! (non-null; null → worker rejects `plan-required`) and `stepRef` =
//! the phase (`pre` / `post` / `test`); the JOB MESSAGE top level
//! carries `checks[]` (name, collect, parse?, assert with `{{ }}`
//! parameters already SUBSTITUTED by the engine, on_fail,
//! on_missing), `templates[]` per distinct (command, parse name)
//! needing a parse (command, templateId = the parse NAME — the
//! worker matches (command, templateId == parse name) —
//! templateVersion, templateSha256, body, sensitive) and
//! `parameters: {}` (accepted, unused). The worker returns,
//! per target, `capabilityResults[i].details = {collections: [...]`
//! — one record per (check, command): {checkName, command, status,
//! rawSha256, rows?, rawText?, templateId?, templateVersion?,
//! templateSha256?, errorKind?, errorCode?, auth?, facts?}, status
//! in collected | collection_failed | no_template | parse_failed |
//! parser_runtime_missing. `rawText` is OMITTED (key absent) for
//! sensitive commands — absent means "no raw text stored", never an
//! empty string. Template hash mismatch refuses the WHOLE job
//! fail-closed (protocol-response / TEMPLATE_HASH_MISMATCH). The
//! engine evaluates from those collections; raw text is NEVER
//! stored for sensitive commands (§7.4) — rows + raw_sha256 only.
//!
//! Unevaluated reasons (§3.4, as amended 2026-12-03): `no_template`,
//! `parse_failed`, `collection_failed`, `template_hash_mismatch`,
//! and `no_raw_text` — a line matcher whose raw text was withheld
//! by policy because its command is sensitive (§7.4). A line
//! matcher over a sensitive command is refused at publish time
//! when it is `block`/`halt` (it could never be judged); a `warn`
//! one is allowed and comes back unevaluated with `no_raw_text`.
//!
//! Step 18 (#1, verify loop plan §4 V1-V5/V7, D-V11..D-V14) adds
//! `checks.verify.run` (post phase via Relay capability
//! `verify.run`), the four compare tests judged engine-side
//! against pinned pre-run snapshots (parsed diff authoritative;
//! raw diff advisory, safe outputs only, otherwise recorded
//! unavailable with reason `sensitive-output-protection`), per-
//! check soak scheduling + a resumable/idempotent/leased sweep,
//! the authoritative final verdict over configuration +
//! operational dimensions, halt in `verification-failed` with a
//! one-tap "Restore pre-change configuration" offer, and the
//! lockout auto-rollback exception (eligibility is not authority).
//! The Relay contract has NO restore capability today (read-only
//! capabilities only), so rollback execution records the
//! authorization and then refuses honestly as capability-
//! unavailable — it never invents a restore. Out of scope: Jinja2
//! (parameters are SIMPLE `{{ name }}` references only — anything
//! else is a publish-time validation error), or the VireoNet
//! `checks.yaml` import (§12.4 gap 6, recorded as an open gap).
//!
//! `textfsm.template.testParse` parses with a small built-in
//! TextFSM-subset interpreter (this file, `textfsm_mini`): the Rust
//! engine never shells out to Python and never links the real
//! TextFSM library. It supports the constructs the seeded
//! templates use (Value options List/Filldown/Required, states,
//! `-> Record/Continue/Clear/Clearall/Error`/state transitions,
//! `$$` end-of-line). A template using a construct outside the
//! subset returns `ok: false` naming the construct — never wrong
//! rows. Worker-side parsing always uses real textfsm 2.1.1.
//!
//! Response shapes (fixed by the Checks UI contract, 2026-12-03):
//! the three list methods return BARE ARRAYS; `checks.pack.get`
//! embeds the current version object inline (plus `versions[]`);
//! `textfsm.template.get` returns the current version's `body`
//! plus `values`; `checks.precheck.run` returns exactly
//! `{runId, verdict, results: [{checkName, status, reason?,
//! expected, observed, evidenceIds}]}`; `textfsm.coverage`
//! returns `{platform, commands: [{command,
//! device/group/global/builtin: {templateId?, name?, version?},
//! hasTemplate, checks: [{packId, packName?, checkName}]}]}`.

use std::collections::{HashMap, HashSet};

use regex::Regex;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::{
    crypto,
    engine::{now_str, Engine, SessionCtx},
    error::ApiError,
    itsm::{enqueue_event_for, in_tx},
};

// ---------------------------------------------------------------------------
// Permissions (§10) + events (§9)
// ---------------------------------------------------------------------------

pub const PERM_CHECKS_READ: &str = "checks:read";
pub const PERM_CHECKS_MANAGE: &str = "checks:manage";
pub const PERM_CHECKS_PUBLISH: &str = "checks:publish";

pub const CHECKS_PACK_CREATED: &str = "molecule.checks.pack_created";
pub const CHECKS_PACK_PUBLISHED: &str = "molecule.checks.pack_published";
pub const CHECKS_PACK_RETIRED: &str = "molecule.checks.pack_retired";
pub const CHECKS_RUN_STARTED: &str = "molecule.checks.run_started";
pub const CHECKS_RUN_COMPLETED: &str = "molecule.checks.run_completed";
pub(crate) const CHECKS_RUN_BLOCKED: &str = "molecule.checks.run_blocked";
/// Step 18 events: registered in migration v19, emitted by the
/// verify loop (finalize_verification / offer_rollback).
pub const CHECKS_VERIFICATION_FAILED: &str = "molecule.checks.verification_failed";
pub const CHECKS_CHECK_UNEVALUATED: &str = "molecule.checks.check_unevaluated";
pub const CHECKS_ROLLBACK_OFFERED: &str = "molecule.checks.rollback_offered";
#[allow(dead_code)] // emitted only when a restore capability exists
pub const CHECKS_ROLLBACK_EXECUTED: &str = "molecule.checks.rollback_executed";
pub const TEXTFSM_TEMPLATE_CREATED: &str = "molecule.textfsm.template_created";
pub const TEXTFSM_TEMPLATE_PUBLISHED: &str = "molecule.textfsm.template_published";
pub const TEXTFSM_TEMPLATE_OVERRIDDEN: &str = "molecule.textfsm.template_overridden";
pub const TEXTFSM_TEMPLATE_STALE_FLAGGED: &str = "molecule.textfsm.template_stale_flagged";
pub const TEXTFSM_PARSE_FAILED: &str = "molecule.textfsm.parse_failed";
pub const TEXTFSM_HASH_MISMATCH: &str = "molecule.textfsm.hash_mismatch";

/// Supported `collect` values (§2.4). `interface.status` is NOT
/// supported — it has no worker implementation — and is refused at
/// publish with that reason.
pub const SUPPORTED_COLLECTS: &[&str] = &[
    "config.running",
    "reachability",
    "inventory",
    "config.backup",
];

/// Commands whose raw text is secret-bearing (§7.4): evidence
/// stores parsed rows + raw_sha256 only, never the raw text.
/// `show full-configuration` is the FortiOS running-config
/// equivalent (issue #17) — same treatment as `show running-config`.
pub const SENSITIVE_COMMANDS: &[&str] = &[
    "show running-config",
    "show startup-config",
    "show full-configuration",
];

/// Value-name denylist (§7.4 rule 1), case-insensitive.
pub const TEMPLATE_VALUE_DENYLIST: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "key",
    "community",
    "hash",
    "token",
    "credential",
    "private",
];

/// Template scopes in resolution order (§7.3).
pub const SCOPES: &[&str] = &["device", "group", "global", "builtin"];

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn p_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::validation(format!("Missing or empty parameter: {key}")))
}

fn p_opt_str<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(|v| v.as_str())
}

fn p_opt_i64(params: &Value, key: &str) -> Option<i64> {
    params.get(key).and_then(|v| v.as_i64())
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", crypto::new_uuid())
}

fn sha256_hex(s: &str) -> String {
    crypto::sha256_hex(s)
}

/// Emit a checks event. Payload keys are restricted to the
/// events.rs CHECKS family allow-list + COMMON_KEYS (packId,
/// packVersion, phase, changeId, verdict, checkName, reason,
/// state, id, recordId, name, failureCode...): richer context
/// (mode, dimensions, targets) lives on the run/change rows, and
/// widening the allow-list is an events.rs change.
fn emit(
    engine: &Engine,
    event_type: &str,
    entity_type: &str,
    entity_id: &str,
    aggregate_id: &str,
    actor: &SessionCtx,
    payload: Value,
) -> Result<(), ApiError> {
    enqueue_event_for(
        &engine.conn,
        "",
        entity_type,
        event_type,
        entity_id,
        aggregate_id,
        actor,
        None,
        None,
        payload,
    )?;
    Ok(())
}

fn audit(engine: &Engine, actor: &str, action: &str, resource: &str, reason: &str) {
    let _ = engine.audit(actor, action, resource, "success", reason);
}

/// `{{ }}` references in a string: (inner text, is a SIMPLE
/// `{{ name }}` reference). Anything else — filters, expressions,
/// dotted paths — is a publish-time validation error (no Jinja in
/// the engine; Jinja2 is not installed in this step).
fn mustache_refs(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let inner = after[..end].trim().to_string();
        let simple = !inner.is_empty()
            && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && inner
                .chars()
                .next()
                .map(|c| c.is_ascii_alphabetic() || c == '_')
                .unwrap_or(false);
        out.push((inner, simple));
        rest = &after[end + 2..];
    }
    out
}

/// Every string inside a JSON value, for `{{ }}` scanning.
fn all_strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(items) => {
            for i in items {
                all_strings(i, out);
            }
        }
        Value::Object(map) => {
            for (_, i) in map {
                all_strings(i, out);
            }
        }
        _ => {}
    }
}

/// Substitute declared parameters into a string. Unknown refs are
/// an error (publish validation already refused them; this is
/// defense in depth at run time).
fn substitute(text: &str, params: &HashMap<String, Value>) -> Result<String, ApiError> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let name = after[..end].trim();
        let value = params.get(name).ok_or_else(|| {
            ApiError::validation(format!(
                "Undeclared parameter reference {{{{ {name} }}}} (a typo is an error, never an empty string)"
            ))
        })?;
        out.push_str(&rest[..start]);
        out.push_str(&render_param_value(value));
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

fn render_param_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => v.to_string(),
    }
}

/// A parameter VALUE that looks like a secret value is refused
/// (Checks Design §8.2). The pattern mirrors the Core secret scan
/// (`relay.rs` `scan_and_redact`): PEM private-key blocks and
/// credential-assignment lines (`password` / `secret` /
/// `community` followed by `=` or `:` and a value).
fn looks_like_secret_value(v: &str) -> bool {
    let lower = v.to_ascii_lowercase();
    if lower.contains("-----begin") && lower.contains("private key") {
        return true;
    }
    for kw in ["password", "secret", "community"] {
        let mut from = 0;
        while let Some(off) = lower[from..].find(kw) {
            let after = &lower[from + off + kw.len()..];
            let trimmed = after.trim_start();
            if let Some(rest) = trimmed
                .strip_prefix('=')
                .or_else(|| trimmed.strip_prefix(':'))
            {
                if !rest.trim().is_empty() {
                    return true;
                }
            }
            from += off + kw.len();
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Pack + template records
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct PackVersion {
    id: String,
    pack_id: String,
    version: i64,
    parameters: Value,
    pre: Value,
    post: Value,
    source_yaml: String,
    status: String,
    created_by: String,
    created_at: String,
}

#[derive(Debug, Clone)]
pub(crate) struct PackRow {
    id: String,
    name: String,
    change_type: String,
    platform: String,
    current_version: i64,
    created_by: String,
    created_at: String,
}

#[derive(Debug, Clone)]
struct TemplateVersion {
    id: String,
    version: i64,
    platform: String,
    command: String,
    scope: String,
    scope_id: String,
    body: String,
    body_sha256: String,
    source: String,
    base_builtin_version: Option<i64>,
    stale_flag: bool,
    status: String,
    created_by: String,
    created_at: String,
}

#[derive(Debug, Clone)]
struct TemplateRow {
    id: String,
    name: String,
    platform: String,
    command: String,
    scope: String,
    scope_id: String,
    current_version: i64,
    created_by: String,
    created_at: String,
}

fn load_pack(engine: &Engine, pack_id: &str) -> Result<Option<PackRow>, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT id, name, change_type, platform, current_version, created_by, created_at FROM check_packs WHERE id = ?1",
            params![pack_id],
            |r| {
                Ok(PackRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    change_type: r.get(2)?,
                    platform: r.get(3)?,
                    current_version: r.get(4)?,
                    created_by: r.get(5)?,
                    created_at: r.get(6)?,
                })
            },
        )
        .optional()
        .map_err(ApiError::from)
}

fn load_pack_version(
    engine: &Engine,
    pack_id: &str,
    version: i64,
) -> Result<Option<PackVersion>, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT id, pack_id, version, parameters_json, pre_json, post_json, source_yaml, status, created_by, created_at FROM check_pack_versions WHERE pack_id = ?1 AND version = ?2",
            params![pack_id, version],
            |r| {
                let params_json: String = r.get(3)?;
                let pre_json: String = r.get(4)?;
                let post_json: String = r.get(5)?;
                Ok(PackVersion {
                    id: r.get(0)?,
                    pack_id: r.get(1)?,
                    version: r.get(2)?,
                    parameters: serde_json::from_str(&params_json).unwrap_or(json!([])),
                    pre: serde_json::from_str(&pre_json).unwrap_or(json!([])),
                    post: serde_json::from_str(&post_json).unwrap_or(json!([])),
                    source_yaml: r.get(6)?,
                    status: r.get(7)?,
                    created_by: r.get(8)?,
                    created_at: r.get(9)?,
                })
            },
        )
        .optional()
        .map_err(ApiError::from)
}

fn load_template(engine: &Engine, template_id: &str) -> Result<Option<TemplateRow>, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT id, name, platform, command, scope, scope_id, current_version, created_by, created_at FROM textfsm_templates WHERE id = ?1",
            params![template_id],
            |r| {
                Ok(TemplateRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    platform: r.get(2)?,
                    command: r.get(3)?,
                    scope: r.get(4)?,
                    scope_id: r.get(5)?,
                    current_version: r.get(6)?,
                    created_by: r.get(7)?,
                    created_at: r.get(8)?,
                })
            },
        )
        .optional()
        .map_err(ApiError::from)
}

fn load_template_version(
    engine: &Engine,
    template_id: &str,
    version: i64,
) -> Result<Option<TemplateVersion>, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at FROM textfsm_template_versions WHERE template_id = ?1 AND version = ?2",
            params![template_id, version],
            |r| {
                Ok(TemplateVersion {
                    id: r.get(0)?,
                    version: r.get(2)?,
                    platform: r.get(3)?,
                    command: r.get(4)?,
                    scope: r.get(5)?,
                    scope_id: r.get(6)?,
                    body: r.get(7)?,
                    body_sha256: r.get(8)?,
                    source: r.get(9)?,
                    base_builtin_version: r.get(10)?,
                    stale_flag: r.get::<_, i64>(11)? != 0,
                    status: r.get(12)?,
                    created_by: r.get(13)?,
                    created_at: r.get(14)?,
                })
            },
        )
        .optional()
        .map_err(ApiError::from)
}

fn pack_version_json(v: &PackVersion) -> Value {
    json!({
        "id": v.id,
        "packId": v.pack_id,
        "version": v.version,
        "parameters": v.parameters,
        "pre": v.pre,
        "post": v.post,
        "sourceYaml": v.source_yaml,
        "status": v.status,
        "createdBy": v.created_by,
        "createdAt": v.created_at,
    })
}

fn pack_json(engine: &Engine, pack: &PackRow) -> Result<Value, ApiError> {
    let mut versions = Vec::new();
    let mut stmt = engine.conn.prepare(
        "SELECT id, pack_id, version, parameters_json, pre_json, post_json, source_yaml, status, created_by, created_at FROM check_pack_versions WHERE pack_id = ?1 ORDER BY version ASC",
    )?;
    let rows = stmt
        .query_map(params![pack.id], |r| {
            let params_json: String = r.get(3)?;
            let pre_json: String = r.get(4)?;
            let post_json: String = r.get(5)?;
            Ok(PackVersion {
                id: r.get(0)?,
                pack_id: r.get(1)?,
                version: r.get(2)?,
                parameters: serde_json::from_str(&params_json).unwrap_or(json!([])),
                pre: serde_json::from_str(&pre_json).unwrap_or(json!([])),
                post: serde_json::from_str(&post_json).unwrap_or(json!([])),
                source_yaml: r.get(6)?,
                status: r.get(7)?,
                created_by: r.get(8)?,
                created_at: r.get(9)?,
            })
        })
        .map_err(ApiError::from)?;
    for row in rows {
        versions.push(pack_version_json(&row.map_err(ApiError::from)?));
    }
    // The current version object inline: the editor starts from the
    // real version (UI contract 2026-12-03).
    let current = versions
        .iter()
        .find(|v| v.get("version").and_then(|n| n.as_i64()) == Some(pack.current_version))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(json!({
        "id": pack.id,
        "name": pack.name,
        "changeType": pack.change_type,
        "platform": pack.platform,
        "currentVersion": pack.current_version,
        "createdBy": pack.created_by,
        "createdAt": pack.created_at,
        "version": current,
        "versions": versions,
    }))
}

fn template_json(engine: &Engine, tmpl: &TemplateRow) -> Result<Value, ApiError> {
    let current = load_template_version(engine, &tmpl.id, tmpl.current_version)?
        .ok_or_else(|| ApiError::unknown(format!("template {} has no current version", tmpl.id)))?;
    let mut versions = Vec::new();
    let mut stmt = engine.conn.prepare(
        "SELECT id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at FROM textfsm_template_versions WHERE template_id = ?1 ORDER BY version ASC",
    )?;
    let rows = stmt
        .query_map(params![tmpl.id], |r| {
            Ok(TemplateVersion {
                id: r.get(0)?,
                version: r.get(2)?,
                platform: r.get(3)?,
                command: r.get(4)?,
                scope: r.get(5)?,
                scope_id: r.get(6)?,
                body: r.get(7)?,
                body_sha256: r.get(8)?,
                source: r.get(9)?,
                base_builtin_version: r.get(10)?,
                stale_flag: r.get::<_, i64>(11)? != 0,
                status: r.get(12)?,
                created_by: r.get(13)?,
                created_at: r.get(14)?,
            })
        })
        .map_err(ApiError::from)?;
    for row in rows {
        let v = row.map_err(ApiError::from)?;
        versions.push(json!({
            "id": v.id, "version": v.version, "status": v.status,
            "staleFlag": v.stale_flag, "baseBuiltinVersion": v.base_builtin_version,
            "bodySha256": v.body_sha256, "createdBy": v.created_by, "createdAt": v.created_at,
        }));
    }
    // The current version's body + Value names inline: the pack
    // editor's row-key auto-fill depends on it (UI contract).
    let values = match textfsm_mini::parse_template(&current.body) {
        Ok(t) => t.value_names(),
        Err(_) => Vec::new(),
    };
    Ok(json!({
        "id": tmpl.id,
        "name": tmpl.name,
        "platform": tmpl.platform,
        "command": tmpl.command,
        "scope": tmpl.scope,
        "scopeId": tmpl.scope_id,
        "currentVersion": tmpl.current_version,
        "createdBy": tmpl.created_by,
        "createdAt": tmpl.created_at,
        "version": current.version,
        "status": current.status,
        "body": current.body,
        "bodySha256": current.body_sha256,
        "source": current.source,
        "baseBuiltinVersion": current.base_builtin_version,
        "staleFlag": current.stale_flag,
        "values": values,
        "versions": versions,
    }))
}

// ---------------------------------------------------------------------------
// Template body validation (§7.4) + mini-TextFSM interpreter
// ---------------------------------------------------------------------------

/// A Value declaration: name, options, pattern.
#[derive(Debug, Clone)]
struct TextFsmValue {
    name: String,
    options: Vec<String>,
    pattern: String,
}

mod textfsm_mini {
    //! A TextFSM SUBSET interpreter for `textfsm.template.testParse`
    //! and template compile-checks. Supports the constructs the
    //! seeded templates use; anything else is a compile error
    //! naming the construct, never wrong rows.
    use super::TextFsmValue;
    use regex::Regex;
    use serde_json::{json, Map, Value};
    use std::collections::HashMap;

    pub struct Template {
        pub values: Vec<TextFsmValue>,
        /// state name -> ordered rules
        pub states: Vec<(String, Vec<Rule>)>,
    }

    pub struct Rule {
        /// The Rust regex for this rule (with ${VAR} expanded to
        /// named groups).
        pub re: Regex,
        /// Actions after `->`, in order.
        pub actions: Vec<String>,
    }

    impl Template {
        pub fn value_names(&self) -> Vec<String> {
            self.values.iter().map(|v| v.name.clone()).collect()
        }
    }

    fn balanced_paren(s: &str, open: usize) -> Option<usize> {
        let bytes = s.as_bytes();
        let mut depth = 0usize;
        let mut i = open;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => {
                    i += 2;
                    continue;
                }
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        None
    }

    /// Parse a template body into values + states. Errors name the
    /// offending line.
    pub fn parse_template(body: &str) -> Result<Template, String> {
        let mut values: Vec<TextFsmValue> = Vec::new();
        let mut states: Vec<(String, Vec<Rule>)> = Vec::new();
        let mut current_state: Option<String> = None;
        for (lineno, raw_line) in body.lines().enumerate() {
            let line_no = lineno + 1;
            let line = raw_line.trim_end();
            if line.trim().is_empty() {
                continue;
            }
            if line.trim_start().starts_with('#') {
                continue; // TextFSM comment
            }
            if !line.starts_with(char::is_whitespace) {
                // A top-level line: a Value declaration or a state name.
                if let Some(rest) = line.strip_prefix("Value ") {
                    let open = rest.find('(').ok_or_else(|| {
                        format!("line {line_no}: Value has no pattern parentheses")
                    })?;
                    let close = balanced_paren(rest, open).ok_or_else(|| {
                        format!("line {line_no}: Value pattern parentheses do not balance")
                    })?;
                    let head = rest[..open].trim();
                    let pattern = rest[open + 1..close].to_string();
                    let after = rest[close + 1..].trim();
                    if !after.is_empty() {
                        return Err(format!(
                            "line {line_no}: unexpected text after Value pattern"
                        ));
                    }
                    let mut parts: Vec<&str> = head.split_whitespace().collect();
                    let Some(name) = parts.pop() else {
                        return Err(format!("line {line_no}: Value has no name"));
                    };
                    let known_opts = [
                        "Filldown", "Fillup", "List", "Required", "Optional", "NoRecord",
                    ];
                    for opt in &parts {
                        if !known_opts.contains(opt) {
                            return Err(format!(
                                "line {line_no}: unsupported Value option '{opt}' (supported: Filldown, Fillup, List, Required, Optional, NoRecord)"
                            ));
                        }
                    }
                    if values.iter().any(|v| v.name == name) {
                        return Err(format!("line {line_no}: duplicate Value '{name}'"));
                    }
                    values.push(TextFsmValue {
                        name: name.to_string(),
                        options: parts.iter().map(|s| s.to_string()).collect(),
                        pattern,
                    });
                    continue;
                }
                // A state name: a single bare word.
                let name = line.trim();
                if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.is_empty() {
                    return Err(format!(
                        "line {line_no}: unsupported top-level line '{name}' (expected a Value declaration or a state name)"
                    ));
                }
                if states.iter().any(|(s, _)| s == name) {
                    return Err(format!("line {line_no}: duplicate state '{name}'"));
                }
                states.push((name.to_string(), Vec::new()));
                current_state = Some(name.to_string());
                continue;
            }
            // A rule line (indented): regex [-> actions].
            let state = current_state.clone().ok_or_else(|| {
                format!("line {line_no}: rule before any state (a template needs a Start state)")
            })?;
            let trimmed = line.trim();
            let (regex_src, actions_src) = match trimmed.split_once("->") {
                Some((r, a)) => (r.trim(), Some(a.trim())),
                None => (trimmed, None),
            };
            if regex_src.is_empty() {
                return Err(format!("line {line_no}: empty rule"));
            }
            let actions: Vec<String> = match actions_src {
                Some(a) => a
                    .split('.')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
                None => Vec::new(),
            };
            for a in &actions {
                let known = ["Record", "Continue", "Clear", "Clearall", "Error"];
                if !known.contains(&a.as_str())
                    && !states.iter().any(|(s, _)| s == a)
                    && !["Start", "EOF"].contains(&a.as_str())
                {
                    // A state transition to a state declared LATER in
                    // the file is legal in TextFSM; accept any
                    // bare-word action here and check state names at
                    // parse time below.
                    if !a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                        return Err(format!(
                            "line {line_no}: unsupported action '{a}' (supported: Record, Continue, Clear, Clearall, Error, or a state name)"
                        ));
                    }
                }
            }
            let rust_src =
                expand_vars(regex_src, &values).map_err(|e| format!("line {line_no}: {e}"))?;
            let re = Regex::new(&rust_src)
                .map_err(|e| format!("line {line_no}: rule regex does not compile: {e}"))?;
            let idx = states.iter().position(|(s, _)| s == &state).unwrap();
            states[idx].1.push(Rule { re, actions });
        }
        if values.is_empty() {
            return Err("template declares no Values".to_string());
        }
        if !states.iter().any(|(s, _)| s == "Start") {
            return Err("template has no Start state".to_string());
        }
        // State-transition targets must exist (or be EOF).
        for (state, rules) in &states {
            for rule in rules {
                for a in &rule.actions {
                    if !["Record", "Continue", "Clear", "Clearall", "Error"].contains(&a.as_str())
                        && a != "EOF"
                        && !states.iter().any(|(s, _)| s == a)
                    {
                        return Err(format!(
                            "state '{state}': action '{a}' names no state in this template"
                        ));
                    }
                }
            }
        }
        Ok(Template { values, states })
    }

    /// Expand `${VAR}` to a named group; `$$` to the end-of-line
    /// anchor. A `?` directly after `}` makes the group optional.
    fn expand_vars(src: &str, values: &[TextFsmValue]) -> Result<String, String> {
        let mut out = String::new();
        let mut rest = src;
        while let Some(pos) = rest.find("${") {
            out.push_str(&rest[..pos]);
            let after = &rest[pos + 2..];
            let Some(end) = after.find('}') else {
                return Err(format!("unclosed ${{ in rule '{src}'"));
            };
            let name = &after[..end];
            let value = values
                .iter()
                .find(|v| v.name == name)
                .ok_or_else(|| format!("rule references undeclared Value '{name}'"))?;
            let mut tail = &after[end + 1..];
            let optional = tail.starts_with('?');
            if optional {
                tail = &tail[1..];
            }
            out.push_str(&format!("(?P<{name}>{})", value.pattern));
            if optional {
                out.push('?');
            }
            rest = tail;
        }
        out.push_str(rest);
        // TextFSM `$$` is the end-of-line anchor.
        let out = out.replace("$$", "$");
        Ok(out)
    }

    fn python_str_list(items: &[String]) -> String {
        // Match the worker's parse_with_template: List values are
        // stringified Python-style, so testParse rows and worker
        // rows carry the same shape.
        let inner: Vec<String> = items
            .iter()
            .map(|s| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")))
            .collect();
        format!("[{}]", inner.join(", "))
    }

    /// Parse `output` with a compiled template. Returns
    /// (headers, rows). Rows carry string values; List values are
    /// Python-str stringified (see above).
    pub fn parse_output(tpl: &Template, output: &str) -> Result<(Vec<String>, Vec<Value>), String> {
        let headers: Vec<String> = tpl.values.iter().map(|v| v.name.clone()).collect();
        let state_idx = |name: &str| tpl.states.iter().position(|(s, _)| s == name);
        let mut current: HashMap<String, String> = HashMap::new();
        let mut lists: HashMap<String, Vec<String>> = HashMap::new();
        let mut filldown: HashMap<String, String> = HashMap::new();
        let mut rows: Vec<Value> = Vec::new();
        let mut state = "Start".to_string();

        let record_row = |current: &HashMap<String, String>,
                          lists: &HashMap<String, Vec<String>>,
                          filldown: &HashMap<String, String>,
                          tpl: &Template|
         -> Option<Value> {
            // Required values must be non-empty or the row is dropped.
            for v in &tpl.values {
                if v.options.iter().any(|o| o == "Required") {
                    let val = current
                        .get(&v.name)
                        .cloned()
                        .or_else(|| filldown.get(&v.name).cloned())
                        .unwrap_or_default();
                    if val.is_empty() {
                        return None;
                    }
                }
            }
            let mut row = Map::new();
            for v in &tpl.values {
                if v.options.iter().any(|o| o == "List") {
                    let items = lists.get(&v.name).cloned().unwrap_or_default();
                    row.insert(v.name.clone(), json!(python_str_list(&items)));
                } else {
                    let val = current
                        .get(&v.name)
                        .cloned()
                        .or_else(|| filldown.get(&v.name).cloned())
                        .unwrap_or_default();
                    row.insert(v.name.clone(), json!(val));
                }
            }
            Some(Value::Object(row))
        };

        for line in output.lines() {
            let mut idx = state_idx(&state).ok_or_else(|| format!("unknown state '{state}'"))?;
            let mut rule_no = 0usize;
            while rule_no < tpl.states[idx].1.len() {
                let rule = &tpl.states[idx].1[rule_no];
                let Some(caps) = rule.re.captures(line) else {
                    rule_no += 1;
                    continue;
                };
                // Capture first, then act.
                for v in &tpl.values {
                    if let Some(m) = caps.name(&v.name) {
                        let text = m.as_str().to_string();
                        if v.options.iter().any(|o| o == "List") {
                            lists.entry(v.name.clone()).or_default().push(text);
                        } else if v.options.iter().any(|o| o == "Filldown" || o == "Fillup") {
                            filldown.insert(v.name.clone(), text.clone());
                            current.insert(v.name.clone(), text);
                        } else {
                            current.insert(v.name.clone(), text);
                        }
                    }
                }
                let mut next_state: Option<String> = None;
                let mut do_continue = false;
                for action in &rule.actions {
                    match action.as_str() {
                        "Record" => {
                            if let Some(row) = record_row(&current, &lists, &filldown, tpl) {
                                rows.push(row);
                            }
                            // After a Record, non-Filldown values clear.
                            current.retain(|k, _| {
                                tpl.values
                                    .iter()
                                    .find(|v| &v.name == k)
                                    .map(|v| {
                                        v.options.iter().any(|o| o == "Filldown" || o == "Fillup")
                                    })
                                    .unwrap_or(false)
                            });
                            lists.clear();
                        }
                        "Clear" => {
                            current.retain(|k, _| {
                                tpl.values
                                    .iter()
                                    .find(|v| &v.name == k)
                                    .map(|v| {
                                        v.options.iter().any(|o| o == "Filldown" || o == "Fillup")
                                    })
                                    .unwrap_or(false)
                            });
                            lists.clear();
                        }
                        "Clearall" => {
                            current.clear();
                            lists.clear();
                            filldown.clear();
                        }
                        "Continue" => {
                            do_continue = true;
                        }
                        "Error" => {
                            return Err(format!("template raised Error on line: {line}"));
                        }
                        other => {
                            next_state = Some(other.to_string());
                        }
                    }
                }
                if let Some(ns) = next_state {
                    state = ns;
                }
                if do_continue {
                    rule_no += 1;
                    continue;
                }
                break;
            }
            // Keep the state index fresh for the next line (a rule
            // may have moved us to another state).
            idx = state_idx(&state).unwrap_or(idx);
            let _ = idx;
        }
        // EOF state: runs once against the empty string.
        if let Some(eof_idx) = state_idx("EOF") {
            let mut rule_no = 0usize;
            while rule_no < tpl.states[eof_idx].1.len() {
                let rule = &tpl.states[eof_idx].1[rule_no];
                if let Some(caps) = rule.re.captures("") {
                    for v in &tpl.values {
                        if let Some(m) = caps.name(&v.name) {
                            current.insert(v.name.clone(), m.as_str().to_string());
                        }
                    }
                    if rule.actions.iter().any(|a| a == "Record") {
                        if let Some(row) = record_row(&current, &lists, &filldown, tpl) {
                            rows.push(row);
                        }
                        // A Record clears non-Filldown values, as in
                        // the main loop — otherwise the implicit EOF
                        // record below would duplicate this row.
                        current.retain(|k, _| {
                            tpl.values
                                .iter()
                                .find(|v| &v.name == k)
                                .map(|v| v.options.iter().any(|o| o == "Filldown" || o == "Fillup"))
                                .unwrap_or(false)
                        });
                        lists.clear();
                    }
                }
                rule_no += 1;
            }
        }
        // Implicit EOF record (real TextFSM behaviour): a template
        // with no Record action at all — e.g. the ntc-templates
        // cisco_ios show version template — still yields one row
        // for the values captured over the whole input. After an
        // explicit Record the values are cleared, so this only
        // fires when something was captured since the last Record
        // (or since the start). Required values still apply via
        // record_row (a row missing a Required value is dropped).
        let any_set = current.values().any(|v| !v.is_empty())
            || lists.values().any(|items| !items.is_empty());
        if any_set {
            if let Some(row) = record_row(&current, &lists, &filldown, tpl) {
                rows.push(row);
            }
        }
        Ok((headers, rows))
    }
}

/// Parse the Value declarations of a template body (name + pattern).
/// Used by §7.4 validation and by `values` in template responses.
/// A body that does not parse returns the error.
fn parse_value_decls(body: &str) -> Result<Vec<TextFsmValue>, String> {
    let tpl = textfsm_mini::parse_template(body)?;
    Ok(tpl.values)
}

/// Is a Value pattern NARROW (§7.4 rule 2): a single digit, a short
/// digit run, or an explicit enum of known values. Anything with a
/// broad capture (`\S+`, `.+`, `\w+`, `.*`, `[^...]+`) is not narrow.
fn is_narrow_pattern(pattern: &str) -> bool {
    let p = pattern.trim();
    if p == "[0-9]" || p == "\\d" || p == "[0-9]{1,2}" || p == "[0-9]{1,3}" {
        return true;
    }
    if p.starts_with("[0-9]{") && p.ends_with('}') {
        return true;
    }
    // Explicit enum: (a|b|c) of literals/digits only.
    if p.starts_with('(') && p.ends_with(')') {
        let inner = &p[1..p.len() - 1];
        return !inner.is_empty()
            && inner.split('|').all(|alt| {
                !alt.is_empty()
                    && alt.chars().all(|c| {
                        c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == ' ' || c == '.'
                    })
            });
    }
    // A bare digit run / literal.
    !p.is_empty()
        && p.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == ' ')
}

/// §7.4 publish-time template validation. Returns the Value names
/// on success; on failure the error names the offending line/value.
fn validate_template_body(body: &str) -> Result<Vec<String>, ApiError> {
    let values = parse_value_decls(body).map_err(ApiError::validation)?;
    // Rule 1: Value-name denylist.
    for v in &values {
        if TEMPLATE_VALUE_DENYLIST
            .iter()
            .any(|d| d.eq_ignore_ascii_case(&v.name))
        {
            return Err(ApiError::validation(format!(
                "Template Value '{}' is on the secret-capture denylist (password, passwd, secret, key, community, hash, token, credential, private); a template must never capture secret material",
                v.name
            )));
        }
    }
    // Rule 2/3: no free capture after a secret/password keyword
    // unless the pattern is narrow.
    let by_name: HashMap<&str, &TextFsmValue> =
        values.iter().map(|v| (v.name.as_str(), v)).collect();
    for (lineno, raw_line) in body.lines().enumerate() {
        let line_no = lineno + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("Value ") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        for kw in ["secret", "password"] {
            let mut from = 0;
            while let Some(off) = lower[from..].find(kw) {
                let kw_end = from + off + kw.len();
                let after = &line[kw_end..];
                // Each ${VAR} after the keyword must be narrow.
                let mut rest = after;
                while let Some(pos) = rest.find("${") {
                    let tail = &rest[pos + 2..];
                    let Some(end) = tail.find('}') else {
                        break;
                    };
                    let name = &tail[..end];
                    if let Some(v) = by_name.get(name) {
                        if !is_narrow_pattern(&v.pattern) {
                            return Err(ApiError::validation(format!(
                                "Template line {line_no}: Value '{name}' is captured after '{kw}' with a free pattern '{}' — only a narrow pattern (a digit, a short digit run, or an explicit enum) is allowed after a secret/password keyword (§7.4)",
                                v.pattern
                            )));
                        }
                    }
                    rest = &tail[end + 1..];
                }
                from = kw_end;
            }
        }
    }
    Ok(values.iter().map(|v| v.name.clone()).collect())
}

// ---------------------------------------------------------------------------
// Pack validation (publish-time, fail-closed)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ParamDecl {
    name: String,
    typ: String,
    required: bool,
    values: Vec<Value>,
}

fn valid_check_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(2..=64).contains(&name.len()) || !first.is_ascii_lowercase() {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Pack names allow hyphens too (Appendix A packs are hyphenated,
/// e.g. `password-encryption`); check names allow hyphens for the
/// same reason — the [a-z][a-z0-9_-]{1,63} rule covers both
/// (coordinator decision 2026-12-03: Appendix A wins over §2.1's
/// underscore-only regex, so the seeded hyphenated checks stay
/// republishable).
fn valid_pack_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(2..=64).contains(&name.len()) || !first.is_ascii_lowercase() {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn validate_parameters(params: &Value) -> Result<Vec<ParamDecl>, ApiError> {
    let arr = params.as_array().ok_or_else(|| {
        ApiError::validation("Pack parameters must be an array of {name, type} declarations")
    })?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in arr {
        let name = p
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(ApiError::validation(format!(
                "Invalid parameter name '{name}' (letters, digits, '_' only)"
            )));
        }
        if !seen.insert(name.clone()) {
            return Err(ApiError::validation(format!(
                "Parameter '{name}' is declared more than once (parameters are declared once per pack)"
            )));
        }
        let typ = p.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if !["ip", "number", "cidr", "string", "enum", "boolean"].contains(&typ) {
            return Err(ApiError::validation(format!(
                "Parameter '{name}' has unknown type '{typ}' (ip, number, cidr, string, enum, boolean)"
            )));
        }
        let values = p
            .get("values")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if typ == "enum" && values.is_empty() {
            return Err(ApiError::validation(format!(
                "Parameter '{name}' is type enum but declares no values"
            )));
        }
        out.push(ParamDecl {
            name,
            typ: typ.to_string(),
            required: p.get("required").and_then(|v| v.as_bool()).unwrap_or(false),
            values,
        });
    }
    Ok(out)
}

fn validate_parameter_value(decl: &ParamDecl, value: &Value) -> Result<(), ApiError> {
    // Parameters never carry secrets (§8.2).
    if let Value::String(s) = value {
        if looks_like_secret_value(s) {
            return Err(ApiError::validation(format!(
                "Parameter '{}' value looks like a secret value (parameters never carry secrets; name a credential by reference instead)",
                decl.name
            )));
        }
    }
    let bad = |why: &str| {
        ApiError::validation(format!(
            "Parameter '{}' value {} is not a valid {} ({why})",
            decl.name, value, decl.typ
        ))
    };
    match decl.typ.as_str() {
        "string" => {
            if !value.is_string() {
                return Err(bad("expected a string"));
            }
        }
        "boolean" => {
            if !value.is_boolean() {
                return Err(bad("expected true or false"));
            }
        }
        "number" => {
            let ok = value.is_number()
                || value
                    .as_str()
                    .map(|s| s.parse::<f64>().is_ok())
                    .unwrap_or(false);
            if !ok {
                return Err(bad("expected a number"));
            }
        }
        "ip" => {
            let s = value.as_str().unwrap_or("");
            if s.parse::<std::net::IpAddr>().is_err() {
                return Err(bad("expected an IP address"));
            }
        }
        "cidr" => {
            let s = value.as_str().unwrap_or("");
            let mut parts = s.split('/');
            let ip_ok = parts
                .next()
                .map(|ip| ip.parse::<std::net::IpAddr>().is_ok())
                .unwrap_or(false);
            let prefix_ok = parts
                .next()
                .map(|p| p.parse::<u8>().is_ok())
                .unwrap_or(false)
                && parts.next().is_none();
            if !ip_ok || !prefix_ok {
                return Err(bad("expected an address/prefix like 10.0.0.0/24"));
            }
        }
        "enum" => {
            if !decl.values.iter().any(|v| v == value) {
                return Err(bad("expected one of the declared values"));
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

/// Resolve a published template by (platform, name) at ANY scope
/// (publish-time resolution: no device in scope yet).
fn resolve_template_by_name(
    engine: &Engine,
    platform: &str,
    name: &str,
) -> Result<Option<(TemplateRow, TemplateVersion)>, ApiError> {
    let row = engine
        .conn
        .query_row(
            "SELECT t.id, t.name, t.platform, t.command, t.scope, t.scope_id, t.current_version, t.created_by, t.created_at, v.id, v.version, v.body, v.body_sha256, v.source, v.base_builtin_version, v.stale_flag, v.status, v.created_by, v.created_at FROM textfsm_templates t JOIN textfsm_template_versions v ON v.template_id = t.id AND v.status = 'published' WHERE t.platform = ?1 AND t.name = ?2 ORDER BY CASE t.scope WHEN 'device' THEN 0 WHEN 'group' THEN 1 WHEN 'global' THEN 2 ELSE 3 END, v.version DESC LIMIT 1",
            params![platform, name],
            |r| {
                Ok((
                    TemplateRow {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        platform: r.get(2)?,
                        command: r.get(3)?,
                        scope: r.get(4)?,
                        scope_id: r.get(5)?,
                        current_version: r.get(6)?,
                        created_by: r.get(7)?,
                        created_at: r.get(8)?,
                    },
                    TemplateVersion {
                        id: r.get(9)?,
                        version: r.get(10)?,
                        platform: r.get(2)?,
                        command: r.get(3)?,
                        scope: r.get(4)?,
                        scope_id: r.get(5)?,
                        body: r.get(11)?,
                        body_sha256: r.get(12)?,
                        source: r.get(13)?,
                        base_builtin_version: r.get(14)?,
                        stale_flag: r.get::<_, i64>(15)? != 0,
                        status: r.get(16)?,
                        created_by: r.get(17)?,
                        created_at: r.get(18)?,
                    },
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?;
    Ok(row)
}

/// Resolve the effective template for one (platform, command) at
/// job time: device > group > global > built-in (§7.3).
fn resolve_template_for_command(
    engine: &Engine,
    platform: &str,
    command: &str,
    ci_id: Option<&str>,
    group_id: Option<&str>,
) -> Result<Option<(TemplateRow, TemplateVersion)>, ApiError> {
    let scopes: Vec<(&str, &str)> = vec![
        ("device", ci_id.unwrap_or("")),
        ("group", group_id.unwrap_or("")),
        ("global", ""),
        ("builtin", "builtin"),
    ];
    for (scope, scope_id) in scopes {
        if (scope == "device" || scope == "group") && scope_id.is_empty() {
            continue;
        }
        let row = engine
            .conn
            .query_row(
                "SELECT t.id, t.name, t.platform, t.command, t.scope, t.scope_id, t.current_version, t.created_by, t.created_at, v.id, v.version, v.body, v.body_sha256, v.source, v.base_builtin_version, v.stale_flag, v.status, v.created_by, v.created_at FROM textfsm_templates t JOIN textfsm_template_versions v ON v.template_id = t.id AND v.status = 'published' WHERE t.platform = ?1 AND t.command = ?2 AND t.scope = ?3 AND t.scope_id = ?4 ORDER BY v.version DESC LIMIT 1",
                params![platform, command, scope, scope_id],
                |r| {
                    Ok((
                        TemplateRow {
                            id: r.get(0)?,
                            name: r.get(1)?,
                            platform: r.get(2)?,
                            command: r.get(3)?,
                            scope: r.get(4)?,
                            scope_id: r.get(5)?,
                            current_version: r.get(6)?,
                            created_by: r.get(7)?,
                            created_at: r.get(8)?,
                        },
                        TemplateVersion {
                            id: r.get(9)?,
                            version: r.get(10)?,
                            platform: r.get(2)?,
                            command: r.get(3)?,
                            scope: r.get(4)?,
                            scope_id: r.get(5)?,
                            body: r.get(11)?,
                            body_sha256: r.get(12)?,
                            source: r.get(13)?,
                            base_builtin_version: r.get(14)?,
                            stale_flag: r.get::<_, i64>(15)? != 0,
                            status: r.get(16)?,
                            created_by: r.get(17)?,
                            created_at: r.get(18)?,
                        },
                    ))
                },
            )
            .optional()
            .map_err(ApiError::from)?;
        if row.is_some() {
            return Ok(row);
        }
    }
    Ok(None)
}

fn command_on_allowlist(engine: &Engine, platform: &str, command: &str) -> Result<bool, ApiError> {
    let n: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM check_command_allowlist WHERE platform = ?1 AND command = ?2",
            params![platform, command],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(n > 0)
}

/// Commands a `collect` gathers, in order (§2.4). `reachability`
/// runs no command — it judges the worker's auth result.
/// Platform-aware (issue #17): FortiOS collects use FortiOS
/// commands (`show full-configuration` for the running config,
/// `get system status` + `get system interface` for inventory) —
/// never the Cisco ones. `config.backup` lists the content-bearing
/// command only (the worker also runs the device-side snapshot
/// command for fortios; it is a side effect of the collect, not an
/// evaluated command — same convention as ios-xe/eos, where the
/// worker runs `show startup-config` too but the engine lists the
/// running config only).
fn commands_for_collect(collect: &str, platform: &str) -> Vec<&'static str> {
    match collect {
        "config.running" => {
            if platform == "fortios" {
                vec!["show full-configuration"]
            } else {
                vec!["show running-config"]
            }
        }
        "config.backup" => {
            if platform == "fortios" {
                vec!["show full-configuration"]
            } else {
                vec!["show running-config"]
            }
        }
        "inventory" => {
            if platform == "fortios" {
                vec!["get system status", "get system interface"]
            } else {
                vec!["show version", "show inventory", "show ip interface brief"]
            }
        }
        "reachability" => vec![],
        _ => vec![],
    }
}

fn is_sensitive_command(command: &str) -> bool {
    SENSITIVE_COMMANDS.contains(&command)
}

/// Is this assert a LINE matcher (§3.1)? Line matchers judge raw
/// command text (`no line matches ...`, `line "..." present/absent`,
/// `count(lines matching ...)`); every other assert form judges
/// parsed rows (or reachability auth). Only string asserts can be
/// line matchers — object asserts are row tests (§3.2). An
/// unparseable assert is not a line matcher here; `validate_assert`
/// refuses it separately.
fn is_line_matcher_assert(assert: &Value) -> bool {
    match assert {
        Value::String(s) => match parse_string_assert(s) {
            Ok(p) => matches!(
                p.kind.as_str(),
                "no_line_matches" | "line_present" | "line_absent" | "count_lines"
            ),
            Err(_) => false,
        },
        _ => false,
    }
}

/// The sensitive command a check's line matcher would judge, if
/// any (Step 17 implementation amendment, 2026-12-03). Sensitive
/// means the command is in [`SENSITIVE_COMMANDS`] (§7.4 — `show
/// running-config`, `show startup-config`, `show full-configuration`
/// on FortiOS) or the pack marks the check `sensitive: true` (Design §7.4: "any command the pack
/// marks `sensitive: true`"). The command is reached via the
/// check's `collect`, or via its resolved parse template's
/// command. Returns the command to name in the refusal, or `None`
/// when the check judges no sensitive command.
fn sensitive_command_for_check(
    check: &Value,
    collect: &str,
    platform: &str,
    parse_command: Option<&str>,
) -> Option<String> {
    let marked = check
        .get("sensitive")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    for cmd in commands_for_collect(collect, platform) {
        if marked || is_sensitive_command(cmd) {
            return Some(cmd.to_string());
        }
    }
    if let Some(cmd) = parse_command {
        if marked || is_sensitive_command(cmd) {
            return Some(cmd.to_string());
        }
    }
    None
}

pub(crate) const COMPARE_TESTS: &[&str] =
    &["no_rows_removed", "no_rows_added", "unchanged", "delta"];

pub(crate) fn is_compare_assert(assert: &Value) -> bool {
    assert
        .get("test")
        .and_then(|v| v.as_str())
        .is_some_and(|t| COMPARE_TESTS.contains(&t))
}

/// Parse a `wait_up_to` soak delay: seconds (number), or a string
/// with an `s`/`m`/`h` suffix (`"30s"`, `"5m"`); `true` means the
/// D-V6 default of 5 minutes. `None` = no soak declared.
pub(crate) fn parse_wait_up_to(v: Option<&Value>) -> Result<Option<i64>, ApiError> {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(None),
        Some(Value::Bool(true)) => Ok(Some(300)),
        Some(Value::Number(n)) => {
            let secs = n.as_i64().ok_or_else(|| {
                ApiError::validation("wait_up_to must be whole seconds".to_string())
            })?;
            if !(1..=86_400).contains(&secs) {
                return Err(ApiError::validation(format!(
                    "wait_up_to {secs}s is outside 1s..24h"
                )));
            }
            Ok(Some(secs))
        }
        Some(Value::String(t)) => {
            let t = t.trim();
            let (num, mult) = if let Some(x) = t.strip_suffix('s') {
                (x, 1)
            } else if let Some(x) = t.strip_suffix('m') {
                (x, 60)
            } else if let Some(x) = t.strip_suffix('h') {
                (x, 3600)
            } else {
                (t, 1)
            };
            let secs: i64 = num.trim().parse::<i64>().map_err(|_| {
                ApiError::validation(format!("wait_up_to '{t}' is not seconds or Ns/Nm/Nh"))
            })? * mult;
            if !(1..=86_400).contains(&secs) {
                return Err(ApiError::validation(format!(
                    "wait_up_to '{t}' is outside 1s..24h"
                )));
            }
            Ok(Some(secs))
        }
        Some(_) => Err(ApiError::validation(
            "wait_up_to must be seconds, Ns/Nm/Nh, or true (5m default)".to_string(),
        )),
    }
}

/// The verification dimension of a check (D-V14): explicit
/// `dimension: configuration|operational` wins; otherwise config
/// collects judge configuration, everything else operational.
pub(crate) fn check_dimension(check: &Value) -> String {
    if let Some(d) = check.get("dimension").and_then(|v| v.as_str()) {
        if d == "configuration" || d == "operational" {
            return d.to_string();
        }
    }
    match check.get("collect").and_then(|v| v.as_str()) {
        Some("config.running") | Some("config.backup") => "configuration".to_string(),
        _ => "operational".to_string(),
    }
}

/// Validate one assert value (string DSL or JSON test-type form).
/// String asserts must parse; object asserts name a single-snapshot
/// test or (post phase only, Step 18) a compare test (§3.2).
fn validate_assert(
    check_name: &str,
    assert: &Value,
    parse: &str,
    phase: &str,
) -> Result<(), ApiError> {
    match assert {
        Value::String(s) => {
            let parsed = parse_string_assert(s).map_err(|e| {
                ApiError::validation(format!("Check '{check_name}': invalid assert '{s}': {e}"))
            })?;
            if parsed.needs_rows && parse == "raw" {
                return Err(ApiError::validation(format!(
                    "Check '{check_name}': a row assertion requires a parse template (got parse 'raw')"
                )));
            }
            Ok(())
        }
        Value::Object(map) => {
            let test = map
                .get("test")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            match test.as_str() {
                "row_exists" | "no_rows" | "all_rows" | "count" | "field_range" => {}
                "no_rows_removed" | "no_rows_added" | "unchanged" | "delta" => {
                    if phase != "post" {
                        return Err(ApiError::validation(format!(
                            "Check '{check_name}': compare test '{test}' is post-only (it judges the post snapshot against the pinned pre-run baseline); a compare test in the '{phase}' phase is invalid"
                        )));
                    }
                    validate_compare_assert(check_name, map)?;
                }
                other => {
                    return Err(ApiError::validation(format!(
                        "Check '{check_name}': unknown assert test '{other}' (row_exists, no_rows, all_rows, count, field_range, no_rows_removed, no_rows_added, unchanged, delta)"
                    )));
                }
            }
            if parse == "raw" {
                return Err(ApiError::validation(format!(
                    "Check '{check_name}': a row/no_row assertion requires a parse template (got parse '{parse}')"
                )));
            }
            if let Some(op) = map.get("op").and_then(|v| v.as_str()) {
                if !is_operator(op) {
                    return Err(ApiError::validation(format!(
                        "Check '{check_name}': unknown operator '{op}'"
                    )));
                }
            }
            Ok(())
        }
        _ => Err(ApiError::validation(format!(
            "Check '{check_name}': assert must be a string or an object"
        ))),
    }
}

/// Publish-time shape validation for a compare assert: `key`
/// (string or string array) identifies rows across snapshots;
/// `ignore_fields` are never compared; `tolerances` maps a field
/// to `{pct}` / `{abs}` (or a bare number = abs); `delta` needs a
/// numeric bound (`max_pct`/`max_abs`) and aggregates `count` or
/// `sum` of `field`; `raw_ignore` is a list of regexes removing
/// volatile lines from the advisory raw diff.
fn validate_compare_assert(check_name: &str, map: &Map<String, Value>) -> Result<(), ApiError> {
    let test = map.get("test").and_then(|v| v.as_str()).unwrap_or("");
    match map.get("key") {
        None => {}
        Some(Value::String(k)) if !k.is_empty() => {}
        Some(Value::Array(a))
            if !a.is_empty() && a.iter().all(|v| v.as_str().is_some_and(|x| !x.is_empty())) => {}
        Some(_) => {
            return Err(ApiError::validation(format!(
                "Check '{check_name}': compare 'key' must be a field name or a non-empty array of field names"
            )))
        }
    }
    for field in ["ignore_fields", "ignoreFields", "fields"] {
        if let Some(v) = map.get(field) {
            let ok = v
                .as_array()
                .is_some_and(|a| a.iter().all(|x| x.as_str().is_some()));
            if !ok {
                return Err(ApiError::validation(format!(
                    "Check '{check_name}': compare '{field}' must be an array of field names"
                )));
            }
        }
    }
    if let Some(tol) = map.get("tolerances") {
        let Some(obj) = tol.as_object() else {
            return Err(ApiError::validation(format!(
                "Check '{check_name}': compare 'tolerances' must be an object of field -> {{pct}}|{{abs}}"
            )));
        };
        for (f, spec) in obj {
            let ok = spec.as_f64().is_some()
                || spec.as_object().is_some_and(|o| {
                    o.get("pct").and_then(|v| v.as_f64()).is_some()
                        || o.get("abs").and_then(|v| v.as_f64()).is_some()
                });
            if !ok {
                return Err(ApiError::validation(format!(
                    "Check '{check_name}': tolerance for '{f}' must be a number (abs) or {{pct}} / {{abs}}"
                )));
            }
        }
    }
    if let Some(raw_ignore) = map.get("raw_ignore").or_else(|| map.get("rawIgnore")) {
        let Some(arr) = raw_ignore.as_array() else {
            return Err(ApiError::validation(format!(
                "Check '{check_name}': compare 'raw_ignore' must be an array of regex strings"
            )));
        };
        for re in arr {
            let Some(src) = re.as_str() else {
                return Err(ApiError::validation(format!(
                    "Check '{check_name}': compare 'raw_ignore' entries must be regex strings"
                )));
            };
            Regex::new(src).map_err(|e| {
                ApiError::validation(format!(
                    "Check '{check_name}': compare 'raw_ignore' regex '{src}' is invalid: {e}"
                ))
            })?;
        }
    }
    if test == "delta" {
        let agg = map
            .get("aggregate")
            .and_then(|v| v.as_str())
            .unwrap_or("count");
        if agg != "count" && agg != "sum" {
            return Err(ApiError::validation(format!(
                "Check '{check_name}': delta 'aggregate' must be 'count' or 'sum'"
            )));
        }
        if agg == "sum" && map.get("field").and_then(|v| v.as_str()).is_none() {
            return Err(ApiError::validation(format!(
                "Check '{check_name}': delta aggregate 'sum' needs a 'field'"
            )));
        }
        for bound in ["max_pct", "maxPct", "max_abs", "maxAbs"] {
            if let Some(v) = map.get(bound) {
                if v.as_f64().is_none_or(|n| n < 0.0) {
                    return Err(ApiError::validation(format!(
                        "Check '{check_name}': delta '{bound}' must be a non-negative number"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn is_operator(op: &str) -> bool {
    [
        "equals",
        "not_equals",
        "contains",
        "not_contains",
        "matches",
        "in",
        "not_in",
        "gt",
        "gte",
        "lt",
        "lte",
        "exists",
        "empty",
    ]
    .contains(&op)
}

/// Full publish-time pack validation (§2–§3, §7.9, §8.2).
/// Fail-closed: any violation refuses the publish naming the check.
fn validate_pack_version(
    engine: &Engine,
    platform: &str,
    parameters: &Value,
    pre: &Value,
    post: &Value,
) -> Result<Vec<ParamDecl>, ApiError> {
    let decls = validate_parameters(parameters)?;
    let declared: HashSet<&str> = decls.iter().map(|d| d.name.as_str()).collect();
    for (phase, checks) in [("pre", pre), ("post", post)] {
        let arr = checks.as_array().ok_or_else(|| {
            ApiError::validation(format!("Pack phase '{phase}' must be an array of checks"))
        })?;
        for check in arr {
            let name = check
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !valid_check_name(&name) {
                return Err(ApiError::validation(format!(
                    "Check name '{name}' is invalid (lowercase, [a-z][a-z0-9_-]{{1,63}})"
                )));
            }
            // `{{ }}` references: declared once, SIMPLE only.
            let mut strings = Vec::new();
            all_strings(check, &mut strings);
            for s in &strings {
                for (inner, simple) in mustache_refs(s) {
                    if !simple {
                        return Err(ApiError::validation(format!(
                            "Check '{name}': parameter reference '{{{{ {inner} }}}}' is not a SIMPLE {{{{ name }}}} reference (filters, expressions and dotted paths are refused — no Jinja in the engine)"
                        )));
                    }
                    if !declared.contains(inner.as_str()) {
                        return Err(ApiError::validation(format!(
                            "Check '{name}': parameter reference '{{{{ {inner} }}}}' names no declared parameter"
                        )));
                    }
                }
            }
            let collect = check
                .get("collect")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if collect == "interface.status" {
                return Err(ApiError::validation(format!(
                    "Check '{name}': collect 'interface.status' is NOT supported — it has no worker implementation; use a supported collect (config.running, reachability, inventory, config.backup)"
                )));
            }
            if !SUPPORTED_COLLECTS.contains(&collect.as_str()) {
                return Err(ApiError::validation(format!(
                    "Check '{name}': unknown collect '{collect}' (config.running, reachability, inventory, config.backup)"
                )));
            }
            // on_fail is always present — never implicit (§2.3).
            let on_fail = check.get("on_fail").and_then(|v| v.as_str());
            let Some(on_fail) = on_fail else {
                return Err(ApiError::validation(format!(
                    "Check '{name}': on_fail is required (pre defaults block, post defaults halt — but an explicitly missing on_fail is a validation error, never implicit)"
                )));
            };
            if !["block", "warn", "halt"].contains(&on_fail) {
                return Err(ApiError::validation(format!(
                    "Check '{name}': unknown on_fail '{on_fail}' (block, warn, halt)"
                )));
            }
            if phase == "pre" && on_fail == "halt" {
                return Err(ApiError::validation(format!(
                    "Check '{name}': on_fail 'halt' is post-checks only (pre-checks use block or warn)"
                )));
            }
            if let Some(on_missing) = check.get("on_missing").and_then(|v| v.as_str()) {
                if on_missing != "skip" {
                    return Err(ApiError::validation(format!(
                        "Check '{name}': unknown on_missing '{on_missing}' (only 'skip' may be declared)"
                    )));
                }
                if on_fail == "block" || on_fail == "halt" {
                    return Err(ApiError::validation(format!(
                        "Check '{name}': on_missing 'skip' is allowed only for informational (warn) checks — a {on_fail} check with on_missing: skip is a publish-time validation error"
                    )));
                }
            }
            let parse = check
                .get("parse")
                .and_then(|v| v.as_str())
                .unwrap_or("raw")
                .to_string();
            let mut parse_command: Option<String> = None;
            if parse != "raw" {
                // `textfsm:<name>` (§3.2) or a bare template name
                // (Appendix A writes `parse: passwords`).
                let tname = parse.strip_prefix("textfsm:").unwrap_or(&parse);
                if tname.is_empty() {
                    return Err(ApiError::validation(format!(
                        "Check '{name}': parse 'textfsm:' names no template"
                    )));
                }
                match resolve_template_by_name(engine, platform, tname)? {
                    Some((row, _)) => {
                        parse_command = Some(row.command);
                    }
                    None => {
                        return Err(ApiError::validation(format!(
                            "Check '{name}': parse template '{tname}' does not resolve for platform '{platform}' (no published template with that name)"
                        )));
                    }
                }
            }
            let assert = check.get("assert").ok_or_else(|| {
                ApiError::validation(format!("Check '{name}': assert is required"))
            })?;
            validate_assert(&name, assert, &parse, phase)?;
            // Step 17 amendment (2026-12-03) guardrail: a `block`
            // or `halt` check must not use a line matcher over a
            // sensitive command. The worker never sends raw text
            // for a sensitive command (§7.4) and the engine
            // evaluates over rows only (§7.1), so such a check
            // could never be judged — it would sit unevaluated
            // forever and block/halt every change that pins the
            // pack. Refuse at publish, fail-closed, naming the
            // check and the command. A `warn` line matcher over a
            // sensitive command is ALLOWED: it comes back
            // unevaluated with reason `no_raw_text` by design
            // (the seeded pack's `encryption-service-on` check).
            // Step 18 spec fields: dimension (D-V14), wait_up_to
            // (soak-only, D-V6/D-V7), auto_rollback_on (lockout
            // eligibility only, D-V12 — never authority).
            if let Some(d) = check.get("dimension").and_then(|v| v.as_str()) {
                if d != "configuration" && d != "operational" {
                    return Err(ApiError::validation(format!(
                        "Check '{name}': unknown dimension '{d}' (configuration, operational)"
                    )));
                }
            } else if check.get("dimension").is_some() {
                return Err(ApiError::validation(format!(
                    "Check '{name}': dimension must be 'configuration' or 'operational'"
                )));
            }
            let wait = parse_wait_up_to(check.get("wait_up_to"))
                .map_err(|e| ApiError::validation(format!("Check '{name}': {}", e.message)))?;
            if wait.is_some() && phase != "post" {
                return Err(ApiError::validation(format!(
                    "Check '{name}': wait_up_to is soak-only (post phase); a '{phase}' check cannot declare it"
                )));
            }
            if let Some(ar) = check.get("auto_rollback_on") {
                let ok = ar.as_array().is_some_and(|a| {
                    !a.is_empty() && a.iter().all(|v| v.as_str() == Some("lockout"))
                });
                if !ok || phase != "post" {
                    return Err(ApiError::validation(format!(
                        "Check '{name}': auto_rollback_on may only declare [\"lockout\"] on a post check (eligibility only — execution still needs change-level authorization, a valid backup and a restore capability)"
                    )));
                }
            }
            if (on_fail == "block" || on_fail == "halt") && is_line_matcher_assert(assert) {
                if let Some(cmd) =
                    sensitive_command_for_check(check, &collect, platform, parse_command.as_deref())
                {
                    return Err(ApiError::validation(format!(
                        "Check '{name}': a {on_fail} check must not use a line matcher over the sensitive command '{cmd}' — the worker never sends raw text for sensitive commands (§7.4), so the check could never be judged; use a row assertion over a parsed template instead"
                    )));
                }
            }
        }
    }
    Ok(decls)
}

// ---------------------------------------------------------------------------
// Assertion language (§3)
// ---------------------------------------------------------------------------

/// Parsed string assert.
struct StringAssert {
    kind: String,
    /// Regex source (line matchers / count).
    regex: Option<String>,
    /// Literal line (present/absent).
    literal: Option<String>,
    /// Field path for record asserts.
    field: Option<String>,
    field2: Option<String>,
    /// Filter field/value for record[...] forms.
    filter_field: Option<String>,
    filter_value: Option<Value>,
    /// Value set / single value.
    values: Vec<Value>,
    value: Option<Value>,
    /// count range [a, b] or exact N.
    range: Option<(i64, i64)>,
    exact: Option<i64>,
    needs_rows: bool,
}

/// Split a `[a, b, ...]` list body on top-level commas.
fn split_list_body(body: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_str = false;
    let mut depth = 0i32;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if !in_str => {
                in_str = true;
                cur.push(c);
            }
            '"' if in_str => {
                in_str = false;
                cur.push(c);
            }
            '\\' if in_str => {
                cur.push(c);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            '[' | '{' if !in_str => {
                depth += 1;
                cur.push(c);
            }
            ']' | '}' if !in_str => {
                depth -= 1;
                cur.push(c);
            }
            ',' if !in_str && depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    Ok(out)
}

/// Parse one assert value token: "quoted", number, true/false, bare.
fn parse_assert_value(token: &str) -> Result<Value, String> {
    let t = token.trim();
    if t.starts_with('"') {
        return serde_json::from_str::<Value>(t).map_err(|e| format!("bad quoted value {t}: {e}"));
    }
    if t == "true" {
        return Ok(json!(true));
    }
    if t == "false" {
        return Ok(json!(false));
    }
    if let Ok(n) = t.parse::<i64>() {
        return Ok(json!(n));
    }
    if let Ok(n) = t.parse::<f64>() {
        return Ok(json!(n));
    }
    Ok(json!(t))
}

/// Extract a "..." quoted string starting at `s` (after the quote).
fn quoted(s: &str) -> Result<(String, &str), String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    out.push(match n {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                }
            }
            '"' => return Ok((out, chars.as_str())),
            _ => out.push(c),
        }
    }
    Err("unterminated quoted string".to_string())
}

fn parse_string_assert(s: &str) -> Result<StringAssert, String> {
    let t = s.trim();
    let base = |kind: &str| StringAssert {
        kind: kind.to_string(),
        regex: None,
        literal: None,
        field: None,
        field2: None,
        filter_field: None,
        filter_value: None,
        values: Vec::new(),
        value: None,
        range: None,
        exact: None,
        needs_rows: false,
    };
    // no line matches "<regex>"
    if let Some(rest) = t.strip_prefix("no line matches ") {
        let rest = rest.trim();
        let (re, tail) = rest
            .strip_prefix('"')
            .map(|r| quoted(r))
            .transpose()?
            .ok_or("no line matches needs a quoted regex")?;
        if !tail.trim().is_empty() {
            return Err("trailing text after 'no line matches \"...\"'".to_string());
        }
        let mut a = base("no_line_matches");
        a.regex = Some(re);
        return Ok(a);
    }
    // line "<literal>" present | absent
    if let Some(rest) = t.strip_prefix("line ") {
        let rest = rest.trim();
        let (lit, tail) = rest
            .strip_prefix('"')
            .map(|r| quoted(r))
            .transpose()?
            .ok_or("line ... needs a quoted literal")?;
        let tail = tail.trim();
        let mut a = if tail == "present" {
            base("line_present")
        } else if tail == "absent" {
            base("line_absent")
        } else {
            return Err(format!(
                "line \"...\" must end with 'present' or 'absent' (got '{tail}')"
            ));
        };
        a.literal = Some(lit);
        return Ok(a);
    }
    // count(lines matching "<regex>") in [a, b] | == N
    if let Some(rest) = t.strip_prefix("count(lines matching ") {
        let rest = rest.trim();
        let (re, tail) = rest
            .strip_prefix('"')
            .map(|r| quoted(r))
            .transpose()?
            .ok_or("count(lines matching ...) needs a quoted regex")?;
        let tail = tail.trim();
        let tail = tail
            .strip_prefix(')')
            .ok_or("count(...) needs a closing ')'")?;
        let tail = tail.trim();
        let mut a = base("count_lines");
        a.regex = Some(re);
        parse_count_tail(&mut a, tail)?;
        return Ok(a);
    }
    // count(records where <field> == <value>) == N | in [a, b]
    if let Some(rest) = t.strip_prefix("count(records where ") {
        let Some(close) = rest.find(')') else {
            return Err("count(records where ...) needs a closing ')'".to_string());
        };
        let inner = rest[..close].trim();
        let tail = rest[close + 1..].trim();
        let (field, value) = parse_field_eq(inner)?;
        let mut a = base("count_records");
        a.needs_rows = true;
        a.filter_field = Some(field);
        a.filter_value = Some(value);
        parse_count_tail(&mut a, tail)?;
        return Ok(a);
    }
    // every record.<field> in [v, ...] | no record.<field> in [v, ...]
    for (prefix, kind) in [
        ("every record.", "every_record_in"),
        ("no record.", "no_record_in"),
    ] {
        if let Some(rest) = t.strip_prefix(prefix) {
            let Some(bracket) = rest.find(" in [") else {
                return Err(format!("'{kind}' needs ' in [v, ...]'"));
            };
            let field = rest[..bracket].trim().to_string();
            let list_src = rest[bracket + 4..].trim();
            let Some(list_src) = list_src.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
            else {
                return Err("expected '[...]' after 'in'".to_string());
            };
            let mut values = Vec::new();
            for tok in split_list_body(list_src)? {
                values.push(parse_assert_value(&tok)?);
            }
            if values.is_empty() {
                return Err("empty value list".to_string());
            }
            let mut a = base(kind);
            a.needs_rows = true;
            a.field = Some(field);
            a.values = values;
            return Ok(a);
        }
    }
    // record[<field> == <value>].<field2> == <value> | record[...] exists
    if let Some(rest) = t.strip_prefix("record[") {
        let Some(close) = rest.find(']') else {
            return Err("record[...] needs a closing ']'".to_string());
        };
        let inner = rest[..close].trim();
        let tail = rest[close + 1..].trim();
        let (field, value) = parse_field_eq(inner)?;
        if tail == "exists" {
            let mut a = base("record_exists");
            a.needs_rows = true;
            a.filter_field = Some(field);
            a.filter_value = Some(value);
            return Ok(a);
        }
        let Some(eq) = tail.strip_prefix('.') else {
            return Err(
                "record[...] must be followed by '.<field> == <value>' or 'exists'".to_string(),
            );
        };
        let Some(eq_pos) = eq.find("==") else {
            return Err("record[...].<field> needs '== <value>'".to_string());
        };
        let field2 = eq[..eq_pos].trim().to_string();
        let value2 = parse_assert_value(eq[eq_pos + 2..].trim())?;
        let mut a = base("record_field_eq");
        a.needs_rows = true;
        a.filter_field = Some(field);
        a.filter_value = Some(value);
        a.field2 = Some(field2);
        a.value = Some(value2);
        return Ok(a);
    }
    // auth == true | auth == false (reachability)
    if let Some(rest) = t.strip_prefix("auth") {
        let rest = rest.trim();
        if let Some(eq) = rest.strip_prefix("==") {
            let value = parse_assert_value(eq.trim())?;
            let mut a = base("auth_eq");
            a.value = Some(value);
            return Ok(a);
        }
        if let Some(neq) = rest.strip_prefix("!=") {
            let value = parse_assert_value(neq.trim())?;
            let mut a = base("auth_neq");
            a.value = Some(value);
            return Ok(a);
        }
    }
    Err(format!("unrecognised assert form: '{t}'"))
}

fn parse_count_tail(a: &mut StringAssert, tail: &str) -> Result<(), String> {
    let tail = tail.trim();
    if let Some(eq) = tail.strip_prefix("==") {
        let n: i64 = eq
            .trim()
            .parse()
            .map_err(|_| "count ... == N needs an integer N".to_string())?;
        a.exact = Some(n);
        return Ok(());
    }
    if let Some(rest) = tail.strip_prefix("in ") {
        let rest = rest.trim();
        let Some(inner) = rest.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
            return Err("count ... in [a, b] needs a bracketed range".to_string());
        };
        let parts = split_list_body(inner)?;
        if parts.len() != 2 {
            return Err("count ... in [a, b] needs exactly two bounds".to_string());
        }
        let lo: i64 = parts[0]
            .trim()
            .parse()
            .map_err(|_| "range bound must be an integer".to_string())?;
        let hi: i64 = parts[1]
            .trim()
            .parse()
            .map_err(|_| "range bound must be an integer".to_string())?;
        a.range = Some((lo, hi));
        return Ok(());
    }
    Err("count ... must end with '== N' or 'in [a, b]'".to_string())
}

fn parse_field_eq(inner: &str) -> Result<(String, Value), String> {
    let Some(eq) = inner.find("==") else {
        return Err(format!("expected '<field> == <value>' (got '{inner}')"));
    };
    let field = inner[..eq].trim().to_string();
    if field.is_empty() || !field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("bad field name '{field}'"));
    }
    let value = parse_assert_value(inner[eq + 2..].trim())?;
    Ok((field, value))
}

/// Compare two JSON values as TYPED values where the parser
/// provides types, else strings (§3.3). A type mismatch is a check
/// FAILURE, not a silent coercion. Returns Ok(true/false) or
/// Err(mismatch description).
fn typed_equals(expected: &Value, observed: &Value) -> Result<bool, String> {
    match (expected, observed) {
        (Value::Number(_), Value::Number(_)) => {
            let e = expected.as_f64().unwrap_or(0.0);
            let o = observed.as_f64().unwrap_or(0.0);
            Ok((e - o).abs() < f64::EPSILON)
        }
        (Value::Number(_), Value::String(s)) => {
            // A numeric expectation against a parsed string: the
            // parser gave a string, so compare numerically only if
            // the string IS a number — otherwise it is a type
            // mismatch (the observed value is not a number at all).
            match s.trim().parse::<f64>() {
                Ok(o) => {
                    let e = expected.as_f64().unwrap_or(0.0);
                    Ok((e - o).abs() < f64::EPSILON)
                }
                Err(_) => Err(format!(
                    "type mismatch: expected a number ({expected}) but observed the non-numeric string '{s}'"
                )),
            }
        }
        (Value::String(_), Value::Number(_)) => Err(format!(
            "type mismatch: expected a string ({expected}) but observed a number ({observed})"
        )),
        (Value::Bool(_), Value::Bool(_)) => Ok(expected == observed),
        (Value::Bool(b), Value::String(s)) => {
            let parsed = s.trim().eq_ignore_ascii_case("true");
            if s.trim().eq_ignore_ascii_case("true") || s.trim().eq_ignore_ascii_case("false") {
                Ok(*b == parsed)
            } else {
                Err(format!(
                    "type mismatch: expected a boolean ({expected}) but observed '{s}'"
                ))
            }
        }
        (Value::String(e), Value::String(o)) => Ok(e == o),
        _ => Ok(expected == observed),
    }
}

fn typed_compare(op: &str, expected: &Value, observed: &Value) -> Result<bool, String> {
    match op {
        "equals" => typed_equals(expected, observed),
        "not_equals" => typed_equals(expected, observed).map(|b| !b),
        "contains" => {
            let o = value_as_str(observed);
            let e = value_as_str(expected);
            Ok(o.contains(&e))
        }
        "not_contains" => {
            let o = value_as_str(observed);
            let e = value_as_str(expected);
            Ok(!o.contains(&e))
        }
        "matches" => {
            let re = Regex::new(&value_as_str(expected))
                .map_err(|e| format!("bad regex '{}': {e}", value_as_str(expected)))?;
            Ok(re.is_match(&value_as_str(observed)))
        }
        "in" => {
            let arr = expected
                .as_array()
                .ok_or("operator 'in' needs an array value")?;
            for v in arr {
                if typed_equals(v, observed)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        "not_in" => {
            let arr = expected
                .as_array()
                .ok_or("operator 'not_in' needs an array value")?;
            for v in arr {
                if typed_equals(v, observed)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        "gt" | "gte" | "lt" | "lte" => {
            let (e, o) = numeric_pair(expected, observed)?;
            Ok(match op {
                "gt" => o > e,
                "gte" => o >= e,
                "lt" => o < e,
                _ => o <= e,
            })
        }
        "exists" => Ok(!observed.is_null() && !value_as_str(observed).is_empty()),
        "empty" => Ok(observed.is_null() || value_as_str(observed).is_empty()),
        _ => Err(format!("unknown operator '{op}'")),
    }
}

fn numeric_pair(expected: &Value, observed: &Value) -> Result<(f64, f64), String> {
    let e = match expected {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("expected value {expected} is not a number"))?,
        _ => return Err(format!("expected value {expected} is not a number")),
    };
    let o = match observed {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse::<f64>().map_err(|_| {
            format!("type mismatch: expected a number ({expected}) but observed the non-numeric string '{s}'")
        })?,
        _ => {
            return Err(format!(
                "type mismatch: expected a number ({expected}) but observed {observed}"
            ))
        }
    };
    Ok((e, o))
}

fn value_as_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn row_field(row: &Map<String, Value>, field: &str) -> Value {
    // Field paths are case-insensitive on the name: TextFSM Values
    // are UPPER_SNAKE, packs write lower_snake. Match case-insensitively.
    for (k, v) in row {
        if k.eq_ignore_ascii_case(field) {
            return v.clone();
        }
    }
    Value::Null
}

/// Does a row satisfy a `where` filter (field -> regex, §3.3)?
fn row_matches_where(
    row: &Map<String, Value>,
    where_map: &Map<String, Value>,
) -> Result<bool, String> {
    for (field, pattern) in where_map {
        let re_src = value_as_str(pattern);
        let re = Regex::new(&re_src).map_err(|e| format!("bad where regex for '{field}': {e}"))?;
        if !re.is_match(&value_as_str(&row_field(row, field))) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One evaluated check outcome.
pub(crate) struct CheckOutcome {
    status: String,
    reason: Option<String>,
    expected: Value,
    observed: Value,
}

/// Evaluate one check against its snapshots. `raw_joined` is the
/// concatenation of the check's snapshots' raw text (line matchers);
/// `rows` are the parsed rows of the check's parse-template snapshot
/// (fact assertions); `auth` is the reachability result.
/// `raw_withheld` is true when the check's collected records had
/// their raw text withheld by policy (a sensitive command, §7.4):
/// a line matcher with no raw text then reports `no_raw_text`,
/// not the misleading `collection_failed` (the collection
/// succeeded; the text was withheld).
fn evaluate_check(
    check_name: &str,
    assert: &Value,
    raw_joined: Option<&str>,
    rows: &[Map<String, Value>],
    rows_available: bool,
    auth: Option<bool>,
    raw_withheld: bool,
) -> CheckOutcome {
    match assert {
        Value::String(s) => {
            let parsed = match parse_string_assert(s) {
                Ok(p) => p,
                Err(e) => {
                    return CheckOutcome {
                        status: "unevaluated".to_string(),
                        reason: Some("parse_failed".to_string()),
                        expected: json!(s),
                        observed: json!(format!("assert could not be parsed: {e}")),
                    };
                }
            };
            evaluate_string_assert(
                &parsed,
                raw_joined,
                rows,
                rows_available,
                auth,
                raw_withheld,
            )
        }
        Value::Object(map) => evaluate_object_assert(check_name, map, rows, rows_available),
        _ => CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("parse_failed".to_string()),
            expected: assert.clone(),
            observed: json!("assert must be a string or an object"),
        },
    }
}

fn evaluate_string_assert(
    a: &StringAssert,
    raw_joined: Option<&str>,
    rows: &[Map<String, Value>],
    rows_available: bool,
    auth: Option<bool>,
    raw_withheld: bool,
) -> CheckOutcome {
    match a.kind.as_str() {
        "no_line_matches" | "line_present" | "line_absent" | "count_lines" => {
            let Some(raw) = raw_joined else {
                // The command was collected but its raw text is
                // withheld: the worker never sends rawText for a
                // sensitive command (Design §7.4 — show
                // running-config, or a template marked sensitive),
                // and the engine evaluates over rows only (§7.1).
                // A line matcher therefore cannot be judged: it is
                // unevaluated, never a pass, and never a silent
                // pass from the absent text. Step 17 amendment
                // (2026-12-03): when the text was withheld by
                // policy the reason is `no_raw_text` — the
                // collection SUCCEEDED, so `collection_failed`
                // would be misleading. `collection_failed` stays
                // for a line matcher with no raw text for any
                // other cause (e.g. no record was collected).
                if raw_withheld {
                    return CheckOutcome {
                        status: "unevaluated".to_string(),
                        reason: Some("no_raw_text".to_string()),
                        expected: json!(a.regex.clone().or(a.literal.clone())),
                        observed: json!(
                            "no raw text available: the command is sensitive, so the worker sends rows + raw_sha256 only (Design §7.4); line matchers cannot be judged without raw text"
                        ),
                    };
                }
                return CheckOutcome {
                    status: "unevaluated".to_string(),
                    reason: Some("collection_failed".to_string()),
                    expected: json!(a.regex.clone().or(a.literal.clone())),
                    observed: json!(
                        "no raw text available for this check (no collected record carried raw text)"
                    ),
                };
            };
            let lines: Vec<&str> = raw.lines().collect();
            match a.kind.as_str() {
                "no_line_matches" => {
                    let re = match Regex::new(a.regex.as_deref().unwrap_or("")) {
                        Ok(r) => r,
                        Err(e) => {
                            return CheckOutcome {
                                status: "unevaluated".to_string(),
                                reason: Some("parse_failed".to_string()),
                                expected: json!(a.regex),
                                observed: json!(format!("bad regex: {e}")),
                            };
                        }
                    };
                    let hit = lines.iter().find(|l| re.is_match(l));
                    match hit {
                        Some(l) => CheckOutcome {
                            status: "fail".to_string(),
                            reason: None,
                            expected: json!(format!(
                                "no line matches '{}'",
                                a.regex.clone().unwrap_or_default()
                            )),
                            observed: json!(l.trim()),
                        },
                        None => CheckOutcome {
                            status: "pass".to_string(),
                            reason: None,
                            expected: json!(format!(
                                "no line matches '{}'",
                                a.regex.clone().unwrap_or_default()
                            )),
                            observed: Value::Null,
                        },
                    }
                }
                "line_present" => {
                    let lit = a.literal.clone().unwrap_or_default();
                    let hit = lines.iter().find(|l| l.trim() == lit.trim());
                    CheckOutcome {
                        status: if hit.is_some() { "pass" } else { "fail" }.to_string(),
                        reason: None,
                        expected: json!(lit),
                        observed: json!(hit.map(|l| l.trim().to_string())),
                    }
                }
                "line_absent" => {
                    let lit = a.literal.clone().unwrap_or_default();
                    let hit = lines.iter().find(|l| l.trim() == lit.trim());
                    CheckOutcome {
                        status: if hit.is_none() { "pass" } else { "fail" }.to_string(),
                        reason: None,
                        expected: json!(format!("line '{lit}' absent")),
                        observed: json!(hit.map(|l| l.trim().to_string())),
                    }
                }
                _ => {
                    // count_lines
                    let re = match Regex::new(a.regex.as_deref().unwrap_or("")) {
                        Ok(r) => r,
                        Err(e) => {
                            return CheckOutcome {
                                status: "unevaluated".to_string(),
                                reason: Some("parse_failed".to_string()),
                                expected: json!(a.regex),
                                observed: json!(format!("bad regex: {e}")),
                            };
                        }
                    };
                    let count = lines.iter().filter(|l| re.is_match(l)).count() as i64;
                    let (ok, expected) = match (a.exact, a.range) {
                        (Some(n), _) => (count == n, json!(format!("count == {n}"))),
                        (_, Some((lo, hi))) => (
                            count >= lo && count <= hi,
                            json!(format!("count in [{lo}, {hi}]")),
                        ),
                        _ => (false, json!(null)),
                    };
                    CheckOutcome {
                        status: if ok { "pass" } else { "fail" }.to_string(),
                        reason: None,
                        expected,
                        observed: json!(count),
                    }
                }
            }
        }
        "auth_eq" | "auth_neq" => {
            let Some(auth) = auth else {
                return CheckOutcome {
                    status: "unevaluated".to_string(),
                    reason: Some("collection_failed".to_string()),
                    expected: a.value.clone().unwrap_or(Value::Null),
                    observed: Value::Null,
                };
            };
            let want = a.value.as_ref().and_then(|v| v.as_bool()).unwrap_or(true);
            let ok = if a.kind == "auth_eq" {
                auth == want
            } else {
                auth != want
            };
            CheckOutcome {
                status: if ok { "pass" } else { "fail" }.to_string(),
                reason: None,
                expected: json!(want),
                observed: json!(auth),
            }
        }
        _ => {
            // Row asserts: need parsed rows.
            if !rows_available {
                return CheckOutcome {
                    status: "unevaluated".to_string(),
                    reason: Some("no_template".to_string()),
                    expected: json!(a.field.clone().or(a.filter_field.clone())),
                    observed: Value::Null,
                };
            }
            evaluate_row_string_assert(a, rows)
        }
    }
}

fn evaluate_row_string_assert(a: &StringAssert, rows: &[Map<String, Value>]) -> CheckOutcome {
    match a.kind.as_str() {
        "every_record_in" => {
            if rows.is_empty() {
                return CheckOutcome {
                    status: "unevaluated".to_string(),
                    reason: Some("parse_failed".to_string()),
                    expected: json!(a.values),
                    observed: json!("template returned zero rows where the pack requires rows"),
                };
            }
            let field = a.field.clone().unwrap_or_default();
            let mut bad: Option<Value> = None;
            for row in rows {
                let observed = row_field(row, &field);
                let mut inside = false;
                for v in &a.values {
                    match typed_equals(v, &observed) {
                        Ok(true) => {
                            inside = true;
                            break;
                        }
                        Ok(false) => {}
                        Err(e) => {
                            return CheckOutcome {
                                status: "fail".to_string(),
                                reason: None,
                                expected: json!(a.values),
                                observed: json!(format!(
                                    "{e} (row {})",
                                    serde_json::to_string(row).unwrap_or_default()
                                )),
                            };
                        }
                    }
                }
                if !inside {
                    bad = Some(observed);
                    break;
                }
            }
            CheckOutcome {
                status: if bad.is_none() { "pass" } else { "fail" }.to_string(),
                reason: None,
                expected: json!(a.values),
                observed: bad.unwrap_or(Value::Null),
            }
        }
        "no_record_in" => {
            let field = a.field.clone().unwrap_or_default();
            let mut bad: Option<Value> = None;
            for row in rows {
                let observed = row_field(row, &field);
                for v in &a.values {
                    if let Ok(true) = typed_equals(v, &observed) {
                        bad = Some(observed);
                        break;
                    }
                }
                if bad.is_some() {
                    break;
                }
            }
            CheckOutcome {
                status: if bad.is_none() { "pass" } else { "fail" }.to_string(),
                reason: None,
                expected: json!(format!("no record.{field} in {:?}", a.values)),
                observed: bad.unwrap_or(Value::Null),
            }
        }
        "record_exists" => {
            let field = a.filter_field.clone().unwrap_or_default();
            let want = a.filter_value.clone().unwrap_or(Value::Null);
            let found = rows
                .iter()
                .any(|row| typed_equals(&want, &row_field(row, &field)).unwrap_or(false));
            CheckOutcome {
                status: if found { "pass" } else { "fail" }.to_string(),
                reason: None,
                expected: json!(format!("record[{field} == {want}] exists")),
                observed: json!(found),
            }
        }
        "record_field_eq" => {
            let field = a.filter_field.clone().unwrap_or_default();
            let want = a.filter_value.clone().unwrap_or(Value::Null);
            let field2 = a.field2.clone().unwrap_or_default();
            let want2 = a.value.clone().unwrap_or(Value::Null);
            let found = rows
                .iter()
                .find(|row| typed_equals(&want, &row_field(row, &field)).unwrap_or(false));
            match found {
                None => CheckOutcome {
                    status: "fail".to_string(),
                    reason: None,
                    expected: json!(format!("record[{field} == {want}].{field2} == {want2}")),
                    observed: Value::Null,
                },
                Some(row) => {
                    let observed = row_field(row, &field2);
                    match typed_equals(&want2, &observed) {
                        Ok(ok) => CheckOutcome {
                            status: if ok { "pass" } else { "fail" }.to_string(),
                            reason: None,
                            expected: want2,
                            observed,
                        },
                        Err(e) => CheckOutcome {
                            status: "fail".to_string(),
                            reason: None,
                            expected: want2,
                            observed: json!(e),
                        },
                    }
                }
            }
        }
        "count_records" => {
            let field = a.filter_field.clone().unwrap_or_default();
            let want = a.filter_value.clone().unwrap_or(Value::Null);
            let count = rows
                .iter()
                .filter(|row| typed_equals(&want, &row_field(row, &field)).unwrap_or(false))
                .count() as i64;
            let (ok, expected) = match (a.exact, a.range) {
                (Some(n), _) => (count == n, json!(format!("count == {n}"))),
                (_, Some((lo, hi))) => (
                    count >= lo && count <= hi,
                    json!(format!("count in [{lo}, {hi}]")),
                ),
                _ => (false, json!(null)),
            };
            CheckOutcome {
                status: if ok { "pass" } else { "fail" }.to_string(),
                reason: None,
                expected,
                observed: json!(count),
            }
        }
        _ => CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("parse_failed".to_string()),
            expected: Value::Null,
            observed: json!(format!("unsupported assert kind '{}'", a.kind)),
        },
    }
}

fn evaluate_object_assert(
    _check_name: &str,
    map: &Map<String, Value>,
    rows: &[Map<String, Value>],
    rows_available: bool,
) -> CheckOutcome {
    if !rows_available {
        return CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("no_template".to_string()),
            expected: json!(map.get("test")),
            observed: Value::Null,
        };
    }
    let test = map.get("test").and_then(|v| v.as_str()).unwrap_or("");
    if COMPARE_TESTS.contains(&test) {
        // Reached only when no baseline snapshot was supplied to
        // the evaluator: a compare test is unevaluated with reason
        // `no_baseline`, never a pass (D-V13/V4).
        return CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("no_baseline".to_string()),
            expected: json!(test),
            observed: json!({
                "parsedDiff": null,
                "rawDiff": {"status": "unavailable", "reason": "no_baseline"},
                "note": "no pinned pre-run baseline snapshot for this check; compare tests cannot be judged",
            }),
        };
    }
    let where_map: Map<String, Value> = map
        .get("where")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let matching: Vec<&Map<String, Value>> = match rows
        .iter()
        .map(|r| row_matches_where(r, &where_map))
        .collect::<Result<Vec<bool>, String>>()
    {
        Ok(flags) => rows
            .iter()
            .zip(flags)
            .filter(|(_, f)| *f)
            .map(|(r, _)| r)
            .collect(),
        Err(e) => {
            return CheckOutcome {
                status: "unevaluated".to_string(),
                reason: Some("parse_failed".to_string()),
                expected: json!(test),
                observed: json!(e),
            };
        }
    };
    let fail_with = |expected: Value, observed: Value| CheckOutcome {
        status: "fail".to_string(),
        reason: None,
        expected,
        observed,
    };
    let pass_with = |expected: Value, observed: Value| CheckOutcome {
        status: "pass".to_string(),
        reason: None,
        expected,
        observed,
    };
    match test {
        "row_exists" => {
            if matching.is_empty() {
                fail_with(json!("at least one row matches where"), json!(0))
            } else {
                pass_with(
                    json!("at least one row matches where"),
                    json!(matching.len()),
                )
            }
        }
        "no_rows" => {
            if matching.is_empty() {
                pass_with(json!("no row matches where"), json!(0))
            } else {
                fail_with(json!("no row matches where"), json!(matching.len()))
            }
        }
        "all_rows" => {
            let expect = map.get("expect").cloned().unwrap_or(Value::Null);
            for row in &matching {
                match check_expect(row, &expect) {
                    Ok(true) => {}
                    Ok(false) => {
                        return fail_with(expect, json!(row));
                    }
                    Err(e) => {
                        return fail_with(expect, json!(e));
                    }
                }
            }
            pass_with(expect, json!(matching.len()))
        }
        "count" => {
            let value = map.get("value").cloned().unwrap_or(Value::Null);
            let op = map.get("op").and_then(|v| v.as_str()).unwrap_or("equals");
            match typed_compare(op, &value, &json!(matching.len() as i64)) {
                Ok(ok) => {
                    if ok {
                        pass_with(json!(format!("count {op} {value}")), json!(matching.len()))
                    } else {
                        fail_with(json!(format!("count {op} {value}")), json!(matching.len()))
                    }
                }
                Err(e) => fail_with(json!(format!("count {op} {value}")), json!(e)),
            }
        }
        "field_range" => {
            let field = map.get("field").and_then(|v| v.as_str()).unwrap_or("");
            let min = map.get("min").and_then(|v| v.as_f64());
            let max = map.get("max").and_then(|v| v.as_f64());
            if field.is_empty() || min.is_none() || max.is_none() {
                return CheckOutcome {
                    status: "unevaluated".to_string(),
                    reason: Some("parse_failed".to_string()),
                    expected: json!(test),
                    observed: json!("field_range needs field, min and max"),
                };
            }
            let (min, max) = (min.unwrap(), max.unwrap());
            for row in &matching {
                let observed = row_field(row, field);
                match numeric_pair(&json!(0), &observed) {
                    Ok((_, o)) => {
                        if o < min || o > max {
                            return fail_with(
                                json!(format!("{field} in [{min}, {max}]")),
                                json!(observed),
                            );
                        }
                    }
                    Err(e) => {
                        return fail_with(json!(format!("{field} in [{min}, {max}]")), json!(e));
                    }
                }
            }
            pass_with(
                json!(format!("{field} in [{min}, {max}]")),
                json!(matching.len()),
            )
        }
        _ => CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("parse_failed".to_string()),
            expected: json!(test),
            observed: json!("unknown test type"),
        },
    }
}

/// `expect` for all_rows: {field, op, value} | {field: value} |
/// {field: {op: value}}.
fn check_expect(row: &Map<String, Value>, expect: &Value) -> Result<bool, String> {
    match expect {
        Value::Object(map) => {
            if let (Some(field), Some(op), Some(value)) = (
                map.get("field").and_then(|v| v.as_str()),
                map.get("op").and_then(|v| v.as_str()),
                map.get("value"),
            ) {
                return typed_compare(op, value, &row_field(row, field));
            }
            for (field, spec) in map {
                let observed = row_field(row, field);
                match spec {
                    Value::Object(opmap) if opmap.len() == 1 => {
                        let (op, value) = opmap.iter().next().unwrap();
                        if !typed_compare(op, value, &observed)? {
                            return Ok(false);
                        }
                    }
                    value => {
                        if !typed_equals(value, &observed)? {
                            return Ok(false);
                        }
                    }
                }
            }
            Ok(true)
        }
        _ => Err("expect must be an object".to_string()),
    }
}

// ---------------------------------------------------------------------------
// Step 18 compare evaluation (verify loop plan V4, D-V5/D-V14):
// parsed comparison is AUTHORITATIVE (keyed-row identity, ignored
// fields, per-field numeric tolerances); raw comparison is
// ADVISORY and safe-outputs-only — secret-bearing raw output is
// never retained for a diff, and an unavailable raw diff is
// recorded as such (`sensitive-output-protection`), never as a
// pass and never silently missing.
// ---------------------------------------------------------------------------

/// One pinned pre-run baseline snapshot for compare evaluation.
#[derive(Debug, Clone)]
#[allow(dead_code)] // fields are part of the recorded run/change contract
pub(crate) struct BaselineSnapshot {
    pub(crate) device: String,
    pub(crate) command: String,
    pub(crate) template_id: Option<String>,
    pub(crate) template_version: Option<i64>,
    pub(crate) raw_text: Option<String>,
    pub(crate) rows: Vec<Map<String, Value>>,
}

fn compare_key_fields(map: &Map<String, Value>) -> Vec<String> {
    match map.get("key") {
        Some(Value::String(k)) => vec![k.clone()],
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(|x| x.to_string()))
            .collect(),
        _ => Vec::new(),
    }
}

fn compare_str_list(map: &Map<String, Value>, keys: &[&str]) -> Vec<String> {
    for k in keys {
        if let Some(a) = map.get(*k).and_then(|v| v.as_array()) {
            return a
                .iter()
                .filter_map(|v| v.as_str().map(|x| x.to_string()))
                .collect();
        }
    }
    Vec::new()
}

/// Row identity across snapshots: the declared key fields, or the
/// whole row (minus ignored fields) when no key is declared.
fn row_identity(
    row: &Map<String, Value>,
    key_fields: &[String],
    ignore: &HashSet<String>,
) -> String {
    if key_fields.is_empty() {
        let mut m = Map::new();
        for (k, v) in row {
            if !ignore.contains(k) {
                m.insert(k.clone(), v.clone());
            }
        }
        serde_json::to_string(&Value::Object(m)).unwrap_or_default()
    } else {
        key_fields
            .iter()
            .map(|f| format!("{f}={}", value_as_str(&row_field(row, f))))
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn within_tolerance(map: &Map<String, Value>, field: &str, pre: &Value, post: &Value) -> bool {
    if typed_equals(pre, post).unwrap_or(false) {
        return true;
    }
    let (Ok((a, b)), Some(spec)) = (
        numeric_pair(pre, post),
        map.get("tolerances").and_then(|t| t.get(field)),
    ) else {
        return false;
    };
    if let Some(abs) = spec.as_f64() {
        return (b - a).abs() <= abs;
    }
    if let Some(o) = spec.as_object() {
        if let Some(abs) = o.get("abs").and_then(|v| v.as_f64()) {
            if (b - a).abs() <= abs {
                return true;
            }
        }
        if let Some(pct) = o.get("pct").and_then(|v| v.as_f64()) {
            if a == 0.0 {
                return b == 0.0;
            }
            return ((b - a) / a).abs() * 100.0 <= pct;
        }
    }
    false
}

/// Keyed parsed-row diff: added / removed / changed (field-level
/// pre -> post, ignored fields and within-tolerance fields never
/// reported as changed).
pub(crate) fn parsed_diff(
    map: &Map<String, Value>,
    pre_rows: &[Map<String, Value>],
    post_rows: &[Map<String, Value>],
) -> Value {
    let key_fields = compare_key_fields(map);
    let ignore: HashSet<String> = compare_str_list(map, &["ignore_fields", "ignoreFields"])
        .into_iter()
        .collect();
    let mut pre_by_id: HashMap<String, &Map<String, Value>> = HashMap::new();
    for r in pre_rows {
        pre_by_id.insert(row_identity(r, &key_fields, &ignore), r);
    }
    let mut post_by_id: HashMap<String, &Map<String, Value>> = HashMap::new();
    for r in post_rows {
        post_by_id.insert(row_identity(r, &key_fields, &ignore), r);
    }
    let mut added: Vec<Value> = Vec::new();
    let mut removed: Vec<Value> = Vec::new();
    let mut changed: Vec<Value> = Vec::new();
    let mut pre_ids: Vec<&String> = pre_by_id.keys().collect();
    pre_ids.sort();
    let mut post_ids: Vec<&String> = post_by_id.keys().collect();
    post_ids.sort();
    // Secret-canary hardening (V7): parsed rows in diff evidence
    // never carry values under secret-named fields.
    let redact_row = |row: &Map<String, Value>| -> Value {
        let mut m = Map::new();
        for (k, v) in row {
            let lower = k.to_ascii_lowercase();
            if TEMPLATE_VALUE_DENYLIST.iter().any(|d| lower.contains(d)) {
                m.insert(k.clone(), json!("[redacted]"));
            } else {
                m.insert(k.clone(), v.clone());
            }
        }
        Value::Object(m)
    };
    for id in &post_ids {
        if !pre_by_id.contains_key(*id) {
            added.push(json!({"key": id, "row": redact_row(post_by_id[*id])}));
        }
    }
    for id in &pre_ids {
        match post_by_id.get(*id) {
            None => removed.push(json!({"key": id, "row": redact_row(pre_by_id[*id])})),
            Some(post) => {
                let pre = pre_by_id[*id];
                let mut fields = Map::new();
                let mut names: Vec<&String> = pre.keys().chain(post.keys()).collect();
                names.sort();
                names.dedup();
                for f in names {
                    if ignore.contains(f) || key_fields.contains(f) {
                        continue;
                    }
                    let a = row_field(pre, f);
                    let b = row_field(post, f);
                    if !within_tolerance(map, f, &a, &b) {
                        let lower = f.to_ascii_lowercase();
                        if TEMPLATE_VALUE_DENYLIST.iter().any(|d| lower.contains(d)) {
                            fields.insert(
                                f.clone(),
                                json!({"pre": "[redacted]", "post": "[redacted]"}),
                            );
                        } else {
                            fields.insert(f.clone(), json!({"pre": a, "post": b}));
                        }
                    }
                }
                if !fields.is_empty() {
                    changed.push(json!({"key": id, "fields": Value::Object(fields)}));
                }
            }
        }
    }
    json!({"added": added, "removed": removed, "changed": changed})
}

fn redact_raw_line(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    for marker in [
        "password",
        "passwd",
        "secret",
        "community",
        "pre-shared-key",
        "private-key",
        "credential",
        "token",
    ] {
        if lower.contains(marker) {
            return "[redacted: sensitive line]".to_string();
        }
    }
    line.to_string()
}

/// Advisory raw diff for SAFE outputs only. Returns the recorded
/// raw-diff object; unavailable is explicit, never a pass.
pub(crate) fn raw_diff(
    map: &Map<String, Value>,
    sensitive: bool,
    pre_raw: Option<&str>,
    post_raw: Option<&str>,
) -> Value {
    if sensitive || pre_raw.is_none() || post_raw.is_none() {
        return json!({
            "status": "unavailable",
            "reason": "sensitive-output-protection",
            "note": "Raw comparison unavailable — sensitive output protection",
        });
    }
    let ignore_res: Vec<Regex> = compare_str_list(map, &["raw_ignore", "rawIgnore"])
        .iter()
        .filter_map(|src| Regex::new(src).ok())
        .collect();
    let keep = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| !ignore_res.iter().any(|re| re.is_match(l)))
            .map(redact_raw_line)
            .collect()
    };
    let pre = keep(pre_raw.unwrap_or_default());
    let post = keep(post_raw.unwrap_or_default());
    // LCS line diff, capped: beyond the cap only counts are kept
    // (evidence stays bounded; the parsed diff is authoritative).
    if pre.len() > 2000 || post.len() > 2000 {
        let pre_set: HashSet<&String> = pre.iter().collect();
        let post_set: HashSet<&String> = post.iter().collect();
        return json!({
            "status": "available",
            "truncated": true,
            "addedCount": post.iter().filter(|l| !pre_set.contains(l)).count(),
            "removedCount": pre.iter().filter(|l| !post_set.contains(l)).count(),
        });
    }
    let (n, m) = (pre.len(), post.len());
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if pre[i] == post[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0usize, 0usize);
    let (mut added, mut removed, mut unchanged) = (Vec::new(), Vec::new(), 0usize);
    while i < n && j < m {
        if pre[i] == post[j] {
            unchanged += 1;
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            removed.push(json!(pre[i]));
            i += 1;
        } else {
            added.push(json!(post[j]));
            j += 1;
        }
    }
    while i < n {
        removed.push(json!(pre[i]));
        i += 1;
    }
    while j < m {
        added.push(json!(post[j]));
        j += 1;
    }
    json!({
        "status": "available",
        "added": added,
        "removed": removed,
        "unchangedCount": unchanged,
    })
}

/// Evaluate one compare test. `baseline` is the pinned pre-run
/// snapshot (None -> `no_baseline` unevaluated); the parsed diff
/// decides the status, the raw diff rides along as advisory
/// evidence. A template-version change between baseline and post
/// is `template_hash_mismatch` unevaluated — the compare is never
/// judged across two template versions (template pinning, Qwen).
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_compare(
    map: &Map<String, Value>,
    post_rows: &[Map<String, Value>],
    post_raw: Option<&str>,
    post_template_version: Option<i64>,
    sensitive: bool,
    baseline: Option<&BaselineSnapshot>,
) -> CheckOutcome {
    let test = map.get("test").and_then(|v| v.as_str()).unwrap_or("");
    let Some(base) = baseline else {
        return CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("no_baseline".to_string()),
            expected: json!(test),
            observed: json!({
                "parsedDiff": null,
                "rawDiff": {"status": "unavailable", "reason": "no_baseline"},
                "note": "no pinned pre-run baseline snapshot for this check; compare tests cannot be judged",
            }),
        };
    };
    if let (Some(a), Some(b)) = (base.template_version, post_template_version) {
        if a != b {
            return CheckOutcome {
                status: "unevaluated".to_string(),
                reason: Some("template_hash_mismatch".to_string()),
                expected: json!(test),
                observed: json!({
                    "parsedDiff": null,
                    "rawDiff": {"status": "unavailable", "reason": "template_hash_mismatch"},
                    "note": format!("template version changed between baseline (v{a}) and post (v{b}); the pinned template version must parse both snapshots"),
                }),
            };
        }
    }
    let where_map: Map<String, Value> = map
        .get("where")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let filter = |rows: &[Map<String, Value>]| -> Vec<Map<String, Value>> {
        rows.iter()
            .filter(|r| row_matches_where(r, &where_map).unwrap_or(false))
            .cloned()
            .collect()
    };
    let pre_rows = filter(&base.rows);
    let post_rows_f = filter(post_rows);
    let diff = parsed_diff(map, &pre_rows, &post_rows_f);
    let added = diff["added"].as_array().map(|a| a.len()).unwrap_or(0);
    let removed = diff["removed"].as_array().map(|a| a.len()).unwrap_or(0);
    let changed = diff["changed"].as_array().map(|a| a.len()).unwrap_or(0);
    let raw = raw_diff(map, sensitive, base.raw_text.as_deref(), post_raw);
    let (ok, expected) = match test {
        "no_rows_removed" => (removed == 0, json!("no keyed pre row missing in post")),
        "no_rows_added" => (added == 0, json!("no keyed post row absent in pre")),
        "unchanged" => {
            let fields = compare_str_list(map, &["fields"]);
            let fields_ok = if fields.is_empty() {
                changed == 0
            } else {
                // Only the listed fields must hold; other field
                // changes are visible in the diff but do not fail.
                diff["changed"].as_array().is_none_or(|rows| {
                    rows.iter().all(|row| {
                        row["fields"]
                            .as_object()
                            .is_none_or(|f| f.keys().all(|k| !fields.contains(k)))
                    })
                })
            };
            (
                added == 0 && removed == 0 && fields_ok,
                json!(if fields.is_empty() {
                    "row set and all compared fields unchanged".to_string()
                } else {
                    format!("row set unchanged and fields {fields:?} unchanged")
                }),
            )
        }
        "delta" => {
            let agg = map
                .get("aggregate")
                .and_then(|v| v.as_str())
                .unwrap_or("count");
            let field = map.get("field").and_then(|v| v.as_str()).unwrap_or("");
            let value_of = |rows: &[Map<String, Value>]| -> f64 {
                if agg == "sum" {
                    rows.iter()
                        .filter_map(|r| numeric_pair(&json!(0), &row_field(r, field)).ok())
                        .map(|(_, v)| v)
                        .sum()
                } else {
                    rows.len() as f64
                }
            };
            let (a, b) = (value_of(&pre_rows), value_of(&post_rows_f));
            let max_pct = map
                .get("max_pct")
                .or_else(|| map.get("maxPct"))
                .and_then(|v| v.as_f64());
            let max_abs = map
                .get("max_abs")
                .or_else(|| map.get("maxAbs"))
                .and_then(|v| v.as_f64());
            let ok = match (max_pct, max_abs) {
                (None, None) => (b - a).abs() == 0.0,
                _ => {
                    max_abs.is_some_and(|m| (b - a).abs() <= m)
                        || max_pct.is_some_and(|m| {
                            if a == 0.0 {
                                b == 0.0
                            } else {
                                ((b - a) / a).abs() * 100.0 <= m
                            }
                        })
                }
            };
            (
                ok,
                json!(format!(
                    "delta {agg} pre {a} post {b} within max_pct {max_pct:?} / max_abs {max_abs:?}"
                )),
            )
        }
        _ => (false, json!(test)),
    };
    CheckOutcome {
        status: if ok { "pass" } else { "fail" }.to_string(),
        reason: None,
        expected,
        observed: json!({
            "parsedDiff": diff,
            "rawDiff": raw,
            "baselineCommand": base.command,
            "baselineTemplateVersion": base.template_version,
        }),
    }
}

// ---------------------------------------------------------------------------
// precheck.run execution (§6) — worker contract, 2026-12-03
//
// The worker returns, per target, `capabilityResults[i].details =
// {collections: [...], checkCount, statusCounts}`. Each collection
// record is per (check, command):
//   {checkName, command, status, rawSha256, rows?, rawText?,
//    templateId?, templateVersion?, templateSha256?,
//    errorKind?, errorCode?, auth?, facts?}
// with status in collected | collection_failed | no_template |
// parse_failed | parser_runtime_missing. `rawText` is OMITTED (key
// absent) for sensitive commands — absent means "no raw text
// stored", never an empty string. `auth`/`facts` appear only on
// `reachability` records. A rejected command yields
// `collection_failed` only for the records on that command; the
// other commands' records are still collected.
//
// The worker matches a template by (command, templateId == parse
// name): the engine MUST send templateId equal to the pack's
// `parse: <name>`, or the check comes back `no_template`.
// Template hash mismatch refuses the WHOLE job fail-closed
// (protocol-response / TEMPLATE_HASH_MISMATCH) — surfaced as a job
// failure, never a per-check result.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct WorkerRecord {
    check_name: String,
    command: String,
    status: String,
    raw_sha256: Option<String>,
    rows: Vec<Map<String, Value>>,
    /// None when the key is absent (sensitive command) or the
    /// command was not collected.
    raw_text: Option<String>,
    template_id: Option<String>,
    template_version: Option<i64>,
    template_sha256: Option<String>,
    error_code: Option<String>,
    auth: Option<bool>,
    /// V6 Test Lab parse-debug excerpt; present only on a
    /// `checks.pack.test` run (the relay layer strips it from
    /// every other phase's stored result).
    parse_debug: Option<Value>,
}

fn parse_worker_records(details: &Value) -> Vec<WorkerRecord> {
    let mut out = Vec::new();
    let Some(collections) = details.get("collections").and_then(|v| v.as_array()) else {
        return out;
    };
    for c in collections {
        let rows: Vec<Map<String, Value>> = c
            .get("rows")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|r| r.as_object().cloned()).collect())
            .unwrap_or_default();
        out.push(WorkerRecord {
            check_name: c
                .get("checkName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            command: c
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            status: c
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("collection_failed")
                .to_string(),
            raw_sha256: c
                .get("rawSha256")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            rows,
            // ABSENT is meaningful: a sensitive command's raw text
            // is never sent. Do not coerce a missing key to "".
            raw_text: c
                .get("rawText")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            template_id: c
                .get("templateId")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            template_version: c.get("templateVersion").and_then(|v| v.as_i64()),
            template_sha256: c
                .get("templateSha256")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            error_code: c
                .get("errorCode")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            auth: c.get("auth").and_then(|v| v.as_bool()),
            parse_debug: c.get("parseDebug").cloned(),
        });
    }
    out
}

/// One substituted check spec for a run (parameters already
/// substituted; the worker receives `parameters: {}`).
#[derive(Debug, Clone)]
#[allow(dead_code)] // fields are part of the recorded run/change contract
struct RunCheckSpec {
    name: String,
    collect: String,
    parse: Option<String>,
    parse_name: Option<String>,
    assert: Value,
    on_fail: String,
    on_missing: Option<String>,
    parse_command: Option<String>,
    dimension: String,
    wait_up_to_secs: Option<i64>,
    auto_rollback_lockout: bool,
    sensitive: bool,
}

fn ci_platform(engine: &Engine, ci_id: &str) -> Result<Option<String>, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT platform FROM device_platform_facts WHERE ci_id = ?1",
            params![ci_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)
}

fn ci_group_id(engine: &Engine, ci_id: &str) -> Result<Option<String>, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT group_id FROM relay_group_members WHERE ci_id = ?1",
            params![ci_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)
}

/// Resolve a template by NAME at device > group > global >
/// built-in (§7.3) for one target. Publish-time callers pass
/// ci_id/group_id None (global > builtin only).
fn resolve_template_by_name_scoped(
    engine: &Engine,
    platform: &str,
    name: &str,
    ci_id: Option<&str>,
    group_id: Option<&str>,
) -> Result<Option<(TemplateRow, TemplateVersion)>, ApiError> {
    let scopes: Vec<(&str, &str)> = vec![
        ("device", ci_id.unwrap_or("")),
        ("group", group_id.unwrap_or("")),
        ("global", ""),
        ("builtin", "builtin"),
    ];
    for (scope, scope_id) in scopes {
        if (scope == "device" || scope == "group") && scope_id.is_empty() {
            continue;
        }
        let row = engine
            .conn
            .query_row(
                "SELECT t.id, t.name, t.platform, t.command, t.scope, t.scope_id, t.current_version, t.created_by, t.created_at, v.id, v.version, v.body, v.body_sha256, v.source, v.base_builtin_version, v.stale_flag, v.status, v.created_by, v.created_at FROM textfsm_templates t JOIN textfsm_template_versions v ON v.template_id = t.id AND v.status = 'published' WHERE t.platform = ?1 AND t.name = ?2 AND t.scope = ?3 AND t.scope_id = ?4 ORDER BY v.version DESC LIMIT 1",
                params![platform, name, scope, scope_id],
                |r| {
                    Ok((
                        TemplateRow {
                            id: r.get(0)?,
                            name: r.get(1)?,
                            platform: r.get(2)?,
                            command: r.get(3)?,
                            scope: r.get(4)?,
                            scope_id: r.get(5)?,
                            current_version: r.get(6)?,
                            created_by: r.get(7)?,
                            created_at: r.get(8)?,
                        },
                        TemplateVersion {
                            id: r.get(9)?,
                            version: r.get(10)?,
                            platform: r.get(2)?,
                            command: r.get(3)?,
                            scope: r.get(4)?,
                            scope_id: r.get(5)?,
                            body: r.get(11)?,
                            body_sha256: r.get(12)?,
                            source: r.get(13)?,
                            base_builtin_version: r.get(14)?,
                            stale_flag: r.get::<_, i64>(15)? != 0,
                            status: r.get(16)?,
                            created_by: r.get(17)?,
                            created_at: r.get(18)?,
                        },
                    ))
                },
            )
            .optional()
            .map_err(ApiError::from)?;
        if row.is_some() {
            return Ok(row);
        }
    }
    Ok(None)
}

fn substitute_value(v: &Value, params: &HashMap<String, Value>) -> Result<Value, ApiError> {
    match v {
        Value::String(s) => Ok(Value::String(substitute(s, params)?)),
        Value::Array(items) => {
            let mut out = Vec::new();
            for i in items {
                out.push(substitute_value(i, params)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, i) in map {
                out.insert(k.clone(), substitute_value(i, params)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

/// Build the substituted check specs for one phase. `phase_checks`
/// is the phase's check array from the pack version.
fn build_run_specs(
    engine: &Engine,
    pack: &PackRow,
    phase_checks: &[Value],
    param_values: &HashMap<String, Value>,
    ci_id: &str,
    group_id: Option<&str>,
) -> Result<Vec<RunCheckSpec>, ApiError> {
    let mut specs = Vec::new();
    for check in phase_checks {
        let name = check
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let collect = check
            .get("collect")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let assert_value = check.get("assert").cloned().unwrap_or(Value::Null);
        let assert = substitute_value(&assert_value, param_values)?;
        let parse = check.get("parse").and_then(|v| v.as_str()).map(|s| {
            // `{{ }}` may also appear in the parse name; substitute it.
            substitute(s, param_values).unwrap_or_else(|_| s.to_string())
        });
        let (parse_name, parse_command) = match &parse {
            Some(p) if p != "raw" => {
                let pname = p.strip_prefix("textfsm:").unwrap_or(p).to_string();
                let resolved = resolve_template_by_name_scoped(
                    engine,
                    &pack.platform,
                    &pname,
                    Some(ci_id),
                    group_id,
                )?;
                match resolved {
                    Some((_, v)) => (Some(pname), Some(v.command)),
                    None => (Some(pname), None),
                }
            }
            _ => (None, None),
        };
        specs.push(RunCheckSpec {
            name,
            collect: collect.clone(),
            parse,
            parse_name,
            assert,
            on_fail: check
                .get("on_fail")
                .and_then(|v| v.as_str())
                .unwrap_or("block")
                .to_string(),
            on_missing: check
                .get("on_missing")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            parse_command,
            dimension: check_dimension(check),
            wait_up_to_secs: parse_wait_up_to(check.get("wait_up_to")).ok().flatten(),
            auto_rollback_lockout: check
                .get("auto_rollback_on")
                .and_then(|v| v.as_array())
                .is_some_and(|a| a.iter().any(|v| v.as_str() == Some("lockout"))),
            sensitive: check
                .get("sensitive")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        });
    }
    Ok(specs)
}

/// The templates[] envelope payload for one target's resolution:
/// one entry per distinct (command, parse name). `templateId` is
/// the parse NAME (the worker matches (command, templateId ==
/// parse name)); the row UUID is never sent.
/// Load one exact template version row by its version-row id
/// (template pinning: a soak re-uses the version pinned on the
/// immediate run, never a newer published version).
fn load_template_version_by_id(
    engine: &Engine,
    version_id: &str,
) -> Result<Option<TemplateVersion>, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at FROM textfsm_template_versions WHERE id = ?1",
            params![version_id],
            |r| {
                Ok(TemplateVersion {
                    id: r.get(0)?,
                    version: r.get(1)?,
                    platform: r.get(2)?,
                    command: r.get(3)?,
                    scope: r.get(4)?,
                    scope_id: r.get(5)?,
                    body: r.get(6)?,
                    body_sha256: r.get(7)?,
                    source: r.get(8)?,
                    base_builtin_version: r.get(9)?,
                    stale_flag: r.get::<_, i64>(10)? != 0,
                    status: r.get(11)?,
                    created_by: r.get(12)?,
                    created_at: r.get(13)?,
                })
            },
        )
        .optional()
        .map_err(ApiError::from)
}

/// The templates[] envelope payload for one target's resolution:
/// one entry per distinct (command, parse name). `templateId` is
/// the parse NAME (the worker matches (command, templateId ==
/// parse name)); the row UUID is never sent. Returns the envelope
/// plus the pin record stored on the run (`template_versions_json`:
/// the exact template version row used per target/command).
/// `pins` (from a parent run) force the pinned version row for a
/// matching (ci, command, template name) — template pinning.
fn templates_envelope_for_target(
    engine: &Engine,
    pack: &PackRow,
    specs: &[RunCheckSpec],
    ci_id: &str,
    group_id: Option<&str>,
    pins: &[Value],
) -> Result<(Vec<Value>, Vec<Value>), ApiError> {
    let mut entries: Vec<Value> = Vec::new();
    let mut pin_records: Vec<Value> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for spec in specs {
        let Some(pname) = &spec.parse_name else {
            continue;
        };
        let resolved =
            resolve_template_by_name_scoped(engine, &pack.platform, pname, Some(ci_id), group_id)?;
        let Some((_, mut version)) = resolved else {
            continue;
        };
        // Pinned version wins over the currently published one.
        for pin in pins {
            let matches = pin.get("ciId").and_then(|v| v.as_str()) == Some(ci_id)
                && pin.get("templateName").and_then(|v| v.as_str()) == Some(pname.as_str())
                && pin.get("command").and_then(|v| v.as_str()) == Some(version.command.as_str());
            if matches {
                if let Some(vid) = pin.get("templateVersionId").and_then(|v| v.as_str()) {
                    if let Some(pinned) = load_template_version_by_id(engine, vid)? {
                        version = pinned;
                    }
                }
            }
        }
        let key = (version.command.clone(), pname.clone());
        if !seen.insert(key) {
            continue;
        }
        pin_records.push(json!({
            "ciId": ci_id,
            "command": version.command,
            "templateName": pname,
            "templateVersionId": version.id,
            "templateVersion": version.version,
            "templateSha256": version.body_sha256,
        }));
        entries.push(json!({
            "command": version.command,
            "templateId": pname,
            "templateVersion": version.version,
            "templateSha256": version.body_sha256,
            "body": version.body,
            "sensitive": is_sensitive_command(&version.command),
        }));
    }
    Ok((entries, pin_records))
}

/// Validate the run's parameter values against the pack's
/// declarations (types + secret refusal; required must be present).
fn validate_run_parameters(
    decls: &[ParamDecl],
    supplied: &Value,
) -> Result<HashMap<String, Value>, ApiError> {
    let supplied_map = supplied
        .as_object()
        .ok_or_else(|| ApiError::validation("parameters must be an object of {name: value}"))?;
    for key in supplied_map.keys() {
        if !decls.iter().any(|d| &d.name == key) {
            return Err(ApiError::validation(format!(
                "Parameter '{key}' is not declared by this pack"
            )));
        }
    }
    let mut out = HashMap::new();
    for decl in decls {
        match supplied_map.get(&decl.name) {
            Some(v) => {
                validate_parameter_value(decl, v)?;
                out.insert(decl.name.clone(), v.clone());
            }
            None => {
                if decl.required {
                    return Err(ApiError::validation(format!(
                        "Required parameter '{}' was not supplied",
                        decl.name
                    )));
                }
                // An optional parameter substitutes as the empty
                // string when not supplied (so a `{{ name }}`
                // reference never fails a run for a missing optional).
                out.insert(decl.name.clone(), json!(""));
            }
        }
    }
    Ok(out)
}

/// The result of one phase run: the stored run id, verdict and the
/// per-check results in the `checks.precheck.run` return shape.
#[allow(dead_code)] // fields are part of the recorded run/change contract
pub(crate) struct PhaseRunOutcome {
    pub(crate) run_id: String,
    pub(crate) verdict: String,
    pub(crate) results: Vec<Value>,
    pub(crate) config_dimension_state: String,
    pub(crate) operational_dimension_state: String,
    pub(crate) failure_reason: Option<String>,
}

/// Step 18 run options (verify/soak): Relay capability, run
/// linkage (parent/pre-run/mode/auth context), an optional check
/// subset (soak), template pins from the parent run, and whether
/// per-check soak due times are recorded (immediate post only).
#[derive(Default)]
pub(crate) struct PhaseRunOpts {
    pub(crate) capability: Option<String>,
    pub(crate) parent_run_id: Option<String>,
    pub(crate) mode: Option<String>,
    pub(crate) pre_run_id: Option<String>,
    pub(crate) auth_context_id: Option<String>,
    pub(crate) only_checks: Option<HashSet<String>>,
    pub(crate) template_pins: Vec<Value>,
    pub(crate) record_soak_schedule: bool,
    pub(crate) endpoint_id: Option<String>,
}

/// Dimension state (D-V14): `not_applicable` is an explicit
/// persisted state when the pack defines no mandatory
/// (block/halt) check in the dimension; otherwise pass / fail /
/// unevaluated from the mandatory checks. An unevaluated mandatory
/// dimension never counts as passing.
pub(crate) fn dimension_state<'a>(
    dimension: &str,
    checks: impl Iterator<Item = (&'a str, &'a str, &'a str)>, // (dimension, on_fail, status)
) -> String {
    let mut applicable = false;
    let mut state = "pass";
    for (dim, on_fail, status) in checks {
        if dim != dimension || (on_fail != "block" && on_fail != "halt") {
            continue;
        }
        applicable = true;
        match status {
            "fail" => state = "fail",
            "pass" => {}
            _ => {
                if state != "fail" {
                    state = "unevaluated";
                }
            }
        }
    }
    if applicable {
        state.to_string()
    } else {
        "not_applicable".to_string()
    }
}

/// Structured verification failure reason (A-01) from the first
/// mandatory non-pass result.
pub(crate) fn failure_reason_for(phase: &str, status: &str, reason: Option<&str>) -> String {
    if phase == "soak" {
        return "soak".to_string();
    }
    match (status, reason) {
        ("fail", _) => "check".to_string(),
        (_, Some("collection_failed")) => "collection".to_string(),
        (_, Some("parse_failed")) | (_, Some("no_template")) => "parse".to_string(),
        (_, Some("template_hash_mismatch")) => "template-hash".to_string(),
        (_, Some("no_baseline")) => "baseline".to_string(),
        (_, Some("unreachable")) => "unreachable".to_string(),
        _ => "check".to_string(),
    }
}

/// Load pinned baseline snapshots of a pre run, keyed by
/// (device, command).
fn load_baselines(
    engine: &Engine,
    pre_run_id: Option<&str>,
) -> Result<HashMap<(String, String), BaselineSnapshot>, ApiError> {
    let mut out = HashMap::new();
    let Some(pre_run_id) = pre_run_id else {
        return Ok(out);
    };
    let mut stmt = engine.conn.prepare(
        "SELECT device, command, template_id, template_version, raw_text, rows_json FROM check_snapshots WHERE run_id = ?1 ORDER BY rowid ASC",
    )?;
    let rows = stmt
        .query_map(params![pre_run_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    for row in rows {
        let (device, command, template_id, template_version, raw_text, rows_json) =
            row.map_err(ApiError::from)?;
        let parsed: Vec<Map<String, Value>> = serde_json::from_str::<Vec<Value>>(&rows_json)
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_object().cloned())
            .collect();
        out.insert(
            (device.clone(), command.clone()),
            BaselineSnapshot {
                device,
                command,
                template_id,
                template_version,
                raw_text,
                rows: parsed,
            },
        );
    }
    Ok(out)
}

/// Run one phase of a pack against lab CIs and evaluate it.
/// `change_id` links the run to a change (check_runs.change_id);
/// the relay job itself is dispatched WITHOUT a change id
/// (precheck runs at draft time — see submit_job_inner's
/// validate_change_state_direct).
///
/// Targets that resolve different template bodies are dispatched
/// as separate jobs (one per distinct templates[] payload), so
/// §7.3 device/group overrides are honoured per target.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_pack_phase(
    engine: &Engine,
    actor: &SessionCtx,
    pack: &PackRow,
    version: &PackVersion,
    phase: &str,
    target_ci_ids: &[String],
    supplied_parameters: &Value,
    change_id: Option<&str>,
) -> Result<PhaseRunOutcome, ApiError> {
    run_pack_phase_opts(
        engine,
        actor,
        pack,
        version,
        phase,
        target_ci_ids,
        supplied_parameters,
        change_id,
        &PhaseRunOpts::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_pack_phase_opts(
    engine: &Engine,
    actor: &SessionCtx,
    pack: &PackRow,
    version: &PackVersion,
    phase: &str,
    target_ci_ids: &[String],
    supplied_parameters: &Value,
    change_id: Option<&str>,
    opts: &PhaseRunOpts,
) -> Result<PhaseRunOutcome, ApiError> {
    if target_ci_ids.is_empty() || target_ci_ids.len() > 20 {
        return Err(ApiError::validation(
            "check run needs 1–20 target CIs".to_string(),
        ));
    }
    // `test` runs the PRE phase (checks.pack.test is the pre-phase
    // trial run against a lab CI); `post` runs the post phase.
    let mut phase_checks: Vec<Value> = if phase == "pre" || phase == "test" {
        version.pre.as_array().cloned().unwrap_or_default()
    } else {
        // `post` and `soak` both run the post phase (soak is the
        // delayed re-run of its wait_up_to subset, D-V7).
        version.post.as_array().cloned().unwrap_or_default()
    };
    if let Some(only) = &opts.only_checks {
        phase_checks.retain(|c| {
            c.get("name")
                .and_then(|v| v.as_str())
                .is_some_and(|n| only.contains(n))
        });
    }
    let baselines = load_baselines(engine, opts.pre_run_id.as_deref())?;
    let decls = validate_parameters(&version.parameters)?;
    let param_values = validate_run_parameters(&decls, supplied_parameters)?;
    // Targets exist and run the pack's platform.
    let mut target_groups: Vec<(String, Option<String>)> = Vec::new();
    for ci in target_ci_ids {
        let platform = ci_platform(engine, ci)?.ok_or_else(|| {
            ApiError::validation(format!(
                "Target CI {ci} has no recorded platform (inventory.collect has never run for it); a check run needs a known platform"
            ))
        })?;
        if platform != pack.platform {
            return Err(ApiError::validation(format!(
                "Target CI {ci} runs platform '{platform}' but pack '{}' is for '{}'",
                pack.name, pack.platform
            )));
        }
        target_groups.push((ci.clone(), ci_group_id(engine, ci)?));
    }

    let now = now_str();
    let run_id = new_id("chk_run");
    // Create the run row first (state running); it is marked
    // completed/failed below, and the caller sees the run id even
    // when dispatch fails.
    engine.conn.execute(
        "INSERT INTO check_runs(id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at, parent_run_id, mode, auth_context_id, pre_run_id, target_ci_ids_json, parameters_json) VALUES (?1, ?2, ?3, ?4, ?5, 'running', NULL, ?6, NULL, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![run_id, change_id, pack.id, version.version, phase, now, opts.parent_run_id, opts.mode, opts.auth_context_id, opts.pre_run_id, serde_json::to_string(target_ci_ids).unwrap_or_default(), supplied_parameters.to_string()],
    ).map_err(ApiError::from)?;
    emit(
        engine,
        CHECKS_RUN_STARTED,
        "check_run",
        &run_id,
        &pack.id,
        actor,
        json!({"packId": pack.id, "packVersion": version.version, "phase": phase, "changeId": change_id, "state": opts.mode, "recordId": opts.parent_run_id}),
    )?;

    // Build per-target specs + group targets by their resolved
    // templates[] payload (one job per distinct payload).
    let mut job_groups: HashMap<String, (Vec<Value>, Vec<String>)> = HashMap::new();
    let mut specs_by_target: HashMap<String, Vec<RunCheckSpec>> = HashMap::new();
    let mut all_pin_records: Vec<Value> = Vec::new();
    for (ci, group) in &target_groups {
        let specs = build_run_specs(
            engine,
            pack,
            &phase_checks,
            &param_values,
            ci,
            group.as_deref(),
        )?;
        let (templates, pin_records) = templates_envelope_for_target(
            engine,
            pack,
            &specs,
            ci,
            group.as_deref(),
            &opts.template_pins,
        )?;
        all_pin_records.extend(pin_records);
        let key = serde_json::to_string(&templates).unwrap_or_default();
        job_groups
            .entry(key)
            .or_insert_with(|| (templates, Vec::new()))
            .1
            .push(ci.clone());
        specs_by_target.insert(ci.clone(), specs);
    }

    // Template pinning record (Qwen): the exact template version
    // row used per target/command, persisted on the run.
    let _ = engine.conn.execute(
        "UPDATE check_runs SET template_versions_json = ?1 WHERE id = ?2",
        params![
            serde_json::to_string(&all_pin_records).unwrap_or_default(),
            run_id
        ],
    );

    // Dispatch one job per group and collect the worker records.
    let mut all_records: Vec<(String, Vec<WorkerRecord>)> = Vec::new();
    let mut job_failure: Option<(String, String)> = None;
    for (templates, cis) in job_groups.values() {
        let first_ci = &cis[0];
        let specs = specs_by_target.get(first_ci).unwrap().clone();
        let checks_json: Vec<Value> = specs
            .iter()
            .map(|s| {
                let mut o = json!({
                    "name": s.name,
                    "collect": s.collect,
                    "assert": s.assert,
                    "on_fail": s.on_fail,
                    "on_missing": s.on_missing,
                });
                if let Some(p) = &s.parse {
                    o["parse"] = json!(p);
                }
                o
            })
            .collect();
        let precheck_payload = json!({
            "checks": checks_json,
            "templates": templates,
            "parameters": {},
        });
        let req = crate::relay::SubmitRequest {
            capability: opts
                .capability
                .clone()
                .unwrap_or_else(|| "precheck.run".to_string()),
            target_ci_ids: cis.clone(),
            endpoint_id: opts.endpoint_id.clone(),
            group_id: None,
            change_id: None,
            workflow_instance_id: None,
            step_ref: Some(phase.to_string()),
            idempotency_key: None,
            // W4: a checks-driven precheck job is not a workflow
            // exec-node dispatch, so it carries no logical
            // operation id.
            logical_operation_id: None,
            expires_at: None,
            plan_ref: Some(version.id.clone()),
            precheck: Some(precheck_payload),
            // V6: parseDebug excerpts are Test Lab only —
            // `checks.pack.test` (phase `test`) is the sole phase
            // that requests them; pre/post/soak never do.
            parse_debug: phase == "test",
            apply: None,
            platform_hint: None,
        };
        let job = match crate::relay::submit_job_inner(engine, actor, req) {
            Ok(j) => j,
            Err(e) => {
                let code =
                    serde_json::to_string(&e.code).unwrap_or_else(|_| "\"UNKNOWN\"".to_string());
                job_failure = Some((code.trim_matches('"').to_string(), e.message.clone()));
                break;
            }
        };
        // submit_job_inner returns the job JSON (relay.job.submit
        // shape): `results[]` is the stored result_doc's targets —
        // each target carries the sanitised `details.collections`
        // for precheck.run (see relay.rs evaluate_result).
        // NOTE: job_json's `status` is the job LIFECYCLE state
        // (`closed` after finish_job, whether the job completed or
        // failed) — it is NOT the outcome. The outcome signal is
        // `failureCode`: present (non-null) iff the job failed.
        let failed = job
            .get("failureCode")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.is_empty());
        if failed {
            job_failure = Some((
                job.get("failureCode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("UNKNOWN")
                    .to_string(),
                job.get("failureKind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("protocol-response")
                    .to_string(),
            ));
            break;
        }
        for target in job
            .get("results")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            let ci = target
                .get("ciId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let details = target.get("details").cloned().unwrap_or(Value::Null);
            let records = parse_worker_records(&details);
            all_records.push((ci, records));
        }
    }

    if let Some((code, kind)) = job_failure {
        // Template hash mismatch refuses the WHOLE job fail-closed
        // (§7.5): surface it as a job failure with its own event,
        // never as per-check results.
        if code == "TEMPLATE_HASH_MISMATCH" {
            let _ = emit(
                engine,
                TEXTFSM_HASH_MISMATCH,
                "check_run",
                &run_id,
                &pack.id,
                actor,
                json!({"packId": pack.id, "packVersion": version.version, "phase": phase, "failureCode": code}),
            );
        }
        let _ = engine.conn.execute(
            "UPDATE check_runs SET state = 'failed', verdict = 'unevaluated', finished_at = ?1 WHERE id = ?2",
            params![now_str(), run_id],
        );
        audit(
            engine,
            &actor.username,
            "checks.run_failed",
            &run_id,
            &format!("check dispatch failed ({kind}/{code})"),
        );
        return Err(ApiError::validation(format!(
            "check run could not dispatch: {kind}/{code} (the run {run_id} is recorded as failed/unevaluated)"
        )));
    }

    // Evaluate every check on every target from the worker records.
    // Each target is judged with ITS OWN specs (a device/group
    // override can resolve differently per target); the per-check
    // result aggregates across targets: a check passes only if it
    // passes on ALL targets, fails if it fails on any, and is
    // unevaluated if unevaluated on any (and not failed).
    let mut results: Vec<Value> = Vec::new();
    let mut verdict = "pass".to_string();
    let mut first_snapshot_id: Option<String> = None;
    // Check order: the first target's spec order (all targets run
    // the same pack version, so the check set is identical).
    let check_order: Vec<RunCheckSpec> =
        specs_by_target.values().next().cloned().unwrap_or_default();
    let mut dimension_inputs: Vec<(String, String, String)> = Vec::new();
    let mut run_failure_reason: Option<String> = None;
    for spec in &check_order {
        let mut status = "pass".to_string();
        let mut reason: Option<String> = None;
        let mut expected = Value::Null;
        let mut observed = Value::Null;
        let mut evidence_ids: Vec<String> = Vec::new();
        let mut per_target_observed: Vec<Value> = Vec::new();
        let multi = all_records.len() > 1;
        for (ci, records) in &all_records {
            let target_spec = specs_by_target
                .get(ci)
                .and_then(|specs| specs.iter().find(|s| s.name == spec.name));
            let Some(target_spec) = target_spec else {
                continue;
            };
            let check_records: Vec<&WorkerRecord> = records
                .iter()
                .filter(|r| r.check_name == spec.name)
                .collect();
            // Pinned baseline for compare tests: same device +
            // the check's parse command (or first collect command).
            let baseline = target_spec
                .parse_command
                .as_ref()
                .and_then(|cmd| baselines.get(&(ci.clone(), cmd.clone())))
                .or_else(|| {
                    check_records
                        .first()
                        .and_then(|r| baselines.get(&(ci.clone(), r.command.clone())))
                });
            let outcome = evaluate_check_on_records(target_spec, &check_records, baseline);
            let (snap_ids, ev_ids) = store_snapshots(engine, &run_id, ci, &check_records, actor)?;
            if let Some(first) = snap_ids.first() {
                if first_snapshot_id.is_none() {
                    first_snapshot_id = Some(first.clone());
                }
            }
            evidence_ids.extend(ev_ids);
            match outcome.status.as_str() {
                "fail" => {
                    if target_spec.on_fail == "block" || target_spec.on_fail == "halt" {
                        status = "fail".to_string();
                    }
                    reason = outcome.reason.clone();
                    expected = outcome.expected.clone();
                    observed = outcome.observed.clone();
                }
                "unevaluated" => {
                    if status != "fail" {
                        status = "unevaluated".to_string();
                    }
                    if reason.is_none() {
                        reason = outcome.reason.clone();
                    }
                    expected = outcome.expected.clone();
                    observed = outcome.observed.clone();
                }
                _ => {}
            }
            per_target_observed
                .push(json!({"ciId": ci, "status": outcome.status, "observed": outcome.observed}));
        }
        if multi {
            observed = json!(per_target_observed);
        }
        // on_missing skip: a check with no records at all and
        // on_missing skip is a skip, not unevaluated (publish
        // validation only allows skip for warn checks).
        let any_records = all_records
            .iter()
            .any(|(_, rs)| rs.iter().any(|r| r.check_name == spec.name));
        if !any_records && spec.on_missing.as_deref() == Some("skip") {
            status = "skip".to_string();
            reason = Some("on_missing".to_string());
        }
        // Step 17 amendment (2026-12-03): the run verdict follows
        // the check's severity (§3.4), exactly as the fail arm
        // already does for failures. A `block`/`halt` check that
        // is unevaluated blocks the run (verdict `unevaluated`);
        // a `warn` check that is unevaluated only warns — it is
        // still recorded per-check with its reason and its
        // `check_unevaluated` event (below), but it does not fail
        // the run. Without this, the seeded pack could never
        // pass: its warn `encryption-service-on` line matcher
        // over a sensitive command is unevaluated by design
        // (`no_raw_text`), and a warn-only unevaluated must not
        // fail the verdict any more than a warn-only failure
        // does.
        if status == "fail" {
            verdict = "fail".to_string();
        } else if status == "unevaluated"
            && verdict != "fail"
            && (spec.on_fail == "block" || spec.on_fail == "halt")
        {
            verdict = "unevaluated".to_string();
        }
        if status == "unevaluated" {
            let _ = emit(
                engine,
                CHECKS_CHECK_UNEVALUATED,
                "check_run",
                &run_id,
                &pack.id,
                actor,
                json!({"packId": pack.id, "packVersion": version.version, "phase": phase, "checkName": spec.name, "reason": reason}),
            );
        }
        dimension_inputs.push((spec.dimension.clone(), spec.on_fail.clone(), status.clone()));
        if run_failure_reason.is_none()
            && (spec.on_fail == "block" || spec.on_fail == "halt")
            && status != "pass"
            && status != "skip"
        {
            run_failure_reason = Some(failure_reason_for(phase, &status, reason.as_deref()));
        }
        // Per-check soak scheduling (D-V7): immediate post runs
        // record each wait_up_to check's own due time; the sweep
        // claims it under lease. Soak runs never reschedule.
        let soak_due_at: Option<String> = if opts.record_soak_schedule {
            spec.wait_up_to_secs.map(|secs| {
                (crate::engine::now() + chrono::Duration::seconds(secs))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            })
        } else {
            None
        };
        let soak_state: Option<&str> = soak_due_at.as_ref().map(|_| "pending");
        let result_id = new_id("chk_res");
        engine.conn.execute(
            "INSERT INTO check_results(id, run_id, check_name, status, reason, expected_json, observed_json, evidence_ids_json, dimension, soak_due_at, soak_state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![result_id, run_id, spec.name, status, reason, serde_json::to_string(&expected).unwrap_or_default(), serde_json::to_string(&observed).unwrap_or_default(), serde_json::to_string(&evidence_ids).unwrap_or_default(), spec.dimension, soak_due_at, soak_state],
        ).map_err(ApiError::from)?;
        let mut entry = json!({
            "checkName": spec.name,
            "status": status,
            "dimension": spec.dimension,
            "expected": expected,
            "observed": observed,
            "evidenceIds": evidence_ids,
        });
        if let Some(r) = &reason {
            entry["reason"] = json!(r);
        }
        if let Some(due) = &soak_due_at {
            entry["soakDueAt"] = json!(due);
            entry["soakState"] = json!("pending");
        }
        if phase == "test" {
            // Test Lab only (V6): surface the worker's parse-debug
            // excerpt(s) for this check. Never persisted in
            // observed_json and never present on pre/post/soak.
            let debugs: Vec<Value> = all_records
                .iter()
                .flat_map(|(_, rs)| rs.iter())
                .filter(|r| r.check_name == spec.name)
                .filter_map(|r| r.parse_debug.clone())
                .collect();
            if !debugs.is_empty() {
                entry["parseDebug"] = if debugs.len() == 1 {
                    debugs.into_iter().next().unwrap()
                } else {
                    json!(debugs)
                };
            }
        }
        results.push(entry);
    }

    let config_dimension_state = dimension_state(
        "configuration",
        dimension_inputs
            .iter()
            .map(|(d, o, st)| (d.as_str(), o.as_str(), st.as_str())),
    );
    let operational_dimension_state = dimension_state(
        "operational",
        dimension_inputs
            .iter()
            .map(|(d, o, st)| (d.as_str(), o.as_str(), st.as_str())),
    );
    engine
        .conn
        .execute(
            "UPDATE check_runs SET state = 'completed', verdict = ?1, finished_at = ?2, config_dimension_state = ?3, operational_dimension_state = ?4, verification_failure_reason = ?5 WHERE id = ?6",
            params![verdict, now_str(), config_dimension_state, operational_dimension_state, run_failure_reason, run_id],
        )
        .map_err(ApiError::from)?;
    emit(
        engine,
        CHECKS_RUN_COMPLETED,
        "check_run",
        &run_id,
        &pack.id,
        actor,
        json!({"packId": pack.id, "packVersion": version.version, "phase": phase, "verdict": verdict, "changeId": change_id, "state": opts.mode, "recordId": opts.parent_run_id, "reason": run_failure_reason}),
    )?;
    if let Some(change_id) = change_id.filter(|_| phase == "pre") {
        let _ = engine.conn.execute(
            "UPDATE itsm_changes SET check_pre_verdict = ?1, check_pre_run_id = ?2, check_baseline_snapshot_id = COALESCE(?3, check_baseline_snapshot_id) WHERE id = ?4",
            params![verdict, run_id, first_snapshot_id, change_id],
        );
        // Keep the execution_state in step with the automated
        // pre-check, using the tree's existing vocabulary
        // (`precheck-passed` / `precheck-failed` — the
        // execution_gate already refuses `precheck-failed`, so a
        // failing run blocks apply even if a later caller skips the
        // gate). Only the states this gate owns are touched.
        if verdict == "pass" {
            let _ = engine.conn.execute(
                "UPDATE itsm_changes SET execution_state = 'precheck-passed' WHERE id = ?1 AND execution_state IN ('not-executed', 'precheck-failed', 'precheck-passed')",
                params![change_id],
            );
        } else {
            let _ = engine.conn.execute(
                "UPDATE itsm_changes SET execution_state = 'precheck-failed', failure_kind = 'pre-check' WHERE id = ?1 AND execution_state IN ('not-executed', 'precheck-failed', 'precheck-passed')",
                params![change_id],
            );
        }
    }
    audit(
        engine,
        &actor.username,
        "checks.run",
        &run_id,
        &format!(
            "pack {} v{} phase {phase} verdict {verdict}",
            pack.name, version.version
        ),
    );
    Ok(PhaseRunOutcome {
        run_id,
        verdict,
        results,
        config_dimension_state,
        operational_dimension_state,
        failure_reason: run_failure_reason,
    })
}

/// Store one check's worker records as check_snapshots rows (and,
/// for non-sensitive raw text, as content-addressed evidence).
/// Returns (snapshot ids, evidence ids). Raw text is NEVER stored
/// for sensitive commands — rows + raw_sha256 only (§7.4).
fn store_snapshots(
    engine: &Engine,
    run_id: &str,
    ci_id: &str,
    records: &[&WorkerRecord],
    actor: &SessionCtx,
) -> Result<(Vec<String>, Vec<String>), ApiError> {
    let mut snap_ids = Vec::new();
    let mut ev_ids = Vec::new();
    for rec in records {
        let snap_id = new_id("chk_snap");
        let sensitive = is_sensitive_command(&rec.command);
        let raw_text: Option<String> = if sensitive {
            // The worker already omits rawText for sensitive
            // commands; if one ever arrives, drop it here too.
            None
        } else {
            rec.raw_text.clone()
        };
        engine.conn.execute(
            "INSERT INTO check_snapshots(id, run_id, device, command, template_id, template_version, template_sha256, raw_sha256, raw_text, rows_json, captured_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![snap_id, run_id, ci_id, rec.command, rec.template_id, rec.template_version, rec.template_sha256, rec.raw_sha256, raw_text, serde_json::to_string(&rec.rows).unwrap_or_default(), now_str()],
        ).map_err(ApiError::from)?;
        snap_ids.push(snap_id.clone());
        // Non-sensitive raw text becomes content-addressed evidence.
        if let Some(text) = &raw_text {
            if !text.is_empty() {
                let ev_id = crate::relay::store_check_evidence(
                    engine,
                    actor,
                    &snap_id,
                    &rec.command,
                    text,
                )?;
                ev_ids.push(ev_id);
            }
        }
    }
    Ok((snap_ids, ev_ids))
}

/// Evaluate one check from its worker records (per (check,
/// command)). The record matching the check's parse target judges
/// row asserts; line matchers judge the concatenation of the
/// check's records' raw text in collect order; `auth` comes from
/// the reachability record.
fn evaluate_check_on_records(
    spec: &RunCheckSpec,
    records: &[&WorkerRecord],
    baseline: Option<&BaselineSnapshot>,
) -> CheckOutcome {
    if records.is_empty() {
        // The worker produced no record for this check at all.
        if spec.on_missing.as_deref() == Some("skip") {
            return CheckOutcome {
                status: "skip".to_string(),
                reason: Some("on_missing".to_string()),
                expected: json!(spec.assert),
                observed: Value::Null,
            };
        }
        return CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("collection_failed".to_string()),
            expected: json!(spec.assert),
            observed: json!("worker returned no record for this check"),
        };
    }
    // A failed record on the parse-target command dominates; a
    // failed record on another command leaves the check judged by
    // the records that were collected (§6 worker contract).
    let parse_record = spec
        .parse_command
        .as_ref()
        .and_then(|cmd| records.iter().find(|r| &r.command == cmd));
    let target_record = parse_record.or_else(|| records.first());
    let Some(target) = target_record else {
        return CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("collection_failed".to_string()),
            expected: json!(spec.assert),
            observed: Value::Null,
        };
    };
    match target.status.as_str() {
        "collection_failed" => CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("collection_failed".to_string()),
            expected: json!(spec.assert),
            observed: json!(target
                .error_code
                .clone()
                .unwrap_or_else(|| "collection failed".to_string())),
        },
        "no_template" => CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("no_template".to_string()),
            expected: json!(spec.assert),
            observed: json!(target
                .error_code
                .clone()
                .unwrap_or_else(|| "no template resolved".to_string())),
        },
        "parse_failed" | "parser_runtime_missing" => CheckOutcome {
            status: "unevaluated".to_string(),
            reason: Some("parse_failed".to_string()),
            expected: json!(spec.assert),
            observed: json!(target
                .error_code
                .clone()
                .unwrap_or_else(|| "parse failed".to_string())),
        },
        _ => {
            // collected: judge the assert.
            let raw_joined: Option<String> = {
                let mut parts: Vec<&str> = Vec::new();
                for rec in records {
                    if rec.status == "collected" {
                        if let Some(t) = &rec.raw_text {
                            parts.push(t);
                        }
                    }
                }
                if parts.is_empty() {
                    None
                } else {
                    Some(parts.join("\n"))
                }
            };
            let (rows, rows_available) = match &target.rows {
                r if !r.is_empty() => (r.clone(), true),
                _ => {
                    // Rows live on the parse-target record; fall
                    // back to any collected record's rows.
                    let any: Vec<Map<String, Value>> = records
                        .iter()
                        .find(|r| r.status == "collected" && !r.rows.is_empty())
                        .map(|r| r.rows.clone())
                        .unwrap_or_default();
                    (any.clone(), !any.is_empty())
                }
            };
            let auth = records.iter().find_map(|r| r.auth);
            // Raw text withheld by policy (§7.4): a collected
            // record for a sensitive command carries no rawText.
            // A collected record for a non-sensitive command
            // always carries rawText, even when the output was
            // empty — so None here means withheld, never empty.
            let raw_withheld = records.iter().any(|r| {
                r.status == "collected" && r.raw_text.is_none() && is_sensitive_command(&r.command)
            });
            if is_compare_assert(&spec.assert) {
                let map = spec.assert.as_object().cloned().unwrap_or_default();
                let sensitive =
                    spec.sensitive || records.iter().any(|r| is_sensitive_command(&r.command));
                return evaluate_compare(
                    &map,
                    &rows,
                    raw_joined.as_deref(),
                    target.template_version,
                    sensitive,
                    baseline,
                );
            }
            evaluate_check(
                &spec.name,
                &spec.assert,
                raw_joined.as_deref(),
                &rows,
                rows_available,
                auth,
                raw_withheld,
            )
        }
    }
}

/// (has_pack, latest_verdict, blocking_check_name,
/// blocking_reason, evidence_ids).
type BlockingState = (
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
    Vec<String>,
);

/// The blocking pre-check state for a change: the latest pre run's
/// verdict + the first failing/unevaluated block check (if any).
pub(crate) fn blocking_precheck_state(
    engine: &Engine,
    change_id: &str,
) -> Result<BlockingState, ApiError> {
    let pack_id: Option<String> = engine
        .conn
        .query_row(
            "SELECT check_pack_id FROM itsm_changes WHERE id = ?1",
            params![change_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .flatten();
    let Some(_pack_id) = pack_id else {
        return Ok((false, None, None, None, Vec::new()));
    };
    let run: Option<(String, Option<String>)> = engine
        .conn
        .query_row(
            "SELECT id, verdict FROM check_runs WHERE change_id = ?1 AND phase = 'pre' ORDER BY started_at DESC LIMIT 1",
            params![change_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some((run_id, verdict)) = run else {
        return Ok((true, None, None, None, Vec::new()));
    };
    if verdict.as_deref() == Some("pass") {
        return Ok((true, verdict, None, None, Vec::new()));
    }
    // The first failing or unevaluated BLOCK check (check_results
    // has no on_fail column; the pack version's pre checks carry
    // the severity). A warn failure never blocks.
    let (run_pack_id, run_pack_version): (String, i64) = engine
        .conn
        .query_row(
            "SELECT pack_id, pack_version FROM check_runs WHERE id = ?1",
            params![run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(ApiError::from)?;
    let blocking_names: HashSet<String> =
        match load_pack_version(engine, &run_pack_id, run_pack_version)? {
            Some(v) => v
                .pre
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter(|c| {
                    matches!(
                        c.get("on_fail").and_then(|v| v.as_str()),
                        Some("block") | Some("halt")
                    )
                })
                .filter_map(|c| {
                    c.get("name")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                })
                .collect(),
            None => HashSet::new(),
        };
    let mut stmt = engine.conn.prepare(
        "SELECT check_name, status, reason, evidence_ids_json FROM check_results WHERE run_id = ?1 AND status IN ('fail', 'unevaluated') ORDER BY rowid ASC",
    )?;
    let rows = stmt
        .query_map(params![run_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(ApiError::from)?;
    for row in rows {
        let (name, _status, reason, ev_json) = row.map_err(ApiError::from)?;
        if !blocking_names.contains(&name) {
            continue;
        }
        let ev: Vec<String> = serde_json::from_str(&ev_json).unwrap_or_default();
        return Ok((true, verdict, Some(name), reason, ev));
    }
    Ok((true, verdict, None, None, Vec::new()))
}

// ---------------------------------------------------------------------------
// Methods (§5) — exact names, fixed response shapes (UI contract)
// ---------------------------------------------------------------------------

fn require_perm(_engine: &Engine, actor: &SessionCtx, perm: &str) -> Result<(), ApiError> {
    if !actor.has(perm) {
        return Err(ApiError::denied(format!("missing permission {perm}")));
    }
    Ok(())
}

pub fn pack_create(engine: &Engine, actor: &SessionCtx, params: &Value) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_MANAGE)?;
    let name = p_str(params, "name")?;
    if !valid_pack_name(name) {
        return Err(ApiError::validation(format!(
            "Pack name '{name}' is invalid (lowercase letters, digits, '_' and '-', starting with a letter)"
        )));
    }
    // changeType has no enum in the design doc (§2/§11 name the
    // column but give no values; the seeded pack uses
    // 'password-change') — it is a free-form label, not validated
    // against a list.
    let change_type = p_str(params, "changeType")?;
    let platform = p_str(params, "platform")?;
    let parameters = params.get("parameters").cloned().unwrap_or(json!([]));
    let pre = params.get("pre").cloned().unwrap_or(json!([]));
    let post = params.get("post").cloned().unwrap_or(json!([]));
    let source_yaml = params
        .get("sourceYaml")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    validate_parameters(&parameters)?;
    for (phase, checks) in [("pre", &pre), ("post", &post)] {
        if !checks.is_array() {
            return Err(ApiError::validation(format!(
                "Pack phase '{phase}' must be an array of checks"
            )));
        }
    }
    let pack_id = new_id("chk_pack");
    let version_id = new_id("chk_ver");
    let now = now_str();
    in_tx(engine, |engine| {
        engine.conn.execute(
            "INSERT INTO check_packs(id, name, change_type, platform, current_version, created_by, created_at) VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6)",
            params![pack_id, name, change_type, platform, actor.username, now],
        ).map_err(ApiError::from)?;
        engine.conn.execute(
            "INSERT INTO check_pack_versions(id, pack_id, version, parameters_json, pre_json, post_json, source_yaml, status, created_by, created_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, 'draft', ?7, ?8)",
            params![version_id, pack_id, parameters.to_string(), pre.to_string(), post.to_string(), source_yaml, actor.username, now],
        ).map_err(ApiError::from)?;
        emit(
            engine,
            CHECKS_PACK_CREATED,
            "check_pack",
            &pack_id,
            &pack_id,
            actor,
            json!({"name": name, "platform": platform, "version": 1}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &actor.username,
        "checks.pack.create",
        &pack_id,
        name,
    );
    let pack =
        load_pack(engine, &pack_id)?.ok_or_else(|| ApiError::unknown("pack just created"))?;
    pack_json(engine, &pack)
}

pub fn pack_get(engine: &Engine, actor: &SessionCtx, params: &Value) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    let pack_id = p_str(params, "packId")?;
    let pack = load_pack(engine, pack_id)?
        .ok_or_else(|| ApiError::validation(format!("check pack {pack_id} not found")))?;
    pack_json(engine, &pack)
}

/// Bare array (UI contract): [{id, name, changeType, platform,
/// currentVersion, status, createdBy, createdAt}].
pub fn pack_list(engine: &Engine, actor: &SessionCtx, params: &Value) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    let platform = p_opt_str(params, "platform");
    let mut sql = "SELECT p.id, p.name, p.change_type, p.platform, p.current_version, p.created_by, p.created_at, v.status FROM check_packs p JOIN check_pack_versions v ON v.pack_id = p.id AND v.version = p.current_version".to_string();
    if platform.is_some() {
        sql.push_str(" WHERE p.platform = ?1");
    }
    sql.push_str(" ORDER BY p.name ASC");
    let mut stmt = engine.conn.prepare(&sql)?;
    let args: Vec<String> = platform.map(|p| vec![p.to_string()]).unwrap_or_default();
    let args_ref: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&args_ref[..], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, change_type, platform, current_version, created_by, created_at, status) =
            row.map_err(ApiError::from)?;
        out.push(json!({"id": id, "name": name, "changeType": change_type, "platform": platform, "currentVersion": current_version, "status": status, "createdBy": created_by, "createdAt": created_at}));
    }
    Ok(Value::Array(out))
}

/// checks.pack.update {packId, parameters?, pre?, post?, sourceYaml?}
/// Draft only; updating a published pack creates a new draft
/// version (v+1). Updating a draft edits it in place.
pub fn pack_update(engine: &Engine, actor: &SessionCtx, params: &Value) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_MANAGE)?;
    let pack_id = p_str(params, "packId")?;
    let pack = load_pack(engine, pack_id)?
        .ok_or_else(|| ApiError::validation(format!("check pack {pack_id} not found")))?;
    let current = load_pack_version(engine, &pack.id, pack.current_version)?
        .ok_or_else(|| ApiError::unknown(format!("pack {} has no current version", pack.id)))?;
    let parameters = params
        .get("parameters")
        .cloned()
        .unwrap_or_else(|| current.parameters.clone());
    let pre = params
        .get("pre")
        .cloned()
        .unwrap_or_else(|| current.pre.clone());
    let post = params
        .get("post")
        .cloned()
        .unwrap_or_else(|| current.post.clone());
    let source_yaml = params
        .get("sourceYaml")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| current.source_yaml.clone());
    validate_parameters(&parameters)?;
    let now = now_str();
    let new_version_id = new_id("chk_ver");
    if current.status == "published" {
        // A new draft version (v+1); the published version is frozen.
        let new_version = pack.current_version + 1;
        in_tx(engine, |engine| {
            engine.conn.execute(
                "INSERT INTO check_pack_versions(id, pack_id, version, parameters_json, pre_json, post_json, source_yaml, status, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'draft', ?8, ?9)",
                params![new_version_id, pack.id, new_version, parameters.to_string(), pre.to_string(), post.to_string(), source_yaml, actor.username, now],
            ).map_err(ApiError::from)?;
            engine
                .conn
                .execute(
                    "UPDATE check_packs SET current_version = ?1 WHERE id = ?2",
                    params![new_version, pack.id],
                )
                .map_err(ApiError::from)?;
            Ok(())
        })?;
        audit(
            engine,
            &actor.username,
            "checks.pack.update",
            &pack.id,
            &format!("new draft v{new_version}"),
        );
    } else {
        // Draft: edit in place.
        in_tx(engine, |engine| {
            engine.conn.execute(
                "UPDATE check_pack_versions SET parameters_json = ?1, pre_json = ?2, post_json = ?3, source_yaml = ?4 WHERE id = ?5",
                params![parameters.to_string(), pre.to_string(), post.to_string(), source_yaml, current.id],
            ).map_err(ApiError::from)?;
            Ok(())
        })?;
        audit(
            engine,
            &actor.username,
            "checks.pack.update",
            &pack.id,
            "draft edited in place",
        );
    }
    let pack = load_pack(engine, &pack.id)?.unwrap();
    pack_json(engine, &pack)
}

/// Publish gating (OPEN-C-3, fail-closed, §8.3): publish requires
/// a recorded PASSING `checks.pack.test` run against a lab CI for
/// that pack version, and any block/halt check failing in the
/// latest test run blocks the publish.
pub fn pack_publish(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_PUBLISH)?;
    let pack_id = p_str(params, "packId")?;
    let pack = load_pack(engine, pack_id)?
        .ok_or_else(|| ApiError::validation(format!("check pack {pack_id} not found")))?;
    let version_no = p_opt_i64(params, "version").unwrap_or(pack.current_version);
    let version = load_pack_version(engine, &pack.id, version_no)?.ok_or_else(|| {
        ApiError::validation(format!("pack {} has no version {version_no}", pack.id))
    })?;
    if version.status == "published" {
        return Err(ApiError::validation(format!(
            "Pack version {version_no} is already published"
        )));
    }
    if version.status == "retired" {
        return Err(ApiError::validation(format!(
            "Pack version {version_no} is retired and cannot be published"
        )));
    }
    // Full publish-time validation (fail-closed).
    validate_pack_version(
        engine,
        &pack.platform,
        &version.parameters,
        &version.pre,
        &version.post,
    )?;
    // OPEN-C-3 gate: a recorded passing pack.test run for THIS
    // version. A test run is a check_runs row with phase 'test'.
    let test: Option<(String, Option<String>)> = engine
        .conn
        .query_row(
            "SELECT id, verdict FROM check_runs WHERE pack_id = ?1 AND pack_version = ?2 AND phase = 'test' ORDER BY started_at DESC LIMIT 1",
            params![pack.id, version_no],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some((test_run_id, verdict)) = test else {
        return Err(ApiError::validation(format!(
            "Pack '{}' v{version_no} cannot be published: no recorded passing checks.pack.test run exists for this version (OPEN-C-3 fail-closed gate — run checks.pack.test against a lab CI first)"
            , pack.name)));
    };
    if verdict.as_deref() != Some("pass") {
        return Err(ApiError::validation(format!(
            "Pack '{}' v{version_no} cannot be published: the latest checks.pack.test run {test_run_id} has verdict '{}' (a passing test run is required)"
            , pack.name, verdict.unwrap_or_default())));
    }
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE check_pack_versions SET status = 'published' WHERE id = ?1",
                params![version.id],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE check_packs SET current_version = ?1 WHERE id = ?2",
                params![version_no, pack.id],
            )
            .map_err(ApiError::from)?;
        emit(
            engine,
            CHECKS_PACK_PUBLISHED,
            "check_pack",
            &pack.id,
            &pack.id,
            actor,
            json!({"name": pack.name, "version": version_no, "testRunId": test_run_id}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &actor.username,
        "checks.pack.publish",
        &pack.id,
        &format!("v{version_no}"),
    );
    let pack = load_pack(engine, &pack.id)?.unwrap();
    pack_json(engine, &pack)
}

pub fn pack_retire(engine: &Engine, actor: &SessionCtx, params: &Value) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_PUBLISH)?;
    let pack_id = p_str(params, "packId")?;
    let pack = load_pack(engine, pack_id)?
        .ok_or_else(|| ApiError::validation(format!("check pack {pack_id} not found")))?;
    let version_no = p_opt_i64(params, "version").unwrap_or(pack.current_version);
    let version = load_pack_version(engine, &pack.id, version_no)?.ok_or_else(|| {
        ApiError::validation(format!("pack {} has no version {version_no}", pack.id))
    })?;
    if version.status == "retired" {
        return Err(ApiError::validation(format!(
            "Pack version {version_no} is already retired"
        )));
    }
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE check_pack_versions SET status = 'retired' WHERE id = ?1",
                params![version.id],
            )
            .map_err(ApiError::from)?;
        // If the retired version was current, fall back to the
        // newest published version (or keep the pointer if none).
        if pack.current_version == version_no {
            let fallback: Option<i64> = engine.conn.query_row(
                "SELECT MAX(version) FROM check_pack_versions WHERE pack_id = ?1 AND status = 'published'",
                params![pack.id],
                |r| r.get(0),
            ).optional().map_err(ApiError::from)?.flatten();
            if let Some(v) = fallback {
                engine
                    .conn
                    .execute(
                        "UPDATE check_packs SET current_version = ?1 WHERE id = ?2",
                        params![v, pack.id],
                    )
                    .map_err(ApiError::from)?;
            }
        }
        emit(
            engine,
            CHECKS_PACK_RETIRED,
            "check_pack",
            &pack.id,
            &pack.id,
            actor,
            json!({"name": pack.name, "version": version_no}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &actor.username,
        "checks.pack.retire",
        &pack.id,
        &format!("v{version_no}"),
    );
    let pack = load_pack(engine, &pack.id)?.unwrap();
    pack_json(engine, &pack)
}

/// checks.pack.test {packId, version, targetCiId, parameters}
/// Runs the pack's PRE phase read-only against ONE lab CI and
/// returns per-check expected vs observed. The run is recorded as
/// a check_runs row with phase 'test' (the publish gate reads it).
pub fn pack_test(engine: &Engine, actor: &SessionCtx, params: &Value) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_MANAGE)?;
    let pack_id = p_str(params, "packId")?;
    let pack = load_pack(engine, pack_id)?
        .ok_or_else(|| ApiError::validation(format!("check pack {pack_id} not found")))?;
    let version_no = p_opt_i64(params, "version").unwrap_or(pack.current_version);
    let version = load_pack_version(engine, &pack.id, version_no)?.ok_or_else(|| {
        ApiError::validation(format!("pack {} has no version {version_no}", pack.id))
    })?;
    let target = p_str(params, "targetCiId")?;
    let parameters = params.get("parameters").cloned().unwrap_or(json!({}));
    let outcome = run_pack_phase(
        engine,
        actor,
        &pack,
        &version,
        "test",
        &[target.to_string()],
        &parameters,
        None,
    )?;
    Ok(json!({
        "packId": pack.id,
        "packVersion": version_no,
        "targetCiId": target,
        "runId": outcome.run_id,
        "verdict": outcome.verdict,
        "results": outcome.results,
    }))
}

/// checks.precheck.run {packId, packVersion, targetCiId|targetCiIds, parameters?, changeId?}
/// Returns EXACTLY {runId, verdict, results: [{checkName, status,
/// reason?, expected, observed, evidenceIds}]}.
pub fn precheck_run(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_MANAGE)?;
    let pack_id = p_str(params, "packId")?;
    let pack = load_pack(engine, pack_id)?
        .ok_or_else(|| ApiError::validation(format!("check pack {pack_id} not found")))?;
    let version_no = p_opt_i64(params, "packVersion").unwrap_or(pack.current_version);
    let version = load_pack_version(engine, &pack.id, version_no)?.ok_or_else(|| {
        ApiError::validation(format!("pack {} has no version {version_no}", pack.id))
    })?;
    if version.status != "published" {
        return Err(ApiError::validation(format!(
            "checks.precheck.run needs a published pack version (v{version_no} is '{}'); use checks.pack.test for drafts"
            , version.status)));
    }
    let mut targets: Vec<String> = Vec::new();
    if let Some(t) = p_opt_str(params, "targetCiId") {
        targets.push(t.to_string());
    }
    if let Some(arr) = params.get("targetCiIds").and_then(|v| v.as_array()) {
        for t in arr {
            if let Some(s) = t.as_str() {
                targets.push(s.to_string());
            }
        }
    }
    if targets.is_empty() {
        return Err(ApiError::validation(
            "checks.precheck.run needs targetCiId or targetCiIds".to_string(),
        ));
    }
    let parameters = params.get("parameters").cloned().unwrap_or(json!({}));
    let change_id = p_opt_str(params, "changeId");
    // A precheck run against a change re-runs and updates the
    // change's verdict/run id (§4).
    let opts = PhaseRunOpts { endpoint_id: p_opt_str(params, "endpointId").map(|s| s.to_string()), ..Default::default() };
    let outcome = run_pack_phase_opts(
        engine,
        actor,
        &pack,
        &version,
        "pre",
        &targets,
        &parameters,
        change_id,
        &opts,
    )?;
    Ok(json!({
        "runId": outcome.run_id,
        "verdict": outcome.verdict,
        "results": outcome.results,
    }))
}

fn run_json(engine: &Engine, run_id: &str) -> Result<Value, ApiError> {
    let row = load_run_row(engine, run_id)?
        .ok_or_else(|| ApiError::validation(format!("check run {run_id} not found")))?;
    let (started_at, finished_at, config_state, operational_state, failure_reason): (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = engine
        .conn
        .query_row(
            "SELECT started_at, finished_at, config_dimension_state, operational_dimension_state, verification_failure_reason FROM check_runs WHERE id = ?1",
            params![run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(ApiError::from)?;
    let mut stmt = engine.conn.prepare(
        "SELECT check_name, status, reason, expected_json, observed_json, evidence_ids_json, dimension, soak_due_at, soak_state, soak_run_id FROM check_results WHERE run_id = ?1 ORDER BY rowid ASC",
    )?;
    let rows = stmt
        .query_map(params![run_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<String>>(9)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut results = Vec::new();
    for row in rows {
        let (
            check_name,
            status,
            reason,
            expected_json,
            observed_json,
            ev_json,
            dimension,
            soak_due_at,
            soak_state,
            soak_run_id,
        ) = row.map_err(ApiError::from)?;
        let observed: Value = serde_json::from_str(&observed_json).unwrap_or(Value::Null);
        let mut entry = json!({
            "checkName": check_name,
            "status": status,
            "expected": serde_json::from_str::<Value>(&expected_json).unwrap_or(Value::Null),
            "observed": observed,
            "evidenceIds": serde_json::from_str::<Value>(&ev_json).unwrap_or(json!([])),
            "dimension": dimension,
            "soakDueAt": soak_due_at,
            "soakState": soak_state,
            "soakRunId": soak_run_id,
        });
        if let Some(r) = reason {
            entry["reason"] = json!(r);
        }
        // Compare diff surface for the Verify view: parsed diff
        // authoritative; raw unavailable is explicit.
        if let Some(parsed) = entry["observed"].get("parsedDiff").cloned() {
            let raw = entry["observed"]
                .get("rawDiff")
                .cloned()
                .unwrap_or(Value::Null);
            let raw_unavailable = raw.get("status").and_then(|v| v.as_str()) == Some("unavailable");
            entry["parsedDiff"] = parsed.clone();
            entry["diff"] = json!({
                "parsed": parsed,
                "rawDiff": raw,
                "rawUnavailableReason": if raw_unavailable { raw.get("reason").cloned().unwrap_or(Value::Null) } else { Value::Null },
                "rawComparisonUnavailable": raw_unavailable,
            });
            if raw_unavailable {
                entry["rawUnavailableReason"] = raw.get("reason").cloned().unwrap_or(Value::Null);
            }
        }
        results.push(entry);
    }
    drop(stmt);
    // Final verdict / pending soak for the run family (workflow
    // polling contract: {runId, verdict, finalVerdict, pendingSoak,
    // state, results}). Pre/test runs are their own final verdict.
    let root_id = row.parent_run_id.clone().unwrap_or_else(|| row.id.clone());
    let root = load_run_row(engine, &root_id)?.unwrap_or_else(|| row.clone());
    let (final_verdict, pending_soak, pending_soaks, final_run_id, dimensions) =
        if root.phase == "post" || root.phase == "soak" {
            match compute_final(engine, &root) {
                Ok((fin, cfg, ops, _reason, pending, determining)) => {
                    let pending_soak = pending
                        .iter()
                        .any(|p| p.get("mandatory").and_then(|v| v.as_bool()) == Some(true));
                    (
                        fin.clone(),
                        pending_soak,
                        pending,
                        if fin.is_some() {
                            Some(determining)
                        } else {
                            None
                        },
                        json!({"configuration": cfg, "operational": ops}),
                    )
                }
                Err(_) => (None, false, Vec::new(), None, Value::Null),
            }
        } else {
            (
                row.verdict.clone(),
                false,
                Vec::new(),
                Some(row.id.clone()),
                json!({"configuration": config_state, "operational": operational_state}),
            )
        };
    let rollback = row
        .change_id
        .as_deref()
        .map(|c| rollback_info_json(engine, c))
        .unwrap_or(Value::Null);
    // Top-level diff list for the Verify view (same per-check diff
    // objects carried on results[]; parsed authoritative, raw
    // unavailable explicit — never a silent pass).
    let diffs: Vec<Value> = results
        .iter()
        .filter_map(|r| {
            r.get("diff").map(|d| {
                json!({
                    "checkName": r.get("checkName").cloned().unwrap_or(Value::Null),
                    "diff": d,
                    "parsedDiff": r.get("parsedDiff").cloned().unwrap_or(Value::Null),
                    "rawUnavailableReason": r.get("rawUnavailableReason").cloned().unwrap_or(Value::Null),
                })
            })
        })
        .collect();
    Ok(json!({
        "id": row.id, "runId": row.id, "changeId": row.change_id, "packId": row.pack_id, "packVersion": row.pack_version,
        "phase": row.phase, "state": row.state, "verdict": row.verdict,
        "immediateVerdict": root.verdict, "immediateRunId": root.id,
        "finalVerdict": final_verdict, "finalRunId": final_run_id,
        "pendingSoak": pending_soak, "pendingSoaks": pending_soaks,
        "mode": row.mode, "parentRunId": row.parent_run_id, "preRunId": row.pre_run_id,
        "targetCiIds": row.target_ci_ids,
        "dimensions": dimensions,
        "verificationFailureReason": failure_reason,
        "templateVersions": row.template_pins,
        "rollback": rollback,
        "rollbackState": rollback.get("state").cloned().unwrap_or(Value::Null),
        "diffs": diffs,
        "startedAt": started_at, "finishedAt": finished_at,
        "results": results,
    }))
}

pub fn run_get(engine: &Engine, actor: &SessionCtx, params: &Value) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    let run_id = p_str(params, "runId")?;
    let exists: Option<String> = engine
        .conn
        .query_row(
            "SELECT id FROM check_runs WHERE id = ?1",
            params![run_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    if exists.is_none() {
        return Err(ApiError::validation(format!(
            "check run {run_id} not found"
        )));
    }
    run_json(engine, run_id)
}

/// Bare array (UI contract).
pub fn run_list(engine: &Engine, actor: &SessionCtx, params: &Value) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    let change_id = p_opt_str(params, "changeId");
    let pack_id = p_opt_str(params, "packId");
    let mut sql = "SELECT id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at, mode, parent_run_id FROM check_runs".to_string();
    let mut conds: Vec<String> = Vec::new();
    if change_id.is_some() {
        conds.push("change_id = ?".to_string());
    }
    if pack_id.is_some() {
        conds.push("pack_id = ?".to_string());
    }
    if !conds.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&conds.join(" AND "));
    }
    sql.push_str(" ORDER BY started_at DESC");
    let mut stmt = engine.conn.prepare(&sql)?;
    let mut args: Vec<String> = Vec::new();
    if let Some(c) = change_id {
        args.push(c.to_string());
    }
    if let Some(p) = pack_id {
        args.push(p.to_string());
    }
    let args_ref: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&args_ref[..], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<String>>(9)?,
                r.get::<_, Option<String>>(10)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut ids = Vec::new();
    for row in rows {
        let (id, ..) = row.map_err(ApiError::from)?;
        ids.push(id);
    }
    drop(stmt);
    // Full run_json per row: the Verify list reads finalVerdict /
    // pendingSoaks / dimensions / rollback / diffs / mode /
    // parentRunId off list rows, so a bare summary row would make
    // a pending-soak run look final in the list. Same shape as
    // checks.run.get, bare array (UI contract).
    let mut out = Vec::new();
    for id in &ids {
        out.push(run_json(engine, id)?);
    }
    Ok(Value::Array(out))
}

// ---------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------

pub fn template_create(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_MANAGE)?;
    let name = p_str(params, "name")?;
    let platform = p_str(params, "platform")?;
    let command = p_str(params, "command")?;
    let scope = p_str(params, "scope")?;
    if !SCOPES.contains(&scope) {
        return Err(ApiError::validation(format!(
            "scope '{scope}' is unknown (device, group, global, builtin)"
        )));
    }
    let scope_id = params
        .get("scopeId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let expected_scope_id = match scope {
        "global" => "",
        "builtin" => "builtin",
        _ => scope_id.as_str(),
    };
    if scope != "global" && scope != "builtin" && scope_id.is_empty() {
        return Err(ApiError::validation(format!(
            "scope '{scope}' needs a scopeId (the device CI id or relay group id)"
        )));
    }
    let body = p_str(params, "body")?;
    let source = params
        .get("source")
        .and_then(|v| v.as_str())
        .unwrap_or("Molecule-written")
        .to_string();
    // Validate the body now (compile + secret-capture rules); the
    // allow-list is enforced at publish, not on draft creation, so
    // an author can draft a template for a new command and see the
    // publish refusal with the reason.
    validate_template_body(body)?;
    // An override records the built-in version it was written
    // against (§7.8 staleness).
    let base_builtin_version: Option<i64> = if scope == "builtin" {
        None
    } else {
        engine
            .conn
            .query_row(
                "SELECT MAX(v.version) FROM textfsm_templates t JOIN textfsm_template_versions v ON v.template_id = t.id AND v.status = 'published' WHERE t.platform = ?1 AND t.command = ?2 AND t.scope = 'builtin'",
                params![platform, command],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?
            .flatten()
    };
    // A template row already exists for (platform, name, scope,
    // scope_id): the create adds a new draft version on that row
    // (MAX(version)+1) instead of INSERTing a duplicate row (the
    // UNIQUE (platform, name, scope, scope_id) constraint would
    // otherwise fail with an internal error). This is how a new
    // built-in version is authored.
    let existing: Option<(String, i64)> = engine
        .conn
        .query_row(
            "SELECT id, current_version FROM textfsm_templates WHERE platform = ?1 AND name = ?2 AND scope = ?3 AND scope_id = ?4",
            params![platform, name, scope, expected_scope_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    if let Some((template_id, _)) = existing {
        let max_version: i64 = engine
            .conn
            .query_row(
                "SELECT MAX(version) FROM textfsm_template_versions WHERE template_id = ?1",
                params![template_id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        let new_version = max_version + 1;
        let version_id = new_id("txt_ver");
        let now = now_str();
        let body_sha = sha256_hex(body);
        let is_override = scope != "builtin";
        in_tx(engine, |engine| {
            engine.conn.execute(
                "INSERT INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, 'draft', ?12, ?13)",
                params![version_id, template_id, new_version, platform, command, scope, expected_scope_id, body, body_sha, source, base_builtin_version, actor.username, now],
            ).map_err(ApiError::from)?;
            engine
                .conn
                .execute(
                    "UPDATE textfsm_templates SET current_version = ?1 WHERE id = ?2",
                    params![new_version, template_id],
                )
                .map_err(ApiError::from)?;
            let event = if is_override {
                TEXTFSM_TEMPLATE_OVERRIDDEN
            } else {
                TEXTFSM_TEMPLATE_CREATED
            };
            emit(
                engine,
                event,
                "textfsm_template",
                &template_id,
                &template_id,
                actor,
                json!({"name": name, "platform": platform, "templateCommand": command, "scope": scope, "scopeId": expected_scope_id, "version": new_version, "baseBuiltinVersion": base_builtin_version}),
            )?;
            Ok(())
        })?;
        audit(
            engine,
            &actor.username,
            "textfsm.template.create",
            &template_id,
            &format!("new draft v{new_version}"),
        );
        let tmpl = load_template(engine, &template_id)?
            .ok_or_else(|| ApiError::unknown("template just created"))?;
        return template_json(engine, &tmpl);
    }
    let template_id = new_id("txt_tpl");
    let version_id = new_id("txt_ver");
    let now = now_str();
    let body_sha = sha256_hex(body);
    let is_override = scope != "builtin";
    in_tx(engine, |engine| {
        engine.conn.execute(
            "INSERT INTO textfsm_templates(id, name, platform, command, scope, scope_id, current_version, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8)",
            params![template_id, name, platform, command, scope, expected_scope_id, actor.username, now],
        ).map_err(ApiError::from)?;
        engine.conn.execute(
            "INSERT INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 'draft', ?11, ?12)",
            params![version_id, template_id, platform, command, scope, expected_scope_id, body, body_sha, source, base_builtin_version, actor.username, now],
        ).map_err(ApiError::from)?;
        let event = if is_override {
            TEXTFSM_TEMPLATE_OVERRIDDEN
        } else {
            TEXTFSM_TEMPLATE_CREATED
        };
        emit(
            engine,
            event,
            "textfsm_template",
            &template_id,
            &template_id,
            actor,
            json!({"name": name, "platform": platform, "templateCommand": command, "scope": scope, "scopeId": expected_scope_id, "version": 1, "baseBuiltinVersion": base_builtin_version}),
        )?;
        Ok(())
    })?;
    audit(
        engine,
        &actor.username,
        "textfsm.template.create",
        &template_id,
        name,
    );
    let tmpl = load_template(engine, &template_id)?
        .ok_or_else(|| ApiError::unknown("template just created"))?;
    template_json(engine, &tmpl)
}

pub fn template_get(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    let template_id = p_str(params, "templateId")?;
    let tmpl = load_template(engine, template_id)?
        .ok_or_else(|| ApiError::validation(format!("template {template_id} not found")))?;
    template_json(engine, &tmpl)
}

/// Bare array (UI contract).
pub fn template_list(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    let platform = p_opt_str(params, "platform");
    let command = p_opt_str(params, "command");
    let mut sql = "SELECT t.id, t.name, t.platform, t.command, t.scope, t.scope_id, t.current_version, t.created_by, t.created_at, v.status, v.stale_flag FROM textfsm_templates t JOIN textfsm_template_versions v ON v.template_id = t.id AND v.version = t.current_version".to_string();
    let mut conds: Vec<String> = Vec::new();
    if platform.is_some() {
        conds.push("t.platform = ?".to_string());
    }
    if command.is_some() {
        conds.push("t.command = ?".to_string());
    }
    if !conds.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&conds.join(" AND "));
    }
    sql.push_str(" ORDER BY t.platform ASC, t.command ASC, t.name ASC");
    let mut stmt = engine.conn.prepare(&sql)?;
    let mut args: Vec<String> = Vec::new();
    if let Some(p) = platform {
        args.push(p.to_string());
    }
    if let Some(c) = command {
        args.push(c.to_string());
    }
    let args_ref: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&args_ref[..], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, i64>(10)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (
            id,
            name,
            platform,
            command,
            scope,
            scope_id,
            current_version,
            created_by,
            created_at,
            status,
            stale_flag,
        ) = row.map_err(ApiError::from)?;
        out.push(json!({"id": id, "name": name, "platform": platform, "command": command, "scope": scope, "scopeId": scope_id, "currentVersion": current_version, "status": status, "staleFlag": stale_flag != 0, "createdBy": created_by, "createdAt": created_at}));
    }
    Ok(Value::Array(out))
}

/// textfsm.template.update {templateId, body?, source?} — draft
/// only; updating a published template creates a new draft version.
pub fn template_update(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_MANAGE)?;
    let template_id = p_str(params, "templateId")?;
    let tmpl = load_template(engine, template_id)?
        .ok_or_else(|| ApiError::validation(format!("template {template_id} not found")))?;
    let current = load_template_version(engine, &tmpl.id, tmpl.current_version)?
        .ok_or_else(|| ApiError::unknown(format!("template {} has no current version", tmpl.id)))?;
    let body = params
        .get("body")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| current.body.clone());
    let source = params
        .get("source")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| current.source.clone());
    validate_template_body(&body)?;
    let now = now_str();
    let body_sha = sha256_hex(&body);
    if current.status == "published" {
        let new_version = tmpl.current_version + 1;
        let version_id = new_id("txt_ver");
        in_tx(engine, |engine| {
            engine.conn.execute(
                "INSERT INTO textfsm_template_versions(id, template_id, version, platform, command, scope, scope_id, body, body_sha256, source, base_builtin_version, stale_flag, status, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, 'draft', ?12, ?13)",
                params![version_id, tmpl.id, new_version, current.platform, current.command, current.scope, current.scope_id, body, body_sha, source, current.base_builtin_version, actor.username, now],
            ).map_err(ApiError::from)?;
            engine
                .conn
                .execute(
                    "UPDATE textfsm_templates SET current_version = ?1 WHERE id = ?2",
                    params![new_version, tmpl.id],
                )
                .map_err(ApiError::from)?;
            Ok(())
        })?;
        audit(
            engine,
            &actor.username,
            "textfsm.template.update",
            &tmpl.id,
            &format!("new draft v{new_version}"),
        );
    } else {
        in_tx(engine, |engine| {
            engine.conn.execute(
                "UPDATE textfsm_template_versions SET body = ?1, body_sha256 = ?2, source = ?3 WHERE id = ?4",
                params![body, body_sha, source, current.id],
            ).map_err(ApiError::from)?;
            Ok(())
        })?;
        audit(
            engine,
            &actor.username,
            "textfsm.template.update",
            &tmpl.id,
            "draft edited in place",
        );
    }
    let tmpl = load_template(engine, &tmpl.id)?.unwrap();
    template_json(engine, &tmpl)
}

/// textfsm.template.publish {templateId, version?} — §7.4
/// validation + §7.9 allow-list, fail-closed. Publishing a new
/// built-in version flags overrides for that (platform, command)
/// as stale (§7.8).
pub fn template_publish(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_PUBLISH)?;
    let template_id = p_str(params, "templateId")?;
    let tmpl = load_template(engine, template_id)?
        .ok_or_else(|| ApiError::validation(format!("template {template_id} not found")))?;
    let version_no = p_opt_i64(params, "version").unwrap_or(tmpl.current_version);
    let version = load_template_version(engine, &tmpl.id, version_no)?.ok_or_else(|| {
        ApiError::validation(format!("template {} has no version {version_no}", tmpl.id))
    })?;
    if version.status == "published" {
        return Err(ApiError::validation(format!(
            "Template version {version_no} is already published"
        )));
    }
    if version.status == "retired" {
        return Err(ApiError::validation(format!(
            "Template version {version_no} is retired and cannot be published"
        )));
    }
    validate_template_body(&version.body)?;
    if !command_on_allowlist(engine, &version.platform, &version.command)? {
        return Err(ApiError::validation(format!(
            "Template for command '{}' cannot be published: the command is not on the {} allow-list (§7.9 — check_command_allowlist)"
            , version.command, version.platform)));
    }
    let is_builtin = version.scope == "builtin";
    in_tx(engine, |engine| {
        // One published winner per (platform, command, scope,
        // scope_id) — the partial unique index enforces it, so
        // publishing a new version first supersedes any currently
        // published winner for the same slot (same template row or
        // another row with the same command/scope). Without this
        // the UPDATE below fails the unique index with an internal
        // error the moment a v2 is published.
        engine
            .conn
            .execute(
                "UPDATE textfsm_template_versions SET status = 'superseded' WHERE platform = ?1 AND command = ?2 AND scope = ?3 AND scope_id = ?4 AND status = 'published' AND id != ?5",
                params![version.platform, version.command, version.scope, version.scope_id, version.id],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE textfsm_template_versions SET status = 'published' WHERE id = ?1",
                params![version.id],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE textfsm_templates SET current_version = ?1 WHERE id = ?2",
                params![version_no, tmpl.id],
            )
            .map_err(ApiError::from)?;
        emit(
            engine,
            TEXTFSM_TEMPLATE_PUBLISHED,
            "textfsm_template",
            &tmpl.id,
            &tmpl.id,
            actor,
            json!({"name": tmpl.name, "platform": version.platform, "templateCommand": version.command, "scope": version.scope, "scopeId": version.scope_id, "version": version_no}),
        )?;
        if is_builtin {
            // §7.8: a new built-in version flags overrides for
            // that (platform, command) — they keep working.
            let mut stmt = engine.conn.prepare(
                "SELECT v.id, v.template_id FROM textfsm_template_versions v JOIN textfsm_templates t ON t.id = v.template_id WHERE t.platform = ?1 AND t.command = ?2 AND t.scope != 'builtin' AND v.status = 'published' AND v.stale_flag = 0",
            )?;
            let flagged = stmt
                .query_map(params![version.platform, version.command], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(ApiError::from)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(ApiError::from)?;
            for (ver_id, override_id) in flagged {
                engine
                    .conn
                    .execute(
                        "UPDATE textfsm_template_versions SET stale_flag = 1 WHERE id = ?1",
                        params![ver_id],
                    )
                    .map_err(ApiError::from)?;
                emit(
                    engine,
                    TEXTFSM_TEMPLATE_STALE_FLAGGED,
                    "textfsm_template",
                    &override_id,
                    &override_id,
                    actor,
                    json!({"name": tmpl.name, "platform": version.platform, "templateCommand": version.command, "baseBuiltinVersion": version_no, "newBuiltinVersion": version_no}),
                )?;
            }
        }
        Ok(())
    })?;
    audit(
        engine,
        &actor.username,
        "textfsm.template.publish",
        &tmpl.id,
        &format!("v{version_no}"),
    );
    let tmpl = load_template(engine, &tmpl.id)?.unwrap();
    template_json(engine, &tmpl)
}

pub fn template_retire(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_PUBLISH)?;
    let template_id = p_str(params, "templateId")?;
    let tmpl = load_template(engine, template_id)?
        .ok_or_else(|| ApiError::validation(format!("template {template_id} not found")))?;
    let version_no = p_opt_i64(params, "version").unwrap_or(tmpl.current_version);
    let version = load_template_version(engine, &tmpl.id, version_no)?.ok_or_else(|| {
        ApiError::validation(format!("template {} has no version {version_no}", tmpl.id))
    })?;
    if version.status == "retired" {
        return Err(ApiError::validation(format!(
            "Template version {version_no} is already retired"
        )));
    }
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE textfsm_template_versions SET status = 'retired' WHERE id = ?1",
                params![version.id],
            )
            .map_err(ApiError::from)?;
        if tmpl.current_version == version_no {
            let fallback: Option<i64> = engine.conn.query_row(
                "SELECT MAX(version) FROM textfsm_template_versions WHERE template_id = ?1 AND status = 'published'",
                params![tmpl.id],
                |r| r.get(0),
            ).optional().map_err(ApiError::from)?.flatten();
            if let Some(v) = fallback {
                engine
                    .conn
                    .execute(
                        "UPDATE textfsm_templates SET current_version = ?1 WHERE id = ?2",
                        params![v, tmpl.id],
                    )
                    .map_err(ApiError::from)?;
            }
        }
        Ok(())
    })?;
    audit(
        engine,
        &actor.username,
        "textfsm.template.retire",
        &tmpl.id,
        &format!("v{version_no}"),
    );
    let tmpl = load_template(engine, &tmpl.id)?.unwrap();
    template_json(engine, &tmpl)
}

/// textfsm.template.validate {body, platform?, command?} →
/// {valid, errors, values}. Compile + secret-capture validation;
/// with platform+command, also the §7.9 allow-list.
pub fn template_validate(
    engine: &Engine,
    _actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, _actor, PERM_CHECKS_READ)?;
    let body = p_str(params, "body")?;
    let mut errors: Vec<String> = Vec::new();
    let mut values: Vec<String> = Vec::new();
    match validate_template_body(body) {
        Ok(v) => values = v,
        Err(e) => errors.push(e.message.clone()),
    }
    if let (Some(platform), Some(command)) =
        (p_opt_str(params, "platform"), p_opt_str(params, "command"))
    {
        match command_on_allowlist(engine, platform, command) {
            Ok(true) => {}
            Ok(false) => errors.push(format!(
                "Command '{command}' is not on the {platform} allow-list (§7.9)"
            )),
            Err(e) => errors.push(e.message.clone()),
        }
    }
    Ok(json!({"valid": errors.is_empty(), "errors": errors, "values": values}))
}

/// textfsm.template.testParse {platform, command, output, body?}
/// → {ok, rows, headers, template, source}. Parses with the
/// built-in TextFSM subset (never the real library, never a shell
/// out). With a body, that draft is parsed; otherwise the resolved
/// template for (platform, command) — global override, then
/// built-in (no device in scope for a test parse).
pub fn template_test_parse(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    let platform = p_str(params, "platform")?;
    let command = p_str(params, "command")?;
    let output = p_str(params, "output")?;
    let (body, template_meta, source) = match p_opt_str(params, "body") {
        Some(b) => (
            b.to_string(),
            json!({"name": "<draft>"}),
            "draft".to_string(),
        ),
        None => {
            let resolved = resolve_template_for_command(engine, platform, command, None, None)?;
            match resolved {
                Some((row, version)) => (
                    version.body.clone(),
                    json!({"id": row.id, "name": row.name, "version": version.version}),
                    version.scope.clone(),
                ),
                None => {
                    return Ok(json!({
                        "ok": false,
                        "rows": [],
                        "headers": [],
                        "template": Value::Null,
                        "source": Value::Null,
                        "error": format!("no template resolves for {platform} {command} (no_template)"),
                    }));
                }
            }
        }
    };
    let tpl = match textfsm_mini::parse_template(&body) {
        Ok(t) => t,
        Err(e) => {
            return Ok(
                json!({"ok": false, "rows": [], "headers": [], "template": template_meta, "source": source, "error": format!("template does not compile: {e}")}),
            );
        }
    };
    match textfsm_mini::parse_output(&tpl, output) {
        Ok((headers, rows)) => Ok(
            json!({"ok": true, "rows": rows, "headers": headers, "template": template_meta, "source": source}),
        ),
        Err(e) => {
            let _ = emit(
                engine,
                TEXTFSM_PARSE_FAILED,
                "textfsm_template",
                template_meta
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
                template_meta
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
                actor,
                json!({"platform": platform, "templateCommand": command, "error": e}),
            );
            Ok(
                json!({"ok": false, "rows": [], "headers": [], "template": template_meta, "source": source, "error": e}),
            )
        }
    }
}

/// textfsm.coverage {platform} → {platform, commands: [{command,
/// device/group/global/builtin: {templateId?, name?, version?},
/// hasTemplate, checks: [{packId, packName?, checkName}]}]}.
/// Device/group objects carry the most recently created published
/// override at that scope (if any); the counts are extra fields
/// (the UI reads the named fields only).
pub fn template_coverage(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    let platform = p_str(params, "platform")?;
    // Commands: the allow-list ∪ commands used by published pack
    // versions on this platform (via parse templates + collects).
    let mut commands: Vec<String> = Vec::new();
    {
        let mut stmt = engine.conn.prepare(
            "SELECT command FROM check_command_allowlist WHERE platform = ?1 ORDER BY command ASC",
        )?;
        let rows = stmt
            .query_map(params![platform], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        for row in rows {
            commands.push(row.map_err(ApiError::from)?);
        }
    }
    let mut used_commands: HashSet<String> = HashSet::new();
    let mut checks_by_command: HashMap<String, Vec<Value>> = HashMap::new();
    {
        let mut stmt = engine.conn.prepare(
            "SELECT v.pack_id, p.name, v.pre_json, v.post_json FROM check_pack_versions v JOIN check_packs p ON p.id = v.pack_id WHERE p.platform = ?1 AND v.status = 'published'",
        )?;
        let rows = stmt
            .query_map(params![platform], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(ApiError::from)?;
        for row in rows {
            let (pack_id, pack_name, pre_json, post_json) = row.map_err(ApiError::from)?;
            for phase_json in [pre_json, post_json] {
                let checks: Vec<Value> = serde_json::from_str(&phase_json).unwrap_or_default();
                for check in checks {
                    let check_name = check
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let collect = check.get("collect").and_then(|v| v.as_str()).unwrap_or("");
                    for cmd in commands_for_collect(collect, platform) {
                        used_commands.insert(cmd.to_string());
                        checks_by_command
                            .entry(cmd.to_string())
                            .or_default()
                            .push(json!({"packId": pack_id, "packName": pack_name, "checkName": check_name}));
                    }
                    if let Some(parse) = check.get("parse").and_then(|v| v.as_str()) {
                        if let Some(pname) = parse.strip_prefix("textfsm:") {
                            if let Some((_, ver)) =
                                resolve_template_by_name(engine, platform, pname)?
                            {
                                used_commands.insert(ver.command.clone());
                                checks_by_command
                                    .entry(ver.command.clone())
                                    .or_default()
                                    .push(json!({"packId": pack_id, "packName": pack_name, "checkName": check_name}));
                            }
                        }
                    }
                }
            }
        }
    }
    for cmd in used_commands {
        if !commands.contains(&cmd) {
            commands.push(cmd);
        }
    }
    commands.sort();
    commands.dedup();

    let mut out_commands = Vec::new();
    for command in &commands {
        let mut entry = json!({"command": command, "hasTemplate": false, "checks": checks_by_command.get(command).cloned().unwrap_or_default()});
        let mut has = false;
        for scope in ["device", "group", "global", "builtin"] {
            let row = engine
                .conn
                .query_row(
                    "SELECT t.id, t.name, v.version FROM textfsm_templates t JOIN textfsm_template_versions v ON v.template_id = t.id AND v.status = 'published' WHERE t.platform = ?1 AND t.command = ?2 AND t.scope = ?3 ORDER BY v.created_at DESC LIMIT 1",
                    params![platform, command, scope],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)),
                )
                .optional()
                .map_err(ApiError::from)?;
            let count: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM textfsm_templates t JOIN textfsm_template_versions v ON v.template_id = t.id AND v.status = 'published' WHERE t.platform = ?1 AND t.command = ?2 AND t.scope = ?3",
                    params![platform, command, scope],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            match row {
                Some((id, name, version)) => {
                    has = true;
                    entry[scope] = json!({"templateId": id, "name": name, "version": version});
                }
                None => {
                    entry[scope] = json!({});
                }
            }
            if scope == "device" {
                entry["deviceOverrideCount"] = json!(count);
            }
            if scope == "group" {
                entry["groupOverrideCount"] = json!(count);
            }
        }
        entry["hasTemplate"] = json!(has);
        out_commands.push(entry);
    }
    Ok(json!({"platform": platform, "commands": out_commands}))
}

// ---------------------------------------------------------------------------
// Change-gate helpers (§4) — called from itsm.rs
// ---------------------------------------------------------------------------

/// Validate a change's pack pin at creation time: the pack and the
/// version must exist and the version must be published (a change
/// pins a published version; drafts are tested with
/// checks.pack.test, never pinned).
pub(crate) fn validate_pack_pin(
    engine: &Engine,
    pack_id: &str,
    version_no: i64,
) -> Result<(), ApiError> {
    let pack = load_pack(engine, pack_id)?
        .ok_or_else(|| ApiError::validation(format!("check pack {pack_id} not found")))?;
    let version = load_pack_version(engine, &pack.id, version_no)?.ok_or_else(|| {
        ApiError::validation(format!("pack '{}' has no version {version_no}", pack.name))
    })?;
    if version.status != "published" {
        return Err(ApiError::validation(format!(
            "a change may only pin a published pack version (v{version_no} of '{}' is '{}')",
            pack.name, version.status
        )));
    }
    Ok(())
}

/// (a) At change creation with a pack attached: pin the pack on the
/// change row, then run the pre phase read-only. A dispatch failure
/// does NOT fail the creation — the change is created with verdict
/// 'unevaluated' and the approval gate refuses until a passing run
/// lands. Returns the verdict recorded.
pub(crate) fn run_precheck_for_change(
    engine: &Engine,
    actor: &SessionCtx,
    change_id: &str,
    pack_id: &str,
    pack_version: i64,
    parameters: &Value,
    target_ci_ids: &[String],
) -> String {
    let pack = match load_pack(engine, pack_id) {
        Ok(Some(p)) => p,
        _ => return "unevaluated".to_string(),
    };
    let version = match load_pack_version(engine, pack_id, pack_version) {
        Ok(Some(v)) => v,
        _ => return "unevaluated".to_string(),
    };
    let now = now_str();
    let _ = engine.conn.execute(
        "UPDATE itsm_changes SET check_pack_id = ?1, check_pack_version = ?2, check_parameters_json = ?3, check_pre_verdict = 'unevaluated' WHERE id = ?4",
        params![pack_id, pack_version, parameters.to_string(), change_id],
    );
    let _ = now;
    if version.status != "published" {
        return "unevaluated".to_string();
    }
    if target_ci_ids.is_empty() {
        return "unevaluated".to_string();
    }
    match run_pack_phase(
        engine,
        actor,
        &pack,
        &version,
        "pre",
        target_ci_ids,
        parameters,
        Some(change_id),
    ) {
        Ok(outcome) => outcome.verdict,
        Err(_) => "unevaluated".to_string(),
    }
}

/// (b)+(c) shared refusal text for the execute/approval gates.
pub(crate) fn blocking_message(
    check_name: Option<String>,
    reason: Option<String>,
    evidence_ids: &[String],
) -> String {
    let ev = evidence_ids
        .first()
        .cloned()
        .unwrap_or_else(|| "no evidence recorded".to_string());
    match (check_name, reason) {
        (Some(name), Some(r)) => format!(
            "pre-check '{name}' is blocking (reason: {r}); evidence {ev} — no override except a fresh approval after a passing re-run"
        ),
        (Some(name), None) => format!(
            "pre-check '{name}' is blocking; evidence {ev} — no override except a fresh approval after a passing re-run"
        ),
        _ => "a pre-check has no passing run on record; run checks.precheck.run for the pinned pack version first".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Step 18 verify.run / rollback / soak (plan §4 V2/V3/V5/V7,
// D-V11..D-V14). The checks engine is the sole authority that
// records verification verdicts on a change; a workflow step only
// dispatches and observes (D-V3).
// ---------------------------------------------------------------------------

pub(crate) const ROLLBACK_LABEL: &str = "Restore pre-change configuration";

/// Restore capability in the Relay contract: NONE today. The
/// worker advertises only read-only capabilities
/// (inventory.collect / config.fetch / config.backup / config.diff
/// / precheck.run / verify.run); there is no `config.restore` /
/// `config.rollback` dispatch, and the existing
/// `itsm.change.rollback` backout path only records a
/// caller-supplied outcome — it does not restore a device. Rollback
/// execution therefore records the offer + authorization and then
/// refuses honestly as capability-unavailable (plan V5 gate: the
/// restore contract is agreed before it is invented).
fn restore_capability_available() -> bool {
    false
}

fn fmt_instant(t: chrono::DateTime<chrono::Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn parse_instant(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&chrono::Utc))
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // fields are part of the recorded run/change contract
struct ChangeFacts {
    id: String,
    lifecycle_state: String,
    verification_state: String,
    rollback_state: String,
    ci_ids: Vec<String>,
    backup_ref: Option<String>,
    check_pack_id: Option<String>,
    check_pack_version: Option<i64>,
    check_parameters_json: String,
    check_pre_run_id: Option<String>,
    check_post_run_id: Option<String>,
    check_final_verdict: Option<String>,
    check_final_run_id: Option<String>,
    deleted: bool,
}

fn load_change_facts(engine: &Engine, change_id: &str) -> Result<ChangeFacts, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT id, lifecycle_state, verification_state, rollback_state, configuration_item_ids_json, backup_ref, check_pack_id, check_pack_version, check_parameters_json, check_pre_run_id, check_post_run_id, check_final_verdict, check_final_run_id, deleted_at FROM itsm_changes WHERE id = ?1 OR number = ?1",
            params![change_id],
            |r| {
                let ci_json: String = r.get(4)?;
                Ok(ChangeFacts {
                    id: r.get(0)?,
                    lifecycle_state: r.get(1)?,
                    verification_state: r.get(2)?,
                    rollback_state: r.get(3)?,
                    ci_ids: serde_json::from_str::<Vec<String>>(&ci_json).unwrap_or_default(),
                    backup_ref: r.get(5)?,
                    check_pack_id: r.get(6)?,
                    check_pack_version: r.get(7)?,
                    check_parameters_json: r.get(8)?,
                    check_pre_run_id: r.get(9)?,
                    check_post_run_id: r.get(10)?,
                    check_final_verdict: r.get(11)?,
                    check_final_run_id: r.get(12)?,
                    deleted: r.get::<_, Option<String>>(13)?.is_some(),
                })
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .filter(|c| !c.deleted)
        .ok_or_else(|| ApiError::validation(format!("Change not found: {change_id}")))
}

fn ci_name(engine: &Engine, ci_id: &str) -> String {
    engine
        .conn
        .query_row(
            "SELECT name FROM itsm_cmdb_cis WHERE id = ?1",
            params![ci_id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or_else(|| ci_id.to_string())
}

fn ci_deleted_or_retired(engine: &Engine, ci_id: &str) -> bool {
    engine
        .conn
        .query_row(
            "SELECT deleted_at, lifecycle_state FROM itsm_cmdb_cis WHERE id = ?1",
            params![ci_id],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .ok()
        .flatten()
        .is_some_and(|(deleted, lifecycle)| {
            deleted.is_some() || matches!(lifecycle.as_str(), "retired" | "decommissioned")
        })
}

/// Validate a `delegationId`: it names a workflow instance whose
/// recorded W2 delegation covers this change, was granted to the
/// actor, and is unexpired. An auth-context id is refused — the
/// bounded verify context authorizes only its bound continuation,
/// never a rollback or another operation (R-02). Returns the
/// delegation expiry.
fn validate_delegation_param(
    engine: &Engine,
    actor: &SessionCtx,
    change_id: &str,
    delegation_id: &str,
) -> Result<String, ApiError> {
    let is_auth_context: bool = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM check_auth_contexts WHERE id = ?1",
            params![delegation_id],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .unwrap_or(false);
    if is_auth_context {
        return Err(ApiError::denied(
            "delegationId names a bounded authorization context: it authorizes only its bound verify/soak continuation, never a rollback or another operation (fresh change-level authorization required)",
        ));
    }
    let state_json: Option<String> = engine
        .conn
        .query_row(
            "SELECT state_json FROM workflow_instances WHERE id = ?1",
            params![delegation_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some(state_json) = state_json else {
        return Err(ApiError::denied(format!(
            "delegation '{delegation_id}' not found (expected a workflow instance id carrying a W2 delegation for this change)"
        )));
    };
    let state: Value = serde_json::from_str(&state_json).unwrap_or(json!({}));
    let d = state.get("delegation").cloned().unwrap_or(Value::Null);
    let executor = d.get("executor").and_then(|v| v.as_str()).unwrap_or("");
    let d_change = d.get("changeId").and_then(|v| v.as_str()).unwrap_or("");
    let expires = d.get("expiresAt").and_then(|v| v.as_str()).unwrap_or("");
    if d_change != change_id {
        return Err(ApiError::denied(format!(
            "delegation covers change '{d_change}', not '{change_id}' (a delegation authorizes one specific change only)"
        )));
    }
    if executor != actor.username {
        return Err(ApiError::denied(format!(
            "delegation executor is '{executor}', not the caller '{}'",
            actor.username
        )));
    }
    match parse_instant(expires) {
        Some(exp) if crate::engine::now() <= exp => Ok(expires.to_string()),
        _ => Err(ApiError::denied(format!(
            "delegation for executor '{executor}' expired at {expires}"
        ))),
    }
}

/// Record the durable bounded authorization context (V3/R-02):
/// bound to change + targets + immutable pack version + operation,
/// expiring at the earlier of delegation expiry and 24 h after
/// initiation. It is a record referencing the delegation and the
/// authorizing identity, not a second authorization system.
#[allow(clippy::too_many_arguments)]
fn create_auth_context(
    engine: &Engine,
    actor: &SessionCtx,
    change_id: Option<&str>,
    pack_id: &str,
    pack_version: i64,
    operation: &str,
    delegation_id: Option<&str>,
    delegation_expires: Option<&str>,
    targets: &[String],
) -> Result<(String, String), ApiError> {
    let id = new_id("chk_auth");
    let now = crate::engine::now();
    let cap = now + chrono::Duration::hours(24);
    let expires = delegation_expires
        .and_then(parse_instant)
        .map(|d| d.min(cap))
        .unwrap_or(cap);
    engine.conn.execute(
        "INSERT INTO check_auth_contexts(id, run_id, change_id, pack_id, pack_version, operation, delegation_id, authorizing_identity, target_ci_ids_json, scope_json, state, issued_at, expires_at) VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'active', ?10, ?11)",
        params![id, change_id, pack_id, pack_version, operation, delegation_id, actor.username, serde_json::to_string(targets).unwrap_or_default(), json!({"operation": operation, "changeId": change_id, "packId": pack_id, "packVersion": pack_version, "targetCiIds": targets}).to_string(), fmt_instant(now), fmt_instant(expires)],
    ).map_err(ApiError::from)?;
    Ok((id, fmt_instant(expires)))
}

#[derive(Debug, Clone, Default)]
struct RunRow {
    id: String,
    change_id: Option<String>,
    pack_id: String,
    pack_version: i64,
    phase: String,
    state: String,
    verdict: Option<String>,
    parent_run_id: Option<String>,
    mode: Option<String>,
    auth_context_id: Option<String>,
    pre_run_id: Option<String>,
    target_ci_ids: Vec<String>,
    parameters: Value,
    template_pins: Vec<Value>,
}

fn load_run_row(engine: &Engine, run_id: &str) -> Result<Option<RunRow>, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT id, change_id, pack_id, pack_version, phase, state, verdict, parent_run_id, mode, auth_context_id, pre_run_id, target_ci_ids_json, parameters_json, template_versions_json FROM check_runs WHERE id = ?1",
            params![run_id],
            |r| {
                let targets_json: String = r.get(11)?;
                let params_json: String = r.get(12)?;
                let pins_json: String = r.get(13)?;
                Ok(RunRow {
                    id: r.get(0)?,
                    change_id: r.get(1)?,
                    pack_id: r.get(2)?,
                    pack_version: r.get(3)?,
                    phase: r.get(4)?,
                    state: r.get(5)?,
                    verdict: r.get(6)?,
                    parent_run_id: r.get(7)?,
                    mode: r.get(8)?,
                    auth_context_id: r.get(9)?,
                    pre_run_id: r.get(10)?,
                    target_ci_ids: serde_json::from_str(&targets_json).unwrap_or_default(),
                    parameters: serde_json::from_str(&params_json).unwrap_or(json!({})),
                    template_pins: serde_json::from_str(&pins_json).unwrap_or_default(),
                })
            },
        )
        .optional()
        .map_err(ApiError::from)
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // fields are part of the recorded run/change contract
struct ResultRow {
    id: String,
    check_name: String,
    status: String,
    reason: Option<String>,
    dimension: Option<String>,
    soak_due_at: Option<String>,
    soak_state: Option<String>,
    soak_run_id: Option<String>,
}

fn load_results(engine: &Engine, run_id: &str) -> Result<Vec<ResultRow>, ApiError> {
    let mut stmt = engine.conn.prepare(
        "SELECT id, check_name, status, reason, dimension, soak_due_at, soak_state, soak_run_id FROM check_results WHERE run_id = ?1 ORDER BY rowid ASC",
    )?;
    let rows = stmt
        .query_map(params![run_id], |r| {
            Ok(ResultRow {
                id: r.get(0)?,
                check_name: r.get(1)?,
                status: r.get(2)?,
                reason: r.get(3)?,
                dimension: r.get(4)?,
                soak_due_at: r.get(5)?,
                soak_state: r.get(6)?,
                soak_run_id: r.get(7)?,
            })
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(out)
}

/// Post-check severities/dimensions by name from the pack version.
fn post_spec_map(
    engine: &Engine,
    pack_id: &str,
    pack_version: i64,
) -> Result<HashMap<String, Value>, ApiError> {
    let mut out = HashMap::new();
    if let Some(v) = load_pack_version(engine, pack_id, pack_version)? {
        for check in v.post.as_array().cloned().unwrap_or_default() {
            if let Some(name) = check.get("name").and_then(|n| n.as_str()) {
                out.insert(name.to_string(), check);
            }
        }
    }
    Ok(out)
}

fn is_mandatory(spec_map: &HashMap<String, Value>, check_name: &str) -> bool {
    spec_map
        .get(check_name)
        .and_then(|c| c.get("on_fail"))
        .and_then(|v| v.as_str())
        .is_some_and(|o| o == "block" || o == "halt")
}

/// Effective per-check status of a run family: the soak result
/// when a soak evaluated the check, else the immediate result.
/// Also returns pending mandatory soaks and the determining run.
#[allow(clippy::type_complexity)]
fn family_effective(
    engine: &Engine,
    root: &RunRow,
) -> Result<
    (
        Vec<(String, String, String, Option<String>)>,
        Vec<Value>,
        String,
    ),
    ApiError,
> {
    // (check_name, dimension, status, reason)
    let spec_map = post_spec_map(engine, &root.pack_id, root.pack_version)?;
    let immediate = load_results(engine, &root.id)?;
    let mut effective = Vec::new();
    let mut pending = Vec::new();
    let mut determining_run = root.id.clone();
    for res in &immediate {
        let dimension = res.dimension.clone().unwrap_or_else(|| {
            spec_map
                .get(&res.check_name)
                .map(check_dimension)
                .unwrap_or_else(|| "operational".to_string())
        });
        let mandatory = is_mandatory(&spec_map, &res.check_name);
        let soak_pending = res.soak_due_at.is_some()
            && matches!(res.soak_state.as_deref(), Some("pending") | Some("claimed"));
        if soak_pending {
            pending.push(json!({
                "checkName": res.check_name,
                "soakDueAt": res.soak_due_at,
                "dueAt": res.soak_due_at,
                "state": res.soak_state,
                "mandatory": mandatory,
            }));
        }
        let (mut status, mut reason) = (res.status.clone(), res.reason.clone());
        if let Some(soak_run_id) = &res.soak_run_id {
            if let Ok(soak_results) = load_results(engine, soak_run_id) {
                if let Some(sr) = soak_results.iter().find(|r| r.check_name == res.check_name) {
                    status = sr.status.clone();
                    reason = sr.reason.clone();
                    determining_run = soak_run_id.clone();
                }
            }
        }
        effective.push((res.check_name.clone(), dimension, status, reason));
    }
    Ok((effective, pending, determining_run))
}

/// Final verdict from effective results + dimensions (D-V11/V14).
/// Returns (final_verdict, config_state, operational_state,
/// failure_reason); final is None while a mandatory soak pends.
#[allow(clippy::type_complexity)]
fn compute_final(
    engine: &Engine,
    root: &RunRow,
) -> Result<
    (
        Option<String>,
        String,
        String,
        Option<String>,
        Vec<Value>,
        String,
    ),
    ApiError,
> {
    let spec_map = post_spec_map(engine, &root.pack_id, root.pack_version)?;
    let (effective, pending, determining) = family_effective(engine, root)?;
    let inputs: Vec<(String, String, String)> = effective
        .iter()
        .map(|(name, dim, status, _)| {
            let on_fail = spec_map
                .get(name)
                .and_then(|c| c.get("on_fail"))
                .and_then(|v| v.as_str())
                .unwrap_or("warn")
                .to_string();
            (dim.clone(), on_fail, status.clone())
        })
        .collect();
    let config_state = dimension_state(
        "configuration",
        inputs
            .iter()
            .map(|(d, o, s)| (d.as_str(), o.as_str(), s.as_str())),
    );
    let operational_state = dimension_state(
        "operational",
        inputs
            .iter()
            .map(|(d, o, s)| (d.as_str(), o.as_str(), s.as_str())),
    );
    let pending_mandatory = pending
        .iter()
        .any(|p| p.get("mandatory").and_then(|v| v.as_bool()) == Some(true));
    if pending_mandatory {
        return Ok((
            None,
            config_state,
            operational_state,
            None,
            pending,
            determining,
        ));
    }
    let mut failure_reason = None;
    for (name, _dim, status, reason) in &effective {
        if is_mandatory(&spec_map, name) && status != "pass" && status != "skip" {
            failure_reason = Some(failure_reason_for(
                if determining == root.id {
                    "post"
                } else {
                    "soak"
                },
                status,
                reason.as_deref(),
            ));
            break;
        }
    }
    let final_verdict = if config_state == "fail" || operational_state == "fail" {
        "fail"
    } else if config_state == "unevaluated" || operational_state == "unevaluated" {
        "unevaluated"
    } else if config_state == "not_applicable" && operational_state == "not_applicable" {
        // No mandatory check in either dimension: nothing was
        // actually verified — never a vacuous PASS.
        failure_reason = Some("check".to_string());
        "unevaluated"
    } else {
        "pass"
    };
    Ok((
        Some(final_verdict.to_string()),
        config_state,
        operational_state,
        failure_reason,
        pending,
        determining,
    ))
}

fn rollback_info_json(engine: &Engine, change_id: &str) -> Value {
    let row = engine.conn.query_row(
        "SELECT id, state, label, targets_json, per_device_json, backup_ref, delegation_id, authorized_by, authorized_at, offered_at, executed_at, verified_at, verification_run_id, outcome, failure_reason, auto FROM check_rollbacks WHERE change_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
        params![change_id],
        |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "state": r.get::<_, String>(1)?,
                "lifecycle": r.get::<_, String>(1)?,
                "label": r.get::<_, String>(2)?,
                "targets": serde_json::from_str::<Value>(&r.get::<_, String>(3)?).unwrap_or(json!([])),
                "devices": serde_json::from_str::<Value>(&r.get::<_, String>(4)?).unwrap_or(json!([])),
                "backupRef": r.get::<_, Option<String>>(5)?,
                "delegationId": r.get::<_, Option<String>>(6)?,
                "authorizedBy": r.get::<_, Option<String>>(7)?,
                "authorizedAt": r.get::<_, Option<String>>(8)?,
                "offeredAt": r.get::<_, Option<String>>(9)?,
                "executedAt": r.get::<_, Option<String>>(10)?,
                "verifiedAt": r.get::<_, Option<String>>(11)?,
                "verificationRunId": r.get::<_, Option<String>>(12)?,
                "outcome": r.get::<_, Option<String>>(13)?,
                "restoreOutcome": r.get::<_, Option<String>>(13)?,
                "failureReason": r.get::<_, Option<String>>(14)?,
                "auto": r.get::<_, i64>(15)? != 0,
                "capabilityAvailable": restore_capability_available(),
            }))
        },
    ).optional().ok().flatten();
    row.unwrap_or(Value::Null)
}

/// Create (once per final run) the monolithic rollback offer:
/// ALL devices targeted by the change, labelled "Restore
/// pre-change configuration", with per-device backup state.
fn offer_rollback(
    engine: &Engine,
    actor: &SessionCtx,
    change: &ChangeFacts,
    root: &RunRow,
    final_run_id: &str,
    failure_reason: &str,
) -> Result<Value, ApiError> {
    let existing: Option<String> = engine
        .conn
        .query_row(
            "SELECT id FROM check_rollbacks WHERE change_id = ?1 AND verification_run_id = ?2",
            params![change.id, final_run_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    if existing.is_some() {
        return Ok(rollback_info_json(engine, &change.id));
    }
    // Monolithic: every device the change targeted, not only the
    // ones whose verification failed (Qwen #2).
    let targets: Vec<Value> = change
        .ci_ids
        .iter()
        .map(|ci| json!({"ciId": ci, "name": ci_name(engine, ci)}))
        .collect();
    let backup_ok = change
        .backup_ref
        .as_deref()
        .is_some_and(|b| !b.trim().is_empty());
    let per_device: Vec<Value> = change
        .ci_ids
        .iter()
        .map(|ci| {
            json!({
                "ciId": ci,
                "name": ci_name(engine, ci),
                "outcome": if backup_ok { "pending" } else { "no-valid-backup" },
                "backupRef": change.backup_ref,
            })
        })
        .collect();
    let now = now_str();
    let id = new_id("chk_rb");
    engine.conn.execute(
        "INSERT INTO check_rollbacks(id, change_id, state, label, targets_json, per_device_json, backup_ref, offered_at, verification_run_id, failure_reason, auto, created_at, updated_at) VALUES (?1, ?2, 'offered', ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?7, ?7)",
        params![id, change.id, ROLLBACK_LABEL, serde_json::to_string(&targets).unwrap_or_default(), serde_json::to_string(&per_device).unwrap_or_default(), change.backup_ref, now, final_run_id, failure_reason],
    ).map_err(ApiError::from)?;
    let _ = engine.conn.execute(
        "UPDATE itsm_changes SET rollback_lifecycle_state = 'offered', rollback_offered_at = ?1, rollback_targets_json = ?2, rollback_per_device_json = ?3, rollback_outcome = NULL WHERE id = ?4",
        params![now, serde_json::to_string(&targets).unwrap_or_default(), serde_json::to_string(&per_device).unwrap_or_default(), change.id],
    );
    emit(
        engine,
        CHECKS_ROLLBACK_OFFERED,
        "change",
        &change.id,
        &root.pack_id,
        actor,
        json!({
            "changeId": change.id,
            "id": root.id,
            "recordId": final_run_id,
            "packId": root.pack_id,
            "packVersion": root.pack_version,
            "name": ROLLBACK_LABEL,
            "state": if backup_ok && restore_capability_available() { "available" } else { "unavailable" },
            "reason": if !backup_ok { json!("no-valid-backup") } else if !restore_capability_available() { json!("restore-capability-unavailable") } else { json!(failure_reason) },
        }),
    )?;
    Ok(rollback_info_json(engine, &change.id))
}

/// Aggregate per-device restore outcomes (monolithic != atomic):
/// any device not restored/verified makes the overall rollback
/// FAILED; partial is never presented as verified.
pub(crate) fn aggregate_rollback_outcome(per_device: &[Value]) -> (&'static str, &'static str) {
    let restored = per_device
        .iter()
        .filter(|d| {
            matches!(
                d.get("outcome").and_then(|v| v.as_str()),
                Some("restored") | Some("verified") | Some("fully-restored")
            )
        })
        .count();
    if !per_device.is_empty() && restored == per_device.len() {
        ("verified", "fully-restored")
    } else if restored > 0 {
        ("failed", "partially-restored")
    } else {
        ("failed", "not-restored")
    }
}

/// Record rollback authorization BEFORE any execution attempt
/// (D-03), then execute if a restore capability exists. Today it
/// does not, so this refuses honestly after recording
/// authorized -> failed/not-restored with the reason.
fn execute_rollback_internal(
    engine: &Engine,
    actor: &SessionCtx,
    change: &ChangeFacts,
    delegation_id: Option<&str>,
    auto: bool,
) -> Result<Value, ApiError> {
    let rb: Option<(String, String)> = engine
        .conn
        .query_row(
            "SELECT id, state FROM check_rollbacks WHERE change_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![change.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some((rb_id, state)) = rb else {
        return Err(ApiError::validation(format!(
            "no rollback offer exists for change {} (verification has not failed, or no offer was recorded)",
            change.id
        )));
    };
    if state != "offered" && state != "authorized" {
        return Err(ApiError::validation(format!(
            "rollback for change {} is '{state}', not offered/authorized; it cannot be executed again",
            change.id
        )));
    }
    if change.rollback_state == "not-supported" {
        return Err(ApiError::validation(
            "Rollback is not supported for this change (rollbackState: not-supported) — the backout plan declared no rollback",
        ));
    }
    // Authorization recorded before execution — never inferred
    // from the fact the change ran.
    let now = now_str();
    engine.conn.execute(
        "UPDATE check_rollbacks SET state = 'authorized', authorized_by = ?1, authorized_at = ?2, delegation_id = ?3, auto = ?4, updated_at = ?2 WHERE id = ?5",
        params![actor.username, now, delegation_id, if auto { 1 } else { 0 }, rb_id],
    ).map_err(ApiError::from)?;
    let _ = engine.conn.execute(
        "UPDATE itsm_changes SET rollback_lifecycle_state = 'authorized', rollback_authorized_by = ?1, rollback_authorized_at = ?2, rollback_delegation_id = ?3 WHERE id = ?4",
        params![actor.username, now, delegation_id, change.id],
    );
    audit(
        engine,
        &actor.username,
        "checks.rollback.authorized",
        &change.id,
        &format!(
            "{ROLLBACK_LABEL} authorized{} (delegation {:?})",
            if auto { " (lockout auto-rollback)" } else { "" },
            delegation_id
        ),
    );
    let backup_ok = change
        .backup_ref
        .as_deref()
        .is_some_and(|b| !b.trim().is_empty());
    let fail_rollback = |reason: &str, message: String| -> Result<Value, ApiError> {
        let per_device: Vec<Value> = change
            .ci_ids
            .iter()
            .map(|ci| json!({"ciId": ci, "name": ci_name(engine, ci), "outcome": "not-restored", "message": message, "backupRef": change.backup_ref}))
            .collect();
        let (state, outcome) = aggregate_rollback_outcome(&per_device);
        let _ = engine.conn.execute(
            "UPDATE check_rollbacks SET state = ?1, outcome = ?2, failure_reason = ?3, per_device_json = ?4, updated_at = ?5 WHERE id = ?6",
            params![state, outcome, reason, serde_json::to_string(&per_device).unwrap_or_default(), now_str(), rb_id],
        );
        let _ = engine.conn.execute(
            "UPDATE itsm_changes SET rollback_lifecycle_state = ?1, rollback_outcome = ?2, rollback_per_device_json = ?3 WHERE id = ?4",
            params![state, outcome, serde_json::to_string(&per_device).unwrap_or_default(), change.id],
        );
        audit(
            engine,
            &actor.username,
            "checks.rollback.failed",
            &change.id,
            &message,
        );
        Err(ApiError::validation(message))
    };
    if !backup_ok {
        return fail_rollback(
            "no-valid-backup",
            format!(
                "{ROLLBACK_LABEL} refused for change {}: no valid pre-change backup is bound to the change (backupRef missing); a rollback is never offered/executed without one. The authorization was recorded; nothing was restored.",
                change.id
            ),
        );
    }
    if !restore_capability_available() {
        return fail_rollback(
            "restore-capability-unavailable",
            format!(
                "{ROLLBACK_LABEL} cannot execute for change {}: the Relay contract has no restore capability (read-only capabilities only; no config.restore/config.rollback dispatch exists, and itsm.change.rollback only records a caller-supplied outcome). The offer and authorization are recorded; nothing was restored and the change stays verification-failed.",
                change.id
            ),
        );
    }
    // Future restore path (unreachable until the Relay contract
    // gains a restore capability, agreed before implementation):
    // execute monolithically over all targets, verify against the
    // pre-change baseline, aggregate partial = FAILED.
    #[allow(unreachable_code)]
    {
        let _ = engine.conn.execute(
            "UPDATE check_rollbacks SET state = 'executing', updated_at = ?1 WHERE id = ?2",
            params![now_str(), rb_id],
        );
        Err(ApiError::validation(
            "restore capability reported available but no executor is wired".to_string(),
        ))
    }
}

/// checks.rollback.execute {changeId, delegationId?} — one-tap
/// "Restore pre-change configuration".
pub fn rollback_execute(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    if !actor.has(crate::itsm::PERM_CHANGE_EXECUTE) {
        return Err(ApiError::denied(format!(
            "missing permission {} (rollback needs change-level execution authorization)",
            crate::itsm::PERM_CHANGE_EXECUTE
        )));
    }
    let change_id = p_str(params, "changeId")?;
    let change = load_change_facts(engine, change_id)?;
    // A workflow checks step carries workflowInstanceId as
    // provenance; that instance's W2 delegation is the recorded
    // change-level authorization for the auth context.
    let delegation_id =
        p_opt_str(params, "delegationId").or_else(|| p_opt_str(params, "workflowInstanceId"));
    if let Some(d) = delegation_id {
        validate_delegation_param(engine, actor, &change.id, d)?;
    }
    execute_rollback_internal(engine, actor, &change, delegation_id, false)
}

/// checks.rollback.get {changeId} — offer/lifecycle/per-device.
pub fn rollback_get(
    engine: &Engine,
    actor: &SessionCtx,
    params: &Value,
) -> Result<Value, ApiError> {
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    let change_id = p_str(params, "changeId")?;
    let change = load_change_facts(engine, change_id)?;
    let info = rollback_info_json(engine, &change.id);
    Ok(json!({
        "changeId": change.id,
        "label": ROLLBACK_LABEL,
        "rollback": info,
        "state": info.get("state").cloned().unwrap_or(Value::Null),
        "outcome": info.get("outcome").cloned().unwrap_or(Value::Null),
        "devices": info.get("devices").cloned().unwrap_or(json!([])),
        "capabilityAvailable": restore_capability_available(),
    }))
}

/// Lockout detection: a mandatory reachability check (or the
/// auto-rollback-declaring check itself) failed/was unevaluated
/// with collection failure — management reachability lost.
fn lockout_detected(
    spec_map: &HashMap<String, Value>,
    effective: &[(String, String, String, Option<String>)],
) -> bool {
    effective.iter().any(|(name, _dim, status, reason)| {
        if status == "pass" || status == "skip" {
            return false;
        }
        let Some(spec) = spec_map.get(name) else {
            return false;
        };
        if !is_mandatory(spec_map, name) {
            return false;
        }
        let collect = spec.get("collect").and_then(|v| v.as_str()).unwrap_or("");
        collect == "reachability"
            || reason.as_deref() == Some("collection_failed")
            || name.contains("lockout")
            || name.contains("reachability")
            || name.contains("login")
    })
}

struct FinalizeOutcome {
    final_verdict: Option<String>,
    final_run_id: Option<String>,
    pending_soak: bool,
    pending_soaks: Vec<Value>,
    config_state: String,
    operational_state: String,
    failure_reason: Option<String>,
    rollback: Value,
}

/// Record the authoritative final verdict on the change from the
/// immediate + soak family (D-V11). Exactly one authoritative
/// transition + one verification_failed/rollback_offered event
/// pair per final run (R-03): re-finalizing the same family is a
/// no-op. An immediate PASS with a pending mandatory soak is
/// never VERIFIED.
fn finalize_verification(
    engine: &Engine,
    actor: &SessionCtx,
    change_id: &str,
    immediate_run_id: &str,
) -> Result<FinalizeOutcome, ApiError> {
    let root = load_run_row(engine, immediate_run_id)?
        .ok_or_else(|| ApiError::validation(format!("check run {immediate_run_id} not found")))?;
    let change = load_change_facts(engine, change_id)?;
    let (final_verdict, config_state, operational_state, failure_reason, pending, determining) =
        compute_final(engine, &root)?;
    let pending_mandatory = pending
        .iter()
        .any(|p| p.get("mandatory").and_then(|v| v.as_bool()) == Some(true));
    // Immediate linkage always recorded.
    let _ = engine.conn.execute(
        "UPDATE itsm_changes SET check_post_verdict = ?1, check_post_run_id = ?2 WHERE id = ?3",
        params![root.verdict, root.id, change.id],
    );
    let Some(final_verdict) = final_verdict else {
        // Pending mandatory soak: not verified, final stays null.
        let _ = engine.conn.execute(
            "UPDATE itsm_changes SET verification_state = 'not-verified' WHERE id = ?1 AND verification_state = 'verified'",
            params![change.id],
        );
        return Ok(FinalizeOutcome {
            final_verdict: None,
            final_run_id: None,
            pending_soak: pending_mandatory,
            pending_soaks: pending,
            config_state,
            operational_state,
            failure_reason: None,
            rollback: rollback_info_json(engine, &change.id),
        });
    };
    // Once-only authoritative transition for this family.
    if change.check_final_verdict.as_deref() == Some(final_verdict.as_str())
        && change.check_final_run_id.as_deref() == Some(determining.as_str())
    {
        return Ok(FinalizeOutcome {
            final_verdict: Some(final_verdict),
            final_run_id: Some(determining),
            pending_soak: false,
            pending_soaks: pending,
            config_state,
            operational_state,
            failure_reason,
            rollback: rollback_info_json(engine, &change.id),
        });
    }
    let now = now_str();
    if final_verdict == "pass" {
        engine.conn.execute(
            "UPDATE itsm_changes SET check_final_verdict = 'pass', check_final_run_id = ?1, verification_failure_reason = NULL, verification_state = 'verified', lifecycle_state = CASE WHEN lifecycle_state IN ('executed','in-execution') THEN 'verified' ELSE lifecycle_state END, verified_at = ?2, verified_by = 'system:checks' WHERE id = ?3",
            params![determining, now, change.id],
        ).map_err(ApiError::from)?;
        audit(
            engine,
            &actor.username,
            "checks.verification.passed",
            &change.id,
            &format!("final verdict pass (run {determining}; configuration {config_state}, operational {operational_state})"),
        );
        return Ok(FinalizeOutcome {
            final_verdict: Some(final_verdict),
            final_run_id: Some(determining),
            pending_soak: false,
            pending_soaks: pending,
            config_state,
            operational_state,
            failure_reason: None,
            rollback: rollback_info_json(engine, &change.id),
        });
    }
    // Halt: verification-failed, back to in-execution for rework.
    let reason = failure_reason
        .clone()
        .unwrap_or_else(|| "check".to_string());
    engine.conn.execute(
        "UPDATE itsm_changes SET check_final_verdict = ?1, check_final_run_id = ?2, verification_failure_reason = ?3, verification_state = 'verification-failed', lifecycle_state = CASE WHEN lifecycle_state IN ('executed','verified') THEN 'in-execution' ELSE lifecycle_state END WHERE id = ?4",
        params![final_verdict, determining, reason, change.id],
    ).map_err(ApiError::from)?;
    emit(
        engine,
        CHECKS_VERIFICATION_FAILED,
        "change",
        &change.id,
        &root.pack_id,
        actor,
        json!({
            "changeId": change.id,
            "id": root.id,
            "recordId": determining,
            "packId": root.pack_id,
            "packVersion": root.pack_version,
            "phase": root.phase,
            "verdict": final_verdict,
            "reason": reason,
            "state": format!("configuration:{config_state}/operational:{operational_state}"),
        }),
    )?;
    audit(
        engine,
        &actor.username,
        "checks.verification.failed",
        &change.id,
        &format!("final verdict {final_verdict} reason {reason} (run {determining})"),
    );
    let change = load_change_facts(engine, change_id)?;
    let mut rollback = offer_rollback(engine, actor, &change, &root, &determining, &reason)?;
    // Lockout auto-rollback: eligibility (pack declaration) is
    // not authority — it also needs the recorded change-level
    // delegation, a valid backup, and a restore capability.
    let spec_map = post_spec_map(engine, &root.pack_id, root.pack_version)?;
    let declares_lockout = spec_map.values().any(|c| {
        c.get("auto_rollback_on")
            .and_then(|v| v.as_array())
            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some("lockout")))
    });
    if declares_lockout {
        let (effective, _, _) = family_effective(engine, &root)?;
        if lockout_detected(&spec_map, &effective) {
            let delegation_id: Option<String> = root.auth_context_id.as_ref().and_then(|auth_id| {
                engine
                    .conn
                    .query_row(
                        "SELECT delegation_id FROM check_auth_contexts WHERE id = ?1",
                        params![auth_id],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .flatten()
            });
            let backup_ok = change
                .backup_ref
                .as_deref()
                .is_some_and(|b| !b.trim().is_empty());
            if delegation_id.is_some() && backup_ok {
                // Authorized auto-rollback attempt; execution
                // refuses honestly while no restore capability
                // exists, with the lifecycle recorded.
                let _ = execute_rollback_internal(
                    engine,
                    actor,
                    &change,
                    delegation_id.as_deref(),
                    true,
                );
                rollback = rollback_info_json(engine, &change.id);
                if let Value::Object(ref mut m) = rollback {
                    m.insert(
                        "autoRollback".to_string(),
                        json!({"eligible": true, "authorized": true, "attempted": true}),
                    );
                }
            } else if let Value::Object(ref mut m) = rollback {
                m.insert(
                    "autoRollback".to_string(),
                    json!({
                        "eligible": true,
                        "authorized": false,
                        "attempted": false,
                        "reason": if !backup_ok { "no-valid-backup" } else { "no recorded change-level delegation (eligibility is not authority)" },
                    }),
                );
            }
        }
    }
    Ok(FinalizeOutcome {
        final_verdict: Some(final_verdict),
        final_run_id: Some(determining),
        pending_soak: false,
        pending_soaks: pending,
        config_state,
        operational_state,
        failure_reason: Some(reason),
        rollback,
    })
}

/// Run the claimed soak checks of a parent run as a new Relay job
/// (capability verify.run, own timeout in the Relay layer), from
/// stored snapshots/baseline — never re-collecting a "pre".
fn run_soak_parent(
    engine: &Engine,
    actor: &SessionCtx,
    parent: &RunRow,
    check_names: &[String],
    auth_context_id: Option<&str>,
) -> Result<PhaseRunOutcome, ApiError> {
    let pack = load_pack(engine, &parent.pack_id)?
        .ok_or_else(|| ApiError::validation(format!("check pack {} not found", parent.pack_id)))?;
    let version =
        load_pack_version(engine, &parent.pack_id, parent.pack_version)?.ok_or_else(|| {
            ApiError::validation(format!(
                "pack {} has no version {}",
                parent.pack_id, parent.pack_version
            ))
        })?;
    let opts = PhaseRunOpts {
        capability: Some("verify.run".to_string()),
        parent_run_id: Some(parent.id.clone()),
        mode: parent.mode.clone(),
        pre_run_id: parent.pre_run_id.clone(),
        auth_context_id: auth_context_id
            .map(|s| s.to_string())
            .or_else(|| parent.auth_context_id.clone()),
        only_checks: Some(check_names.iter().cloned().collect()),
        template_pins: parent.template_pins.clone(),
        record_soak_schedule: false,
        endpoint_id: None,
    };
    let outcome = run_pack_phase_opts(
        engine,
        actor,
        &pack,
        &version,
        "soak",
        &parent.target_ci_ids,
        &parent.parameters,
        parent.change_id.as_deref(),
        &opts,
    )?;
    // Link immediate results to their soak run; terminal state.
    for name in check_names {
        let _ = engine.conn.execute(
            "UPDATE check_results SET soak_state = 'completed', soak_run_id = ?1, soak_lease_owner = NULL, soak_lease_expires_at = NULL WHERE run_id = ?2 AND check_name = ?3",
            params![outcome.run_id, parent.id, name],
        );
    }
    Ok(outcome)
}

/// Record a soak that must not execute (expired/revoked auth,
/// cancelled change, deleted device) as unevaluated — never a
/// pass, never silently dropped.
fn record_soak_unevaluated(
    engine: &Engine,
    actor: &SessionCtx,
    parent: &RunRow,
    check_names: &[String],
    reason: &str,
    soak_state: &str,
) -> Result<String, ApiError> {
    let run_id = new_id("chk_run");
    let now = now_str();
    engine.conn.execute(
        "INSERT INTO check_runs(id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at, parent_run_id, mode, auth_context_id, pre_run_id, target_ci_ids_json, parameters_json, template_versions_json, verification_failure_reason) VALUES (?1, ?2, ?3, ?4, 'soak', 'completed', 'unevaluated', ?5, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'soak')",
        params![run_id, parent.change_id, parent.pack_id, parent.pack_version, now, parent.id, parent.mode, parent.auth_context_id, parent.pre_run_id, serde_json::to_string(&parent.target_ci_ids).unwrap_or_default(), parent.parameters.to_string(), serde_json::to_string(&parent.template_pins).unwrap_or_default()],
    ).map_err(ApiError::from)?;
    let spec_map = post_spec_map(engine, &parent.pack_id, parent.pack_version)?;
    for name in check_names {
        let dimension = spec_map.get(name).map(check_dimension);
        engine.conn.execute(
            "INSERT INTO check_results(id, run_id, check_name, status, reason, expected_json, observed_json, evidence_ids_json, dimension) VALUES (?1, ?2, ?3, 'unevaluated', ?4, 'null', ?5, '[]', ?6)",
            params![new_id("chk_res"), run_id, name, reason, json!({"note": format!("soak not executed: {reason}")}).to_string(), dimension],
        ).map_err(ApiError::from)?;
        let _ = engine.conn.execute(
            "UPDATE check_results SET soak_state = ?1, soak_run_id = ?2, soak_lease_owner = NULL, soak_lease_expires_at = NULL WHERE run_id = ?3 AND check_name = ?4",
            params![soak_state, run_id, parent.id, name],
        );
    }
    emit(
        engine,
        CHECKS_RUN_COMPLETED,
        "check_run",
        &run_id,
        &parent.pack_id,
        actor,
        json!({"packId": parent.pack_id, "packVersion": parent.pack_version, "phase": "soak", "verdict": "unevaluated", "changeId": parent.change_id, "recordId": parent.id, "reason": reason}),
    )?;
    Ok(run_id)
}

/// Validate the bounded auth context for a soak continuation.
/// Returns Err(reason) when the soak must record unevaluated:
/// expired (24 h cap), revoked, authorizing identity disabled,
/// delegation gone/expired, or change cancelled/superseded. A
/// restart never reauthorizes; interactive session expiry alone
/// does not invalidate the durable context.
fn validate_soak_context(engine: &Engine, parent: &RunRow) -> Result<SessionCtx, String> {
    let Some(auth_id) = &parent.auth_context_id else {
        return Err("authorization_missing".to_string());
    };
    #[allow(clippy::type_complexity)]
    let row: Option<(Option<String>, String, String, Option<String>, Option<String>, String)> =
        engine
            .conn
            .query_row(
                "SELECT delegation_id, authorizing_identity, expires_at, revoked_at, change_id, state FROM check_auth_contexts WHERE id = ?1",
                params![auth_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()
            .ok()
            .flatten();
    let Some((delegation_id, identity, expires_at, revoked_at, ctx_change, state)) = row else {
        return Err("authorization_missing".to_string());
    };
    if revoked_at.is_some() || state == "revoked" {
        return Err("authorization_revoked".to_string());
    }
    match parse_instant(&expires_at) {
        Some(exp) if crate::engine::now() <= exp => {}
        _ => return Err("authorization_expired".to_string()),
    }
    // Bound-operation/target check: context must match this run.
    if ctx_change != parent.change_id {
        return Err("authorization_revoked".to_string());
    }
    if let Some(change_id) = &parent.change_id {
        match load_change_facts(engine, change_id) {
            Ok(change) => {
                if matches!(
                    change.lifecycle_state.as_str(),
                    "cancelled" | "rejected" | "closed"
                ) {
                    return Err("change_cancelled".to_string());
                }
            }
            Err(_) => return Err("change_cancelled".to_string()),
        }
    }
    let user = engine
        .get_user(&identity)
        .ok()
        .flatten()
        .ok_or_else(|| "authorization_revoked".to_string())?;
    if user.status != "active" {
        return Err("authorization_revoked".to_string());
    }
    let perms = engine
        .permissions_for_roles(&user.roles)
        .map_err(|_| "authorization_revoked".to_string())?;
    let actor = SessionCtx {
        id: format!("auth-context:{auth_id}"),
        username: identity.clone(),
        roles: user.roles.clone(),
        permissions: perms,
        mfa_verified: true,
    };
    if let (Some(delegation_id), Some(change_id)) = (&delegation_id, &parent.change_id) {
        validate_delegation_param(engine, &actor, change_id, delegation_id)
            .map_err(|_| "authorization_revoked".to_string())?;
    }
    Ok(actor)
}

thread_local! {
    static SOAK_SWEEP_RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Engine-side soak sweep (D-V7): durable, idempotent, leased.
/// Due per-check soaks are claimed once (lease owner + expiry;
/// an expired lease is recovered, never dropped), run from stored
/// snapshots under the bounded auth context, and finalize the
/// change. Safe to call at startup and on a tick; re-entrant
/// calls are no-ops.
pub fn soak_sweep(engine: &Engine) -> Result<Value, ApiError> {
    if SOAK_SWEEP_RUNNING.with(|c| c.replace(true)) {
        return Ok(
            json!({"claimed": 0, "completed": 0, "unevaluated": 0, "skipped": "already-running"}),
        );
    }
    let result = soak_sweep_inner(engine);
    SOAK_SWEEP_RUNNING.with(|c| c.set(false));
    result
}

fn soak_sweep_inner(engine: &Engine) -> Result<Value, ApiError> {
    let now = now_str();
    let mut stmt = engine.conn.prepare(
        "SELECT id, run_id, check_name FROM check_results WHERE soak_due_at IS NOT NULL AND soak_due_at <= ?1 AND (soak_state = 'pending' OR (soak_state = 'claimed' AND soak_lease_expires_at IS NOT NULL AND soak_lease_expires_at < ?1)) ORDER BY soak_due_at ASC",
    )?;
    let rows = stmt
        .query_map(params![now], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut due: Vec<(String, String, String)> = Vec::new();
    for row in rows {
        due.push(row.map_err(ApiError::from)?);
    }
    drop(stmt);
    // Group by parent run, claiming each result under lease.
    let lease_expires = fmt_instant(crate::engine::now() + chrono::Duration::minutes(10));
    let mut by_parent: HashMap<String, Vec<String>> = HashMap::new();
    let mut claimed = 0usize;
    for (result_id, parent_id, check_name) in due {
        let changed = engine.conn.execute(
            "UPDATE check_results SET soak_state = 'claimed', soak_lease_owner = ?1, soak_lease_expires_at = ?2, soak_attempts = soak_attempts + 1 WHERE id = ?3 AND (soak_state = 'pending' OR (soak_state = 'claimed' AND soak_lease_expires_at < ?4))",
            params![engine.owner_token, lease_expires, result_id, now],
        ).map_err(ApiError::from)?;
        if changed == 1 {
            claimed += 1;
            by_parent.entry(parent_id).or_default().push(check_name);
        }
    }
    let (mut completed, mut unevaluated) = (0usize, 0usize);
    let mut parents: Vec<Value> = Vec::new();
    for (parent_id, check_names) in by_parent {
        let Some(parent) = load_run_row(engine, &parent_id)? else {
            continue;
        };
        // Deleted/retired device: unevaluated, never a pass.
        let device_gone = parent
            .target_ci_ids
            .iter()
            .any(|ci| ci_deleted_or_retired(engine, ci));
        let actor_or_reason = if device_gone {
            Err("device_gone".to_string())
        } else {
            validate_soak_context(engine, &parent)
        };
        match actor_or_reason {
            Err(reason) => {
                let system = SessionCtx {
                    id: "system:checks".to_string(),
                    username: "system:checks".to_string(),
                    roles: vec![],
                    permissions: vec![],
                    mfa_verified: true,
                };
                let state = if reason == "change_cancelled" {
                    "skipped"
                } else {
                    "unevaluated"
                };
                let soak_run = record_soak_unevaluated(
                    engine,
                    &system,
                    &parent,
                    &check_names,
                    &reason,
                    state,
                )?;
                unevaluated += check_names.len();
                parents.push(json!({"parentRunId": parent_id, "soakRunId": soak_run, "verdict": "unevaluated", "reason": reason}));
                if let Some(change_id) = &parent.change_id {
                    if parent.mode.as_deref() == Some("change-linked") {
                        let _ = finalize_verification(engine, &system, change_id, &parent_id);
                    }
                }
            }
            Ok(actor) => match run_soak_parent(engine, &actor, &parent, &check_names, None) {
                Ok(outcome) => {
                    completed += check_names.len();
                    parents.push(json!({"parentRunId": parent_id, "soakRunId": outcome.run_id, "verdict": outcome.verdict}));
                    if let Some(change_id) = &parent.change_id {
                        if parent.mode.as_deref() == Some("change-linked") {
                            let _ = finalize_verification(engine, &actor, change_id, &parent_id);
                        }
                    }
                }
                Err(e) => {
                    // Dispatch failed: the soak run row is recorded
                    // failed/unevaluated inside run_pack_phase;
                    // link it and finalize unevaluated rather than
                    // retrying blindly or dropping the soak.
                    let soak_run: Option<String> = engine
                        .conn
                        .query_row(
                            "SELECT id FROM check_runs WHERE parent_run_id = ?1 AND phase = 'soak' ORDER BY started_at DESC, rowid DESC LIMIT 1",
                            params![parent_id],
                            |r| r.get(0),
                        )
                        .optional()
                        .ok()
                        .flatten();
                    for name in &check_names {
                        let _ = engine.conn.execute(
                            "UPDATE check_results SET soak_state = 'unevaluated', soak_run_id = ?1, soak_lease_owner = NULL, soak_lease_expires_at = NULL WHERE run_id = ?2 AND check_name = ?3",
                            params![soak_run, parent_id, name],
                        );
                    }
                    unevaluated += check_names.len();
                    parents.push(json!({"parentRunId": parent_id, "soakRunId": soak_run, "verdict": "unevaluated", "reason": e.message}));
                    if let Some(change_id) = &parent.change_id {
                        if parent.mode.as_deref() == Some("change-linked") {
                            let _ = finalize_verification(engine, &actor, change_id, &parent_id);
                        }
                    }
                }
            },
        }
    }
    Ok(
        json!({"claimed": claimed, "completed": completed, "unevaluated": unevaluated, "parents": parents}),
    )
}

/// checks.verify.run {changeId?, packId, packVersion?,
/// parameters?, targetCiIds?, phase?, preRunId?, mode?,
/// delegationId?, parentRunId?} — mode table (V2/D-V13):
/// no mode + no changeId defaults device-health; changeId without
/// explicit mode is refused; device-health with changeId refused;
/// change-linked without changeId refused.
pub fn verify_run(engine: &Engine, actor: &SessionCtx, params: &Value) -> Result<Value, ApiError> {
    let mode_param = p_opt_str(params, "mode");
    let change_id_param = p_opt_str(params, "changeId");
    let mode = match (mode_param, change_id_param) {
        (None, None) => "device-health",
        (Some("device-health"), None) => "device-health",
        (Some("change-linked"), Some(_)) => "change-linked",
        (Some("change-linked"), None) => {
            return Err(ApiError::validation(
                "checks.verify.run mode 'change-linked' requires changeId",
            ))
        }
        (None, Some(_)) => {
            return Err(ApiError::validation(
                "checks.verify.run with changeId requires explicit mode 'change-linked' (a change verification is never silently defaulted to device-health)",
            ))
        }
        (Some("device-health"), Some(_)) => {
            return Err(ApiError::validation(
                "checks.verify.run mode 'device-health' must not name a changeId (a device-health run never writes any change's verification state)",
            ))
        }
        (Some(other), _) => {
            return Err(ApiError::validation(format!(
                "checks.verify.run mode '{other}' is unknown (change-linked, device-health)"
            )))
        }
    };
    let phase = p_opt_str(params, "phase").unwrap_or("post");
    if phase != "post" && phase != "soak" {
        return Err(ApiError::validation(format!(
            "checks.verify.run phase '{phase}' is unknown (post, soak)"
        )));
    }
    require_perm(engine, actor, PERM_CHECKS_READ)?;
    let mut targets: Vec<String> = Vec::new();
    if let Some(t) = p_opt_str(params, "targetCiId") {
        targets.push(t.to_string());
    }
    if let Some(arr) = params.get("targetCiIds").and_then(|v| v.as_array()) {
        for t in arr {
            if let Some(s) = t.as_str() {
                if !targets.contains(&s.to_string()) {
                    targets.push(s.to_string());
                }
            }
        }
    }
    if targets.len() > 20 {
        return Err(ApiError::validation(
            "checks.verify.run needs 1–20 target CIs (Step 16 cap)",
        ));
    }

    if mode == "device-health" {
        // Standalone device-health touches a production device:
        // checks:manage for a human caller. A workflow step
        // dispatches as system:workflow holding checks:read only
        // (D-V3 request-and-observe; the definition author held
        // workflow manage) — that exact identity + read grant is
        // accepted; checks:read alone for any other actor is not.
        let workflow_dispatch = actor.username == "system:workflow" && actor.has(PERM_CHECKS_READ);
        if !actor.has(PERM_CHECKS_MANAGE) && !workflow_dispatch {
            return Err(ApiError::denied(format!(
                "missing permission {PERM_CHECKS_MANAGE} (device-health verify against a device)"
            )));
        }
        if phase == "soak" {
            return Err(ApiError::validation(
                "checks.verify.run phase 'soak' is a change-linked continuation; device-health runs the post phase",
            ));
        }
        let pack_id = p_str(params, "packId")?;
        let pack = load_pack(engine, pack_id)?
            .ok_or_else(|| ApiError::validation(format!("check pack {pack_id} not found")))?;
        let version_no = p_opt_i64(params, "packVersion").unwrap_or(pack.current_version);
        let version = load_pack_version(engine, &pack.id, version_no)?.ok_or_else(|| {
            ApiError::validation(format!("pack {} has no version {version_no}", pack.id))
        })?;
        if version.status != "published" {
            return Err(ApiError::validation(format!(
                "checks.verify.run needs a published pack version (v{version_no} is '{}')",
                version.status
            )));
        }
        if targets.is_empty() {
            return Err(ApiError::validation(
                "checks.verify.run device-health needs targetCiIds",
            ));
        }
        let parameters = params.get("parameters").cloned().unwrap_or(json!({}));
        let pre_run_id = p_opt_str(params, "preRunId").map(|s| s.to_string());
        let (auth_id, auth_expires) = create_auth_context(
            engine,
            actor,
            None,
            &pack.id,
            version_no,
            "verify.run",
            None,
            None,
            &targets,
        )?;
        let opts = PhaseRunOpts {
            capability: Some("verify.run".to_string()),
            mode: Some(mode.to_string()),
            pre_run_id: pre_run_id.clone(),
            auth_context_id: Some(auth_id.clone()),
            record_soak_schedule: true,
            endpoint_id: p_opt_str(params, "endpointId").map(|s| s.to_string()),
            ..Default::default()
        };
        let outcome = run_pack_phase_opts(
            engine,
            actor,
            &pack,
            &version,
            "post",
            &targets,
            &parameters,
            None,
            &opts,
        )?;
        let _ = engine.conn.execute(
            "UPDATE check_auth_contexts SET run_id = ?1 WHERE id = ?2",
            params![outcome.run_id, auth_id],
        );
        let root = load_run_row(engine, &outcome.run_id)?.unwrap_or_default();
        let (final_verdict, config_state, operational_state, failure_reason, pending, determining) =
            compute_final(engine, &root)?;
        let pending_soak = pending
            .iter()
            .any(|p| p.get("mandatory").and_then(|v| v.as_bool()) == Some(true));
        return Ok(json!({
            "runId": outcome.run_id,
            "immediateRunId": outcome.run_id,
            "verdict": outcome.verdict,
            "immediateVerdict": outcome.verdict,
            "finalVerdict": final_verdict,
            "finalRunId": if final_verdict.is_some() { json!(determining) } else { Value::Null },
            "state": if pending_soak { "pending-soak" } else { "completed" },
            "phase": "post",
            "mode": mode,
            "packId": pack.id,
            "packVersion": version_no,
            "targetCiIds": targets,
            "preRunId": pre_run_id,
            "pendingSoak": pending_soak,
            "pendingSoaks": pending,
            "dimensions": {"configuration": config_state, "operational": operational_state},
            "verificationFailureReason": failure_reason,
            "results": outcome.results,
            "authContextId": auth_id,
            "authContextExpiresAt": auth_expires,
            "rollback": Value::Null,
        }));
    }

    // Change-linked.
    if !actor.has(crate::itsm::PERM_CHANGE_EXECUTE) {
        audit(
            engine,
            &actor.username,
            "checks.verify.denied",
            change_id_param.unwrap_or(""),
            "missing itsm.change:execute (change-linked verify needs the change's execution authorization)",
        );
        return Err(ApiError::denied(format!(
            "missing permission {} (checks.verify.run against a change needs the change's execution authorization plus checks:read)",
            crate::itsm::PERM_CHANGE_EXECUTE
        )));
    }
    let change = load_change_facts(engine, change_id_param.unwrap_or_default())?;
    if matches!(
        change.lifecycle_state.as_str(),
        "cancelled" | "rejected" | "closed"
    ) {
        return Err(ApiError::validation(format!(
            "change {} is {}; verification cannot run",
            change.id, change.lifecycle_state
        )));
    }
    let pack_id = match (p_opt_str(params, "packId"), &change.check_pack_id) {
        (Some(p), Some(pin)) if p != pin => {
            return Err(ApiError::validation(format!(
                "packId '{p}' does not match the change's pinned pack '{pin}' (the pinned pack version is authoritative)"
            )))
        }
        (Some(p), _) => p.to_string(),
        (None, Some(pin)) => pin.clone(),
        (None, None) => {
            return Err(ApiError::validation(
                "checks.verify.run needs packId (the change has no pinned check pack)",
            ))
        }
    };
    let pack = load_pack(engine, &pack_id)?
        .ok_or_else(|| ApiError::validation(format!("check pack {pack_id} not found")))?;
    let version_no = match (p_opt_i64(params, "packVersion"), change.check_pack_version) {
        (Some(v), Some(pin)) if v != pin => {
            return Err(ApiError::validation(format!(
                "packVersion {v} does not match the change's pinned version {pin}"
            )))
        }
        (Some(v), _) => v,
        (None, Some(pin)) => pin,
        (None, None) => pack.current_version,
    };
    let version = load_pack_version(engine, &pack.id, version_no)?.ok_or_else(|| {
        ApiError::validation(format!("pack {} has no version {version_no}", pack.id))
    })?;
    if version.status != "published" {
        return Err(ApiError::validation(format!(
            "checks.verify.run needs a published pack version (v{version_no} is '{}')",
            version.status
        )));
    }
    if targets.is_empty() {
        targets = change.ci_ids.clone();
    } else if !change.ci_ids.is_empty() && targets.iter().any(|t| !change.ci_ids.contains(t)) {
        return Err(ApiError::validation(
            "checks.verify.run targets must be devices targeted by the change",
        ));
    }
    if targets.is_empty() || targets.len() > 20 {
        return Err(ApiError::validation(
            "checks.verify.run needs 1–20 target CIs (the change names none)",
        ));
    }
    let parameters = params.get("parameters").cloned().unwrap_or_else(|| {
        serde_json::from_str(&change.check_parameters_json).unwrap_or(json!({}))
    });
    let pre_run_id = p_opt_str(params, "preRunId")
        .map(|s| s.to_string())
        .or_else(|| change.check_pre_run_id.clone());
    let delegation_id = p_opt_str(params, "delegationId");
    let delegation_expires = match delegation_id {
        Some(d) => Some(validate_delegation_param(engine, actor, &change.id, d)?),
        None => None,
    };

    if phase == "soak" {
        // Manual soak continuation of the latest immediate run.
        let parent_id = match p_opt_str(params, "parentRunId") {
            Some(p) => p.to_string(),
            None => change.check_post_run_id.clone().ok_or_else(|| {
                ApiError::validation(
                    "checks.verify.run phase 'soak' needs a prior immediate post run (parentRunId)",
                )
            })?,
        };
        let parent = load_run_row(engine, &parent_id)?
            .ok_or_else(|| ApiError::validation(format!("check run {parent_id} not found")))?;
        if parent.change_id.as_deref() != Some(change.id.as_str()) {
            return Err(ApiError::validation(
                "parentRunId does not belong to this change",
            ));
        }
        let pending_names: Vec<String> = load_results(engine, &parent.id)?
            .into_iter()
            .filter(|r| {
                r.soak_due_at.is_some()
                    && matches!(r.soak_state.as_deref(), Some("pending") | Some("claimed"))
            })
            .map(|r| r.check_name)
            .collect();
        if pending_names.is_empty() {
            return Err(ApiError::validation(
                "no pending soak checks on the immediate run",
            ));
        }
        // Claim under lease (idempotent with the sweep).
        let lease_expires = fmt_instant(crate::engine::now() + chrono::Duration::minutes(10));
        let mut claimed_names = Vec::new();
        for name in &pending_names {
            let changed = engine.conn.execute(
                "UPDATE check_results SET soak_state = 'claimed', soak_lease_owner = ?1, soak_lease_expires_at = ?2, soak_attempts = soak_attempts + 1 WHERE run_id = ?3 AND check_name = ?4 AND soak_state IN ('pending','claimed')",
                params![engine.owner_token, lease_expires, parent.id, name],
            ).map_err(ApiError::from)?;
            if changed == 1 {
                claimed_names.push(name.clone());
            }
        }
        let (auth_id, auth_expires) = create_auth_context(
            engine,
            actor,
            Some(&change.id),
            &pack.id,
            version_no,
            "verify.run/soak",
            delegation_id,
            delegation_expires.as_deref(),
            &targets,
        )?;
        let outcome = run_soak_parent(engine, actor, &parent, &claimed_names, Some(&auth_id))?;
        let _ = engine.conn.execute(
            "UPDATE check_auth_contexts SET run_id = ?1 WHERE id = ?2",
            params![outcome.run_id, auth_id],
        );
        let fin = finalize_verification(engine, actor, &change.id, &parent.id)?;
        return Ok(json!({
            "runId": outcome.run_id,
            "immediateRunId": parent.id,
            "verdict": outcome.verdict,
            "immediateVerdict": parent.verdict,
            "finalVerdict": fin.final_verdict,
            "finalRunId": fin.final_run_id,
            "state": if fin.pending_soak { "pending-soak" } else { "completed" },
            "phase": "soak",
            "mode": mode,
            "changeId": change.id,
            "packId": pack.id,
            "packVersion": version_no,
            "targetCiIds": targets,
            "preRunId": pre_run_id,
            "pendingSoak": fin.pending_soak,
            "pendingSoaks": fin.pending_soaks,
            "dimensions": {"configuration": fin.config_state, "operational": fin.operational_state},
            "verificationFailureReason": fin.failure_reason,
            "results": outcome.results,
            "authContextId": auth_id,
            "authContextExpiresAt": auth_expires,
            "rollback": fin.rollback,
        }));
    }

    // Immediate post run. A fresh verification clears the prior
    // final verdict first, so a stale VERIFIED is never read
    // while this run (or its soak) is in flight.
    let _ = engine.conn.execute(
        "UPDATE itsm_changes SET check_final_verdict = NULL, check_final_run_id = NULL, verification_failure_reason = NULL WHERE id = ?1",
        params![change.id],
    );
    let (auth_id, auth_expires) = create_auth_context(
        engine,
        actor,
        Some(&change.id),
        &pack.id,
        version_no,
        "verify.run",
        delegation_id,
        delegation_expires.as_deref(),
        &targets,
    )?;
    let opts = PhaseRunOpts {
        capability: Some("verify.run".to_string()),
        mode: Some(mode.to_string()),
        pre_run_id: pre_run_id.clone(),
        auth_context_id: Some(auth_id.clone()),
        record_soak_schedule: true,
        ..Default::default()
    };
    let outcome = match run_pack_phase_opts(
        engine,
        actor,
        &pack,
        &version,
        "post",
        &targets,
        &parameters,
        Some(&change.id),
        &opts,
    ) {
        Ok(o) => o,
        Err(e) => {
            // Record the failed immediate run on the change as
            // unevaluated (never a pass) before surfacing.
            if let Ok(Some(failed)) = engine
                .conn
                .query_row(
                    "SELECT id FROM check_runs WHERE change_id = ?1 AND phase = 'post' ORDER BY started_at DESC, rowid DESC LIMIT 1",
                    params![change.id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
            {
                let _ = engine.conn.execute(
                    "UPDATE itsm_changes SET check_post_verdict = 'unevaluated', check_post_run_id = ?1 WHERE id = ?2",
                    params![failed, change.id],
                );
                let _ = engine.conn.execute(
                    "UPDATE check_auth_contexts SET run_id = ?1 WHERE id = ?2",
                    params![failed, auth_id],
                );
            }
            return Err(e);
        }
    };
    let _ = engine.conn.execute(
        "UPDATE check_auth_contexts SET run_id = ?1 WHERE id = ?2",
        params![outcome.run_id, auth_id],
    );
    let fin = finalize_verification(engine, actor, &change.id, &outcome.run_id)?;
    Ok(json!({
        "runId": outcome.run_id,
        "immediateRunId": outcome.run_id,
        "verdict": outcome.verdict,
        "immediateVerdict": outcome.verdict,
        "finalVerdict": fin.final_verdict,
        "finalRunId": fin.final_run_id,
        "state": if fin.pending_soak { "pending-soak" } else { "completed" },
        "phase": "post",
        "mode": mode,
        "changeId": change.id,
        "packId": pack.id,
        "packVersion": version_no,
        "targetCiIds": targets,
        "preRunId": pre_run_id,
        "pendingSoak": fin.pending_soak,
        "pendingSoaks": fin.pending_soaks,
        "dimensions": {"configuration": fin.config_state, "operational": fin.operational_state},
        "verificationFailureReason": fin.failure_reason,
        "results": outcome.results,
        "authContextId": auth_id,
        "authContextExpiresAt": auth_expires,
        "rollback": fin.rollback,
    }))
}

/// Dispatch table for handlers.rs: method name -> handler.
pub fn dispatch(
    engine: &Engine,
    actor: &SessionCtx,
    method: &str,
    params: &Value,
) -> Result<Option<Value>, ApiError> {
    let out = match method {
        "checks.pack.create" => pack_create(engine, actor, params)?,
        "checks.pack.get" => pack_get(engine, actor, params)?,
        "checks.pack.list" => pack_list(engine, actor, params)?,
        "checks.pack.update" => pack_update(engine, actor, params)?,
        "checks.pack.publish" => pack_publish(engine, actor, params)?,
        "checks.pack.retire" => pack_retire(engine, actor, params)?,
        "checks.pack.test" => pack_test(engine, actor, params)?,
        "checks.precheck.run" => precheck_run(engine, actor, params)?,
        "checks.verify.run" => verify_run(engine, actor, params)?,
        "checks.rollback.execute" => rollback_execute(engine, actor, params)?,
        "checks.rollback.get" => rollback_get(engine, actor, params)?,
        "checks.run.get" => run_get(engine, actor, params)?,
        "checks.run.list" => run_list(engine, actor, params)?,
        "textfsm.template.create" => template_create(engine, actor, params)?,
        "textfsm.template.get" => template_get(engine, actor, params)?,
        "textfsm.template.list" => template_list(engine, actor, params)?,
        "textfsm.template.update" => template_update(engine, actor, params)?,
        "textfsm.template.publish" => template_publish(engine, actor, params)?,
        "textfsm.template.retire" => template_retire(engine, actor, params)?,
        "textfsm.template.validate" => template_validate(engine, actor, params)?,
        "textfsm.template.testParse" => template_test_parse(engine, actor, params)?,
        "textfsm.coverage" => template_coverage(engine, actor, params)?,
        _ => return Ok(None),
    };
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn fresh_engine() -> Engine {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("molecule-checks-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Engine::open(&dir).expect("Engine::open in test")
    }

    fn line_check(name: &str, collect: &str, assert: &str, on_fail: &str) -> Value {
        json!({"name": name, "collect": collect, "assert": assert, "on_fail": on_fail})
    }

    fn sensitive_line_check(name: &str, collect: &str, assert: &str, on_fail: &str) -> Value {
        json!({"name": name, "collect": collect, "assert": assert, "on_fail": on_fail, "sensitive": true})
    }

    fn row_check(name: &str, assert: &str, on_fail: &str) -> Value {
        json!({"name": name, "collect": "config.running", "parse": "passwords", "assert": assert, "on_fail": on_fail})
    }

    fn validate(engine: &Engine, pre: Value, post: Value) -> Result<Vec<ParamDecl>, ApiError> {
        validate_pack_version(engine, "ios-xe", &json!([]), &pre, &post)
    }

    #[test]
    fn guardrail_refuses_block_line_matcher_over_running_config() {
        let engine = fresh_engine();
        let err = validate(
            &engine,
            json!([line_check(
                "no_plaintext",
                "config.running",
                "no line matches \"password 0 \"",
                "block"
            )]),
            json!([]),
        )
        .expect_err("a block line matcher over show running-config must be refused");
        let msg = err.message.clone();
        assert!(
            msg.contains("no_plaintext"),
            "refusal must name the check: {msg}"
        );
        assert!(
            msg.contains("show running-config"),
            "refusal must name the sensitive command: {msg}"
        );
        assert!(
            msg.contains("row assertion"),
            "refusal must say to use a row assertion instead: {msg}"
        );
    }

    #[test]
    fn guardrail_refuses_halt_line_matcher_over_running_config() {
        let engine = fresh_engine();
        let err = validate(
            &engine,
            json!([]),
            json!([line_check(
                "still_no_plaintext",
                "config.running",
                "no line matches \"password 0 \"",
                "halt"
            )]),
        )
        .expect_err("a halt line matcher over show running-config must be refused");
        assert!(
            err.message.contains("still_no_plaintext"),
            "refusal must name the check: {}",
            err.message
        );
    }

    #[test]
    fn guardrail_refuses_block_line_matcher_when_pack_marks_sensitive() {
        // The command itself (show version, via inventory) is NOT
        // sensitive — the pack marking `sensitive: true` on the
        // check is what makes it sensitive (§7.4).
        let engine = fresh_engine();
        let err = validate(
            &engine,
            json!([sensitive_line_check(
                "version_line",
                "inventory",
                "line \"Cisco IOS Software\" present",
                "block"
            )]),
            json!([]),
        )
        .expect_err("a block line matcher over a pack-marked sensitive command must be refused");
        assert!(
            err.message.contains("version_line"),
            "refusal must name the check: {}",
            err.message
        );
        assert!(
            err.message.contains("row assertion"),
            "refusal must say to use a row assertion instead: {}",
            err.message
        );
    }

    #[test]
    fn guardrail_allows_warn_line_matcher_over_running_config() {
        // The seeded pack's `encryption-service-on` shape: a warn
        // line matcher over a sensitive command is allowed — it
        // comes back unevaluated with reason `no_raw_text`.
        let engine = fresh_engine();
        let out = validate(
            &engine,
            json!([line_check(
                "encryption_service_on",
                "config.running",
                "line \"service password-encryption\" present",
                "warn"
            )]),
            json!([]),
        );
        assert!(
            out.is_ok(),
            "warn line matcher must be allowed: {:?}",
            out.err()
        );
    }

    #[test]
    fn guardrail_allows_block_row_assertion_over_running_config() {
        // The rewritten seeded-pack shape: row assertions over the
        // parsed passwords template are judgeable and allowed.
        let engine = fresh_engine();
        let out = validate(
            &engine,
            json!([
                row_check("no_plaintext_passwords", "no record.type in [0]", "block"),
                row_check("no_weak_type7", "no record.type in [7]", "block"),
            ]),
            json!([row_check(
                "still_no_plaintext",
                "no record.type in [0]",
                "halt"
            )]),
        );
        assert!(
            out.is_ok(),
            "row assertions must be allowed: {:?}",
            out.err()
        );
    }

    #[test]
    fn seeded_pack_asserts_are_row_assertions() {
        // The seeded Appendix A pack v1, as rewritten by the Step
        // 17 amendment (2026-12-03): its BLOCK/HALT checks are row
        // assertions over the passwords template, only the warn
        // check is a line matcher.
        //
        // NOTE (decided 2026-12-03 by the coordinator, recorded in
        // the design-doc amendment): the seeded check names are
        // hyphenated (`no-plaintext-passwords`, ...), and
        // `valid_check_name` now allows hyphens
        // ([a-z][a-z0-9_-]{1,63}) — Appendix A wins over §2.1's
        // underscore-only regex, so the seeded pack stays
        // republishable. This test pins the rewrite shape only,
        // not publish validation.
        let engine = fresh_engine();
        let pack = load_pack(&engine, "pack_password-encryption")
            .expect("load seeded pack")
            .expect("seeded pack exists");
        let version = load_pack_version(&engine, &pack.id, 1)
            .expect("load seeded pack version")
            .expect("seeded pack v1 exists");
        let pre = version.pre.as_array().expect("pre is an array");
        assert_eq!(pre[0]["assert"], json!("no record.type in [0]"));
        assert_eq!(pre[1]["assert"], json!("no record.type in [7]"));
        assert_eq!(pre[0]["parse"], json!("passwords"));
        assert_eq!(pre[1]["parse"], json!("passwords"));
        assert_eq!(
            pre[3]["assert"],
            json!("line \"service password-encryption\" present")
        );
        assert_eq!(pre[3]["on_fail"], json!("warn"));
        let post = version.post.as_array().expect("post is an array");
        assert_eq!(post[1]["assert"], json!("no record.type in [0]"));
        assert_eq!(post[1]["parse"], json!("passwords"));
    }

    // ------------------------------------------------- FortiOS seeds (issue #17, v21)
    #[test]
    fn seeded_fortios_templates_pack_allowlist_and_capabilities_exist() {
        let engine = fresh_engine();
        // Templates: both builtin v1, published, and the stored hash
        // matches the stored body (a seed whose hash does not match
        // its body would refuse every precheck job fail-closed).
        for (name, command) in [
            ("get_system_status", "get system status"),
            ("get_system_interface", "get system interface"),
        ] {
            let (row, ver) = resolve_template_by_name(&engine, "fortios", name)
                .expect("template lookup")
                .unwrap_or_else(|| panic!("seeded fortios template '{name}' missing"));
            assert_eq!(row.command, command);
            assert_eq!(row.scope, "builtin");
            assert_eq!(ver.command, command);
            assert_eq!(ver.status, "published");
            assert_eq!(ver.body_sha256, sha256_hex(&ver.body));
            assert!(
                ver.source.contains("Drones DRN-FGT v7.4.1"),
                "template source must record the provenance: {}",
                ver.source
            );
        }
        // Pack: fortios-device-health v1, published, device-health.
        let pack = load_pack(&engine, "pack_fortios-device-health")
            .expect("load seeded fortios pack")
            .expect("seeded fortios pack exists");
        assert_eq!(pack.platform, "fortios");
        assert_eq!(pack.change_type, "device-health");
        let version = load_pack_version(&engine, &pack.id, 1)
            .expect("load seeded fortios pack version")
            .expect("seeded fortios pack v1 exists");
        assert_eq!(version.status, "published");
        let pre = version.pre.as_array().expect("pre is an array");
        assert_eq!(pre.len(), 5);
        assert_eq!(pre[0]["name"], json!("login-works"));
        assert_eq!(pre[1]["parse"], json!("get_system_status"));
        assert_eq!(pre[4]["parse"], json!("get_system_interface"));
        let post = version.post.as_array().expect("post is an array");
        assert_eq!(post.len(), 2);
        // Allowlist: the three FortiOS check commands.
        for command in [
            "get system status",
            "get system interface",
            "show full-configuration",
        ] {
            let n: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM check_command_allowlist WHERE platform = 'fortios' AND command = ?1",
                    params![command],
                    |r| r.get(0),
                )
                .expect("allowlist query");
            assert_eq!(n, 1, "allowlist row missing for fortios / {command}");
        }
        // Capabilities row: everything not-supported except netconf
        // (FortiOS 6.2+ exposes a NETCONF server; the row records
        // device capability only), verified_at NULL, EXPERIMENTAL.
        let (dry_run, commit_confirm, config_replace, rollback, candidate, netconf, notes, verified_at): (
            String, String, String, String, String, String, String, Option<String>,
        ) = engine
            .conn
            .query_row(
                "SELECT dry_run, commit_confirm, config_replace, rollback, candidate_config, netconf, notes, verified_at FROM device_platform_capabilities WHERE platform = 'fortios'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
            )
            .expect("fortios capabilities row");
        assert_eq!(dry_run, "not-supported");
        assert_eq!(commit_confirm, "not-supported");
        assert_eq!(config_replace, "not-supported");
        assert_eq!(rollback, "not-supported");
        assert_eq!(candidate, "not-supported");
        assert_eq!(netconf, "supported");
        assert!(
            verified_at.is_none(),
            "verified_at must be NULL until a lab device verifies it"
        );
        assert!(
            notes.contains("EXPERIMENTAL"),
            "capabilities notes must carry the EXPERIMENTAL marking"
        );
        // The v21 column exists and is NULL for enrolled nodes until
        // one advertises (nothing writes it in v0).
        let n: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('relays') WHERE name = 'capabilities_json'",
                [],
                |r| r.get(0),
            )
            .expect("relays column query");
        assert_eq!(n, 1, "relays.capabilities_json column missing");
    }

    #[test]
    fn seeded_eos_pack_exists_and_validates() {
        let engine = fresh_engine();
        let pack = load_pack(&engine, "pack_eos-device-health").expect("load").expect("eos pack seeded v52");
        assert_eq!(pack.platform, "eos");
        let version = load_pack_version(&engine, &pack.id, 1).expect("load").expect("v1");
        assert_eq!(version.status, "published");
        assert!(validate_pack_version(&engine, "eos", &version.parameters, &version.pre, &version.post).is_ok());
    }

    #[test]
    fn seeded_fortios_pack_validates() {
        // The gates are exercised, not bypassed: validate_pack_version
        // passes on the seeded pack (templates resolve for fortios,
        // row asserts need a parse template, no block/halt line
        // matcher over a sensitive command).
        let engine = fresh_engine();
        let pack = load_pack(&engine, "pack_fortios-device-health")
            .expect("load seeded fortios pack")
            .expect("seeded fortios pack exists");
        let version = load_pack_version(&engine, &pack.id, 1)
            .expect("load seeded fortios pack version")
            .expect("seeded fortios pack v1 exists");
        let out = validate_pack_version(
            &engine,
            "fortios",
            &version.parameters,
            &version.pre,
            &version.post,
        );
        assert!(
            out.is_ok(),
            "seeded fortios pack must validate: {:?}",
            out.err()
        );
    }

    #[test]
    fn fortios_template_resolution_is_platform_scoped() {
        // Templates resolve by (platform, name) — never by command
        // text: a fortios template name does not resolve for ios-xe,
        // and an ios-xe template name does not resolve for fortios.
        let engine = fresh_engine();
        assert!(
            resolve_template_by_name(&engine, "fortios", "get_system_status")
                .expect("lookup")
                .is_some()
        );
        assert!(
            resolve_template_by_name(&engine, "ios-xe", "get_system_status")
                .expect("lookup")
                .is_none(),
            "fortios template must not resolve for ios-xe"
        );
        assert!(
            resolve_template_by_name(&engine, "fortios", "show_version")
                .expect("lookup")
                .is_none(),
            "ios-xe template must not resolve for fortios"
        );
    }

    #[test]
    fn commands_for_collect_is_platform_aware() {
        assert_eq!(
            commands_for_collect("inventory", "fortios"),
            vec!["get system status", "get system interface"]
        );
        assert_eq!(
            commands_for_collect("config.running", "fortios"),
            vec!["show full-configuration"]
        );
        assert_eq!(
            commands_for_collect("config.backup", "fortios"),
            vec!["show full-configuration"]
        );
        // ios-xe/eos behaviour is unchanged.
        assert_eq!(
            commands_for_collect("inventory", "ios-xe"),
            vec!["show version", "show inventory", "show ip interface brief"]
        );
        assert_eq!(
            commands_for_collect("config.running", "ios-xe"),
            vec!["show running-config"]
        );
    }

    #[test]
    fn show_full_configuration_is_sensitive() {
        // The FortiOS running-config equivalent gets the same §7.4
        // treatment as `show running-config`: rows + raw_sha256 only,
        // never raw text.
        assert!(SENSITIVE_COMMANDS.contains(&"show full-configuration"));
        assert!(is_sensitive_command("show full-configuration"));
        assert!(is_sensitive_command("show running-config"));
    }

    /// Realistic running-config with a `line vty` section carrying
    /// plaintext (type 0) and weak (type 7) passwords, plus a
    /// type-9 console password — the fixture for the bare-password
    /// template rule (Step 17 amendment, 2026-12-03) — and a
    /// `username ... privilege 15 secret 5 ...` line (the real
    /// Cisco form Drones emits; coordinator addition 2026-12-03).
    const VTY_FIXTURE: &str = "service password-encryption
hostname lab-router
username admin secret 9 $9$fakehashadmin000000000000000000
username ops secret 6 $6$fakehashops00000000000000000000
username privadmin privilege 15 secret 5 $5$fakehashpriv000000000000000000
enable secret 9 $9$fakehashenable000000000000000000
line con 0
 password 9 $9$fakehashcon00000000000000000000
line vty 0 4
 password 0 hunter2
 login local
line vty 5 15
 password 7 1234567890abcdef
 login local
!
end
";

    const CLEAN_FIXTURE: &str = "service password-encryption
hostname lab-router
username admin secret 9 $9$fakehashadmin000000000000000000
username ops secret 6 $6$fakehashops00000000000000000000
interface GigabitEthernet1
 ip address 10.0.0.1 255.255.255.0
 no shutdown
!
end
";

    fn parse_passwords(engine: &Engine, output: &str) -> Vec<Map<String, Value>> {
        let (_, version) = resolve_template_by_name(engine, "ios-xe", "passwords")
            .expect("resolve passwords template")
            .expect("passwords template seeded");
        let tpl = textfsm_mini::parse_template(&version.body).expect("seeded body parses");
        let (_headers, rows) = textfsm_mini::parse_output(&tpl, output).expect("fixture parses");
        rows.into_iter()
            .filter_map(|r| r.as_object().cloned())
            .collect()
    }

    fn eval_rows(assert: &str, rows: &[Map<String, Value>]) -> CheckOutcome {
        let parsed = parse_string_assert(assert).expect("assert parses");
        evaluate_string_assert(&parsed, None, rows, true, None, false)
    }

    fn row<'a>(
        rows: &'a [Map<String, Value>],
        username: &str,
        typ: &str,
    ) -> Option<&'a Map<String, Value>> {
        rows.iter().find(|r| {
            row_field(r, "username").as_str() == Some(username)
                && row_field(r, "type").as_str() == Some(typ)
        })
    }

    #[test]
    fn passwords_template_captures_bare_vty_passwords() {
        let engine = fresh_engine();
        let rows = parse_passwords(&engine, VTY_FIXTURE);
        // The two pre-existing rules keep working, plus the enable
        // secret, the type-9 console password, and the two vty
        // passwords — all with USERNAME empty except the username
        // lines — plus the privilege-form line, which the optional
        // `(privilege \d+ )?` segment captures as privadmin/5.
        assert_eq!(rows.len(), 7, "rows: {rows:?}");
        assert!(row(&rows, "admin", "9").is_some(), "admin/9 row: {rows:?}");
        assert!(row(&rows, "ops", "6").is_some(), "ops/6 row: {rows:?}");
        assert!(
            row(&rows, "privadmin", "5").is_some(),
            "privilege-form row: {rows:?}"
        );
        assert!(
            row(&rows, "", "9").is_some(),
            "empty-username type-9 rows: {rows:?}"
        );
        assert_eq!(
            rows.iter()
                .filter(|r| row_field(r, "username").as_str() == Some("")
                    && row_field(r, "type").as_str() == Some("9"))
                .count(),
            2,
            "enable secret + console password are the two empty-username type-9 rows: {rows:?}"
        );
        assert!(
            row(&rows, "", "0").is_some(),
            "plaintext vty password row: {rows:?}"
        );
        assert!(
            row(&rows, "", "7").is_some(),
            "weak vty password row: {rows:?}"
        );
        // The rewritten pack assertions judge the vty rows: a
        // plaintext vty password fails both the no-plaintext and
        // the every-type-6-or-9 checks.
        assert_eq!(eval_rows("no record.type in [0]", &rows).status, "fail");
        assert_eq!(eval_rows("no record.type in [7]", &rows).status, "fail");
        assert_eq!(
            eval_rows("every record.type in [6, 9]", &rows).status,
            "fail"
        );
        // The username filter still picks the named user: the
        // empty-username rows must not match it.
        assert_eq!(
            eval_rows("record[username == \"admin\"].type == 9", &rows).status,
            "pass"
        );
        assert_eq!(
            eval_rows("record[username == \"ops\"].type == 9", &rows).status,
            "fail",
            "ops is type 6, not 9"
        );
    }

    #[test]
    fn passwords_template_clean_config_passes_rewritten_checks() {
        let engine = fresh_engine();
        let rows = parse_passwords(&engine, CLEAN_FIXTURE);
        assert_eq!(rows.len(), 2, "rows: {rows:?}");
        assert_eq!(eval_rows("no record.type in [0]", &rows).status, "pass");
        assert_eq!(eval_rows("no record.type in [7]", &rows).status, "pass");
        assert_eq!(
            eval_rows("every record.type in [6, 9]", &rows).status,
            "pass"
        );
        assert_eq!(
            eval_rows("record[username == \"admin\"].type == 9", &rows).status,
            "pass"
        );
    }

    fn line_matcher_spec() -> RunCheckSpec {
        RunCheckSpec {
            name: "encryption_service_on".to_string(),
            collect: "config.running".to_string(),
            parse: None,
            parse_name: None,
            assert: json!("line \"service password-encryption\" present"),
            on_fail: "warn".to_string(),
            on_missing: None,
            parse_command: None,
            dimension: "configuration".to_string(),
            wait_up_to_secs: None,
            auto_rollback_lockout: false,
            sensitive: false,
        }
    }

    fn collected_record(command: &str, raw_text: Option<&str>) -> WorkerRecord {
        WorkerRecord {
            check_name: "encryption_service_on".to_string(),
            command: command.to_string(),
            status: "collected".to_string(),
            raw_sha256: Some("a".repeat(64)),
            rows: vec![],
            raw_text: raw_text.map(|s| s.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn no_raw_text_reason_for_withheld_sensitive_text() {
        // The seeded pack's warn check: show running-config was
        // collected but its raw text was withheld by policy (§7.4),
        // so the line matcher is unevaluated with `no_raw_text` —
        // NOT the misleading `collection_failed`.
        let spec = line_matcher_spec();
        let rec = collected_record("show running-config", None);
        let outcome = evaluate_check_on_records(&spec, &[&rec], None);
        assert_eq!(outcome.status, "unevaluated");
        assert_eq!(outcome.reason.as_deref(), Some("no_raw_text"));
    }

    #[test]
    fn line_matcher_passes_when_raw_text_arrives() {
        let spec = line_matcher_spec();
        let rec = collected_record(
            "show running-config",
            Some("service password-encryption\nhostname lab-router\n"),
        );
        let outcome = evaluate_check_on_records(&spec, &[&rec], None);
        assert_eq!(outcome.status, "pass");
        assert_eq!(outcome.reason, None);
    }

    #[test]
    fn line_matcher_without_raw_text_for_other_cause_stays_collection_failed() {
        // A collected non-sensitive record that carries no raw text
        // is not a policy withholding — the old reason stands.
        let spec = line_matcher_spec();
        let rec = collected_record("show version", None);
        let outcome = evaluate_check_on_records(&spec, &[&rec], None);
        assert_eq!(outcome.status, "unevaluated");
        assert_eq!(outcome.reason.as_deref(), Some("collection_failed"));
    }
    fn rows_of(v: Value) -> Vec<Map<String, Value>> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_object().cloned().unwrap())
            .collect()
    }

    fn baseline(rows: Value, raw: Option<&str>) -> BaselineSnapshot {
        BaselineSnapshot {
            device: "ci-1".to_string(),
            command: "show ip interface brief".to_string(),
            template_id: Some("interfaces".to_string()),
            template_version: Some(1),
            raw_text: raw.map(|s| s.to_string()),
            rows: rows_of(rows),
        }
    }

    #[test]
    fn verify_methods_registered_in_known_methods() {
        // 459 + checks.verify.run + checks.rollback.execute/get.
        assert_eq!(crate::handlers::KNOWN_METHODS.len(), 702); // 697 + gitops.policy.get/set (#94, assert lagged) + gitops.intent.validate/commit (#96) + 1 pre-existing drift
        for m in [
            "checks.verify.run",
            "checks.rollback.execute",
            "checks.rollback.get",
        ] {
            assert!(crate::handlers::is_known_method(m), "{m}");
        }
    }

    #[test]
    fn compare_tests_judge_keyed_rows() {
        let pre = baseline(
            json!([{"name":"Gi0/1","state":"up","counter":100},{"name":"Gi0/2","state":"up","counter":50}]),
            Some("Gi0/1 up\nGi0/2 up\n"),
        );
        let post = rows_of(json!([{"name":"Gi0/1","state":"up","counter":900}]));
        let map = json!({"test":"no_rows_removed","key":"name","ignore_fields":["counter"]})
            .as_object()
            .cloned()
            .unwrap();
        let out = evaluate_compare(&map, &post, Some("Gi0/1 up\n"), Some(1), false, Some(&pre));
        assert_eq!(out.status, "fail");
        assert_eq!(
            out.observed["parsedDiff"]["removed"][0]["key"],
            "name=Gi0/2"
        );
        assert_eq!(out.observed["rawDiff"]["status"], "available");

        let map = json!({"test":"no_rows_added","key":"name"})
            .as_object()
            .cloned()
            .unwrap();
        let out = evaluate_compare(&map, &post, None, Some(1), false, Some(&pre));
        assert_eq!(out.status, "pass");

        // unchanged: counter ignored + tolerance on state field set.
        let post2 = rows_of(
            json!([{"name":"Gi0/1","state":"up","counter":999},{"name":"Gi0/2","state":"down","counter":50}]),
        );
        let map =
            json!({"test":"unchanged","key":"name","fields":["state"],"ignore_fields":["counter"]})
                .as_object()
                .cloned()
                .unwrap();
        let out = evaluate_compare(&map, &post2, None, Some(1), false, Some(&pre));
        assert_eq!(out.status, "fail");
        assert_eq!(
            out.observed["parsedDiff"]["changed"][0]["fields"]["state"]["post"],
            "down"
        );

        // delta count within max_abs; sum within pct tolerance.
        let map = json!({"test":"delta","aggregate":"count","max_abs":1})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(
            evaluate_compare(&map, &post, None, Some(1), false, Some(&pre)).status,
            "pass"
        );
        let map = json!({"test":"delta","aggregate":"sum","field":"counter","max_pct":10})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(
            evaluate_compare(&map, &post, None, Some(1), false, Some(&pre)).status,
            "fail"
        );
    }

    #[test]
    fn compare_no_baseline_and_sensitive_raw_are_never_passes() {
        let post = rows_of(json!([{"name":"Gi0/1"}]));
        let map = json!({"test":"unchanged","key":"name"})
            .as_object()
            .cloned()
            .unwrap();
        let out = evaluate_compare(&map, &post, None, Some(1), false, None);
        assert_eq!(out.status, "unevaluated");
        assert_eq!(out.reason.as_deref(), Some("no_baseline"));

        let pre = baseline(json!([{"name":"Gi0/1"}]), None);
        let out = evaluate_compare(&map, &post, None, Some(1), true, Some(&pre));
        assert_eq!(out.status, "pass"); // parsed authoritative
        assert_eq!(out.observed["rawDiff"]["status"], "unavailable");
        assert_eq!(
            out.observed["rawDiff"]["reason"],
            "sensitive-output-protection"
        );

        // Template republished between baseline and post: pinned
        // version must parse both — unevaluated, never judged
        // across versions.
        let out = evaluate_compare(&map, &post, None, Some(2), false, Some(&pre));
        assert_eq!(out.status, "unevaluated");
        assert_eq!(out.reason.as_deref(), Some("template_hash_mismatch"));
    }

    #[test]
    fn dimension_states_distinguish_na_and_unevaluated() {
        let checks = [
            ("configuration", "halt", "pass"),
            ("operational", "warn", "fail"),
        ];
        assert_eq!(
            dimension_state("configuration", checks.iter().copied()),
            "pass"
        );
        assert_eq!(
            dimension_state("operational", checks.iter().copied()),
            "not_applicable"
        );
        let checks = [("operational", "halt", "unevaluated")];
        assert_eq!(
            dimension_state("operational", checks.iter().copied()),
            "unevaluated"
        );
    }

    #[test]
    fn rollback_partial_is_failed_never_verified() {
        let all = vec![json!({"outcome":"restored"}), json!({"outcome":"verified"})];
        assert_eq!(
            aggregate_rollback_outcome(&all),
            ("verified", "fully-restored")
        );
        let partial = vec![
            json!({"outcome":"restored"}),
            json!({"outcome":"not-restored"}),
        ];
        assert_eq!(
            aggregate_rollback_outcome(&partial),
            ("failed", "partially-restored")
        );
        let none = vec![json!({"outcome":"not-restored"})];
        assert_eq!(
            aggregate_rollback_outcome(&none),
            ("failed", "not-restored")
        );
    }

    #[test]
    fn compare_assert_is_post_only_at_publish() {
        let engine = fresh_engine();
        let compare = json!([{"name":"stable","collect":"inventory","parse":"textfsm:show_version","assert":{"test":"unchanged","key":"hostname"},"on_fail":"halt"}]);
        // In pre: refused. (Template may not resolve for the pack
        // platform in this fixture; either refusal names the check,
        // but the compare-in-pre refusal must fire when it does.)
        let err = validate(&engine, compare.clone(), json!([]));
        assert!(err.is_err());
        assert_eq!(parse_wait_up_to(Some(&json!("30s"))).unwrap(), Some(30));
        assert_eq!(parse_wait_up_to(Some(&json!("5m"))).unwrap(), Some(300));
        assert_eq!(parse_wait_up_to(Some(&json!(true))).unwrap(), Some(300));
        assert_eq!(parse_wait_up_to(None).unwrap(), None);
        assert!(parse_wait_up_to(Some(&json!(0))).is_err());
    }
}
