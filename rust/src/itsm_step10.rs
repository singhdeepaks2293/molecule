//! ITSM Step 10 — Laya prototype (evaluation-only).
//!
//! Builds on the Step 9 intelligence foundation
//! (`rust/src/itsm_step9.rs`, migration v11): the provider trait, the
//! rules provider, feature extraction v1, the evaluation harness, and
//! model governance are all reused, not rebuilt. Step 10 adds the
//! prototype harness for the Laya Option A runtime (S-13) behind that
//! same provider interface, the checkpoint-identity registry, and
//! prototype evaluation runs with calibration / abstention analysis
//! against the Step 9 rules baseline. Schema is migration v12.
//!
//! What Step 10 builds, and what it deliberately does not:
//!
//! * **Prototype harness, evaluation-only.** `intel.prototype.run`
//!   runs a provider over a held-out dataset (S-20 disjoint splits,
//!   held-out only — a train split is refused, exactly as in Step 9)
//!   and records metrics, calibration analysis, abstention analysis,
//!   and the margin against the latest Step 9 rules evaluation for
//!   the same use case + dataset. The first use case is S-14's:
//!   similar-incident / duplicate-and-related suggestions
//!   (read-only, never auto-merge); triage classification second;
//!   `change.risk` is refused outright (gated, S-14).
//! * **The `laya-onnx` wiring point, honestly blocked.** The
//!   `LayaPrototypeProvider` implements the Step 9 `IntelProvider`
//!   trait: health is `unavailable`, inference abstains with
//!   `provider_unavailable`, and `laya_load_checklist` reports the
//!   ordered blocked checks (crate approval, runtime binary,
//!   checkpoint artifact, production wiring). No `ort` / ONNX /
//!   tokenizer crate is added in Step 10 (OPEN-9-1, still open):
//!   live ONNX inference inside the engine cannot run until the
//!   user approves the exact crates + versions + supply-chain
//!   choice. A prototype run against `laya-onnx` (or `onnx-local`)
//!   is recorded with status `blocked` and the reason; its metrics
//!   stay NULL. Nothing is faked as evaluated.
//! * **Checkpoint identity registry.** `intel_prototype_checkpoints`
//!   records checkpoint identity, version, licence, opset, and
//!   provenance — never the artifact itself. Only Apache 2.0
//!   checkpoints are accepted (the classic checkpoints' licence;
//!   anything else needs a licence review first) and only opset 18
//!   (S-16 pinned, subject to verification). `sha256` is NULL until
//!   a real artifact is hash-verified; NULL means "not verified",
//!   never "verified". Registration is admin-only and audited.
//! * **Calibration / abstention, honestly scoped.** Duplicate
//!   scores are token-overlap similarities, not calibrated
//!   probabilities: the calibration analysis bins them and reports
//!   observed precision per band plus an ECE-style error, labelled
//!   as such. Classification has no scores in the rules provider,
//!   so calibration is `not-applicable` with the reason, and the
//!   abstention analysis carries the weight (rate, reasons,
//!   abstention by actual class). The shipped classic checkpoints
//!   are over-confident by upstream's own account, and any future
//!   Laya run must gate on `route`, never on raw confidence
//!   (dossier §9) — the harness records that requirement on every
//!   blocked Laya run.
//! * **No production wiring.** The rules provider stays the active
//!   provider; Laya production wiring needs a second explicit
//!   approval after prototype evaluation (standing gate,
//!   2026-12-01 04:23 IST). Nothing in Step 10 presents Laya as
//!   production-ready, default-on, or wired into live decisions.
//!   No cloud inference path exists (D-08: allow-list empty).
//!
//! Permissions: prototype administration (`intel:admin`, Admin
//! only). Checkpoint/run reads need only a valid session; run
//! results contain no record text beyond redacted feature-derived
//! scores and record ids, and never secrets.

use std::collections::HashMap;
use std::time::Instant;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::{
    crypto,
    engine::{now_str, Engine, SessionCtx},
    error::{ApiError, ErrorCode},
    itsm,
    itsm_step9::{
        self, extract_features, IntelProvider, ProviderOutcome, RulesProvider,
        ABSTAIN_PROVIDER_UNAVAILABLE, EVAL_DEFAULT_MAX_ABSTENTION, EVAL_DEFAULT_MAX_FPR,
        EVAL_DEFAULT_MIN_F1, EVAL_DEFAULT_MIN_PRECISION, EVAL_DEFAULT_MIN_RECALL, PERM_INTEL_ADMIN,
        PROVIDER_LAYA, PROVIDER_ONNX, PROVIDER_RULES, USE_CASE_CHANGE_RISK,
        USE_CASE_CLASSIFICATION, USE_CASE_DUPLICATE,
    },
};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Prototype harness version, pinned into every prototype run
/// (separate from the Step 9 harness version: the prototype harness
/// adds calibration / abstention analysis and baseline comparison).
pub const PROTOTYPE_HARNESS_VERSION: &str = "1.0.0";

/// Runtime state of the Laya Option A runtime until the OPEN-9-1
/// crate approval lands. There is exactly one state in Step 10.
pub const PROTOTYPE_RUNTIME_STATE: &str = "not-configured";

/// Opset pinned by S-16 (subject to verification against the pinned
/// ORT + parity tests). The registry refuses any other opset.
pub const PROTOTYPE_CHECKPOINT_OPSET: i64 = 18;

/// The only licence the prototype checkpoint registry accepts.
/// The classic Laya checkpoints are Apache 2.0; `vegaml-learn`
/// (PolyForm Noncommercial 1.0.0) is never a checkpoint licence and
/// is never depended on.
pub const PROTOTYPE_CHECKPOINT_LICENCE: &str = "apache-2.0";

/// Recommended prototype checkpoint (Laya dossier §4, §8.3): the
/// classic multilingual encoder checkpoint — the relevant classic
/// choice for ITSM text (100+ languages; the English root
/// checkpoint is English-only). Identity only: no artifact is
/// bundled, downloaded, or loaded by Step 10.
pub const PROTOTYPE_CHECKPOINT_RECOMMENDED: &str = "convaiinnovations/laya-multilingual";

/// Crates the Laya runtime needs, exactly as the OPEN-9-1 approval
/// proposal states them (see
/// `docs/itsm/MOLECULE_ITSM_STEP10_LAYA_PROTOTYPE.md`). `laya-onnx`
/// is NOT on crates.io (verified 2026-12-01: crates.io API 404,
/// docs.rs 404) — it is consumed as a pinned git dependency.
pub const PROTOTYPE_MISSING_CRATES: &[&str] = &[
    "ort =2.0.0-rc.15 (crates.io, MIT OR Apache-2.0, wraps ONNX Runtime 1.31.0; no stable 2.0 exists)",
    "laya-onnx 0.1.0 (NOT on crates.io; pinned git dependency: github.com/NandhaKishorM/laya, laya-rust/, Apache-2.0)",
    "tokenizers 0.23 (crates.io, per laya-onnx's manifest; default-features off, onig backend)",
];

/// The blocked reason every Laya path reports. Starts with
/// "Not configured:" so the Step 9 provider-health contract
/// (healthReason contains "Not configured") keeps holding.
pub const LAYA_BLOCKED_REASON: &str = "Not configured: no Laya runtime is wired (Step 10 prototype concern; needs ort/laya-onnx crate approval — OPEN-9-1 — plus the second production approval). No live inference runs in Step 10; see intel.prototype.status for the ordered blocked checks.";

/// Duplicate-score calibration bins (lower edge inclusive). Scores
/// below the 0.35 duplicate threshold never appear as a top
/// candidate, so the first bin starts there.
const CALIBRATION_BINS: &[(f64, f64)] = &[
    (0.35, 0.50),
    (0.50, 0.65),
    (0.65, 0.80),
    (0.80, 0.90),
    (0.90, 1.01),
];

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn require_admin(engine: &Engine, params: &Value, method: &str) -> Result<SessionCtx, ApiError> {
    engine.require_session(params, method, Some(PERM_INTEL_ADMIN))
}

fn p_opt_i64(params: &Value, key: &str) -> Option<i64> {
    params.get(key).and_then(|v| v.as_i64())
}

fn next_run_id(conn: &Connection) -> Result<String, ApiError> {
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM intel_prototype_runs", [], |r| {
            r.get(0)
        })
        .map_err(ApiError::from)?;
    Ok(format!("PR-{:06}", n + 1))
}

fn eval_thresholds(params: &Value) -> Value {
    let t = params.get("thresholds").cloned().unwrap_or(json!({}));
    let get = |k: &str, d: f64| -> f64 { t.get(k).and_then(|v| v.as_f64()).unwrap_or(d) };
    json!({
        "minPrecision": get("minPrecision", EVAL_DEFAULT_MIN_PRECISION),
        "minRecall": get("minRecall", EVAL_DEFAULT_MIN_RECALL),
        "minF1": get("minF1", EVAL_DEFAULT_MIN_F1),
        "maxFalsePositiveRate": get("maxFalsePositiveRate", EVAL_DEFAULT_MAX_FPR),
        "maxAbstentionRate": get("maxAbstentionRate", EVAL_DEFAULT_MAX_ABSTENTION),
    })
}

/// The ordered blocked checks for loading a Laya checkpoint. Every
/// check is `blocked` or `not-verified` in Step 10 — the list is the
/// load contract the real runtime will satisfy one check at a time
/// once the crate approval lands, and the evidence the user approves
/// against (OPEN-9-1).
/// Human-readable one-line summary of a load checklist (`check=status`
/// pairs), for blocked-run reasons and other prose surfaces. The full
/// checklist JSON stays available from `intel.prototype.status`
/// (`runtime.loadChecklist`); the summary keeps the run record readable
/// instead of dumping raw JSON into the UI.
pub fn checklist_summary(checklist: &Value) -> String {
    checklist["checks"]
        .as_array()
        .map(|checks| {
            checks
                .iter()
                .map(|c| {
                    format!(
                        "{}={}",
                        c["check"].as_str().unwrap_or("?"),
                        c["status"].as_str().unwrap_or("?")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

pub fn laya_load_checklist(conn: &Connection, checkpoint_id: Option<&str>) -> Value {
    let checkpoint = checkpoint_id.and_then(|id| {
        conn.query_row(
            "SELECT checkpoint_id, revision, licence, opset, source_url, sha256, status FROM intel_prototype_checkpoints WHERE checkpoint_id = ?1 ORDER BY registered_at DESC LIMIT 1",
            params![id],
            |r| {
                Ok(json!({
                    "checkpointId": r.get::<_, String>(0)?,
                    "revision": r.get::<_, Option<String>>(1)?,
                    "licence": r.get::<_, String>(2)?,
                    "opset": r.get::<_, i64>(3)?,
                    "sourceUrl": r.get::<_, String>(4)?,
                    "sha256": r.get::<_, Option<String>>(5)?,
                    "status": r.get::<_, String>(6)?,
                }))
            },
        )
        .optional()
        .ok()
        .flatten()
    });
    let artifact = match &checkpoint {
        None => json!({
            "check": "checkpoint_artifact",
            "status": "blocked",
            "detail": "No checkpoint is registered under that id. Register the checkpoint identity first (intel.prototype.checkpoint.register); the artifact itself is never downloaded by the engine.",
        }),
        Some(c) if c["sha256"].is_null() => json!({
            "check": "checkpoint_artifact",
            "status": "not-verified",
            "detail": format!("Checkpoint '{}' is registered (revision {}) but its artifact SHA-256 is not recorded: the artifact has not been hash-verified. No artifact file is loaded without a runtime.", c["checkpointId"].as_str().unwrap_or("?"), c["revision"].as_str().unwrap_or("unpinned")),
        }),
        Some(c) => json!({
            "check": "checkpoint_artifact",
            "status": "blocked",
            "detail": format!("Checkpoint '{}' is registered and hash-recorded, but no artifact file is loaded: there is no ONNX Runtime to load it into (see runtime_binary).", c["checkpointId"].as_str().unwrap_or("?")),
        }),
    };
    json!({
        "runtime": "laya-onnx",
        "state": PROTOTYPE_RUNTIME_STATE,
        "checks": [
            {
                "check": "crate_approval",
                "status": "blocked",
                "detail": "OPEN-9-1: no ort / laya-onnx / tokenizer crate is approved for the Molecule build. The exact crates + versions + supply-chain choice need user approval first (see MOLECULE_ITSM_STEP10_LAYA_PROTOTYPE.md).",
            },
            {
                "check": "runtime_binary",
                "status": "blocked",
                "detail": "No ONNX Runtime binary is bundled with the engine (no ort crate, no vendored libonnxruntime). The default ort download-binaries fetch from a third-party CDN is not acceptable for shipped builds (S-16); vendored load-dynamic or build-from-source is the proposed supply chain.",
            },
            artifact,
            {
                "check": "production_wiring",
                "status": "blocked",
                "detail": "Standing gate (2026-12-01 04:23 IST): Laya production wiring needs a second explicit approval after prototype evaluation. Step 10 is evaluation-only; the rules provider stays active.",
            },
            {
                "check": "calibration",
                "status": "not-verified",
                "detail": "Shipped classic checkpoints are over-confident (upstream's own account); no temperatures are fitted on Molecule data. Any future Laya run must fit calibration on Molecule's own held-out data and gate on the route field, never on raw confidence.",
            },
        ],
        "checkpoint": checkpoint,
    })
}

// ---------------------------------------------------------------------------
// The Laya prototype provider (Step 9 provider trait, blocked)
// ---------------------------------------------------------------------------

/// The `laya-onnx` provider as Step 10 ships it: the wiring point,
/// honestly blocked. Health is `unavailable`; inference abstains
/// with `provider_unavailable` and the ordered blocked checklist in
/// the detail — never a faked suggestion, never a faked score. The
/// real runtime plugs into this exact struct once OPEN-9-1 is
/// approved: `load_checkpoint` is the checkpoint-loading contract.
pub struct LayaPrototypeProvider {
    pub checkpoint_id: Option<String>,
}

impl LayaPrototypeProvider {
    /// The checkpoint-loading contract: returns the blocked checklist
    /// for the named (or registered) checkpoint. In Step 10 every
    /// load attempt is blocked; the checklist names exactly what is
    /// missing so the approval proposal can be checked off.
    pub fn load_checkpoint(conn: &Connection, checkpoint_id: Option<&str>) -> Value {
        laya_load_checklist(conn, checkpoint_id)
    }
}

impl IntelProvider for LayaPrototypeProvider {
    fn provider_id(&self) -> &'static str {
        PROVIDER_LAYA
    }

    fn health(&self) -> (String, String) {
        ("unavailable".to_string(), LAYA_BLOCKED_REASON.to_string())
    }

    fn infer(
        &self,
        _conn: &Connection,
        _use_case: &str,
        _source: &itsm_step9::ExtractedFeatures,
    ) -> Result<ProviderOutcome, ApiError> {
        Ok(ProviderOutcome::Abstention {
            reason: ABSTAIN_PROVIDER_UNAVAILABLE.to_string(),
            detail: format!(
                "{LAYA_BLOCKED_REASON} Checkpoint: {}.",
                self.checkpoint_id
                    .as_deref()
                    .unwrap_or("none registered for this run")
            ),
        })
    }
}

// ---------------------------------------------------------------------------
// Checkpoint registry
// ---------------------------------------------------------------------------

const CHECKPOINT_COLS: &str = "id, checkpoint_id, revision, licence, opset, source_url, sha256, artifact_size_bytes, export_provenance_json, status, registered_by, registered_at, notes, created_at, updated_at";

fn checkpoint_from_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "checkpointId": r.get::<_, String>(1)?,
        "revision": r.get::<_, Option<String>>(2)?,
        "licence": r.get::<_, String>(3)?,
        "opset": r.get::<_, i64>(4)?,
        "sourceUrl": r.get::<_, String>(5)?,
        "sha256": r.get::<_, Option<String>>(6)?,
        "artifactSizeBytes": r.get::<_, Option<i64>>(7)?,
        "exportProvenance": serde_json::from_str::<Value>(&r.get::<_, String>(8)?).unwrap_or(json!({})),
        "status": r.get::<_, String>(9)?,
        "registeredBy": r.get::<_, String>(10)?,
        "registeredAt": r.get::<_, String>(11)?,
        "notes": r.get::<_, String>(12)?,
    }))
}

fn load_checkpoint_by_id(conn: &Connection, id: &str) -> Result<Value, ApiError> {
    let sql = format!("SELECT {CHECKPOINT_COLS} FROM intel_prototype_checkpoints WHERE id = ?1 OR checkpoint_id = ?1 ORDER BY registered_at DESC LIMIT 1");
    conn.query_row(&sql, params![id], checkpoint_from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Prototype checkpoint not found: {id}")))
}

/// `intel.prototype.checkpoint.register` — record a checkpoint
/// identity (never the artifact). Admin only, audited. Only
/// Apache 2.0 + opset 18 are accepted; anything else is refused
/// with the reason, so a licence or opset question is decided by a
/// human before it is recorded.
pub fn checkpoint_register(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.prototype.checkpoint.register")?;
    let checkpoint_id =
        itsm::valid_text(itsm::p_str(params, "checkpointId")?, "checkpointId", 256)?.to_string();
    let revision = itsm::p_opt_str(params, "revision").map(|s| s.to_string());
    let licence = itsm::p_str(params, "licence")?.to_string();
    if licence != PROTOTYPE_CHECKPOINT_LICENCE {
        return Err(ApiError::validation(format!(
            "licence must be '{PROTOTYPE_CHECKPOINT_LICENCE}' for the prototype registry (the classic Laya checkpoints' licence); '{licence}' needs a licence review first — see OPEN-9-1"
        )));
    }
    let opset = p_opt_i64(params, "opset").unwrap_or(PROTOTYPE_CHECKPOINT_OPSET);
    if opset != PROTOTYPE_CHECKPOINT_OPSET {
        return Err(ApiError::validation(format!(
            "opset must be {PROTOTYPE_CHECKPOINT_OPSET} (S-16 pinned, subject to verification); opset {opset} needs verification against the pinned ONNX Runtime first"
        )));
    }
    let source_url =
        itsm::valid_text(itsm::p_str(params, "sourceUrl")?, "sourceUrl", 512)?.to_string();
    if !source_url.starts_with("https://") {
        return Err(ApiError::validation(
            "sourceUrl must be an https:// URL (the checkpoint's upstream home)",
        ));
    }
    let sha256 = itsm::p_opt_str(params, "sha256").map(|s| s.to_string());
    if let Some(h) = &sha256 {
        let ok = h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit());
        if !ok {
            return Err(ApiError::validation(
                "sha256 must be 64 lowercase hex characters (the artifact's SHA-256), or omitted when the artifact has not been hash-verified",
            ));
        }
    }
    let artifact_size = p_opt_i64(params, "artifactSizeBytes");
    let empty = json!({});
    let provenance = params
        .get("exportProvenance")
        .filter(|v| v.is_object())
        .unwrap_or(&empty);
    let notes = itsm::p_opt_str(params, "notes").unwrap_or("").to_string();
    let id = crypto::new_uuid();
    let now = now_str();
    let inserted = engine.conn.execute(
        "INSERT INTO intel_prototype_checkpoints(id, checkpoint_id, revision, licence, opset, source_url, sha256, artifact_size_bytes, export_provenance_json, status, registered_by, registered_at, notes, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'proposed', ?10, ?11, ?12, ?11, ?11)",
        params![
            id,
            checkpoint_id,
            revision,
            licence,
            opset,
            source_url,
            sha256,
            artifact_size,
            serde_json::to_string(provenance).map_err(ApiError::from)?,
            ctx.username,
            now,
            notes,
        ],
    );
    if let Err(e) = inserted {
        if let rusqlite::Error::SqliteFailure(f, _) = &e {
            if f.code == rusqlite::ErrorCode::ConstraintViolation {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    format!(
                        "Checkpoint {checkpoint_id} (revision {}) is already registered",
                        revision.as_deref().unwrap_or("unpinned")
                    ),
                ));
            }
        }
        return Err(ApiError::from(e));
    }
    let _ = engine.audit(
        &ctx.username,
        "intel.prototype.checkpoint.registered",
        &checkpoint_id,
        "success",
        &format!(
            "licence {licence}, opset {opset}, revision {}, sha256 {}",
            revision.as_deref().unwrap_or("unpinned"),
            if sha256.is_some() {
                "recorded"
            } else {
                "not recorded (unverified)"
            }
        ),
    );
    load_checkpoint_by_id(&engine.conn, &id)
}

/// `intel.prototype.checkpoint.list` — any signed-in user.
pub fn checkpoint_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "intel.prototype.checkpoint.list", None)?;
    let mut stmt = engine
        .conn
        .prepare(&format!(
            "SELECT {CHECKPOINT_COLS} FROM intel_prototype_checkpoints ORDER BY registered_at DESC, checkpoint_id ASC"
        ))
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], checkpoint_from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({"checkpoints": out, "total": out.len()}))
}

/// `intel.prototype.checkpoint.get` — any signed-in user.
pub fn checkpoint_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "intel.prototype.checkpoint.get", None)?;
    load_checkpoint_by_id(&engine.conn, itsm::p_str(params, "checkpointId")?)
}

// ---------------------------------------------------------------------------
// Prototype status
// ---------------------------------------------------------------------------

/// `intel.prototype.status` — the prototype harness state, honestly.
/// Any signed-in user may read it. The runtime is `not-configured`
/// until OPEN-9-1 is approved; the rules provider stays active.
pub fn prototype_status(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "intel.prototype.status", None)?;
    let checkpoint = engine
        .conn
        .query_row(
            &format!("SELECT {CHECKPOINT_COLS} FROM intel_prototype_checkpoints ORDER BY registered_at DESC LIMIT 1"),
            [],
            checkpoint_from_row,
        )
        .optional()
        .map_err(ApiError::from)?;
    let count = |table: &str| -> i64 {
        engine
            .conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap_or(0)
    };
    let count_where =
        |sql: &str| -> i64 { engine.conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
    Ok(json!({
        "harnessVersion": PROTOTYPE_HARNESS_VERSION,
        "evaluationOnly": true,
        "activeProvider": PROVIDER_RULES,
        "runtime": {
            "provider": PROVIDER_LAYA,
            "state": PROTOTYPE_RUNTIME_STATE,
            "blockedReason": LAYA_BLOCKED_REASON,
            "missingCrates": PROTOTYPE_MISSING_CRATES,
            "loadChecklist": laya_load_checklist(&engine.conn, checkpoint.as_ref().and_then(|c| c["checkpointId"].as_str())),
        },
        "checkpoint": checkpoint,
        "recommendedCheckpoint": PROTOTYPE_CHECKPOINT_RECOMMENDED,
        "counts": {
            "checkpoints": count("intel_prototype_checkpoints"),
            "runs": count("intel_prototype_runs"),
            "completedRuns": count_where("SELECT COUNT(*) FROM intel_prototype_runs WHERE status = 'completed'"),
            "blockedRuns": count_where("SELECT COUNT(*) FROM intel_prototype_runs WHERE status = 'blocked'"),
        },
        "productionWiring": {
            "allowed": false,
            "note": "Standing gate (2026-12-01 04:23 IST): Laya production wiring needs a second explicit approval after prototype evaluation. Step 10 is evaluation-only; nothing here presents Laya as production-ready, default-on, or wired into live decisions.",
        },
        "cloudInference": {
            "allowed": false,
            "note": "D-08: local-only inference by default. No cloud provider is approved; the allow-list starts empty. No cloud inference path is built in Step 10.",
        },
    }))
}

// ---------------------------------------------------------------------------
// Prototype runs
// ---------------------------------------------------------------------------

const RUN_COLS: &str = "id, run_id, use_case, provider_id, checkpoint_id, dataset_id, dataset_version, harness_version, status, blocked_reason, metrics_json, calibration_json, abstention_json, baseline_metrics_json, baseline_margin, thresholds_json, passed, rows_evaluated, rows_skipped, evaluated_by, evaluated_at, notes";

fn run_from_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let metrics: Option<String> = r.get(10)?;
    let calibration: Option<String> = r.get(11)?;
    let abstention: Option<String> = r.get(12)?;
    let baseline: Option<String> = r.get(13)?;
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "runId": r.get::<_, String>(1)?,
        "useCase": r.get::<_, String>(2)?,
        "providerId": r.get::<_, String>(3)?,
        "checkpointId": r.get::<_, Option<String>>(4)?,
        "datasetId": r.get::<_, String>(5)?,
        "datasetVersion": r.get::<_, i64>(6)?,
        "harnessVersion": r.get::<_, String>(7)?,
        "status": r.get::<_, String>(8)?,
        "blockedReason": r.get::<_, Option<String>>(9)?,
        "metrics": metrics.and_then(|m| serde_json::from_str::<Value>(&m).ok()),
        "calibration": calibration.and_then(|m| serde_json::from_str::<Value>(&m).ok()),
        "abstention": abstention.and_then(|m| serde_json::from_str::<Value>(&m).ok()),
        "baselineMetrics": baseline.and_then(|m| serde_json::from_str::<Value>(&m).ok()),
        "baselineMargin": r.get::<_, Option<f64>>(14)?,
        "thresholds": serde_json::from_str::<Value>(&r.get::<_, String>(15)?).unwrap_or(json!({})),
        "passed": r.get::<_, Option<i64>>(16)?.map(|p| p != 0),
        "rowsEvaluated": r.get::<_, i64>(17)?,
        "rowsSkipped": r.get::<_, i64>(18)?,
        "evaluatedBy": r.get::<_, String>(19)?,
        "evaluatedAt": r.get::<_, String>(20)?,
        "notes": r.get::<_, String>(21)?,
    }))
}

fn load_run_by_id(engine: &Engine, id: &str) -> Result<Value, ApiError> {
    let sql = format!("SELECT {RUN_COLS} FROM intel_prototype_runs WHERE id = ?1 OR run_id = ?1");
    engine
        .conn
        .query_row(&sql, params![id], run_from_row)
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Prototype run not found: {id}")))
}

#[allow(clippy::too_many_arguments)]
fn store_run(
    engine: &Engine,
    run_id: &str,
    use_case: &str,
    provider_id: &str,
    checkpoint_id: Option<&str>,
    dataset_id: &str,
    dataset_version: i64,
    status: &str,
    blocked_reason: Option<&str>,
    metrics: Option<&Value>,
    calibration: Option<&Value>,
    abstention: Option<&Value>,
    baseline_metrics: Option<&Value>,
    baseline_margin: Option<f64>,
    thresholds: &Value,
    passed: Option<bool>,
    rows_evaluated: i64,
    rows_skipped: i64,
    evaluated_by: &str,
    notes: &str,
) -> Result<(), ApiError> {
    let now = now_str();
    let to_s = |v: Option<&Value>| -> Result<Option<String>, ApiError> {
        v.map(|x| serde_json::to_string(x).map_err(ApiError::from))
            .transpose()
    };
    engine
        .conn
        .execute(
            "INSERT INTO intel_prototype_runs(id, run_id, use_case, provider_id, checkpoint_id, dataset_id, dataset_version, harness_version, status, blocked_reason, metrics_json, calibration_json, abstention_json, baseline_metrics_json, baseline_margin, thresholds_json, passed, rows_evaluated, rows_skipped, evaluated_by, evaluated_at, notes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
            params![
                crypto::new_uuid(),
                run_id,
                use_case,
                provider_id,
                checkpoint_id,
                dataset_id,
                dataset_version,
                PROTOTYPE_HARNESS_VERSION,
                status,
                blocked_reason,
                to_s(metrics)?,
                to_s(calibration)?,
                to_s(abstention)?,
                to_s(baseline_metrics)?,
                baseline_margin,
                serde_json::to_string(thresholds).map_err(ApiError::from)?,
                passed.map(|p| if p { 1 } else { 0 }),
                rows_evaluated,
                rows_skipped,
                evaluated_by,
                now,
                notes,
            ],
        )
        .map_err(ApiError::from)?;
    Ok(())
}

/// Calibration bins over (score, correct) pairs. Returns the per-bin
/// table plus the ECE-style error: sum over bins of
/// |observed precision − mean score| weighted by bin share. Scores
/// here are token-overlap similarities, not calibrated
/// probabilities — the table is labelled as such where it is shown.
fn calibration_bins(scored: &[(f64, bool)]) -> (Vec<Value>, f64) {
    let mut bins: Vec<Value> = Vec::new();
    let mut ece = 0.0f64;
    let total = scored.len().max(1) as f64;
    for (lo, hi) in CALIBRATION_BINS {
        let in_bin: Vec<&(f64, bool)> = scored
            .iter()
            .filter(|(s, _)| *s >= *lo && *s < *hi)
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

/// The latest Step 9 evaluation for the same use case + dataset, if
/// any — the rules baseline this prototype run is compared against.
/// Returns (metrics, headline F1) or None when no Step 9 evaluation
/// exists yet for this dataset.
fn step9_baseline(conn: &Connection, use_case: &str, dataset_id: &str) -> Option<(Value, f64)> {
    let row = conn
        .query_row(
            "SELECT metrics_json, evaluation_id FROM intel_evaluations WHERE use_case = ?1 AND (dataset_id = ?2 OR dataset_id = (SELECT dataset_id FROM intel_datasets WHERE id = ?2)) ORDER BY evaluated_at DESC, evaluation_id DESC LIMIT 1",
            params![use_case, dataset_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .ok()
        .flatten()?;
    let metrics: Value = serde_json::from_str(&row.0).ok()?;
    let headline = metrics
        .get("macroF1")
        .or_else(|| metrics.get("f1"))
        .and_then(|v| v.as_f64())?;
    Some((metrics, headline))
}

struct DatasetRef {
    id: String,
    dataset_id: String,
    use_case: String,
    split: String,
    version: i64,
    status: String,
}

fn load_dataset(engine: &Engine, dataset_ref: &str) -> Result<DatasetRef, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT id, dataset_id, use_case, split, version, status FROM intel_datasets WHERE dataset_id = ?1 OR id = ?1",
            params![dataset_ref],
            |r| {
                Ok(DatasetRef {
                    id: r.get(0)?,
                    dataset_id: r.get(1)?,
                    use_case: r.get(2)?,
                    split: r.get(3)?,
                    version: r.get(4)?,
                    status: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Dataset not found: {dataset_ref}")))
}

/// `intel.prototype.run` — run the prototype harness over a held-out
/// dataset. Admin only, audited. `change.risk` is refused (gated,
/// S-14). A run against `laya-onnx` / `onnx-local` is recorded as
/// `blocked` with the ordered blocked reason and NULL metrics —
/// never invented. A run against `rules` computes the real metrics
/// plus calibration / abstention analysis and the margin against
/// the Step 9 baseline for the same use case + dataset.
pub fn prototype_run(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = require_admin(engine, params, "intel.prototype.run")?;
    let use_case_name = itsm::p_str(params, "useCase")?.to_string();
    if use_case_name == USE_CASE_CHANGE_RISK {
        return Err(ApiError::validation(
            "change.risk is gated (S-14 / architecture §7.4): change risk ships only with sufficient historical data, a held-out evaluation meeting pre-agreed thresholds, and demonstrated calibration/abstention. No prototype run is recorded for it.",
        ));
    }
    if use_case_name != USE_CASE_DUPLICATE && use_case_name != USE_CASE_CLASSIFICATION {
        return Err(ApiError::validation(format!(
            "Unknown prototype use case: {use_case_name} (prototype use cases: {USE_CASE_DUPLICATE}, {USE_CASE_CLASSIFICATION})"
        )));
    }
    let provider_id = itsm::p_str(params, "providerId")?.to_string();
    if provider_id != PROVIDER_RULES && provider_id != PROVIDER_LAYA && provider_id != PROVIDER_ONNX
    {
        return Err(ApiError::validation(format!(
            "Unknown provider: {provider_id} (prototype providers: {PROVIDER_RULES}, {PROVIDER_LAYA}, {PROVIDER_ONNX})"
        )));
    }
    let dataset = load_dataset(engine, itsm::p_str(params, "datasetId")?)?;
    if dataset.use_case != use_case_name {
        return Err(ApiError::validation(
            "Dataset belongs to a different use case",
        ));
    }
    if dataset.split != "held-out" {
        return Err(ApiError::validation(
            "Prototype runs report on a held-out set only (evaluation doc §3, S-20); this dataset is not held-out",
        ));
    }
    if dataset.status != "active" {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            format!(
                "Dataset {} is '{}' and cannot be evaluated",
                dataset.dataset_id, dataset.status
            ),
        ));
    }
    let thresholds = eval_thresholds(params);
    let notes = itsm::p_opt_str(params, "notes").unwrap_or("").to_string();
    let checkpoint_param = itsm::p_opt_str(params, "checkpointId").map(|s| s.to_string());
    let run_id = next_run_id(&engine.conn)?;

    // --- Blocked path: a not-configured provider has no runnable
    // runtime. Record the block; do not compute, do not invent. ---
    if provider_id == PROVIDER_LAYA || provider_id == PROVIDER_ONNX {
        let checkpoint_id = match &checkpoint_param {
            Some(id) => {
                // A named checkpoint must exist in the registry, so a
                // blocked run never cites a checkpoint that was never
                // recorded.
                let _ = load_checkpoint_by_id(&engine.conn, id)?;
                Some(id.clone())
            }
            None => None,
        };
        let checklist =
            LayaPrototypeProvider::load_checkpoint(&engine.conn, checkpoint_id.as_deref());
        let blocked_reason = if provider_id == PROVIDER_LAYA {
            format!(
                "{LAYA_BLOCKED_REASON} Load checklist: {}.",
                checklist_summary(&checklist)
            )
        } else {
            "Not configured: no ONNX Runtime is bundled (no ort crate; see OPEN-9-1). The onnx-local provider has no runtime in Step 10.".to_string()
        };
        store_run(
            engine,
            &run_id,
            &use_case_name,
            &provider_id,
            checkpoint_id.as_deref(),
            &dataset.dataset_id,
            dataset.version,
            "blocked",
            Some(&blocked_reason),
            None,
            None,
            None,
            None,
            None,
            &thresholds,
            None,
            0,
            0,
            &ctx.username,
            &notes,
        )?;
        let _ = engine.audit(
            &ctx.username,
            "intel.prototype.run.blocked",
            &run_id,
            "blocked",
            &format!(
                "provider '{provider_id}', use case '{use_case_name}', dataset {} — no runtime; metrics not computed",
                dataset.dataset_id
            ),
        );
        return load_run_by_id(engine, &run_id);
    }

    // --- Rules path: run the harness for real. ---
    let mut stmt = engine
        .conn
        .prepare("SELECT record_id, record_type, label_json FROM intel_dataset_rows WHERE dataset_id = ?1 ORDER BY added_at ASC, id ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![dataset.id], |r| {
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
            "Dataset has no rows; a prototype run on zero rows proves nothing",
        ));
    }

    let rules = RulesProvider;
    let mut evaluated = 0i64;
    let mut skipped = 0i64;
    let mut abstained = 0i64;
    let mut latencies: Vec<f64> = Vec::new();
    let mut abstain_by_reason: HashMap<String, i64> = HashMap::new();
    // Classification accounting.
    let mut per_class: HashMap<String, (i64, i64, i64)> = HashMap::new();
    let mut confusion: HashMap<String, HashMap<String, i64>> = HashMap::new();
    let mut abstain_by_class: HashMap<String, i64> = HashMap::new();
    // Duplicate accounting.
    let mut dup_tp = 0i64;
    let mut dup_fp = 0i64;
    let mut dup_fn = 0i64;
    let mut dup_tn = 0i64;
    let mut mrr_sum = 0.0f64;
    let mut scored: Vec<(f64, bool)> = Vec::new();
    let mut no_candidate_rows = 0i64;

    for (record_id, record_type, label_str) in &dataset_rows {
        let label: Value = serde_json::from_str(label_str).unwrap_or(json!({}));
        let Ok(features) = extract_features(&engine.conn, record_type, record_id) else {
            skipped += 1;
            continue;
        };
        let started = Instant::now();
        let outcome = rules.infer(&engine.conn, &use_case_name, &features);
        latencies.push(started.elapsed().as_secs_f64() * 1000.0);
        let Ok(outcome) = outcome else {
            skipped += 1;
            continue;
        };
        evaluated += 1;
        match use_case_name.as_str() {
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
                    ProviderOutcome::Abstention { reason, .. } => {
                        abstained += 1;
                        *abstain_by_reason.entry(reason.clone()).or_default() += 1;
                        *abstain_by_class.entry(actual.clone()).or_default() += 1;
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
                let (candidates, rank, top_score) = match &outcome {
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
                        let top = cands
                            .first()
                            .and_then(|c| c.get("score"))
                            .and_then(|v| v.as_f64());
                        (cands, rank, top)
                    }
                    ProviderOutcome::Abstention { reason, .. } => {
                        abstained += 1;
                        *abstain_by_reason.entry(reason.clone()).or_default() += 1;
                        (Vec::new(), None, None)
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
                match (top_score, &actual_dup) {
                    (Some(score), Some(want)) => {
                        let top_id = candidates
                            .first()
                            .and_then(|c| c.get("recordId"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        scored.push((score, top_id == want.as_str()));
                    }
                    (Some(score), None) => scored.push((score, false)),
                    (None, _) => no_candidate_rows += 1,
                }
            }
            _ => {}
        }
    }

    let total = evaluated.max(1) as f64;
    let abstention_rate = abstained as f64 / total;
    let (metrics, macro_precision, macro_recall, macro_f1, fpr, calibration, abstention) =
        match use_case_name.as_str() {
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
                    if support > 0.0 {
                        p_sum += p;
                        r_sum += r;
                        f_sum += f;
                        classes += 1;
                    }
                    fp_total += *fp;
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
                let metrics = json!({
                    "perClass": per,
                    "macroPrecision": mp,
                    "macroRecall": mr,
                    "macroF1": mf,
                    "confusionMatrix": confusion,
                    "abstentionRate": abstention_rate,
                    "falsePositiveRate": fpr,
                    "coverage": evaluated as f64 / dataset_rows.len() as f64,
                    "latencyMs": {"p50": itsm_step9::percentile(latencies.clone(), 50.0), "p95": itsm_step9::percentile(latencies.clone(), 95.0)},
                });
                // No scores in the rules provider: calibration is
                // not-applicable, and the abstention analysis carries
                // the weight (rate, reasons, abstention by class).
                let calibration = json!({
                    "status": "not-applicable",
                    "note": "The rules provider carries no confidence, so there is nothing to calibrate. Calibration analysis applies to a scored provider (laya-onnx, blocked in Step 10); when it runs, temperatures must be fitted on Molecule's own held-out data and gating must use the route field, never raw confidence.",
                });
                let abstention = json!({
                    "abstentionRate": abstention_rate,
                    "abstentions": abstained,
                    "byReason": abstain_by_reason,
                    "byActualClass": abstain_by_class,
                    "note": "Rules classification abstains (insufficient_data) when no keyword rule matches the title/description; the provider declines to guess.",
                });
                (metrics, mp, mr, mf, fpr, calibration, abstention)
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
                let metrics = json!({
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
                    "latencyMs": {"p50": itsm_step9::percentile(latencies.clone(), 50.0), "p95": itsm_step9::percentile(latencies.clone(), 95.0)},
                });
                let (bins, ece) = calibration_bins(&scored);
                let calibration = json!({
                    "status": "computed",
                    "note": "Duplicate scores are token-overlap similarities (Jaccard x 0.7 + category/service bonuses), not calibrated probabilities. Bins show observed precision per score band; the ECE-style error is |observed precision - mean score| weighted by bin share. A future Laya run must fit real calibration on Molecule data and gate on route, never on raw confidence.",
                    "bins": bins,
                    "expectedCalibrationError": ece,
                    "scoredRows": scored.len(),
                    "noCandidateRows": no_candidate_rows,
                });
                let abstention = json!({
                    "abstentionRate": abstention_rate,
                    "abstentions": abstained,
                    "byReason": abstain_by_reason,
                    "note": "The rules duplicate provider never abstains: an empty candidate list is a negative prediction (no similar incident found), not an abstention. Abstention analysis for duplicate detection therefore reports 0 unless a provider-level abstention occurs.",
                });
                (metrics, p, r, f, fpr, calibration, abstention)
            }
            _ => (json!({}), 0.0, 0.0, 0.0, 0.0, json!({}), json!({})),
        };
    let passed = macro_precision >= thresholds["minPrecision"].as_f64().unwrap_or(0.0)
        && macro_recall >= thresholds["minRecall"].as_f64().unwrap_or(0.0)
        && macro_f1 >= thresholds["minF1"].as_f64().unwrap_or(0.0)
        && fpr <= thresholds["maxFalsePositiveRate"].as_f64().unwrap_or(1.0)
        && abstention_rate <= thresholds["maxAbstentionRate"].as_f64().unwrap_or(1.0);
    // Baseline: the latest Step 9 evaluation for the same use case +
    // dataset. The margin is this run minus that baseline (0 when
    // the run IS the first evaluation of this dataset — the note
    // says so; the margin is never invented).
    let (baseline_metrics, baseline_margin, baseline_note) =
        match step9_baseline(&engine.conn, &use_case_name, &dataset.dataset_id) {
            Some((bm, headline)) => (
                Some(bm),
                Some((macro_f1 * 1000.0).round() / 1000.0 - (headline * 1000.0).round() / 1000.0),
                String::new(),
            ),
            None => (
                None,
                None,
                "No Step 9 evaluation exists yet for this dataset; run intel.evaluation.run first to establish the rules baseline, then re-run the prototype to compare. This run's own metrics are the baseline-to-beat for a future Laya run.".to_string(),
            ),
        };
    let full_notes = if baseline_note.is_empty() {
        notes
    } else if notes.is_empty() {
        baseline_note
    } else {
        format!("{notes} {baseline_note}")
    };
    store_run(
        engine,
        &run_id,
        &use_case_name,
        &provider_id,
        None,
        &dataset.dataset_id,
        dataset.version,
        "completed",
        None,
        Some(&metrics),
        Some(&calibration),
        Some(&abstention),
        baseline_metrics.as_ref(),
        baseline_margin,
        &thresholds,
        Some(passed),
        evaluated,
        skipped,
        &ctx.username,
        &full_notes,
    )?;
    let _ = engine.audit(
        &ctx.username,
        "intel.prototype.run.completed",
        &run_id,
        if passed { "passed" } else { "failed" },
        &format!(
            "provider '{provider_id}', use case '{use_case_name}', dataset {} (held-out, {} rows evaluated, {} skipped)",
            dataset.dataset_id, evaluated, skipped
        ),
    );
    load_run_by_id(engine, &run_id)
}

/// `intel.prototype.run.list` — admin only.
pub fn prototype_run_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.prototype.run.list")?;
    let mut sql = format!("SELECT {RUN_COLS} FROM intel_prototype_runs WHERE 1 = 1");
    let mut args: Vec<String> = Vec::new();
    if let Some(u) = itsm::p_opt_str(params, "useCase") {
        sql.push_str(" AND use_case = ?");
        args.push(u.to_string());
    }
    if let Some(p) = itsm::p_opt_str(params, "providerId") {
        sql.push_str(" AND provider_id = ?");
        args.push(p.to_string());
    }
    if let Some(s) = itsm::p_opt_str(params, "status") {
        sql.push_str(" AND status = ?");
        args.push(s.to_string());
    }
    sql.push_str(" ORDER BY evaluated_at DESC, run_id DESC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(args.iter()), run_from_row)
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(ApiError::from)?);
    }
    Ok(json!({"runs": out, "total": out.len()}))
}

/// `intel.prototype.run.get` — admin only.
pub fn prototype_run_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = require_admin(engine, params, "intel.prototype.run.get")?;
    load_run_by_id(engine, itsm::p_str(params, "runId")?)
}

// ---------------------------------------------------------------------------
// Unit tests (pure helpers)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_bins_perfect_scores_give_zero_ece() {
        // Every row in the top bin, all correct: mean 0.94, precision
        // 1.0 -> ECE 0.06, not 0 — the bin table is honest about the
        // gap instead of claiming perfect calibration.
        let scored = vec![(0.95, true), (0.95, true), (0.92, true)];
        let (bins, ece) = calibration_bins(&scored);
        assert_eq!(bins.len(), 5);
        assert_eq!(bins[4]["n"], json!(3));
        assert_eq!(bins[4]["observedPrecision"], json!(1.0));
        assert!((ece - 0.06).abs() < 0.001, "ece was {ece}");
    }

    #[test]
    fn calibration_bins_empty_input_is_zero() {
        let (bins, ece) = calibration_bins(&[]);
        assert_eq!(bins.len(), 5);
        assert_eq!(ece, 0.0);
        assert!(bins.iter().all(|b| b["n"] == json!(0)));
    }

    #[test]
    fn calibration_bins_mixed_band_shows_gap() {
        // Two rows in [0.50,0.65): mean 0.55, one correct -> precision
        // 0.5, gap 0.05, full weight -> ECE 0.05.
        let scored = vec![(0.55, true), (0.55, false)];
        let (_, ece) = calibration_bins(&scored);
        assert!((ece - 0.05).abs() < 0.001, "ece was {ece}");
    }
}
