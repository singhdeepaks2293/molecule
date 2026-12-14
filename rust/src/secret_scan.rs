//! Values-inclusive secret scanning for workflow definitions and audit
//! records (Automation Studio Phase 1, BLOCKER-1 / BLOCKER-2, OD-5).
//!
//! Pattern scanning is ONE control, not a guarantee: the approved
//! decision record requires layered protection (structured input
//! restrictions, secret-reference-only handling, values-inclusive
//! scanning, safe errors, dispatch-time validation, adversarial tests).
//! This module provides the scanning layer only. It never claims to
//! detect every possible credential.
//!
//! Two entry points:
//! * [`scan_json`] — recursive keys-AND-values scan of a JSON value
//!   (workflow definition params, trigger, envelope). The sanctioned
//!   secret-reference form `{"$secretRef": "<name>"}` passes (the name
//!   itself is shape-checked); anything else secret-shaped is refused.
//! * [`validate_audit_content`] — fail-closed boundary for audit rows:
//!   length caps plus a text scan of every field. Called from
//!   `Engine::audit` AND from the `audit_row` helpers in workflow.rs
//!   and relay.rs, so no audit write path bypasses it.
//!
//! Errors name the offending FIELD PATH only. They never echo the
//! suspected value.

use serde_json::Value;

use crate::error::ApiError;

/// Maximum lengths for audit fields (BLOCKER-2). Far above any
/// legitimate current use (reasons are short formatted sentences,
/// identifiers are short); they bound abuse, not normal operation.
pub const MAX_AUDIT_REASON_CHARS: usize = 4096;
pub const MAX_AUDIT_FIELD_CHARS: usize = 1024;

/// The sanctioned secret-reference form: a params value that is an
/// object with exactly this one key. Its name is shape-checked, never
/// resolved here — resolution happens only inside the authorized
/// action-execution boundary (Phase 2+). Until resolution exists, a
/// definition carrying a reference saves fine but dispatch refuses it
/// fail-closed (see `refuse_secret_refs`, called from
/// `workflow::execute_step_action`).
pub const SECRET_REF_KEY: &str = "$secretRef";

/// A secret-reference name: 1-128 chars, letters/digits/`_`/`.`/`-`.
/// Checked with plain char tests (no regex crate in the engine).
pub fn is_valid_secret_ref_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
}

/// True when a string value looks like a credential. High-precision
/// patterns only — a false positive here rejects a legitimate
/// definition, so prose, hostnames, UUIDs, hex hashes and ordinary
/// config values must NOT match:
///
/// 1. PEM private-key block.
/// 2. JWT (three base64url segments, first starting `eyJ`).
/// 3. AWS access-key id (`AKIA` + 16 alphanumerics).
/// 4. Credential assignment (`password=...`, `token: ...`, ...) with a
///    value of at least 8 non-space chars.
/// 5. Long token-like string: >= 40 chars, no whitespace, mixed
///    case (upper AND lower) plus a digit. (Instance ids
///    ("wf-inst-<uuid>"), UUIDs and hex hashes are all-lowercase,
///    so they pass; mixed-case bearer-style tokens do not.)
pub fn value_looks_secret(s: &str) -> bool {
    if is_public_fingerprint(s.trim()) { return false; }
    // Fingerprint embedded in prose (audit reason): strip public
    // fingerprint tokens, scan the remainder.
    if s.contains("SHA256:") {
        let stripped: String = s.split_whitespace()
            .filter(|w| !is_public_fingerprint(w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != ':' && c != '+' && c != '/' && c != '=')))
            .collect::<Vec<_>>().join(" ");
        if stripped.len() != s.len() { return value_looks_secret(&stripped); }
    }
    if s.contains("-----BEGIN ") && s.contains("PRIVATE KEY-----") {
        return true;
    }
    if is_jwt_shaped(s) {
        return true;
    }
    if contains_aws_key_id(s) {
        return true;
    }
    if contains_credential_assignment(s) {
        return true;
    }
    if is_long_token_like(s) {
        return true;
    }
    false
}

/// Public host-key fingerprint (not a credential): SHA256:<43 b64>
fn is_public_fingerprint(s: &str) -> bool {
    if let Some(rest) = s.strip_prefix("SHA256:") {
        let rest = rest.strip_suffix('=').unwrap_or(rest);
        return (42..=44).contains(&rest.len()) && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/');
    }
    // colon-separated hex (MD5/SHA1/SHA256 fingerprint)
    s.len() >= 47 && s.contains(':') && s.split(':').all(|x| x.len() == 2 && x.chars().all(|c| c.is_ascii_hexdigit()))
}
fn is_base64url_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '='
}

fn is_jwt_shaped(s: &str) -> bool {
    if !s.starts_with("eyJ") || s.len() < 20 {
        return false;
    }
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(is_base64url_char))
}

fn contains_aws_key_id(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 20 {
        return false;
    }
    b.windows(4)
        .position(|w| w == b"AKIA")
        .map(|i| {
            s[i + 4..]
                .chars()
                .take(16)
                .all(|c| c.is_ascii_alphanumeric())
                && s[i + 4..].chars().count() >= 16
        })
        .unwrap_or(false)
}

/// Case-insensitive `keyword [=:] value` with a value of >= 8
/// non-space chars. The keyword list is the credential vocabulary;
/// the `=`/`:` plus a substantial value is what separates an
/// assignment from prose mentioning the word.
fn contains_credential_assignment(s: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "api-key",
        "private_key",
        "private-key",
        "client_secret",
        "access_key",
    ];
    let lower = s.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for kw in KEYWORDS {
        let mut start = 0;
        while let Some(off) = lower[start..].find(kw) {
            let idx = start + off;
            let after_kw = idx + kw.len();
            // Keyword must start at a word boundary (start, or a
            // non-alphanumeric before it) so "mytoken" does not match.
            let boundary_ok =
                idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric() && bytes[idx - 1] != b'_';
            if boundary_ok {
                let mut j = after_kw;
                while j < bytes.len() && bytes[j] == b' ' {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'=' || bytes[j] == b':') {
                    j += 1;
                    while j < bytes.len() && bytes[j] == b' ' {
                        j += 1;
                    }
                    let value: String = bytes[j..]
                        .iter()
                        .take_while(|&&c| c != b' ' && c != b'\t' && c != b'\n' && c != b'\r')
                        .map(|&c| c as char)
                        .collect();
                    // A value containing ':' is a namespaced
                    // identifier (e.g. "secret:reference:read" in an
                    // action-type name), not a credential assignment.
                    // Real credential values are single tokens.
                    if value.len() >= 8 && !value.contains(':') {
                        return true;
                    }
                }
            }
            start = idx + kw.len();
        }
    }
    false
}

/// Long opaque token: >= 40 chars, no whitespace, mixed case
/// (upper AND lower) plus a digit. The mixed-case requirement is
/// what keeps structured identifiers out: instance ids
/// ("wf-inst-<uuid>"), UUIDs and hex hashes are all-lowercase, and
/// hashes must pass by design — a 64-char hex string has no
/// uppercase letter, so it never matches this rule. (A base64 hash
/// would match; the engine stores hashes as hex, so that is a
/// defensible fail-closed trade-off.)
fn is_long_token_like(s: &str) -> bool {
    if s.len() < 40 || s.chars().any(char::is_whitespace) {
        return false;
    }
    let has_lower = s.chars().any(|c| c.is_ascii_lowercase());
    let has_upper = s.chars().any(|c| c.is_ascii_uppercase());
    let has_digit = s.chars().any(|c| c.is_ascii_digit());
    has_lower && has_upper && has_digit
}

/// Recursive keys-AND-values scan of a JSON value. `path` is the
/// dotted field path used in the error (e.g. `steps[2].params.token`);
/// the suspected VALUE is never included in the error.
pub fn scan_json(value: &Value, path: &str) -> Result<(), ApiError> {
    match value {
        Value::Object(map) => {
            // The sanctioned reference form: exactly {"$secretRef": name}.
            if map.len() == 1 {
                if let Some(name) = map.get(SECRET_REF_KEY).and_then(|v| v.as_str()) {
                    if !is_valid_secret_ref_name(name) {
                        return Err(ApiError::validation(format!(
                            "Secret reference at '{path}' has an invalid name (1-128 chars, letters/digits/_/./-)"
                        )));
                    }
                    if value_looks_secret(name) {
                        return Err(ApiError::validation(format!(
                            "Secret reference at '{path}' names a secret-shaped value (rejected before persistence)"
                        )));
                    }
                    return Ok(());
                }
            }
            for (k, v) in map {
                let child_path = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                if crate::events::is_secret_key(k) {
                    return Err(ApiError::validation(format!(
                        "Refused secret-named field '{child_path}' (fail-closed; use a secret reference instead of embedding a credential)"
                    )));
                }
                scan_json(v, &child_path)?;
            }
            Ok(())
        }
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                scan_json(v, &format!("{path}[{i}]"))?;
            }
            Ok(())
        }
        Value::String(s) => {
            if value_looks_secret(s) {
                return Err(ApiError::validation(format!(
                    "Refused secret-shaped value at '{path}' (fail-closed; use a secret reference instead of embedding a credential)"
                )));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Dispatch-time refusal of secret references (Automation Studio
/// Phase 2 prerequisite P-B, OD-6). Refuses ANY object that contains
/// the key `"$secretRef"` — regardless of the value's shape or the
/// reference name's validity — anywhere in the resolved step params.
/// This is deliberately the opposite verdict from [`scan_json`]:
/// `scan_json` returns Ok for exactly the sanctioned reference form
/// (save time), while dispatch must refuse it until secret
/// resolution exists (Phase 2+), so the two must never share code.
/// The check is on the KEY, so Relay's separate `secretRef` (no `$`)
/// string param is untouched. Errors name the offending FIELD PATH
/// only, never the reference name or value.
pub fn refuse_secret_refs(value: &Value, path: &str) -> Result<(), ApiError> {
    match value {
        Value::Object(map) => {
            if map.contains_key(SECRET_REF_KEY) {
                return Err(ApiError::validation(format!(
                    "Secret reference at '{path}' (secret references are refused at dispatch; no secret resolution exists yet)"
                )));
            }
            for (k, v) in map {
                let child_path = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                refuse_secret_refs(v, &child_path)?;
            }
            Ok(())
        }
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                refuse_secret_refs(v, &format!("{path}[{i}]"))?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Value-pattern scan of free text (audit reason strings). No key
/// rule here: prose legitimately contains words like "token" — only
/// credential-shaped CONTENT is refused.
pub fn scan_text(text: &str) -> Result<(), ApiError> {
    if value_looks_secret(text) {
        return Err(ApiError::validation(
            "Refused audit content: suspected secret content (fail-closed; audit records are hash-chained and must never carry credentials)",
        ));
    }
    Ok(())
}

/// Fail-closed validation boundary for audit rows (BLOCKER-2). Must
/// be called by EVERY audit write path before persistence:
/// `Engine::audit` and the `audit_row` helpers in workflow.rs and
/// relay.rs. Rejects unsafe content instead of redacting it — a
/// hash-chained record must never be rewritten after insertion.
/// Length caps bound abuse; the text scan refuses credential-shaped
/// content. Errors name the FIELD only, never the content.
pub fn validate_audit_content(
    actor: &str,
    action: &str,
    resource: &str,
    result: &str,
    reason: &str,
) -> Result<(), ApiError> {
    for (field, value, max) in [
        ("actor", actor, MAX_AUDIT_FIELD_CHARS),
        ("action", action, MAX_AUDIT_FIELD_CHARS),
        ("resource", resource, MAX_AUDIT_FIELD_CHARS),
        ("result", result, MAX_AUDIT_FIELD_CHARS),
        ("reason", reason, MAX_AUDIT_REASON_CHARS),
    ] {
        if value.chars().count() > max {
            return Err(ApiError::validation(format!(
                "Refused audit content: field '{field}' is over the {max}-character limit"
            )));
        }
        scan_text(value).map_err(|_| {
            ApiError::validation(format!(
                "Refused audit content: suspected secret content in field '{field}' (fail-closed; audit records are hash-chained and must never carry credentials)"
            ))
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn secret_shaped_values_are_refused() {
        // PEM private key.
        assert!(value_looks_secret(
            "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n-----END PRIVATE KEY-----"
        ));
        // JWT.
        assert!(value_looks_secret(
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
        ));
        // AWS access key id.
        assert!(value_looks_secret("AKIAIOSFODNN7EXAMPLE"));
        // Credential assignment.
        assert!(value_looks_secret("password=hunter2hunter"));
        assert!(value_looks_secret("api_key: abcdefgh12345678"));
        // Long bearer-style token.
        assert!(value_looks_secret(
            "ghp_abcdefghij1234567890ABCDEFGHIJ1234567890"
        ));
        // Regression: an instance id is long and hyphenated but
        // all-lowercase — it must NOT be mistaken for a token
        // (the NEVER-list and restart-recovery audit rows carry
        // instance ids as their resource).
        assert!(!value_looks_secret(
            "wf-inst-550e8400-e29b-41d4-a716-446655440000"
        ));
    }

    #[test]
    fn innocent_values_pass() {
        for v in [
            "core-sw-01",
            "config.backup",
            "VLAN 240 rollout",
            "interface Gi1/0/12",
            "550e8400-e29b-41d4-a716-446655440000",
            "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6",
            "The token expired, please sign in again",
            "password reset requested for user deepak",
            "check-conflicts",
            "DRN-FGT",
            "set hostname DRN-FGT",
            // Regression: namespaced action-type names contain
            // "secret" + ":" but are identifiers, not assignments
            // (the NEVER-list audit reason names them).
            "secret:reference:read",
            "aaa.secrets.read",
            "workflow.never-list: system:workflow refused action 'secret:reference:read' for instance wf-inst-550e8400-e29b-41d4-a716-446655440000",
        ] {
            assert!(!value_looks_secret(v), "false positive on: {v}");
        }
    }

    #[test]
    fn json_scan_catches_nested_secrets_and_allows_references() {
        // Secret under an innocent key, nested in arrays/objects.
        let bad = json!({"steps": [{"params": {"note": "AKIAIOSFODNN7EXAMPLE"}}]});
        assert!(scan_json(&bad, "").is_err());
        // Secret-named key.
        let bad_key = json!({"apiKey": "not-a-real-secret-but-named-so"});
        assert!(scan_json(&bad_key, "").is_err());
        // Sanctioned reference passes.
        let good = json!({"password": {"$secretRef": "db-password"}});
        assert!(
            scan_json(&good, "").is_err(),
            "key rule must still fire on the outer key"
        );
        let good2 = json!({"credential": {"$secretRef": "db-password"}});
        assert!(scan_json(&good2, "").is_ok());
        // Malformed reference is refused, not silently passed.
        let bad_ref = json!({"credential": {"$secretRef": "bad name with spaces!"}});
        assert!(scan_json(&bad_ref, "").is_err());
        let bad_ref2 = json!({"credential": {"$secretRef": "x", "extra": 1}});
        assert!(scan_json(&bad_ref2, "").is_err());
    }

    #[test]
    fn dispatch_refusal_rejects_any_secret_ref_form() {
        // Nested in arrays/objects, with the path naming the location.
        let err = refuse_secret_refs(
            &json!({"config": {"items": [{"credential": {"$secretRef": "db-password"}}]}}),
            "params",
        )
        .unwrap_err();
        assert!(err.message.contains("params.config.items[0].credential"));
        assert!(!err.message.contains("db-password"));
        let err = refuse_secret_refs(
            &json!({"nested": {"deep": {"$secretRef": "db-password"}}}),
            "params",
        )
        .unwrap_err();
        assert!(err.message.contains("params.nested.deep"));
        // Top-level key form: the whole params object is the ref.
        let err = refuse_secret_refs(&json!({"$secretRef": "db-password"}), "params").unwrap_err();
        assert!(err.message.contains("'params'"));
        // Malformed refs are refused too — dispatch refuses ANY
        // object containing the key, regardless of shape.
        assert!(refuse_secret_refs(&json!({"credential": {"$secretRef": 123}}), "params").is_err());
        assert!(refuse_secret_refs(
            &json!({"credential": {"$secretRef": "db-password", "extra": 1}}),
            "params"
        )
        .is_err());
        // Clean params pass, including Relay's separate `secretRef`
        // (no `$`) string param, which this check must not touch.
        assert!(refuse_secret_refs(&json!({"to": ["alice-admin"]}), "params").is_ok());
        assert!(refuse_secret_refs(&json!({"secretRef": "some-id"}), "params").is_ok());
        assert!(refuse_secret_refs(&json!({"a": [1, {"b": "x"}]}), "params").is_ok());
    }

    #[test]
    fn drift_template_ref_not_secret_shaped_90() {
        // #90: repo @ 40hex : path (spaced) must pass; unspaced was long-token FP.
        let v = json!({"templateRef": "live-test @ 2980243dbd2980243dbd2980243dbd2980243dbd : README.md"});
        assert!(scan_json(&v, "changeset").is_ok());
    }
    #[test]
    fn fingerprint_not_secret_shaped() {
        let fp = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s";
        assert!(!value_looks_secret(fp));
        assert!(scan_json(&json!({"fingerprint": fp}), "payload").is_ok());
        assert!(!value_looks_secret("aa:bb:cc:dd:ee:ff:00:11:22:33:44:55:66:77:88:99"));
        // Live device fingerprint (42-char b64 body) + embedded in audit prose.
        let live = "SHA256:MTK36nqlpWxfDIiW/vyoLR6JeVdA+5GhXBEf1RqQLM";
        assert!(!value_looks_secret(live));
        assert!(scan_json(&json!({"fingerprint": live}), "payload").is_ok());
        assert!(!value_looks_secret(&format!("host key trusted (fingerprint {live})")));
    }
    #[test]
    fn audit_content_boundary_rejects_and_caps() {
        assert!(validate_audit_content("admin", "login", "user", "success", "ok").is_ok());
        assert!(validate_audit_content(
            "admin",
            "login",
            "user",
            "success",
            "leaked AKIAIOSFODNN7EXAMPLE in reason"
        )
        .is_err());
        let long_reason = "x".repeat(MAX_AUDIT_REASON_CHARS + 1);
        assert!(validate_audit_content("a", "b", "c", "d", &long_reason).is_err());
        // The error must not echo the suspected value.
        let err = validate_audit_content("a", "b", "c", "d", "AKIAIOSFODNN7EXAMPLE").unwrap_err();
        assert!(!err.message.contains("AKIAIOSFODNN7EXAMPLE"));
    }
}
