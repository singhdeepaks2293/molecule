//! Error types for the Molecule AAA engine.
//!
//! Errors surfaced to the renderer are user-safe: they never contain secrets,
//! tokens, passwords, TOTP codes, recovery codes, or stack traces.

use serde::Serialize;
use thiserror::Error;

/// Error codes mirror `ErrorCode` in `src/shared/ipc.ts` (v1 contract).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[allow(dead_code)] // All variants mirror the v1 ErrorCode union in src/shared/ipc.ts.
pub enum ErrorCode {
    #[serde(rename = "AUTH_SERVICE_UNAVAILABLE")]
    AuthServiceUnavailable,
    #[serde(rename = "INVALID_CREDENTIALS")]
    InvalidCredentials,
    #[serde(rename = "ACCOUNT_LOCKED")]
    AccountLocked,
    #[serde(rename = "ACCOUNT_DISABLED")]
    AccountDisabled,
    #[serde(rename = "MFA_REQUIRED")]
    MfaRequired,
    #[serde(rename = "MFA_INVALID")]
    MfaInvalid,
    #[serde(rename = "SESSION_EXPIRED")]
    SessionExpired,
    #[serde(rename = "PASSWORD_CHANGE_REQUIRED")]
    PasswordChangeRequired,
    #[serde(rename = "FIRST_ADMIN_REQUIRED")]
    FirstAdminRequired,
    #[serde(rename = "NOT_CONFIGURED")]
    NotConfigured,
    #[serde(rename = "PERMISSION_DENIED")]
    PermissionDenied,
    #[serde(rename = "VALIDATION_FAILED")]
    ValidationFailed,
    #[serde(rename = "CONFLICT")]
    Conflict,
    #[serde(rename = "UNSUPPORTED_CAPABILITY")]
    UnsupportedCapability,
    /// Automation Studio Phase 2 W4 (OD-14): a conditional outcome
    /// write found 0 rows — the instance was reclaimed (owner
    /// generation bumped) after this writer locked its node. The
    /// write is rejected, never retried, never re-executed.
    #[serde(rename = "STALE_FENCE_REJECTED")]
    StaleFenceRejected,
    /// Automation Studio Phase 2 W5 (OD-20): a definition names a
    /// waiting step (`wait.signal` / `wait.timer` / `wait.window`)
    /// inside its compensation list. Compensation nodes have no
    /// `waiting` state — a waiting compensation step is refused at
    /// validation and the definition is not saved. (The OD-20 doc
    /// names the generic VALIDATION_FAILED; W5 uses this more
    /// specific code — the intent, refused at validation naming the
    /// step key, is preserved.)
    #[serde(rename = "WAITING_COMPENSATION_PROHIBITED")]
    WaitingCompensationProhibited,
    /// Automation Studio Phase 2 W7 (contract matrix §6 step 7):
    /// a reconciliation verdict arrived for a node on an instance
    /// whose compensation phase is already terminal
    /// (`completed` / `partial` / `failed` / `abandoned`). The
    /// verdict is refused, audited, and never changes the terminal
    /// outcome — a terminal instance is never reopened.
    #[serde(rename = "LATE_RECONCILIATION_REFUSED_TERMINAL")]
    LateReconciliationRefusedTerminal,
    /// Automation Studio Phase 2 W7 (OD-12 / B5): resume or
    /// re-run of compensation is refused while unresolved
    /// (`uncertain` / `state-check`) nodes remain — the phase is
    /// `needs_intervention`, or a `running` phase still has an
    /// uncertain compensation node. Resolve the nodes first
    /// (`workflow.reconcile` / `workflow.checkStep`); the phase
    /// moves to `pending` when the last one resolves.
    #[serde(rename = "COMPENSATION_BLOCKED_NEEDS_INTERVENTION")]
    CompensationBlockedNeedsIntervention,
    /// Automation Studio Phase 2 W7 (OD-12): compensation cannot
    /// be resumed from this phase — the phase is already terminal
    /// (`completed` / `partial` / `failed` / `abandoned`), there is
    /// no compensation list (`not_started`), or the instance is not
    /// `failed`.
    #[serde(rename = "COMPENSATION_NOT_RESUMABLE")]
    CompensationNotResumable,
    /// Self-update (issue #35, Q2): the engine is in maintenance
    /// mode for a staged update — it is not accepting new workflow
    /// executions (or any other work that could create a new
    /// ownership claim) until the update is promoted, rolled back,
    /// or cancelled. Existing (resumable) work is unaffected; only
    /// NEW starts are refused, so a client that sees this retries
    /// after the update instead of losing the request silently.
    #[serde(rename = "MAINTENANCE_MODE")]
    MaintenanceMode,
    /// #34: per-token / auth-failure rate bucket exhausted.
    #[serde(rename = "RATE_LIMITED")]
    RateLimited,
    #[serde(rename = "UNKNOWN")]
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::ValidationFailed, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Conflict, message)
    }

    pub fn denied(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::PermissionDenied, message)
    }

    pub fn stale_fence(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::StaleFenceRejected, message)
    }

    pub fn waiting_compensation_prohibited(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::WaitingCompensationProhibited, message)
    }

    pub fn late_reconciliation_refused_terminal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::LateReconciliationRefusedTerminal, message)
    }

    pub fn compensation_blocked_needs_intervention(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::CompensationBlockedNeedsIntervention, message)
    }

    pub fn compensation_not_resumable(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::CompensationNotResumable, message)
    }

    pub fn maintenance_mode(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::MaintenanceMode, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::UnsupportedCapability, message)
    }

    pub fn unknown(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unknown, message)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {}",
            serde_json::to_string(&self.code).unwrap_or_default(),
            self.message
        )
    }
}

impl std::error::Error for ApiError {}

/// Internal engine errors; converted to [`ApiError`] at the RPC boundary.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("database error")]
    Db(#[from] rusqlite::Error),
    #[error("crypto error: {0}")]
    Crypto(String),
    #[error("serialization error")]
    Serde(#[from] serde_json::Error),
    #[error("io error")]
    Io(#[from] std::io::Error),
    #[error("api error: {0:?}")]
    Api(#[from] ApiError),
    #[error("schema migration failed: {0}")]
    Migration(String),
}

impl From<EngineError> for ApiError {
    fn from(e: EngineError) -> Self {
        match e {
            EngineError::Api(api) => api,
            EngineError::Db(_)
            | EngineError::Serde(_)
            | EngineError::Io(_)
            | EngineError::Crypto(_)
            | EngineError::Migration(_) => ApiError::unknown("Internal engine error"),
        }
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(_: rusqlite::Error) -> Self {
        ApiError::unknown("Internal engine error")
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(_: serde_json::Error) -> Self {
        ApiError::unknown("Internal engine error")
    }
}

/// Step 16: the Relay supervisor and evidence store do filesystem
/// I/O directly (spawning the worker, writing evidence files). An
/// I/O failure there is an internal engine error, never a user-safe
/// detail (paths can name the data dir) — same mapping as the
/// `EngineError::Io` arm above.
impl From<std::io::Error> for ApiError {
    fn from(_: std::io::Error) -> Self {
        ApiError::unknown("Internal engine error")
    }
}
