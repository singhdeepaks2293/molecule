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
//! What this module does NOT build (Step 18 / out of scope):
//! `verify.run`, the compare tests (`no_rows_removed`,
//! `no_rows_added`, `unchanged`, `delta`), soak re-runs, Jinja2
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
/// Step 18 events: registered in migration v19, NOT emitted in
/// Step 17 (verify.run / rollback do not exist yet).
#[allow(dead_code)]
pub const CHECKS_VERIFICATION_FAILED: &str = "molecule.checks.verification_failed";
pub const CHECKS_CHECK_UNEVALUATED: &str = "molecule.checks.check_unevaluated";
#[allow(dead_code)]
pub const CHECKS_ROLLBACK_OFFERED: &str = "molecule.checks.rollback_offered";
#[allow(dead_code)]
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

/// Validate one assert value (string DSL or JSON test-type form).
/// String asserts must parse; object asserts must name a
/// single-snapshot test (§3.2) — compare tests are Step 18 and are
/// refused here, not silently built.
fn validate_assert(check_name: &str, assert: &Value, parse: &str) -> Result<(), ApiError> {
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
                    return Err(ApiError::validation(format!(
                        "Check '{check_name}': compare test '{test}' is Step 18 (verify.run) — not built in Step 17"
                    )));
                }
                other => {
                    return Err(ApiError::validation(format!(
                        "Check '{check_name}': unknown assert test '{other}' (row_exists, no_rows, all_rows, count, field_range)"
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
            validate_assert(&name, assert, &parse)?;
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
struct CheckOutcome {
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
        });
    }
    out
}

/// One substituted check spec for a run (parameters already
/// substituted; the worker receives `parameters: {}`).
#[derive(Debug, Clone)]
struct RunCheckSpec {
    name: String,
    collect: String,
    parse: Option<String>,
    parse_name: Option<String>,
    assert: Value,
    on_fail: String,
    on_missing: Option<String>,
    parse_command: Option<String>,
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
        });
    }
    Ok(specs)
}

/// The templates[] envelope payload for one target's resolution:
/// one entry per distinct (command, parse name). `templateId` is
/// the parse NAME (the worker matches (command, templateId ==
/// parse name)); the row UUID is never sent.
fn templates_envelope_for_target(
    engine: &Engine,
    pack: &PackRow,
    specs: &[RunCheckSpec],
    ci_id: &str,
    group_id: Option<&str>,
) -> Result<Vec<Value>, ApiError> {
    let mut entries: Vec<Value> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for spec in specs {
        let Some(pname) = &spec.parse_name else {
            continue;
        };
        let Some((_, version)) =
            resolve_template_by_name_scoped(engine, &pack.platform, pname, Some(ci_id), group_id)?
        else {
            continue;
        };
        let key = (version.command.clone(), pname.clone());
        if !seen.insert(key) {
            continue;
        }
        entries.push(json!({
            "command": version.command,
            "templateId": pname,
            "templateVersion": version.version,
            "templateSha256": version.body_sha256,
            "body": version.body,
            "sensitive": is_sensitive_command(&version.command),
        }));
    }
    Ok(entries)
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
pub(crate) struct PhaseRunOutcome {
    pub(crate) run_id: String,
    pub(crate) verdict: String,
    pub(crate) results: Vec<Value>,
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
    if target_ci_ids.is_empty() || target_ci_ids.len() > 20 {
        return Err(ApiError::validation(
            "precheck.run needs 1–20 target CIs".to_string(),
        ));
    }
    // `test` runs the PRE phase (checks.pack.test is the pre-phase
    // trial run against a lab CI); `post` runs the post phase.
    let phase_checks: Vec<Value> = if phase == "pre" || phase == "test" {
        version.pre.as_array().cloned().unwrap_or_default()
    } else {
        version.post.as_array().cloned().unwrap_or_default()
    };
    let decls = validate_parameters(&version.parameters)?;
    let param_values = validate_run_parameters(&decls, supplied_parameters)?;
    // Targets exist and run the pack's platform.
    let mut target_groups: Vec<(String, Option<String>)> = Vec::new();
    for ci in target_ci_ids {
        let platform = ci_platform(engine, ci)?.ok_or_else(|| {
            ApiError::validation(format!(
                "Target CI {ci} has no recorded platform (inventory.collect has never run for it); precheck.run needs a known platform"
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
        "INSERT INTO check_runs(id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at) VALUES (?1, ?2, ?3, ?4, ?5, 'running', NULL, ?6, NULL)",
        params![run_id, change_id, pack.id, version.version, phase, now],
    ).map_err(ApiError::from)?;
    emit(
        engine,
        CHECKS_RUN_STARTED,
        "check_run",
        &run_id,
        &pack.id,
        actor,
        json!({"packId": pack.id, "packVersion": version.version, "phase": phase, "changeId": change_id}),
    )?;

    // Build per-target specs + group targets by their resolved
    // templates[] payload (one job per distinct payload).
    let mut job_groups: HashMap<String, (Vec<Value>, Vec<String>)> = HashMap::new();
    let mut specs_by_target: HashMap<String, Vec<RunCheckSpec>> = HashMap::new();
    for (ci, group) in &target_groups {
        let specs = build_run_specs(
            engine,
            pack,
            &phase_checks,
            &param_values,
            ci,
            group.as_deref(),
        )?;
        let templates = templates_envelope_for_target(engine, pack, &specs, ci, group.as_deref())?;
        let key = serde_json::to_string(&templates).unwrap_or_default();
        job_groups
            .entry(key)
            .or_insert_with(|| (templates, Vec::new()))
            .1
            .push(ci.clone());
        specs_by_target.insert(ci.clone(), specs);
    }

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
            capability: "precheck.run".to_string(),
            target_ci_ids: cis.clone(),
            endpoint_id: None,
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
            "checks.precheck.run_failed",
            &run_id,
            &format!("precheck dispatch failed ({kind}/{code})"),
        );
        return Err(ApiError::validation(format!(
            "precheck.run could not dispatch: {kind}/{code} (the run {run_id} is recorded as failed/unevaluated)"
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
            let outcome = evaluate_check_on_records(target_spec, &check_records);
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
        let result_id = new_id("chk_res");
        engine.conn.execute(
            "INSERT INTO check_results(id, run_id, check_name, status, reason, expected_json, observed_json, evidence_ids_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![result_id, run_id, spec.name, status, reason, serde_json::to_string(&expected).unwrap_or_default(), serde_json::to_string(&observed).unwrap_or_default(), serde_json::to_string(&evidence_ids).unwrap_or_default()],
        ).map_err(ApiError::from)?;
        let mut entry = json!({
            "checkName": spec.name,
            "status": status,
            "expected": expected,
            "observed": observed,
            "evidenceIds": evidence_ids,
        });
        if let Some(r) = reason {
            entry["reason"] = json!(r);
        }
        results.push(entry);
    }

    engine
        .conn
        .execute(
            "UPDATE check_runs SET state = 'completed', verdict = ?1, finished_at = ?2 WHERE id = ?3",
            params![verdict, now_str(), run_id],
        )
        .map_err(ApiError::from)?;
    emit(
        engine,
        CHECKS_RUN_COMPLETED,
        "check_run",
        &run_id,
        &pack.id,
        actor,
        json!({"packId": pack.id, "packVersion": version.version, "phase": phase, "verdict": verdict, "changeId": change_id}),
    )?;
    if let Some(change_id) = change_id {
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
        "checks.precheck.run",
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
fn evaluate_check_on_records(spec: &RunCheckSpec, records: &[&WorkerRecord]) -> CheckOutcome {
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
    let outcome = run_pack_phase(
        engine,
        actor,
        &pack,
        &version,
        "pre",
        &targets,
        &parameters,
        change_id,
    )?;
    Ok(json!({
        "runId": outcome.run_id,
        "verdict": outcome.verdict,
        "results": outcome.results,
    }))
}

fn run_json(engine: &Engine, run_id: &str) -> Result<Value, ApiError> {
    type RunRow = (
        String,
        Option<String>,
        String,
        i64,
        String,
        String,
        Option<String>,
        String,
        Option<String>,
    );
    let (id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at): RunRow = engine
        .conn
        .query_row(
            "SELECT id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at FROM check_runs WHERE id = ?1",
            params![run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
        )
        .map_err(ApiError::from)?;
    let mut stmt = engine.conn.prepare(
        "SELECT check_name, status, reason, expected_json, observed_json, evidence_ids_json FROM check_results WHERE run_id = ?1 ORDER BY rowid ASC",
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
            ))
        })
        .map_err(ApiError::from)?;
    let mut results = Vec::new();
    for row in rows {
        let (check_name, status, reason, expected_json, observed_json, ev_json) =
            row.map_err(ApiError::from)?;
        let mut entry = json!({
            "checkName": check_name,
            "status": status,
            "expected": serde_json::from_str::<Value>(&expected_json).unwrap_or(Value::Null),
            "observed": serde_json::from_str::<Value>(&observed_json).unwrap_or(Value::Null),
            "evidenceIds": serde_json::from_str::<Value>(&ev_json).unwrap_or(json!([])),
        });
        if let Some(r) = reason {
            entry["reason"] = json!(r);
        }
        results.push(entry);
    }
    Ok(json!({
        "id": id, "runId": id, "changeId": change_id, "packId": pack_id, "packVersion": pack_version,
        "phase": phase, "state": state, "verdict": verdict,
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
    let mut sql = "SELECT id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at FROM check_runs".to_string();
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
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, change_id, pack_id, pack_version, phase, state, verdict, started_at, finished_at) =
            row.map_err(ApiError::from)?;
        out.push(json!({"id": id, "runId": id, "changeId": change_id, "packId": pack_id, "packVersion": pack_version, "phase": phase, "state": state, "verdict": verdict, "startedAt": started_at, "finishedAt": finished_at}));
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
        let outcome = evaluate_check_on_records(&spec, &[&rec]);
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
        let outcome = evaluate_check_on_records(&spec, &[&rec]);
        assert_eq!(outcome.status, "pass");
        assert_eq!(outcome.reason, None);
    }

    #[test]
    fn line_matcher_without_raw_text_for_other_cause_stays_collection_failed() {
        // A collected non-sensitive record that carries no raw text
        // is not a policy withholding — the old reason stands.
        let spec = line_matcher_spec();
        let rec = collected_record("show version", None);
        let outcome = evaluate_check_on_records(&spec, &[&rec]);
        assert_eq!(outcome.status, "unevaluated");
        assert_eq!(outcome.reason.as_deref(), Some("collection_failed"));
    }
}
