//! ITSM Step 9 — intelligence foundation (Track F architecture).
//!
//! Implements the decision-intelligence contracts
//! (`MOLECULE_DECISION_INTELLIGENCE_CONTRACTS.md`), the feature
//! extraction layer, the evaluation harness + model governance
//! (`MOLECULE_ML_EVALUATION_AND_FEEDBACK.md`,
//! `MOLECULE_ML_MODEL_GOVERNANCE.md`), the feedback loop, and the
//! provider interface the Laya Option A runtime will implement in
//! Step 10 — on the Step 5 event stream and the Step 6 search
//! provider pattern. Schema is migration v11.
//!
//! What Step 9 builds, and what it deliberately does not:
//!
//! * **Decision-intelligence contracts, typed + versioned.**
//!   `intel.decision.request` validates the request (use case,
//!   schema version, record version re-read in Rust), assembles
//!   context from authoritative records (never trusted from the
//!   caller), routes to the registered provider, validates the
//!   output (option-set membership, score bounds, record-version
//!   match), and stores a decision record with full provenance
//!   (provider/model/schema/feature-extractor versions, source
//!   record type/id/version, evidence, validation status). States
//!   are the contracts §6 seven: `proposed`,
//!   `requires_human_review`, `auto_accepted`, `abstained`,
//!   `rejected_by_validation`, `failed`, `expired`.
//! * **Feature extraction (v1).** Deterministic, allow-list-only
//!   per record type (incident / change / problem / request /
//!   knowledge / user display fields). Free text passes through
//!   the Step 6 redaction (`search::redact_text`) fail-closed: an
//!   unredactable record refuses extraction and nothing unredacted
//!   is ever stored, logged, or emitted. Secrets, tokens,
//!   passwords, private keys, and credential material are never
//!   features. Identifiers are SHA-256-hashed (first 16 hex) where
//!   identity must be pseudonymised.
//! * **Providers behind one trait.** `rules` is implemented
//!   (deterministic, in-process, kind `rule_based`, no confidence).
//!   `laya-onnx` and `onnx-local` are honest `not-configured`
//!   stubs (migration v11 seeds): requests route to an abstention
//!   (`provider_unavailable`), never to a faked suggestion. No
//!   `ort` / ONNX / tokenizer crate is added in Step 9 (OPEN-9-1):
//!   the runtime plugs into this trait in Step 10. No cloud
//!   provider exists and none is built (D-08: the cloud allow-list
//!   starts empty; `intel.status` reports that visibly).
//! * **Use-case order (S-14).** Similar-incident /
//!   duplicate-and-related suggestions first (rules provider,
//!   read-only, never auto-merge); triage classification second
//!   (keyword rules); change risk last and **gated** —
//!   `change.risk` requests return an abstention
//!   (`insufficient_data`) with the gate reason, and change risk
//!   is wired into no decision path in Step 9.
//! * **Evaluation harness + model governance.** Versioned datasets
//!   per use case (train / calibration / held-out, disjoint by
//!   record id — S-20); the harness runs a provider over a
//!   held-out set and records per-class precision/recall/F1, the
//!   confusion matrix, abstention / false-positive rates, coverage
//!   and latency against thresholds fixed before the run. The Step
//!   9 baseline is the rules provider itself (no ML model exists
//!   to beat it); the margin is recorded as 0 with that note.
//!   Model cards carry the governance lifecycle
//!   (proposed → evaluating → approved → active → deprecated /
//!   retired / quarantined); approval requires a passed evaluation
//!   and separation of duties (approver ≠ owner/registrant);
//!   activation is separate from approval; rollback re-activates
//!   a previously approved version. Two rule-pack cards are seeded
//!   active by migration v11 (slim cards, governance §3.6).
//! * **Feedback loop.** One append-only feedback record per
//!   decision (accepted / edited / rejected + coded reason).
//!   Feedback never auto-applies: **no code path exists from a
//!   decision to a record mutation** — a human applies any change
//!   through the normal, permission-checked ITSM methods. The
//!   original recommendation is never edited; the human decision
//!   lives in separate columns.
//! * **Events.** The `intel` consumer (Step 5 outbox) runs
//!   duplicate detection on `itsm.incident.created` and stores a
//!   `proposed` decision only when candidates exist (idempotent
//!   by `trigger_event_id`); suggestions only, never auto-merge,
//!   never auto-apply. Step 12 extends the consumer to triage
//!   classification on the same event (a `proposed` decision only
//!   when the rules provider makes a choice; abstentions store
//!   nothing), idempotent per (event, use case). Events already fully dispatched before the
//!   Step 9 upgrade have no `intel` delivery (their deliveries were
//!   created by the pre-Step-9 consumer set); still-pending events
//!   pick the `intel` delivery up at dispatch time via
//!   `ensure_deliveries`, and on-demand `intel.decision.request`
//!   covers any record regardless of event history.
//! * **Permissions (D-01 minimal).** One new permission,
//!   `intel:admin` (Admin only): model/dataset/evaluation/provider
//!   administration. Suggestion requests, decision reads, and
//!   feedback reuse the source record's own read/write permission
//!   (e.g. `itsm.incident:read` / `itsm.incident:write`), so no
//!   role gains sight of a record it could not already read.
//!   Provider list/health/status need only a valid session.
//!   Every mutation is audited in the hash-chained audit log.
//!
//! Hard prohibitions (architecture §6, security doc §4) hold by
//! construction: the orchestrator exposes no path to role /
//! permission mutation, MFA bypass, approvals, execution, record
//! mutation, audit alteration, or network calls. The low-risk
//! auto-acceptance list starts empty (contracts §5.2): every
//! decision in Step 9 requires human review.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::{
    crypto,
    engine::{now_str, Engine, SessionCtx},
    error::{ApiError, ErrorCode},
    events::OutboxRow,
    itsm, search,
};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// New Step 9 permission: intelligence administration (Admin only).
/// Seeded automatically: `Engine::open` re-seeds built-in role grants
/// idempotently at every startup, and Admin holds `ALL_PERMISSIONS`.
pub const PERM_INTEL_ADMIN: &str = "intel:admin";

/// Outbox consumer name for the intelligence foundation.
pub const CONSUMER_INTEL: &str = "intel";

/// Feature extractor version pinned into every decision, dataset row,
/// and model card (architecture §4.2: versions are pinned together).
pub const FEATURE_EXTRACTOR_VERSION: i64 = 1;

/// Evaluation harness version pinned into every evaluation record.
pub const HARNESS_VERSION: &str = "1.0.0";

/// Use cases (registry rows seeded by migration v11).
pub const USE_CASE_DUPLICATE: &str = "incident.duplicate_detection";
pub const USE_CASE_CLASSIFICATION: &str = "incident.classification";
/// Registry key for the gated change-risk use case. Not referenced by
/// the Step 9 orchestrator (gating is generic over the registry row);
/// kept as the named key for tests and Step 10's prototype wiring.
#[allow(dead_code)]
pub const USE_CASE_CHANGE_RISK: &str = "change.risk";

/// Providers (registry rows seeded by migration v11).
pub const PROVIDER_RULES: &str = "rules";
pub const PROVIDER_LAYA: &str = "laya-onnx";
pub const PROVIDER_ONNX: &str = "onnx-local";

/// Duplicate-detection thresholds (S-14 deliverable: per-use-case
/// thresholds set in Step 9 — recorded here and on the use-case row;
/// the user may change them; they are not tuned on hidden data).
pub const DUPLICATE_MIN_SIMILARITY: f64 = 0.35;
pub const DUPLICATE_MAX_CANDIDATES: usize = 5;

/// Default evaluation thresholds (evaluation doc §8 gate). These are
/// the Step 9 defaults for the rules baseline evaluation; a future
/// ML model's gate thresholds are set on its model card before its
/// evaluation runs, not after seeing results.
pub const EVAL_DEFAULT_MIN_PRECISION: f64 = 0.70;
pub const EVAL_DEFAULT_MIN_RECALL: f64 = 0.60;
pub const EVAL_DEFAULT_MIN_F1: f64 = 0.65;
pub const EVAL_DEFAULT_MAX_FPR: f64 = 0.25;
pub const EVAL_DEFAULT_MAX_ABSTENTION: f64 = 0.50;

/// Finding kinds (architecture §5.1). Kinds are never conflated: a
/// rule hit is never presented as an ML prediction.
pub const KIND_RULE_BASED: &str = "rule_based";

/// Decision states (contracts §6).
pub const STATE_PROPOSED: &str = "proposed";
pub const STATE_ABSTAINED: &str = "abstained";
pub const STATE_REJECTED_BY_VALIDATION: &str = "rejected_by_validation";
pub const STATE_FAILED: &str = "failed";

/// Abstention reason codes (contracts §3.4).
pub const ABSTAIN_INSUFFICIENT_DATA: &str = "insufficient_data";
pub const ABSTAIN_PROVIDER_UNAVAILABLE: &str = "provider_unavailable";

/// Feedback outcomes (evaluation doc §6).
pub const FEEDBACK_ACCEPTED: &str = "accepted";
pub const FEEDBACK_EDITED: &str = "edited";
pub const FEEDBACK_REJECTED: &str = "rejected";

/// Coded correction reasons (evaluation doc §6). A reason is required
/// on edit/reject because reason-less corrections cannot be curated.
pub const CORRECTION_REASONS: &[&str] = &[
    "wrong_category",
    "wrong_duplicate",
    "missing_context",
    "outdated_information",
    "duplicate_not_actual",
    "other",
];

/// Model lifecycle states (governance §5).
pub const MODEL_STATUSES: &[&str] = &[
    "proposed",
    "evaluating",
    "approved",
    "active",
    "deprecated",
    "retired",
    "quarantined",
];

/// Dataset splits (evaluation doc §4). Three disjoint datasets per
/// use case; a record id lives in at most one split per use case.
pub const DATASET_SPLITS: &[&str] = &["train", "calibration", "held-out"];

/// Record types feature extraction supports, with the permission each
/// needs to read (D-01 minimal: reuse the record's own permission).
fn record_permissions(record_type: &str) -> Option<(&'static str, &'static str)> {
    Some(match record_type {
        "incident" => ("itsm.incident:read", "itsm.incident:write"),
        "change" => ("itsm.change:read", "itsm.change:write"),
        "problem" => ("itsm.problem:read", "itsm.problem:write"),
        "request" => ("itsm.request:read", "itsm.request:write"),
        "knowledge" => ("itsm.knowledge:read", "itsm.knowledge:write"),
        "user" => ("user:admin", "user:admin"),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn audit_id_after(engine: &Engine) -> Option<String> {
    engine
        .conn
        .query_row(
            "SELECT id FROM audit ORDER BY rowid DESC LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
}

fn p_i64(params: &Value, key: &str) -> Result<i64, ApiError> {
    params
        .get(key)
        .and_then(|v| v.as_i64())
        .ok_or_else(|| ApiError::validation(format!("Missing or invalid integer parameter: {key}")))
}

fn p_opt_i64(params: &Value, key: &str) -> Option<i64> {
    params.get(key).and_then(|v| v.as_i64())
}

fn p_obj<'a>(params: &'a Value, key: &str) -> Result<&'a Value, ApiError> {
    params
        .get(key)
        .filter(|v| v.is_object())
        .ok_or_else(|| ApiError::validation(format!("Missing or invalid object parameter: {key}")))
}

/// Redact one text field fail-closed (Step 6 rules). A redaction
/// failure is a refusal, never a silent pass-through of unredacted
/// text. The error message never contains the input.
fn redact_field(input: &str, field: &str) -> Result<String, ApiError> {
    search::redact_text(input).map_err(|_| {
        ApiError::validation(format!(
            "Feature extraction refused: the {field} contains content that cannot be redacted safely (unterminated secret block); nothing unredacted was stored"
        ))
    })
}

/// Pseudonymise an identifier for features: first 16 hex chars of its
/// SHA-256. The raw identifier never appears in a feature vector.
fn hash_id(id: &str) -> String {
    crypto::sha256_hex(id).chars().take(16).collect()
}

/// Tokens that carry no signal for similarity / classification.
const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "from", "this", "that", "have", "has", "are", "was", "were",
    "been", "being", "not", "but", "our", "your", "its", "into", "over", "under", "when", "then",
    "than", "also", "after", "before", "please", "help", "issue", "error", "problem", "user",
    "users", "team", "incident",
];

/// Deterministic tokenisation of redacted text: lowercase, split on
/// non-alphanumerics, drop short tokens and stopwords, dedup, sort,
/// cap 200. The same input always yields the same tokens.
fn tokenize(text: &str) -> Vec<String> {
    let mut out: HashSet<String> = HashSet::new();
    for raw in text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().count() >= 3)
        .filter(|t| !STOPWORDS.contains(t))
    {
        out.insert(raw.to_string());
    }
    let mut v: Vec<String> = out.into_iter().collect();
    v.sort();
    v.truncate(200);
    v
}

fn jaccard(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 0.0;
    }
    let set_b: HashSet<&str> = b.iter().map(|s| s.as_str()).collect();
    let inter = a.iter().filter(|t| set_b.contains(t.as_str())).count();
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

// ---------------------------------------------------------------------------
// Feature extraction (allow-list-only, redacted, never secrets)
// ---------------------------------------------------------------------------

/// One extracted feature set. `fields` holds only allow-listed,
/// redacted values; `tokens` is the token set from the allow-listed
/// free text. Nothing outside the allow-list is read from the record
/// at all — the SQL below selects exactly the allow-listed columns.
#[derive(Debug, Clone)]
pub struct ExtractedFeatures {
    pub record_type: String,
    pub record_id: String,
    pub record_version: i64,
    pub fields: Value,
    pub tokens: Vec<String>,
}

impl ExtractedFeatures {
    pub fn to_json(&self) -> Value {
        json!({
            "extractorVersion": FEATURE_EXTRACTOR_VERSION,
            "recordType": self.record_type,
            "recordId": self.record_id,
            "recordVersion": self.record_version,
            "fields": self.fields,
            "tokens": self.tokens,
        })
    }
}

fn load_incident_features(conn: &Connection, id: &str) -> Result<ExtractedFeatures, ApiError> {
    let row = conn
        .query_row(
            "SELECT id, version, title, description, category, subcategory, service, impact, urgency, priority, lifecycle_state, reporter_id, assignee_id, assignment_group, configuration_item_id, created_at, deleted_at FROM itsm_incidents WHERE id = ?1 OR number = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, String>(11)?,
                    r.get::<_, Option<String>>(12)?,
                    r.get::<_, Option<String>>(13)?,
                    r.get::<_, Option<String>>(14)?,
                    r.get::<_, String>(15)?,
                    r.get::<_, Option<String>>(16)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Incident not found: {id}")))?;
    if row.16.is_some() {
        return Err(ApiError::validation(format!("Incident not found: {id}")));
    }
    let title = redact_field(&row.2, "title")?;
    let description = redact_field(&row.3, "description")?;
    let mut text = format!("{title} {description}");
    if text.len() > 8000 {
        text.truncate(8000);
    }
    let tokens = tokenize(&text);
    Ok(ExtractedFeatures {
        record_type: "incident".to_string(),
        record_id: row.0,
        record_version: row.1,
        fields: json!({
            "title": title,
            "description": description,
            "category": row.4,
            "subcategory": row.5,
            "service": row.6,
            "impact": row.7,
            "urgency": row.8,
            "priority": row.9,
            "lifecycleState": row.10,
            "reporterHash": hash_id(&row.11),
            "assigneeHash": row.12.as_deref().map(hash_id),
            "assignmentGroup": row.13,
            "configurationItemId": row.14,
            "createdAt": row.15,
        }),
        tokens,
    })
}

fn load_change_features(conn: &Connection, id: &str) -> Result<ExtractedFeatures, ApiError> {
    // Allow-list: title + description (redacted) and structured flags.
    // Implementation / verification / backout plan *text* is NOT a
    // feature (free text beyond title/description; minimisation,
    // security doc §6.4) — only presence flags are extracted.
    let row = conn
        .query_row(
            "SELECT id, version, title, description, change_type, lifecycle_state, risk_level, configuration_item_ids_json, implementation_plan, verification_plan, backout_plan, backout_not_applicable, scheduled_start, scheduled_end FROM itsm_changes WHERE id = ?1 OR number = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, i64>(11)?,
                    r.get::<_, Option<String>>(12)?,
                    r.get::<_, Option<String>>(13)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Change not found: {id}")))?;
    let title = redact_field(&row.2, "title")?;
    let description = redact_field(&row.3, "description")?;
    let mut text = format!("{title} {description}");
    if text.len() > 8000 {
        text.truncate(8000);
    }
    let ci_count: usize = serde_json::from_str::<Value>(&row.7)
        .ok()
        .and_then(|v| v.as_array().map(|a| a.len()))
        .unwrap_or(0);
    Ok(ExtractedFeatures {
        record_type: "change".to_string(),
        record_id: row.0,
        record_version: row.1,
        fields: json!({
            "title": title,
            "description": description,
            "changeType": row.4,
            "lifecycleState": row.5,
            "riskLevel": row.6,
            "configurationItemCount": ci_count,
            "hasImplementationPlan": !row.8.trim().is_empty(),
            "hasVerificationPlan": !row.9.trim().is_empty(),
            "hasBackoutPlan": !row.10.trim().is_empty(),
            "backoutNotApplicable": row.11 != 0,
            "scheduled": row.12.is_some() && row.13.is_some(),
        }),
        tokens: tokenize(&text),
    })
}

fn load_problem_features(conn: &Connection, id: &str) -> Result<ExtractedFeatures, ApiError> {
    // Allow-list: title + description (redacted), cause category,
    // known-error flag, lifecycle, assignment group. Root cause /
    // workaround / trend / impact / resolution text is NOT a feature
    // (minimisation: title + description suffice for v1).
    let row = conn
        .query_row(
            "SELECT id, version, title, description, lifecycle_state, cause_category, known_error, assignment_group, deleted_at FROM itsm_problems WHERE id = ?1 OR number = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Problem not found: {id}")))?;
    if row.8.is_some() {
        return Err(ApiError::validation(format!("Problem not found: {id}")));
    }
    let title = redact_field(&row.2, "title")?;
    let description = redact_field(&row.3, "description")?;
    let mut text = format!("{title} {description}");
    if text.len() > 8000 {
        text.truncate(8000);
    }
    Ok(ExtractedFeatures {
        record_type: "problem".to_string(),
        record_id: row.0,
        record_version: row.1,
        fields: json!({
            "title": title,
            "description": description,
            "lifecycleState": row.4,
            "causeCategory": row.5,
            "knownError": row.6 != 0,
            "assignmentGroup": row.7,
        }),
        tokens: tokenize(&text),
    })
}

fn load_request_features(conn: &Connection, id: &str) -> Result<ExtractedFeatures, ApiError> {
    // Allow-list: title + description (redacted), catalog item,
    // request type, lifecycle, assignment group. Requested-fields
    // JSON and fulfilment evidence are NOT features (user-supplied
    // free-form content; minimisation).
    let row = conn
        .query_row(
            "SELECT id, version, title, description, catalog_item_id, request_type, lifecycle_state, assignment_group, deleted_at FROM itsm_requests WHERE id = ?1 OR number = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Request not found: {id}")))?;
    if row.8.is_some() {
        return Err(ApiError::validation(format!("Request not found: {id}")));
    }
    let title = redact_field(&row.2, "title")?;
    let description = redact_field(&row.3, "description")?;
    let mut text = format!("{title} {description}");
    if text.len() > 8000 {
        text.truncate(8000);
    }
    Ok(ExtractedFeatures {
        record_type: "request".to_string(),
        record_id: row.0,
        record_version: row.1,
        fields: json!({
            "title": title,
            "description": description,
            "catalogItemId": row.4,
            "requestType": row.5,
            "lifecycleState": row.6,
            "assignmentGroup": row.7,
        }),
        tokens: tokenize(&text),
    })
}

fn load_knowledge_features(conn: &Connection, id: &str) -> Result<ExtractedFeatures, ApiError> {
    // Allow-list: current revision title + summary (redacted),
    // category, state, visibility. The article *body* is NOT a
    // feature in v1 (long free text; minimisation).
    let row = conn
        .query_row(
            "SELECT a.id, a.current_version, r.title, r.summary, r.category, a.state, a.visibility, a.deleted_at FROM itsm_knowledge_articles a JOIN itsm_knowledge_revisions r ON r.article_id = a.id AND r.version = a.current_version WHERE a.id = ?1 OR a.number = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Knowledge article not found: {id}")))?;
    if row.7.is_some() {
        return Err(ApiError::validation(format!(
            "Knowledge article not found: {id}"
        )));
    }
    let title = redact_field(&row.2, "title")?;
    let summary = redact_field(&row.3, "summary")?;
    let mut text = format!("{title} {summary}");
    if text.len() > 8000 {
        text.truncate(8000);
    }
    Ok(ExtractedFeatures {
        record_type: "knowledge".to_string(),
        record_id: row.0,
        record_version: row.1,
        fields: json!({
            "title": title,
            "summary": summary,
            "category": row.4,
            "state": row.5,
            "visibility": row.6,
        }),
        tokens: tokenize(&text),
    })
}

fn load_user_features(conn: &Connection, id: &str) -> Result<ExtractedFeatures, ApiError> {
    // Allow-list: display fields only (username, display name,
    // roles). Password hashes, MFA secrets, and recovery codes are
    // never selected — they cannot leak into features by
    // construction. Users carry no version column; version is 1.
    let row = conn
        .query_row(
            "SELECT username, display_name, roles_json FROM users WHERE username = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("User not found: {id}")))?;
    let display_name = redact_field(&row.1, "displayName")?;
    let roles: Vec<String> = serde_json::from_str(&row.2).unwrap_or_default();
    Ok(ExtractedFeatures {
        record_type: "user".to_string(),
        record_id: row.0.clone(),
        record_version: 1,
        fields: json!({
            "usernameHash": hash_id(&row.0),
            "displayName": display_name,
            "roles": roles,
        }),
        tokens: tokenize(&display_name),
    })
}

/// Extract features for one record. Fails closed on unredactable
/// content; never returns unredacted text.
pub fn extract_features(
    conn: &Connection,
    record_type: &str,
    record_id: &str,
) -> Result<ExtractedFeatures, ApiError> {
    match record_type {
        "incident" => load_incident_features(conn, record_id),
        "change" => load_change_features(conn, record_id),
        "problem" => load_problem_features(conn, record_id),
        "request" => load_request_features(conn, record_id),
        "knowledge" => load_knowledge_features(conn, record_id),
        "user" => load_user_features(conn, record_id),
        _ => Err(ApiError::validation(format!(
            "Unknown record type for feature extraction: {record_type}"
        ))),
    }
}

// ---------------------------------------------------------------------------
// Provider interface (contracts §7) — the trait Step 10 plugs into
// ---------------------------------------------------------------------------

/// What a provider returns. An abstention is a first-class, successful
/// outcome (contracts §3.4), not an error: the module proceeds without
/// intelligence input.
pub enum ProviderOutcome {
    Decision { result: Value, evidence: Value },
    Abstention { reason: String, detail: String },
}

/// The provider-independent interface (contracts §7). Every adapter —
/// rules, statistical, ONNX local, Laya — implements this and nothing
/// else: adapters translate, they do not decide policy, they do not
/// retain source data, and they make no network calls (rules: none;
/// Laya Option A: none at runtime). Provider output is untrusted
/// input: the orchestrator validates it before storage or display.
pub trait IntelProvider {
    /// The provider's registry id. Part of the adapter contract
    /// (contracts §7): every adapter reports its own id so the
    /// orchestrator can check a response's claimed provider against
    /// the provider actually invoked. The Step 9 orchestrator reads
    /// the registry row instead, so this is not called yet — it is
    /// the interface Step 10 adapters implement.
    #[allow(dead_code)]
    fn provider_id(&self) -> &'static str;
    /// (health, reason). `rules` is always available; stubs report
    /// `unavailable` with their not-configured reason.
    fn health(&self) -> (String, String);
    fn infer(
        &self,
        conn: &Connection,
        use_case: &str,
        source: &ExtractedFeatures,
    ) -> Result<ProviderOutcome, ApiError>;
}

/// Keyword stems per incident category, in rule-priority order for
/// tie-breaking (most specific first). A stem matches a token by
/// equality or prefix (`rout` matches `routing`, `router`). The
/// option set is the real taxonomy (`itsm::CATEGORIES`); a provider
/// that returned an option outside it would fail output validation.
const CLASS_RULES: &[(&str, &[&str])] = &[
    ("network.vpn", &["vpn", "tunnel", "ipsec"]),
    ("network.dns-dhcp", &["dns", "dhcp", "resolv"]),
    ("network.wireless", &["wifi", "wireless", "ssid"]),
    (
        "network.aaa-auth",
        &["auth", "radius", "tacacs", "login", "mfa", "credential"],
    ),
    ("network.firewall", &["firewall", "acl", "nat"]),
    (
        "network.routing-switching",
        &[
            "bgp",
            "ospf",
            "rout",
            "switch",
            "vlan",
            "interface",
            "eigrp",
        ],
    ),
    (
        "network.device-down",
        &["down", "unreach", "offline", "unrespons", "power"],
    ),
    ("network.link-down", &["link", "circuit", "mpls"]),
    (
        "network.latency-loss",
        &["latenc", "loss", "packet", "slow", "jitter"],
    ),
    (
        "network.capacity",
        &[
            "capac",
            "disk",
            "memor",
            "cpu",
            "bandwidth",
            "utilis",
            "utiliz",
        ],
    ),
    (
        "service.security-event",
        &["malware", "intrusion", "breach", "secur", "phish", "ransom"],
    ),
    (
        "service.application",
        &[
            "applic", "service", "portal", "website", "database", "server",
        ],
    ),
];

/// (choice, ranked alternatives with hit counts, matched stems).
type ClassificationOutcome = (String, Vec<(String, i64)>, Vec<String>);

fn classify_tokens(tokens: &[String]) -> Option<ClassificationOutcome> {
    let mut scored: Vec<(String, i64, Vec<String>)> = Vec::new();
    for (category, stems) in CLASS_RULES {
        let mut hits = 0i64;
        let mut matched: Vec<String> = Vec::new();
        for stem in *stems {
            if tokens.iter().any(|t| t == stem || t.starts_with(stem)) {
                hits += 1;
                matched.push((*stem).to_string());
            }
        }
        if hits > 0 {
            scored.push(((*category).to_string(), hits, matched));
        }
    }
    if scored.is_empty() {
        return None;
    }
    // Highest hit count wins; ties keep rule-priority order (the
    // first entry in CLASS_RULES order, which is the most specific).
    let mut best = scored[0].clone();
    for cand in scored.iter().skip(1) {
        if cand.1 > best.1 {
            best = cand.clone();
        }
    }
    let alternatives: Vec<(String, i64)> = scored
        .iter()
        .filter(|(c, _, _)| *c != best.0)
        .map(|(c, h, _)| (c.clone(), *h))
        .collect();
    Some((best.0, alternatives, best.2))
}

/// One duplicate candidate with its evidence.
struct DuplicateCandidate {
    record_id: String,
    record_number: String,
    record_version: i64,
    score: f64,
    shared_tokens: Vec<String>,
    category_match: bool,
    service_match: bool,
}

fn duplicate_candidates(
    conn: &Connection,
    source: &ExtractedFeatures,
    min_similarity: f64,
    max_candidates: usize,
) -> Result<(Vec<DuplicateCandidate>, i64), ApiError> {
    let source_category = source
        .fields
        .get("category")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let source_service = source
        .fields
        .get("service")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mut stmt = conn
        .prepare(
            "SELECT id, number, version, title, description, category, service FROM itsm_incidents WHERE id <> ?1 AND deleted_at IS NULL AND lifecycle_state <> 'cancelled'",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![source.record_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out: Vec<DuplicateCandidate> = Vec::new();
    let mut skipped: i64 = 0;
    for row in rows {
        let (id, number, version, title, description, category, service) =
            row.map_err(ApiError::from)?;
        // Fail-closed per record (Step 6 poison-record lesson): a
        // candidate whose text cannot be redacted is skipped and
        // counted, never indexed unredacted, and never blocks the
        // other candidates.
        let Ok(title) = redact_field(&title, "title") else {
            skipped += 1;
            continue;
        };
        let Ok(description) = redact_field(&description, "description") else {
            skipped += 1;
            continue;
        };
        let tokens = tokenize(&format!("{title} {description}"));
        let shared: Vec<String> = source
            .tokens
            .iter()
            .filter(|t| tokens.contains(t))
            .cloned()
            .collect();
        let category_match = !source_category.is_empty() && category == source_category;
        let service_match =
            !source_service.is_empty() && service.as_deref() == Some(source_service);
        let mut score = jaccard(&source.tokens, &tokens) * 0.7;
        if category_match {
            score += 0.2;
        }
        if service_match {
            score += 0.1;
        }
        if score >= min_similarity {
            out.push(DuplicateCandidate {
                record_id: id,
                record_number: number,
                record_version: version,
                score: (score * 1000.0).round() / 1000.0,
                shared_tokens: shared.into_iter().take(8).collect(),
                category_match,
                service_match,
            });
        }
    }
    // Highest score first; ties break by record number (deterministic).
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.record_number.cmp(&b.record_number))
    });
    out.truncate(max_candidates);
    Ok((out, skipped))
}

/// Thresholds recorded on the use-case row (the source of truth; the
/// constants are the Step 9 defaults seeded by migration v11).
fn duplicate_thresholds(use_case: &UseCaseRow) -> (f64, usize) {
    let v: Value = serde_json::from_str(&use_case.thresholds_json).unwrap_or(json!({}));
    (
        v.get("minSimilarity")
            .and_then(|x| x.as_f64())
            .unwrap_or(DUPLICATE_MIN_SIMILARITY),
        v.get("maxCandidates")
            .and_then(|x| x.as_u64())
            .map(|x| x as usize)
            .unwrap_or(DUPLICATE_MAX_CANDIDATES),
    )
}

/// The deterministic rules provider (contracts §10: the rules provider
/// ships first for every use case). Kind `rule_based`: no confidence,
/// evidence is rule ID + matched facts.
pub struct RulesProvider;

impl IntelProvider for RulesProvider {
    fn provider_id(&self) -> &'static str {
        PROVIDER_RULES
    }

    fn health(&self) -> (String, String) {
        (
            "available".to_string(),
            "In-process deterministic rules; no model, no network.".to_string(),
        )
    }

    fn infer(
        &self,
        conn: &Connection,
        use_case: &str,
        source: &ExtractedFeatures,
    ) -> Result<ProviderOutcome, ApiError> {
        match use_case {
            USE_CASE_DUPLICATE => {
                let uc = load_use_case(conn, USE_CASE_DUPLICATE)?;
                let (min_similarity, max_candidates) = duplicate_thresholds(&uc);
                let (candidates, skipped) =
                    duplicate_candidates(conn, source, min_similarity, max_candidates)?;
                let result = json!({
                    "candidates": candidates.iter().map(|c| json!({
                        "recordType": "incident",
                        "recordId": c.record_id,
                        "recordNumber": c.record_number,
                        "recordVersion": c.record_version,
                        "score": c.score,
                        "evidence": {
                            "sharedTokens": c.shared_tokens,
                            "categoryMatch": c.category_match,
                            "serviceMatch": c.service_match,
                        },
                    })).collect::<Vec<_>>(),
                });
                Ok(ProviderOutcome::Decision {
                    result,
                    evidence: json!({
                        "ruleId": "duplicate-token-overlap-v1",
                        "scale": "duplicate-similarity-v1",
                        "threshold": min_similarity,
                        "skippedCandidates": skipped,
                    }),
                })
            }
            USE_CASE_CLASSIFICATION => match classify_tokens(&source.tokens) {
                Some((choice, alternatives, matched)) => {
                    // Per-use-case threshold (Step 12): the winning
                    // category must clear minKeywordHits (default 1)
                    // or the provider abstains rather than guessing
                    // on weak evidence. The threshold lives on the
                    // use-case row; `intel.usecase.thresholds.set`
                    // changes it, never a code edit.
                    let hits = matched.len() as i64;
                    let uc = load_use_case(conn, USE_CASE_CLASSIFICATION)?;
                    let min_hits = serde_json::from_str::<Value>(&uc.thresholds_json)
                        .ok()
                        .and_then(|v| {
                            v.get("minKeywordHits").and_then(|x| x.as_i64())
                        })
                        .unwrap_or(1);
                    if hits < min_hits {
                        Ok(ProviderOutcome::Abstention {
                            reason: ABSTAIN_INSUFFICIENT_DATA.to_string(),
                            detail: format!(
                                "Best category matched {hits} keyword stem(s), below the use-case minKeywordHits threshold of {min_hits}; the provider declines to guess."
                            ),
                        })
                    } else {
                        Ok(ProviderOutcome::Decision {
                            result: json!({
                                "choice": choice,
                                "alternatives": alternatives.iter().map(|(o, s)| json!({"option": o, "score": s})).collect::<Vec<_>>(),
                            }),
                            evidence: json!({
                                "ruleId": "class-keywords-v1",
                                "matchedStems": matched,
                            }),
                        })
                    }
                }
                None => Ok(ProviderOutcome::Abstention {
                    reason: ABSTAIN_INSUFFICIENT_DATA.to_string(),
                    detail: "No classification keyword rule matched the title/description; the provider declines to guess.".to_string(),
                }),
            },
            _ => Err(ApiError::validation(format!(
                "Rules provider does not serve use case '{use_case}'"
            ))),
        }
    }
}

/// A not-configured provider stub (Step 6 ES-stub pattern). Health is
/// `unavailable` with the reason; inference abstains with
/// `provider_unavailable`. Nothing is faked as available.
pub struct StubProvider {
    #[allow(dead_code)] // Reported via the trait method; see above.
    pub provider_id: &'static str,
    pub reason: &'static str,
}

impl IntelProvider for StubProvider {
    fn provider_id(&self) -> &'static str {
        self.provider_id
    }

    fn health(&self) -> (String, String) {
        ("unavailable".to_string(), self.reason.to_string())
    }

    fn infer(
        &self,
        _conn: &Connection,
        _use_case: &str,
        _source: &ExtractedFeatures,
    ) -> Result<ProviderOutcome, ApiError> {
        Ok(ProviderOutcome::Abstention {
            reason: ABSTAIN_PROVIDER_UNAVAILABLE.to_string(),
            detail: self.reason.to_string(),
        })
    }
}

pub(crate) fn stub_reason(provider_id: &str) -> &'static str {
    match provider_id {
        PROVIDER_LAYA => "Not configured: no Laya runtime is wired in Step 9 (Step 10 prototype concern; needs ort/laya-onnx crate approval + the second production approval).",
        PROVIDER_ONNX => "Not configured: no ONNX Runtime is bundled in Step 9 (no ort crate; see OPEN-9-1).",
        _ => "Not configured.",
    }
}

/// Live health for a known provider, computed from the provider object
/// itself rather than the stored registry columns (the stored columns
/// are the seed values; the object is the authority).
fn live_health(provider_id: &str) -> Option<(String, String)> {
    match provider_id {
        PROVIDER_RULES => Some(RulesProvider.health()),
        PROVIDER_LAYA => Some(
            StubProvider {
                provider_id: PROVIDER_LAYA,
                reason: stub_reason(PROVIDER_LAYA),
            }
            .health(),
        ),
        PROVIDER_ONNX => Some(
            StubProvider {
                provider_id: PROVIDER_ONNX,
                reason: stub_reason(PROVIDER_ONNX),
            }
            .health(),
        ),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Registry reads
// ---------------------------------------------------------------------------

pub(crate) struct UseCaseRow {
    pub(crate) use_case: String,
    pub(crate) decision_type: String,
    pub(crate) provider_id: Option<String>,
    pub(crate) status: String,
    pub(crate) schema_version: i64,
    pub(crate) option_set_json: Option<String>,
    pub(crate) thresholds_json: String,
    pub(crate) gate_reason: String,
}

pub(crate) fn load_use_case(conn: &Connection, use_case: &str) -> Result<UseCaseRow, ApiError> {
    conn.query_row(
        "SELECT use_case, decision_type, provider_id, status, schema_version, option_set_json, thresholds_json, gate_reason FROM intel_use_cases WHERE use_case = ?1",
        params![use_case],
        |r| {
            Ok(UseCaseRow {
                use_case: r.get(0)?,
                decision_type: r.get(1)?,
                provider_id: r.get(2)?,
                status: r.get(3)?,
                schema_version: r.get(4)?,
                option_set_json: r.get(5)?,
                thresholds_json: r.get(6)?,
                gate_reason: r.get(7)?,
            })
        },
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Unknown use case: {use_case}")))
}

pub(crate) fn load_provider(
    conn: &Connection,
    provider_id: &str,
) -> Result<(String, String, i64), ApiError> {
    // (status, version, enabled)
    conn.query_row(
        "SELECT status, version, enabled FROM intel_providers WHERE provider_id = ?1",
        params![provider_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Unknown provider: {provider_id}")))
}

pub(crate) fn active_rules_model_exists(
    conn: &Connection,
    use_case: &str,
) -> Result<bool, ApiError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM intel_models WHERE use_case = ?1 AND runtime = 'rules' AND status = 'active'",
            params![use_case],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(n > 0)
}

// ---------------------------------------------------------------------------
// Decision records
// ---------------------------------------------------------------------------

struct DecisionRow {
    id: String,
    use_case: String,
    decision_type: String,
    state: String,
    kind: Option<String>,
    provider_id: Option<String>,
    provider_version: Option<String>,
    model_id: Option<String>,
    model_version: Option<String>,
    input_schema_version: i64,
    feature_extractor_version: i64,
    source_record_type: String,
    source_record_id: String,
    source_record_version: i64,
    request_json: String,
    result_json: String,
    evidence_json: String,
    confidence: Option<f64>,
    validation_status: String,
    validation_reason: String,
    duration_ms: i64,
    requested_by: String,
    requested_at: String,
    trigger_event_id: Option<String>,
    expires_at: Option<String>,
    human_decision: Option<String>,
    human_decision_by: Option<String>,
    human_decision_at: Option<String>,
}

const DECISION_COLS: &str = "id, use_case, decision_type, state, kind, provider_id, provider_version, model_id, model_version, input_schema_version, feature_extractor_version, source_record_type, source_record_id, source_record_version, request_json, result_json, evidence_json, confidence, validation_status, validation_reason, duration_ms, requested_by, requested_at, trigger_event_id, expires_at, human_decision, human_decision_by, human_decision_at";

fn decision_from_row(r: &rusqlite::Row) -> rusqlite::Result<DecisionRow> {
    Ok(DecisionRow {
        id: r.get(0)?,
        use_case: r.get(1)?,
        decision_type: r.get(2)?,
        state: r.get(3)?,
        kind: r.get(4)?,
        provider_id: r.get(5)?,
        provider_version: r.get(6)?,
        model_id: r.get(7)?,
        model_version: r.get(8)?,
        input_schema_version: r.get(9)?,
        feature_extractor_version: r.get(10)?,
        source_record_type: r.get(11)?,
        source_record_id: r.get(12)?,
        source_record_version: r.get(13)?,
        request_json: r.get(14)?,
        result_json: r.get(15)?,
        evidence_json: r.get(16)?,
        confidence: r.get(17)?,
        validation_status: r.get(18)?,
        validation_reason: r.get(19)?,
        duration_ms: r.get(20)?,
        requested_by: r.get(21)?,
        requested_at: r.get(22)?,
        trigger_event_id: r.get(23)?,
        expires_at: r.get(24)?,
        human_decision: r.get(25)?,
        human_decision_by: r.get(26)?,
        human_decision_at: r.get(27)?,
    })
}

fn load_decision(conn: &Connection, id: &str) -> Result<DecisionRow, ApiError> {
    let sql = format!("SELECT {DECISION_COLS} FROM intel_decisions WHERE id = ?1");
    conn.query_row(&sql, params![id], decision_from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Decision not found: {id}")))
}

fn decision_json(conn: &Connection, row: &DecisionRow, audit_id: Option<String>) -> Value {
    let mut out = json!({
        "decisionId": row.id,
        "useCase": row.use_case,
        "schemaVersion": row.input_schema_version,
        "decisionType": row.decision_type,
        "state": row.state,
        "kind": row.kind,
        "providerId": row.provider_id,
        "providerVersion": row.provider_version,
        "modelId": row.model_id,
        "modelVersion": row.model_version,
        "featureExtractorVersion": row.feature_extractor_version,
        "sourceRecord": {
            "type": row.source_record_type,
            "id": row.source_record_id,
            "version": row.source_record_version,
        },
        "request": serde_json::from_str::<Value>(&row.request_json).unwrap_or(json!({})),
        "result": serde_json::from_str::<Value>(&row.result_json).unwrap_or(json!({})),
        "evidence": serde_json::from_str::<Value>(&row.evidence_json).unwrap_or(json!({})),
        "validationStatus": row.validation_status,
        "validationReason": row.validation_reason,
        "durationMs": row.duration_ms,
        "requestedBy": row.requested_by,
        "requestedAt": row.requested_at,
        "triggerEventId": row.trigger_event_id,
        "expiresAt": row.expires_at,
        "humanDecision": row.human_decision,
        "humanDecisionBy": row.human_decision_by,
        "humanDecisionAt": row.human_decision_at,
    });
    if let Some(c) = row.confidence {
        out["confidence"] = json!(c);
    }
    if let Some(a) = audit_id {
        out["auditRecordId"] = json!(a);
    }
    // Latest feedback, if any (read-only view of the human outcome).
    if let Ok(Some(fb)) = conn
        .query_row(
            "SELECT final_decision, correction_reason, note, reviewer, created_at FROM intel_feedback WHERE decision_id = ?1",
            params![row.id],
            |r| {
                Ok(json!({
                    "finalDecision": r.get::<_, String>(0)?,
                    "correctionReason": r.get::<_, String>(1)?,
                    "note": r.get::<_, String>(2)?,
                    "reviewer": r.get::<_, String>(3)?,
                    "createdAt": r.get::<_, String>(4)?,
                }))
            },
        )
        .optional()
    {
        out["feedback"] = fb;
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn store_decision(
    conn: &Connection,
    id: &str,
    use_case: &UseCaseRow,
    state: &str,
    kind: Option<&str>,
    provider_id: Option<&str>,
    provider_version: Option<&str>,
    model_id: Option<&str>,
    model_version: Option<&str>,
    source: &ExtractedFeatures,
    request_json: &Value,
    result_json: &Value,
    evidence_json: &Value,
    validation_status: &str,
    validation_reason: &str,
    duration_ms: i64,
    requested_by: &str,
    trigger_event_id: Option<&str>,
) -> Result<(), ApiError> {
    let now = now_str();
    conn.execute(
        "INSERT INTO intel_decisions(id, use_case, decision_type, state, kind, provider_id, provider_version, model_id, model_version, input_schema_version, feature_extractor_version, source_record_type, source_record_id, source_record_version, request_json, result_json, evidence_json, confidence, validation_status, validation_reason, duration_ms, requested_by, requested_at, trigger_event_id, expires_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, NULL, ?18, ?19, ?20, ?21, ?22, ?23, NULL, ?22, ?22)",
        params![
            id,
            use_case.use_case,
            use_case.decision_type,
            state,
            kind,
            provider_id,
            provider_version,
            model_id,
            model_version,
            use_case.schema_version,
            FEATURE_EXTRACTOR_VERSION,
            source.record_type,
            source.record_id,
            source.record_version,
            serde_json::to_string(request_json).map_err(ApiError::from)?,
            serde_json::to_string(result_json).map_err(ApiError::from)?,
            serde_json::to_string(evidence_json).map_err(ApiError::from)?,
            validation_status,
            validation_reason,
            duration_ms,
            requested_by,
            now,
            trigger_event_id,
        ],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// Validate provider output before storage or display (security doc
/// §5.1). A choice must be a member of the caller-supplied option
/// set; scores must be in range with a consistent band; the response
/// must reference the record version it was computed from.
fn validate_provider_output(
    conn: &Connection,
    use_case: &UseCaseRow,
    outcome: &ProviderOutcome,
) -> Result<(), String> {
    let ProviderOutcome::Decision { result, .. } = outcome else {
        return Ok(());
    };
    match use_case.use_case.as_str() {
        USE_CASE_CLASSIFICATION => {
            let choice = result
                .get("choice")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "classification result has no choice".to_string())?;
            let options: Vec<String> = use_case
                .option_set_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .and_then(|v| v.get("options").cloned())
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            if !options.iter().any(|o| o == choice) {
                return Err(format!(
                    "classification choice '{choice}' is outside the option set"
                ));
            }
            if !crate::itsm::CATEGORIES.contains(&choice) {
                return Err(format!(
                    "classification choice '{choice}' is not in the incident taxonomy"
                ));
            }
            Ok(())
        }
        USE_CASE_DUPLICATE => {
            let candidates = result
                .get("candidates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| "duplicate result has no candidates array".to_string())?;
            let (_, max_candidates) = duplicate_thresholds(use_case);
            if candidates.len() > max_candidates {
                return Err(format!(
                    "duplicate result has {} candidates, max is {max_candidates}",
                    candidates.len()
                ));
            }
            for c in candidates {
                let score = c
                    .get("score")
                    .and_then(|v| v.as_f64())
                    .ok_or_else(|| "duplicate candidate has no score".to_string())?;
                if !(0.0..=1.0).contains(&score) {
                    return Err(format!("duplicate score {score} is outside [0, 1]"));
                }
                let rid = c
                    .get("recordId")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "duplicate candidate has no recordId".to_string())?;
                let rver = c
                    .get("recordVersion")
                    .and_then(|v| v.as_i64())
                    .ok_or_else(|| "duplicate candidate has no recordVersion".to_string())?;
                // Record-version match: the candidate must still be at
                // the version the provider saw.
                let current: Option<i64> = conn
                    .query_row(
                        "SELECT version FROM itsm_incidents WHERE id = ?1",
                        params![rid],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|_| "candidate version check failed".to_string())?;
                match current {
                    Some(v) if v == rver => {}
                    Some(v) => {
                        return Err(format!(
                            "duplicate candidate {rid} changed version (saw {rver}, now {v})"
                        ))
                    }
                    None => return Err(format!("duplicate candidate {rid} no longer exists")),
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// Orchestrator (contracts §5.1) + decision IPC methods
// ---------------------------------------------------------------------------

/// The decision request id: caller-supplied for idempotency, else a
/// fresh UUID. Caller ids are restricted to safe characters so they
/// can never smuggle path/escape content into the record.
fn request_decision_id(params: &Value) -> Result<String, ApiError> {
    match itsm::p_opt_str(params, "decisionId") {
        Some(id)
            if !id.is_empty()
                && id.len() <= 64
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') =>
        {
            Ok(id.to_string())
        }
        Some(_) => Err(ApiError::validation(
            "decisionId must be at most 64 ASCII letters, digits, '-' or '_'",
        )),
        None => Ok(crypto::new_uuid()),
    }
}

/// `intel.decision.request` — the single entry point for a typed
/// decision. Context is always re-read in Rust from authoritative
/// records; no caller-supplied context is accepted (security doc
/// §6.5: record text is a field, never an instruction).
pub fn decision_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let record_type = itsm::p_str(params, "recordType")?.to_string();
    let (read_perm, _) = record_permissions(&record_type)
        .ok_or_else(|| ApiError::validation(format!("Unknown record type: {record_type}")))?;
    let ctx = engine.require_session(params, "intel.decision.request", Some(read_perm))?;
    let use_case_name = itsm::p_str(params, "useCase")?.to_string();
    let use_case = load_use_case(&engine.conn, &use_case_name)?;
    if let Some(v) = p_opt_i64(params, "schemaVersion") {
        if v != use_case.schema_version {
            return Err(ApiError::validation(format!(
                "Schema version mismatch for use case '{}': requested {}, current {}",
                use_case.use_case, v, use_case.schema_version
            )));
        }
    }
    let record_id = itsm::p_str(params, "recordId")?.to_string();
    let record_version = p_i64(params, "recordVersion")?;
    let decision_id = request_decision_id(params)?;
    // Idempotency: a caller-supplied decisionId that already exists
    // returns the stored decision (it must be for the same record).
    if let Ok(existing) = load_decision(&engine.conn, &decision_id) {
        if existing.source_record_type != record_type || existing.source_record_id != record_id {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "decisionId already exists for a different record",
            ));
        }
        return Ok(decision_json(&engine.conn, &existing, None));
    }

    let started = Instant::now();
    // Context preparation: re-read the record in Rust and check the
    // version the caller saw. A mismatch is a conflict, not a guess.
    // An extraction failure that is *data* (unredactable content)
    // produces a stored `failed` decision (contracts §6) instead of
    // a bare transport error: the failure is recorded, with its
    // reason, and auditable. A missing record is still an error —
    // there is no record to decide about.
    let mut extraction_failed: Option<String> = None;
    let source = match extract_features(&engine.conn, &record_type, &record_id) {
        Ok(f) => f,
        Err(e) if e.message.starts_with("Feature extraction refused") => {
            extraction_failed = Some(e.message);
            ExtractedFeatures {
                record_type: record_type.clone(),
                record_id: record_id.clone(),
                record_version,
                fields: json!({}),
                tokens: vec![],
            }
        }
        Err(e) => return Err(e),
    };
    if extraction_failed.is_none() && source.record_version != record_version {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!(
                "Record version mismatch: requested version {record_version}, current version {}",
                source.record_version
            ),
        ));
    }
    let request_json = json!({
        "decisionId": decision_id,
        "useCase": use_case.use_case,
        "schemaVersion": use_case.schema_version,
        "decisionType": use_case.decision_type,
        "sourceRecord": {"type": source.record_type, "id": source.record_id, "version": source.record_version},
        "context": source.fields,
    });

    // Policy validation, before any provider is invoked.
    let outcome: ProviderOutcome;
    let mut kind: Option<&str> = None;
    let mut provider_id: Option<String> = None;
    let mut provider_version: Option<String> = None;
    let mut model_id: Option<String> = None;
    let mut model_version: Option<String> = None;
    let mut state = STATE_PROPOSED;
    let mut validation_status = "validated";
    let mut validation_reason = String::new();
    let mut result_json = json!({});
    let mut evidence_json = json!({});

    if let Some(ref reason) = extraction_failed {
        // Orchestrator failure (contracts §6 `failed`): the decision
        // is recorded with the failure reason; no provider ran. The
        // outcome below is a placeholder only — the validation match
        // is skipped on this path — assigned so definite-assignment
        // holds for the provider branches below.
        outcome = ProviderOutcome::Abstention {
            reason: ABSTAIN_INSUFFICIENT_DATA.to_string(),
            detail: reason.clone(),
        };
        state = STATE_FAILED;
        validation_status = "failed";
        validation_reason = reason.clone();
        result_json = json!({});
        evidence_json = json!({"error": reason});
    } else if use_case.status == "gated" {
        // Change risk (S-14): gated until the sufficient-data rule
        // passes. The abstention is a decision record, not an error.
        outcome = ProviderOutcome::Abstention {
            reason: ABSTAIN_INSUFFICIENT_DATA.to_string(),
            detail: use_case.gate_reason.clone(),
        };
    } else if use_case.status != "active" {
        return Err(ApiError::validation(format!(
            "Use case '{}' is not active (status: {})",
            use_case.use_case, use_case.status
        )));
    } else {
        let provider_key = use_case.provider_id.clone().unwrap_or_default();
        let (pstatus, pversion, penabled) = load_provider(&engine.conn, &provider_key)?;
        provider_id = Some(provider_key.clone());
        provider_version = Some(pversion);
        if pstatus != "implemented" || penabled == 0 {
            outcome = ProviderOutcome::Abstention {
                reason: ABSTAIN_PROVIDER_UNAVAILABLE.to_string(),
                detail: stub_reason(&provider_key).to_string(),
            };
        } else if provider_key == PROVIDER_RULES {
            // Governance gate: the rules provider answers only while
            // its rule-pack card is active.
            if !active_rules_model_exists(&engine.conn, &use_case.use_case)? {
                outcome = ProviderOutcome::Abstention {
                    reason: ABSTAIN_PROVIDER_UNAVAILABLE.to_string(),
                    detail: "No active rule-pack card for this use case; the rules provider is not approved to answer."
                        .to_string(),
                };
            } else {
                let rules = RulesProvider;
                kind = Some(KIND_RULE_BASED);
                let row = rules_model_row(&engine.conn, &use_case.use_case)?;
                model_id = Some(row.0);
                model_version = Some(row.1);
                outcome = rules.infer(&engine.conn, &use_case.use_case, &source)?;
            }
        } else {
            outcome = ProviderOutcome::Abstention {
                reason: ABSTAIN_PROVIDER_UNAVAILABLE.to_string(),
                detail: format!("Provider '{provider_key}' has no Step 9 adapter."),
            };
        }
    }

    // A failed extraction has no provider outcome to validate; the
    // failed decision is already fully formed above.
    if extraction_failed.is_none() {
        match &outcome {
            ProviderOutcome::Decision { result, evidence } => {
                match validate_provider_output(&engine.conn, &use_case, &outcome) {
                    Ok(()) => {
                        result_json = result.clone();
                        evidence_json = evidence.clone();
                    }
                    Err(reason) => {
                        state = STATE_REJECTED_BY_VALIDATION;
                        validation_status = "rejected_by_validation";
                        validation_reason = reason;
                        evidence_json = evidence.clone();
                        // A rejected output never produces a surfaced
                        // recommendation — not even a partial one.
                        result_json = json!({});
                    }
                }
            }
            ProviderOutcome::Abstention { reason, detail } => {
                state = STATE_ABSTAINED;
                result_json = json!({"abstention": {"reason": reason, "detail": detail}});
                evidence_json = json!({"abstentionReason": reason, "detail": detail});
            }
        }
    }

    // Duration covers provider inference + orchestration (contracts
    // §4.2 `durationMs`), measured from request start.
    let duration_ms = started.elapsed().as_millis() as i64;
    itsm::in_tx(engine, |engine| {
        store_decision(
            &engine.conn,
            &decision_id,
            &use_case,
            state,
            kind,
            provider_id.as_deref(),
            provider_version.as_deref(),
            model_id.as_deref(),
            model_version.as_deref(),
            &source,
            &request_json,
            &result_json,
            &evidence_json,
            validation_status,
            &validation_reason,
            duration_ms,
            &ctx.username,
            None,
        )?;
        let _ = engine.audit(
            &ctx.username,
            "intel.decision.requested",
            &decision_id,
            state,
            &format!(
                "use case '{}' for {} {}",
                use_case.use_case, record_type, record_id
            ),
        );
        Ok(())
    })?;
    let audit_id = audit_id_after(engine);
    let row = load_decision(&engine.conn, &decision_id)?;
    Ok(decision_json(&engine.conn, &row, audit_id))
}

fn rules_model_row(conn: &Connection, use_case: &str) -> Result<(String, String), ApiError> {
    conn.query_row(
        "SELECT model_id, version FROM intel_models WHERE use_case = ?1 AND runtime = 'rules' AND status = 'active' ORDER BY updated_at DESC LIMIT 1",
        params![use_case],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation("No active rule-pack card for this use case"))
}

/// `intel.decision.list` — permission-filtered by source record type:
/// a caller sees only decisions about records they may read. The
/// `reviewQueue` filter returns proposed decisions that carry a
/// surfaced recommendation (non-empty candidates, or a choice).
pub fn decision_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "intel.decision.list", None)?;
    let use_case = itsm::p_opt_str(params, "useCase");
    let state = itsm::p_opt_str(params, "state");
    let source_id = itsm::p_opt_str(params, "sourceRecordId");
    let review_queue = itsm::p_bool(params, "reviewQueue", false);
    let limit = p_opt_i64(params, "limit").unwrap_or(100).clamp(1, 500) as usize;
    let offset = p_opt_i64(params, "offset").unwrap_or(0).max(0) as usize;
    let mut sql = format!("SELECT {DECISION_COLS} FROM intel_decisions WHERE 1 = 1");
    let mut args: Vec<String> = Vec::new();
    if let Some(u) = use_case {
        sql.push_str(" AND use_case = ?");
        args.push(u.to_string());
    }
    if let Some(s) = state {
        sql.push_str(" AND state = ?");
        args.push(s.to_string());
    }
    if let Some(s) = source_id {
        sql.push_str(" AND source_record_id = ?");
        args.push(s.to_string());
    }
    sql.push_str(" ORDER BY requested_at DESC, id DESC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), decision_from_row)
        .map_err(ApiError::from)?;
    let mut out: Vec<DecisionRow> = Vec::new();
    for row in rows {
        let row = row.map_err(ApiError::from)?;
        // Permission filter: the caller's session must hold the read
        // permission for the decision's source record type.
        let Some((read_perm, _)) = record_permissions(&row.source_record_type) else {
            continue;
        };
        if !ctx.has(read_perm) {
            continue;
        }
        if review_queue && !decision_needs_review(&row) {
            continue;
        }
        out.push(row);
    }
    let total = out.len();
    let page: Vec<Value> = out
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|r| decision_json(&engine.conn, &r, None))
        .collect();
    Ok(json!({"decisions": page, "total": total, "limit": limit, "offset": offset}))
}

/// A proposed decision needs human review only when it surfaced a
/// recommendation: duplicate candidates, or a classification choice.
/// An empty candidate list is a valid result ("no similar incidents
/// found"), not review work.
fn decision_needs_review(row: &DecisionRow) -> bool {
    if row.state != STATE_PROPOSED {
        return false;
    }
    let result: Value = serde_json::from_str(&row.result_json).unwrap_or(json!({}));
    if let Some(cands) = result.get("candidates").and_then(|v| v.as_array()) {
        return !cands.is_empty();
    }
    result.get("choice").is_some()
}

/// `intel.decision.get` — one decision, with its feedback if any.
pub fn decision_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "intel.decision.get", None)?;
    let row = load_decision(&engine.conn, itsm::p_str(params, "decisionId")?)?;
    let (read_perm, _) = record_permissions(&row.source_record_type)
        .ok_or_else(|| ApiError::validation("Unknown source record type on decision"))?;
    if !ctx.has(read_perm) {
        return Err(ApiError::denied(format!("Missing permission: {read_perm}")));
    }
    Ok(decision_json(&engine.conn, &row, None))
}

// ---------------------------------------------------------------------------
// Feedback (evaluation doc §6–§7)
// ---------------------------------------------------------------------------

/// `intel.feedback.record` — the only route by which operational
/// experience re-enters the system. It records the human outcome; it
/// never edits the original recommendation and never applies anything
/// to a record. Applying a suggestion stays a separate, human,
/// permission-checked ITSM action.
pub fn feedback_record(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "intel.feedback.record", None)?;
    let decision = load_decision(&engine.conn, itsm::p_str(params, "decisionId")?)?;
    let (_, write_perm) = record_permissions(&decision.source_record_type)
        .ok_or_else(|| ApiError::validation("Unknown source record type on decision"))?;
    if !ctx.has(write_perm) {
        return Err(ApiError::denied(format!(
            "Missing permission: {write_perm} (feedback requires write access to the source record)"
        )));
    }
    if decision.state != STATE_PROPOSED {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!(
                "Decision {} is in state '{}' and is not awaiting review",
                decision.id, decision.state
            ),
        ));
    }
    if decision.human_decision.is_some() {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!("Decision {} already has feedback recorded", decision.id),
        ));
    }
    let final_decision = itsm::p_str(params, "finalDecision")?.to_string();
    if ![FEEDBACK_ACCEPTED, FEEDBACK_EDITED, FEEDBACK_REJECTED].contains(&final_decision.as_str()) {
        return Err(ApiError::validation(
            "finalDecision must be accepted, edited, or rejected",
        ));
    }
    let correction_reason = itsm::p_opt_str(params, "correctionReason").unwrap_or("");
    if final_decision != FEEDBACK_ACCEPTED {
        if correction_reason.is_empty() {
            return Err(ApiError::validation(
                "A correction reason is required when a recommendation is edited or rejected (reason-less corrections cannot be curated)",
            ));
        }
        if !CORRECTION_REASONS.contains(&correction_reason) {
            return Err(ApiError::validation(format!(
                "Unknown correction reason: {correction_reason}"
            )));
        }
    }
    let final_values: Option<Value> = params.get("finalValues").cloned();
    if final_decision == FEEDBACK_EDITED && final_values.is_none() {
        return Err(ApiError::validation(
            "finalValues is required when a recommendation is edited",
        ));
    }
    let note_raw = itsm::p_opt_str(params, "note").unwrap_or("");
    // Feedback notes are redacted like any other stored text.
    let note = redact_field(note_raw, "note")?;
    let original = serde_json::from_str::<Value>(&decision.result_json).unwrap_or(json!({}));
    let feedback_id = crypto::new_uuid();
    let now = now_str();
    itsm::in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO intel_feedback(id, decision_id, original_recommendation_json, final_decision, final_values_json, correction_reason, note, reviewer, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    feedback_id,
                    decision.id,
                    serde_json::to_string(&original).map_err(ApiError::from)?,
                    final_decision,
                    final_values
                        .as_ref()
                        .map(|v| serde_json::to_string(v).map_err(ApiError::from))
                        .transpose()?,
                    correction_reason,
                    note,
                    ctx.username,
                    now,
                ],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE intel_decisions SET human_decision = ?1, human_decision_by = ?2, human_decision_at = ?3, updated_at = ?3 WHERE id = ?4",
                params![final_decision, ctx.username, now, decision.id],
            )
            .map_err(ApiError::from)?;
        let _ = engine.audit(
            &ctx.username,
            "intel.feedback.recorded",
            &decision.id,
            &final_decision,
            &format!(
                "use case '{}'; reason '{}'",
                decision.use_case, correction_reason
            ),
        );
        Ok(())
    })?;
    let row = load_decision(&engine.conn, &decision.id)?;
    Ok(decision_json(&engine.conn, &row, audit_id_after(engine)))
}

/// `intel.feedback.list` — admin view of the feedback pool (the
/// curation input). Requires `intel:admin`; per-decision feedback is
/// visible through `intel.decision.get` to anyone who may read the
/// source record.
pub fn feedback_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "intel.feedback.list", Some(PERM_INTEL_ADMIN))?;
    let decision_id = itsm::p_opt_str(params, "decisionId");
    let reviewer = itsm::p_opt_str(params, "reviewer");
    let limit = p_opt_i64(params, "limit").unwrap_or(100).clamp(1, 500);
    let mut sql =
        "SELECT f.id, f.decision_id, f.final_decision, f.correction_reason, f.note, f.reviewer, f.created_at, d.use_case FROM intel_feedback f JOIN intel_decisions d ON d.id = f.decision_id WHERE 1 = 1"
            .to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(d) = decision_id {
        sql.push_str(" AND f.decision_id = ?");
        args.push(d.to_string());
    }
    if let Some(r) = reviewer {
        sql.push_str(" AND f.reviewer = ?");
        args.push(r.to_string());
    }
    sql.push_str(" ORDER BY f.created_at DESC, f.id DESC LIMIT ?");
    args.push(limit.to_string());
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok(json!({
                "feedbackId": r.get::<_, String>(0)?,
                "decisionId": r.get::<_, String>(1)?,
                "finalDecision": r.get::<_, String>(2)?,
                "correctionReason": r.get::<_, String>(3)?,
                "note": r.get::<_, String>(4)?,
                "reviewer": r.get::<_, String>(5)?,
                "createdAt": r.get::<_, String>(6)?,
                "useCase": r.get::<_, String>(7)?,
            }))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({"feedback": out, "total": out.len()}))
}

// ---------------------------------------------------------------------------
// Feature extraction IPC
// ---------------------------------------------------------------------------

/// `intel.features.extract` — inspect the allow-listed, redacted
/// feature set for one record (what a provider would see). Read-only;
/// nothing is stored by this call.
pub fn features_extract(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let record_type = itsm::p_str(params, "recordType")?.to_string();
    let (read_perm, _) = record_permissions(&record_type)
        .ok_or_else(|| ApiError::validation(format!("Unknown record type: {record_type}")))?;
    let _ctx = engine.require_session(params, "intel.features.extract", Some(read_perm))?;
    let record_id = itsm::p_str(params, "recordId")?;
    let features = extract_features(&engine.conn, &record_type, record_id)?;
    Ok(features.to_json())
}

// ---------------------------------------------------------------------------
// Providers + status IPC
// ---------------------------------------------------------------------------

fn provider_json(conn: &Connection, provider_id: &str) -> Result<Value, ApiError> {
    let (display_name, kind, status, version, adapter_version, caps, use_cases, enabled, health, reason, notes) = conn
        .query_row(
            "SELECT display_name, kind, status, version, adapter_version, capabilities_json, use_cases_json, enabled, health, health_reason, notes FROM intel_providers WHERE provider_id = ?1",
            params![provider_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Unknown provider: {provider_id}")))?;
    // Health is live (provider object), not the stored seed columns.
    let (health, reason) = live_health(provider_id).unwrap_or((health, reason));
    Ok(json!({
        "providerId": provider_id,
        "displayName": display_name,
        "kind": kind,
        "status": status,
        "version": version,
        "adapterVersion": adapter_version,
        "capabilities": serde_json::from_str::<Value>(&caps).unwrap_or(json!([])),
        "useCases": serde_json::from_str::<Value>(&use_cases).unwrap_or(json!([])),
        "enabled": enabled != 0,
        "health": health,
        "healthReason": reason,
        "notes": notes,
    }))
}

/// `intel.provider.list` — every registered provider with its honest
/// state. Any signed-in user may read it.
pub fn provider_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "intel.provider.list", None)?;
    let mut stmt = engine
        .conn
        .prepare("SELECT provider_id FROM intel_providers ORDER BY provider_id ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(provider_json(&engine.conn, &row.map_err(ApiError::from)?)?);
    }
    Ok(json!({"providers": out}))
}

/// `intel.provider.health` — health for one provider.
pub fn provider_health(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "intel.provider.health", None)?;
    let provider_id = itsm::p_str(params, "providerId")?;
    let p = provider_json(&engine.conn, provider_id)?;
    Ok(json!({
        "providerId": provider_id,
        "health": p["health"],
        "reason": p["healthReason"],
        "status": p["status"],
        "version": p["version"],
    }))
}

/// `intel.status` — the intelligence summary: providers, use cases,
/// counts, and the D-08 cloud indicator (visible, and empty: no cloud
/// provider is approved, the allow-list starts empty).
pub fn status(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "intel.status", None)?;
    let providers = provider_list(engine, params)?;
    let mut stmt = engine
        .conn
        .prepare("SELECT use_case, decision_type, provider_id, status, schema_version, gate_reason FROM intel_use_cases ORDER BY use_case ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(json!({
                "useCase": r.get::<_, String>(0)?,
                "decisionType": r.get::<_, String>(1)?,
                "providerId": r.get::<_, Option<String>>(2)?,
                "status": r.get::<_, String>(3)?,
                "schemaVersion": r.get::<_, i64>(4)?,
                "gateReason": r.get::<_, String>(5)?,
            }))
        })
        .map_err(ApiError::from)?;
    let mut use_cases = Vec::new();
    for row in rows {
        use_cases.push(row.map_err(ApiError::from)?);
    }
    let by_state: HashMap<String, i64> = {
        let mut stmt = engine
            .conn
            .prepare("SELECT state, COUNT(*) FROM intel_decisions GROUP BY state")
            .map_err(ApiError::from)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(ApiError::from)?;
        let mut m = HashMap::new();
        for row in rows {
            let (s, n) = row.map_err(ApiError::from)?;
            m.insert(s, n);
        }
        m
    };
    let counts = |table: &str| -> i64 {
        engine
            .conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap_or(0)
    };
    Ok(json!({
        "featureExtractorVersion": FEATURE_EXTRACTOR_VERSION,
        "harnessVersion": HARNESS_VERSION,
        "providers": providers["providers"],
        "useCases": use_cases,
        "counts": {
            "decisionsByState": by_state,
            "models": counts("intel_models"),
            "datasets": counts("intel_datasets"),
            "datasetRows": counts("intel_dataset_rows"),
            "evaluations": counts("intel_evaluations"),
            "feedback": counts("intel_feedback"),
            // Step 10 prototype counts (migration v12; 0 on a Step 9
            // database — `counts` swallows a missing table as 0).
            "prototypeCheckpoints": counts("intel_prototype_checkpoints"),
            "prototypeRuns": counts("intel_prototype_runs"),
            // Step 12 counts (migration v14; 0 on a pre-v14 database).
            "comparisons": counts("intel_comparisons"),
            "calibrations": counts("intel_calibrations"),
            "gateVerdicts": counts("intel_gate_verdicts"),
        },
        "cloudInference": {
            "allowed": false,
            "activeProviders": [],
            "note": "D-08: local-only inference by default. No cloud provider is approved; the allow-list starts empty. A cloud provider needs explicit per-provider Admin opt-in + a visible indicator + per-call field exclusion, and is not built in Step 9.",
        },
        "autoAcceptance": {
            "enabledUseCases": [],
            "note": "Contracts §5.2: the low-risk auto-acceptance list starts empty — every decision requires human review in Step 9.",
        },
    }))
}

// ---------------------------------------------------------------------------
// Model governance (governance doc §3–§6)
// ---------------------------------------------------------------------------

const MODEL_COLS: &str = "id, model_id, version, use_case, kind, runtime, status, owner, input_schema_version, output_schema_version, feature_extractor_version, licence, training_provenance_json, evaluation_summary_json, min_records, calibration_status, integrity_sha256, registered_by, approved_by, approved_at, approval_conditions, evaluation_id, activated_at, review_due_at, limitations, created_at, updated_at";

fn model_from_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "modelId": r.get::<_, String>(1)?,
        "version": r.get::<_, String>(2)?,
        "useCase": r.get::<_, String>(3)?,
        "kind": r.get::<_, String>(4)?,
        "runtime": r.get::<_, String>(5)?,
        "status": r.get::<_, String>(6)?,
        "owner": r.get::<_, String>(7)?,
        "inputSchemaVersion": r.get::<_, i64>(8)?,
        "outputSchemaVersion": r.get::<_, i64>(9)?,
        "featureExtractorVersion": r.get::<_, i64>(10)?,
        "licence": r.get::<_, String>(11)?,
        "trainingProvenance": serde_json::from_str::<Value>(&r.get::<_, String>(12)?).unwrap_or(json!({})),
        "evaluationSummary": serde_json::from_str::<Value>(&r.get::<_, String>(13)?).unwrap_or(json!({})),
        "minRecords": r.get::<_, Option<i64>>(14)?,
        "calibrationStatus": r.get::<_, String>(15)?,
        "integritySha256": r.get::<_, Option<String>>(16)?,
        "registeredBy": r.get::<_, String>(17)?,
        "approvedBy": r.get::<_, Option<String>>(18)?,
        "approvedAt": r.get::<_, Option<String>>(19)?,
        "approvalConditions": r.get::<_, String>(20)?,
        "evaluationId": r.get::<_, Option<String>>(21)?,
        "activatedAt": r.get::<_, Option<String>>(22)?,
        "reviewDueAt": r.get::<_, Option<String>>(23)?,
        "limitations": r.get::<_, String>(24)?,
        "createdAt": r.get::<_, String>(25)?,
        "updatedAt": r.get::<_, String>(26)?,
    }))
}

fn load_model(conn: &Connection, model_id: &str, version: &str) -> Result<Value, ApiError> {
    let sql = format!("SELECT {MODEL_COLS} FROM intel_models WHERE model_id = ?1 AND version = ?2");
    conn.query_row(&sql, params![model_id, version], model_from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Model not found: {model_id} v{version}")))
}

fn require_admin(engine: &Engine, params: &Value, method: &str) -> Result<SessionCtx, ApiError> {
    engine.require_session(params, method, Some(PERM_INTEL_ADMIN))
}

/// `intel.model.list` / `intel.model.get` — model cards are readable
/// by intelligence admins (governance §8).
pub fn model_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.model.list")?;
    let use_case = itsm::p_opt_str(params, "useCase");
    let status = itsm::p_opt_str(params, "status");
    let mut sql = format!("SELECT {MODEL_COLS} FROM intel_models WHERE 1 = 1");
    let mut args: Vec<String> = Vec::new();
    if let Some(u) = use_case {
        sql.push_str(" AND use_case = ?");
        args.push(u.to_string());
    }
    if let Some(s) = status {
        sql.push_str(" AND status = ?");
        args.push(s.to_string());
    }
    sql.push_str(" ORDER BY use_case ASC, model_id ASC, version ASC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), model_from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({"models": out, "total": out.len()}))
}

pub fn model_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.model.get")?;
    load_model(
        &engine.conn,
        itsm::p_str(params, "modelId")?,
        itsm::p_str(params, "version")?,
    )
}

/// `intel.model.register` — create a model card, status `proposed`.
/// No model runs without a complete card (governance §1).
pub fn model_register(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.model.register")?;
    let model_id = itsm::valid_text(itsm::p_str(params, "modelId")?, "modelId", 128)?;
    let version = itsm::valid_text(itsm::p_str(params, "version")?, "version", 32)?;
    let use_case = itsm::p_str(params, "useCase")?.to_string();
    load_use_case(&engine.conn, &use_case)?;
    let kind = itsm::p_str(params, "kind")?.to_string();
    if !["rule_based", "statistical", "ml"].contains(&kind.as_str()) {
        return Err(ApiError::validation(
            "kind must be rule_based, statistical, or ml",
        ));
    }
    let runtime = itsm::p_str(params, "runtime")?.to_string();
    if !["rules", "statistical", "onnx", "laya-adapter"].contains(&runtime.as_str()) {
        return Err(ApiError::validation(
            "runtime must be rules, statistical, onnx, or laya-adapter",
        ));
    }
    let owner = itsm::valid_text(itsm::p_str(params, "owner")?, "owner", 128)?;
    let licence = itsm::p_opt_str(params, "licence").unwrap_or("").to_string();
    let empty_provenance = json!({});
    let provenance = p_obj(params, "trainingProvenance").unwrap_or(&empty_provenance);
    let limitations = itsm::p_opt_str(params, "limitations")
        .unwrap_or("")
        .to_string();
    let min_records = p_opt_i64(params, "minRecords");
    let calibration = itsm::p_opt_str(params, "calibrationStatus")
        .unwrap_or("not-applicable")
        .to_string();
    if !["calibrated", "uncalibrated", "not-applicable"].contains(&calibration.as_str()) {
        return Err(ApiError::validation(
            "calibrationStatus must be calibrated, uncalibrated, or not-applicable",
        ));
    }
    let id = crypto::new_uuid();
    let now = now_str();
    let inserted = engine
        .conn
        .execute(
            "INSERT INTO intel_models(id, model_id, version, use_case, kind, runtime, status, owner, input_schema_version, output_schema_version, feature_extractor_version, licence, training_provenance_json, evaluation_summary_json, min_records, calibration_status, registered_by, limitations, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'proposed', ?7, ?8, ?9, ?10, ?11, ?12, '{}', ?13, ?14, ?15, ?16, ?17, ?17)",
            params![
                id,
                model_id,
                version,
                use_case,
                kind,
                runtime,
                owner,
                p_opt_i64(params, "inputSchemaVersion").unwrap_or(1),
                p_opt_i64(params, "outputSchemaVersion").unwrap_or(1),
                FEATURE_EXTRACTOR_VERSION,
                licence,
                serde_json::to_string(provenance).map_err(ApiError::from)?,
                min_records,
                calibration,
                ctx.username,
                limitations,
                now,
            ],
        );
    if let Err(e) = inserted {
        if let rusqlite::Error::SqliteFailure(f, _) = &e {
            if f.code == rusqlite::ErrorCode::ConstraintViolation {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    format!("Model {model_id} v{version} already exists"),
                ));
            }
        }
        return Err(ApiError::from(e));
    }
    let _ = engine.audit(
        &ctx.username,
        "intel.model.registered",
        &format!("{model_id} v{version}"),
        "success",
        &format!("use case '{use_case}', runtime '{runtime}'"),
    );
    load_model(&engine.conn, &model_id, &version)
}

/// `intel.model.approve` — approval via the governance gate: the
/// version must have a *passed* evaluation, and the approver must not
/// be the model's owner or registrant (separation of duties,
/// governance §6). Approval ≠ activation.
pub fn model_approve(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.model.approve")?;
    let model_id = itsm::p_str(params, "modelId")?.to_string();
    let version = itsm::p_str(params, "version")?.to_string();
    let evaluation_id = itsm::p_str(params, "evaluationId")?.to_string();
    let model = load_model(&engine.conn, &model_id, &version)?;
    if model["status"] != "proposed" && model["status"] != "evaluating" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!(
                "Model {} v{} is in status '{}' and cannot be approved",
                model_id, version, model["status"]
            ),
        ));
    }
    if model["owner"] == ctx.username || model["registeredBy"] == ctx.username {
        return Err(ApiError::denied(
            "Separation of duties: the model owner/registrant cannot approve their own model",
        ));
    }
    let eval_row: Option<(String, String, i64)> = engine
        .conn
        .query_row(
            "SELECT model_id, model_version, passed FROM intel_evaluations WHERE evaluation_id = ?1",
            params![evaluation_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some((em, ev, passed)) = eval_row else {
        return Err(ApiError::validation(format!(
            "Evaluation not found: {evaluation_id}"
        )));
    };
    if em != model_id || ev != version {
        return Err(ApiError::validation(
            "Evaluation is for a different model version and cannot approve this one",
        ));
    }
    if passed == 0 {
        return Err(ApiError::validation(
            "Evaluation did not pass its gate; a failed evaluation cannot approve a model",
        ));
    }
    let conditions = itsm::p_opt_str(params, "conditions")
        .unwrap_or("")
        .to_string();
    let now = now_str();
    engine
        .conn
        .execute(
            "UPDATE intel_models SET status = 'approved', approved_by = ?1, approved_at = ?2, approval_conditions = ?3, evaluation_id = ?4, updated_at = ?2 WHERE model_id = ?5 AND version = ?6",
            params![ctx.username, now, conditions, evaluation_id, model_id, version],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "intel.model.approved",
        &format!("{model_id} v{version}"),
        "success",
        &format!("evaluation {evaluation_id} passed; conditions: {conditions}"),
    );
    load_model(&engine.conn, &model_id, &version)
}

/// `intel.model.activate` — activation is a separate, audited admin
/// action (approval ≠ activation). Only one active version per use
/// case: activating supersedes the currently active version, which
/// becomes `deprecated` (never edited in place).
pub fn model_activate(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.model.activate")?;
    let model_id = itsm::p_str(params, "modelId")?.to_string();
    let version = itsm::p_str(params, "version")?.to_string();
    let model = load_model(&engine.conn, &model_id, &version)?;
    if model["status"] != "approved" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!(
                "Model {} v{} is in status '{}'; only an approved model can be activated",
                model_id, version, model["status"]
            ),
        ));
    }
    let use_case = model["useCase"].as_str().unwrap_or("").to_string();
    let now = now_str();
    itsm::in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE intel_models SET status = 'deprecated', updated_at = ?1 WHERE use_case = ?2 AND status = 'active' AND NOT (model_id = ?3 AND version = ?4)",
                params![now, use_case, model_id, version],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE intel_models SET status = 'active', activated_at = ?1, updated_at = ?1 WHERE model_id = ?2 AND version = ?3",
                params![now, model_id, version],
            )
            .map_err(ApiError::from)?;
        let _ = engine.audit(
            &ctx.username,
            "intel.model.activated",
            &format!("{model_id} v{version}"),
            "success",
            &format!("use case '{use_case}'"),
        );
        Ok(())
    })?;
    load_model(&engine.conn, &model_id, &version)
}

fn model_transition(
    engine: &Engine,
    params: &Value,
    method: &str,
    action: &str,
    target: &str,
) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, method)?;
    let model_id = itsm::p_str(params, "modelId")?.to_string();
    let version = itsm::p_str(params, "version")?.to_string();
    let reason = itsm::valid_text(itsm::p_str(params, "reason")?, "reason", 500)?;
    let model = load_model(&engine.conn, &model_id, &version)?;
    let status = model["status"].as_str().unwrap_or("");
    if status == "retired" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "A retired model cannot change state",
        ));
    }
    if !MODEL_STATUSES.contains(&target) {
        return Err(ApiError::validation(format!(
            "Unknown model status: {target}"
        )));
    }
    if target == "quarantined" && status == "quarantined" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Model is already quarantined",
        ));
    }
    let now = now_str();
    engine
        .conn
        .execute(
            "UPDATE intel_models SET status = ?1, updated_at = ?2 WHERE model_id = ?3 AND version = ?4",
            params![target, now, model_id, version],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        action,
        &format!("{model_id} v{version}"),
        "success",
        &reason,
    );
    load_model(&engine.conn, &model_id, &version)
}

/// `intel.model.deprecate` — audited, reason required.
pub fn model_deprecate(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    model_transition(
        engine,
        params,
        "intel.model.deprecate",
        "intel.model.deprecated",
        "deprecated",
    )
}

/// `intel.model.quarantine` — stops inference immediately (the model
/// cannot return to active without a fresh evaluation + approval).
pub fn model_quarantine(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    model_transition(
        engine,
        params,
        "intel.model.quarantine",
        "intel.model.quarantined",
        "quarantined",
    )
}

/// `intel.model.rollback` — re-activate a previously approved version
/// (approved or deprecated, never quarantined/retired). Audited, with
/// a reason; the faulty version becomes deprecated.
pub fn model_rollback(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.model.rollback")?;
    let model_id = itsm::p_str(params, "modelId")?.to_string();
    let version = itsm::p_str(params, "version")?.to_string();
    let reason = itsm::valid_text(itsm::p_str(params, "reason")?, "reason", 500)?;
    let target = load_model(&engine.conn, &model_id, &version)?;
    let tstatus = target["status"].as_str().unwrap_or("");
    if !["approved", "deprecated"].contains(&tstatus) {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!(
                "Cannot roll back to {} v{} in status '{}'; only an approved or deprecated version can be re-activated",
                model_id, version, tstatus
            ),
        ));
    }
    let use_case = target["useCase"].as_str().unwrap_or("").to_string();
    let now = now_str();
    itsm::in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE intel_models SET status = 'deprecated', updated_at = ?1 WHERE use_case = ?2 AND status = 'active'",
                params![now, use_case],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "UPDATE intel_models SET status = 'active', activated_at = ?1, updated_at = ?1 WHERE model_id = ?2 AND version = ?3",
                params![now, model_id, version],
            )
            .map_err(ApiError::from)?;
        let _ = engine.audit(
            &ctx.username,
            "intel.model.rollback",
            &format!("{model_id} v{version}"),
            "success",
            &format!("use case '{use_case}': {reason}"),
        );
        Ok(())
    })?;
    load_model(&engine.conn, &model_id, &version)
}

// ---------------------------------------------------------------------------
// Datasets (evaluation doc §4; S-20)
// ---------------------------------------------------------------------------

fn next_dataset_id(conn: &Connection) -> Result<String, ApiError> {
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM intel_datasets", [], |r| r.get(0))
        .map_err(ApiError::from)?;
    Ok(format!("DS-{:06}", n + 1))
}

/// `intel.dataset.create` — one versioned dataset for one use case
/// and one split. Provenance (source, time range, inclusion criteria,
/// labelling method) is recorded at creation, never reconstructed.
pub fn dataset_create(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.dataset.create")?;
    let use_case = itsm::p_str(params, "useCase")?.to_string();
    load_use_case(&engine.conn, &use_case)?;
    let split = itsm::p_str(params, "split")?.to_string();
    if !DATASET_SPLITS.contains(&split.as_str()) {
        return Err(ApiError::validation(
            "split must be train, calibration, or held-out",
        ));
    }
    let empty_provenance = json!({});
    let provenance = p_obj(params, "provenance").unwrap_or(&empty_provenance);
    let source = provenance
        .get("source")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if source.is_empty() {
        return Err(ApiError::validation(
            "provenance.source is required (where the data came from)",
        ));
    }
    let id = crypto::new_uuid();
    let dataset_id = next_dataset_id(&engine.conn)?;
    let now = now_str();
    engine
        .conn
        .execute(
            "INSERT INTO intel_datasets(id, dataset_id, use_case, split, version, status, provenance_json, created_by, created_at) VALUES (?1, ?2, ?3, ?4, 1, 'active', ?5, ?6, ?7)",
            params![
                id,
                dataset_id,
                use_case,
                split,
                serde_json::to_string(provenance).map_err(ApiError::from)?,
                ctx.username,
                now,
            ],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "intel.dataset.created",
        &dataset_id,
        "success",
        &format!("use case '{use_case}', split '{split}'"),
    );
    dataset_get_by_id(engine, &id)
}

fn dataset_get_by_id(engine: &Engine, id: &str) -> Result<Value, ApiError> {
    let (dataset_id, use_case, split, version, status, provenance, row_count, created_by, created_at, quarantined_at, quarantine_reason) = engine
        .conn
        .query_row(
            "SELECT dataset_id, use_case, split, version, status, provenance_json, row_count, created_by, created_at, quarantined_at, quarantine_reason FROM intel_datasets WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, String>(10)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Dataset not found: {id}")))?;
    let mut stmt = engine
        .conn
        .prepare("SELECT record_id, record_type, record_version, label_json, features_json, source, added_by, added_at FROM intel_dataset_rows WHERE dataset_id = ?1 ORDER BY added_at ASC, id ASC LIMIT 100")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![id], |r| {
            Ok(json!({
                "recordId": r.get::<_, String>(0)?,
                "recordType": r.get::<_, String>(1)?,
                "recordVersion": r.get::<_, i64>(2)?,
                "label": serde_json::from_str::<Value>(&r.get::<_, String>(3)?).unwrap_or(json!({})),
                "features": serde_json::from_str::<Value>(&r.get::<_, String>(4)?).unwrap_or(json!({})),
                "source": r.get::<_, String>(5)?,
                "addedBy": r.get::<_, String>(6)?,
                "addedAt": r.get::<_, String>(7)?,
            }))
        })
        .map_err(ApiError::from)?;
    let mut out_rows = Vec::new();
    for row in rows {
        out_rows.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({
        "id": id,
        "datasetId": dataset_id,
        "useCase": use_case,
        "split": split,
        "version": version,
        "status": status,
        "provenance": serde_json::from_str::<Value>(&provenance).unwrap_or(json!({})),
        "rowCount": row_count,
        "createdBy": created_by,
        "createdAt": created_at,
        "quarantinedAt": quarantined_at,
        "quarantineReason": quarantine_reason,
        "rows": out_rows,
    }))
}

/// `intel.dataset.list` / `intel.dataset.get`.
pub fn dataset_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.dataset.list")?;
    let use_case = itsm::p_opt_str(params, "useCase");
    let split = itsm::p_opt_str(params, "split");
    let status = itsm::p_opt_str(params, "status");
    let mut sql = "SELECT id FROM intel_datasets WHERE 1 = 1".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(u) = use_case {
        sql.push_str(" AND use_case = ?");
        args.push(u.to_string());
    }
    if let Some(s) = split {
        sql.push_str(" AND split = ?");
        args.push(s.to_string());
    }
    if let Some(s) = status {
        sql.push_str(" AND status = ?");
        args.push(s.to_string());
    }
    sql.push_str(" ORDER BY created_at ASC, dataset_id ASC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            r.get::<_, String>(0)
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(dataset_get_by_id(engine, &row.map_err(ApiError::from)?)?);
    }
    Ok(json!({"datasets": out, "total": out.len()}))
}

pub fn dataset_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.dataset.get")?;
    let id = itsm::p_str(params, "datasetId")?;
    // Accept the stable dataset_id (DS-000001) or the row id.
    let row_id: Option<String> = engine
        .conn
        .query_row(
            "SELECT id FROM intel_datasets WHERE dataset_id = ?1 OR id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some(row_id) = row_id else {
        return Err(ApiError::validation(format!("Dataset not found: {id}")));
    };
    dataset_get_by_id(engine, &row_id)
}

/// Does a record of this type exist with this id? Used to tell a
/// genuine record reference (foreign key) from secret-shaped content
/// in dataset labels.
fn record_exists(conn: &Connection, record_type: &str, id: &str) -> Result<bool, ApiError> {
    let sql = match record_type {
        "incident" => "SELECT COUNT(*) FROM itsm_incidents WHERE id = ?1",
        "change" => "SELECT COUNT(*) FROM itsm_changes WHERE id = ?1",
        "problem" => "SELECT COUNT(*) FROM itsm_problems WHERE id = ?1",
        "request" => "SELECT COUNT(*) FROM itsm_requests WHERE id = ?1",
        "knowledge" => "SELECT COUNT(*) FROM itsm_knowledge_articles WHERE id = ?1",
        "user" => "SELECT COUNT(*) FROM users WHERE username = ?1",
        _ => return Ok(false),
    };
    let n: i64 = conn
        .query_row(sql, params![id], |r| r.get(0))
        .map_err(ApiError::from)?;
    Ok(n > 0)
}

/// Quarantine a dataset (S-20 data incident): the dataset stops being
/// usable for training/evaluation until an admin reviews and
/// unquarantines it. The quarantine itself is audited.
fn quarantine_dataset(
    engine: &Engine,
    dataset_id: &str,
    actor: &str,
    reason: &str,
    audit_action: &str,
) -> Result<(), ApiError> {
    let now = now_str();
    engine
        .conn
        .execute(
            "UPDATE intel_datasets SET status = 'quarantined', quarantined_at = ?1, quarantine_reason = ?2 WHERE id = ?3",
            params![now, reason, dataset_id],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(actor, audit_action, dataset_id, "success", reason);
    Ok(())
}

/// `intel.dataset.addRow` — add one labelled row. Enforces the
/// disjointness rule (S-20): a record id may appear in at most one
/// split per use case. The label is secret-scanned: if redaction
/// changes it, secret-shaped content was present — the row is
/// refused, the dataset is quarantined, and the incident is audited
/// (S-20: a secret in a dataset is a data incident).
pub fn dataset_add_row(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.dataset.addRow")?;
    let dataset_ref = itsm::p_str(params, "datasetId")?.to_string();
    let (ds_id, ds_use_case, ds_split, ds_status) = engine
        .conn
        .query_row(
            "SELECT id, use_case, split, status FROM intel_datasets WHERE dataset_id = ?1 OR id = ?1",
            params![dataset_ref],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Dataset not found: {dataset_ref}")))?;
    if ds_status != "active" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!("Dataset {dataset_ref} is '{ds_status}' and cannot accept rows"),
        ));
    }
    let record_type = itsm::p_str(params, "recordType")?.to_string();
    let record_id = itsm::p_str(params, "recordId")?.to_string();
    let label = p_obj(params, "label")?.clone();
    let source = itsm::p_opt_str(params, "source").unwrap_or("manual");
    if !["manual", "curated", "feedback"].contains(&source) {
        return Err(ApiError::validation(
            "source must be manual, curated, or feedback",
        ));
    }
    // The record type must be one the use case consumes.
    load_use_case(&engine.conn, &ds_use_case)?;
    let context: Value = serde_json::from_str(&load_context_schema(&engine.conn, &ds_use_case)?)
        .unwrap_or(json!({}));
    let allowed_types: Vec<String> = context
        .get("recordTypes")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if !allowed_types.iter().any(|t| t == &record_type) {
        return Err(ApiError::validation(format!(
            "Record type '{record_type}' is not consumed by use case '{}'",
            ds_use_case
        )));
    }
    // Disjointness: the record must not already live in a different
    // split of the same use case.
    let clash: Option<(String, String)> = engine
        .conn
        .query_row(
            "SELECT d.dataset_id, d.split FROM intel_datasets d JOIN intel_dataset_rows r ON r.dataset_id = d.id WHERE d.use_case = ?1 AND r.record_id = ?2 AND d.id <> ?3 LIMIT 1",
            params![ds_use_case, record_id, ds_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    if let Some((other_ds, other_split)) = clash {
        if other_split != ds_split {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                format!(
                    "Record {record_id} already lives in split '{other_split}' (dataset {other_ds}) of use case '{ds_use_case}'; splits are disjoint (S-20)"
                ),
            ));
        }
    }
    // S-20 secret scan on the caller-supplied label: redaction must
    // be a no-op on the label's non-reference content, or secret-shaped
    // content was present. A label string value that exactly equals an
    // existing record id is a foreign-key reference, not a secret, and
    // is neutralised before the scan — otherwise the high-entropy rule
    // flags every UUID record reference (a duplicate label legitimately
    // holds a record id). A `duplicateOf` value that does not reference
    // an existing record is a validation error, not a secret.
    if let Some(dup) = label.get("duplicateOf").and_then(|v| v.as_str()) {
        if !record_exists(&engine.conn, &record_type, dup)? {
            return Err(ApiError::validation(
                "label.duplicateOf does not reference an existing record",
            ));
        }
    }
    let mut scan_label = label.clone();
    if let Some(obj) = scan_label.as_object_mut() {
        for (_k, v) in obj.iter_mut() {
            if let Some(s) = v.as_str() {
                if record_exists(&engine.conn, &record_type, s)? {
                    *v = json!("RECORD_REF");
                }
            }
        }
    }
    let scan_str = serde_json::to_string(&scan_label).map_err(ApiError::from)?;
    let redacted = search::redact_text(&scan_str).map_err(|_| {
        ApiError::validation("Label contains content that cannot be redacted safely; row refused")
    })?;
    if redacted != scan_str {
        quarantine_dataset(
            engine,
            &ds_id,
            &ctx.username,
            "Secret-shaped content detected in a dataset label during ingest (S-20 data incident): row refused, dataset quarantined pending review.",
            "intel.dataset.secret_found",
        )?;
        return Err(ApiError::validation(
            "Secret-shaped content detected in the dataset label; the row was refused and the dataset quarantined as a data incident (S-20)",
        ));
    }
    // Features are extracted live (redacted, allow-listed) and stored
    // as the row's snapshot. The ORIGINAL label is stored (the scan
    // copy above is only for the secret check — a neutralised
    // duplicateOf reference must not overwrite the real record id,
    // or evaluation MRR could never match it).
    let label_str = serde_json::to_string(&label).map_err(ApiError::from)?;
    let features = extract_features(&engine.conn, &record_type, &record_id)?;
    let row_id = crypto::new_uuid();
    let now = now_str();
    let inserted = engine.conn.execute(
        "INSERT INTO intel_dataset_rows(id, dataset_id, record_id, record_type, record_version, label_json, features_json, source, added_by, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            row_id,
            ds_id,
            record_id,
            record_type,
            features.record_version,
            label_str,
            serde_json::to_string(&features.to_json()).map_err(ApiError::from)?,
            source,
            ctx.username,
            now,
        ],
    );
    if let Err(e) = inserted {
        if let rusqlite::Error::SqliteFailure(f, _) = &e {
            if f.code == rusqlite::ErrorCode::ConstraintViolation {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    format!("Record {record_id} is already in dataset {dataset_ref}"),
                ));
            }
        }
        return Err(ApiError::from(e));
    }
    engine
        .conn
        .execute(
            "UPDATE intel_datasets SET row_count = row_count + 1 WHERE id = ?1",
            params![ds_id],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "intel.dataset.row_added",
        &dataset_ref,
        "success",
        &format!(
            "record {record_id} ({record_type} v{})",
            features.record_version
        ),
    );
    dataset_get_by_id(engine, &ds_id)
}

fn load_context_schema(conn: &Connection, use_case: &str) -> Result<String, ApiError> {
    conn.query_row(
        "SELECT context_schema_json FROM intel_use_cases WHERE use_case = ?1",
        params![use_case],
        |r| r.get(0),
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Unknown use case: {use_case}")))
}

fn dataset_transition(
    engine: &Engine,
    params: &Value,
    method: &str,
    action: &str,
    target: &str,
) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, method)?;
    let dataset_ref = itsm::p_str(params, "datasetId")?.to_string();
    let reason = itsm::valid_text(itsm::p_str(params, "reason")?, "reason", 500)?;
    let ds_id: Option<(String, String)> = engine
        .conn
        .query_row(
            "SELECT id, status FROM intel_datasets WHERE dataset_id = ?1 OR id = ?1",
            params![dataset_ref],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some((ds_id, status)) = ds_id else {
        return Err(ApiError::validation(format!(
            "Dataset not found: {dataset_ref}"
        )));
    };
    if target == "quarantined" && status == "quarantined" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Dataset is already quarantined",
        ));
    }
    if target == "active" && status != "quarantined" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!("Dataset is '{status}'; only a quarantined dataset can be unquarantined"),
        ));
    }
    let now = now_str();
    if target == "quarantined" {
        quarantine_dataset(
            engine,
            &ds_id,
            &ctx.username,
            &reason,
            "intel.dataset.quarantined",
        )?;
    } else {
        engine
            .conn
            .execute(
                "UPDATE intel_datasets SET status = 'active', quarantined_at = NULL, quarantine_reason = '' WHERE id = ?1",
                params![ds_id],
            )
            .map_err(ApiError::from)?;
        let _ = engine.audit(
            &ctx.username,
            action,
            &dataset_ref,
            "success",
            &format!("{reason} (reviewed at {now})"),
        );
    }
    dataset_get_by_id(engine, &ds_id)
}

/// `intel.dataset.quarantine` / `intel.dataset.unquarantine` — admin,
/// reason required, audited.
pub fn dataset_quarantine(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    dataset_transition(
        engine,
        params,
        "intel.dataset.quarantine",
        "intel.dataset.quarantined",
        "quarantined",
    )
}

pub fn dataset_unquarantine(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    dataset_transition(
        engine,
        params,
        "intel.dataset.unquarantine",
        "intel.dataset.unquarantined",
        "active",
    )
}

// ---------------------------------------------------------------------------
// Evaluation harness (evaluation doc §3–§5, §8)
// ---------------------------------------------------------------------------

/// Evaluation thresholds for a run: the use case's stored thresholds
/// (set by `intel.usecase.thresholds.set`, Step 12) are the defaults;
/// per-run params override them; the Step 9 constants are the final
/// fallback. `pub(crate)` so the Step 12 comparison harness judges
/// every provider against the same stored thresholds.
pub(crate) fn eval_thresholds_with_defaults(params: &Value, stored: &Value) -> Value {
    let t = params.get("thresholds").cloned().unwrap_or(json!({}));
    let get = |k: &str, d: f64| -> f64 {
        t.get(k)
            .and_then(|v| v.as_f64())
            .or_else(|| stored.get(k).and_then(|v| v.as_f64()))
            .unwrap_or(d)
    };
    json!({
        "minPrecision": get("minPrecision", EVAL_DEFAULT_MIN_PRECISION),
        "minRecall": get("minRecall", EVAL_DEFAULT_MIN_RECALL),
        "minF1": get("minF1", EVAL_DEFAULT_MIN_F1),
        "maxFalsePositiveRate": get("maxFalsePositiveRate", EVAL_DEFAULT_MAX_FPR),
        "maxAbstentionRate": get("maxAbstentionRate", EVAL_DEFAULT_MAX_ABSTENTION),
    })
}

fn next_evaluation_id(conn: &Connection) -> Result<String, ApiError> {
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM intel_evaluations", [], |r| r.get(0))
        .map_err(ApiError::from)?;
    Ok(format!("EV-{:06}", n + 1))
}

/// Percentile of a latency sample. `pub(crate)` so the Step 10
/// prototype harness reports latency with the same definition as
/// the Step 9 harness instead of inventing its own.
pub(crate) fn percentile(mut values: Vec<f64>, p: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((p / 100.0) * (values.len() as f64 - 1.0)).round() as usize;
    values[idx.min(values.len() - 1)]
}

/// Outcome of running one provider over one dataset's rows: the
/// Step 9 harness metrics plus the run counts. `pub(crate)` so the
/// Step 12 model-comparison harness reports identical metrics for
/// every provider instead of re-implementing the harness.
pub(crate) struct EvalOutcome {
    pub metrics: Value,
    pub macro_precision: f64,
    pub macro_recall: f64,
    pub macro_f1: f64,
    pub fpr: f64,
    pub evaluated: i64,
    pub skipped: i64,
    pub abstention_rate: f64,
}

/// Run one provider over held-out (or calibration) dataset rows and
/// compute the Step 9 harness metrics — the shared core of
/// `intel.evaluation.run` and the Step 12 `intel.compare.run`.
/// Rows whose record is gone or unredactable are skipped and counted,
/// never guessed. Extracted verbatim from `evaluation_run` (Step 12);
/// behaviour is unchanged, only the call site moved.
pub(crate) fn run_provider_over_rows(
    conn: &Connection,
    use_case_name: &str,
    provider: &dyn IntelProvider,
    dataset_rows: &[(String, String, String)],
) -> Result<EvalOutcome, ApiError> {
    let mut evaluated = 0i64;
    let mut skipped = 0i64;
    let mut abstained = 0i64;
    let mut latencies: Vec<f64> = Vec::new();
    // Classification accounting: per-class TP/FP/FN + confusion.
    let mut per_class: HashMap<String, (i64, i64, i64)> = HashMap::new();
    let mut confusion: HashMap<String, HashMap<String, i64>> = HashMap::new();
    // Duplicate accounting: binary (duplicate found?) + MRR.
    let mut dup_tp = 0i64;
    let mut dup_fp = 0i64;
    let mut dup_fn = 0i64;
    let mut dup_tn = 0i64;
    let mut mrr_sum = 0.0f64;

    for (record_id, record_type, label_str) in dataset_rows.iter() {
        let label: Value = serde_json::from_str(label_str).unwrap_or(json!({}));
        let Ok(features) = extract_features(conn, record_type, record_id) else {
            // Record gone or unredactable now: skip, count, never guess.
            skipped += 1;
            continue;
        };
        let started = Instant::now();
        let outcome = provider.infer(conn, use_case_name, &features);
        latencies.push(started.elapsed().as_secs_f64() * 1000.0);
        let Ok(outcome) = outcome else {
            skipped += 1;
            continue;
        };
        evaluated += 1;
        match use_case_name {
            USE_CASE_CLASSIFICATION => {
                let actual = label
                    .get("category")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let predicted = match &outcome {
                    ProviderOutcome::Decision { result, .. } => result
                        .get("choice")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    ProviderOutcome::Abstention { .. } => {
                        abstained += 1;
                        "abstained".to_string()
                    }
                };
                *confusion
                    .entry(actual.clone())
                    .or_default()
                    .entry(predicted.clone())
                    .or_default() += 1;
                for class in crate::itsm::CATEGORIES {
                    let entry = per_class.entry((*class).to_string()).or_default();
                    if predicted == *class && actual == *class {
                        entry.0 += 1;
                    } else if predicted == *class {
                        entry.1 += 1;
                    } else if actual == *class {
                        entry.2 += 1;
                    }
                }
            }
            USE_CASE_DUPLICATE => {
                let actual_dup = label
                    .get("duplicateOf")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let (candidates, rank) = match &outcome {
                    ProviderOutcome::Decision { result, .. } => {
                        let cands = result
                            .get("candidates")
                            .and_then(|v| v.as_array())
                            .cloned()
                            .unwrap_or_default();
                        let rank = actual_dup.as_ref().and_then(|want| {
                            cands.iter().position(|c| {
                                c.get("recordId").and_then(|v| v.as_str()) == Some(want.as_str())
                            })
                        });
                        (cands, rank)
                    }
                    ProviderOutcome::Abstention { .. } => {
                        abstained += 1;
                        (Vec::new(), None)
                    }
                };
                let predicted_positive = !candidates.is_empty();
                let actual_positive = actual_dup.is_some();
                match (predicted_positive, actual_positive) {
                    (true, true) => dup_tp += 1,
                    (true, false) => dup_fp += 1,
                    (false, true) => dup_fn += 1,
                    (false, false) => dup_tn += 1,
                }
                if let Some(r) = rank {
                    mrr_sum += 1.0 / (r as f64 + 1.0);
                }
            }
            _ => {}
        }
    }

    let total = evaluated.max(1) as f64;
    let abstention_rate = abstained as f64 / total;
    let (metrics, macro_precision, macro_recall, macro_f1, fpr) = match use_case_name {
        USE_CASE_CLASSIFICATION => {
            let mut per: Value = json!({});
            let mut p_sum = 0.0;
            let mut r_sum = 0.0;
            let mut f_sum = 0.0;
            let mut classes = 0i64;
            let mut fp_total = 0i64;
            let mut tn_total = 0i64;
            for (class, (tp, fp, fun)) in &per_class {
                let tp_f = *tp as f64;
                let fp_f = *fp as f64;
                let fn_f = *fun as f64;
                let support = tp_f + fn_f;
                let p = if tp_f + fp_f > 0.0 {
                    tp_f / (tp_f + fp_f)
                } else {
                    0.0
                };
                let r = if support > 0.0 { tp_f / support } else { 0.0 };
                let f = if p + r > 0.0 {
                    2.0 * p * r / (p + r)
                } else {
                    0.0
                };
                per[class] = json!({"precision": p, "recall": r, "f1": f, "support": support});
                // Macro averages run over classes with support only:
                // a class no held-out row exercises must not drag the
                // headline metric to zero.
                if support > 0.0 {
                    p_sum += p;
                    r_sum += r;
                    f_sum += f;
                    classes += 1;
                }
                fp_total += *fp;
                // True negatives for this class: everything not this
                // class and not predicted as it.
                tn_total += evaluated - tp - fp - fun;
            }
            let n = classes.max(1) as f64;
            let mp = p_sum / n;
            let mr = r_sum / n;
            let mf = f_sum / n;
            let fpr = if fp_total + tn_total > 0 {
                fp_total as f64 / (fp_total + tn_total) as f64
            } else {
                0.0
            };
            (
                json!({
                    "perClass": per,
                    "macroPrecision": mp,
                    "macroRecall": mr,
                    "macroF1": mf,
                    "confusionMatrix": confusion,
                    "abstentionRate": abstention_rate,
                    "falsePositiveRate": fpr,
                    "coverage": evaluated as f64 / dataset_rows.len() as f64,
                    "latencyMs": {"p50": percentile(latencies.clone(), 50.0), "p95": percentile(latencies.clone(), 95.0)},
                }),
                mp,
                mr,
                mf,
                fpr,
            )
        }
        USE_CASE_DUPLICATE => {
            let tp = dup_tp as f64;
            let fp = dup_fp as f64;
            let fun = dup_fn as f64;
            let p = if tp + fp > 0.0 { tp / (tp + fp) } else { 0.0 };
            let r = if tp + fun > 0.0 { tp / (tp + fun) } else { 0.0 };
            let f = if p + r > 0.0 {
                2.0 * p * r / (p + r)
            } else {
                0.0
            };
            let fpr = if dup_fp + dup_tn > 0 {
                dup_fp as f64 / (dup_fp + dup_tn) as f64
            } else {
                0.0
            };
            let mrr = if dup_tp + dup_fn > 0 {
                mrr_sum / (dup_tp + dup_fn) as f64
            } else {
                0.0
            };
            (
                json!({
                    "precision": p,
                    "recall": r,
                    "f1": f,
                    "meanReciprocalRank": mrr,
                    "truePositives": dup_tp,
                    "falsePositives": dup_fp,
                    "falseNegatives": dup_fn,
                    "trueNegatives": dup_tn,
                    "abstentionRate": abstention_rate,
                    "falsePositiveRate": fpr,
                    "coverage": evaluated as f64 / dataset_rows.len() as f64,
                    "latencyMs": {"p50": percentile(latencies.clone(), 50.0), "p95": percentile(latencies.clone(), 95.0)},
                }),
                p,
                r,
                f,
                fpr,
            )
        }
        _ => (json!({}), 0.0, 0.0, 0.0, 0.0),
    };

    Ok(EvalOutcome {
        metrics,
        macro_precision,
        macro_recall,
        macro_f1,
        fpr,
        evaluated,
        skipped,
        abstention_rate,
    })
}

/// `intel.evaluation.run` — run a provider over a held-out dataset and
/// record the metrics against thresholds fixed *before* the run. The
/// evaluated provider in Step 9 is the rules provider; the baseline is
/// the same rules provider (no ML model exists to beat it), so the
/// baseline margin is recorded as 0 with that note — never invented.
pub fn evaluation_run(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.evaluation.run")?;
    let use_case_name = itsm::p_str(params, "useCase")?.to_string();
    let use_case = load_use_case(&engine.conn, &use_case_name)?;
    let model_id = itsm::p_str(params, "modelId")?.to_string();
    let model_version = itsm::p_str(params, "version")?.to_string();
    let model = load_model(&engine.conn, &model_id, &model_version)?;
    if model["useCase"] != use_case_name {
        return Err(ApiError::validation(
            "Model serves a different use case than the one being evaluated",
        ));
    }
    if model["status"] == "retired" || model["status"] == "quarantined" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!(
                "Model {} v{} is '{}' and cannot be evaluated",
                model_id, model_version, model["status"]
            ),
        ));
    }
    let dataset_ref = itsm::p_str(params, "datasetId")?.to_string();
    let (ds_id, ds_use_case, ds_split, ds_version, ds_status) = engine
        .conn
        .query_row(
            "SELECT id, use_case, split, version, status FROM intel_datasets WHERE dataset_id = ?1 OR id = ?1",
            params![dataset_ref],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Dataset not found: {dataset_ref}")))?;
    if ds_use_case != use_case_name {
        return Err(ApiError::validation(
            "Dataset belongs to a different use case",
        ));
    }
    if ds_split != "held-out" {
        return Err(ApiError::validation(
            "Performance is reported on a held-out set only (evaluation doc §3); this dataset is not held-out",
        ));
    }
    if ds_status != "active" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!("Dataset {dataset_ref} is '{ds_status}' and cannot be evaluated"),
        ));
    }
    // The Step 9 harness can only run the rules provider. A stub or
    // gated use case has no runnable provider: refuse, don't fake.
    if use_case.status != "active" || use_case.provider_id.as_deref() != Some(PROVIDER_RULES) {
        return Err(ApiError::validation(format!(
            "Use case '{}' has no runnable provider in Step 9 (status: {}); evaluation cannot run",
            use_case_name, use_case.status
        )));
    }
    if !active_rules_model_exists(&engine.conn, &use_case_name)? {
        return Err(ApiError::validation(
            "No active rule-pack card for this use case; evaluation cannot run",
        ));
    }
    let stored_thresholds: Value =
        serde_json::from_str(&use_case.thresholds_json).unwrap_or(json!({}));
    let thresholds = eval_thresholds_with_defaults(params, &stored_thresholds);
    let notes = itsm::p_opt_str(params, "notes").unwrap_or("").to_string();

    let mut stmt = engine
        .conn
        .prepare("SELECT record_id, record_type, label_json FROM intel_dataset_rows WHERE dataset_id = ?1 ORDER BY added_at ASC, id ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![ds_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut dataset_rows: Vec<(String, String, String)> = Vec::new();
    for row in rows {
        dataset_rows.push(row.map_err(ApiError::from)?);
    }
    if dataset_rows.is_empty() {
        return Err(ApiError::validation(
            "Dataset has no rows; an evaluation on zero rows proves nothing",
        ));
    }

    let rules = RulesProvider;
    let EvalOutcome {
        metrics,
        macro_precision,
        macro_recall,
        macro_f1,
        fpr,
        evaluated,
        skipped,
        abstention_rate,
        ..
    } = run_provider_over_rows(&engine.conn, &use_case_name, &rules, &dataset_rows)?;
    let passed = macro_precision >= thresholds["minPrecision"].as_f64().unwrap_or(0.0)
        && macro_recall >= thresholds["minRecall"].as_f64().unwrap_or(0.0)
        && macro_f1 >= thresholds["minF1"].as_f64().unwrap_or(0.0)
        && fpr <= thresholds["maxFalsePositiveRate"].as_f64().unwrap_or(1.0)
        && abstention_rate <= thresholds["maxAbstentionRate"].as_f64().unwrap_or(1.0);
    // Baseline: the rules provider itself (Step 9). No ML model exists
    // to beat it; margin 0, recorded with the note.
    let baseline_metrics = metrics.clone();
    let evaluation_id = next_evaluation_id(&engine.conn)?;
    let id = crypto::new_uuid();
    let now = now_str();
    let full_notes = if notes.is_empty() {
        "Baseline is the rules provider itself (Step 9): no ML model exists to beat it; baseline margin is 0 by construction.".to_string()
    } else {
        format!("{notes} Baseline is the rules provider itself (Step 9): no ML model exists to beat it; baseline margin is 0 by construction.")
    };
    engine
        .conn
        .execute(
            "INSERT INTO intel_evaluations(id, evaluation_id, use_case, model_id, model_version, dataset_id, dataset_version, harness_version, thresholds_json, metrics_json, baseline_metrics_json, baseline_margin, calibration_status, passed, rows_evaluated, rows_skipped, evaluated_by, evaluated_at, notes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, 'not-applicable', ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                id,
                evaluation_id,
                use_case_name,
                model_id,
                model_version,
                dataset_ref,
                ds_version,
                HARNESS_VERSION,
                serde_json::to_string(&thresholds).map_err(ApiError::from)?,
                serde_json::to_string(&metrics).map_err(ApiError::from)?,
                serde_json::to_string(&baseline_metrics).map_err(ApiError::from)?,
                if passed { 1 } else { 0 },
                evaluated,
                skipped,
                ctx.username,
                now,
                full_notes,
            ],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "intel.evaluation.completed",
        &evaluation_id,
        if passed { "passed" } else { "failed" },
        &format!(
            "use case '{}', model {} v{}, dataset {} (held-out, {} rows evaluated, {} skipped)",
            use_case_name, model_id, model_version, dataset_ref, evaluated, skipped
        ),
    );
    // Record the evaluation summary on the model card (governance §3.3).
    let _ = engine.conn.execute(
        "UPDATE intel_models SET evaluation_summary_json = ?1, updated_at = ?2 WHERE model_id = ?3 AND version = ?4",
        params![
            serde_json::to_string(&json!({
                "evaluationId": evaluation_id,
                "datasetId": dataset_ref,
                "metrics": metrics,
                "passed": passed,
                "evaluatedAt": now,
            }))
            .map_err(ApiError::from)?,
            now,
            model_id,
            model_version,
        ],
    );
    evaluation_get_by_id(engine, &id)
}

fn evaluation_get_by_id(engine: &Engine, id: &str) -> Result<Value, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT evaluation_id, use_case, model_id, model_version, dataset_id, dataset_version, harness_version, thresholds_json, metrics_json, baseline_metrics_json, baseline_margin, calibration_status, passed, rows_evaluated, rows_skipped, evaluated_by, evaluated_at, notes FROM intel_evaluations WHERE id = ?1",
            params![id],
            |r| {
                Ok(json!({
                    "evaluationId": r.get::<_, String>(0)?,
                    "useCase": r.get::<_, String>(1)?,
                    "modelId": r.get::<_, String>(2)?,
                    "modelVersion": r.get::<_, String>(3)?,
                    "datasetId": r.get::<_, String>(4)?,
                    "datasetVersion": r.get::<_, i64>(5)?,
                    "harnessVersion": r.get::<_, String>(6)?,
                    "thresholds": serde_json::from_str::<Value>(&r.get::<_, String>(7)?).unwrap_or(json!({})),
                    "metrics": serde_json::from_str::<Value>(&r.get::<_, String>(8)?).unwrap_or(json!({})),
                    "baselineMetrics": serde_json::from_str::<Value>(&r.get::<_, String>(9)?).unwrap_or(json!({})),
                    "baselineMargin": r.get::<_, Option<f64>>(10)?,
                    "calibrationStatus": r.get::<_, String>(11)?,
                    "passed": r.get::<_, i64>(12)? != 0,
                    "rowsEvaluated": r.get::<_, i64>(13)?,
                    "rowsSkipped": r.get::<_, i64>(14)?,
                    "evaluatedBy": r.get::<_, String>(15)?,
                    "evaluatedAt": r.get::<_, String>(16)?,
                    "notes": r.get::<_, String>(17)?,
                }))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Evaluation not found: {id}")))
}

/// `intel.evaluation.list` / `intel.evaluation.get`.
pub fn evaluation_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.evaluation.list")?;
    let use_case = itsm::p_opt_str(params, "useCase");
    let model_id = itsm::p_opt_str(params, "modelId");
    let mut sql = "SELECT id FROM intel_evaluations WHERE 1 = 1".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(u) = use_case {
        sql.push_str(" AND use_case = ?");
        args.push(u.to_string());
    }
    if let Some(m) = model_id {
        sql.push_str(" AND model_id = ?");
        args.push(m.to_string());
    }
    sql.push_str(" ORDER BY evaluated_at DESC, evaluation_id DESC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            r.get::<_, String>(0)
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(evaluation_get_by_id(engine, &row.map_err(ApiError::from)?)?);
    }
    Ok(json!({"evaluations": out, "total": out.len()}))
}

pub fn evaluation_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.evaluation.get")?;
    let id = itsm::p_str(params, "evaluationId")?;
    let row_id: Option<String> = engine
        .conn
        .query_row(
            "SELECT id FROM intel_evaluations WHERE evaluation_id = ?1 OR id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some(row_id) = row_id else {
        return Err(ApiError::validation(format!("Evaluation not found: {id}")));
    };
    evaluation_get_by_id(engine, &row_id)
}

// ---------------------------------------------------------------------------
// Event consumer (Step 5 outbox; consumer contract: idempotency by
// event id, replay from the outbox, per-aggregate ordering)
// ---------------------------------------------------------------------------

/// Consumer error taxonomy, mirroring `search::SearchIndexError`.
pub enum IntelConsumerError {
    Retryable(String),
    Terminal(String),
}

/// Apply one outbox event for the `intel` consumer. Only
/// `itsm.incident.created` generates suggestions (S-13/S-14 update):
/// duplicate detection over the new incident, stored as a `proposed`
/// decision when candidates exist. Idempotent by `trigger_event_id`:
/// a re-delivered event finds the existing decision and skips.
/// Suggestions only — never auto-merge, never auto-apply. Events for
/// other types, and incidents that are gone by dispatch time, are
/// no-ops. A record whose text cannot be redacted is a Terminal
/// failure (dead-letter, like the search consumer's poison record).
/// Apply one outbox event for the `intel` consumer. Only
/// `itsm.incident.created` generates suggestions (S-13/S-14): since
/// Step 12, both active use cases — duplicate detection AND triage
/// classification — run over the new incident, each stored as a
/// `proposed` decision only when it surfaces a recommendation
/// (duplicate: candidates exist; classification: a choice was made).
/// Abstentions store nothing (consistent with the duplicate
/// no-candidate rule): an abstention is not review work. Idempotent
/// per (trigger_event_id, use case): a re-delivered event finds the
/// existing decision and skips. Suggestions only — never auto-merge,
/// never auto-apply, never auto-classify a record. Events for other
/// types, and incidents that are gone by dispatch time, are no-ops.
/// A record whose text cannot be redacted is a Terminal failure
/// (dead-letter, like the search consumer's poison record).
pub(crate) fn apply_event(engine: &Engine, row: &OutboxRow) -> Result<(), IntelConsumerError> {
    if row.event_type != "itsm.incident.created" {
        return Ok(());
    }
    // The record must still exist and be readable at dispatch time.
    // A gone/deleted record is a no-op; a record whose text cannot be
    // redacted is a Terminal failure (dead-letter, like the search
    // consumer's poison record) — never index unredacted text.
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM itsm_incidents WHERE (id = ?1 OR number = ?1) AND deleted_at IS NULL",
            params![row.entity_id],
            |r| r.get(0),
        )
        .map_err(|e| IntelConsumerError::Retryable(e.to_string()))?;
    if exists == 0 {
        return Ok(());
    }
    let source = match extract_features(&engine.conn, "incident", &row.entity_id) {
        Ok(f) => f,
        Err(e) if e.message.starts_with("Feature extraction refused") => {
            return Err(IntelConsumerError::Terminal(e.message));
        }
        Err(e) => return Err(IntelConsumerError::Retryable(e.message)),
    };
    // One suggestion set per use case per triggering event (consumer
    // contract §5.2 idempotency, per use case since Step 12).
    for use_case_name in [USE_CASE_DUPLICATE, USE_CASE_CLASSIFICATION] {
        generate_event_suggestion(engine, row, use_case_name, &source)?;
    }
    Ok(())
}

/// Generate one use case's suggestion for a new-incident event and
/// store it as a `proposed` decision when it surfaces a
/// recommendation. Shared by the duplicate and classification arms
/// of `apply_event` (Step 12): the only difference between the arms
/// is what counts as "surfaced".
fn generate_event_suggestion(
    engine: &Engine,
    row: &OutboxRow,
    use_case_name: &str,
    source: &ExtractedFeatures,
) -> Result<(), IntelConsumerError> {
    let already: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM intel_decisions WHERE trigger_event_id = ?1 AND use_case = ?2",
            params![row.event_id, use_case_name],
            |r| r.get(0),
        )
        .map_err(|e| IntelConsumerError::Retryable(e.to_string()))?;
    if already > 0 {
        return Ok(());
    }
    let use_case = match load_use_case(&engine.conn, use_case_name) {
        Ok(u) => u,
        Err(e) => return Err(IntelConsumerError::Retryable(e.message)),
    };
    if use_case.status != "active" {
        return Ok(());
    }
    let rules = RulesProvider;
    let outcome = match rules.infer(&engine.conn, use_case_name, source) {
        Ok(o) => o,
        Err(e) => return Err(IntelConsumerError::Retryable(e.message)),
    };
    if let Err(reason) = validate_provider_output(&engine.conn, &use_case, &outcome) {
        return Err(IntelConsumerError::Terminal(format!(
            "{use_case_name} output failed validation: {reason}"
        )));
    }
    let ProviderOutcome::Decision { result, evidence } = outcome else {
        // Abstention (e.g. classification with no keyword match):
        // nothing is stored — an abstention is not review work.
        return Ok(());
    };
    if use_case_name == USE_CASE_DUPLICATE {
        let candidates = result
            .get("candidates")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if candidates.is_empty() {
            // No similar incidents: no decision is stored (a
            // no-candidate result is not review work). On-demand
            // request still returns the empty result for the same
            // record.
            return Ok(());
        }
    }
    let model = rules_model_row(&engine.conn, use_case_name)
        .map_err(|e| IntelConsumerError::Retryable(e.message))?;
    let (_, rules_version, _) = load_provider(&engine.conn, PROVIDER_RULES)
        .map_err(|e| IntelConsumerError::Retryable(e.message))?;
    let decision_id = crypto::new_uuid();
    let request_json = json!({
        "decisionId": decision_id,
        "useCase": use_case.use_case,
        "schemaVersion": use_case.schema_version,
        "decisionType": use_case.decision_type,
        "sourceRecord": {"type": source.record_type, "id": source.record_id, "version": source.record_version},
        "context": source.fields,
    });
    itsm::in_tx(engine, |engine| {
        store_decision(
            &engine.conn,
            &decision_id,
            &use_case,
            STATE_PROPOSED,
            Some(KIND_RULE_BASED),
            Some(PROVIDER_RULES),
            Some(&rules_version),
            Some(&model.0),
            Some(&model.1),
            source,
            &request_json,
            &result,
            &evidence,
            "validated",
            "",
            0,
            "system:event",
            Some(&row.event_id),
        )?;
        let _ = engine.audit(
            "system:event",
            "intel.decision.requested",
            &decision_id,
            STATE_PROPOSED,
            &format!(
                "use case '{}' for incident {} (triggered by event {})",
                use_case_name, source.record_id, row.event_id
            ),
        );
        Ok(())
    })
    .map_err(|e| IntelConsumerError::Retryable(e.message))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&mut conn).unwrap();
        conn
    }

    fn insert_incident(
        conn: &Connection,
        id: &str,
        number: &str,
        title: &str,
        description: &str,
        category: &str,
    ) {
        conn.execute(
            "INSERT INTO itsm_incidents(id, number, version, title, description, category, subcategory, service, configuration_item_id, impact, urgency, priority, reporter_id, lifecycle_state, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, NULL, NULL, NULL, 1, 1, 'P3', 'admin', 'new', 'admin', '2026-12-01T00:00:00Z', 'admin', '2026-12-01T00:00:00Z')",
            params![id, number, title, description, category],
        )
        .unwrap();
    }

    #[test]
    fn tokenize_is_deterministic_and_drops_stopwords() {
        let a = tokenize("BGP flapping on edge-01, the core switch is down!");
        let b = tokenize("BGP flapping on edge-01, the core switch is down!");
        assert_eq!(a, b);
        assert!(a.contains(&"bgp".to_string()));
        assert!(a.contains(&"flapping".to_string()));
        assert!(!a.contains(&"the".to_string()));
        assert!(!a.contains(&"on".to_string()));
        // Sorted + deduped.
        let mut sorted = a.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(a, sorted);
    }

    #[test]
    fn feature_extraction_is_allow_list_only_and_redacted() {
        let conn = test_conn();
        insert_incident(
            &conn,
            "inc_feat",
            "INC-000001",
            "Core switch down",
            "The core switch stopped responding. api_key = \"sk_live_abcdef0123456789\" — do not share.",
            "network.device-down",
        );
        // A non-allow-listed free-text field (resolution_notes) must
        // never appear in features, even when it holds a marker.
        conn.execute(
            "UPDATE itsm_incidents SET resolution_notes = 'MARKER_SECRET_TEXT' WHERE id = 'inc_feat'",
            [],
        )
        .unwrap();
        let f = extract_features(&conn, "incident", "inc_feat").unwrap();
        let text = serde_json::to_string(&f.to_json()).unwrap();
        assert!(
            !text.contains("sk_live_abcdef0123456789"),
            "secret leaked into features"
        );
        assert!(text.contains("[REDACTED]"), "secret was not redacted");
        assert!(
            !text.contains("MARKER_SECRET_TEXT"),
            "non-allow-listed field leaked"
        );
        assert!(!text.contains("resolution_notes"), "field name leaked");
        assert_eq!(f.fields["category"], "network.device-down");
        // Reporter identity is hashed, never raw.
        assert_ne!(f.fields["reporterHash"].as_str().unwrap(), "admin");
        assert_eq!(f.fields["reporterHash"].as_str().unwrap().len(), 16);
        assert_eq!(f.record_version, 1);
    }

    #[test]
    fn redaction_fails_closed_on_unterminated_pem() {
        let conn = test_conn();
        insert_incident(
            &conn,
            "inc_pem",
            "INC-000002",
            "Key pasted into ticket",
            "-----BEGIN PRIVATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASC\n(no END line)",
            "other",
        );
        let err = extract_features(&conn, "incident", "inc_pem").unwrap_err();
        assert!(
            err.message.contains("cannot be redacted safely"),
            "unexpected error: {}",
            err.message
        );
    }

    #[test]
    fn duplicate_detection_finds_similar_incident_only() {
        let conn = test_conn();
        insert_incident(
            &conn,
            "inc_a",
            "INC-000010",
            "BGP flapping on edge-01",
            "BGP sessions on edge-01 flap every few minutes, routes drop.",
            "network.routing-switching",
        );
        insert_incident(
            &conn,
            "inc_b",
            "INC-000011",
            "BGP flapping on edge-02",
            "BGP sessions on edge-02 flap every few minutes, routes drop.",
            "network.routing-switching",
        );
        insert_incident(
            &conn,
            "inc_c",
            "INC-000012",
            "Printer jam on floor 3",
            "The office printer keeps jamming when printing large jobs.",
            "other",
        );
        let source = extract_features(&conn, "incident", "inc_a").unwrap();
        let rules = RulesProvider;
        let outcome = rules.infer(&conn, USE_CASE_DUPLICATE, &source).unwrap();
        let ProviderOutcome::Decision { result, evidence } = outcome else {
            panic!("expected a decision, got abstention");
        };
        let cands = result["candidates"].as_array().unwrap();
        assert_eq!(
            cands.len(),
            1,
            "only the similar incident qualifies: {result}"
        );
        assert_eq!(cands[0]["recordId"], "inc_b");
        let score = cands[0]["score"].as_f64().unwrap();
        assert!((0.35..=1.0).contains(&score), "score {score} out of range");
        assert_eq!(cands[0]["evidence"]["categoryMatch"], true);
        assert_eq!(evidence["ruleId"], "duplicate-token-overlap-v1");
        assert_eq!(evidence["threshold"], DUPLICATE_MIN_SIMILARITY);
    }

    #[test]
    fn classification_keyword_rules_and_abstention() {
        let conn = test_conn();
        insert_incident(
            &conn,
            "inc_cls",
            "INC-000020",
            "BGP flapping on edge-01",
            "Routes drop when the session flaps.",
            "network.routing-switching",
        );
        let source = extract_features(&conn, "incident", "inc_cls").unwrap();
        let rules = RulesProvider;
        let outcome = rules
            .infer(&conn, USE_CASE_CLASSIFICATION, &source)
            .unwrap();
        let ProviderOutcome::Decision { result, evidence } = outcome else {
            panic!("expected a classification decision");
        };
        assert_eq!(result["choice"], "network.routing-switching");
        assert!(evidence["matchedStems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "bgp"));

        // No keyword matches: the provider abstains rather than
        // guessing — abstention is a successful outcome.
        insert_incident(
            &conn,
            "inc_nomatch",
            "INC-000021",
            "Office plants need watering",
            "The ferns on the third floor look thirsty.",
            "other",
        );
        let source = extract_features(&conn, "incident", "inc_nomatch").unwrap();
        let outcome = rules
            .infer(&conn, USE_CASE_CLASSIFICATION, &source)
            .unwrap();
        match outcome {
            ProviderOutcome::Abstention { reason, .. } => {
                assert_eq!(reason, ABSTAIN_INSUFFICIENT_DATA);
            }
            ProviderOutcome::Decision { result, .. } => {
                panic!("expected abstention, got decision {result}")
            }
        }
    }

    #[test]
    fn change_risk_is_gated_and_stubs_abstain_honestly() {
        let conn = test_conn();
        let risk = load_use_case(&conn, USE_CASE_CHANGE_RISK).unwrap();
        assert_eq!(risk.status, "gated");
        assert!(risk.provider_id.is_none());
        assert!(risk.gate_reason.contains("S-14"));

        let laya = StubProvider {
            provider_id: PROVIDER_LAYA,
            reason: stub_reason(PROVIDER_LAYA),
        };
        let (health, reason) = laya.health();
        assert_eq!(health, "unavailable");
        assert!(reason.contains("Step 10"));
        // Stub inference does not need a real record: it abstains
        // before touching the source.
        let fake = ExtractedFeatures {
            record_type: "incident".to_string(),
            record_id: "x".to_string(),
            record_version: 1,
            fields: json!({}),
            tokens: vec![],
        };
        let outcome = laya.infer(&conn, USE_CASE_DUPLICATE, &fake).unwrap();
        match outcome {
            ProviderOutcome::Abstention { reason, .. } => {
                assert_eq!(reason, ABSTAIN_PROVIDER_UNAVAILABLE);
            }
            _ => panic!("stub must abstain, never decide"),
        }
    }

    #[test]
    fn output_validation_rejects_choice_outside_option_set() {
        let conn = test_conn();
        let use_case = load_use_case(&conn, USE_CASE_CLASSIFICATION).unwrap();
        let bad = ProviderOutcome::Decision {
            result: json!({"choice": "not-a-category", "alternatives": []}),
            evidence: json!({}),
        };
        let err = validate_provider_output(&conn, &use_case, &bad).unwrap_err();
        assert!(err.contains("outside the option set"), "{err}");
        let good = ProviderOutcome::Decision {
            result: json!({"choice": "network.vpn", "alternatives": []}),
            evidence: json!({}),
        };
        validate_provider_output(&conn, &use_case, &good).unwrap();
    }

    #[test]
    fn percentile_handles_edges() {
        assert_eq!(percentile(vec![], 50.0), 0.0);
        assert_eq!(percentile(vec![10.0], 95.0), 10.0);
        assert_eq!(percentile(vec![1.0, 2.0, 3.0, 4.0], 50.0), 3.0);
        assert_eq!(percentile(vec![1.0, 2.0, 3.0, 4.0], 95.0), 4.0);
    }
}
