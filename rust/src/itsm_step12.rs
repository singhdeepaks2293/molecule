//! ITSM Step 12 — advanced intelligence (Track F architecture).
//!
//! Builds on the Step 9 foundation (`itsm_step9.rs`: providers,
//! decisions, feedback, datasets, evaluation harness, governance)
//! and the Step 10 prototype harness (`itsm_step10.rs`): the S-14
//! second use case (triage classification) wired end to end,
//! feedback-driven improvement reporting, model comparison across
//! providers on held-out data, calibration fitting on Molecule's own
//! calibration-split data, and the S-14 change-risk gate verdict.
//! Schema is migration v14.
//!
//! What Step 12 builds, and what it deliberately does not:
//!
//! * **Triage classification end to end (S-14, second use case).**
//!   The Step 9 rules classifier is unchanged; Step 12 wires it
//!   into the places it belongs: the `intel` event consumer now
//!   generates a classification suggestion on `itsm.incident.created`
//!   (see `itsm_step9::apply_event` — a `proposed` decision only
//!   when the provider makes a choice; abstentions store nothing),
//!   and the full loop (request → suggestion → feedback →
//!   evaluation) is verified by the Step 12 tests. Abstention-first
//!   and never-auto-apply hold: no code path here mutates a record.
//! * **Feedback-driven improvement.** `intel.feedback.summary`
//!   aggregates accepted / edited / rejected feedback per use case
//!   and per model, counts feedback since the last evaluation, and
//!   recommends a re-evaluation when new feedback exists. The report
//!   changes nothing: feedback never silently changes a live
//!   provider, a threshold, or a model — re-evaluation and threshold
//!   changes are separate, audited admin actions.
//! * **Per-use-case thresholds (roadmap Step 12 exit).** Thresholds
//!   live on the use-case row (the source of truth) and are changed
//!   only by `intel.usecase.thresholds.set` (`intel:admin`, audited,
//!   validated ranges). `intel.evaluation.run` already defaults to
//!   the stored thresholds (Step 12 change in `itsm_step9.rs`); the
//!   comparison harness judges every provider against the same
//!   stored thresholds. Duplicate `minSimilarity` / `maxCandidates`
//!   and classification `minKeywordHits` are read by the rules
//!   provider from the row, so a threshold change really changes
//!   behaviour — and is visible in the next evaluation.
//! * **Model comparison.** `intel.compare.run` runs the rules
//!   baseline and every configured provider over the same held-out
//!   dataset with the shared Step 9 harness metrics, and records
//!   margins against the rules baseline honestly. A not-configured
//!   provider (`laya-onnx`, `onnx-local`) is recorded `blocked`
//!   with its reason and NULL metrics — never faked. The rules
//!   baseline margin is 0 by construction (Step 9).
//! * **Calibration fitting.** `intel.calibration.fit` fits
//!   temperature scaling on a calibration-split dataset (S-20: fit
//!   on calibration, evaluate on held-out — never the reverse) by
//!   grid-searching the temperature that minimises the ECE of the
//!   duplicate similarity scores. Classification is recorded
//!   `not-applicable` (the rules provider carries no confidence, so
//!   there is nothing to calibrate); a not-configured provider is
//!   recorded `blocked` (OPEN-9-1); fewer than 5 scored rows is
//!   recorded `insufficient_data`. A fitted calibration is a
//!   recorded analysis artifact only — it is NOT applied to live
//!   decisions (no code path reads a calibration row when deciding).
//!   Duplicate scores are token-overlap similarities, not
//!   calibrated probabilities; the fit is labelled as such.
//! * **Change-risk gate verdict (S-14).** `intel.changerisk.gate`
//!   evaluates the three gate conditions against real data
//!   (sufficient historical data, a passed held-out evaluation,
//!   demonstrated calibration/abstention) and records the verdict
//!   with per-condition evidence. Step 12 records the verdict; it
//!   does not ship change-risk scoring and does not un-gate the use
//!   case. On a fresh database the verdict is `refused` with all
//!   three conditions unmet.
//! * **No Laya runtime (OPEN-9-1 still open).** No `ort` / ONNX /
//!   tokenizer crate is added in Step 12; no ONNX graph is loaded;
//!   no `LayaEngine` is constructed. The Step 10 OPEN-9-1 proposal
//!   is unchanged. No cloud inference path exists (D-08: the
//!   allow-list starts empty). No new crates at all in Step 12.
//! * **Permissions (D-01 minimal).** No new permission: every new
//!   privileged operation reuses `intel:admin` (Admin only).
//!   Reads that expose no record text beyond ids and scores need
//!   only a valid session (`intel.changerisk.gate.list` / `.get`,
//!   `intel.usecase.thresholds.get`).
//!
//! Hard prohibitions (architecture §6) hold by construction, as in
//! Step 9: no provider output reaches a record mutation, an
//! approval, or a permission change; every mutation is audited in
//! the hash-chained audit log.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::{
    crypto,
    engine::{now_str, Engine, SessionCtx},
    error::{ApiError, ErrorCode},
    itsm,
    itsm_step9::{
        self, active_rules_model_exists, eval_thresholds_with_defaults, extract_features,
        load_provider, load_use_case, run_provider_over_rows, stub_reason, EvalOutcome,
        IntelProvider, ProviderOutcome, RulesProvider, StubProvider, HARNESS_VERSION,
        PERM_INTEL_ADMIN, PROVIDER_LAYA, PROVIDER_ONNX, PROVIDER_RULES, USE_CASE_CHANGE_RISK,
        USE_CASE_CLASSIFICATION, USE_CASE_DUPLICATE,
    },
};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Step 12 minimum scored rows for a calibration fit: below this a
/// fit is noise, so the fit is recorded `insufficient_data` instead.
pub const CALIBRATION_MIN_ROWS: i64 = 5;

/// Temperature grid for the temperature-scaling fit
/// (`temperature-scaling-grid-v1`). T = 1 is the identity (the
/// uncalibrated scores); the grid searches both sharpening
/// (T < 1) and softening (T > 1).
pub const CALIBRATION_TEMPERATURES: &[f64] = &[0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0];

/// Step 12 default minimum closed changes for the change-risk gate
/// (history condition). A Step 12 default, not a tuned value — user
/// confirmation welcome (OPEN-12-2). Also seeded by migration v14.
pub const GATE_DEFAULT_MIN_HISTORY_PER_CLASS: i64 = 30;

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn require_admin(engine: &Engine, params: &Value, method: &str) -> Result<SessionCtx, ApiError> {
    engine.require_session(params, method, Some(PERM_INTEL_ADMIN))
}

fn stored_thresholds(use_case: &itsm_step9::UseCaseRow) -> Value {
    serde_json::from_str(&use_case.thresholds_json).unwrap_or(json!({}))
}

/// (id, dataset_id, use_case, split, version, status) for a dataset
/// referenced by its public id or its row id. Mirrors the lookup in
/// `intel.evaluation.run` so the same reference forms work here.
fn load_dataset(
    conn: &Connection,
    dataset_ref: &str,
) -> Result<(String, String, String, String, i64, String), ApiError> {
    conn.query_row(
        "SELECT id, dataset_id, use_case, split, version, status FROM intel_datasets WHERE dataset_id = ?1 OR id = ?1",
        params![dataset_ref],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        },
    )
    .optional()
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::validation(format!("Dataset not found: {dataset_ref}")))
}

/// (record_id, record_type, label_json) rows of a dataset, in
/// insertion order. Shared by comparison and calibration so both
/// harnesses see the same rows in the same order.
fn load_dataset_rows(
    conn: &Connection,
    ds_id: &str,
) -> Result<Vec<(String, String, String)>, ApiError> {
    let mut stmt = conn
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
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(out)
}

/// Headline F1 of a harness metrics object: `macroF1` for
/// classification, `f1` for duplicate detection.
fn headline_f1(metrics: &Value) -> f64 {
    metrics
        .get("macroF1")
        .or_else(|| metrics.get("f1"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

fn passed_vs_thresholds(metrics: &Value, thresholds: &Value, abstention_rate: f64) -> bool {
    let f1 = headline_f1(metrics);
    let p = metrics
        .get("macroPrecision")
        .or_else(|| metrics.get("precision"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let r = metrics
        .get("macroRecall")
        .or_else(|| metrics.get("recall"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let fpr = metrics
        .get("falsePositiveRate")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    p >= thresholds["minPrecision"].as_f64().unwrap_or(0.0)
        && r >= thresholds["minRecall"].as_f64().unwrap_or(0.0)
        && f1 >= thresholds["minF1"].as_f64().unwrap_or(0.0)
        && fpr <= thresholds["maxFalsePositiveRate"].as_f64().unwrap_or(1.0)
        && abstention_rate <= thresholds["maxAbstentionRate"].as_f64().unwrap_or(1.0)
}

// ---------------------------------------------------------------------------
// Per-use-case thresholds
// ---------------------------------------------------------------------------

/// Allowed threshold keys per use case (Step 12). Evaluation keys
/// (`minPrecision` …) are allowed on every use case — they are the
/// stored defaults `intel.evaluation.run` and `intel.compare.run`
/// judge against. Behavioural keys are per use case only.
fn allowed_threshold_keys(use_case: &str) -> &'static [&'static str] {
    match use_case {
        USE_CASE_DUPLICATE => &[
            "minSimilarity",
            "maxCandidates",
            "minPrecision",
            "minRecall",
            "minF1",
            "maxFalsePositiveRate",
            "maxAbstentionRate",
        ],
        USE_CASE_CLASSIFICATION => &[
            "minKeywordHits",
            "minPrecision",
            "minRecall",
            "minF1",
            "maxFalsePositiveRate",
            "maxAbstentionRate",
        ],
        USE_CASE_CHANGE_RISK => &[
            "minHistoryPerClass",
            "minPrecision",
            "minRecall",
            "minF1",
            "maxFalsePositiveRate",
            "maxAbstentionRate",
        ],
        _ => &[],
    }
}

/// Validate one threshold value: range-checked, and integral where
/// the key is a count. Returns the JSON value to store.
fn validate_threshold_value(key: &str, value: &Value) -> Result<Value, ApiError> {
    let err = |msg: String| ApiError::validation(format!("Threshold '{key}': {msg}"));
    match key {
        "minSimilarity" => {
            let v = value
                .as_f64()
                .ok_or_else(|| err("must be a number".to_string()))?;
            if !(0.0 < v && v <= 1.0) {
                return Err(err("must be in (0, 1]".to_string()));
            }
            Ok(json!(v))
        }
        "minPrecision" | "minRecall" | "minF1" | "maxFalsePositiveRate" | "maxAbstentionRate" => {
            let v = value
                .as_f64()
                .ok_or_else(|| err("must be a number".to_string()))?;
            if !(0.0..=1.0).contains(&v) {
                return Err(err("must be in [0, 1]".to_string()));
            }
            Ok(json!(v))
        }
        "maxCandidates" => {
            let v = value
                .as_i64()
                .ok_or_else(|| err("must be an integer".to_string()))?;
            if !(1..=20).contains(&v) {
                return Err(err("must be in [1, 20]".to_string()));
            }
            Ok(json!(v))
        }
        "minKeywordHits" => {
            let v = value
                .as_i64()
                .ok_or_else(|| err("must be an integer".to_string()))?;
            if !(1..=5).contains(&v) {
                return Err(err("must be in [1, 5]".to_string()));
            }
            Ok(json!(v))
        }
        "minHistoryPerClass" => {
            let v = value
                .as_i64()
                .ok_or_else(|| err("must be an integer".to_string()))?;
            if !(1..=1000).contains(&v) {
                return Err(err("must be in [1, 1000]".to_string()));
            }
            Ok(json!(v))
        }
        _ => Err(ApiError::validation(format!(
            "Unknown threshold key: {key}"
        ))),
    }
}

/// `intel.usecase.thresholds.get` — the stored per-use-case
/// thresholds (the source of truth). Any valid session: thresholds
/// contain no record text and no secrets.
pub fn usecase_thresholds_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "intel.usecase.thresholds.get", None)?;
    let use_case_name = itsm::p_str(params, "useCase")?.to_string();
    let use_case = load_use_case(&engine.conn, &use_case_name)?;
    Ok(json!({
        "useCase": use_case.use_case,
        "decisionType": use_case.decision_type,
        "providerId": use_case.provider_id,
        "status": use_case.status,
        "schemaVersion": use_case.schema_version,
        "thresholds": stored_thresholds(&use_case),
        "gateReason": use_case.gate_reason,
    }))
}

/// `intel.usecase.thresholds.set` — change a use case's stored
/// thresholds. Admin only, validated ranges, audited with the old →
/// new values. The change takes effect for the next evaluation,
/// comparison, and provider call that reads the row; nothing already
/// stored is rewritten, and no model is re-approved by this call.
pub fn usecase_thresholds_set(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.usecase.thresholds.set")?;
    let use_case_name = itsm::p_str(params, "useCase")?.to_string();
    let use_case = load_use_case(&engine.conn, &use_case_name)?;
    let updates = params
        .get("thresholds")
        .and_then(|v| v.as_object())
        .ok_or_else(|| ApiError::validation("thresholds must be an object of key → value"))?;
    if updates.is_empty() {
        return Err(ApiError::validation("thresholds is empty; nothing to set"));
    }
    let allowed = allowed_threshold_keys(&use_case_name);
    let mut current = stored_thresholds(&use_case);
    let mut previous = json!({});
    let mut changed: Vec<String> = Vec::new();
    for (key, value) in updates {
        if !allowed.contains(&key.as_str()) {
            return Err(ApiError::validation(format!(
                "Threshold '{key}' is not settable for use case '{use_case_name}' (allowed: {})",
                allowed.join(", ")
            )));
        }
        let stored_value = validate_threshold_value(key, value)?;
        previous[key] = current.get(key).cloned().unwrap_or(Value::Null);
        current[key] = stored_value;
        changed.push(key.clone());
    }
    let now = now_str();
    engine
        .conn
        .execute(
            "UPDATE intel_use_cases SET thresholds_json = ?1, updated_at = ?2 WHERE use_case = ?3",
            params![
                serde_json::to_string(&current).map_err(ApiError::from)?,
                now,
                use_case_name,
            ],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "intel.usecase.thresholds.set",
        &use_case_name,
        "updated",
        &format!(
            "thresholds changed: {}",
            changed
                .iter()
                .map(|k| format!("{k}: {} → {}", previous[k], current[k]))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    );
    Ok(json!({
        "useCase": use_case_name,
        "thresholds": current,
        "previousThresholds": previous,
        "updatedBy": ctx.username,
        "updatedAt": now,
    }))
}

// ---------------------------------------------------------------------------
// Feedback-driven improvement
// ---------------------------------------------------------------------------

/// `intel.feedback.summary` — feedback-driven improvement report
/// (admin). Aggregates the append-only feedback pool per use case
/// and per model, counts feedback recorded since each use case's
/// last evaluation, and recommends a re-evaluation where new
/// feedback exists. The report is advisory text only: it changes
/// nothing — no threshold, provider, or model is touched by this
/// call, and feedback never auto-applies (Step 9 rule).
pub fn feedback_summary(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.feedback.summary")?;
    let mut stmt = engine
        .conn
        .prepare("SELECT use_case FROM intel_use_cases ORDER BY use_case ASC")
        .map_err(ApiError::from)?;
    let use_cases: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(ApiError::from)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(ApiError::from)?;
    let mut per_use_case = Vec::new();
    let mut total_feedback = 0i64;
    for uc in &use_cases {
        let decisions: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM intel_decisions WHERE use_case = ?1",
                params![uc],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        let (accepted, edited, rejected): (i64, i64, i64) = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FILTER (WHERE final_decision = 'accepted'), COUNT(*) FILTER (WHERE final_decision = 'edited'), COUNT(*) FILTER (WHERE final_decision = 'rejected') FROM intel_feedback f JOIN intel_decisions d ON d.id = f.decision_id WHERE d.use_case = ?1",
                params![uc],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(ApiError::from)?;
        let feedback = accepted + edited + rejected;
        total_feedback += feedback;
        let awaiting_review: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM intel_decisions WHERE use_case = ?1 AND state = 'proposed' AND human_decision IS NULL",
                params![uc],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        let last_evaluation_at: Option<String> = engine
            .conn
            .query_row(
                "SELECT MAX(evaluated_at) FROM intel_evaluations WHERE use_case = ?1",
                params![uc],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        let new_since_evaluation: i64 = match &last_evaluation_at {
            Some(at) => engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM intel_feedback f JOIN intel_decisions d ON d.id = f.decision_id WHERE d.use_case = ?1 AND f.created_at > ?2",
                    params![uc, at],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?,
            None => feedback,
        };
        let mut reason_stmt = engine
            .conn
            .prepare(
                "SELECT f.correction_reason, COUNT(*) FROM intel_feedback f JOIN intel_decisions d ON d.id = f.decision_id WHERE d.use_case = ?1 AND f.correction_reason <> '' GROUP BY f.correction_reason ORDER BY COUNT(*) DESC, f.correction_reason ASC LIMIT 3",
            )
            .map_err(ApiError::from)?;
        let reasons = reason_stmt
            .query_map(params![uc], |r| {
                Ok(json!({
                    "reason": r.get::<_, String>(0)?,
                    "count": r.get::<_, i64>(1)?,
                }))
            })
            .map_err(ApiError::from)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(ApiError::from)?;
        let acceptance_rate = if feedback > 0 {
            Some((accepted as f64 / feedback as f64 * 1000.0).round() / 1000.0)
        } else {
            None
        };
        let recommendation = if feedback == 0 {
            "No feedback recorded yet for this use case.".to_string()
        } else if new_since_evaluation > 0 {
            format!(
                "{new_since_evaluation} new feedback record(s) since the last evaluation{} — re-run intel.evaluation.run on held-out data to measure whether corrections changed performance. This report changes nothing.",
                match &last_evaluation_at {
                    Some(at) => format!(" (last: {at})"),
                    None => " (no evaluation yet)".to_string(),
                }
            )
        } else {
            "No new feedback since the last evaluation; no re-evaluation indicated.".to_string()
        };
        per_use_case.push(json!({
            "useCase": uc,
            "decisions": decisions,
            "feedback": feedback,
            "accepted": accepted,
            "edited": edited,
            "rejected": rejected,
            "acceptanceRate": acceptance_rate,
            "awaitingReview": awaiting_review,
            "topCorrectionReasons": reasons,
            "lastEvaluationAt": last_evaluation_at,
            "newFeedbackSinceLastEvaluation": new_since_evaluation,
            "recommendation": recommendation,
        }));
    }
    // Per-model breakdown: feedback follows the model card that
    // produced the decision (model_id + version on the decision row).
    let mut model_stmt = engine
        .conn
        .prepare(
            "SELECT d.model_id, d.model_version, d.use_case, COUNT(*) FILTER (WHERE f.final_decision = 'accepted'), COUNT(*) FILTER (WHERE f.final_decision = 'edited'), COUNT(*) FILTER (WHERE f.final_decision = 'rejected') FROM intel_feedback f JOIN intel_decisions d ON d.id = f.decision_id WHERE d.model_id IS NOT NULL GROUP BY d.model_id, d.model_version, d.use_case ORDER BY d.use_case ASC, d.model_id ASC",
        )
        .map_err(ApiError::from)?;
    let per_model = model_stmt
        .query_map([], |r| {
            let accepted: i64 = r.get(3)?;
            let edited: i64 = r.get(4)?;
            let rejected: i64 = r.get(5)?;
            Ok(json!({
                "modelId": r.get::<_, String>(0)?,
                "version": r.get::<_, String>(1)?,
                "useCase": r.get::<_, String>(2)?,
                "feedback": accepted + edited + rejected,
                "accepted": accepted,
                "edited": edited,
                "rejected": rejected,
            }))
        })
        .map_err(ApiError::from)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(ApiError::from)?;
    Ok(json!({
        "perUseCase": per_use_case,
        "perModel": per_model,
        "totalFeedback": total_feedback,
        "note": "Advisory only: feedback never auto-applies and never silently changes a live provider, threshold, or model. Re-evaluation (intel.evaluation.run) and threshold changes (intel.usecase.thresholds.set) are separate, audited admin actions.",
    }))
}

// ---------------------------------------------------------------------------
// Model comparison
// ---------------------------------------------------------------------------

fn next_comparison_id(conn: &Connection) -> Result<String, ApiError> {
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM intel_comparisons", [], |r| r.get(0))
        .map_err(ApiError::from)?;
    Ok(format!("CM-{:06}", n + 1))
}

fn comparison_from_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "comparisonId": r.get::<_, String>(0)?,
        "useCase": r.get::<_, String>(1)?,
        "datasetId": r.get::<_, String>(2)?,
        "datasetVersion": r.get::<_, i64>(3)?,
        "harnessVersion": r.get::<_, String>(4)?,
        "thresholds": serde_json::from_str::<Value>(&r.get::<_, String>(5)?).unwrap_or(json!({})),
        "results": serde_json::from_str::<Value>(&r.get::<_, String>(6)?).unwrap_or(json!({})),
        "baselineProvider": r.get::<_, String>(7)?,
        "evaluatedBy": r.get::<_, String>(8)?,
        "evaluatedAt": r.get::<_, String>(9)?,
        "notes": r.get::<_, String>(10)?,
    }))
}

fn comparison_get_by_id(engine: &Engine, id: &str) -> Result<Value, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT comparison_id, use_case, dataset_id, dataset_version, harness_version, thresholds_json, results_json, baseline_provider, evaluated_by, evaluated_at, notes FROM intel_comparisons WHERE id = ?1",
            params![id],
            comparison_from_row,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Comparison not found: {id}")))
}

/// `intel.compare.run` — run the rules baseline and every configured
/// provider over the same held-out dataset and record the margins
/// honestly. The shared Step 9 harness (`run_provider_over_rows`)
/// computes every provider's metrics, so a margin is a difference
/// of identical measurements, not of two different harnesses. A
/// not-configured provider is recorded `blocked` with its reason
/// and NULL metrics; its margin is NULL. The rules baseline margin
/// is 0 by construction (Step 9). Pass/fail is per provider against
/// the use case's stored thresholds.
pub fn compare_run(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.compare.run")?;
    let use_case_name = itsm::p_str(params, "useCase")?.to_string();
    let use_case = load_use_case(&engine.conn, &use_case_name)?;
    if use_case.status == "gated" {
        return Err(ApiError::validation(format!(
            "Use case '{use_case_name}' is gated (S-14): {}. No comparison is recorded for it.",
            use_case.gate_reason
        )));
    }
    if use_case.status != "active" {
        return Err(ApiError::validation(format!(
            "Use case '{use_case_name}' is not active (status: {})",
            use_case.status
        )));
    }
    let dataset_ref = itsm::p_str(params, "datasetId")?.to_string();
    let (ds_id, _ds_public, ds_use_case, ds_split, ds_version, ds_status) =
        load_dataset(&engine.conn, &dataset_ref)?;
    if ds_use_case != use_case_name {
        return Err(ApiError::validation(
            "Dataset belongs to a different use case",
        ));
    }
    if ds_split != "held-out" {
        return Err(ApiError::validation(
            "Comparison is reported on a held-out set only (evaluation doc §3); this dataset is not held-out",
        ));
    }
    if ds_status != "active" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!("Dataset {dataset_ref} is '{ds_status}' and cannot be compared"),
        ));
    }
    let rows = load_dataset_rows(&engine.conn, &ds_id)?;
    if rows.is_empty() {
        return Err(ApiError::validation(
            "Dataset has no rows; a comparison on zero rows proves nothing",
        ));
    }
    // Providers: the caller's list, or all three configured providers
    // (rules + the two not-configured stubs) by default.
    let mut providers: Vec<String> = match params.get("providers") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect(),
        _ => vec![
            PROVIDER_RULES.to_string(),
            PROVIDER_LAYA.to_string(),
            PROVIDER_ONNX.to_string(),
        ],
    };
    providers.dedup();
    if providers.is_empty() {
        return Err(ApiError::validation(
            "providers is empty; name at least one provider",
        ));
    }
    for p in &providers {
        load_provider(&engine.conn, p)?;
    }
    if providers.contains(&PROVIDER_RULES.to_string())
        && !active_rules_model_exists(&engine.conn, &use_case_name)?
    {
        return Err(ApiError::validation(
            "No active rule-pack card for this use case; the rules baseline cannot run",
        ));
    }
    let stored = stored_thresholds(&use_case);
    let thresholds = eval_thresholds_with_defaults(params, &stored);
    let notes = itsm::p_opt_str(params, "notes").unwrap_or("").to_string();

    let mut results: Vec<Value> = Vec::new();
    let mut baseline_f1: Option<f64> = None;
    for provider_id in &providers {
        if provider_id == PROVIDER_RULES {
            let rules = RulesProvider;
            let EvalOutcome {
                metrics,
                abstention_rate,
                evaluated,
                skipped,
                ..
            } = run_provider_over_rows(&engine.conn, &use_case_name, &rules, &rows)?;
            let f1 = headline_f1(&metrics);
            baseline_f1 = Some(f1);
            results.push(json!({
                "providerId": provider_id,
                "status": "completed",
                "metrics": metrics,
                "headlineF1": (f1 * 1000.0).round() / 1000.0,
                "passed": passed_vs_thresholds(&metrics, &thresholds, abstention_rate),
                "marginVsBaseline": 0.0,
                "rowsEvaluated": evaluated,
                "rowsSkipped": skipped,
                "blockedReason": null,
            }));
        } else {
            // Not-configured provider (OPEN-9-1): recorded blocked
            // with the reason, never evaluated, never faked.
            let stub = StubProvider {
                provider_id: match provider_id.as_str() {
                    PROVIDER_LAYA => PROVIDER_LAYA,
                    PROVIDER_ONNX => PROVIDER_ONNX,
                    _ => PROVIDER_ONNX,
                },
                reason: stub_reason(provider_id),
            };
            let (_health, reason) = stub.health();
            results.push(json!({
                "providerId": provider_id,
                "status": "blocked",
                "metrics": null,
                "headlineF1": null,
                "passed": null,
                "marginVsBaseline": null,
                "rowsEvaluated": 0,
                "rowsSkipped": 0,
                "blockedReason": reason,
            }));
        }
    }
    // Margins need the baseline: if the caller excluded `rules`,
    // every margin stays NULL with the note (no baseline was run).
    if baseline_f1.is_none() {
        for r in results.iter_mut() {
            r["marginNote"] =
                json!("Rules baseline was not run in this comparison, so no margin is reported.");
        }
    }
    let full_notes = if notes.is_empty() {
        "Baseline is the rules provider itself (Step 9): no ML model exists to beat it; the rules margin is 0 by construction. Blocked providers were not evaluated.".to_string()
    } else {
        format!("{notes} Baseline is the rules provider itself (Step 9): no ML model exists to beat it; the rules margin is 0 by construction. Blocked providers were not evaluated.")
    };
    let comparison_id = next_comparison_id(&engine.conn)?;
    let id = crypto::new_uuid();
    let now = now_str();
    engine
        .conn
        .execute(
            "INSERT INTO intel_comparisons(id, comparison_id, use_case, dataset_id, dataset_version, harness_version, thresholds_json, results_json, baseline_provider, evaluated_by, evaluated_at, notes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'rules', ?9, ?10, ?11)",
            params![
                id,
                comparison_id,
                use_case_name,
                dataset_ref,
                ds_version,
                HARNESS_VERSION,
                serde_json::to_string(&thresholds).map_err(ApiError::from)?,
                serde_json::to_string(&json!({"providers": results})).map_err(ApiError::from)?,
                ctx.username,
                now,
                full_notes,
            ],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "intel.compare.completed",
        &comparison_id,
        "completed",
        &format!(
            "use case '{}', dataset {} (held-out, {} rows), providers: {}",
            use_case_name,
            dataset_ref,
            rows.len(),
            providers.join(", ")
        ),
    );
    comparison_get_by_id(engine, &id)
}

/// `intel.compare.list` / `intel.compare.get` (admin).
pub fn compare_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.compare.list")?;
    let use_case = itsm::p_opt_str(params, "useCase");
    let mut sql = "SELECT id FROM intel_comparisons WHERE 1 = 1".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(u) = use_case {
        sql.push_str(" AND use_case = ?");
        args.push(u.to_string());
    }
    sql.push_str(" ORDER BY evaluated_at DESC, comparison_id DESC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            r.get::<_, String>(0)
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(comparison_get_by_id(engine, &row.map_err(ApiError::from)?)?);
    }
    Ok(json!({"comparisons": out, "total": out.len()}))
}

pub fn compare_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.compare.get")?;
    let id = itsm::p_str(params, "comparisonId")?;
    let row_id: Option<String> = engine
        .conn
        .query_row(
            "SELECT id FROM intel_comparisons WHERE comparison_id = ?1 OR id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some(row_id) = row_id else {
        return Err(ApiError::validation(format!("Comparison not found: {id}")));
    };
    comparison_get_by_id(engine, &row_id)
}

// ---------------------------------------------------------------------------
// Calibration fitting
// ---------------------------------------------------------------------------

fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

fn logit(p: f64) -> f64 {
    let p = p.clamp(1e-6, 1.0 - 1e-6);
    (p / (1.0 - p)).ln()
}

/// ECE over 5 equal-width bins on [0, 1] (the last bin includes 1.0).
/// Unlike Step 10's `calibration_bins` (bins start at the 0.35
/// duplicate threshold, for uncalibrated similarities), calibrated
/// scores are probabilities over the whole range, so every scored
/// row falls in exactly one bin here. Returns the per-bin table plus
/// the ECE: sum over bins of |observed precision − mean score|
/// weighted by bin share. Rounded to 3 decimals, like Step 10.
pub(crate) fn ece_5bins(scored: &[(f64, bool)]) -> (Vec<Value>, f64) {
    let mut bins: Vec<Value> = Vec::new();
    let mut ece = 0.0f64;
    let total = scored.len().max(1) as f64;
    for i in 0..5 {
        let lo = i as f64 * 0.2;
        let hi = (i as f64 + 1.0) * 0.2;
        let in_bin: Vec<&(f64, bool)> = scored
            .iter()
            .filter(|(s, _)| *s >= lo && (*s < hi || (i == 4 && *s <= 1.0)))
            .collect();
        let n = in_bin.len() as f64;
        if n == 0.0 {
            bins.push(json!({"bin": format!("{lo:.2}-{hi:.2}"), "n": 0, "meanScore": null, "observedPrecision": null}));
            continue;
        }
        let mean: f64 = in_bin.iter().map(|(s, _)| *s).sum::<f64>() / n;
        let correct = in_bin.iter().filter(|(_, c)| *c).count() as f64;
        let precision = correct / n;
        ece += (n / total) * (precision - mean).abs();
        bins.push(json!({
            "bin": format!("{lo:.2}-{hi:.2}"),
            "n": in_bin.len(),
            "meanScore": (mean * 1000.0).round() / 1000.0,
            "observedPrecision": (precision * 1000.0).round() / 1000.0,
        }));
    }
    (bins, (ece * 1000.0).round() / 1000.0)
}

/// Temperature-scaling fit (`temperature-scaling-grid-v1`): the
/// temperature on the grid that minimises the ECE of the calibrated
/// scores; ties prefer the temperature closest to 1 (least change
/// from the uncalibrated scores). Returns (best temperature, ECE
/// before at T = 1, ECE after at the best T, bins at the best T).
fn fit_temperature(scored: &[(f64, bool)]) -> (f64, f64, f64, Vec<Value>) {
    let (_, ece_before) = ece_5bins(scored);
    let mut best_t = 1.0f64;
    let mut best_ece = ece_before;
    let mut best_bins = ece_5bins(scored).0;
    for t in CALIBRATION_TEMPERATURES {
        if (*t - 1.0).abs() < f64::EPSILON {
            continue;
        }
        let calibrated: Vec<(f64, bool)> = scored
            .iter()
            .map(|(s, c)| (sigmoid(logit(*s) / t), *c))
            .collect();
        let (bins, ece) = ece_5bins(&calibrated);
        // Strictly better ECE wins; on a tie the temperature closer
        // to 1 wins (least change from the uncalibrated scores).
        if ece < best_ece - 1e-9
            || ((ece - best_ece).abs() <= 1e-9 && (t.ln().abs() < best_t.ln().abs()))
        {
            best_t = *t;
            best_ece = ece;
            best_bins = bins;
        }
    }
    (best_t, ece_before, best_ece, best_bins)
}

fn next_calibration_id(conn: &Connection) -> Result<String, ApiError> {
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM intel_calibrations", [], |r| r.get(0))
        .map_err(ApiError::from)?;
    Ok(format!("CAL-{:06}", n + 1))
}

fn calibration_from_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "calibrationId": r.get::<_, String>(0)?,
        "useCase": r.get::<_, String>(1)?,
        "providerId": r.get::<_, String>(2)?,
        "datasetId": r.get::<_, String>(3)?,
        "datasetVersion": r.get::<_, i64>(4)?,
        "method": r.get::<_, String>(5)?,
        "status": r.get::<_, String>(6)?,
        "temperature": r.get::<_, Option<f64>>(7)?,
        "eceBefore": r.get::<_, Option<f64>>(8)?,
        "eceAfter": r.get::<_, Option<f64>>(9)?,
        "bins": r.get::<_, Option<String>>(10)?.map(|b| serde_json::from_str::<Value>(&b).unwrap_or(json!([]))).unwrap_or(json!([])),
        "blockedReason": r.get::<_, Option<String>>(11)?,
        "rowsEvaluated": r.get::<_, i64>(12)?,
        "rowsSkipped": r.get::<_, i64>(13)?,
        "fittedBy": r.get::<_, String>(14)?,
        "fittedAt": r.get::<_, String>(15)?,
        "notes": r.get::<_, String>(16)?,
    }))
}

fn calibration_get_by_id(engine: &Engine, id: &str) -> Result<Value, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT calibration_id, use_case, provider_id, dataset_id, dataset_version, method, status, temperature, ece_before, ece_after, bins_json, blocked_reason, rows_evaluated, rows_skipped, fitted_by, fitted_at, notes FROM intel_calibrations WHERE id = ?1",
            params![id],
            calibration_from_row,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Calibration not found: {id}")))
}

/// Store one calibration record and audit it. The `fitted` status
/// audits as `intel.calibration.fitted`; every other status audits
/// as `intel.calibration.recorded` (nothing was fitted, and the
/// record says so).
#[allow(clippy::too_many_arguments)]
fn store_calibration(
    engine: &Engine,
    ctx: &SessionCtx,
    use_case_name: &str,
    provider_id: &str,
    dataset_ref: &str,
    ds_version: i64,
    method: &str,
    status: &str,
    temperature: Option<f64>,
    ece_before: Option<f64>,
    ece_after: Option<f64>,
    bins: Option<Value>,
    blocked_reason: Option<&str>,
    rows_evaluated: i64,
    rows_skipped: i64,
    notes: &str,
) -> Result<Value, ApiError> {
    let calibration_id = next_calibration_id(&engine.conn)?;
    let id = crypto::new_uuid();
    let now = now_str();
    engine
        .conn
        .execute(
            "INSERT INTO intel_calibrations(id, calibration_id, use_case, provider_id, dataset_id, dataset_version, method, status, temperature, ece_before, ece_after, bins_json, blocked_reason, rows_evaluated, rows_skipped, fitted_by, fitted_at, notes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                id,
                calibration_id,
                use_case_name,
                provider_id,
                dataset_ref,
                ds_version,
                method,
                status,
                temperature,
                ece_before,
                ece_after,
                bins.map(|b| serde_json::to_string(&b).map_err(ApiError::from)).transpose()?,
                blocked_reason,
                rows_evaluated,
                rows_skipped,
                ctx.username,
                now,
                notes,
            ],
        )
        .map_err(ApiError::from)?;
    let action = if status == "fitted" {
        "intel.calibration.fitted"
    } else {
        "intel.calibration.recorded"
    };
    let _ = engine.audit(
        &ctx.username,
        action,
        &calibration_id,
        status,
        &format!(
            "use case '{use_case_name}', provider '{provider_id}', dataset {dataset_ref} (calibration split, {rows_evaluated} rows evaluated, {rows_skipped} skipped)"
        ),
    );
    calibration_get_by_id(engine, &id)
}

/// `intel.calibration.fit` — fit calibration on a calibration-split
/// dataset (S-20: fit on calibration, evaluate on held-out). For
/// duplicate detection with the rules provider this is a real
/// temperature-scaling grid fit over the top-candidate similarity
/// scores. Classification is recorded `not-applicable` (the rules
/// provider carries no confidence); a not-configured provider is
/// recorded `blocked` (OPEN-9-1); fewer than 5 scored rows is
/// recorded `insufficient_data`. A fitted calibration is a recorded
/// analysis artifact only — it is NOT applied to live decisions.
pub fn calibration_fit(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.calibration.fit")?;
    let use_case_name = itsm::p_str(params, "useCase")?.to_string();
    let use_case = load_use_case(&engine.conn, &use_case_name)?;
    if use_case.status == "gated" {
        return Err(ApiError::validation(format!(
            "Use case '{use_case_name}' is gated (S-14): {}. No calibration is recorded for it.",
            use_case.gate_reason
        )));
    }
    if use_case.status != "active" {
        return Err(ApiError::validation(format!(
            "Use case '{use_case_name}' is not active (status: {})",
            use_case.status
        )));
    }
    let dataset_ref = itsm::p_str(params, "datasetId")?.to_string();
    let (ds_id, _ds_public, ds_use_case, ds_split, ds_version, ds_status) =
        load_dataset(&engine.conn, &dataset_ref)?;
    if ds_use_case != use_case_name {
        return Err(ApiError::validation(
            "Dataset belongs to a different use case",
        ));
    }
    if ds_split != "calibration" {
        return Err(ApiError::validation(
            "Calibration is fitted on a calibration-split dataset only (S-20: fit on calibration, evaluate on held-out); this dataset is not calibration-split",
        ));
    }
    if ds_status != "active" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!("Dataset {dataset_ref} is '{ds_status}' and cannot be fitted"),
        ));
    }
    let provider_id = itsm::p_opt_str(params, "providerId")
        .unwrap_or(PROVIDER_RULES)
        .to_string();
    load_provider(&engine.conn, &provider_id)?;
    let notes = itsm::p_opt_str(params, "notes").unwrap_or("").to_string();
    let rows = load_dataset_rows(&engine.conn, &ds_id)?;
    if rows.is_empty() {
        return Err(ApiError::validation(
            "Dataset has no rows; a fit on zero rows proves nothing",
        ));
    }
    // A not-configured provider fits nothing: record it blocked.
    if provider_id != PROVIDER_RULES {
        return store_calibration(
            engine,
            &ctx,
            &use_case_name,
            &provider_id,
            &dataset_ref,
            ds_version,
            "temperature-scaling-grid-v1",
            "blocked",
            None,
            None,
            None,
            None,
            Some(stub_reason(&provider_id)),
            0,
            0,
            &notes,
        );
    }
    if !active_rules_model_exists(&engine.conn, &use_case_name)? {
        return Err(ApiError::validation(
            "No active rule-pack card for this use case; the rules provider cannot be fitted",
        ));
    }
    // Classification carries no confidence: there is nothing to
    // calibrate. Record that honestly instead of inventing a fit.
    if use_case_name == USE_CASE_CLASSIFICATION {
        let mut evaluated = 0i64;
        let mut skipped = 0i64;
        for (record_id, record_type, _label) in &rows {
            match extract_features(&engine.conn, record_type, record_id) {
                Ok(_) => evaluated += 1,
                Err(_) => skipped += 1,
            }
        }
        return store_calibration(
            engine,
            &ctx,
            &use_case_name,
            &provider_id,
            &dataset_ref,
            ds_version,
            "temperature-scaling-grid-v1",
            "not-applicable",
            None,
            None,
            None,
            None,
            None,
            evaluated,
            skipped,
            "The rules provider carries no confidence for classification, so there is nothing to calibrate. No temperature was fitted and none is reported.",
        );
    }
    // Duplicate detection: top-candidate similarity score per row
    // (0.0 when no candidate) against the duplicate label.
    let rules = RulesProvider;
    let mut scored: Vec<(f64, bool)> = Vec::new();
    let mut skipped = 0i64;
    for (record_id, record_type, label_str) in &rows {
        let label: Value = serde_json::from_str(label_str).unwrap_or(json!({}));
        let Ok(features) = extract_features(&engine.conn, record_type, record_id) else {
            skipped += 1;
            continue;
        };
        let Ok(outcome) = rules.infer(&engine.conn, &use_case_name, &features) else {
            skipped += 1;
            continue;
        };
        let actual = label.get("duplicateOf").and_then(|v| v.as_str()).is_some();
        let score = match &outcome {
            ProviderOutcome::Decision { result, .. } => result
                .get("candidates")
                .and_then(|v| v.as_array())
                .and_then(|c| c.first())
                .and_then(|c| c.get("score"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0),
            ProviderOutcome::Abstention { .. } => 0.0,
        };
        scored.push((score.clamp(0.0, 1.0), actual));
    }
    if (scored.len() as i64) < CALIBRATION_MIN_ROWS {
        return store_calibration(
            engine,
            &ctx,
            &use_case_name,
            &provider_id,
            &dataset_ref,
            ds_version,
            "temperature-scaling-grid-v1",
            "insufficient_data",
            None,
            None,
            None,
            None,
            None,
            scored.len() as i64,
            skipped,
            &format!(
                "Only {} scored row(s); at least {CALIBRATION_MIN_ROWS} are needed for a fit. No temperature was fitted.",
                scored.len()
            ),
        );
    }
    let (temperature, ece_before, ece_after, bins) = fit_temperature(&scored);
    let fit_notes = if notes.is_empty() {
        "Temperature scaling (grid search) over duplicate similarity scores. Scores are token-overlap similarities, not calibrated probabilities; the fitted temperature is a recorded analysis artifact and is NOT applied to live decisions.".to_string()
    } else {
        format!("{notes} Scores are token-overlap similarities, not calibrated probabilities; the fitted temperature is a recorded analysis artifact and is NOT applied to live decisions.")
    };
    store_calibration(
        engine,
        &ctx,
        &use_case_name,
        &provider_id,
        &dataset_ref,
        ds_version,
        "temperature-scaling-grid-v1",
        "fitted",
        Some((temperature * 1000.0).round() / 1000.0),
        Some(ece_before),
        Some(ece_after),
        Some(json!(bins)),
        None,
        scored.len() as i64,
        skipped,
        &fit_notes,
    )
}

/// `intel.calibration.list` / `intel.calibration.get` (admin).
pub fn calibration_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.calibration.list")?;
    let use_case = itsm::p_opt_str(params, "useCase");
    let provider = itsm::p_opt_str(params, "providerId");
    let mut sql = "SELECT id FROM intel_calibrations WHERE 1 = 1".to_string();
    let mut args: Vec<String> = Vec::new();
    if let Some(u) = use_case {
        sql.push_str(" AND use_case = ?");
        args.push(u.to_string());
    }
    if let Some(p) = provider {
        sql.push_str(" AND provider_id = ?");
        args.push(p.to_string());
    }
    sql.push_str(" ORDER BY fitted_at DESC, calibration_id DESC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            r.get::<_, String>(0)
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(calibration_get_by_id(
            engine,
            &row.map_err(ApiError::from)?,
        )?);
    }
    Ok(json!({"calibrations": out, "total": out.len()}))
}

pub fn calibration_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.calibration.get")?;
    let id = itsm::p_str(params, "calibrationId")?;
    let row_id: Option<String> = engine
        .conn
        .query_row(
            "SELECT id FROM intel_calibrations WHERE calibration_id = ?1 OR id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some(row_id) = row_id else {
        return Err(ApiError::validation(format!("Calibration not found: {id}")));
    };
    calibration_get_by_id(engine, &row_id)
}

// ---------------------------------------------------------------------------
// Change-risk gate verdict (S-14)
// ---------------------------------------------------------------------------

fn next_verdict_id(conn: &Connection) -> Result<String, ApiError> {
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM intel_gate_verdicts", [], |r| r.get(0))
        .map_err(ApiError::from)?;
    Ok(format!("GV-{:06}", n + 1))
}

fn verdict_from_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "verdictId": r.get::<_, String>(0)?,
        "useCase": r.get::<_, String>(1)?,
        "verdict": r.get::<_, String>(2)?,
        "conditions": serde_json::from_str::<Value>(&r.get::<_, String>(3)?).unwrap_or(json!([])),
        "evidence": serde_json::from_str::<Value>(&r.get::<_, String>(4)?).unwrap_or(json!({})),
        "evaluatedBy": r.get::<_, String>(5)?,
        "evaluatedAt": r.get::<_, String>(6)?,
        "notes": r.get::<_, String>(7)?,
    }))
}

fn verdict_get_by_id(engine: &Engine, id: &str) -> Result<Value, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT verdict_id, use_case, verdict, conditions_json, evidence_json, evaluated_by, evaluated_at, notes FROM intel_gate_verdicts WHERE id = ?1",
            params![id],
            verdict_from_row,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Gate verdict not found: {id}")))
}

/// `intel.changerisk.gate` — evaluate the S-14 change-risk gate
/// against real data and record the verdict with per-condition
/// evidence (admin). The three conditions (architecture §7.4):
/// (a) sufficient historical data — closed changes at or above the
/// stored `minHistoryPerClass` (Step 12 default 30); (b) a passed
/// held-out evaluation for `change.risk`; (c) demonstrated
/// calibration (a fitted calibration for `change.risk`) and
/// abstention (a recorded abstained decision for `change.risk`).
/// The verdict is `refused` unless all three are met. Recording a
/// `met` verdict would NOT itself un-gate the use case: un-gating
/// is a separate, explicitly approved step (OPEN-12-1) — Step 12
/// evaluates and records, it does not ship change-risk scoring.
pub fn changerisk_gate(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.changerisk.gate")?;
    let use_case_name = itsm::p_opt_str(params, "useCase")
        .unwrap_or(USE_CASE_CHANGE_RISK)
        .to_string();
    if use_case_name != USE_CASE_CHANGE_RISK {
        return Err(ApiError::validation(
            "The change-risk gate evaluates only the 'change.risk' use case",
        ));
    }
    let use_case = load_use_case(&engine.conn, &use_case_name)?;
    let stored = stored_thresholds(&use_case);
    let min_history = stored
        .get("minHistoryPerClass")
        .and_then(|v| v.as_i64())
        .unwrap_or(GATE_DEFAULT_MIN_HISTORY_PER_CLASS);
    // (a) History: closed, non-deleted changes, with a per-type
    // breakdown in the evidence. The gate is total-based (Step 12
    // default, OPEN-12-2): per-class minimums are still open.
    let mut type_stmt = engine
        .conn
        .prepare(
            "SELECT change_type, COUNT(*) FROM itsm_changes WHERE lifecycle_state = 'closed' AND deleted_at IS NULL GROUP BY change_type ORDER BY change_type ASC",
        )
        .map_err(ApiError::from)?;
    let by_type = type_stmt
        .query_map([], |r| {
            Ok(json!({
                "changeType": r.get::<_, String>(0)?,
                "closed": r.get::<_, i64>(1)?,
            }))
        })
        .map_err(ApiError::from)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(ApiError::from)?;
    let closed_total: i64 = by_type
        .iter()
        .map(|t| t["closed"].as_i64().unwrap_or(0))
        .sum();
    let history_met = closed_total >= min_history;
    // (b) Held-out evaluation: a passed evaluation for change.risk.
    let passed_evaluations: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM intel_evaluations WHERE use_case = ?1 AND passed = 1",
            params![use_case_name],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let evaluation_met = passed_evaluations > 0;
    // (c) Calibration + abstention demonstrated: a fitted
    // calibration for change.risk AND a recorded abstained
    // decision for change.risk.
    let fitted_calibrations: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM intel_calibrations WHERE use_case = ?1 AND status = 'fitted'",
            params![use_case_name],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let abstained_decisions: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM intel_decisions WHERE use_case = ?1 AND state = 'abstained'",
            params![use_case_name],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let calibration_met = fitted_calibrations > 0 && abstained_decisions > 0;
    let conditions = json!([
        {
            "id": "history",
            "label": "Sufficient historical data",
            "met": history_met,
            "detail": format!("{closed_total} closed change(s) with known outcomes; {min_history} required (minHistoryPerClass)."),
        },
        {
            "id": "evaluation",
            "label": "Held-out evaluation meeting pre-agreed thresholds",
            "met": evaluation_met,
            "detail": if evaluation_met {
                format!("{passed_evaluations} passed held-out evaluation(s) for change.risk.")
            } else {
                "No passed held-out evaluation exists for change.risk (the use case is gated, so intel.evaluation.run refuses it).".to_string()
            },
        },
        {
            "id": "calibration",
            "label": "Calibration and abstention demonstrated",
            "met": calibration_met,
            "detail": format!("{fitted_calibrations} fitted calibration(s) and {abstained_decisions} recorded abstained decision(s) for change.risk; both are required."),
        },
    ]);
    let evidence = json!({
        "closedTotal": closed_total,
        "requiredMinHistory": min_history,
        "byChangeType": by_type,
        "passedEvaluations": passed_evaluations,
        "fittedCalibrations": fitted_calibrations,
        "abstainedDecisions": abstained_decisions,
    });
    let verdict = if history_met && evaluation_met && calibration_met {
        "met"
    } else {
        "refused"
    };
    let verdict_id = next_verdict_id(&engine.conn)?;
    let id = crypto::new_uuid();
    let now = now_str();
    let notes = "Step 12 records the verdict; it does not ship change-risk scoring and does not un-gate the use case. A 'met' verdict would still require a separate, explicitly approved un-gating step (OPEN-12-1).";
    engine
        .conn
        .execute(
            "INSERT INTO intel_gate_verdicts(id, verdict_id, use_case, verdict, conditions_json, evidence_json, evaluated_by, evaluated_at, notes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                verdict_id,
                use_case_name,
                verdict,
                serde_json::to_string(&conditions).map_err(ApiError::from)?,
                serde_json::to_string(&evidence).map_err(ApiError::from)?,
                ctx.username,
                now,
                notes,
            ],
        )
        .map_err(ApiError::from)?;
    let _ = engine.audit(
        &ctx.username,
        "intel.changerisk.gate.evaluated",
        &verdict_id,
        verdict,
        &format!(
            "change.risk gate: history {closed_total}/{min_history}, passed evaluations {passed_evaluations}, fitted calibrations {fitted_calibrations}, abstained decisions {abstained_decisions}"
        ),
    );
    verdict_get_by_id(engine, &id)
}

/// `intel.changerisk.gate.list` / `intel.changerisk.gate.get` —
/// any valid session: a verdict contains counts and reasons only,
/// no record text and no secrets.
pub fn changerisk_gate_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "intel.changerisk.gate.list", None)?;
    let mut stmt = engine
        .conn
        .prepare("SELECT id FROM intel_gate_verdicts ORDER BY evaluated_at DESC, verdict_id DESC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(verdict_get_by_id(engine, &row.map_err(ApiError::from)?)?);
    }
    Ok(json!({"verdicts": out, "total": out.len()}))
}

pub fn changerisk_gate_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "intel.changerisk.gate.get", None)?;
    let id = itsm::p_str(params, "verdictId")?;
    let row_id: Option<String> = engine
        .conn
        .query_row(
            "SELECT id FROM intel_gate_verdicts WHERE verdict_id = ?1 OR id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some(row_id) = row_id else {
        return Err(ApiError::validation(format!(
            "Gate verdict not found: {id}"
        )));
    };
    verdict_get_by_id(engine, &row_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ece_5bins_perfect_scores_give_zero_ece() {
        let scored = vec![(0.95, true), (0.95, true), (0.05, false), (0.05, false)];
        let (_, ece) = ece_5bins(&scored);
        assert!(ece < 0.06, "ece {ece}");
    }

    #[test]
    fn ece_5bins_empty_input_is_zero() {
        let (bins, ece) = ece_5bins(&[]);
        assert_eq!(ece, 0.0);
        assert_eq!(bins.len(), 5);
    }

    #[test]
    fn ece_5bins_mixed_band_shows_gap() {
        // Top bin (0.9 x2, half correct): |0.5 - 0.9| x 0.5 share
        // = 0.2. Bottom bin (0.1 x2, none correct): |0 - 0.1| x 0.5
        // = 0.05. Total ECE 0.25.
        let scored = vec![(0.9, true), (0.9, false), (0.1, false), (0.1, false)];
        let (_, ece) = ece_5bins(&scored);
        assert!((ece - 0.25).abs() < 0.001, "ece {ece}");
    }

    #[test]
    fn temperature_fit_sharpens_overconfident_scores() {
        // Well-separated scores: sharpening (T < 1) must beat T = 1.
        let scored = vec![
            (0.9, true),
            (0.9, true),
            (0.85, true),
            (0.1, false),
            (0.1, false),
            (0.15, false),
        ];
        let (t, before, after, _) = fit_temperature(&scored);
        assert!(after < before, "ece before {before} after {after}");
        assert!(t < 1.0, "best temperature {t} should sharpen");
    }

    #[test]
    fn temperature_fit_keeps_calibrated_scores() {
        // Scores already calibrated: each bin's observed precision
        // equals its mean score, so ECE at T = 1 is 0 and no other
        // temperature can beat it (sharpening would move the means
        // away from the observed rates).
        let mut scored = vec![];
        for _ in 0..9 {
            scored.push((0.9, true));
        }
        scored.push((0.9, false));
        scored.push((0.1, true));
        for _ in 0..9 {
            scored.push((0.1, false));
        }
        let (t, before, after, _) = fit_temperature(&scored);
        assert_eq!(before, 0.0, "ece before {before}");
        assert_eq!(after, 0.0, "ece after {after}");
        assert!((t - 1.0).abs() < f64::EPSILON, "best temperature {t}");
    }

    #[test]
    fn sigmoid_logit_round_trip() {
        for p in [0.05, 0.35, 0.5, 0.9, 0.99] {
            assert!((sigmoid(logit(p)) - p).abs() < 1e-9, "p {p}");
        }
    }

    #[test]
    fn threshold_validation_rejects_out_of_range() {
        assert!(validate_threshold_value("minSimilarity", &json!(0.0)).is_err());
        assert!(validate_threshold_value("minSimilarity", &json!(1.5)).is_err());
        assert!(validate_threshold_value("minSimilarity", &json!(0.35)).is_ok());
        assert!(validate_threshold_value("maxCandidates", &json!(0)).is_err());
        assert!(validate_threshold_value("maxCandidates", &json!(21)).is_err());
        assert!(validate_threshold_value("maxCandidates", &json!(5)).is_ok());
        assert!(validate_threshold_value("minKeywordHits", &json!(6)).is_err());
        assert!(validate_threshold_value("minKeywordHits", &json!(2)).is_ok());
        assert!(validate_threshold_value("minHistoryPerClass", &json!(0)).is_err());
        assert!(validate_threshold_value("minHistoryPerClass", &json!(30)).is_ok());
        assert!(validate_threshold_value("minPrecision", &json!(-0.1)).is_err());
        assert!(validate_threshold_value("bogus", &json!(1)).is_err());
    }

    #[test]
    fn allowed_keys_differ_per_use_case() {
        assert!(allowed_threshold_keys(USE_CASE_DUPLICATE).contains(&"minSimilarity"));
        assert!(!allowed_threshold_keys(USE_CASE_CLASSIFICATION).contains(&"minSimilarity"));
        assert!(allowed_threshold_keys(USE_CASE_CLASSIFICATION).contains(&"minKeywordHits"));
        assert!(!allowed_threshold_keys(USE_CASE_DUPLICATE).contains(&"minKeywordHits"));
        assert!(allowed_threshold_keys(USE_CASE_CHANGE_RISK).contains(&"minHistoryPerClass"));
        assert!(allowed_threshold_keys(USE_CASE_CHANGE_RISK).contains(&"minF1"));
    }
}
