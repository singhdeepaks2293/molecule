//! ITSM Step 16 — Local Relay (Rust engine / Core side only).
//!
//! The Relay is the first real executor behind `relay.job.submit`:
//! a Python worker runs as a child process of the engine (stdio
//! NDJSON, per-launch HMAC key over an inherited fd 3 — never argv,
//! never env), supervised by the engine itself (5 s startup budget,
//! 30 s heartbeat watchdog, ONE auto-restart per failure episode,
//! then an honest down state). The Step 13 watchdog lives in the
//! Electron main and `scripts/web-server.mjs` has no restart logic,
//! so in the Docker-first topology the ENGINE must supervise the
//! worker — that supervision is this module (deliverable D4).
//!
//! Scope (Step 16, LAB-ONLY): read-only capabilities only —
//! `inventory.collect`, `config.fetch`, `config.backup`. A job's
//! target CI must belong to a Relay Group with `lab_only = 1`;
//! production devices are out of scope, never a target. No fake
//! execution anywhere: without the runtime, `relay.job.submit`
//! refuses with `relay-runtime-not-installed`; without a lab group
//! it refuses with a named lab-only refusal.
//!
//! Rules enforced here (all engine-side, never UI-only):
//!
//! * Every mutating method emits its registered event in the same
//!   transaction as the domain row + audit row (the event mandate).
//!   Payloads carry ids/states/codes/hashes only — no configs,
//!   command text, device output, credentials, or free text.
//! * The failure-mapping TABLE lives in Core (Relay Design §9):
//!   the worker reports a driver error *code*; Core re-maps it to
//!   one of the six failure kinds. The worker's `failureKind` field
//!   is IGNORED. An unknown code maps to `protocol-response` —
//!   never connectivity, never success.
//! * Evidence is content-addressed files under
//!   `<data-dir>/evidence/<first-2-hex>/<sha256>` (0600 files, 0700
//!   dirs): write file + fsync, then insert the row in the same
//!   transaction as the event + audit rows; hash-verify on read.
//!   Core re-scans every artifact before persisting (the event
//!   secret scan's sibling); a hit redacts the span to `[REDACTED]`
//!   and records pattern + byte offset, never the matched text.
//! * Job results arrive as signals to the waiting workflow instance
//!   (`workflow.signal`, name `relay-job-result`) — never as trigger
//!   hops: no workflow instance is ever started from a job event.
//! * Limits are enforced in Core at dispatch: 20 targets/job,
//!   3 consecutive authentication failures suspend an endpoint's
//!   credential, 15 s connect / 60 s per-command read (envelope
//!   limits the worker enforces; Core enforces the 10 min job
//!   wall-clock), 5 concurrent jobs per group, 5 MiB evidence/job.
//!
//! The Python worker itself is NOT in this repo (separate worker);
//! the supervisor is tested against `rust/tests/fake_relay_worker.py`
//! (stdlib only), which speaks the real NDJSON protocol.

use std::{
    os::unix::{io::AsRawFd, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

use rand::RngExt;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::{
    crypto,
    engine::{now_str, Engine, SessionCtx},
    error::ApiError,
    itsm::{change_execution_facts, enqueue_event_for, enqueue_event_for_actor, in_tx},
    workflow::WorkflowInstance,
};

// ---------------------------------------------------------------------------
// Permissions (Step 16, D2 — seeded in migration v18, mirroring the
// Step 14 workflow seeding in v16). Grants: relay:read Admin /
// Operator / Read-Only; relay:manage, relay:submit, relay:hostkey_trust,
// relay:evidence_read Admin only; Approver none.
// ---------------------------------------------------------------------------

pub const PERM_RELAY_READ: &str = "relay:read";
pub const PERM_RELAY_MANAGE: &str = "relay:manage";
pub const PERM_RELAY_SUBMIT: &str = "relay:submit";
pub const PERM_RELAY_HOSTKEY_TRUST: &str = "relay:hostkey_trust";
pub const PERM_RELAY_EVIDENCE_READ: &str = "relay:evidence_read";

// ---------------------------------------------------------------------------
// Limits (Relay Design §2.3/§2.4 as confirmed for Step 16; the task
// brief's limits win where they differ — 5 MiB evidence/job, 10 min
// job wall-clock, 5 concurrent jobs per group).
// ---------------------------------------------------------------------------

/// Read-only capabilities Step 16 dispatches. Everything else —
/// notably `config.diff` (needs a plan, Step 17) and the mutating
/// `config.apply` / `config.rollback` — is refused with a named
/// `UNSUPPORTED_CAPABILITY`.
pub const READ_ONLY_CAPABILITIES: &[&str] = &[
    "inventory.collect",
    "config.fetch",
    "config.backup",
    "precheck.run",
    // Verify loop (#1, D-V4): post-phase collect + parse, same
    // read-only envelope/delegation/limits as `precheck.run`; the
    // compare/verdict judgement stays engine-side (checks.rs).
    "verify.run",
];

/// Worker capability advertisement (issue #17, plan §5.2 + review
/// finding 3). The worker advertises, on every heartbeat, what THIS
/// build implements (platform -> capability list), derived from its
/// own CAPABILITIES_BY_PLATFORM. The engine validates the payload
/// itself — never stores it as-is:
///
/// * vocabulary: platform keys must be known platforms, capability
///   values must be known capabilities (the worker's vocabulary);
/// * size cap: the serialized `capabilities` object must fit in
///   [`MAX_ADVERTISEMENT_BYTES`];
/// * malformed payload: keep the last good advertisement + record
///   the error, never clear silently;
/// * launch scoping: the advertisement lives on the [`RelayChild`]
///   and dies with it, so a downgraded/restarted worker can never
///   inherit the previous build's capabilities;
/// * group aggregation: a single local worker serves all groups in
///   v0; if multiple workers ever serve one group, the group
///   capability is the INTERSECTION of their advertisements
///   (fail-closed — a union would re-create the misleading-job
///   symptom via envelope check 5).
///
/// A stale or mismatched advertisement can only cause a submit-time
/// refusal, never an unsupported job: the worker-side envelope check
/// 5 stays authoritative per job (defense in depth). An engine
/// running v21 against an OLD worker (no advertisement) fails every
/// submit closed — never assumes support.
pub const KNOWN_RELAY_PLATFORMS: &[&str] = &["ios-xe", "eos", "fortios"];
pub const KNOWN_RELAY_TRANSPORTS: &[&str] = &["ssh", "tcp-cli", "eapi"];

/// Canonical endpoint transport (ssh|tcp-cli|eapi), or None.
/// Never defaults unknown/missing to ssh at dispatch: that sent
/// Netmiko SSH at a tcp-cli lab console (NETMIKO_SSH_FAILED).
pub fn normalize_relay_transport(raw: &str) -> Option<String> {
    let t = raw.trim().to_ascii_lowercase().replace('_', "-");
    let t = if t == "tcpcli" || t == "tcp" { "tcp-cli".to_string() } else { t };
    KNOWN_RELAY_TRANSPORTS.contains(&t.as_str()).then_some(t)
}
pub const KNOWN_WORKER_CAPABILITIES: &[&str] = &[
    "inventory.collect",
    "config.fetch",
    "config.backup",
    "config.diff",
    "precheck.run",
    "verify.run",
    "config.apply",
];
pub const MAX_ADVERTISEMENT_BYTES: usize = 4096;

/// Rejection validation (issue #16, plan §3): the engine validates
/// every worker `rejected` result against this closed vocabulary
/// (`validate_rejection`, below). The worker's kebab reason key is
/// preserved in `rejection.reasonKey` / per-target
/// `details.reasonKey`, but the engine-owned failure code comes
/// from the mapping table — never the worker's raw text.
pub const MAX_REJECTION_DETAILS_BYTES: usize = 4096;
pub const KNOWN_REJECTION_REASONS: &[&str] = &[
    "bad-signature",
    "expired",
    "nonce-replay",
    "wrong-relay-group",
    "unsupported-capability",
    "plan-unexpected",
    "plan-required",
    "malformed-envelope",
];

/// The local worker's `relays` row (issue #21): a fixed id, so
/// `relay.node.get` can address it without knowing a launch. It can
/// never collide with a registered node id (`new_id("node")` is
/// `node_<uuid>`), and the worker's own events already use "local"
/// as its relayNodeId.
pub const LOCAL_RELAY_NODE_ID: &str = "local";
pub const LOCAL_RELAY_NODE_NAME: &str = "Local Relay Worker";

/// The running worker's validated capability advertisement, scoped
/// to its launch (stored on the [`RelayChild`]).
#[derive(Clone, Debug, Default)]
pub struct AdvertisedCapabilities {
    pub worker_version: Option<String>,
    /// platform -> sorted, de-duplicated capability list.
    pub capabilities: std::collections::BTreeMap<String, Vec<String>>,
}

impl AdvertisedCapabilities {
    /// True when this advertisement covers (platform, capability).
    pub fn supports(&self, platform: &str, capability: &str) -> bool {
        self.capabilities
            .get(platform)
            .map(|caps| caps.iter().any(|c| c == capability))
            .unwrap_or(false)
    }

    /// The advertisement as JSON (platform -> capability list), for
    /// `relay.health` and the `relays.capabilities_json` column.
    pub fn to_json(&self) -> Value {
        let mut obj = serde_json::Map::new();
        for (platform, caps) in &self.capabilities {
            obj.insert(platform.clone(), json!(caps));
        }
        Value::Object(obj)
    }
}

/// Validate a worker heartbeat's capability advertisement (finding
/// 3). Returns the normalized advertisement, or a human-readable
/// reason the payload is malformed.
pub fn validate_advertisement(v: &Value) -> Result<AdvertisedCapabilities, String> {
    let caps = match v.get("capabilities") {
        None => return Err("heartbeat carries no capabilities payload".to_string()),
        Some(c) => c,
    };
    let serialized = serde_json::to_string(caps).unwrap_or_default();
    if serialized.len() > MAX_ADVERTISEMENT_BYTES {
        return Err(format!(
            "capabilities payload exceeds the {MAX_ADVERTISEMENT_BYTES}-byte cap ({} bytes)",
            serialized.len()
        ));
    }
    let obj = caps
        .as_object()
        .ok_or_else(|| "capabilities is not an object".to_string())?;
    let worker_version = match v.get("workerVersion") {
        None => None,
        Some(w) => Some(
            w.as_str()
                .ok_or_else(|| "workerVersion is not a string".to_string())?
                .to_string(),
        ),
    };
    let mut capabilities: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for (platform, list) in obj {
        if !KNOWN_RELAY_PLATFORMS.contains(&platform.as_str()) {
            return Err(format!("unknown platform in advertisement: {platform}"));
        }
        let arr = list
            .as_array()
            .ok_or_else(|| format!("capabilities for platform {platform} is not a list"))?;
        let mut caps_vec: Vec<String> = Vec::new();
        for c in arr {
            let s = c
                .as_str()
                .ok_or_else(|| format!("capability for platform {platform} is not a string"))?;
            if !KNOWN_WORKER_CAPABILITIES.contains(&s) {
                return Err(format!("unknown capability in advertisement: {s}"));
            }
            if !caps_vec.iter().any(|x| x == s) {
                caps_vec.push(s.to_string());
            }
        }
        caps_vec.sort();
        capabilities.insert(platform.clone(), caps_vec);
    }
    Ok(AdvertisedCapabilities {
        worker_version,
        capabilities,
    })
}

/// Worker reason -> (check id, engine failure code, safe UI
/// message) (issue #16, plan §3.5). The safe message is a fixed
/// engine string keyed by code — no worker free text reaches the
/// UI. `CAPABILITY_NOT_SUPPORTED` is reused (not new): it is the
/// code the unreachable `not-supported` per-target branch already
/// produces, so the check-5 refusal and that path converge on one
/// code, distinguished by reason key + check id in `details`.
/// `malformed-envelope` maps to the fixed structural
/// `envelope_check_0`: a malformed envelope fails required-field /
/// shape validation before any numbered check runs, so no check
/// number can be derived from it.
fn rejection_mapping(reason: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match reason {
        "bad-signature" => (
            "envelope_check_1",
            "ENVELOPE_BAD_SIGNATURE",
            "The job was rejected because its authentication signature did not verify.",
        ),
        "expired" => (
            "envelope_check_2",
            "ENVELOPE_EXPIRED",
            "The job was rejected because it arrived after its expiry time.",
        ),
        "nonce-replay" => (
            "envelope_check_3",
            "ENVELOPE_NONCE_REPLAY",
            "The job was rejected because the worker had already accepted this job.",
        ),
        "wrong-relay-group" => (
            "envelope_check_4",
            "ENVELOPE_WRONG_GROUP",
            "The job was rejected because it was addressed to a different relay group.",
        ),
        "unsupported-capability" => (
            "envelope_check_5",
            "CAPABILITY_NOT_SUPPORTED",
            "The worker does not support this capability on this platform.",
        ),
        "plan-unexpected" => (
            "envelope_check_6",
            "ENVELOPE_PLAN_UNEXPECTED",
            "The job was rejected because it carried a check plan for a capability that takes none.",
        ),
        "plan-required" => (
            "envelope_check_6",
            "ENVELOPE_PLAN_REQUIRED",
            "The job was rejected because it did not carry the check plan this capability requires.",
        ),
        "malformed-envelope" => (
            "envelope_check_0",
            "ENVELOPE_MALFORMED",
            "The job was rejected because its envelope was malformed.",
        ),
        _ => return None,
    })
}

/// Display name for a known Relay platform, for the
/// engine-composed rejection message. Only known platforms get a
/// name (from this fixed table, never from worker text): the
/// check-5 message names the platform ("…does not support this
/// capability on FortiOS."), the other messages do not.
fn platform_display_name(platform: &str) -> Option<&'static str> {
    match platform {
        "ios-xe" => Some("IOS-XE"),
        "eos" => Some("EOS"),
        "fortios" => Some("FortiOS"),
        _ => None,
    }
}

/// A validated worker rejection (issue #16, plan §3.2): the
/// normalized, engine-constructed form. Never the worker's raw
/// `details` object. (The validated platform is used inside
/// `validate_rejection` to compose the safe message; it is not
/// carried on the struct — no consumer reads it, and the stored
/// shapes (§3.6, §5.2) have no platform field.)
struct ValidatedRejection {
    reason: String,
    check_id: String,
    stage: &'static str,
    offending_field: Option<String>,
    failure_code: String,
    message: String,
}

/// True when `s` parses as a UUID version 4 (the dispatchId
/// shape: `crypto::new_uuid()` mints v4).
fn is_uuid_v4(s: &str) -> bool {
    match uuid::Uuid::parse_str(s) {
        Ok(u) => u.get_version_num() == 4,
        Err(_) => false,
    }
}

/// Validate a worker `rejected` result (issue #16, plan §3.2 —
/// the eleven rules, modelled on `validate_advertisement`).
/// Runs only after `run_job` verified the result signature and
/// matched `jobId` + `dispatchId` (the signature is the trust
/// root; this is the schema gate). Returns the normalized
/// rejection, or a fixed failure reason (never worker text).
///
/// Rules 7/8/10 (job correlation, launch key, HMAC) are already
/// enforced by `run_job` before this is called; rule 7 is
/// re-checked here as defense in depth. Rules 9/11 (lifecycle
/// eligibility, duplicate/late) are enforced by `run_job`'s
/// dispatchId matching (§6.3): by the time a rejection reaches
/// evaluation, its dispatch is live and its id is the awaited
/// one.
fn validate_rejection(result: &Value, job: &JobRow) -> Result<ValidatedRejection, String> {
    // Rule 1 — schema/version: kind, protocol, required fields,
    // dispatchId is a UUID v4, seq is a positive integer,
    // startedAt/finishedAt are well-formed ISO-8601.
    if result.get("kind").and_then(|v| v.as_str()) != Some("result") {
        return Err("rejection is not a result message".to_string());
    }
    if result.get("protocol").and_then(|v| v.as_str()) != Some("molecule.relay/1") {
        return Err("rejection protocol is not molecule.relay/1".to_string());
    }
    for field in [
        "jobId",
        "seq",
        "dispatchId",
        "status",
        "reason",
        "startedAt",
        "finishedAt",
    ] {
        if result.get(field).is_none() {
            return Err(format!("rejection is missing required field {field}"));
        }
    }
    if !result
        .get("seq")
        .and_then(|v| v.as_u64())
        .is_some_and(|n| n >= 1)
    {
        return Err("rejection seq is not a positive integer".to_string());
    }
    let dispatch_id = result
        .get("dispatchId")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !is_uuid_v4(dispatch_id) {
        return Err("rejection dispatchId is not a UUID v4".to_string());
    }
    for field in ["startedAt", "finishedAt"] {
        let s = result.get(field).and_then(|v| v.as_str()).unwrap_or("");
        if parse_rfc3339(s).is_none() {
            return Err(format!(
                "rejection {field} is not a well-formed ISO-8601 timestamp"
            ));
        }
    }
    // Rule 2 — message type / status: this validator only runs on
    // the rejected branch.
    if result.get("status").and_then(|v| v.as_str()) != Some("rejected") {
        return Err("rejection status is not \"rejected\"".to_string());
    }
    // Rule 7 — job correlation (defense in depth; run_job already
    // enforced it before returning the result).
    if result.get("jobId").and_then(|v| v.as_str()) != Some(job.id.as_str()) {
        return Err("rejection names a different jobId".to_string());
    }
    // Rule 3 — bounded size: the canonical bytes of `details`.
    let details = result.get("details").cloned().unwrap_or(json!({}));
    if !details.is_object() {
        return Err("rejection details is not an object".to_string());
    }
    let details_bytes = serde_json::to_string(&details).unwrap_or_default().len();
    if details_bytes > MAX_REJECTION_DETAILS_BYTES {
        return Err(format!(
            "rejection details exceed the {MAX_REJECTION_DETAILS_BYTES}-byte cap ({details_bytes} bytes)"
        ));
    }
    // Rule 4 — known code vocabulary.
    let reason = result.get("reason").and_then(|v| v.as_str()).unwrap_or("");
    if !KNOWN_REJECTION_REASONS.contains(&reason) {
        return Err("rejection failed validation: unknown reason".to_string());
    }
    // Rule 5 — check id from the fixed reason table (the worker
    // never sends a check id; the engine derives it).
    let (check_id, failure_code, base_message) = rejection_mapping(reason)
        .ok_or_else(|| "rejection failed validation: unknown reason".to_string())?;
    // Rule 6 — no prohibited content. The worker's `_new_result`
    // shape carries failureKind/failureCode/capabilityResults/
    // evidenceRefs as null/empty on every result, so "absent"
    // means absent-or-null-or-empty here: a non-null code, a
    // non-empty summary, or any capability result on a rejected
    // result is a schema violation.
    for field in [
        "capabilityResults",
        "evidenceRefs",
        "facts",
        "failureKind",
        "failureCode",
        "summary",
        "offendingValue",
        "rawEnvelope",
        "targetList",
    ] {
        if let Some(v) = result.get(field) {
            let prohibited = match v {
                Value::Null => false,
                Value::Array(a) => !a.is_empty(),
                _ => true,
            };
            if prohibited {
                return Err(format!("rejection carries prohibited field {field}"));
            }
        }
    }
    // No key containing password/secret/token/key/sig except `sig`
    // itself — in the result's top-level keys or the details keys.
    // (`dispatchId` carries no banned substring; `sig` is the one
    // allowed key.)
    const BANNED_KEY_SUBSTRINGS: &[&str] = &["password", "secret", "token", "key", "sig"];
    let check_keys = |keys: &[String]| -> Result<(), String> {
        for k in keys {
            let lower = k.to_ascii_lowercase();
            if lower == "sig" {
                continue;
            }
            if BANNED_KEY_SUBSTRINGS.iter().any(|b| lower.contains(b)) {
                return Err(format!("rejection carries prohibited key {k}"));
            }
        }
        Ok(())
    };
    if let Some(obj) = result.as_object() {
        check_keys(&obj.keys().cloned().collect::<Vec<_>>())?;
    }
    if let Some(obj) = details.as_object() {
        check_keys(&obj.keys().cloned().collect::<Vec<_>>())?;
    }
    // Details are the validator's notes only: `missingField`
    // and/or `platform`. Any other key is out of contract.
    // Values are strings; `platform` is bounded to 64 chars and
    // every other value to 256.
    let mut offending_field: Option<String> = None;
    let mut platform: Option<String> = None;
    if let Some(obj) = details.as_object() {
        for (k, v) in obj {
            if k != "missingField" && k != "platform" {
                return Err(format!("rejection details carry unknown key {k}"));
            }
            let s = match v.as_str() {
                Some(s) => s,
                None => {
                    return Err(format!("rejection details value for {k} is not a string"));
                }
            };
            let cap = if k == "platform" { 64 } else { 256 };
            if s.len() > cap {
                return Err(format!(
                    "rejection details value for {k} exceeds {cap} chars"
                ));
            }
        }
        if let Some(mf) = obj.get("missingField").and_then(|v| v.as_str()) {
            if mf.len() > 64
                || !mf
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
            {
                return Err(
                    "rejection offending field name is not a bounded field name".to_string()
                );
            }
            offending_field = Some(mf.to_string());
        }
        if let Some(p) = obj.get("platform").and_then(|v| v.as_str()) {
            if offending_field.is_none() {
                offending_field = Some("platform".to_string());
            }
            // A platform outside the known set is dropped, not a
            // validation failure: the engine dispatches
            // inventory.collect with platform "unknown" and the
            // worker echoes it — the rejection is still valid,
            // just without a display name.
            if platform_display_name(p).is_some() {
                platform = Some(p.to_string());
            }
        }
    }
    // The safe message: the fixed table string. For the check-5
    // message the known platform replaces "on this platform"
    // ("…does not support this capability on FortiOS."); the
    // other messages name no platform.
    let message = if reason == "unsupported-capability" {
        match &platform {
            Some(p) => format!(
                "The worker does not support this capability on {}.",
                platform_display_name(p).unwrap_or(p.as_str())
            ),
            None => base_message.to_string(),
        }
    } else {
        base_message.to_string()
    };
    Ok(ValidatedRejection {
        reason: reason.to_string(),
        check_id: check_id.to_string(),
        stage: "envelope_validation",
        offending_field,
        failure_code: failure_code.to_string(),
        message,
    })
}
pub const MAX_TARGETS_PER_JOB: usize = 20;
pub const MAX_EVIDENCE_BYTES_PER_JOB: u64 = 5 * 1024 * 1024;
pub const CONNECT_TIMEOUT_SECS: u64 = 15;
pub const PER_COMMAND_READ_SECS: u64 = 60;
pub const JOB_WALL_CLOCK_SECS: u64 = 600;
pub const ACK_TIMEOUT_SECS: u64 = 20;
pub const WORKER_STARTUP_SECS: u64 = 5;
pub const WORKER_HEARTBEAT_SECS: u64 = 30;
pub const MAX_CONCURRENT_JOBS_PER_GROUP: i64 = 5;
pub const AUTH_FAILURE_SUSPEND_THRESHOLD: i64 = 3;
pub const MAX_STDIO_LINE_BYTES: usize = 1024 * 1024;
/// `relay.evidence.get` returns inline content only up to this size;
/// above it the caller must use `relay.evidence.getChunk`
/// (OPEN-15-R5-4: the 1 MiB stdio line limit).
pub const EVIDENCE_INLINE_MAX_BYTES: usize = 512 * 1024;
pub const EVIDENCE_CHUNK_MAX_BYTES: usize = 512 * 1024;
/// Orphan evidence files older than this with no row are swept on
/// startup (Evidence Design §4 / OPEN-15-R5-2).
pub const ORPHAN_SWEEP_AGE_SECS: u64 = 24 * 3600;
/// A worker healthy for this long earns its one-restart budget back.
pub const RESTART_BUDGET_RESET_SECS: u64 = 60;

/// Service actor for supervisor/emitted-as-Core relay events (no
/// human session exists for a worker lifecycle transition).
pub const RELAY_ACTOR_ID: &str = "system:relay";

/// Signal name delivered to a waiting workflow instance when a job
/// it correlates with reaches a terminal outcome.
pub const JOB_RESULT_SIGNAL: &str = "relay-job-result";

// ---------------------------------------------------------------------------
// Event names (molecule.relay.* + itsm.cmdb device events, v18).
// The emission_status of each is recorded in the generator's
// WIRED_V18 set; these consts are the emit sites the generator
// detects (a const referenced outside its definition counts as
// emitted — see scripts/generate-event-catalogue.py).
// ---------------------------------------------------------------------------

pub const RELAY_JOB_CREATED: &str = "molecule.relay.job.created";
pub const RELAY_JOB_VALIDATED: &str = "molecule.relay.job.validated";
pub const RELAY_JOB_DISPATCHED: &str = "molecule.relay.job.dispatched";
pub const RELAY_JOB_ACKNOWLEDGED: &str = "molecule.relay.job.acknowledged";
pub const RELAY_JOB_STARTED: &str = "molecule.relay.job.started";
pub const RELAY_JOB_COMPLETED: &str = "molecule.relay.job.completed";
pub const RELAY_JOB_FAILED: &str = "molecule.relay.job.failed";
pub const RELAY_JOB_EXPIRED: &str = "molecule.relay.job.expired";
pub const RELAY_JOB_TIMED_OUT: &str = "molecule.relay.job.timed_out";
pub const RELAY_JOB_CANCELLED: &str = "molecule.relay.job.cancelled";
pub const RELAY_JOB_CANCEL_REQUESTED: &str = "molecule.relay.job.cancel_requested";
pub const RELAY_JOB_EVALUATED: &str = "molecule.relay.job.evaluated";
pub const RELAY_JOB_CLOSED: &str = "molecule.relay.job.closed";
pub const RELAY_JOB_LEASE_ISSUED: &str = "molecule.relay.job.credential_lease_issued";
pub const RELAY_JOB_LEASE_REVOKED: &str = "molecule.relay.job.credential_lease_revoked";
pub const RELAY_EVIDENCE_STORED: &str = "molecule.relay.evidence_stored";
pub const RELAY_NODE_ENROLLED: &str = "molecule.relay.node.enrolled";
pub const RELAY_NODE_REVOKED: &str = "molecule.relay.node.revoked";
pub const RELAY_GROUP_CREATED: &str = "molecule.relay.group_created";
pub const RELAY_GROUP_UPDATED: &str = "molecule.relay.group_updated";
pub const RELAY_GROUP_MEMBER_ADDED: &str = "molecule.relay.group_member_added";
pub const RELAY_GROUP_MEMBER_REMOVED: &str = "molecule.relay.group_member_removed";
pub const RELAY_WORKER_STARTED: &str = "molecule.relay.worker_started";
pub const RELAY_WORKER_STOPPED: &str = "molecule.relay.worker_stopped";
pub const RELAY_WORKER_CRASHED: &str = "molecule.relay.worker_crashed";
pub const RELAY_WORKER_RESTARTED: &str = "molecule.relay.worker_restarted";
pub const RELAY_WORKER_UNRESPONSIVE: &str = "molecule.relay.worker_unresponsive";
pub const RELAY_RUNTIME_UNAVAILABLE: &str = "molecule.relay.runtime_unavailable";
pub const RELAY_RUNTIME_RECOVERED: &str = "molecule.relay.runtime_recovered";
pub const RELAY_CAPABILITY_CHANGED: &str = "molecule.relay.capability_changed";
pub const RELAY_SUSPENDED: &str = "molecule.relay.suspended";
pub const RELAY_ENDPOINT_CHANGED: &str = "molecule.relay.endpoint_changed";
pub const RELAY_CREDENTIAL_REF_CHANGED: &str = "molecule.relay.credential_ref_changed";
pub const RELAY_CREDENTIAL_ROTATED: &str = "molecule.relay.credential_rotated";
pub const RELAY_HOST_KEY_TRUSTED: &str = "molecule.relay.host_key_trusted";
pub const RELAY_HOST_KEY_ROTATED: &str = "molecule.relay.host_key_rotated";
pub const RELAY_HOST_KEY_MISMATCH: &str = "molecule.relay.host_key_mismatch";
pub const CMDB_ENDPOINT_CREATED: &str = "itsm.cmdb.endpoint_created";
pub const CMDB_ENDPOINT_UPDATED: &str = "itsm.cmdb.endpoint_updated";
pub const CMDB_ENDPOINT_RETIRED: &str = "itsm.cmdb.endpoint_retired";
pub const CMDB_PLATFORM_FACTS_UPDATED: &str = "itsm.cmdb.device_platform_facts_updated";
pub const CMDB_CREDENTIAL_CREATED: &str = "itsm.cmdb.device_credential_created";
pub const CMDB_CREDENTIAL_REVOKED: &str = "itsm.cmdb.device_credential_revoked";
pub const CMDB_CREDENTIAL_SUSPENDED: &str = "itsm.cmdb.device_credential_suspended";

/// Terminal job statuses: a job in one of these never moves again.
pub const TERMINAL_JOB_STATUSES: &[&str] = &[
    "completed",
    "failed",
    "rejected",
    "expired",
    "timed_out",
    "cancelled",
    "closed",
];

fn is_terminal_status(status: &str) -> bool {
    TERMINAL_JOB_STATUSES.contains(&status)
}

// ---------------------------------------------------------------------------
// Failure mapping (Relay Design §9) — the TABLE lives in Core.
// ---------------------------------------------------------------------------

/// Map a worker-reported driver error code to one of the six
/// failure kinds. The worker's `failureKind` field is IGNORED —
/// Core re-maps from the code. An unknown code maps to
/// `protocol-response`: never connectivity, never success.
///
/// VERIFIED mapping (Step 16 D10 correction, 2026-12-02): the
/// Python worker verified these codes against the real Netmiko
/// 4.8.0 sdist source (`exceptions.py` + `base_connection.py`).
/// The table accepts EXACTLY these codes; anything else is
/// unknown and maps to `protocol-response`. The Relay Design §9
/// class names were NOT VERIFIED and three were wrong:
/// - There is NO `NetmikoReadTimeoutException` — the read
///   timeout is `ReadTimeout` (a subclass of `ReadException`).
/// - There is NO exception class for enable/privilege-escalation
///   failure — `enable()` raises plain `ValueError("Failed to
///   enter enable mode...")`.
/// - There is NO Netmiko-specific SSH exception — the signal is
///   paramiko's `SSHException`.
///
/// Core maps only the codes below; a code outside this table is
/// still mapped (to `protocol-response`) rather than refused, so
/// a worker/driver upgrade can never produce an unmapped failure.
pub fn failure_kind_for_code(code: &str, phase: Option<&str>) -> &'static str {
    match code {
        // Driver timeout — PHASE-AWARE: a timeout in the connect
        // phase is a transport failure (`connectivity`); a timeout
        // mid-command is a driver/protocol failure
        // (`protocol-response`). The worker sends the phase; when
        // it does not, the safe default is `protocol-response`
        // (unknown/missing information never maps to
        // connectivity).
        "NETMIKO_TIMEOUT" => {
            let connect_phase = phase
                .map(|p| {
                    let p = p.to_ascii_lowercase();
                    p == "connect" || p == "connection" || p == "connecting"
                })
                .unwrap_or(false);
            if connect_phase {
                "connectivity"
            } else {
                "protocol-response"
            }
        }
        // NetmikoAuthenticationException: wrong credential,
        // expired credential, account locked, AAA-side rejection.
        "NETMIKO_AUTH_FAILED" => "authentication",
        // Paramiko SSHException / ConnectionException: SSH
        // negotiation failure, banner timeout, transport-level.
        "NETMIKO_SSH_FAILED" => "connectivity",
        // tcp-cli/eapi socket/HTTP failure (never SSH).
        "TRANSPORT_FAILED" => "connectivity",
        // Host-key mismatch is recorded as `connectivity` with
        // the distinct code HOST_KEY_MISMATCH so it is not
        // confused with a network outage (and it emits
        // host_key_mismatch).
        "HOST_KEY_MISMATCH" => "connectivity",
        // ConfigInvalidException, or inline `% Invalid input`
        // etc. in send_command output: the device rejects a
        // command (invalid input, unknown command, not permitted
        // in this mode).
        "COMMAND_REJECTED" => "command-acceptance",
        // enable() ValueError (message-detected), or a post-apply
        // read-back that differs from the applied state.
        "STATE_MISMATCH" => "resulting-state",
        // Unmapped / worker-side bug.
        "WORKER_ERROR" => "protocol-response",
        // Unknown code: protocol-response, never connectivity,
        // never success.
        _ => "protocol-response",
    }
}

// ---------------------------------------------------------------------------
// HMAC-SHA256 (per-launch key). No hmac crate is approved, so the
// construction is implemented directly over sha2 (RFC 2104):
// H(K XOR opad, H(K XOR ipad, text)).
// ---------------------------------------------------------------------------

fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        let mut h = Sha256::new();
        h.update(key);
        let digest = h.finalize();
        k[..32].copy_from_slice(&digest);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let digest = outer.finalize();
    data_encoding::HEXLOWER.encode(&digest)
}

/// Canonical JSON for signing: serde_json `Value::Object` is a
/// BTreeMap, so compact serialization is key-sorted with no
/// whitespace — the same canonicalization the audit hash chain
/// uses. The `sig` field itself is never part of the signed bytes.
fn canonical_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn sign_value(key: &[u8], value: &Value) -> String {
    hmac_sha256_hex(key, canonical_json(value).as_bytes())
}

fn verify_signature(key: &[u8], value: &Value, sig: &str) -> bool {
    // Constant-shape comparison on the hex strings (length + bytes);
    // the key is 256-bit and the signature is a hash, so timing is
    // not a practical oracle here, but compare in full anyway.
    let expected = sign_value(key, value);
    expected.len() == sig.len()
        && expected
            .as_bytes()
            .iter()
            .zip(sig.as_bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn p_opt_str<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(|v| v.as_str())
}

fn relay_actor_json() -> Value {
    json!({"type": "service", "id": RELAY_ACTOR_ID, "roles": ["relay"]})
}

/// Append one audit row inside the caller's transaction,
/// maintaining the hash chain (mirrors `Engine::audit`; used where
/// only a `&Connection` is available).
fn audit_row(
    conn: &Connection,
    actor: &str,
    action: &str,
    resource: &str,
    result: &str,
    reason: &str,
) -> Result<(), ApiError> {
    // BLOCKER-2 (Automation Studio Phase 1): same fail-closed
    // boundary as `Engine::audit` — this helper is a second audit
    // write path and must not bypass the validation.
    crate::secret_scan::validate_audit_content(actor, action, resource, result, reason)?;
    let prev_hash: String = conn
        .query_row(
            "SELECT hash FROM audit ORDER BY rowid DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .unwrap_or_else(|| "GENESIS".to_string());
    let timestamp = now_str();
    let canonical =
        format!("{actor}|{action}|{resource}|{timestamp}|{result}|{reason}|{prev_hash}");
    let hash = crypto::sha256_hex(&canonical);
    conn.execute(
        "INSERT INTO audit(id, actor, action, resource, timestamp, result, reason, prev_hash, hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![crypto::new_uuid(), actor, action, resource, timestamp, result, reason, prev_hash, hash],
    )
    .map_err(ApiError::from)?;
    Ok(())
}

/// Emit one relay event as a human caller, inside the caller's
/// transaction. `entity_type` / `entity_id` / `aggregate_id`
/// follow the outbox convention (aggregate = the job, group,
/// node, endpoint, or CI the event is about).
fn emit_relay_event(
    conn: &Connection,
    event_type: &str,
    entity_type: &str,
    entity_id: &str,
    aggregate_id: &str,
    actor: &SessionCtx,
    payload: Value,
) -> Result<String, ApiError> {
    enqueue_event_for(
        conn,
        "",
        entity_type,
        event_type,
        entity_id,
        aggregate_id,
        actor,
        None,
        None,
        payload,
    )
}

/// Emit one relay event as the Core relay service identity (worker
/// lifecycle transitions have no human session).
fn emit_relay_event_as_core(
    conn: &Connection,
    event_type: &str,
    entity_type: &str,
    entity_id: &str,
    aggregate_id: &str,
    payload: Value,
) -> Result<String, ApiError> {
    enqueue_event_for_actor(
        conn,
        "",
        entity_type,
        event_type,
        entity_id,
        aggregate_id,
        relay_actor_json(),
        None,
        None,
        payload,
    )
}

fn ci_exists(conn: &Connection, ci_id: &str) -> Result<bool, ApiError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM itsm_cmdb_cis WHERE id = ?1 AND deleted_at IS NULL",
            params![ci_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(n > 0)
}

fn ci_lifecycle(conn: &Connection, ci_id: &str) -> Result<Option<String>, ApiError> {
    conn.query_row(
        "SELECT lifecycle_state FROM itsm_cmdb_cis WHERE id = ?1 AND deleted_at IS NULL",
        params![ci_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(ApiError::from)
}

/// The Relay Group a CI belongs to (one group per device, enforced
/// by UNIQUE(ci_id) on relay_group_members).
fn group_for_ci(conn: &Connection, ci_id: &str) -> Result<Option<(String, String, i64)>, ApiError> {
    conn.query_row(
        "SELECT g.id, g.rollout_stage, g.lab_only FROM relay_groups g JOIN relay_group_members m ON m.group_id = g.id WHERE m.ci_id = ?1",
        params![ci_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(ApiError::from)
}

fn group_state(
    conn: &Connection,
    group_id: &str,
) -> Result<Option<(String, String, i64)>, ApiError> {
    conn.query_row(
        "SELECT state, rollout_stage, lab_only FROM relay_groups WHERE id = ?1",
        params![group_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(ApiError::from)
}

fn parse_rfc3339(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&chrono::Utc))
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", crypto::new_uuid())
}

// ---------------------------------------------------------------------------
// Supervisor (D4): the engine owns the worker child process.
// ---------------------------------------------------------------------------

/// Supervisor status. `Down` is honest and sticky for dispatch:
/// a later `relay.job.submit` refuses rather than silently
/// re-spawning (the one auto-restart was already spent). An
/// explicit operator `relay.worker.start` (#98) clears the latch
/// (audited); dispatch never does.
/// `runtime_missing` distinguishes "the runtime is not installed"
/// (NotConfigured) from "the worker died" (relay-unavailable).
#[derive(Clone, Debug)]
pub enum SupervisorStatus {
    NotStarted,
    Ready,
    Down {
        reason: String,
        runtime_missing: bool,
    },
}

struct RuntimeResolution {
    python: PathBuf,
    worker_script: PathBuf,
}

enum RuntimeProblem {
    NotInstalled(String),
    Degraded { message: String, package: String },
}

/// One read from the worker's stdout: a complete line, a deadline
/// expiry, or EOF (the worker died).
enum LineRead {
    Line(String),
    Timeout,
    Eof,
}

/// Non-blocking line reader over the worker's stdout (raw fd +
/// libc::poll; the fd is set O_NONBLOCK at spawn). The engine's
/// own stdio loop stays single-threaded — no reader thread, no
/// async runtime.
struct LineReader {
    file: ChildStdout,
    buf: Vec<u8>,
}

impl LineReader {
    fn read_line(&mut self, deadline: Instant) -> Result<LineRead, ApiError> {
        loop {
            if let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
                let raw: Vec<u8> = self.buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&raw)
                    .trim_end_matches(['\r', '\n'])
                    .to_string();
                if line.len() > MAX_STDIO_LINE_BYTES {
                    return Err(ApiError::validation(
                        "relay worker sent a protocol line over the 1 MiB limit (contract violation)",
                    ));
                }
                return Ok(LineRead::Line(line));
            }
            if self.buf.len() > MAX_STDIO_LINE_BYTES {
                return Err(ApiError::validation(
                    "relay worker sent a protocol line over the 1 MiB limit (contract violation)",
                ));
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(LineRead::Timeout);
            }
            let remaining = deadline - now;
            let timeout_ms = remaining.as_millis().min(200) as i32;
            let fd = self.file.as_raw_fd();
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let r = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if r < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(ApiError::from(e));
            }
            if r == 0 {
                continue;
            }
            if pfd.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                let mut chunk = [0u8; 8192];
                let n =
                    unsafe { libc::read(fd, chunk.as_mut_ptr() as *mut libc::c_void, chunk.len()) };
                if n == 0 {
                    return Ok(LineRead::Eof);
                }
                if n < 0 {
                    let e = std::io::Error::last_os_error();
                    if e.kind() == std::io::ErrorKind::WouldBlock {
                        continue;
                    }
                    return Err(ApiError::from(e));
                }
                self.buf.extend_from_slice(&chunk[..n as usize]);
            } else if pfd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                return Ok(LineRead::Eof);
            }
        }
    }

    /// Drain whatever complete lines are already available (poll
    /// timeout 0). Used by health checks so a heartbeat the worker
    /// already sent is observed without blocking.
    fn drain_available(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        loop {
            if let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
                let raw: Vec<u8> = self.buf.drain(..=pos).collect();
                out.push(
                    String::from_utf8_lossy(&raw)
                        .trim_end_matches(['\r', '\n'])
                        .to_string(),
                );
                continue;
            }
            let fd = self.file.as_raw_fd();
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let r = unsafe { libc::poll(&mut pfd, 1, 0) };
            if r <= 0 || pfd.revents & libc::POLLIN == 0 {
                return out;
            }
            let mut chunk = [0u8; 8192];
            let n = unsafe { libc::read(fd, chunk.as_mut_ptr() as *mut libc::c_void, chunk.len()) };
            if n <= 0 {
                return out;
            }
            self.buf.extend_from_slice(&chunk[..n as usize]);
        }
    }
}

struct RelayChild {
    child: Child,
    stdin: ChildStdin,
    reader: LineReader,
    key: Zeroizing<[u8; 32]>,
    last_heartbeat: Instant,
    pid: u32,
    /// Monotonic counter for cancel lines from this child.
    seq: u64,
    /// The worker's validated capability advertisement for THIS
    /// launch (issue #17, plan §5.2). None until the first heartbeat
    /// carrying a payload arrives; dies with the child, so a
    /// downgraded/restarted worker never inherits the previous
    /// build's capabilities.
    advertised_capabilities: Option<AdvertisedCapabilities>,
    /// The last malformed-advertisement error, if any (the last good
    /// advertisement is kept, never cleared silently).
    advertised_error: Option<String>,
    /// Per-launch nonce (issue #21): fresh per spawn, stored as the
    /// local `relays` row's `identity_ref` — a restart is observable
    /// as a NEW launch, never an inherited row.
    launch_id: String,
}

impl RelayChild {
    /// Process one heartbeat line's advertisement payload: validate
    /// and store it, or record the error keeping the last good set.
    /// A heartbeat with NO `capabilities` key (an older worker build)
    /// leaves the stored set untouched — None then means "never
    /// advertised", and submit fails closed rather than assuming
    /// support.
    fn note_heartbeat_payload(&mut self, v: &Value) {
        if v.get("capabilities").is_none() {
            return;
        }
        match validate_advertisement(v) {
            Ok(ad) => {
                self.advertised_capabilities = Some(ad);
                self.advertised_error = None;
            }
            Err(e) => {
                self.advertised_error = Some(e);
            }
        }
    }
}

/// The supervisor state, held in `Engine.relay` behind a Mutex.
/// The engine's stdio loop is single-threaded, so the lock is
/// never contended — it exists because handlers take `&Engine`.
pub struct RelaySupervisor {
    status: SupervisorStatus,
    child: Option<RelayChild>,
    restarts_used: u32,
    healthy_since: Option<Instant>,
    cached_resolution: Option<Result<RuntimeResolution, RuntimeProblem>>,
    unavailable_emitted: bool,
    /// Stale/duplicate/late results ignored by `run_job`'s
    /// dispatchId matching (issue #16, plan §6.3) — in-memory,
    /// surfaced in `relay.health` as `staleResultsIgnored`.
    stale_results_ignored: u64,
}

impl Default for RelaySupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl RelaySupervisor {
    pub fn new() -> Self {
        Self {
            status: SupervisorStatus::NotStarted,
            child: None,
            restarts_used: 0,
            healthy_since: None,
            cached_resolution: None,
            unavailable_emitted: false,
            stale_results_ignored: 0,
        }
    }

    fn note_heartbeat(&mut self, at: Instant) {
        if let Some(c) = self.child.as_mut() {
            c.last_heartbeat = at;
        }
        if self.healthy_since.is_none() {
            self.healthy_since = Some(at);
        }
    }

    /// Observe one worker stdout line for heartbeat purposes.
    /// Returns true when the line was a heartbeat. A heartbeat
    /// carrying a capability advertisement has its payload validated
    /// and stored (launch-scoped) here.
    fn observe_line(&mut self, line: &str) -> bool {
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return false,
        };
        if v.get("kind").and_then(|k| k.as_str()) == Some("heartbeat") {
            self.note_heartbeat(Instant::now());
            if let Some(c) = self.child.as_mut() {
                c.note_heartbeat_payload(&v);
            }
            return true;
        }
        false
    }

    fn drain_heartbeats(&mut self) {
        let lines = match self.child.as_mut() {
            Some(c) => c.reader.drain_available(),
            None => return,
        };
        for line in lines {
            self.observe_line(&line);
        }
    }

    fn child_alive(&mut self) -> bool {
        match self.child.as_mut() {
            Some(c) => match c.child.try_wait() {
                Ok(None) => true,
                Ok(Some(_)) => false,
                Err(_) => false,
            },
            None => false,
        }
    }

    /// Kill the child (if any) and drop it; the per-launch key is
    /// zeroized with the child struct. Emits `worker_stopped`
    /// when a live worker was intentionally stopped.
    fn stop_child(&mut self, engine: &Engine, emit_stopped: bool) {
        if let Some(mut c) = self.child.take() {
            let was_alive = matches!(c.child.try_wait(), Ok(None));
            let _ = c.child.kill();
            let _ = c.child.wait();
            if emit_stopped && was_alive {
                let _ = emit_relay_event_as_core(
                    &engine.conn,
                    RELAY_WORKER_STOPPED,
                    "relay_node",
                    "local",
                    "local",
                    json!({"relayNodeId": "local", "status": "stopped"}),
                );
                let _ = engine.audit(
                    RELAY_ACTOR_ID,
                    "relay.worker.stopped",
                    "local",
                    "success",
                    "relay worker stopped by the supervisor",
                );
            }
            // Issue #21: the local row describes a LIVE worker only
            // — it must not outlive the launch it describes.
            local_node_delete(engine);
        }
        self.healthy_since = None;
    }

    /// Resolve the interpreter + worker script (cached for the
    /// process lifetime; the environment does not change under a
    /// running engine). Order per the brief: MOLECULE_RELAY_PYTHON,
    /// else `<data-dir>/relay-venv/bin/python`, else `python3` on
    /// PATH with a `molecule_relay` import check.
    fn resolve_runtime(&mut self, engine: &Engine) -> Result<&RuntimeResolution, &RuntimeProblem> {
        if self.cached_resolution.is_none() {
            self.cached_resolution = Some(resolve_runtime_uncached(engine));
        }
        match self.cached_resolution.as_ref().unwrap() {
            Ok(r) => Ok(r),
            Err(p) => Err(p),
        }
    }

    /// The current per-launch HMAC key (cloned; the original stays
    /// zeroized with the child). None when no worker is running.
    pub fn signing_key(&self) -> Option<Zeroizing<[u8; 32]>> {
        self.child.as_ref().map(|c| c.key.clone())
    }

    /// The running worker's validated capability advertisement for
    /// this launch (None when the worker never advertised — e.g. an
    /// older build — or no worker is running).
    pub fn advertised_capabilities(&self) -> Option<&AdvertisedCapabilities> {
        self.child
            .as_ref()
            .and_then(|c| c.advertised_capabilities.as_ref())
    }

    /// Non-spawning health view: resolution + supervisor status,
    /// draining any heartbeat lines already in the pipe. Never
    /// starts or restarts the worker.
    pub fn health_view(&mut self, engine: &Engine) -> Value {
        self.drain_heartbeats();
        // resolve_runtime returns references into the cached
        // resolution, so materialize owned strings here — the
        // borrow must end before `self.status` / `self.child`
        // are read below.
        let (runtime, runtime_detail, missing_package): (String, String, Value) =
            match self.resolve_runtime(engine) {
                Ok(_) => (
                    "bundled".to_string(),
                    "Python interpreter and relay worker script resolve; the runtime ships in the image (Docker-first, Packaging §5).".to_string(),
                    Value::Null,
                ),
                Err(RuntimeProblem::NotInstalled(m)) => {
                    ("relay-runtime-not-installed".to_string(), m.clone(), Value::Null)
                }
                Err(RuntimeProblem::Degraded { message, package }) => {
                    ("degraded".to_string(), message.clone(), json!(package))
                }
            };
        // child_alive / restarts are computed BEFORE the immutable
        // borrows below: child_alive takes &mut self, and the
        // state/detail strings borrow self.status.
        let child_alive = self.child_alive();
        let restarts = self.restarts_used;
        let (state, detail) = match &self.status {
            SupervisorStatus::Ready => {
                let stale = self
                    .child
                    .as_ref()
                    .map(|c| c.last_heartbeat.elapsed().as_secs() > WORKER_HEARTBEAT_SECS)
                    .unwrap_or(false);
                if stale {
                    (
                        "degraded",
                        "worker is running but its heartbeat is stale (over 30 s); no new jobs are dispatched until a heartbeat returns or the worker is restarted",
                    )
                } else {
                    ("ready", "relay worker is running with a fresh heartbeat")
                }
            }
            SupervisorStatus::NotStarted => ("not-started", "relay worker has not started yet"),
            SupervisorStatus::Down { reason, .. } => ("down", reason.as_str()),
        };
        let (running, pid, last_heartbeat, worker_version, advertised, advertised_error) =
            match &self.child {
                Some(c) => (
                    child_alive,
                    json!(c.pid),
                    Some(c.last_heartbeat),
                    c.advertised_capabilities
                        .as_ref()
                        .and_then(|a| a.worker_version.clone()),
                    c.advertised_capabilities
                        .as_ref()
                        .map(|a| a.to_json())
                        .unwrap_or(Value::Null),
                    c.advertised_error.clone(),
                ),
                None => (false, Value::Null, None, None, Value::Null, None),
            };
        json!({
            "state": state,
            "runtime": runtime,
            "runtimeDetail": runtime_detail,
            "missingPackage": missing_package,
            "detail": detail,
            "worker": {
                "running": running,
                "pid": pid,
                "restarts": restarts,
                "lastHeartbeatAt": last_heartbeat.map(|t| {
                    let since = t.elapsed().as_secs();
                    format!("{since}s ago")
                }),
                // The running worker's validated capability
                // advertisement for this launch (issue #17, plan
                // §5.2): platform -> capability list, null when the
                // worker never advertised. `advertisementError` is
                // the last malformed-payload reason, if any.
                "workerVersion": worker_version.map(Value::String).unwrap_or(Value::Null),
                "capabilities": advertised,
                "advertisementError": advertised_error.map(Value::String).unwrap_or(Value::Null),
            },
            // Stale/duplicate/late results ignored by `run_job`'s
            // dispatchId matching (issue #16, plan §6.3).
            "staleResultsIgnored": self.stale_results_ignored,
            "schemaVersion": engine.schema_version,
        })
    }
}

fn resolve_runtime_uncached(engine: &Engine) -> Result<RuntimeResolution, RuntimeProblem> {
    let worker_script = resolve_worker_script(engine);
    let worker_script = match worker_script {
        Some(p) => p,
        None => {
            return Err(RuntimeProblem::NotInstalled(
                "relay-runtime-not-installed: relay worker script not found — set MOLECULE_RELAY_WORKER, or place relay/worker.py under the data dir".to_string(),
            ));
        }
    };
    if let Ok(p) = std::env::var("MOLECULE_RELAY_PYTHON") {
        if !p.is_empty() {
            let path = PathBuf::from(&p);
            if path.exists() {
                return Ok(RuntimeResolution {
                    python: path,
                    worker_script,
                });
            }
            return Err(RuntimeProblem::NotInstalled(format!(
                "relay-runtime-not-installed: MOLECULE_RELAY_PYTHON points at '{p}', which does not exist"
            )));
        }
    }
    let venv_python = engine
        .data_dir
        .join("relay-venv")
        .join("bin")
        .join("python");
    if venv_python.exists() {
        return Ok(RuntimeResolution {
            python: venv_python,
            worker_script,
        });
    }
    // python3 on PATH, with a molecule_relay import check (the
    // check names the missing package instead of failing silently).
    let python = PathBuf::from("python3");
    let out = Command::new(&python)
        .arg("-c")
        .arg("import molecule_relay")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => Ok(RuntimeResolution {
            python,
            worker_script,
        }),
        Ok(_) => Err(RuntimeProblem::Degraded {
            message:
                "degraded: python3 is present but the molecule_relay package failed to import"
                    .to_string(),
            package: "molecule_relay".to_string(),
        }),
        Err(_) => Err(RuntimeProblem::NotInstalled(
            "relay-runtime-not-installed: no Python interpreter found (MOLECULE_RELAY_PYTHON unset, no <data-dir>/relay-venv/bin/python, no python3 on PATH)".to_string(),
        )),
    }
}

fn resolve_worker_script(engine: &Engine) -> Option<PathBuf> {
    if let Ok(p) = std::env::var("MOLECULE_RELAY_WORKER") {
        if !p.is_empty() {
            let path = PathBuf::from(&p);
            if path.exists() {
                return Some(path);
            }
            return None;
        }
    }
    // MOLECULE_RELAY_DIR names the directory holding the worker
    // package (Dockerfile.web sets it to /app/relay). The worker
    // script is <dir>/molecule_relay/worker.py; a flat
    // <dir>/worker.py is accepted first for single-file
    // deployments, mirroring the data-dir/exe-dir fallbacks. A
    // set directory holding neither is a misconfiguration: fail
    // fast instead of silently falling back to another worker.
    if let Ok(d) = std::env::var("MOLECULE_RELAY_DIR") {
        if !d.is_empty() {
            let dir = PathBuf::from(&d);
            for candidate in [
                dir.join("worker.py"),
                dir.join("molecule_relay").join("worker.py"),
            ] {
                if candidate.exists() {
                    return Some(candidate);
                }
            }
            return None;
        }
    }
    let under_data = engine.data_dir.join("relay").join("worker.py");
    if under_data.exists() {
        return Some(under_data);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("relay").join("worker.py");
            if beside.exists() {
                return Some(beside);
            }
        }
    }
    None
}

enum SpawnError {
    /// The process could not be started (missing runtime, spawn
    /// failure). Carries the API error to return.
    Start(ApiError),
    /// The process started but died (or never sent its first
    /// heartbeat) inside the 5 s startup budget.
    DiedEarly,
}

/// One spawn attempt (no restart logic): start the worker, hand it
/// the per-launch key over fd 3, and wait for its first heartbeat
/// inside the 5 s startup budget.
fn try_spawn(engine: &Engine, sup: &mut RelaySupervisor) -> Result<RelayChild, SpawnError> {
    let runtime = match sup.resolve_runtime(engine) {
        Ok(r) => RuntimeResolution {
            python: r.python.clone(),
            worker_script: r.worker_script.clone(),
        },
        Err(p) => {
            return Err(SpawnError::Start(match p {
                RuntimeProblem::NotInstalled(m) => {
                    ApiError::new(crate::error::ErrorCode::NotConfigured, m.clone())
                }
                RuntimeProblem::Degraded { message, .. } => ApiError::unsupported(message.clone()),
            }));
        }
    };
    let key_bytes: [u8; 32] = rand::rng().random();
    let key = Zeroizing::new(key_bytes);
    let mut fds = [0i32; 2];
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    if rc != 0 {
        return Err(SpawnError::Start(ApiError::from(
            std::io::Error::last_os_error(),
        )));
    }
    let (read_fd, write_fd) = (fds[0], fds[1]);
    let mut cmd = Command::new(&runtime.python);
    cmd.arg(&runtime.worker_script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(read_fd, 3) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if read_fd != 3 {
                libc::close(read_fd);
            }
            libc::close(write_fd);
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            unsafe {
                libc::close(read_fd);
                libc::close(write_fd);
            }
            return Err(SpawnError::Start(ApiError::from(e)));
        }
    };
    // Parent side of the key pipe: write the 32-byte key, then
    // close (the worker reads exactly 32 bytes from fd 3).
    unsafe {
        libc::close(read_fd);
    }
    {
        use std::os::unix::io::FromRawFd;
        let mut w = unsafe { std::fs::File::from_raw_fd(write_fd) };
        use std::io::Write;
        if w.write_all(key.as_slice()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SpawnError::DiedEarly);
        }
    }
    let pid = child.id();
    let stdin = match child.stdin.take() {
        Some(s) => s,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SpawnError::DiedEarly);
        }
    };
    let stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(SpawnError::DiedEarly);
        }
    };
    // Non-blocking stdout so poll-based reads never stall the
    // engine's stdio loop.
    {
        let fd = stdout.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags != -1 {
            unsafe {
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
    }
    let reader = LineReader {
        file: stdout,
        buf: Vec::new(),
    };
    // 5 s startup budget: the first heartbeat must arrive.
    let deadline = Instant::now() + Duration::from_secs(WORKER_STARTUP_SECS);
    let mut rel = RelayChild {
        child,
        stdin,
        reader,
        key,
        last_heartbeat: Instant::now(),
        pid,
        seq: 0,
        advertised_capabilities: None,
        advertised_error: None,
        // Fresh per spawn (issue #21): the local `relays` row's
        // identity_ref, so a restart is a new launch, never an
        // inherited row.
        launch_id: crypto::new_uuid(),
    };
    loop {
        match rel.reader.read_line(deadline) {
            Ok(LineRead::Line(line)) => {
                let v: Value = serde_json::from_str(&line).unwrap_or(json!({}));
                if v.get("kind").and_then(|k| k.as_str()) == Some("heartbeat") {
                    rel.last_heartbeat = Instant::now();
                    // Capture the FIRST heartbeat's advertisement
                    // payload — it would otherwise be lost (the
                    // supervisor only drains later heartbeats).
                    rel.note_heartbeat_payload(&v);
                    return Ok(rel);
                }
                // Any other first line is ignored; the heartbeat is
                // still awaited inside the budget.
                if Instant::now() >= deadline {
                    break;
                }
            }
            Ok(LineRead::Timeout) | Ok(LineRead::Eof) => break,
            Err(_) => break,
        }
    }
    let _ = rel.child.kill();
    let _ = rel.child.wait();
    Err(SpawnError::DiedEarly)
}

impl RelaySupervisor {
    /// Ensure a live worker with a fresh heartbeat exists, applying
    /// the watchdog + one-auto-restart discipline. Returns Ok when
    /// the worker is ready to take a job; Err refuses the dispatch
    /// (relay-runtime-not-installed when the runtime is missing,
    /// relay-unavailable when the worker is down after its one
    /// restart was spent).
    /// Operator start (#98): explicit, permission-checked
    /// `relay.worker.start` clears a Down latch (audited with the
    /// previous reason) and retries with a fresh one-auto-restart
    /// budget. Dispatch (`ensure_ready`) stays fail-closed.
    /// Runtime-missing is NOT cleared: it returns NotConfigured,
    /// never a spawn loop.
    pub fn operator_start(&mut self, engine: &Engine, actor: &str) -> Result<(), ApiError> {
        if let SupervisorStatus::Down { reason, runtime_missing } = &self.status {
            if *runtime_missing {
                return Err(ApiError::new(
                    crate::error::ErrorCode::NotConfigured,
                    reason.clone(),
                ));
            }
            let previous = reason.clone();
            self.status = SupervisorStatus::NotStarted;
            self.restarts_used = 0;
            self.healthy_since = None;
            let _ = engine.audit(
                actor,
                "relay.worker.operator_reset",
                "local",
                "success",
                &format!("operator cleared relay Down latch; previous reason: {previous}"),
            );
        }
        self.ensure_ready(engine)
    }

    pub fn ensure_ready(&mut self, engine: &Engine) -> Result<(), ApiError> {
        // At most two spawn attempts per call: the first start (or
        // the live worker) plus ONE auto-restart.
        for _ in 0..2 {
            // Live worker?
            if self.child.is_some() {
                if self.child_alive() {
                    self.drain_heartbeats();
                    let stale = self
                        .child
                        .as_ref()
                        .map(|c| c.last_heartbeat.elapsed().as_secs() > WORKER_HEARTBEAT_SECS)
                        .unwrap_or(false);
                    if !stale {
                        // A worker healthy for 60 s earns its
                        // one-restart budget back.
                        if let Some(since) = self.healthy_since {
                            if since.elapsed().as_secs() > RESTART_BUDGET_RESET_SECS {
                                self.restarts_used = 0;
                            }
                        }
                        // Issue #21: refresh the local `relays` row
                        // for this launch (idempotent upsert — the
                        // advertisement cannot change within a
                        // launch; the heartbeat time can).
                        if let Some(c) = self.child.as_ref() {
                            local_node_upsert(engine, c);
                        }
                        self.status = SupervisorStatus::Ready;
                        return Ok(());
                    }
                    // Heartbeat watchdog fired: unresponsive.
                    let _ = emit_relay_event_as_core(
                        &engine.conn,
                        RELAY_WORKER_UNRESPONSIVE,
                        "relay_node",
                        "local",
                        "local",
                        json!({"relayNodeId": "local", "status": "unresponsive"}),
                    );
                    let _ = engine.audit(
                        RELAY_ACTOR_ID,
                        "relay.worker.unresponsive",
                        "local",
                        "denied",
                        "relay worker heartbeat stale over 30 s; no new jobs dispatched until restart",
                    );
                    self.stop_child(engine, true);
                    // Fall through to the restart attempt below.
                } else {
                    // The worker exited on its own: a crash.
                    let _ = emit_relay_event_as_core(
                        &engine.conn,
                        RELAY_WORKER_CRASHED,
                        "relay_node",
                        "local",
                        "local",
                        json!({"relayNodeId": "local", "status": "crashed"}),
                    );
                    let _ = engine.audit(
                        RELAY_ACTOR_ID,
                        "relay.worker.crashed",
                        "local",
                        "denied",
                        "relay worker exited unexpectedly",
                    );
                    self.stop_child(engine, false);
                    // Fall through to the restart attempt below.
                }
            }
            // No live worker: down-state check, then (re)start.
            if let SupervisorStatus::Down {
                reason,
                runtime_missing,
            } = &self.status
            {
                if *runtime_missing {
                    return Err(ApiError::new(
                        crate::error::ErrorCode::NotConfigured,
                        reason.clone(),
                    ));
                }
                return Err(ApiError::unsupported(format!(
                    "relay-unavailable: {reason}"
                )));
            }
            let was_restart = self.restarts_used > 0;
            match try_spawn(engine, self) {
                Ok(child) => {
                    let event = if was_restart {
                        RELAY_WORKER_RESTARTED
                    } else {
                        RELAY_WORKER_STARTED
                    };
                    self.child = Some(child);
                    self.status = SupervisorStatus::Ready;
                    self.healthy_since = Some(Instant::now());
                    // Issue #21: (re)create the local `relays` row
                    // for this launch — a restart replaces it (new
                    // launch nonce, new version, new advertisement),
                    // never inherits the previous launch's row.
                    if let Some(c) = self.child.as_ref() {
                        local_node_upsert(engine, c);
                    }
                    let _ = emit_relay_event_as_core(
                        &engine.conn,
                        event,
                        "relay_node",
                        "local",
                        "local",
                        json!({"relayNodeId": "local", "status": "ready", "restarts": self.restarts_used}),
                    );
                    let _ = engine.audit(
                        RELAY_ACTOR_ID,
                        if was_restart {
                            "relay.worker.restarted"
                        } else {
                            "relay.worker.started"
                        },
                        "local",
                        "success",
                        "",
                    );
                    if self.unavailable_emitted {
                        self.unavailable_emitted = false;
                        let _ = emit_relay_event_as_core(
                            &engine.conn,
                            RELAY_RUNTIME_RECOVERED,
                            "relay_node",
                            "local",
                            "local",
                            json!({"relayNodeId": "local", "status": "recovered"}),
                        );
                    }
                    return Ok(());
                }
                Err(SpawnError::Start(e)) => {
                    // Missing runtime / spawn failure: honest down
                    // state, named. Emit runtime_unavailable once
                    // per episode.
                    if !self.unavailable_emitted {
                        self.unavailable_emitted = true;
                        let _ = emit_relay_event_as_core(
                            &engine.conn,
                            RELAY_RUNTIME_UNAVAILABLE,
                            "relay_node",
                            "local",
                            "local",
                            json!({"relayNodeId": "local", "status": "runtime_unavailable"}),
                        );
                    }
                    let runtime_missing = matches!(e.code, crate::error::ErrorCode::NotConfigured);
                    self.status = SupervisorStatus::Down {
                        reason: e.message.clone(),
                        runtime_missing,
                    };
                    return Err(e);
                }
                Err(SpawnError::DiedEarly) => {
                    let _ = emit_relay_event_as_core(
                        &engine.conn,
                        RELAY_WORKER_CRASHED,
                        "relay_node",
                        "local",
                        "local",
                        json!({"relayNodeId": "local", "status": "crashed"}),
                    );
                    if self.restarts_used == 0 {
                        // ONE auto-restart, then honest down.
                        self.restarts_used = 1;
                        continue;
                    }
                    self.status = SupervisorStatus::Down {
                        reason: "relay worker died during startup twice (one auto-restart spent); refusing new jobs until an operator runs relay.worker.start".to_string(),
                        runtime_missing: false,
                    };
                    return Err(ApiError::unsupported(
                        "relay-unavailable: relay worker died during startup twice (one auto-restart spent); refusing new jobs until an operator runs relay.worker.start",
                    ));
                }
            }
        }
        // The loop only exits via return; this is unreachable, but
        // fail closed if the shape ever changes.
        Err(ApiError::unsupported(
            "relay-unavailable: relay worker could not be started",
        ))
    }

    /// Best-effort cancel line to a live worker (a late or missing
    /// cancel never fails the caller's cancel — the job row is the
    /// record of the cancellation).
    pub fn send_cancel(&mut self, job_id: &str) {
        if let Some(c) = self.child.as_mut() {
            if matches!(c.child.try_wait(), Ok(None)) {
                let line = json!({
                    "protocol": "molecule.relay/1",
                    "kind": "cancel",
                    "jobId": job_id,
                    "seq": c.seq_next(),
                });
                use std::io::Write;
                let _ = writeln!(c.stdin, "{line}");
                let _ = c.stdin.flush();
            }
        }
    }
}

impl RelayChild {
    fn seq_next(&mut self) -> u64 {
        // Per-child monotonic seq for cancel lines, starting at 1.
        self.seq += 1;
        self.seq
    }
}

/// Outcome of one synchronous job run against the worker.
pub enum JobRunOutcome {
    /// A verified result arrived (signature + jobId + dispatchId
    /// checked). `redispatched` is true when the accepted result
    /// answers the ack-timeout re-dispatch, not the first dispatch
    /// (issue #16, plan §3.6).
    Result { result: Value, redispatched: bool },
    /// The worker never acknowledged within 20 s, even after one
    /// re-dispatch: the job expires (design §6).
    AckTimeout,
    /// The worker died mid-job with no result: the job expires.
    WorkerDied,
    /// The 10 min wall-clock fired: the job times out (the device
    /// state is UNKNOWN; the workflow step goes to state-check).
    TimedOut,
    /// The worker violated the protocol (bad signature, wrong job,
    /// malformed result, over-limit line): the job fails with
    /// `protocol-response`.
    Malformed(String),
}

/// Rebuild a signed job line with a fresh dispatchId (issue #16,
/// plan §3.4): the per-attempt dispatchId lives inside the signed
/// envelope, so a re-dispatch re-signs the envelope with the
/// per-launch key. Returns None if the line does not parse (the
/// caller fails closed — the line was just built by
/// `build_job_message`, so this is unreachable in practice).
fn rebuild_job_line_with_dispatch_id(
    job_line: &str,
    dispatch_id: &str,
    key: &[u8],
) -> Option<String> {
    let mut msg: Value = serde_json::from_str(job_line).ok()?;
    let envelope = msg.get_mut("envelope")?.as_object_mut()?;
    envelope.insert("dispatchId".to_string(), json!(dispatch_id));
    // Issue #24: re-dispatch also mints a fresh nonce — the first
    // dispatch may have been received (and its nonce recorded)
    // even though no ack arrived.
    envelope.insert(
        "nonce".to_string(),
        json!(data_encoding::HEXLOWER.encode(&rand::rng().random::<[u8; 16]>())),
    );
    // The signature covers the envelope sans `sig` (the worker
    // strips it before verifying) — remove the old one before
    // re-signing, then put the new one back.
    envelope.remove("sig");
    let sig = sign_value(key, &Value::Object(envelope.clone()));
    envelope.insert("sig".to_string(), json!(sig));
    Some(msg.to_string())
}

impl RelaySupervisor {
    /// Dispatch one job line to the worker and wait for its result.
    /// `job_line` is the signed job message (one line, no trailing
    /// newline); `job_id` is the job being run; `dispatch_id` is
    /// the per-attempt correlation id the engine minted for this
    /// dispatch (issue #16, plan §3.4) — a result is accepted only
    /// when it carries this id. `deadline` is the job wall-clock
    /// deadline. `on_ack` fires once when the worker acknowledges
    /// (the caller records the acknowledged transition);
    /// `on_progress` fires per progress phase (the caller records
    /// the latest phase). The caller owns all DB state transitions
    /// — this only speaks the protocol.
    #[allow(clippy::too_many_arguments)]

    /// #99 typed Relay op `sot.fetch`: signed, nonce+expiry,
    /// fail-closed (ensure_ready; Down latch refuses, no direct
    /// fallback). Returns worker facts {status, body}.
    pub fn sot_fetch(&mut self, engine: &Engine, op: Value) -> Result<Value, ApiError> {
        self.ensure_ready(engine)?;
        let job_id = crypto::new_uuid();
        let dispatch_id = crypto::new_uuid();
        let exp = chrono::Utc::now() + chrono::Duration::seconds(120);
        let mut msg = json!({"protocol": "molecule.relay/1", "kind": "sot-fetch",
            "jobId": job_id, "dispatchId": dispatch_id,
            "nonce": crypto::new_uuid(),
            "expiresAt": exp.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "op": op});
        let key = self.child.as_ref().map(|c| c.key.clone())
            .ok_or_else(|| ApiError::unsupported("relay-unavailable: worker gone"))?;
        msg["sig"] = json!(sign_value(key.as_slice(), &msg));
        let line = msg.to_string();
        {
            use std::io::Write;
            let child = self.child.as_mut()
                .ok_or_else(|| ApiError::unsupported("relay-unavailable: worker gone"))?;
            writeln!(child.stdin, "{line}").and_then(|_| child.stdin.flush())
                .map_err(|_| ApiError::unsupported("relay-unavailable: worker stdin closed"))?;
        }
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            if Instant::now() >= deadline {
                return Err(ApiError::unsupported("relay sot.fetch timed out; nothing imported"));
            }
            let read = {
                let child = self.child.as_mut()
                    .ok_or_else(|| ApiError::unsupported("relay-unavailable: worker gone"))?;
                child.reader.read_line(deadline)
            };
            let line = match read {
                Ok(LineRead::Line(l)) => l,
                Ok(LineRead::Timeout) => continue,
                Ok(LineRead::Eof) => return Err(ApiError::unsupported(
                    "relay-unavailable: worker died during sot.fetch; nothing imported")),
                Err(e) => return Err(ApiError::unsupported(e.message)),
            };
            let v: Value = serde_json::from_str(&line).unwrap_or(json!({}));
            match v.get("kind").and_then(|k| k.as_str()).unwrap_or("") {
                "heartbeat" => self.note_heartbeat(Instant::now()),
                "acknowledged" | "progress" => {}
                "result" => {
                    if v.get("dispatchId").and_then(|d| d.as_str()) != Some(dispatch_id.as_str()) {
                        continue; // stale/foreign result: ignore, keep waiting
                    }
                    let sig = v.get("sig").and_then(|s| s.as_str()).unwrap_or("");
                    let mut unsigned = v.clone();
                    if let Some(o) = unsigned.as_object_mut() { o.remove("sig"); }
                    if !verify_signature(key.as_slice(), &unsigned, sig) {
                        return Err(ApiError::unsupported(
                            "relay sot.fetch result signature verification failed"));
                    }
                    if v.get("status").and_then(|s| s.as_str()) != Some("completed") {
                        let summary = v.get("summary").and_then(|s| s.as_str())
                            .or_else(|| v.get("reason").and_then(|s| s.as_str()))
                            .unwrap_or("rejected");
                        return Err(ApiError::validation(format!(
                            "relay sot.fetch refused/failed: {summary}")));
                    }
                    return v.pointer("/capabilityResults/0/facts").cloned()
                        .ok_or_else(|| ApiError::validation(
                            "relay sot.fetch result carried no facts"));
                }
                _ => {}
            }
        }
    }

    pub fn run_job(
        &mut self,
        engine: &Engine,
        job_line: &str,
        job_id: &str,
        dispatch_id: &str,
        deadline: Instant,
        on_ack: &mut dyn FnMut(),
        on_progress: &mut dyn FnMut(&str),
    ) -> JobRunOutcome {
        let child = match self.child.as_mut() {
            Some(c) => c,
            None => return JobRunOutcome::WorkerDied,
        };
        use std::io::Write;
        let write_line = |stdin: &mut ChildStdin, line: &str| -> bool {
            writeln!(stdin, "{line}").is_ok() && stdin.flush().is_ok()
        };
        // The line currently in flight (the first dispatch's line,
        // replaced by the re-dispatched line with its fresh
        // dispatchId on ack timeout).
        let mut current_line = job_line.to_string();
        // The dispatch currently awaited: a result is accepted only
        // when its dispatchId equals this.
        let mut awaited_dispatch_id = dispatch_id.to_string();
        // True once the ack-timeout re-dispatch has happened: any
        // result accepted after that answers the re-dispatch.
        let mut redispatched = false;
        if !write_line(&mut child.stdin, &current_line) {
            return JobRunOutcome::WorkerDied;
        }
        let mut acked = false;
        let mut dispatch_count = 1;
        // Acknowledgement window: 20 s per dispatch, one
        // re-dispatch, then the job expires (design §6).
        let mut ack_deadline = Instant::now() + Duration::from_secs(ACK_TIMEOUT_SECS);
        loop {
            if Instant::now() >= deadline {
                // Wall-clock fired: the worker is wedged — stop it
                // (the next submit restarts it under the budget)
                // and report the timeout.
                let _ = emit_relay_event_as_core(
                    &engine.conn,
                    RELAY_WORKER_UNRESPONSIVE,
                    "relay_node",
                    "local",
                    "local",
                    json!({"relayNodeId": "local", "status": "unresponsive", "jobId": job_id}),
                );
                self.stop_child(engine, true);
                return JobRunOutcome::TimedOut;
            }
            let read_deadline = if acked {
                deadline
            } else {
                ack_deadline.min(deadline)
            };
            let line = {
                let c = match self.child.as_mut() {
                    Some(c) => c,
                    None => return JobRunOutcome::WorkerDied,
                };
                match c.reader.read_line(read_deadline) {
                    Ok(LineRead::Line(l)) => Some(l),
                    Ok(LineRead::Timeout) => None,
                    Ok(LineRead::Eof) => return JobRunOutcome::WorkerDied,
                    Err(e) => return JobRunOutcome::Malformed(e.message),
                }
            };
            let Some(line) = line else {
                if !acked {
                    if dispatch_count == 1 {
                        // One re-dispatch, then expire. The
                        // re-dispatch mints a FRESH dispatchId
                        // (issue #16, plan §3.4): reusing the
                        // first dispatch's id would leave the
                        // stale-result hazard in place — a
                        // rejection for the replayed line must be
                        // distinguishable from the first
                        // dispatch's answer. The line is rebuilt
                        // with the new id inside the signed
                        // envelope (re-signed with the per-launch
                        // key); the awaited id moves with it.
                        dispatch_count = 2;
                        redispatched = true;
                        let new_dispatch_id = crypto::new_uuid();
                        let key = match self.child.as_ref() {
                            Some(c) => c.key.clone(),
                            None => return JobRunOutcome::WorkerDied,
                        };
                        let new_line = match rebuild_job_line_with_dispatch_id(
                            &current_line,
                            &new_dispatch_id,
                            key.as_slice(),
                        ) {
                            Some(l) => l,
                            None => {
                                return JobRunOutcome::Malformed(
                                    "relay worker re-dispatch line could not be rebuilt with a fresh dispatchId"
                                        .to_string(),
                                );
                            }
                        };
                        awaited_dispatch_id = new_dispatch_id;
                        current_line = new_line;
                        let c = match self.child.as_mut() {
                            Some(c) => c,
                            None => return JobRunOutcome::WorkerDied,
                        };
                        if !write_line(&mut c.stdin, &current_line) {
                            return JobRunOutcome::WorkerDied;
                        }
                        ack_deadline = Instant::now() + Duration::from_secs(ACK_TIMEOUT_SECS);
                        continue;
                    }
                    return JobRunOutcome::AckTimeout;
                }
                // Acked but no result yet and the read deadline was
                // the wall-clock: the loop top reports TimedOut.
                continue;
            };
            let v: Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(_) => {
                    return JobRunOutcome::Malformed(
                        "relay worker sent a non-JSON protocol line".to_string(),
                    );
                }
            };
            let kind = v.get("kind").and_then(|k| k.as_str()).unwrap_or("");
            match kind {
                "heartbeat" => {
                    self.note_heartbeat(Instant::now());
                }
                "acknowledged" => {
                    if v.get("jobId").and_then(|j| j.as_str()) == Some(job_id) && !acked {
                        acked = true;
                        on_ack();
                    }
                }
                "progress" => {
                    // Issue #23: progress proves acceptance — count
                    // it as ack so ack-timeout never re-dispatches
                    // work already running (old workers sent
                    // progress but no acknowledged).
                    if v.get("jobId").and_then(|j| j.as_str()) == Some(job_id) && !acked {
                        acked = true;
                        on_ack();
                    }
                    if let Some(phase) = v.get("phase").and_then(|p| p.as_str()) {
                        on_progress(phase);
                    }
                }
                "result" => {
                    // Verify the result signature with the
                    // per-launch key before trusting any field.
                    let sig = v.get("sig").and_then(|s| s.as_str()).unwrap_or("");
                    let mut unsigned = v.clone();
                    if let Some(obj) = unsigned.as_object_mut() {
                        obj.remove("sig");
                    }
                    let key = match self.child.as_ref() {
                        Some(c) => c.key.clone(),
                        None => return JobRunOutcome::WorkerDied,
                    };
                    if !verify_signature(key.as_slice(), &unsigned, sig) {
                        return JobRunOutcome::Malformed(
                            "relay worker result signature verification failed".to_string(),
                        );
                    }
                    // Dispatch correlation (issue #16, plan §3.4 /
                    // §6.3): a result is accepted only when its
                    // dispatchId equals the dispatch currently
                    // awaited. A missing or malformed dispatchId
                    // is a protocol violation (fail closed); a
                    // well-formed but unexpected id — a stale,
                    // duplicate, conflicting, or late result, or
                    // one naming another job — is ignored +
                    // audited and the supervisor keeps reading for
                    // the real answer. The audit is best-effort
                    // (it must never fail the current dispatch
                    // because its audit write failed — a
                    // deliberate R-13-2-family exception: the
                    // audit row sits outside any state
                    // transaction, there being no state change to
                    // bundle it with).
                    let got_dispatch = v.get("dispatchId").and_then(|d| d.as_str());
                    let got_dispatch = match got_dispatch {
                        None => {
                            return JobRunOutcome::Malformed(
                                "relay worker result has no dispatchId".to_string(),
                            );
                        }
                        Some(d) if !is_uuid_v4(d) => {
                            return JobRunOutcome::Malformed(
                                "relay worker result dispatchId is not a UUID v4".to_string(),
                            );
                        }
                        Some(d) => d,
                    };
                    let job_matches = v.get("jobId").and_then(|j| j.as_str()) == Some(job_id);
                    if !job_matches || got_dispatch != awaited_dispatch_id {
                        let _ = engine.audit(
                            RELAY_ACTOR_ID,
                            "relay.protocol.stale_result",
                            job_id,
                            "ignored",
                            &format!(
                                "stale result for job {job_id} dispatch {got_dispatch}: expected {awaited_dispatch_id}"
                            ),
                        );
                        self.stale_results_ignored += 1;
                        continue;
                    }
                    return JobRunOutcome::Result {
                        result: v,
                        redispatched,
                    };
                }
                _ => {
                    // Unknown protocol line kinds are ignored (the
                    // worker may send advisories); only a result
                    // ends the job.
                }
            }
        }
    }
}

/// `health.list` entry for the Relay worker (non-spawning).
pub fn health_entry(engine: &Engine) -> Value {
    let mut sup = match engine.relay.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let view = sup.health_view(engine);
    json!({
        "service": "relay-worker",
        "state": view["state"],
        "detail": format!("Relay worker (Step 16, local/lab-only): {} (runtime: {}).", view["detail"].as_str().unwrap_or(""), view["runtime"].as_str().unwrap_or("")),
        "lastCheckedAt": now_str(),
    })
}

// ---------------------------------------------------------------------------
// Evidence store (D8 / Evidence Design §3–§5)
// ---------------------------------------------------------------------------

struct EvidenceRow {
    id: String,
    sha256: String,
    kind: String,
    record_type: String,
    record_id: String,
    storage_ref: String,
    size_bytes: i64,
    redacted: bool,
    created_at: String,
}

fn evidence_row_from(r: &rusqlite::Row) -> rusqlite::Result<EvidenceRow> {
    Ok(EvidenceRow {
        id: r.get(0)?,
        sha256: r.get(1)?,
        kind: r.get(2)?,
        record_type: r.get(3)?,
        record_id: r.get(4)?,
        storage_ref: r.get(5)?,
        size_bytes: r.get(6)?,
        redacted: r.get::<_, i64>(7)? != 0,
        created_at: r.get(8)?,
    })
}

const EVIDENCE_COLS: &str =
    "id, sha256, kind, record_type, record_id, storage_ref, size_bytes, redacted, created_at";

fn load_evidence(conn: &Connection, evidence_id: &str) -> Result<Option<EvidenceRow>, ApiError> {
    conn.query_row(
        &format!(
            "SELECT {EVIDENCE_COLS} FROM device_evidence WHERE id = ?1 AND deleted_at IS NULL"
        ),
        params![evidence_id],
        evidence_row_from,
    )
    .optional()
    .map_err(ApiError::from)
}

/// Core-side secret scan + redaction for one evidence artifact
/// (Evidence Design §5; Relay Design §8 layer 4). Returns the
/// stored bytes (post-redaction), whether anything was redacted,
/// and the redaction log (pattern + byte offset, never the matched
/// text). Patterns: an exact match against the job's credential
/// value; PEM private-key blocks; config lines assigning a
/// credential (`password`, `secret`, `community`, `enable secret`).
/// A matched span is replaced with `[REDACTED]`; the artifact is
/// stored redacted, never dropped silently.
fn scan_and_redact(content: &[u8], credential: Option<&[u8]>) -> (Vec<u8>, bool, Value) {
    let text = String::from_utf8_lossy(content).into_owned();
    let lower = text.to_ascii_lowercase();
    // Spans in ORIGINAL byte coordinates: (start, end, pattern).
    let mut spans: Vec<(usize, usize, &'static str)> = Vec::new();
    // Exact credential match (the job's own credential value).
    if let Some(cred) = credential {
        if !cred.is_empty() {
            if let Ok(cred_str) = std::str::from_utf8(cred) {
                let mut from = 0;
                while let Some(off) = text[from..].find(cred_str) {
                    let s = from + off;
                    spans.push((s, s + cred_str.len(), "credential-exact-match"));
                    from = s + cred_str.len();
                }
            }
        }
    }
    // PEM private-key blocks: -----BEGIN ... PRIVATE KEY----- ...
    // -----END ... PRIVATE KEY-----.
    {
        let mut from = 0;
        while let Some(b) = lower[from..].find("-----begin") {
            let start = from + b;
            let rest = &lower[start..];
            let end_marker = match rest.find("-----end") {
                Some(e) => e,
                None => break,
            };
            let end_line = match rest[end_marker..].find('\n') {
                Some(n) => start + end_marker + n,
                None => text.len(),
            };
            spans.push((start, end_line, "private-key-pem"));
            from = end_line;
        }
    }
    // Credential-assignment lines: redact from the keyword to EOL.
    const KEYWORDS: &[&str] = &["password", "secret", "community"];
    for (line_no, line) in text.split('\n').enumerate() {
        let _ = line_no;
        let line_lower = line.to_ascii_lowercase();
        let mut earliest: Option<(usize, &'static str)> = None;
        for kw in KEYWORDS {
            // Issue #19: whole-token keyword only — substring
            // match over-redacted benign lines such as
            // `set force-password-change disable` and
            // `service password-encryption`.
            let mut from = 0;
            while let Some(rel) = line_lower[from..].find(kw) {
                let off = from + rel;
                let before_ok = off == 0
                    || !matches!(line_lower.as_bytes()[off - 1], b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_');
                let after = off + kw.len();
                let after_ok = after >= line_lower.len()
                    || !matches!(line_lower.as_bytes()[after], b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_');
                if before_ok && after_ok {
                    if earliest.map(|(e, _)| off < e).unwrap_or(true) {
                        earliest = Some((off, kw));
                    }
                    break;
                }
                from = off + kw.len();
            }
        }
        if let Some((off, kw)) = earliest {
            // Byte offset of this line's start in the whole text.
            let line_start: usize = text.split('\n').take(line_no).map(|l| l.len() + 1).sum();
            spans.push((line_start + off, line_start + line.len(), kw));
        }
    }
    // Merge: sort by start; drop spans contained in an earlier one.
    spans.sort_by_key(|(s, _, _)| *s);
    let mut merged: Vec<(usize, usize, &'static str)> = Vec::new();
    for span in spans {
        if let Some(last) = merged.last() {
            if span.0 < last.1 {
                continue;
            }
        }
        merged.push(span);
    }
    if merged.is_empty() {
        return (content.to_vec(), false, json!([]));
    }
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    let mut log: Vec<Value> = Vec::new();
    for (start, end, pattern) in &merged {
        out.push_str(&text[pos..*start]);
        out.push_str("[REDACTED]");
        log.push(json!({"pattern": pattern, "offset": start}));
        pos = *end;
    }
    out.push_str(&text[pos..]);
    (out.into_bytes(), true, json!(log))
}

fn evidence_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("evidence")
}

fn evidence_path(data_dir: &Path, sha256: &str) -> PathBuf {
    evidence_dir(data_dir).join(&sha256[..2]).join(sha256)
}

/// Store one evidence artifact: secret-scan + redact, hash the
/// post-redaction bytes, write the file (0600, dirs 0700) + fsync,
/// then insert the row in the same transaction as the event +
/// audit rows. Same content for the same record is one row
/// (UNIQUE(sha256, kind, record_id)); the same bytes for a
/// different record get their own row pointing at the same file.
#[allow(clippy::too_many_arguments)]
fn store_evidence(
    engine: &Engine,
    actor: &SessionCtx,
    record_type: &str,
    record_id: &str,
    job_id: Option<&str>,
    kind: &str,
    content: &[u8],
    sensitivity: &str,
    retention_class: &str,
    credential: Option<&[u8]>,
) -> Result<String, ApiError> {
    let (stored, redacted, redaction_log) = scan_and_redact(content, credential);
    // Evidence that contained credential-adjacent material before
    // redaction is `restricted` (Evidence Design §6), even when the
    // caller asked for `internal`.
    let sensitivity = if redacted { "restricted" } else { sensitivity };
    let sha256 = crypto::sha256_hex(&String::from_utf8_lossy(&stored));
    // Hash the exact stored bytes (the hex helper takes &str; the
    // stored bytes are valid UTF-8 by construction — redaction
    // works on the lossy view, and non-UTF-8 input is stored via
    // that same view, so the hash covers what is on disk).
    let storage_ref = format!("evidence/{}/{}", &sha256[..2], sha256);
    let path = evidence_path(&engine.data_dir, &sha256);
    let dir = path.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&dir).map_err(ApiError::from)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(
            evidence_dir(&engine.data_dir),
            std::fs::Permissions::from_mode(0o700),
        );
    }
    if !path.exists() {
        let tmp = dir.join(format!(".{sha256}.tmp-{}", crypto::new_uuid()));
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp).map_err(ApiError::from)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
            }
            f.write_all(&stored).map_err(ApiError::from)?;
            f.sync_all().map_err(ApiError::from)?;
        }
        std::fs::rename(&tmp, &path).map_err(ApiError::from)?;
    } else {
        // The file already exists under this hash: verify it is
        // really these bytes (a mismatch is an integrity failure,
        // not a "file not found").
        let existing = std::fs::read(&path).map_err(ApiError::from)?;
        if crypto::sha256_hex(&String::from_utf8_lossy(&existing)) != sha256 {
            let _ = engine.audit(
                &actor.username,
                "relay.evidence.integrity_failed",
                &sha256,
                "denied",
                "evidence file hash does not match its name (integrity failure)",
            );
            return Err(ApiError::unknown(
                "evidence integrity failure: stored file hash does not match its content-addressed name",
            ));
        }
    }
    let id = new_id("ev");
    let size_bytes = stored.len() as i64;
    let redacted_i = if redacted { 1 } else { 0 };
    let log_str = redaction_log.to_string();
    let record_type_o = record_type.to_string();
    let record_id_o = record_id.to_string();
    let job_id_o = job_id.map(|s| s.to_string());
    let kind_o = kind.to_string();
    let sha_o = sha256.clone();
    let storage_o = storage_ref.clone();
    let sens_o = sensitivity.to_string();
    let ret_o = retention_class.to_string();
    let actor_o = actor.clone();
    let (actual_id, already_existed) = in_tx(engine, |engine| {
        let changed = engine
            .conn
            .execute(
                "INSERT OR IGNORE INTO device_evidence(id, sha256, kind, record_type, record_id, job_id, storage_ref, size_bytes, retention_class, sensitivity, redacted, redaction_log, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![id, sha_o, kind_o, record_type_o, record_id_o, job_id_o, storage_o, size_bytes, ret_o, sens_o, redacted_i, log_str, actor_o.username, now_str()],
            )
            .map_err(ApiError::from)?;
        // The row id is the one we generated, unless the UNIQUE
        // (sha256, kind, record_id) already held an identical row
        // — in that case the existing row is the record, and no
        // second evidence_stored event is emitted for it.
        let actual_id: String = engine
            .conn
            .query_row(
                "SELECT id FROM device_evidence WHERE sha256 = ?1 AND kind = ?2 AND record_id = ?3",
                params![sha_o, kind_o, record_id_o],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if changed == 0 {
            return Ok((actual_id, true));
        }
        let (entity_type, entity_id, aggregate_id) = match &job_id_o {
            Some(j) => ("relay_job", j.clone(), j.clone()),
            None => ("ci", record_id_o.clone(), record_id_o.clone()),
        };
        emit_relay_event(
            &engine.conn,
            RELAY_EVIDENCE_STORED,
            entity_type,
            &entity_id,
            &aggregate_id,
            &actor_o,
            json!({
                "evidenceId": actual_id,
                "sha256": sha_o,
                "kind": kind_o,
                "recordId": record_id_o,
                "recordType": record_type_o,
                "jobId": job_id_o,
                "sizeBytes": size_bytes,
                "redacted": redacted,
            }),
        )?;
        audit_row(
            &engine.conn,
            &actor_o.username,
            "relay.evidence.store",
            &actual_id,
            "success",
            &format!("evidence stored (kind {kind_o}, sha256 {sha_o})"),
        )?;
        Ok((actual_id, false))
    })?;
    let _ = already_existed;
    Ok(actual_id)
}

/// Read one evidence artifact's bytes, hash-verifying on read. A
/// mismatch is an integrity failure (audited), not a "not found".
fn read_evidence_bytes(engine: &Engine, row: &EvidenceRow) -> Result<Vec<u8>, ApiError> {
    let path = engine.data_dir.join(&row.storage_ref);
    let bytes = std::fs::read(&path).map_err(|_| {
        ApiError::unknown(format!(
            "evidence file missing for {} (storage_ref {})",
            row.id, row.storage_ref
        ))
    })?;
    if crypto::sha256_hex(&String::from_utf8_lossy(&bytes)) != row.sha256 {
        let _ = engine.audit(
            RELAY_ACTOR_ID,
            "relay.evidence.integrity_failed",
            &row.id,
            "denied",
            "evidence file hash does not match the stored sha256 on read (integrity failure)",
        );
        return Err(ApiError::unknown(
            "evidence integrity failure: stored file hash does not match the recorded sha256",
        ));
    }
    Ok(bytes)
}

/// Internal (#82 GitOps running-config snapshot): read one evidence
/// artifact's text + kind for engine-side consumers. Hash-verified
/// via `read_evidence_bytes`; redacted-at-store artifacts return
/// their stored (already redacted) text with `redacted=true`.
/// Callers must still secret-scan before persisting anywhere new.
pub(crate) fn evidence_text(
    engine: &Engine,
    evidence_id: &str,
) -> Result<Option<(String, String, bool)>, ApiError> {
    let Some(row) = load_evidence(&engine.conn, evidence_id)? else {
        return Ok(None);
    };
    let bytes = read_evidence_bytes(engine, &row)?;
    Ok(Some((
        row.kind.clone(),
        String::from_utf8_lossy(&bytes).into_owned(),
        row.redacted,
    )))
}

/// Internal (#82): resolve a Relay target CI for a SoT device.
/// Explicit `payload.ciId` wins; otherwise the CMDB CI whose name
/// exactly matches the device name, and only when that match is
/// unique (ambiguous/absent fails closed — never guess a device).
pub(crate) fn resolve_ci_id(
    engine: &Engine,
    device_name: &str,
    payload: &Value,
) -> Result<String, ApiError> {
    if let Some(ci) = payload.get("ciId").and_then(|v| v.as_str())
        .filter(|x| !x.trim().is_empty()) {
        return Ok(ci.to_string());
    }
    let mut stmt = engine.conn.prepare(
        "SELECT id FROM itsm_cmdb_cis WHERE name=?1 AND deleted_at IS NULL")?;
    let rows: Vec<String> = stmt.query_map(params![device_name], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    match rows.len() {
        1 => Ok(rows.into_iter().next().unwrap()),
        0 => Err(ApiError::validation(format!(
            "NO_CI: no CMDB CI named '{device_name}' for Relay dispatch; \
             set payload.ciId in the intent target"))),
        _ => Err(ApiError::validation(format!(
            "AMBIGUOUS_CI: {} CMDB CIs named '{device_name}'; \
             set payload.ciId in the intent target", rows.len()))),
    }
}

/// Orphan sweep (Evidence Design §4 / OPEN-15-R5-2): on startup,
/// files under the evidence dir with no row, older than 24 h, are
/// deleted and audited as a count (not per file). Best-effort:
/// a sweep failure never aborts startup.
pub fn orphan_sweep(conn: &Connection, data_dir: &Path) {
    let dir = evidence_dir(data_dir);
    let mut deleted = 0usize;
    let mut errors = 0usize;
    let cutoff = SystemTime::now() - Duration::from_secs(ORPHAN_SWEEP_AGE_SECS);
    let mut stack = vec![dir.clone()];
    while let Some(d) = stack.pop() {
        let entries = match std::fs::read_dir(&d) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };
            if name.starts_with('.') {
                // Crashed temp writes: same 24 h rule.
                let old = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .map(|t| t < cutoff)
                    .unwrap_or(false);
                if old {
                    if std::fs::remove_file(&path).is_ok() {
                        deleted += 1;
                    } else {
                        errors += 1;
                    }
                }
                continue;
            }
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .map(|t| t < cutoff)
                .unwrap_or(false);
            if !old {
                continue;
            }
            let has_row: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM device_evidence WHERE sha256 = ?1",
                    params![name],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if has_row == 0 {
                if std::fs::remove_file(&path).is_ok() {
                    deleted += 1;
                } else {
                    errors += 1;
                }
            }
        }
    }
    if deleted > 0 || errors > 0 {
        let _ = audit_row(
            conn,
            RELAY_ACTOR_ID,
            "relay.evidence.orphan_sweep",
            "evidence",
            "success",
            &format!("orphan evidence sweep deleted {deleted} files older than 24 h with no row ({errors} errors)"),
        );
        eprintln!(
            "[molecule-engine] relay evidence orphan sweep: deleted {deleted} files ({errors} errors)"
        );
    }
}

// ---------------------------------------------------------------------------
// Job rows
// ---------------------------------------------------------------------------

struct JobRow {
    id: String,
    idempotency_key: String,
    capability: String,
    ci_id: String,
    target_ci_ids_json: String,
    group_id: String,
    relay_id: Option<String>,
    change_id: Option<String>,
    workflow_instance_id: Option<String>,
    step_ref: Option<String>,
    status: String,
    phase: Option<String>,
    nonce: String,
    expires_at: String,
    failure_kind: Option<String>,
    failure_code: Option<String>,
    result_json: String,
    evidence_ids_json: String,
    /// Step 17 release (v20): the credential resolved for the
    /// PRIMARY target at submit time, pinned on the job. A job
    /// submitted before a rotation keeps the old credential id;
    /// a job submitted after carries the new one. Multi-target
    /// jobs pin only the primary target's credential here — each
    /// target's own credential still travels in its dispatch
    /// envelope and is resolved per target at submit.
    credential_id: Option<String>,
    authorized_by: String,
    created_by: String,
    created_at: String,
    updated_at: String,
    started_at: Option<String>,
    finished_at: Option<String>,
}

const JOB_COLS: &str = "id, idempotency_key, capability, ci_id, target_ci_ids_json, group_id, relay_id, change_id, workflow_instance_id, step_ref, status, phase, nonce, expires_at, failure_kind, failure_code, result_json, evidence_ids_json, credential_id, authorized_by, created_by, created_at, updated_at, started_at, finished_at";

fn job_row_from(r: &rusqlite::Row) -> rusqlite::Result<JobRow> {
    Ok(JobRow {
        id: r.get(0)?,
        idempotency_key: r.get(1)?,
        capability: r.get(2)?,
        ci_id: r.get(3)?,
        target_ci_ids_json: r.get(4)?,
        group_id: r.get(5)?,
        relay_id: r.get(6)?,
        change_id: r.get(7)?,
        workflow_instance_id: r.get(8)?,
        step_ref: r.get(9)?,
        status: r.get(10)?,
        phase: r.get(11)?,
        nonce: r.get(12)?,
        expires_at: r.get(13)?,
        failure_kind: r.get(14)?,
        failure_code: r.get(15)?,
        result_json: r.get(16)?,
        evidence_ids_json: r.get(17)?,
        credential_id: r.get(18)?,
        authorized_by: r.get(19)?,
        created_by: r.get(20)?,
        created_at: r.get(21)?,
        updated_at: r.get(22)?,
        started_at: r.get(23)?,
        finished_at: r.get(24)?,
    })
}

fn load_job(conn: &Connection, job_id: &str) -> Result<Option<JobRow>, ApiError> {
    conn.query_row(
        &format!("SELECT {JOB_COLS} FROM relay_jobs WHERE id = ?1"),
        params![job_id],
        job_row_from,
    )
    .optional()
    .map_err(ApiError::from)
}

fn load_job_by_idempotency(conn: &Connection, key: &str) -> Result<Option<JobRow>, ApiError> {
    conn.query_row(
        &format!("SELECT {JOB_COLS} FROM relay_jobs WHERE idempotency_key = ?1"),
        params![key],
        job_row_from,
    )
    .optional()
    .map_err(ApiError::from)
}

/// Public job shape (the nonce is never returned — it is replay
/// protection, not display data).
fn job_json(row: &JobRow) -> Value {
    let targets: Vec<String> = serde_json::from_str(&row.target_ci_ids_json).unwrap_or_default();
    let result: Value = serde_json::from_str(&row.result_json).unwrap_or(json!({}));
    let evidence_ids: Vec<String> =
        serde_json::from_str(&row.evidence_ids_json).unwrap_or_default();
    json!({
        "jobId": row.id,
        "idempotencyKey": row.idempotency_key,
        "capability": row.capability,
        "ciId": row.ci_id,
        "targetCiIds": targets,
        "groupId": row.group_id,
        "relayId": row.relay_id,
        "changeId": row.change_id,
        "workflowInstanceId": row.workflow_instance_id,
        "stepRef": row.step_ref,
        "status": row.status,
        "phase": row.phase,
        "failureKind": row.failure_kind,
        "failureCode": row.failure_code,
        "results": result.get("targets").cloned().unwrap_or(json!([])),
        "evidenceIds": evidence_ids,
        "backupEvidenceId": result.get("backupEvidenceId").cloned().unwrap_or(Value::Null),
        "credentialId": row.credential_id,
        "authorizedBy": row.authorized_by,
        "createdBy": row.created_by,
        "createdAt": row.created_at,
        "updatedAt": row.updated_at,
        "startedAt": row.started_at,
        "finishedAt": row.finished_at,
        "expiresAt": row.expires_at,
    })
}

/// One state transition inside the caller's transaction: update
/// the row, emit the lifecycle event, audit. `result` /
/// `evidence_ids` are stored only when given.
#[allow(clippy::too_many_arguments)]
fn transition_job(
    conn: &Connection,
    job: &JobRow,
    new_status: &str,
    actor: &SessionCtx,
    event_type: &str,
    payload: Value,
    failure_kind: Option<&str>,
    failure_code: Option<&str>,
    result_json: Option<&str>,
    evidence_ids_json: Option<&str>,
    finished: bool,
) -> Result<(), ApiError> {
    let now = now_str();
    conn.execute(
        "UPDATE relay_jobs SET status = ?1, failure_kind = COALESCE(?2, failure_kind), failure_code = COALESCE(?3, failure_code), result_json = COALESCE(?4, result_json), evidence_ids_json = COALESCE(?5, evidence_ids_json), updated_at = ?6, finished_at = CASE WHEN ?7 THEN ?6 ELSE finished_at END, started_at = CASE WHEN ?1 = 'running' AND started_at IS NULL THEN ?6 ELSE started_at END WHERE id = ?8",
        params![new_status, failure_kind, failure_code, result_json, evidence_ids_json, now, if finished { 1 } else { 0 }, job.id],
    )
    .map_err(ApiError::from)?;
    emit_relay_event(
        conn,
        event_type,
        "relay_job",
        &job.id,
        &job.id,
        actor,
        payload,
    )?;
    // The audit reason names a rejection when the failed
    // transition stores one (issue #16, plan §6.2): the reason is
    // derived from the result document being stored in this same
    // transaction, so the audit row and the stored rejection can
    // never disagree. The outbox payload is unchanged (IDs +
    // status + failure kind/code only).
    let mut reason = format!("relay job {} -> {new_status}", job.id);
    if new_status == "failed" {
        if let Some(rj) = result_json {
            if let Ok(doc) = serde_json::from_str::<Value>(rj) {
                if let Some(rej) = doc.get("rejection") {
                    let rk = rej.get("reasonKey").and_then(|v| v.as_str()).unwrap_or("");
                    let ck = rej.get("checkId").and_then(|v| v.as_str()).unwrap_or("");
                    if !rk.is_empty() && !ck.is_empty() {
                        let redispatched = rej
                            .get("redispatched")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        reason = if redispatched {
                            format!(
                                "relay job {} -> failed (rejected: {rk} check: {ck} redispatched)",
                                job.id
                            )
                        } else {
                            format!(
                                "relay job {} -> failed (rejected: {rk} check: {ck})",
                                job.id
                            )
                        };
                    }
                }
            }
        }
    }
    audit_row(
        conn,
        &actor.username,
        &format!("relay.job.{new_status}"),
        &job.id,
        "success",
        &reason,
    )?;
    Ok(())
}

/// Emit the credential-lease revocation for a job reaching a
/// terminal state (the per-job credential handoff ends with the
/// job; the worker holds nothing between jobs).
fn revoke_lease(conn: &Connection, job: &JobRow, actor: &SessionCtx) -> Result<(), ApiError> {
    emit_relay_event(
        conn,
        RELAY_JOB_LEASE_REVOKED,
        "relay_job",
        &job.id,
        &job.id,
        actor,
        json!({"jobId": job.id, "capability": job.capability, "ciId": job.ci_id, "groupId": job.group_id}),
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Job submission (D5) — shared by the JSON-RPC method and the
// workflow step action.
// ---------------------------------------------------------------------------

struct ResolvedTarget {
    ci_id: String,
    endpoint_id: String,
    address: String,
    port: i64,
    kind: String,
    transport: String,
    tls_verify: bool,
    platform: String,
    host_keys: Vec<(String, String)>,
    credential_id: String,
    credential_value: Zeroizing<Vec<u8>>,
    username: String,
    credential_kind: String,
}

pub(crate) struct SubmitRequest {
    pub(crate) capability: String,
    pub(crate) target_ci_ids: Vec<String>,
    pub(crate) endpoint_id: Option<String>,
    pub(crate) group_id: Option<String>,
    pub(crate) change_id: Option<String>,
    pub(crate) workflow_instance_id: Option<String>,
    pub(crate) step_ref: Option<String>,
    pub(crate) idempotency_key: Option<String>,
    /// Automation Studio Phase 2 W4: the workflow exec node's
    /// logical operation id (`wf-node:<instance>:<node_path>`),
    /// recorded on the job row so restart recovery (and Gate 2
    /// reconciliation, W7) can join a job back to the node that
    /// dispatched it. `None` for direct submits and flat-path steps
    /// (no exec node exists there).
    pub(crate) logical_operation_id: Option<String>,
    pub(crate) expires_at: Option<String>,
    /// Step 17: the pack version id, sent as the envelope's
    /// `planRef` (non-null; the worker rejects a null planRef for
    /// `precheck.run` with `plan-required`).
    pub(crate) plan_ref: Option<String>,
    /// Step 17 / verify loop: the check-run envelope extras —
    /// `checks[]` (parameters already substituted), `templates[]`
    /// and `parameters: {}`. Only for `precheck.run` / `verify.run`.
    pub(crate) precheck: Option<Value>,
    /// Verify loop V6: request worker `parseDebug` excerpts in the
    /// job message. Test Lab only — the checks engine sets this
    /// solely for `checks.pack.test` (phase `test`, capability
    /// `precheck.run`); `submit_job_inner` refuses it for every
    /// other capability so a production pre/post run can never
    /// carry debug excerpts.
    pub(crate) parse_debug: bool,
    /// #86 config.apply typed-ops payload {mode,canary,ops}. Only
    /// for capability config.apply; validated engine + worker.
    pub(crate) apply: Option<Value>,
    /// First-collect platform hint (inventory.collect only, when
    /// no platform facts exist yet). Facts overwrite it after.
    pub(crate) platform_hint: Option<String>,
}

/// Validate the change side of a direct `relay.job.submit` (no
/// workflow instance): the change must still be in an executable
/// state with a valid approval. Read-only; mirrors
/// `workflow::validate_relay_change_state` (which audits against
/// the workflow instance) for the direct-call path.
fn validate_change_state_direct(engine: &Engine, change_id: &str) -> Result<(), ApiError> {
    let facts = change_execution_facts(engine, change_id)?;
    let executable = matches!(facts.lifecycle_state.as_str(), "approved" | "scheduled")
        || (facts.change_type == "emergency"
            && matches!(facts.lifecycle_state.as_str(), "draft" | "pending-approval")
            && facts.allows_retrospective);
    if !executable
        || (facts.approval_state != "approved"
            && !(facts.change_type == "emergency" && facts.allows_retrospective))
    {
        let _ = engine.audit(
            RELAY_ACTOR_ID,
            "relay.job.refused",
            change_id,
            "denied",
            &format!(
                "relay.job.submit refused: change '{change_id}' is '{}' (approval '{}'); the change is not in an executable state",
                facts.lifecycle_state, facts.approval_state
            ),
        );
        return Err(ApiError::validation(format!(
            "relay.job.submit refused: change '{change_id}' is '{}' (approval '{}'); the change is not in an executable state (approved/scheduled required, or an emergency retrospective the policy allows)",
            facts.lifecycle_state, facts.approval_state
        )));
    }
    Ok(())
}

fn resolve_target(
    engine: &Engine,
    ci_id: &str,
    capability: &str,
    endpoint_id: Option<&str>,
    platform_hint: Option<&str>,
) -> Result<ResolvedTarget, ApiError> {
    // Primary active endpoint (exactly one primary per CI per
    // kind; the Relay uses the primary unless a job names another
    // one explicitly — Step 16 jobs never name one).
    let endpoint = match endpoint_id {
        Some(want) => engine
            .conn
            .query_row(
                "SELECT id, address, port, kind, transport, tls_verify FROM device_endpoints WHERE id = ?1 AND ci_id = ?2 AND state = 'active'",
                params![want, ci_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)? != 0,
                    ))
                },
            )
            .optional()
            .map_err(ApiError::from)?
            .ok_or_else(|| {
                ApiError::validation(format!(
                    "NO_ENDPOINT: relay target CI '{ci_id}' has no active endpoint '{want}' (the endpoint id is wrong, retired, or belongs to another CI)"
                ))
            })?,
        None => engine
            .conn
            .query_row(
                "SELECT id, address, port, kind, transport, tls_verify FROM device_endpoints WHERE ci_id = ?1 AND state = 'active' ORDER BY is_primary DESC, created_at ASC LIMIT 1",
                params![ci_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)? != 0,
                    ))
                },
            )
            .optional()
            .map_err(ApiError::from)?
            .ok_or_else(|| {
                ApiError::validation(format!(
                    "NO_ENDPOINT: relay target CI '{ci_id}' has no active management endpoint (add one with relay.endpoint.create first)"
                ))
            })?,
    };
    let (endpoint_id, address, port, kind, transport_raw, tls_verify) = endpoint;
    let transport = normalize_relay_transport(&transport_raw).ok_or_else(|| {
        ApiError::validation(format!(
            "UNKNOWN_TRANSPORT: endpoint '{endpoint_id}' transport '{transport_raw}' is not ssh|tcp-cli|eapi; refusing to dispatch (no ssh fallback)"
        ))
    })?;
    // Credential: endpoint-scoped first, then CI-wide; suspended
    // and expired references are never dispatched with. When
    // several active credentials match, the NEWEST wins
    // (created_at DESC, rowid DESC as the tie-break): a rotation
    // takes effect as soon as the new credential is active, and
    // an older credential that is still active only serves jobs
    // submitted before the rotation pinned the new one. (Before
    // migration v20 this ordered oldest-first, so a rotation via
    // setCredential silently never took effect.) The tie-break is
    // rowid, NOT id: created_at is second-resolution (now_str),
    // so two credentials created in the same second tie on it,
    // and id is `cred_<random UUID>` — id DESC would pick the
    // lexicographically larger UUID, i.e. a random winner, not
    // the newest. rowid increases monotonically with insertion,
    // so it deterministically reflects creation order.
    let now = now_str();
    let cred = engine
        .conn
        .query_row(
            "SELECT id, secret_ref, kind, username FROM device_credentials WHERE ci_id = ?1 AND state = 'active' AND (endpoint_id IS NULL OR endpoint_id = ?2) AND (expires_at IS NULL OR expires_at > ?3) ORDER BY (endpoint_id IS NOT NULL) DESC, created_at DESC, rowid DESC LIMIT 1",
            params![ci_id, endpoint_id, now],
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
        .map_err(ApiError::from)?;
    let (credential_id, secret_ref, credential_kind, username) = match cred {
        Some(c) => c,
        None => {
            let suspended: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM device_credentials WHERE ci_id = ?1 AND state = 'suspended'",
                    params![ci_id],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            if suspended > 0 {
                return Err(ApiError::validation(format!(
                    "CREDENTIAL_SUSPENDED: relay target CI '{ci_id}' has a suspended device credential (3 consecutive authentication failures); an operator must review it before any further job to this endpoint"
                )));
            }
            return Err(ApiError::validation(format!(
                "NO_CREDENTIAL: relay target CI '{ci_id}' has no active device credential reference (add one with relay.device.setCredential first)"
            )));
        }
    };
    // Platform facts: inventory.collect discovers them, so it is
    // allowed with an unknown platform; config.fetch / config.backup
    // need the platform known first (the driver choice depends on
    // it). The platform is ALSO part of the job message the worker
    // validates (endpoint.platform — the worker derives the driver
    // from it, and a missing platform rejects the job as
    // unsupported-capability), so it is resolved for every
    // capability here, defaulting to "unknown" for inventory.
    let platform: String = engine
        .conn
        .query_row(
            "SELECT platform FROM device_platform_facts WHERE ci_id = ?1",
            params![ci_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .unwrap_or_else(|| match (capability, platform_hint) {
            ("inventory.collect", Some(h))
                if KNOWN_RELAY_PLATFORMS.contains(&h) => h.to_string(),
            _ => "unknown".to_string(),
        });
    if capability != "inventory.collect" && platform == "unknown" {
        return Err(ApiError::validation(format!(
            "NO_PLATFORM_FACTS: relay target CI '{ci_id}' has no platform facts (platform unknown); run inventory.collect first"
        )));
    }
    // Expected host key: the worker validates the job message
    // against `expectedHostKey` (algorithm + fingerprint) and does
    // a host-key pre-check before auth. Without a trusted key for
    // the endpoint there is nothing safe to dispatch against, so
    // submit refuses here (fail-closed, no job row) instead of
    // creating a job the worker must deterministically reject.
    // Trust one with relay.hostkey.trust first.
    // Non-SSH transports have no SSH host key: tcp-cli is a lab
    // console, eapi is TLS. SSH still requires a trusted pin.
    // ALL trusted keys for the endpoint travel with the job: a device
    // may present any one of them (key rotation overlap, multiple
    // algorithms). The worker accepts a fingerprint match against
    // ANY trusted entry, never an untrusted one.
    let host_keys: Vec<(String, String)> = if transport != "ssh" {
        vec![("none".to_string(), "none".to_string())]
    } else {
        let mut stmt = engine.conn.prepare(
            "SELECT algorithm, fingerprint FROM relay_host_keys WHERE endpoint_id = ?1 AND state = 'trusted' ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map(params![endpoint_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }).map_err(ApiError::from)?;
        let mut keys = Vec::new();
        for r in rows { keys.push(r.map_err(ApiError::from)?); }
        if keys.is_empty() {
            return Err(ApiError::validation(format!(
                "NO_TRUSTED_HOST_KEY: relay target CI '{ci_id}' endpoint '{endpoint_id}' has no trusted host key (trust one with relay.hostkey.trust first); the worker refuses jobs without an expected host key"
            )));
        }
        keys
    };
    // Resolve the credential reference through the secrets path
    // (AES-256-GCM); the plaintext lives in Core memory only, for
    // this dispatch, and is never logged, evented, or stored.
    // Vault Phase 1: engine-determined consumer identity (the
    // credential record), binding checked at use, lease pins the
    // version, audit attempt durable before decryption.
    let lease_id = crate::vault::issue_lease(engine, &secret_ref, "relay", &credential_id, "")
        .map_err(|_| ApiError::validation(format!(
            "NO_CREDENTIAL: device credential '{credential_id}' references secret '{secret_ref}', which no longer exists"
        )))?;
    let credential_value = crate::vault::resolve(engine, &crate::vault::ResolveRequest {
        principal: "system:relay",
        consumer_type: "relay",
        consumer_id: &credential_id,
        secret_ref: &secret_ref,
        by_name: false,
        lease_id: Some(&lease_id),
        production_integration: false,
    }).map_err(|_| ApiError::validation(format!(
        "NO_CREDENTIAL: device credential '{credential_id}' secret could not be resolved (binding, revocation, expiry, or audit state)"
    )))?;
    Ok(ResolvedTarget {
        ci_id: ci_id.to_string(),
        endpoint_id,
        address,
        port,
        kind,
        transport,
        tls_verify,
        platform,
        host_keys,
        credential_id,
        credential_value,
        username,
        credential_kind,
    })
}

/// The Relay (worker) group this engine's local worker belongs to.
///
/// Mirrors the worker's default: the worker reads MOLECULE_RELAY_GROUP
/// (default "rg-lab") from the environment it inherits at spawn, so
/// the envelope must name that group — NOT the job's CI rollout group
/// (relay_groups.grp_…), which is a different concept sharing the
/// word "group". Sending the rollout-group id made the worker reject
/// every job with wrong-relay-group (Drones live test 2026-12-03),
/// which the engine then reported as MISSING_TARGET_RESULT.
fn worker_relay_group() -> String {
    std::env::var("MOLECULE_RELAY_GROUP")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "rg-lab".to_string())
}

#[allow(clippy::too_many_arguments)]
fn build_job_message(
    job: &JobRow,
    target: &ResolvedTarget,
    key: &[u8],
    evidence_dir: &str,
    plan_ref: Option<&str>,
    precheck: Option<&Value>,
    parse_debug: bool,
    dispatch_id: &str,
    apply: Option<&Value>,
) -> String {
    let mut envelope = json!({
        "protocol": "molecule.relay/1",
        "jobId": job.id,
        "idempotencyKey": job.idempotency_key,
        "relayGroup": worker_relay_group(),
        "capability": job.capability,
        "target": {"ciId": target.ci_id, "managementEndpointRef": target.endpoint_id},
        "planRef": null,
        "stepRef": job.step_ref,
        "correlation": {"workflowInstanceId": job.workflow_instance_id, "changeId": job.change_id, "eventId": null},
        "authorizedBy": job.authorized_by,
        "expiresAt": job.expires_at,
        // Issue #24: fresh nonce per dispatch (per target /
        // attempt), not per job — reusing job.nonce made every
        // second target trip worker nonce-replay.
        "nonce": data_encoding::HEXLOWER.encode(&rand::rng().random::<[u8; 16]>()),
        "connectTimeoutSeconds": CONNECT_TIMEOUT_SECS,
        "perCommandReadSeconds": PER_COMMAND_READ_SECS,
        // Per-attempt correlation (issue #16, plan §3.4): a fresh
        // UUID per target dispatch, inside the signed envelope
        // (signed by sign_value below, verified by the worker's
        // check 1) and echoed by the worker into every result for
        // this dispatch, so the engine can tell a stale result
        // from the answer it awaits.
        "dispatchId": dispatch_id,
    });
    // Step 17 `precheck.run`: the envelope carries planRef (the
    // pack version id, non-null — the worker rejects a null planRef
    // with `plan-required`). The check specs and templates ride on
    // the JOB MESSAGE top level (msg["checks"] / msg["templates"] /
    // msg["parameters"]) — that is where the worker reads them
    // (envelope.py validate_job_message); they do NOT belong on the
    // envelope. `templateId` in each template entry is the pack's
    // parse NAME (the worker matches (command, templateId == parse
    // name)).
    if precheck.is_some() || apply.is_some() {
        if let Some(plan_ref) = plan_ref {
            envelope["planRef"] = json!(plan_ref);
        }
    }
    let sig = sign_value(key, &envelope);
    envelope["sig"] = json!(sig);
    let credential_value = String::from_utf8_lossy(&target.credential_value).into_owned();
    let allowed_targets: Vec<String> =
        serde_json::from_str(&job.target_ci_ids_json).unwrap_or_default();
    let mut msg = json!({
        "protocol": "molecule.relay/1",
        "kind": "job",
        "seq": 1,
        "envelope": envelope,
        // The worker validates the job message before any device
        // contact (validate_job_message): credential.password (not
        // `value`), endpoint.platform, expectedHostKey and
        // allowedTargets are all REQUIRED — a message missing any of
        // them is rejected with missing-field, so the engine sends
        // all of them. `limits` mirrors the envelope timeouts.
        "credential": {"username": target.username, "kind": target.credential_kind, "password": credential_value},
        "endpoint": {"address": target.address, "port": target.port, "kind": target.kind, "transport": target.transport, "tlsVerify": target.tls_verify, "platform": target.platform},
        "expectedHostKey": {"algorithm": target.host_keys[0].0, "fingerprint": target.host_keys[0].1},
        "expectedHostKeys": target.host_keys.iter().map(|(a, f)| json!({"algorithm": a, "fingerprint": f})).collect::<Vec<_>>(),
        "allowedTargets": allowed_targets,
        "limits": {"connectTimeoutS": CONNECT_TIMEOUT_SECS, "perCommandReadTimeoutS": PER_COMMAND_READ_SECS, "maxTargets": MAX_TARGETS_PER_JOB},
        "evidenceDir": evidence_dir,
    });
    if let Some(pre) = precheck {
        if let Some(checks) = pre.get("checks") {
            msg["checks"] = checks.clone();
        }
        if let Some(templates) = pre.get("templates") {
            msg["templates"] = templates.clone();
        }
        if let Some(parameters) = pre.get("parameters") {
            msg["parameters"] = parameters.clone();
        }
    }
    // V6: explicit boolean, present only when requested (Test Lab
    // `checks.pack.test`); absent — never `false`-by-default
    // ambiguity — on every production precheck/verify job.
    if parse_debug {
        msg["parseDebug"] = json!(true);
    }
    if let Some(apply) = apply {
        msg["apply"] = apply.clone();
    }
    msg.to_string()
}

/// Deliver a job result as a signal to a waiting workflow
/// instance: insert the `relay-job-result` signal row (payload
/// carries the outcome) and emit `molecule.workflow.signal_received`.
/// Only when the instance exists, is waiting, and has a
/// `wait.signal` step named `relay-job-result`. Never starts a new
/// instance (no trigger hops from job events).
fn signal_workflow_instance(
    engine: &Engine,
    instance_id: &str,
    job: &JobRow,
) -> Result<(), ApiError> {
    let status: Option<String> = engine
        .conn
        .query_row(
            "SELECT status FROM workflow_instances WHERE id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    if status.as_deref() != Some("waiting") {
        return Ok(());
    }
    let steps_json: Option<String> = engine
        .conn
        .query_row(
            "SELECT d.steps_json FROM workflow_definitions d JOIN workflow_instances i ON i.definition_id = d.id AND i.definition_version = d.version WHERE i.id = ?1",
            params![instance_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some(steps_json) = steps_json else {
        return Ok(());
    };
    let def: Value = serde_json::from_str(&steps_json).unwrap_or(json!({}));
    let waiting_for_result = def
        .get("steps")
        .and_then(|s| s.as_array())
        .map(|steps| {
            steps.iter().any(|s| {
                s.get("type").and_then(|t| t.as_str()) == Some("wait.signal")
                    && s.get("params")
                        .and_then(|p| p.get("signalName"))
                        .and_then(|n| n.as_str())
                        == Some(JOB_RESULT_SIGNAL)
            })
        })
        .unwrap_or(false);
    if !waiting_for_result {
        return Ok(());
    }
    let payload = json!({
        "jobId": job.id,
        "status": job.status,
        "failureKind": job.failure_kind,
        "failureCode": job.failure_code,
        "capability": job.capability,
        "ciId": job.ci_id,
    });
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO workflow_signals(instance_id, name, payload_json, consumed, created_at) VALUES (?1, ?2, ?3, 0, ?4)",
                params![instance_id, JOB_RESULT_SIGNAL, payload.to_string(), now_str()],
            )
            .map_err(ApiError::from)?;
        // The signal_received event carries ids only (the workflow
        // allow-list has no jobId field); the outcome lives in the
        // signal row's payload_json.
        let actor = SessionCtx {
            id: RELAY_ACTOR_ID.to_string(),
            username: RELAY_ACTOR_ID.to_string(),
            roles: vec!["relay".to_string()],
            permissions: vec![],
            mfa_verified: true,
        };
        emit_relay_event(
            &engine.conn,
            "molecule.workflow.signal_received",
            "workflow",
            instance_id,
            instance_id,
            &actor,
            json!({"instanceId": instance_id, "signalName": JOB_RESULT_SIGNAL}),
        )?;
        Ok(())
    })
}

/// Step 17 / verify loop: strip `rawText` from the collection
/// records of sensitive commands (`show running-config`,
/// `show startup-config`) before a `precheck.run` / `verify.run`
/// result is stored in the job row. The worker already omits the
/// key there; this is defense in depth so a misbehaving worker
/// cannot land config text in `result_json`. `parseDebug`
/// excerpts (V6) are likewise stripped unless this job is the
/// Test Lab phase (`step_ref == "test"`, `checks.pack.test`) —
/// debug output is test-only and never lands in a production
/// pre/post run's stored result.
fn sanitize_check_details(details: &Value, allow_parse_debug: bool) -> Value {
    let mut details = details.clone();
    if let Some(collections) = details
        .get_mut("collections")
        .and_then(|v| v.as_array_mut())
    {
        for rec in collections.iter_mut() {
            let sensitive = matches!(
                rec.get("command").and_then(|v| v.as_str()),
                Some("show running-config" | "show startup-config")
            );
            if let Some(obj) = rec.as_object_mut() {
                if sensitive {
                    obj.remove("rawText");
                }
                if !allow_parse_debug {
                    obj.remove("parseDebug");
                }
            }
        }
    }
    details
}

/// Step 17: store one non-sensitive check snapshot as
/// content-addressed evidence (the checks module's own evidence
/// path — the relay file-evidence path is skipped for precheck).
/// Returns the evidence id. The Core secret scan runs inside
/// `store_evidence` as usual.
pub(crate) fn store_check_evidence(
    engine: &Engine,
    actor: &SessionCtx,
    record_id: &str,
    // `command` names the source command for the audit trail; the
    // evidence row itself carries kind `check_output`.
    _command: &str,
    content: &str,
) -> Result<String, ApiError> {
    store_evidence(
        engine,
        actor,
        "check_snapshot",
        record_id,
        None,
        "check_output",
        content.as_bytes(),
        "internal",
        "standard",
        None,
    )
}

/// Evaluate one worker result (already signature-verified):
/// re-map every failure code through Core's table, store evidence,
/// The three-layer inventory facts contract (issue #13, Relay
/// Design §4.4). Canonical shape (schema_version 1):
/// {"schema_version": 1, "vendor": "cisco", "platform": "ios-xe",
///  "common": {"model": ..., "serial_number": ..., ...},
///  "vendor_specific": {...}, "source": {...}}.
/// Identity gate: schema_version 1 + non-empty vendor + platform +
/// common.model + common.serial_number. Anything else is not a
/// usable facts snapshot (fail closed).
///
/// Also accepts the legacy flat shape (v19/v20 stored + pre-fix
/// workers): {"platform": "ios-xe", "platformVersion"/"version":
/// ..., "model": ..., "serial": ..., "interfaces": [...]} — it is
/// normalized into the three-layer shape (vendor derived from the
/// platform, vendor_specific empty, source records the legacy
/// normalization with the original object retained). This is the
/// migration/compatibility handling for already-stored facts: old
/// baselines keep working, and no stored row is rewritten.
/// A flat object without model + serial is not identifiable and is
/// refused, as is any other shape (null, non-object, unknown
/// schema_version, missing identity fields).
/// Names the first defect that makes a stored facts value
/// unnormalizable, in the same vocabulary the eligibility errors
/// used before the three-layer contract ("missing required field
/// 'serial'"). Used only for the human-readable ineligibility
/// reason; the pass/fail decision is normalize_inventory_facts'.
fn describe_facts_defect(value: Option<&Value>) -> String {
    let Some(v) = value else {
        return "facts is null".to_string();
    };
    let Some(obj) = v.as_object() else {
        return "facts is not an object".to_string();
    };
    let non_empty = |o: &serde_json::Map<String, Value>, k: &str| -> bool {
        o.get(k)
            .and_then(|x| x.as_str())
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    };
    if obj.contains_key("schema_version") {
        if obj.get("schema_version").and_then(|x| x.as_u64()) != Some(1) {
            return format!(
                "unsupported facts schema_version {}",
                obj.get("schema_version")
                    .map(|x| x.to_string())
                    .unwrap_or_else(|| "missing".to_string())
            );
        }
        if !non_empty(obj, "vendor") {
            return "missing required field 'vendor'".to_string();
        }
        if !non_empty(obj, "platform") {
            return "missing required field 'platform'".to_string();
        }
        let Some(common) = obj.get("common").and_then(|x| x.as_object()) else {
            return "missing required field 'common'".to_string();
        };
        if !non_empty(common, "model") {
            return "missing required field 'model'".to_string();
        }
        if !non_empty(common, "serial_number") {
            return "missing required field 'serial'".to_string();
        }
        return "facts failed validation".to_string();
    }
    // Legacy flat shape.
    if !non_empty(obj, "model") {
        return "missing required field 'model'".to_string();
    }
    if !non_empty(obj, "serial") {
        return "missing required field 'serial'".to_string();
    }
    if !non_empty(obj, "platform") {
        return "missing required field 'platform'".to_string();
    }
    "facts failed validation".to_string()
}

fn normalize_inventory_facts(value: &Value) -> Option<Value> {
    // v1 three-layer shape: validate, return as-is.
    if let Some(obj) = value.as_object() {
        if obj.get("schema_version").and_then(|v| v.as_u64()) == Some(1) {
            let vendor = obj.get("vendor").and_then(|v| v.as_str()).unwrap_or("");
            let platform = obj.get("platform").and_then(|v| v.as_str()).unwrap_or("");
            let common = obj.get("common").and_then(|v| v.as_object());
            let model = common
                .and_then(|c| c.get("model"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let serial = common
                .and_then(|c| c.get("serial_number"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !vendor.is_empty() && !platform.is_empty() && !model.is_empty() && !serial.is_empty()
            {
                return Some(value.clone());
            }
            return None;
        }
    }
    // Legacy flat shape: normalize. The vendor is derived from the
    // platform (the only platforms that ever emitted flat facts);
    // an unmapped platform keeps its own string as the vendor so
    // the snapshot is preserved, not dropped.
    let obj = value.as_object()?;
    let platform = obj.get("platform").and_then(|v| v.as_str()).unwrap_or("");
    if platform.is_empty() {
        return None;
    }
    let vendor = match platform {
        "ios-xe" => "cisco",
        "eos" => "arista",
        _ => platform,
    };
    let model = obj.get("model").and_then(|v| v.as_str()).unwrap_or("");
    let serial = obj.get("serial").and_then(|v| v.as_str()).unwrap_or("");
    if model.is_empty() || serial.is_empty() {
        return None;
    }
    let version = obj
        .get("platformVersion")
        .or_else(|| obj.get("version"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mut common = json!({
        "model": model,
        "serial_number": serial,
    });
    if !version.is_empty() {
        common["os_version"] = json!(version);
    }
    if let Some(arr) = obj.get("interfaces").and_then(|v| v.as_array()) {
        let norm: Vec<Value> = arr
            .iter()
            .map(|i| {
                json!({
                    "name": i.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    "ip_address": i.get("ipAddress").and_then(|v| v.as_str()).unwrap_or(""),
                    "status": i.get("status").and_then(|v| v.as_str()).unwrap_or(""),
                    "protocol": i.get("protocol").and_then(|v| v.as_str()).unwrap_or(""),
                })
            })
            .collect();
        let mgmt: Vec<Value> = norm
            .iter()
            .filter_map(|i| i.get("ip_address").and_then(|v| v.as_str()))
            .filter(|a| !a.is_empty() && *a != "unassigned")
            .map(|a| json!(a))
            .collect();
        common["interfaces"] = json!(norm);
        common["management_addresses"] = json!(mgmt);
    }
    let mut vs_inner = serde_json::Map::new();
    vs_inner.insert(platform.to_string(), json!({}));
    let mut vs_outer = serde_json::Map::new();
    vs_outer.insert(vendor.to_string(), Value::Object(vs_inner));
    Some(json!({
        "schema_version": 1,
        "vendor": vendor,
        "platform": platform,
        "common": common,
        "vendor_specific": Value::Object(vs_outer),
        "source": {
            "collection_method": "ssh",
            "commands": ["show version", "show inventory", "show ip interface brief"],
            "raw_inventory": {"legacy_flat": value.clone()},
        },
    }))
}

/// update platform facts / credential suspension, and close the
/// job (evaluated -> closed) with its events. Returns the finished
/// job row.
#[allow(clippy::too_many_arguments)]
fn evaluate_result(
    engine: &Engine,
    actor: &SessionCtx,
    job: &JobRow,
    targets: &[ResolvedTarget],
    result: &Value,
    buffer_dir: &Path,
) -> Result<JobRow, ApiError> {
    let result_str = result.to_string();
    // Core-side secret scan of the RESULT itself: a credential
    // value in the result JSON is a worker leak — the job fails
    // with protocol-response and a security event is raised
    // (Relay Design §8.4). Short values (< 4 chars) are skipped
    // to avoid false positives on coincidental substrings.
    for t in targets {
        if t.credential_value.len() >= 4 {
            if let Ok(cred) = std::str::from_utf8(&t.credential_value) {
                if result_str.contains(cred) {
                    let _ = engine.conn.execute(
                        "INSERT INTO security_events(id, event_type, severity, actor, detail, timestamp) VALUES (?1, ?2, 'high', ?3, ?4, ?5)",
                        params![crypto::new_uuid(), "relay.worker_secret_leak", actor.username, format!("relay worker result for job {} contained the job credential value; the job was failed (protocol-response)", job.id), now_str()],
                    );
                    let _ = engine.audit(
                        &actor.username,
                        "relay.worker_secret_leak",
                        &job.id,
                        "denied",
                        "relay worker result contained the job credential value; job failed (protocol-response)",
                    );
                    return finish_job(
                        engine,
                        actor,
                        job,
                        "failed",
                        Some("protocol-response"),
                        Some("WORKER_SECRET_LEAK"),
                        result,
                        &[],
                        targets,
                        buffer_dir,
                    );
                }
            }
        }
    }
    // Per-target results.
    let cap_results = result
        .get("capabilityResults")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    // Per-target rejections (issue #16, plan §6.1): ciId -> the
    // whole verified result for that dispatch + whether it
    // answered a re-dispatch. A target in this map is evaluated
    // by the rejected branch below, never by the
    // capabilityResults lookup.
    let rejections = result
        .get("rejections")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let mut target_outcomes: Vec<Value> = Vec::new();
    let mut evidence_ids: Vec<String> = Vec::new();
    let mut total_evidence_bytes: u64 = 0;
    let mut first_failure: Option<(String, String)> = None;
    // The job-level rejection object (§3.6): written only when
    // the FIRST failing target was a rejection (§6.1 step 4).
    let mut job_rejection: Option<Value> = None;
    let mut backup_evidence_id: Option<String> = None;
    let mut job_failed = false;
    for t in targets {
        // Rejected branch — BEFORE the capabilityResults lookup
        // (loss point 2 of issue #16): a rejected result carries
        // no per-target entries, so without this branch every
        // target was misclassified as MISSING_TARGET_RESULT.
        if let Some(rej_entry) = rejections.get(&t.ci_id) {
            let rejected_result = rej_entry.get("result").cloned().unwrap_or(Value::Null);
            let redispatched = rej_entry
                .get("redispatched")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            match validate_rejection(&rejected_result, job) {
                Ok(validated) => {
                    job_failed = true;
                    if first_failure.is_none() {
                        first_failure = Some((
                            "protocol-response".to_string(),
                            validated.failure_code.clone(),
                        ));
                        let mut obj = json!({
                            "reasonKey": validated.reason.clone(),
                            "stage": validated.stage,
                            "checkId": validated.check_id.clone(),
                            "failureCode": validated.failure_code.clone(),
                            "offendingField": validated.offending_field.clone(),
                            "message": validated.message.clone(),
                        });
                        if redispatched {
                            obj["redispatched"] = json!(true);
                        }
                        job_rejection = Some(obj);
                    }
                    target_outcomes.push(json!({
                        "ciId": t.ci_id, "status": "rejected",
                        "failureKind": "protocol-response", "failureCode": validated.failure_code,
                        "summary": validated.message,
                        "evidenceIds": [],
                        "details": {"stage": validated.stage, "checkId": validated.check_id, "reasonKey": validated.reason, "offendingField": validated.offending_field},
                    }));
                }
                Err(reason) => {
                    // A rejected result that fails validation is
                    // a protocol violation: the job fails closed
                    // with MALFORMED_RESULT (§6.3/§6.4). Only the
                    // validator's fixed failure reason is
                    // recorded — never the raw worker details.
                    // (Same shape as the secret-leak early return
                    // above: finish_job directly, no evaluation.)
                    return finish_job(
                        engine,
                        actor,
                        job,
                        "failed",
                        Some("protocol-response"),
                        Some("MALFORMED_RESULT"),
                        &json!({"targets": [], "malformed": reason}),
                        &[],
                        targets,
                        buffer_dir,
                    );
                }
            }
            continue;
        }
        let entry = cap_results
            .iter()
            .find(|e| e.get("ciId").and_then(|c| c.as_str()) == Some(t.ci_id.as_str()));
        let Some(entry) = entry else {
            target_outcomes.push(json!({
                "ciId": t.ci_id, "status": "failed",
                "failureKind": "protocol-response", "failureCode": "MISSING_TARGET_RESULT",
                "summary": null, "evidenceIds": [],
            }));
            job_failed = true;
            if first_failure.is_none() {
                first_failure = Some((
                    "protocol-response".to_string(),
                    "MISSING_TARGET_RESULT".to_string(),
                ));
            }
            continue;
        };
        let worker_status = entry
            .get("status")
            .and_then(|s| s.as_str())
            .unwrap_or("failed");
        let worker_code = entry
            .get("failureCode")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string();
        // Core re-maps from the code; the worker's failureKind is
        // ignored. A failed target without a code is malformed.
        let (mut status, mut failure_kind, mut failure_code) = match worker_status {
            "completed" => ("completed".to_string(), None, None),
            "not-supported" => {
                job_failed = true;
                if first_failure.is_none() {
                    first_failure = Some((
                        "protocol-response".to_string(),
                        "CAPABILITY_NOT_SUPPORTED".to_string(),
                    ));
                }
                (
                    "failed".to_string(),
                    Some("protocol-response".to_string()),
                    Some("CAPABILITY_NOT_SUPPORTED".to_string()),
                )
            }
            _ => {
                job_failed = true;
                if worker_code.is_empty() {
                    if first_failure.is_none() {
                        first_failure = Some((
                            "protocol-response".to_string(),
                            "MISSING_FAILURE_CODE".to_string(),
                        ));
                    }
                    (
                        "failed".to_string(),
                        Some("protocol-response".to_string()),
                        Some("MISSING_FAILURE_CODE".to_string()),
                    )
                } else {
                    // Core re-maps from the code AND the phase
                    // (NETMIKO_TIMEOUT is phase-aware: connect
                    // phase -> connectivity, mid-command ->
                    // protocol-response); the worker's failureKind
                    // is ignored.
                    let phase = entry.get("phase").and_then(|p| p.as_str());
                    let kind = failure_kind_for_code(&worker_code, phase).to_string();
                    if first_failure.is_none() {
                        first_failure = Some((kind.clone(), worker_code.clone()));
                    }
                    ("failed".to_string(), Some(kind), Some(worker_code.clone()))
                }
            }
        };
        // Facts contract (three-layer, issue #13): a completed
        // inventory.collect MUST persist a populated, normalized
        // three-layer facts object (schema_version 1), never
        // facts:null. The worker emits the three-layer shape
        // top-level; a legacy worker's flat facts (top-level or
        // details.facts) are normalized into it. If no usable facts
        // resolve, the target FAILS closed with a named code — a
        // completed collection with no identity facts is not a
        // success, it can never become a baseline, and it never
        // overwrites the stored facts.
        let normalized_facts: Option<Value> = entry
            .get("facts")
            .and_then(normalize_inventory_facts)
            .or_else(|| {
                entry
                    .get("details")
                    .and_then(|d| d.get("facts"))
                    .and_then(normalize_inventory_facts)
            });
        if job.capability == "inventory.collect"
            && status == "completed"
            && normalized_facts.is_none()
        {
            let code = if entry.get("facts").is_some_and(|f| !f.is_null())
                || entry
                    .get("details")
                    .and_then(|d| d.get("facts"))
                    .is_some_and(|f| !f.is_null())
            {
                "FACTS_INVALID"
            } else {
                "FACTS_NOT_COLLECTED"
            };
            job_failed = true;
            if first_failure.is_none() {
                first_failure = Some(("protocol-response".to_string(), code.to_string()));
            }
            status = "failed".to_string();
            failure_kind = Some("protocol-response".to_string());
            failure_code = Some(code.to_string());
        }
        // Evidence refs (result level + per-target level). For
        // `precheck.run` / `verify.run` there are none to store: the
        // worker returns
        // snapshots INLINE in `details.collections`, and the checks
        // module stores its own evidence from them (raw text is
        // never stored for sensitive commands). Storing worker file
        // refs here would double-store config text.
        let mut refs: Vec<Value> = Vec::new();
        if job.capability != "precheck.run" && job.capability != "verify.run" {
            if let Some(r) = result.get("evidenceRefs").and_then(|v| v.as_array()) {
                refs.extend(r.iter().cloned());
            }
            if let Some(r) = entry.get("evidenceRefs").and_then(|v| v.as_array()) {
                refs.extend(r.iter().cloned());
            }
        }
        // Step 17 release FIX 2: the worker emits the same ref at
        // BOTH levels (result-level `evidenceRefs` AND per-target
        // `capabilityResults[].evidenceRefs`), so the concatenation
        // above holds each ref twice. Dedupe by (filename, sha256)
        // BEFORE the store loop: the second occurrence is skipped
        // entirely — not stored twice, not pushed twice. The
        // guards below (empty filename, separators, `..`, missing
        // file, hash mismatch, size cap) still apply to the first
        // occurrence. The worker protocol is unchanged: the engine
        // tolerates refs at either or both levels.
        let mut seen_refs: std::collections::HashSet<(String, String)> =
            std::collections::HashSet::new();
        refs.retain(|r| {
            let filename = r
                .get("filename")
                .and_then(|f| f.as_str())
                .unwrap_or("")
                .to_string();
            let sha = r
                .get("sha256")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            seen_refs.insert((filename, sha))
        });
        let mut target_evidence: Vec<String> = Vec::new();
        for r in &refs {
            let kind = r.get("kind").and_then(|k| k.as_str()).unwrap_or("output");
            let filename = r.get("filename").and_then(|f| f.as_str()).unwrap_or("");
            let expected_sha = r.get("sha256").and_then(|s| s.as_str()).unwrap_or("");
            if filename.is_empty()
                || filename.contains('/')
                || filename.contains('\\')
                || filename.contains("..")
            {
                continue;
            }
            let path = buffer_dir.join(filename);
            let bytes = match std::fs::read(&path) {
                Ok(b) => b,
                Err(_) => continue,
            };
            if crypto::sha256_hex(&String::from_utf8_lossy(&bytes)) != expected_sha {
                // Evidence that does not match its hash is not
                // evidence: the target fails (protocol-response).
                job_failed = true;
                if first_failure.is_none() {
                    first_failure = Some((
                        "protocol-response".to_string(),
                        "EVIDENCE_HASH_MISMATCH".to_string(),
                    ));
                }
                continue;
            }
            total_evidence_bytes += bytes.len() as u64;
            if total_evidence_bytes > MAX_EVIDENCE_BYTES_PER_JOB {
                job_failed = true;
                if first_failure.is_none() {
                    first_failure = Some((
                        "protocol-response".to_string(),
                        "EVIDENCE_TOO_LARGE".to_string(),
                    ));
                }
                continue;
            }
            let meta = store_evidence(
                engine,
                actor,
                "ci",
                &t.ci_id,
                Some(&job.id),
                kind,
                &bytes,
                "internal",
                "standard",
                Some(&t.credential_value),
            )?;
            if job.capability == "config.backup" && kind == "backup" && backup_evidence_id.is_none()
            {
                backup_evidence_id = Some(meta.clone());
            }
            // FIX 2 (defense in depth): two different refs can still
            // resolve to the same stored id — same bytes under a
            // different filename map to the same (sha256, kind,
            // record_id) row — so each list holds an id at most
            // once per target, and at most once per job.
            if !target_evidence.contains(&meta) {
                target_evidence.push(meta.clone());
            }
            if !evidence_ids.contains(&meta) {
                evidence_ids.push(meta);
            }
        }
        // inventory.collect writes platform facts (source:
        // inventory.collect) and emits the facts event. The stored
        // facts are the normalized three-layer object; the flat
        // device_platform_facts row carries the common identity
        // (platform / os_version / model / serial_number). This only
        // runs for completed targets — a target failed closed above
        // for missing facts never reaches here, so a failed
        // collection never overwrites the last known-good facts.
        if job.capability == "inventory.collect" && status == "completed" {
            if let Some(facts) = normalized_facts.as_ref().and_then(|f| f.as_object()) {
                let platform = facts
                    .get("platform")
                    .and_then(|p| p.as_str())
                    .unwrap_or("unknown");
                let common = facts.get("common").and_then(|c| c.as_object());
                let version = common
                    .and_then(|c| c.get("os_version"))
                    .and_then(|p| p.as_str())
                    .unwrap_or("");
                let model = common
                    .and_then(|c| c.get("model"))
                    .and_then(|p| p.as_str())
                    .unwrap_or("");
                let serial = common
                    .and_then(|c| c.get("serial_number"))
                    .and_then(|p| p.as_str())
                    .unwrap_or("");
                let now = now_str();
                let platform_o = platform.to_string();
                let version_o = if version.is_empty() {
                    None
                } else {
                    Some(version.to_string())
                };
                let model_o = if model.is_empty() {
                    None
                } else {
                    Some(model.to_string())
                };
                let serial_o = if serial.is_empty() {
                    None
                } else {
                    Some(serial.to_string())
                };
                let actor_o = actor.clone();
                let ci_o = t.ci_id.clone();
                in_tx(engine, |engine| {
                    engine
                        .conn
                        .execute(
                            "INSERT INTO device_platform_facts(ci_id, platform, platform_version, model, serial_from_device, source, collected_at, confidence, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 'inventory.collect', ?6, 'single-source', ?7, ?6) ON CONFLICT(ci_id) DO UPDATE SET platform = excluded.platform, platform_version = excluded.platform_version, model = excluded.model, serial_from_device = excluded.serial_from_device, source = 'inventory.collect', collected_at = excluded.collected_at, confidence = 'single-source', updated_by = excluded.updated_by, updated_at = excluded.updated_at",
                            params![ci_o, platform_o, version_o, model_o, serial_o, now, actor_o.username],
                        )
                        .map_err(ApiError::from)?;
                    emit_relay_event(
                        &engine.conn,
                        CMDB_PLATFORM_FACTS_UPDATED,
                        "ci",
                        &ci_o,
                        &ci_o,
                        &actor_o,
                        json!({"ciId": ci_o, "platform": platform_o, "source": "inventory.collect"}),
                    )?;
                    Ok(())
                })?;
            }
        }
        // Authentication failures suspend the endpoint's credential
        // after 3 consecutive failures (Relay Design §9); a success
        // resets the counter.
        let cred_id = t.credential_id.clone();
        if failure_kind.as_deref() == Some("authentication") {
            let actor_o = actor.clone();
            let ci_o = t.ci_id.clone();
            in_tx(engine, |engine| {
                engine
                    .conn
                    .execute(
                        "UPDATE device_credentials SET auth_failures = auth_failures + 1, updated_at = ?1 WHERE id = ?2",
                        params![now_str(), cred_id],
                    )
                    .map_err(ApiError::from)?;
                let failures: i64 = engine
                    .conn
                    .query_row(
                        "SELECT auth_failures FROM device_credentials WHERE id = ?1",
                        params![cred_id],
                        |r| r.get(0),
                    )
                    .map_err(ApiError::from)?;
                if failures >= AUTH_FAILURE_SUSPEND_THRESHOLD {
                    engine
                        .conn
                        .execute(
                            "UPDATE device_credentials SET state = 'suspended', updated_at = ?1 WHERE id = ?2",
                            params![now_str(), cred_id],
                        )
                        .map_err(ApiError::from)?;
                    emit_relay_event(
                        &engine.conn,
                        CMDB_CREDENTIAL_SUSPENDED,
                        "ci",
                        &ci_o,
                        &ci_o,
                        &actor_o,
                        json!({"ciId": ci_o, "credentialId": cred_id, "state": "suspended"}),
                    )?;
                    audit_row(
                        &engine.conn,
                        &actor_o.username,
                        "relay.credential.suspended",
                        &cred_id,
                        "success",
                        &format!("device credential suspended after {failures} consecutive authentication failures"),
                    )?;
                }
                Ok(())
            })?;
        } else if status == "completed" {
            let _ = engine.conn.execute(
                "UPDATE device_credentials SET auth_failures = 0, last_used_at = ?1 WHERE id = ?2",
                params![now_str(), cred_id],
            );
        }
        // A host-key mismatch is a security signal, recorded as
        // connectivity with the distinct code — and its own event.
        if failure_code.as_deref() == Some("HOST_KEY_MISMATCH") {
            let actor_o = actor.clone();
            let ep_o = t.endpoint_id.clone();
            let job_o = job.clone_for_event();
            in_tx(engine, |engine| {
                emit_relay_event(
                    &engine.conn,
                    RELAY_HOST_KEY_MISMATCH,
                    "endpoint",
                    &ep_o,
                    &ep_o,
                    &actor_o,
                    json!({"endpointId": ep_o, "failureCode": "HOST_KEY_MISMATCH", "jobId": job_o.id}),
                )?;
                Ok(())
            })?;
        }
        let mut outcome = json!({
            "ciId": t.ci_id,
            "status": status,
            "failureKind": failure_kind,
            "failureCode": failure_code,
            "summary": entry.get("summary").cloned().unwrap_or(Value::Null),
            "evidenceIds": target_evidence,
            "facts": normalized_facts.clone().unwrap_or(Value::Null),
        });
        // Step 17 `precheck.run` / verify loop `verify.run`: pass
        // the worker's per-(check, command) collections through to
        // the checks module, with raw text stripped for sensitive
        // commands and `parseDebug` kept only for the Test Lab
        // phase (defense in depth — the worker already omits both
        // where they do not belong).
        if job.capability == "precheck.run" || job.capability == "verify.run" {
            if let Some(details) = entry.get("details") {
                outcome["details"] =
                    sanitize_check_details(details, job.step_ref.as_deref() == Some("test"));
            }
        } else if job.capability == "config.fetch" || job.capability == "config.backup"
            || job.capability == "config.apply" {
            // config.apply details are typed ops + rendered lines +
            // backup hash + applied/outcome flags (no raw config,
            // no secrets); #82 spine relay-apply needs outcome to
            // tell unknown from failed.
            // Config jobs: the worker's details are hashes, flags,
            // the backup filename and the device's own backup
            // confirmation — no raw config text, no secrets — so
            // they pass through unchanged, making the backup
            // traceable via the API. (Found by the #17 live test:
            // the FortiOS deviceBackupFile +
            // deviceBackupConfirmation were computed by the worker
            // but silently dropped here — for every platform, not
            // just fortios — so relay.job.get could never show them.)
            // Inventory details are NOT passed through: they are
            // the facts object, already surfaced as `facts`.
            if let Some(details) = entry.get("details") {
                outcome["details"] = details.clone();
            }
        }
        target_outcomes.push(outcome);
    }
    let (job_status, fk, fc) = if job_failed {
        let (k, c) =
            first_failure.unwrap_or(("protocol-response".to_string(), "UNKNOWN".to_string()));
        ("failed", Some(k), Some(c))
    } else {
        ("completed", None, None)
    };
    let mut result_doc = json!({"targets": target_outcomes});
    // The job-level rejection object (§3.6) — present only when
    // the first failing target was a rejection.
    if let Some(rej) = job_rejection {
        result_doc["rejection"] = rej;
    }
    if let Some(b) = backup_evidence_id {
        result_doc["backupEvidenceId"] = json!(b);
    }
    finish_job(
        engine,
        actor,
        job,
        job_status,
        fk.as_deref(),
        fc.as_deref(),
        &result_doc,
        &evidence_ids,
        targets,
        buffer_dir,
    )
}

/// Close a job out: record the outcome (failed/completed), emit
/// the outcome event, then evaluated + closed + lease revocation,
/// and signal a waiting workflow instance. `targets` is unused
/// here except for signature symmetry with `evaluate_result`.
#[allow(clippy::too_many_arguments)]
fn finish_job(
    engine: &Engine,
    actor: &SessionCtx,
    job: &JobRow,
    job_status: &str,
    failure_kind: Option<&str>,
    failure_code: Option<&str>,
    result_doc: &Value,
    evidence_ids: &[String],
    _targets: &[ResolvedTarget],
    _buffer_dir: &Path,
) -> Result<JobRow, ApiError> {
    let result_str = result_doc.to_string();
    let evidence_str = serde_json::to_string(evidence_ids).unwrap_or_default();
    let outcome_event = if job_status == "failed" {
        RELAY_JOB_FAILED
    } else {
        RELAY_JOB_COMPLETED
    };
    let job_o = job.clone_for_event();
    let actor_o = actor.clone();
    let fk_o = failure_kind.map(|s| s.to_string());
    let fc_o = failure_code.map(|s| s.to_string());
    in_tx(engine, |engine| {
        transition_job(
            &engine.conn,
            &job_o,
            job_status,
            &actor_o,
            outcome_event,
            json!({"jobId": job_o.id, "capability": job_o.capability, "ciId": job_o.ci_id, "groupId": job_o.group_id, "failureKind": fk_o, "failureCode": fc_o}),
            fk_o.as_deref(),
            fc_o.as_deref(),
            Some(&result_str),
            Some(&evidence_str),
            false,
        )?;
        transition_job(
            &engine.conn,
            &job_o,
            "evaluated",
            &actor_o,
            RELAY_JOB_EVALUATED,
            json!({"jobId": job_o.id, "capability": job_o.capability, "ciId": job_o.ci_id, "groupId": job_o.group_id, "failureKind": fk_o, "failureCode": fc_o}),
            None,
            None,
            None,
            None,
            false,
        )?;
        transition_job(
            &engine.conn,
            &job_o,
            "closed",
            &actor_o,
            RELAY_JOB_CLOSED,
            json!({"jobId": job_o.id, "capability": job_o.capability, "ciId": job_o.ci_id, "groupId": job_o.group_id}),
            None,
            None,
            None,
            None,
            true,
        )?;
        revoke_lease(&engine.conn, &job_o, &actor_o)?;
        Ok(())
    })?;
    let finished = load_job(&engine.conn, &job.id)?.ok_or_else(|| {
        ApiError::unknown(format!("relay job {} vanished after evaluation", job.id))
    })?;
    if let Some(instance_id) = &job.workflow_instance_id {
        let _ = signal_workflow_instance(engine, instance_id, &finished);
    }
    Ok(finished)
}

/// Terminal path for jobs that never got a result (expired /
/// timed_out): mark terminal, emit the terminal event + lease
/// revocation, signal the workflow instance. No evaluation —
// Core never saw a result to evaluate.
fn terminate_without_result(
    engine: &Engine,
    actor: &SessionCtx,
    job: &JobRow,
    terminal_status: &str,
    event_type: &str,
    failure_kind: Option<&str>,
    failure_code: Option<&str>,
) -> Result<JobRow, ApiError> {
    let job_o = job.clone_for_event();
    let actor_o = actor.clone();
    let fk_o = failure_kind.map(|s| s.to_string());
    let fc_o = failure_code.map(|s| s.to_string());
    in_tx(engine, |engine| {
        transition_job(
            &engine.conn,
            &job_o,
            terminal_status,
            &actor_o,
            event_type,
            json!({"jobId": job_o.id, "capability": job_o.capability, "ciId": job_o.ci_id, "groupId": job_o.group_id, "failureKind": fk_o, "failureCode": fc_o}),
            fk_o.as_deref(),
            fc_o.as_deref(),
            None,
            None,
            true,
        )?;
        revoke_lease(&engine.conn, &job_o, &actor_o)?;
        Ok(())
    })?;
    let finished = load_job(&engine.conn, &job.id)?.ok_or_else(|| {
        ApiError::unknown(format!("relay job {} vanished after termination", job.id))
    })?;
    if let Some(instance_id) = &job.workflow_instance_id {
        let _ = signal_workflow_instance(engine, instance_id, &finished);
    }
    Ok(finished)
}

impl JobRow {
    /// Cheap clone of the fields transition helpers need (the row
    /// is re-loaded after each transaction anyway).
    fn clone_for_event(&self) -> JobRow {
        JobRow {
            id: self.id.clone(),
            idempotency_key: self.idempotency_key.clone(),
            capability: self.capability.clone(),
            ci_id: self.ci_id.clone(),
            target_ci_ids_json: self.target_ci_ids_json.clone(),
            group_id: self.group_id.clone(),
            relay_id: self.relay_id.clone(),
            change_id: self.change_id.clone(),
            workflow_instance_id: self.workflow_instance_id.clone(),
            step_ref: self.step_ref.clone(),
            status: self.status.clone(),
            phase: self.phase.clone(),
            nonce: self.nonce.clone(),
            expires_at: self.expires_at.clone(),
            failure_kind: self.failure_kind.clone(),
            failure_code: self.failure_code.clone(),
            result_json: self.result_json.clone(),
            evidence_ids_json: self.evidence_ids_json.clone(),
            credential_id: self.credential_id.clone(),
            authorized_by: self.authorized_by.clone(),
            created_by: self.created_by.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
            started_at: self.started_at.clone(),
            finished_at: self.finished_at.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// Job submission core (D5)
// ---------------------------------------------------------------------------

/// The full `relay.job.submit` flow, shared by the JSON-RPC method
/// (Admin, `relay:submit`) and the workflow step action (delegated
/// executor). Refusals create NO job row (a refused dispatch is
/// audited, not stored as a job — Relay Design §6 `created`).
pub(crate) fn submit_job_inner(
    engine: &Engine,
    actor: &SessionCtx,
    req: SubmitRequest,
) -> Result<Value, ApiError> {
    // 1. Capability: read-only capabilities only. Step 17 adds
    // `precheck.run`; the verify loop (#1, D-V4) adds `verify.run`
    // on the same envelope/delegation/limits (collect + parse in
    // the worker, judgement engine-side). `config.diff` stays OUT
    // (it needs a plan); `relay.device.compareBaseline` is the
    // read-only baseline-compare instead (D6).
    // #86: config.apply is the one mutating Relay capability.
    // Gates, all fail-closed before any job row: transport flag
    // relayConfigApply enabled (default off) + kill switch off,
    // typed-ops payload present, planRef present, single target,
    // real mode requires canary. Shadow never mutates (worker).
    if req.capability == "config.apply" {
        crate::transport::gate(engine, "relayConfigApply")
            .map_err(|m| ApiError::unsupported(format!("UNSUPPORTED_CAPABILITY: {m}")))?;
        let apply = req.apply.as_ref().ok_or_else(|| ApiError::validation(
            "config.apply needs apply {mode:shadow|real, canary, ops:[typed ops]}"))?;
        let mode = apply.get("mode").and_then(|v| v.as_str()).unwrap_or_default();
        if !matches!(mode, "shadow" | "real") {
            return Err(ApiError::validation("apply.mode must be shadow|real"));
        }
        if mode == "real" && apply.get("canary").and_then(|v| v.as_bool()) != Some(true) {
            return Err(ApiError::validation(
                "real config.apply requires canary:true (bounded single-device cohort)"));
        }
        let ops = apply.get("ops").and_then(|v| v.as_array())
            .filter(|o| !o.is_empty() && o.len() <= 20)
            .ok_or_else(|| ApiError::validation("apply.ops must be 1..20 typed ops"))?;
        for op in ops {
            let kind = op.get("op").and_then(|v| v.as_str()).unwrap_or_default();
            // Mirror worker apply_ops grammar exactly (field names
            // included: set_hostname takes `name`, not `hostname`).
            // A mismatch previously passed here, was refused by the
            // worker pre-contact, and surfaced as
            // MISSING_TARGET_RESULT instead of a named validation error.
            let fields: Vec<&str> = op.as_object().map(|o| o.keys().map(|k| k.as_str()).collect()).unwrap_or_default();
            let want: &[&str] = match kind {
                "set_hostname" => &["op", "name"],
                "set_interface_description" => &["op", "interface", "description"],
                "set_ntp_server" => &["op", "address"],
                "add_vlan" | "remove_vlan" => &["op", "vlanId", "name", "gateway"],
                _ => return Err(ApiError::validation(format!(
                    "unknown typed op '{kind}'; arbitrary CLI is refused"))),
            };
            if fields.len() != want.len() || !want.iter().all(|w| fields.contains(w)) {
                return Err(ApiError::validation(format!(
                    "typed op '{kind}' needs exactly fields {want:?} (got {fields:?})")));
            }
        }
        if req.plan_ref.as_deref().unwrap_or_default().is_empty() {
            return Err(ApiError::validation(
                "config.apply needs planRef (approved plan/changeset id)"));
        }
        if req.target_ci_ids.len() != 1 {
            return Err(ApiError::validation(
                "config.apply is single-target only (canary cohort bound)"));
        }
    } else if req.apply.is_some() {
        return Err(ApiError::validation("apply payload is config.apply only"));
    }
    if req.capability != "config.apply"
        && !READ_ONLY_CAPABILITIES.contains(&req.capability.as_str()) {
        let reason = if req.capability == "config.diff" {
            "config.diff is out of scope (it needs a plan); use relay.device.compareBaseline for a read-only baseline comparison instead"
        } else if [
            "config.apply",
            "config.rollback",
            "config.dryrun",
            "plan.render",
            "interface.status",
        ]
        .contains(&req.capability.as_str())
        {
            "this capability is not dispatched (the engine dispatches inventory.collect, config.fetch, config.backup, precheck.run, verify.run — read-only, lab-only)"
        } else {
            "unknown capability (the engine dispatches inventory.collect, config.fetch, config.backup, precheck.run, verify.run only)"
        };
        return Err(ApiError::unsupported(format!(
            "UNSUPPORTED_CAPABILITY: {}",
            reason
        )));
    }
    // 1b. V6: `parseDebug` is Test Lab only (`checks.pack.test`,
    // phase `test` over `precheck.run`). Any other capability —
    // notably a production `verify.run` — carrying it is refused
    // before a job row exists, never silently honoured or dropped.
    if req.parse_debug && req.capability != "precheck.run" {
        return Err(ApiError::validation(format!(
            "parseDebug is Test Lab only (checks.pack.test); capability '{}' must not request it",
            req.capability
        )));
    }
    // 2. Targets: 1..=20, de-duplicated, order preserved.
    let mut targets: Vec<String> = Vec::new();
    for ci in &req.target_ci_ids {
        if !targets.contains(ci) {
            targets.push(ci.clone());
        }
    }
    if targets.is_empty() {
        return Err(ApiError::validation(
            "relay.job.submit needs at least one target CI (ciId or targetCiIds)",
        ));
    }
    if targets.len() > MAX_TARGETS_PER_JOB {
        return Err(ApiError::validation(format!(
            "OVER_LIMIT: relay.job.submit accepts at most {MAX_TARGETS_PER_JOB} targets per job (got {})",
            targets.len()
        )));
    }
    // 3. Lab-only allow-list: every target CI must belong to a
    // Relay Group, the group must be active and lab_only=1, and
    // all targets must share one group (one job, one group).
    let mut group_id: Option<String> = None;
    for ci in &targets {
        let lifecycle = ci_lifecycle(&engine.conn, ci)?;
        match lifecycle.as_deref() {
            None => {
                return Err(ApiError::validation(format!(
                    "relay target CI '{ci}' does not exist"
                )));
            }
            Some("decommissioned") => {
                return Err(ApiError::validation(format!(
                    "relay target CI '{ci}' is decommissioned and cannot receive jobs"
                )));
            }
            _ => {}
        }
        let g = group_for_ci(&engine.conn, ci)?.ok_or_else(|| {
            ApiError::validation(format!(
                "NO_RELAY_GROUP: relay target CI '{ci}' belongs to no Relay Group (assign it with relay.group.addMember first); a CI in no group cannot receive Relay jobs (fail closed)"
            ))
        })?;
        let (gid, rollout_stage, lab_only) = g;
        if lab_only != 1 {
            return Err(ApiError::validation(format!(
                "NOT_LAB_GROUP: relay target CI '{ci}' is in Relay Group '{gid}', which is not lab-only (lab_only=0); Step 16 is lab-only and production devices are out of scope — never a target"
            )));
        }
        if !["canary", "site", "region"].contains(&rollout_stage.as_str()) {
            return Err(ApiError::validation(format!(
                "Relay Group '{gid}' has an unknown rollout_stage '{rollout_stage}' (canary/site/region required)"
            )));
        }
        match &group_id {
            None => group_id = Some(gid),
            Some(g) if *g == gid => {}
            Some(_) => {
                return Err(ApiError::validation(
                    "relay.job.submit targets must all belong to one Relay Group (one job, one group)",
                ));
            }
        }
    }
    let group_id = group_id.unwrap();
    if let Some(want) = &req.group_id {
        if *want != group_id {
            return Err(ApiError::validation(format!(
                "relay.job.submit groupId '{want}' does not match the targets' Relay Group '{group_id}'"
            )));
        }
    }
    let (group_state, _, _) = group_state(&engine.conn, &group_id)?
        .ok_or_else(|| ApiError::validation(format!("Relay Group '{group_id}' does not exist")))?;
    if group_state != "active" {
        return Err(ApiError::validation(format!(
            "Relay Group '{group_id}' is '{group_state}', not active; jobs are refused until it is active"
        )));
    }
    // 4. Per-group concurrency: 5 jobs in flight at most.
    let in_flight: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM relay_jobs WHERE group_id = ?1 AND status IN ('created','validated','dispatched','acknowledged','running','evaluated')",
            params![group_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if in_flight >= MAX_CONCURRENT_JOBS_PER_GROUP {
        return Err(ApiError::validation(format!(
            "GROUP_CONCURRENCY_LIMIT: Relay Group '{group_id}' already has {in_flight} jobs in flight (max {MAX_CONCURRENT_JOBS_PER_GROUP})"
        )));
    }
    // 5. Change state (direct calls with a changeId; the workflow
    // path already validated this, and re-validating here is
    // defense in depth — read-only).
    if let Some(change_id) = &req.change_id {
        validate_change_state_direct(engine, change_id)?;
    }
    // 6. Expiry: default now + the 10 min wall-clock.
    let expires_at = match &req.expires_at {
        Some(e) => e.clone(),
        None => {
            let exp = chrono::Utc::now() + chrono::Duration::seconds(JOB_WALL_CLOCK_SECS as i64);
            exp.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        }
    };
    if let Some(exp) = parse_rfc3339(&expires_at) {
        if chrono::Utc::now() > exp {
            return Err(ApiError::validation(
                "relay.job.submit refused: expiresAt is already past (a job dispatched after its expiry is refused)",
            ));
        }
    } else {
        return Err(ApiError::validation(
            "relay.job.submit needs expiresAt as an RFC 3339 timestamp",
        ));
    }
    // 7. Idempotency: a redelivered dispatch with the same key
    // returns the existing job instead of creating a second one.
    let idempotency_key = match &req.idempotency_key {
        Some(k) if !k.is_empty() => k.clone(),
        _ => match &req.change_id {
            Some(change_id) => {
                let n: i64 = engine
                    .conn
                    .query_row(
                        "SELECT COUNT(*) FROM relay_jobs WHERE change_id = ?1",
                        params![change_id],
                        |r| r.get(0),
                    )
                    .map_err(ApiError::from)?;
                format!("chg:{change_id}:execute:{}", n + 1)
            }
            None => format!("manual:{}", crypto::new_uuid()),
        },
    };
    if let Some(existing) = load_job_by_idempotency(&engine.conn, &idempotency_key)? {
        return Ok(job_json(&existing));
    }
    // 8. Resolve every target (endpoint + credential + platform
    // facts). Any refusal here creates no job row.
    let mut resolved: Vec<ResolvedTarget> = Vec::new();
    for ci in &targets {
        resolved.push(resolve_target(
            engine,
            ci,
            &req.capability,
            req.endpoint_id.as_deref(),
            req.platform_hint.as_deref(),
        )?);
    }
    // 9. Runtime readiness BEFORE creating the row: while the
    // worker is down, submit refuses — never a queued job that
    // looks dispatched.
    // 9b. Per-platform validation against the worker's advertised
    // capabilities (issue #17, plan §5.2 + review finding 3): the
    // (platform, capability) must be in the running worker's
    // validated advertisement for THIS launch. Refusal is
    // UNSUPPORTED_CAPABILITY naming platform + capability, BEFORE
    // any job row is created (fail-closed). No advertisement at
    // all — e.g. an older worker build that never advertises — fails
    // closed with a clear error, never assumes support. The
    // worker-side envelope check 5 stays authoritative per job
    // (defense in depth).
    {
        let mut sup = match engine.relay.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        sup.ensure_ready(engine)?;
        match sup.advertised_capabilities() {
            None => {
                return Err(ApiError::unsupported(
                    "UNSUPPORTED_CAPABILITY: the relay worker has not advertised its capabilities (older worker build, or no heartbeat payload yet); relay.job.submit refuses rather than assuming support — restart the worker with a build that advertises capabilities",
                ));
            }
            Some(ad) => {
                for target in &resolved {
                    if !ad.supports(&target.platform, &req.capability) {
                        return Err(ApiError::unsupported(format!(
                            "UNSUPPORTED_CAPABILITY: capability '{}' is not supported on platform '{}' by the running relay worker (worker version {})",
                            req.capability,
                            target.platform,
                            ad.worker_version.as_deref().unwrap_or("unknown"),
                        )));
                    }
                }
            }
        }
    }
    // 10. Create the job (status created) + job.created event.
    let job_id = new_id("job");
    let nonce_bytes: [u8; 16] = rand::rng().random();
    let nonce = data_encoding::HEXLOWER.encode(&nonce_bytes);
    let now = now_str();
    let target_json = serde_json::to_string(&targets).unwrap_or_default();
    let actor_o = actor.clone();
    let job_id_o = job_id.clone();
    let key_o = idempotency_key.clone();
    let cap_o = req.capability.clone();
    let ci_o = targets[0].clone();
    let group_o = group_id.clone();
    let change_o = req.change_id.clone();
    let instance_o = req.workflow_instance_id.clone();
    let step_o = req.step_ref.clone();
    let logical_op_o = req.logical_operation_id.clone();
    let nonce_o = nonce.clone();
    let expires_o = expires_at.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO relay_jobs(id, idempotency_key, capability, ci_id, target_ci_ids_json, group_id, change_id, workflow_instance_id, step_ref, logical_operation_id, status, nonce, expires_at, credential_id, authorized_by, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'created', ?11, ?12, ?13, ?14, ?15, ?16, ?16)",
                params![job_id_o, key_o, cap_o, ci_o, target_json, group_o, change_o, instance_o, step_o, logical_op_o, nonce_o, expires_o, resolved[0].credential_id, actor_o.username.clone(), actor_o.username, now]
            )
            .map_err(ApiError::from)?;
        // Existence check: the job must be readable back in the
        // same transaction (the row is used for the event below).
        load_job(&engine.conn, &job_id_o)?
            .ok_or_else(|| ApiError::unknown("relay job vanished after insert"))?;
        emit_relay_event(
            &engine.conn,
            RELAY_JOB_CREATED,
            "relay_job",
            &job_id_o,
            &job_id_o,
            &actor_o,
            json!({"jobId": job_id_o, "capability": cap_o, "ciId": ci_o, "groupId": group_o, "changeId": change_o}),
        )?;
        audit_row(
            &engine.conn,
            &actor_o.username,
            "relay.job.submit",
            &job_id_o,
            "success",
            &format!(
                "relay job created (capability {cap_o}, {} targets)",
                targets.len()
            ),
        )?;
        Ok(())
    })?;
    let job = load_job(&engine.conn, &job_id)?
        .ok_or_else(|| ApiError::unknown("relay job vanished after insert"))?;
    // 11. Envelope validation (Core side) + credential-lease
    // issuance: the per-job credential handoff starts here and
    // ends when the job reaches a terminal state.
    let actor_c = actor.clone();
    let job_c = job.clone_for_event();
    in_tx(engine, |engine| {
        transition_job(
            &engine.conn,
            &job_c,
            "validated",
            &actor_c,
            RELAY_JOB_VALIDATED,
            json!({"jobId": job_c.id, "capability": job_c.capability, "ciId": job_c.ci_id, "groupId": job_c.group_id}),
            None,
            None,
            None,
            None,
            false,
        )?;
        emit_relay_event(
            &engine.conn,
            RELAY_JOB_LEASE_ISSUED,
            "relay_job",
            &job_c.id,
            &job_c.id,
            &actor_c,
            json!({"jobId": job_c.id, "capability": job_c.capability, "ciId": job_c.ci_id, "groupId": job_c.group_id}),
        )?;
        Ok(())
    })?;
    let job = load_job(&engine.conn, &job_id)?
        .ok_or_else(|| ApiError::unknown("relay job vanished after validation"))?;
    // 12. Dispatch: one envelope per target, sequentially, under
    // a single 10 min wall-clock. The supervisor lock is held for
    // the whole dispatch (the engine is single-threaded; no other
    // caller can interleave).
    let buffer_dir = engine.data_dir.join("evidence-buffer").join(&job.id);
    let _ = std::fs::create_dir_all(&buffer_dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&buffer_dir, std::fs::Permissions::from_mode(0o700));
    }
    let actor_d = actor.clone();
    let job_d = job.clone_for_event();
    in_tx(engine, |engine| {
        transition_job(
            &engine.conn,
            &job_d,
            "dispatched",
            &actor_d,
            RELAY_JOB_DISPATCHED,
            json!({"jobId": job_d.id, "capability": job_d.capability, "ciId": job_d.ci_id, "groupId": job_d.group_id}),
            None,
            None,
            None,
            None,
            false,
        )
    })?;
    let deadline = Instant::now() + Duration::from_secs(JOB_WALL_CLOCK_SECS);
    let key = {
        let sup = match engine.relay.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        match sup.signing_key() {
            Some(k) => k,
            None => {
                // ensure_ready succeeded but the worker is gone:
                // expire the job rather than dispatching nowhere.
                let finished = terminate_without_result(
                    engine,
                    actor,
                    &job,
                    "expired",
                    RELAY_JOB_EXPIRED,
                    Some("protocol-response"),
                    Some("WORKER_GONE"),
                )?;
                let _ = std::fs::remove_dir_all(&buffer_dir);
                return Ok(job_json(&finished));
            }
        }
    };
    let mut combined_results: Vec<Value> = Vec::new();
    let mut combined_refs: Vec<Value> = Vec::new();
    // Per-target rejections (issue #16, plan §6.1): ciId -> the
    // whole verified result for that dispatch + whether it
    // answered a re-dispatch. The full result is preserved (not
    // just reason/details) so `evaluate_result` can run the
    // eleven-rule `validate_rejection` on it.
    let mut combined_rejections: serde_json::Map<String, Value> = serde_json::Map::new();
    let mut outcome: Option<JobRunOutcome> = None;
    for target in &resolved {
        // One fresh dispatchId per target dispatch (issue #16,
        // plan §3.4): the nonce is per-job and cannot distinguish
        // target attempts, so the dispatchId is the per-attempt
        // key.
        let dispatch_id = crypto::new_uuid();
        let line = build_job_message(
            &job,
            target,
            key.as_slice(),
            buffer_dir.to_str().unwrap_or(""),
            req.plan_ref.as_deref(),
            req.precheck.as_ref(),
            req.parse_debug,
            &dispatch_id,
            req.apply.as_ref(),
        );
        let job_id_c = job.id.clone();
        let actor_c = actor.clone();
        let mut acked_once = false;
        let mut on_ack = || {
            if acked_once {
                return;
            }
            acked_once = true;
            if let Ok(Some(j)) = load_job(&engine.conn, &job_id_c) {
                if j.status == "dispatched" {
                    let _ = in_tx(engine, |engine| {
                        transition_job(
                            &engine.conn,
                            &j,
                            "acknowledged",
                            &actor_c,
                            RELAY_JOB_ACKNOWLEDGED,
                            json!({"jobId": j.id, "capability": j.capability, "ciId": j.ci_id, "groupId": j.group_id}),
                            None,
                            None,
                            None,
                            None,
                            false,
                        )
                    });
                }
            }
        };
        let job_id_p = job.id.clone();
        let actor_p = actor.clone();
        let mut started_once = false;
        let mut on_progress = |phase: &str| {
            if !started_once {
                started_once = true;
                if let Ok(Some(j)) = load_job(&engine.conn, &job_id_p) {
                    if j.status == "acknowledged" {
                        let _ = in_tx(engine, |engine| {
                            transition_job(
                                &engine.conn,
                                &j,
                                "running",
                                &actor_p,
                                RELAY_JOB_STARTED,
                                json!({"jobId": j.id, "capability": j.capability, "ciId": j.ci_id, "groupId": j.group_id, "phase": phase}),
                                None,
                                None,
                                None,
                                None,
                                false,
                            )
                        });
                    }
                }
            }
            let _ = engine.conn.execute(
                "UPDATE relay_jobs SET phase = ?1, updated_at = ?2 WHERE id = ?3",
                params![phase, now_str(), job_id_p],
            );
        };
        let run = {
            let mut sup = match engine.relay.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            sup.run_job(
                engine,
                &line,
                &job.id,
                &dispatch_id,
                deadline,
                &mut on_ack,
                &mut on_progress,
            )
        };
        match run {
            JobRunOutcome::Result {
                result,
                redispatched,
            } => {
                // A top-level worker rejection is preserved here,
                // per target, for `evaluate_result`'s rejected
                // branch (§6.1) — this is loss point 1 of issue
                // #16. The loop does NOT short-circuit on a
                // rejection: a platform-A rejection says nothing
                // about platform-B, so the remaining targets are
                // still dispatched.
                if result.get("status").and_then(|s| s.as_str()) == Some("rejected") {
                    combined_rejections.insert(
                        target.ci_id.clone(),
                        json!({"result": result, "redispatched": redispatched}),
                    );
                }
                if let Some(arr) = result.get("capabilityResults").and_then(|v| v.as_array()) {
                    combined_results.extend(arr.iter().cloned());
                }
                if let Some(arr) = result.get("evidenceRefs").and_then(|v| v.as_array()) {
                    combined_refs.extend(arr.iter().cloned());
                }
            }
            other => {
                outcome = Some(other);
                break;
            }
        }
    }
    let job = load_job(&engine.conn, &job.id)?
        .ok_or_else(|| ApiError::unknown("relay job vanished after dispatch"))?;
    let finished = match outcome {
        None => {
            // Every target answered: mark running if the worker
            // never sent progress (the started event still fires),
            // then evaluate.
            if job.status == "acknowledged" {
                let job_m = job.clone_for_event();
                let actor_m = actor.clone();
                let _ = in_tx(engine, |engine| {
                    transition_job(
                        &engine.conn,
                        &job_m,
                        "running",
                        &actor_m,
                        RELAY_JOB_STARTED,
                        json!({"jobId": job_m.id, "capability": job_m.capability, "ciId": job_m.ci_id, "groupId": job_m.group_id}),
                        None,
                        None,
                        None,
                        None,
                        false,
                    )
                });
            }
            let combined = json!({
                "capabilityResults": combined_results,
                "evidenceRefs": combined_refs,
                "rejections": combined_rejections,
            });
            let job_e = load_job(&engine.conn, &job.id)?
                .ok_or_else(|| ApiError::unknown("relay job vanished before evaluation"))?;
            evaluate_result(engine, actor, &job_e, &resolved, &combined, &buffer_dir)?
        }
        Some(JobRunOutcome::AckTimeout) => terminate_without_result(
            engine,
            actor,
            &job,
            "expired",
            RELAY_JOB_EXPIRED,
            Some("protocol-response"),
            Some("ACK_TIMEOUT"),
        )?,
        Some(JobRunOutcome::WorkerDied) => terminate_without_result(
            engine,
            actor,
            &job,
            "expired",
            RELAY_JOB_EXPIRED,
            Some("protocol-response"),
            Some("WORKER_DIED"),
        )?,
        Some(JobRunOutcome::TimedOut) => terminate_without_result(
            engine,
            actor,
            &job,
            "timed_out",
            RELAY_JOB_TIMED_OUT,
            Some("protocol-response"),
            Some("JOB_TIMEOUT"),
        )?,
        Some(JobRunOutcome::Malformed(reason)) => {
            let result_doc = json!({"targets": [], "malformed": reason});
            finish_job(
                engine,
                actor,
                &job,
                "failed",
                Some("protocol-response"),
                Some("MALFORMED_RESULT"),
                &result_doc,
                &[],
                &resolved,
                &buffer_dir,
            )?
        }
        Some(JobRunOutcome::Result { .. }) => unreachable!(),
    };
    // The worker's per-job evidence buffer is Core's to clean up:
    // evidence that was stored lives in the evidence store now.
    let _ = std::fs::remove_dir_all(&buffer_dir);
    // A top-level worker rejection (status "rejected" in a result)
    // is preserved per target in the dispatch loop's `rejections`
    // map and handled by `evaluate_result`'s rejected branch
    // (issue #16): the job fails with the mapped code, never
    // MISSING_TARGET_RESULT. (The comment that used to stand here
    // claimed the rejection was handled inside evaluate_result's
    // per-target mapping and never reached evaluation — neither
    // was true.)
    Ok(job_json(&finished))
}

/// The workflow step action `relay.job.submit`: the workflow has
/// already validated the delegation (fail closed) and the change
/// state; this runs the real job under the delegated executor's
/// authority. `params` must name a read-only `capability` and the
/// target CI(s) (`ciId` / `targetCiIds`, or the change's steps'
/// CIs when neither is given).
pub(crate) fn submit_for_workflow(
    engine: &Engine,
    instance: &WorkflowInstance,
    change_id: &str,
    params: &Value,
    executor: &SessionCtx,
    logical_operation_id: Option<&str>,
) -> Result<Value, ApiError> {
    let capability = p_opt_str(params, "capability").unwrap_or("").to_string();
    if capability.is_empty() {
        return Err(ApiError::validation(
            "relay.job.submit step needs a capability in the step params (inventory.collect, config.fetch, config.backup, precheck.run, or verify.run)",
        ));
    }
    let mut target_ci_ids: Vec<String> = Vec::new();
    if let Some(ci) = p_opt_str(params, "ciId") {
        target_ci_ids.push(ci.to_string());
    }
    if let Some(arr) = params.get("targetCiIds").and_then(|v| v.as_array()) {
        for v in arr {
            if let Some(s) = v.as_str() {
                target_ci_ids.push(s.to_string());
            }
        }
    }
    if target_ci_ids.is_empty() {
        // Derive the targets from the change's steps (each step
        // names one CI).
        let mut stmt = engine.conn.prepare(
            "SELECT DISTINCT ci_id FROM itsm_change_steps WHERE change_id = ?1 AND ci_id IS NOT NULL AND ci_id != ''",
        )?;
        let rows = stmt
            .query_map(params![change_id], |r| r.get::<_, String>(0))
            .map_err(ApiError::from)?;
        for row in rows {
            target_ci_ids.push(row.map_err(ApiError::from)?);
        }
        if target_ci_ids.is_empty() {
            return Err(ApiError::validation(format!(
                "relay.job.submit step for change '{change_id}' names no target CI (pass ciId/targetCiIds in the step params, or give the change steps a ciId)"
            )));
        }
    }
    submit_job_inner(
        engine,
        executor,
        SubmitRequest {
            capability,
            target_ci_ids,
            endpoint_id: None,
            group_id: p_opt_str(params, "groupId").map(|s| s.to_string()),
            change_id: Some(change_id.to_string()),
            workflow_instance_id: Some(instance.id.clone()),
            step_ref: p_opt_str(params, "stepRef").map(|s| s.to_string()),
            idempotency_key: p_opt_str(params, "idempotencyKey").map(|s| s.to_string()),
            logical_operation_id: logical_operation_id.map(|s| s.to_string()),
            expires_at: p_opt_str(params, "expiresAt").map(|s| s.to_string()),
            plan_ref: p_opt(params, "planRef"),
            precheck: None,
            parse_debug: false,
            apply: params.get("apply").cloned(),
            platform_hint: p_opt(params, "platformHint"),
        },
    )
}

/// Automation Studio Phase 2 W4: does a relay job exist for this
/// logical operation id? Restart recovery uses it to tell a relay
/// node whose dispatch reached the adapter (job exists → the effect
/// is unknown → `uncertain`) from one killed before dispatch (no
/// job → no effect → `state-check`). The job row is created before
/// the worker is invoked, so absence proves dispatch never happened.
pub(crate) fn job_exists_for_logical_operation(
    conn: &Connection,
    logical_operation_id: &str,
) -> Result<bool, ApiError> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relay_jobs WHERE logical_operation_id = ?1",
            params![logical_operation_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    Ok(n > 0)
}

// ---------------------------------------------------------------------------
// JSON-RPC method layer (Step 16 engine wiring).
//
// Every `rpc_*` function below is one `relay.*` JSON-RPC method: it
// validates the session + permission first (fail-closed), then
// performs the domain write, the event emission and the audit row in
// ONE transaction (the event mandate). Result shapes are the GIVEN
// types in src/shared/ipc.ts — the engine is the authority, so where
// the stored row differs from the GIVEN shape the mapping lives
// here (e.g. the row's `status` is the GIVEN `state`; the row id is
// both GIVEN `id` and `jobId`).
//
// Permission map (migration v18 grants, authoritative):
//   relay:read — health, job get/list, group list/get, node list/get,
//     hostkey list, endpoint list/get, device getPlatformFacts,
//     device listCredentials, platform listCapabilities, compareBaseline
//   relay:manage — group create/addMember/removeMember/suspend/revoke,
//     node register/suspend/revoke, endpoint create/update/retire,
//     device setPlatformFacts/setCredential/revokeCredential,
//     platform setCapability
//   relay:submit — job submit + cancel (a change-linked submit also
//     needs itsm.change:execute — the W2 delegation rule, enforced
//     here as well as in the workflow step)
//   relay:hostkey_trust — hostkey trust + rotate
//   relay:evidence_read — evidence list/get/getChunk/delete
// Approver holds none of these.
// ---------------------------------------------------------------------------

/// Required string parameter (non-empty).
fn p_req<'a>(params: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::validation(format!("Missing or empty parameter: {key}")))
}

/// Optional string parameter; empty counts as absent.
fn p_opt(params: &Value, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// Limit parameter: default 100, clamped to 1..=500.
fn p_limit(params: &Value) -> i64 {
    params
        .get("limit")
        .and_then(|v| v.as_i64())
        .unwrap_or(100)
        .clamp(1, 500)
}

fn p_offset(params: &Value) -> i64 {
    params
        .get("offset")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0)
}

/// Primary active endpoint id for a CI (the job's endpoint when the
/// caller did not name one). None when the CI has no active endpoint.
fn primary_endpoint_id(conn: &Connection, ci_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT id FROM device_endpoints WHERE ci_id = ?1 AND state = 'active' ORDER BY is_primary DESC, created_at ASC LIMIT 1",
        params![ci_id],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// The GIVEN `RelayJob` shape for a stored job row. The row's
/// `status` is the GIVEN `state`; the row id is both GIVEN `id` and
/// `jobId`; `completedAt` is the row's `finished_at`.
fn job_public_json(engine: &Engine, row: &JobRow) -> Value {
    let result: Value = serde_json::from_str(&row.result_json).unwrap_or(json!({}));
    json!({
        "id": row.id,
        "jobId": row.id,
        "capability": row.capability,
        "state": row.status,
        "targetCiId": row.ci_id,
        "endpointId": primary_endpoint_id(&engine.conn, &row.ci_id),
        "groupId": row.group_id,
        "changeId": row.change_id,
        "idempotencyKey": row.idempotency_key,
        "failureKind": row.failure_kind,
        "failureCode": row.failure_code,
        // The job-level rejection object (issue #16, plan §3.6),
        // when the job failed via rejection — engine-constructed,
        // therefore safe to expose verbatim. Null otherwise.
        "rejection": result.get("rejection").cloned().unwrap_or(Value::Null),
        "credentialId": row.credential_id,
        "createdAt": row.created_at,
        "updatedAt": row.updated_at,
        "completedAt": row.finished_at,
    })
}

/// `relay.health` — the GIVEN `RelayHealth` shape. Worker state is
/// mapped from the supervisor: ready (fresh heartbeat) -> running,
/// ready (stale heartbeat) -> unresponsive, not-started -> stopped,
/// degraded -> degraded, down with a missing runtime ->
/// not-installed, down otherwise -> stopped. `version` is omitted:
/// the worker reports no version on the protocol. `venvReady` is
/// reported only when the packaged venv python exists (true); with
/// a system python there is no venv to report on, so the field is
/// omitted rather than misreported.
/// `relay.worker.start` — operator start/restart (relay:manage).
/// Operator start clears a Down latch (#98, audited);
/// ensure_ready applies watchdog + one-auto-restart discipline;
/// honest error if runtime missing. Returns health.
pub fn rpc_worker_start(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.worker.start", Some(PERM_RELAY_MANAGE))?;
    {
        let mut sup = match engine.relay.lock() { Ok(g)=>g, Err(p)=>p.into_inner() };
        sup.operator_start(engine, &ctx.username)?;
    }
    let _ = engine.audit(&ctx.username, "relay.worker.start", "local", "success", "relay worker start requested from GUI");
    rpc_health(engine, params)
}

pub fn rpc_health(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "relay.health", Some(PERM_RELAY_READ))?;
    let view = {
        let mut sup = match engine.relay.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        sup.health_view(engine)
    };
    let worker_state = match view["state"].as_str().unwrap_or("") {
        "ready" => {
            let stale = view["detail"]
                .as_str()
                .map(|d| d.contains("heartbeat is stale"))
                .unwrap_or(false);
            if stale {
                "unresponsive"
            } else {
                "running"
            }
        }
        "not-started" => "stopped",
        "degraded" => "degraded",
        "down" if view["runtime"].as_str() == Some("relay-runtime-not-installed") => {
            "not-installed"
        }
        "down" => "stopped",
        _ => "stopped",
    };
    let pid = view["worker"]["pid"].clone();
    let python_path: Option<String> = {
        let mut sup = match engine.relay.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        match sup.resolve_runtime(engine) {
            Ok(r) => Some(r.python.to_string_lossy().into_owned()),
            Err(_) => None,
        }
    };
    let venv_python = engine
        .data_dir
        .join("relay-venv")
        .join("bin")
        .join("python");
    let venv_ready = if venv_python.exists() {
        Some(true)
    } else {
        None
    };
    let active: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM relay_jobs WHERE status IN ('created','validated','dispatched','acknowledged','running','evaluated')",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let total: i64 = engine
        .conn
        .query_row("SELECT COUNT(*) FROM relay_jobs", [], |r| r.get(0))
        .map_err(ApiError::from)?;
    let mut runtime = json!({
        "state": view["runtime"],
    });
    if let Some(p) = python_path {
        runtime["pythonPath"] = json!(p);
    }
    if let Some(v) = venv_ready {
        runtime["venvReady"] = json!(v);
    }
    Ok(json!({
        // The running worker's validated capability advertisement
        // for this launch (issue #17, plan §5.2), passed through
        // from the supervisor's health view: workerVersion (null
        // before any advertisement), capabilities as the
        // platform -> capability-list map (null when never
        // advertised — the map preserves per-platform attribution,
        // unlike the flat list relay.node.get carries), and
        // advertisementError (the last malformed-payload reason).
        "worker": {
            "state": worker_state,
            "pid": pid,
            "workerVersion": view["worker"]["workerVersion"].clone(),
            "capabilities": view["worker"]["capabilities"].clone(),
            "advertisementError": view["worker"]["advertisementError"].clone(),
        },
        // Stale/duplicate/late results ignored by `run_job`'s
        // dispatchId matching (issue #16, plan §6.3).
        "staleResultsIgnored": view["staleResultsIgnored"].clone(),
        "runtime": runtime,
        "jobs": {"active": active, "total": total},
    }))
}

/// `relay.job.submit` — direct (non-workflow) submission. The
/// caller needs `relay:submit`; a change-linked submit ALSO needs
/// `itsm.change:execute` (W2: the delegation rule applies at
/// dispatch, not only in the workflow step). The heavy lifting
/// (capability, lab-only, concurrency, change-state, idempotency,
/// dispatch, evaluation) lives in `submit_job_inner`; this wrapper
/// only maps params and re-shapes the result to the GIVEN `RelayJob`.
pub fn rpc_job_submit(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.job.submit", Some(PERM_RELAY_SUBMIT))?;
    let capability = p_req(params, "capability")?.to_string();
    let mut target_ci_ids: Vec<String> = Vec::new();
    if let Some(ci) = p_opt(params, "targetCiId") {
        target_ci_ids.push(ci);
    }
    if let Some(arr) = params.get("targetCiIds").and_then(|v| v.as_array()) {
        for v in arr {
            if let Some(s) = v.as_str() {
                if !s.is_empty() {
                    target_ci_ids.push(s.to_string());
                }
            }
        }
    }
    let change_id = p_opt(params, "changeId");
    if change_id.is_some() && !ctx.has("itsm.change:execute") {
        return Err(ApiError::denied(
            "relay.job.submit with a changeId needs itsm.change:execute as well as relay:submit (W2 delegated execution authorization, fail-closed)",
        ));
    }
    // D7: a job can be linked to a waiting workflow instance
    // (workflowInstanceId) so its result is delivered as a
    // `relay-job-result` signal to that instance (finish_job calls
    // signal_workflow_instance). The link is validated up front,
    // fail-closed: the instance must exist AND be waiting right
    // now — the submit is synchronous and the engine is
    // single-threaded, so an instance that is not waiting at submit
    // time cannot become waiting before the job finishes, and the
    // signal would silently never land. (relay:submit is
    // Admin-only in the v18 grants, and Admin already holds the
    // workflow permissions, so no extra permission check applies.)
    let workflow_instance_id = p_opt(params, "workflowInstanceId");
    if let Some(inst_id) = &workflow_instance_id {
        let status: Option<String> = engine
            .conn
            .query_row(
                "SELECT status FROM workflow_instances WHERE id = ?1",
                params![inst_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        match status.as_deref() {
            Some("waiting") => {}
            Some(other) => {
                return Err(ApiError::validation(format!(
                    "relay.job.submit with workflowInstanceId '{inst_id}' needs a waiting instance (it is '{other}'); job results are delivered as signals only to a waiting instance"
                )));
            }
            None => {
                return Err(ApiError::validation(format!(
                    "relay.job.submit workflowInstanceId '{inst_id}' names no workflow instance"
                )));
            }
        }
    }
    let out = submit_job_inner(
        engine,
        &ctx,
        SubmitRequest {
            capability,
            target_ci_ids,
            endpoint_id: p_opt(params, "endpointId"),
            group_id: p_opt(params, "groupId"),
            change_id,
            workflow_instance_id,
            step_ref: p_opt(params, "stepRef"),
            idempotency_key: p_opt(params, "idempotencyKey"),
            logical_operation_id: None,
            expires_at: p_opt(params, "expiresAt"),
            plan_ref: p_opt(params, "planRef"),
            precheck: None,
            parse_debug: false,
            apply: params.get("apply").cloned(),
            platform_hint: p_opt(params, "platformHint"),
        },
    )?;
    let job_id = out
        .get("jobId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let row = load_job(&engine.conn, &job_id)?
        .ok_or_else(|| ApiError::unknown("relay job vanished after submit"))?;
    Ok(job_public_json(engine, &row))
}

/// `relay.job.get` — the GIVEN `RelayJobDetail` shape. Targets come
/// from the stored result document when the job finished; before
/// that, one pending target per target CI is synthesized (never
/// invented results). Events come from the outbox (the job's own
/// lifecycle events), with the GIVEN `eventType` / `createdAt`
/// fields (the UI tolerates `type` / `at` aliases, but the engine
/// emits the canonical names).
pub fn rpc_job_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "relay.job.get", Some(PERM_RELAY_READ))?;
    let job_id = p_req(params, "jobId").or_else(|_| p_req(params, "id"))?;
    let row = load_job(&engine.conn, job_id)?
        .ok_or_else(|| ApiError::validation(format!("Relay job not found: {job_id}")))?;
    let result: Value = serde_json::from_str(&row.result_json).unwrap_or(json!({}));
    let mut targets: Vec<Value> = Vec::new();
    if let Some(arr) = result.get("targets").and_then(|v| v.as_array()) {
        for t in arr {
            let ci = t.get("ciId").and_then(|v| v.as_str()).unwrap_or("");
            let evidence: Vec<String> = t
                .get("evidenceIds")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            targets.push(json!({
                "ciId": ci,
                "status": t.get("status").and_then(|v| v.as_str()).unwrap_or("failed"),
                "failureKind": t.get("failureKind").cloned().unwrap_or(Value::Null),
                "failureCode": t.get("failureCode").cloned().unwrap_or(Value::Null),
                "evidenceRefs": evidence,
                "timing": {"startedAt": row.started_at, "completedAt": row.finished_at, "durationMs": Value::Null},
                "summary": t.get("summary").cloned().unwrap_or(Value::Null),
                // The stored facts (three-layer, issue #13) — the
                // persistence contract is readable, not write-only.
                "facts": t.get("facts").cloned().unwrap_or(Value::Null),
                // The worker's per-target details, when stored
                // (precheck collections, config hashes + backup
                // filename/confirmation — issue #17). Null when the
                // job stored none (e.g. inventory, whose details
                // are the facts object, already surfaced above).
                "details": t.get("details").cloned().unwrap_or(Value::Null),
            }));
        }
    }
    if targets.is_empty() {
        let cis: Vec<String> = serde_json::from_str(&row.target_ci_ids_json).unwrap_or_default();
        for ci in cis {
            targets.push(json!({
                "ciId": ci,
                "status": row.status,
                "failureKind": row.failure_kind,
                "failureCode": row.failure_code,
                "evidenceRefs": [],
                "timing": {"startedAt": row.started_at, "completedAt": row.finished_at, "durationMs": Value::Null},
                "summary": Value::Null,
                "facts": Value::Null,
            }));
        }
    }
    let mut stmt = engine.conn.prepare(
        "SELECT event_type, occurred_at, payload_json FROM itsm_outbox WHERE entity_type = 'relay_job' AND entity_id = ?1 ORDER BY aggregate_sequence ASC",
    )?;
    let event_rows = stmt
        .query_map(params![job_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut events: Vec<Value> = Vec::new();
    for er in event_rows {
        let (event_type, occurred_at, payload_json) = er.map_err(ApiError::from)?;
        let detail: Value = serde_json::from_str(&payload_json).unwrap_or(json!({}));
        events.push(json!({"eventType": event_type, "createdAt": occurred_at, "detail": detail}));
    }
    Ok(json!({
        "job": job_public_json(engine, &row),
        "targets": targets,
        "events": events,
    }))
}

/// `relay.job.list` — the GIVEN `{ jobs, total }` shape. Filters:
/// `groupId`, `ciId`, `state` (alias `status`). `total` counts all
/// matches, ignoring limit/offset.
pub fn rpc_job_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "relay.job.list", Some(PERM_RELAY_READ))?;
    let limit = p_limit(params);
    let offset = p_offset(params);
    let group_id = p_opt(params, "groupId");
    let ci_id = p_opt(params, "ciId");
    let state = p_opt(params, "state").or_else(|| p_opt(params, "status"));
    let mut conds: Vec<String> = Vec::new();
    let mut args: Vec<String> = Vec::new();
    if let Some(g) = &group_id {
        conds.push("group_id = ?".to_string());
        args.push(g.clone());
    }
    if let Some(c) = &ci_id {
        conds.push("ci_id = ?".to_string());
        args.push(c.clone());
    }
    if let Some(s) = &state {
        conds.push("status = ?".to_string());
        args.push(s.clone());
    }
    let where_sql = if conds.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conds.join(" AND "))
    };
    let total: i64 = engine
        .conn
        .query_row(
            &format!("SELECT COUNT(*) FROM relay_jobs{where_sql}"),
            rusqlite::params_from_iter(args.iter()),
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let mut stmt = engine.conn.prepare(&format!(
        "SELECT {JOB_COLS} FROM relay_jobs{where_sql} ORDER BY created_at DESC LIMIT ? OFFSET ?"
    ))?;
    let mut query_args: Vec<rusqlite::types::Value> = args
        .iter()
        .map(|a| rusqlite::types::Value::Text(a.clone()))
        .collect();
    query_args.push(rusqlite::types::Value::Integer(limit));
    query_args.push(rusqlite::types::Value::Integer(offset));
    let rows = stmt
        .query_map(rusqlite::params_from_iter(query_args.iter()), job_row_from)
        .map_err(ApiError::from)?;
    let mut jobs: Vec<Value> = Vec::new();
    for r in rows {
        jobs.push(job_public_json(engine, &r.map_err(ApiError::from)?));
    }
    Ok(json!({"jobs": jobs, "total": total}))
}

/// `relay.job.cancel` — best-effort cancel line to a live worker,
/// then the terminal transition. A cancel that arrives after the
/// job reached a terminal state is a no-op returning the job as-is
/// (Relay Design §6). Emits `cancel_requested` + `cancelled` + the
/// credential-lease revocation in one transaction, audits, and
/// signals a waiting workflow instance (the outcome arrives as a
/// signal, never a trigger hop).
pub fn rpc_job_cancel(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.job.cancel", Some(PERM_RELAY_SUBMIT))?;
    let job_id = p_req(params, "jobId").or_else(|_| p_req(params, "id"))?;
    let reason = p_req(params, "reason")?.to_string();
    let row = load_job(&engine.conn, job_id)?
        .ok_or_else(|| ApiError::validation(format!("Relay job not found: {job_id}")))?;
    if is_terminal_status(&row.status) {
        return Ok(job_public_json(engine, &row));
    }
    {
        let mut sup = match engine.relay.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        sup.send_cancel(&row.id);
    }
    let job_o = row.clone_for_event();
    let actor_o = ctx.clone();
    let reason_o = reason.clone();
    in_tx(engine, |engine| {
        emit_relay_event(
            &engine.conn,
            RELAY_JOB_CANCEL_REQUESTED,
            "relay_job",
            &job_o.id,
            &job_o.id,
            &actor_o,
            json!({"jobId": job_o.id, "capability": job_o.capability, "ciId": job_o.ci_id, "groupId": job_o.group_id, "reason": reason_o}),
        )?;
        transition_job(
            &engine.conn,
            &job_o,
            "cancelled",
            &actor_o,
            RELAY_JOB_CANCELLED,
            json!({"jobId": job_o.id, "capability": job_o.capability, "ciId": job_o.ci_id, "groupId": job_o.group_id, "reason": reason_o}),
            None,
            None,
            None,
            None,
            true,
        )?;
        revoke_lease(&engine.conn, &job_o, &actor_o)?;
        Ok(())
    })?;
    let finished = load_job(&engine.conn, &row.id)?
        .ok_or_else(|| ApiError::unknown("relay job vanished after cancel"))?;
    if let Some(instance_id) = &finished.workflow_instance_id {
        let _ = signal_workflow_instance(engine, instance_id, &finished);
    }
    Ok(job_public_json(engine, &finished))
}

// ---------------------------------------------------------------------------
// Groups + nodes
// ---------------------------------------------------------------------------

/// The GIVEN `RelayGroup` shape. `memberCount` counts member CIs;
/// `memberNodeIds` lists those CI ids (the group's members ARE its
/// devices — `relay_group_members` links group to CI; the `relays`
/// table holds the enrolled worker nodes, which are a different
/// population and are listed by `relay.node.list`).
fn group_public_json(engine: &Engine, group_id: &str) -> Result<Value, ApiError> {
    let row = engine
        .conn
        .query_row(
            "SELECT id, name, rollout_stage, lab_only, state, created_at, updated_at FROM relay_groups WHERE id = ?1",
            params![group_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Relay group not found: {group_id}")))?;
    let (id, name, rollout_stage, lab_only, state, created_at, updated_at) = row;
    let mut stmt = engine.conn.prepare(
        "SELECT ci_id FROM relay_group_members WHERE group_id = ?1 ORDER BY assigned_at ASC",
    )?;
    let members = stmt
        .query_map(params![group_id], |r| r.get::<_, String>(0))
        .map_err(ApiError::from)?;
    let mut member_ids: Vec<String> = Vec::new();
    for m in members {
        member_ids.push(m.map_err(ApiError::from)?);
    }
    Ok(json!({
        "id": id,
        "name": name,
        "rolloutStage": rollout_stage,
        "labOnly": lab_only == 1,
        "state": state,
        "memberCount": member_ids.len(),
        "memberNodeIds": member_ids,
        "createdAt": created_at,
        "updatedAt": updated_at,
    }))
}

fn load_group_state(engine: &Engine, group_id: &str) -> Result<String, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT state FROM relay_groups WHERE id = ?1",
            params![group_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Relay group not found: {group_id}")))
}

/// `relay.group.create` — Admin only (`relay:manage`). The group
/// starts `active`. `labOnly` is a plain boolean: only a lab-only
/// group may ever receive jobs (enforced at submit, fail-closed).
pub fn rpc_group_create(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.group.create", Some(PERM_RELAY_MANAGE))?;
    let name = p_req(params, "name")?.to_string();
    if name.len() > 128 {
        return Err(ApiError::validation(
            "Relay group name must be at most 128 characters",
        ));
    }
    let rollout_stage = p_opt(params, "rolloutStage").unwrap_or_else(|| "canary".to_string());
    if !["canary", "site", "region"].contains(&rollout_stage.as_str()) {
        return Err(ApiError::validation(format!(
            "rolloutStage must be canary, site, or region (got '{rollout_stage}')"
        )));
    }
    let lab_only = params
        .get("labOnly")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let site = p_opt(params, "site");
    let description = p_opt(params, "description").unwrap_or_default();
    let id = new_id("grp");
    let now = now_str();
    let id_o = id.clone();
    let name_o = name.clone();
    let stage_o = rollout_stage.clone();
    let lab_o = if lab_only { 1 } else { 0 };
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO relay_groups(id, name, site, description, rollout_stage, lab_only, state, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', ?7, ?8, ?7, ?8)",
                params![id_o, name_o, site, description, stage_o, lab_o, ctx_o.username, now],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            RELAY_GROUP_CREATED,
            "relay_group",
            &id_o,
            &id_o,
            &ctx_o,
            json!({"groupId": id_o, "rolloutStage": stage_o, "labOnly": lab_only, "state": "active"}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.group.create",
            &id_o,
            "success",
            &format!("relay group created (rollout_stage {stage_o}, lab_only {lab_only})"),
        )?;
        Ok(())
    })?;
    group_public_json(engine, &id)
}

/// `relay.group.list` — bare array (the UI assumes this shape).
pub fn rpc_group_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "relay.group.list", Some(PERM_RELAY_READ))?;
    let state = p_opt(params, "state");
    let mut stmt = engine.conn.prepare(
        "SELECT id FROM relay_groups WHERE (?1 IS NULL OR state = ?1) ORDER BY created_at ASC",
    )?;
    let rows = stmt
        .query_map(params![state], |r| r.get::<_, String>(0))
        .map_err(ApiError::from)?;
    let mut out: Vec<Value> = Vec::new();
    for r in rows {
        out.push(group_public_json(engine, &r.map_err(ApiError::from)?)?);
    }
    Ok(Value::Array(out))
}

/// `relay.group.get`.
pub fn rpc_group_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "relay.group.get", Some(PERM_RELAY_READ))?;
    let group_id = p_req(params, "groupId").or_else(|_| p_req(params, "id"))?;
    group_public_json(engine, group_id)
}

/// `relay.group.addMember` — Admin only. One group per device
/// (UNIQUE(ci_id) on the members table): a CI already in another
/// group is refused, never silently moved.
pub fn rpc_group_add_member(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.group.addMember", Some(PERM_RELAY_MANAGE))?;
    let group_id = p_req(params, "groupId")?.to_string();
    let ci_id = p_req(params, "ciId")?.to_string();
    let state = load_group_state(engine, &group_id)?;
    if state == "revoked" {
        return Err(ApiError::validation(format!(
            "Relay group '{group_id}' is revoked; members cannot be added"
        )));
    }
    if !ci_exists(&engine.conn, &ci_id)? {
        return Err(ApiError::validation(format!(
            "CI not found: {ci_id} (relay group members must be real CMDB CIs)"
        )));
    }
    let other: Option<String> = engine
        .conn
        .query_row(
            "SELECT group_id FROM relay_group_members WHERE ci_id = ?1",
            params![ci_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    if let Some(g) = other {
        if g != group_id {
            return Err(ApiError::validation(format!(
                "CI '{ci_id}' already belongs to Relay group '{g}' (one group per device); remove it there first"
            )));
        }
        return group_public_json(engine, &group_id);
    }
    let gid_o = group_id.clone();
    let ci_o = ci_id.clone();
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO relay_group_members(group_id, ci_id, assigned_by, assigned_at) VALUES (?1, ?2, ?3, ?4)",
                params![gid_o, ci_o, ctx_o.username, now_str()],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            RELAY_GROUP_MEMBER_ADDED,
            "relay_group",
            &gid_o,
            &gid_o,
            &ctx_o,
            json!({"groupId": gid_o, "ciId": ci_o}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.group.addMember",
            &gid_o,
            "success",
            &format!("CI {ci_o} added to relay group"),
        )?;
        Ok(())
    })?;
    group_public_json(engine, &group_id)
}

/// `relay.group.removeMember` — Admin only.
pub fn rpc_group_remove_member(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx =
        engine.require_session(params, "relay.group.removeMember", Some(PERM_RELAY_MANAGE))?;
    let group_id = p_req(params, "groupId")?.to_string();
    let ci_id = p_req(params, "ciId")?.to_string();
    let _ = load_group_state(engine, &group_id)?;
    let gid_o = group_id.clone();
    let ci_o = ci_id.clone();
    let ctx_o = ctx.clone();
    let removed = in_tx(engine, |engine| {
        let removed = engine
            .conn
            .execute(
                "DELETE FROM relay_group_members WHERE group_id = ?1 AND ci_id = ?2",
                params![gid_o, ci_o],
            )
            .map_err(ApiError::from)?;
        if removed == 0 {
            return Err(ApiError::validation(format!(
                "CI '{ci_o}' is not a member of relay group '{gid_o}'"
            )));
        }
        emit_relay_event(
            &engine.conn,
            RELAY_GROUP_MEMBER_REMOVED,
            "relay_group",
            &gid_o,
            &gid_o,
            &ctx_o,
            json!({"groupId": gid_o, "ciId": ci_o}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.group.removeMember",
            &gid_o,
            "success",
            &format!("CI {ci_o} removed from relay group"),
        )?;
        Ok(removed)
    })?;
    let _ = removed;
    group_public_json(engine, &group_id)
}

/// Set a group's state: the state change, the `group_updated`
/// event, the audit row — and, for a suspension, the `suspended`
/// event too — all in ONE transaction (the event mandate).
fn set_group_state(
    engine: &Engine,
    ctx: &SessionCtx,
    group_id: &str,
    new_state: &str,
    action: &str,
    extra_event: Option<&str>,
) -> Result<(), ApiError> {
    let gid_o = group_id.to_string();
    let state_o = new_state.to_string();
    let ctx_o = ctx.clone();
    let action_o = action.to_string();
    let extra_o = extra_event.map(|s| s.to_string());
    in_tx(engine, |engine| {
        if let Some(ev) = &extra_o {
            emit_relay_event(
                &engine.conn,
                ev,
                "relay_group",
                &gid_o,
                &gid_o,
                &ctx_o,
                json!({"groupId": gid_o, "state": state_o}),
            )?;
        }
        engine
            .conn
            .execute(
                "UPDATE relay_groups SET state = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![state_o, ctx_o.username, now_str(), gid_o],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            RELAY_GROUP_UPDATED,
            "relay_group",
            &gid_o,
            &gid_o,
            &ctx_o,
            json!({"groupId": gid_o, "state": state_o}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            &action_o,
            &gid_o,
            "success",
            &format!("relay group state -> {state_o}"),
        )?;
        Ok(())
    })
}

/// `relay.group.suspend` — Admin only. A suspended group refuses
/// new jobs (submit requires an active group) but keeps its members.
pub fn rpc_group_suspend(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.group.suspend", Some(PERM_RELAY_MANAGE))?;
    let group_id = p_req(params, "groupId")?.to_string();
    let state = load_group_state(engine, &group_id)?;
    if state == "revoked" {
        return Err(ApiError::validation(format!(
            "Relay group '{group_id}' is revoked and cannot be suspended"
        )));
    }
    if state == "suspended" {
        return group_public_json(engine, &group_id);
    }
    set_group_state(
        engine,
        &ctx,
        &group_id,
        "suspended",
        "relay.group.suspend",
        Some(RELAY_SUSPENDED),
    )?;
    group_public_json(engine, &group_id)
}

/// `relay.group.revoke` — Admin only. Terminal: a revoked group
/// refuses new members and new jobs.
pub fn rpc_group_revoke(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.group.revoke", Some(PERM_RELAY_MANAGE))?;
    let group_id = p_req(params, "groupId")?.to_string();
    let state = load_group_state(engine, &group_id)?;
    if state == "revoked" {
        return group_public_json(engine, &group_id);
    }
    set_group_state(
        engine,
        &ctx,
        &group_id,
        "revoked",
        "relay.group.revoke",
        None,
    )?;
    group_public_json(engine, &group_id)
}

// ---------------------------------------------------------------------------
// Nodes (`relays` table)
// ---------------------------------------------------------------------------

/// Format a monotonic `Instant` as an RFC3339 timestamp (the DB
/// stores heartbeat times as text). Approximate by construction —
/// it is derived from wall-clock now minus the elapsed time.
fn instant_to_rfc3339(t: std::time::Instant) -> String {
    let dt = chrono::Utc::now()
        - chrono::Duration::from_std(t.elapsed()).unwrap_or(chrono::Duration::zero());
    dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The local worker's `relays` row (issue #21) — identity and
/// lifecycle, enforced here in one place:
///
/// * id is the fixed sentinel [`LOCAL_RELAY_NODE_ID`] — the row is
///   addressable as `relay.node.get` nodeId "local" without knowing
///   a launch, and it can never collide with a registered node;
/// * `group_id` is [`worker_relay_group()`] ("rg-lab" by default) —
///   the envelope group the worker belongs to, not a rollout group;
/// * `identity_ref` is the launch nonce ([`RelayChild::launch_id`]),
///   fresh per spawn — a restart REPLACES the row (new nonce, new
///   version, new advertisement), never inherits the previous
///   launch's capabilities;
/// * `state` is 'enrolled' while the worker is alive; the row's
///   EXISTENCE is what means "live" — it is deleted when the worker
///   stops ([`local_node_delete`]), and any leftover from a dead
///   engine process is pruned at engine startup
///   ([`prune_stale_local_node_row`]);
/// * `version` / `capabilities_json` come from the CURRENT launch's
///   validated advertisement only — never carried across a launch;
/// * the node read path additionally refuses to show the row when
///   the worker is not currently alive ([`local_worker_running`]),
///   so a worker that died between submits never looks live.
///
/// Best-effort: the worker is usable without the row (`relay.health`
/// still surfaces the advertisement); a failure is audited, never
/// silent, and never fails the spawn or the submit.
fn local_node_upsert(engine: &Engine, child: &RelayChild) {
    let (version, capabilities_json) = match &child.advertised_capabilities {
        Some(ad) => (
            ad.worker_version.clone().unwrap_or_default(),
            Some(ad.to_json().to_string()),
        ),
        None => (String::new(), None),
    };
    let now = now_str();
    let heartbeat_at = instant_to_rfc3339(child.last_heartbeat);
    let res = engine.conn.execute(
        "INSERT INTO relays(id, group_id, display_name, identity_ref, state, version, last_heartbeat_at, capabilities_json, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, 'enrolled', ?5, ?6, ?7, ?8, ?9, ?8, ?9) ON CONFLICT(id) DO UPDATE SET group_id = excluded.group_id, display_name = excluded.display_name, identity_ref = excluded.identity_ref, state = 'enrolled', version = excluded.version, last_heartbeat_at = excluded.last_heartbeat_at, capabilities_json = excluded.capabilities_json, updated_by = excluded.updated_by, updated_at = excluded.updated_at",
        params![LOCAL_RELAY_NODE_ID, worker_relay_group(), LOCAL_RELAY_NODE_NAME, child.launch_id, version, heartbeat_at, capabilities_json, RELAY_ACTOR_ID, now],
    );
    if let Err(e) = res {
        let _ = engine.audit(
            RELAY_ACTOR_ID,
            "relay.local_node.upsert_failed",
            LOCAL_RELAY_NODE_ID,
            "denied",
            &format!("local relay node row upsert failed: {e}"),
        );
    }
}

/// Delete the local worker's `relays` row (worker stopped).
/// Best-effort — a failure is audited, never fatal to the stop path.
fn local_node_delete(engine: &Engine) {
    if let Err(e) = engine.conn.execute(
        "DELETE FROM relays WHERE id = ?1",
        params![LOCAL_RELAY_NODE_ID],
    ) {
        let _ = engine.audit(
            RELAY_ACTOR_ID,
            "relay.local_node.delete_failed",
            LOCAL_RELAY_NODE_ID,
            "denied",
            &format!("local relay node row delete failed: {e}"),
        );
    }
}

/// Prune a stale local-worker row left by a previous engine process
/// (engine start; issue #21). The worker is a child of the engine
/// process, so a row surviving an engine restart can only describe
/// a dead launch. Best-effort, never aborts startup.
pub fn prune_stale_local_node_row(conn: &Connection) {
    let _ = conn.execute(
        "DELETE FROM relays WHERE id = ?1",
        params![LOCAL_RELAY_NODE_ID],
    );
}

/// True when the local worker child process is currently alive.
/// Used by the node read path so a worker that died between
/// submits never looks live through `relay.node.get` / `list`.
/// No caller of the node read path holds the supervisor lock (the
/// supervisor locks are scoped blocks in submit / run / health),
/// so locking it here cannot deadlock.
fn local_worker_running(engine: &Engine) -> bool {
    let mut sup = match engine.relay.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    sup.child_alive()
}

/// The GIVEN `RelayNode` shape. There is no per-node capability
/// column in v18, so `capabilities` is always the empty list (never
/// invented); a node's last heartbeat is null until it checks in.
/// A node's public JSON (one field per parameter; the 9th,
/// `capabilities_json`, is the v21 advertisement column — a struct
/// would only move the same fields, so the arity is allowed here).
#[allow(clippy::too_many_arguments)]
fn node_public_json(
    id: String,
    display_name: String,
    state: String,
    group_id: Option<String>,
    last_heartbeat: Option<String>,
    version: String,
    created_at: String,
    capabilities_json: Option<String>,
) -> Value {
    json!({
        "id": id,
        "name": display_name,
        "state": state,
        "groupId": group_id,
        "lastHeartbeat": last_heartbeat,
        "version": if version.is_empty() { Value::Null } else { json!(version) },
        // The node's advertised capabilities, as stored in
        // relays.capabilities_json (issue #17, plan §5.2): a JSON
        // object platform -> capability list, flattened here to the
        // sorted unique capability list the RelayNode contract
        // carries. Empty only when nothing has ever been advertised
        // — never invented. (The local worker's row is auto-created
        // on spawn — issue #21 — so its advertisement is surfaced
        // here as well as via relay.health.)
        "capabilities": flatten_capabilities_json(capabilities_json.as_deref()),
        "createdAt": created_at,
    })
}

/// Flatten a stored `relays.capabilities_json` value (platform ->
/// capability list) to the sorted unique capability list the
/// RelayNode contract carries. Null / unparseable / wrong-shaped
/// values flatten to [] — never invented.
fn flatten_capabilities_json(raw: Option<&str>) -> Value {
    let mut flat: Vec<String> = Vec::new();
    if let Some(text) = raw {
        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(text) {
            for (_platform, list) in obj {
                if let Value::Array(items) = list {
                    for item in items {
                        if let Value::String(s) = item {
                            if !flat.contains(&s) {
                                flat.push(s);
                            }
                        }
                    }
                }
            }
        }
    }
    flat.sort();
    json!(flat)
}

fn load_node(engine: &Engine, node_id: &str) -> Result<Value, ApiError> {
    let row = engine
        .conn
        .query_row(
            "SELECT id, display_name, state, group_id, last_heartbeat_at, version, created_at, capabilities_json FROM relays WHERE id = ?1",
            params![node_id],
            |r| {
                Ok(node_public_json(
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
        .optional()
        .map_err(ApiError::from)?;
    let row = match row {
        Some(v) => v,
        None => {
            return Err(ApiError::validation(format!(
                "Relay node not found: {node_id}"
            )))
        }
    };
    // Issue #21: the local row describes a LIVE worker only — a
    // worker that died between submits must not look live.
    if node_id == LOCAL_RELAY_NODE_ID && !local_worker_running(engine) {
        return Err(ApiError::validation(format!(
            "Relay node not found: {node_id}"
        )));
    }
    Ok(row)
}

/// `relay.node.register` — Admin only. The node starts `enrolled`
/// (it has never checked in, so `lastHeartbeat` is null).
pub fn rpc_node_register(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.node.register", Some(PERM_RELAY_MANAGE))?;
    let group_id = p_req(params, "groupId")?.to_string();
    let _ = load_group_state(engine, &group_id)?;
    let display_name = p_opt(params, "displayName")
        .or_else(|| p_opt(params, "name"))
        .ok_or_else(|| ApiError::validation("Missing or empty parameter: displayName"))?;
    if display_name.len() > 128 {
        return Err(ApiError::validation(
            "Relay node name must be at most 128 characters",
        ));
    }
    let identity_ref = p_opt(params, "identityRef").unwrap_or_default();
    let version = p_opt(params, "version").unwrap_or_default();
    let id = new_id("node");
    let now = now_str();
    let id_o = id.clone();
    let gid_o = group_id.clone();
    let name_o = display_name.clone();
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO relays(id, group_id, display_name, identity_ref, state, version, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, 'enrolled', ?5, ?6, ?7, ?6, ?7)",
                params![id_o, gid_o, name_o, identity_ref, version, ctx_o.username, now],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            RELAY_NODE_ENROLLED,
            "relay_node",
            &id_o,
            &id_o,
            &ctx_o,
            json!({"relayNodeId": id_o, "groupId": gid_o, "state": "enrolled"}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.node.register",
            &id_o,
            "success",
            "relay node enrolled",
        )?;
        Ok(())
    })?;
    load_node(engine, &id)
}

/// `relay.node.list` — bare array (the UI assumes this shape).
pub fn rpc_node_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "relay.node.list", Some(PERM_RELAY_READ))?;
    let group_id = p_opt(params, "groupId");
    let state = p_opt(params, "state");
    let mut stmt = engine.conn.prepare(
        "SELECT id, display_name, state, group_id, last_heartbeat_at, version, created_at, capabilities_json FROM relays WHERE (?1 IS NULL OR group_id = ?1) AND (?2 IS NULL OR state = ?2) ORDER BY created_at ASC",
    )?;
    let rows = stmt
        .query_map(params![group_id, state], |r| {
            Ok(node_public_json(
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out: Vec<Value> = Vec::new();
    // Issue #21: the local row describes a LIVE worker only — skip
    // it when the worker is not currently alive (checked lazily,
    // once, only when a local row is actually present).
    let mut local_running: Option<bool> = None;
    for r in rows {
        let v = r.map_err(ApiError::from)?;
        if v["id"].as_str() == Some(LOCAL_RELAY_NODE_ID) {
            let running = *local_running.get_or_insert_with(|| local_worker_running(engine));
            if !running {
                continue;
            }
        }
        out.push(v);
    }
    Ok(Value::Array(out))
}

/// `relay.node.get`.
pub fn rpc_node_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "relay.node.get", Some(PERM_RELAY_READ))?;
    let node_id = p_req(params, "nodeId").or_else(|_| p_req(params, "id"))?;
    load_node(engine, node_id)
}

fn set_node_state(
    engine: &Engine,
    ctx: &SessionCtx,
    node_id: &str,
    new_state: &str,
    event_type: &str,
    action: &str,
) -> Result<Value, ApiError> {
    // Issue #21: the local worker node is supervisor-managed — its
    // lifecycle is the worker's lifecycle, so an admin suspend or
    // revoke would be silently undone at the next spawn. Refuse
    // rather than pretend.
    if node_id == LOCAL_RELAY_NODE_ID {
        return Err(ApiError::validation(
            "the local relay worker node is managed by the supervisor and cannot be suspended or revoked",
        ));
    }
    let current: String = engine
        .conn
        .query_row(
            "SELECT state FROM relays WHERE id = ?1",
            params![node_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Relay node not found: {node_id}")))?;
    if current == "revoked" {
        return Err(ApiError::validation(format!(
            "Relay node '{node_id}' is revoked and cannot change state"
        )));
    }
    if current == new_state {
        return load_node(engine, node_id);
    }
    let id_o = node_id.to_string();
    let state_o = new_state.to_string();
    let event_o = event_type.to_string();
    let action_o = action.to_string();
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE relays SET state = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![state_o, ctx_o.username, now_str(), id_o],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            &event_o,
            "relay_node",
            &id_o,
            &id_o,
            &ctx_o,
            json!({"relayNodeId": id_o, "state": state_o}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            &action_o,
            &id_o,
            "success",
            &format!("relay node state -> {state_o}"),
        )?;
        Ok(())
    })?;
    load_node(engine, node_id)
}

/// `relay.node.suspend` — Admin only. A suspended node is not
/// dispatched to (it holds no jobs in Step 16 — the local worker is
/// the only executor — but the state is recorded honestly).
pub fn rpc_node_suspend(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.node.suspend", Some(PERM_RELAY_MANAGE))?;
    let node_id = p_req(params, "nodeId").or_else(|_| p_req(params, "id"))?;
    // The suspension event is the shared relay suspended event;
    // there is no separate node.suspended event in v18.
    set_node_state(
        engine,
        &ctx,
        node_id,
        "suspended",
        RELAY_SUSPENDED,
        "relay.node.suspend",
    )
}

/// `relay.node.revoke` — Admin only. Terminal.
pub fn rpc_node_revoke(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.node.revoke", Some(PERM_RELAY_MANAGE))?;
    let node_id = p_req(params, "nodeId").or_else(|_| p_req(params, "id"))?;
    set_node_state(
        engine,
        &ctx,
        node_id,
        "revoked",
        RELAY_NODE_REVOKED,
        "relay.node.revoke",
    )
}

// ---------------------------------------------------------------------------
// Host keys (`relay_host_keys`)
// ---------------------------------------------------------------------------

/// The GIVEN `RelayHostKey` shape. The table holds no host column —
/// the host is the linked endpoint's address (a host key is trusted
/// FOR an endpoint, never for a bare hostname).
fn hostkey_public_json(
    id: String,
    endpoint_id: String,
    host: String,
    fingerprint: String,
    algorithm: String,
    trusted_by: String,
    trusted_at: String,
) -> Value {
    json!({
        "id": id,
        "host": host,
        "fingerprint": fingerprint,
        "algorithm": algorithm,
        "trustedBy": trusted_by,
        "trustedAt": trusted_at,
        "endpointId": endpoint_id,
    })
}

fn load_hostkey(engine: &Engine, key_id: &str) -> Result<Value, ApiError> {
    let row = engine
        .conn
        .query_row(
            "SELECT h.id, h.endpoint_id, h.fingerprint, h.algorithm, h.created_by, h.created_at, e.address FROM relay_host_keys h LEFT JOIN device_endpoints e ON e.id = h.endpoint_id WHERE h.id = ?1",
            params![key_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Host key not found: {key_id}")))?;
    let (id, endpoint_id, fingerprint, algorithm, trusted_by, trusted_at, address) = row;
    Ok(hostkey_public_json(
        id,
        endpoint_id,
        address.unwrap_or_default(),
        fingerprint,
        algorithm,
        trusted_by,
        trusted_at,
    ))
}

/// Resolve the endpoint a host-key trust is for: the caller's
/// `endpointId` when given (validated), else the primary active
/// endpoint whose address is the given host. A host with no endpoint
/// is refused — a key is trusted for an endpoint, and trusting a
/// key for a host the engine has no endpoint for would leave the
/// trust unusable (the worker checks the key per endpoint).
fn resolve_hostkey_endpoint(
    engine: &Engine,
    host: &str,
    endpoint_id: Option<String>,
) -> Result<(String, String), ApiError> {
    if let Some(ep) = endpoint_id {
        let address: Option<String> = engine
            .conn
            .query_row(
                "SELECT address FROM device_endpoints WHERE id = ?1",
                params![ep],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        return match address {
            Some(a) => Ok((ep, a)),
            None => Err(ApiError::validation(format!("Endpoint not found: {ep}"))),
        };
    }
    engine
        .conn
        .query_row(
            "SELECT id, address FROM device_endpoints WHERE address = ?1 AND state = 'active' ORDER BY is_primary DESC, created_at ASC LIMIT 1",
            params![host],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::validation(format!(
                "No endpoint exists for host '{host}': pass endpointId, or create the endpoint with relay.endpoint.create first (a host key is trusted for an endpoint, never for a bare hostname)"
            ))
        })
}

fn valid_fingerprint(fp: &str) -> bool {
    !fp.is_empty()
        && fp.len() <= 128
        && !fp.chars().any(|c| c.is_whitespace())
        && (fp.starts_with("SHA256:") || fp.chars().all(|c| c.is_ascii_hexdigit() || c == ':'))
}

/// `relay.hostkey.trust` — Admin only, via the dedicated
/// `relay:hostkey_trust` permission (NOT `relay:manage`: trusting a
/// host key is a security decision of its own). Type-to-confirm in
/// the UI: the fingerprint must be typed exactly; a host key is
/// never auto-accepted. Trusting an already-trusted identical key
/// for the endpoint returns the existing row (idempotent).
pub fn rpc_hostkey_trust(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "relay.hostkey.trust",
        Some(PERM_RELAY_HOSTKEY_TRUST),
    )?;
    let host = p_req(params, "host")?.trim().to_string();
    let fingerprint = p_req(params, "fingerprint")?.trim().to_string();
    if !valid_fingerprint(&fingerprint) {
        return Err(ApiError::validation(
            "fingerprint must be a SHA256:<base64> or hex (optionally colon-separated) fingerprint with no whitespace",
        ));
    }
    let algorithm = p_opt(params, "algorithm").unwrap_or_else(|| "ssh-ed25519".to_string());
    let (endpoint_id, _address) =
        resolve_hostkey_endpoint(engine, &host, p_opt(params, "endpointId"))?;
    let existing: Option<String> = engine
        .conn
        .query_row(
            "SELECT id FROM relay_host_keys WHERE endpoint_id = ?1 AND fingerprint = ?2 AND state = 'trusted'",
            params![endpoint_id, fingerprint],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    if let Some(id) = existing {
        return load_hostkey(engine, &id);
    }
    let id = new_id("hk");
    let now = now_str();
    let id_o = id.clone();
    let ep_o = endpoint_id.clone();
    let fp_o = fingerprint.clone();
    let alg_o = algorithm.clone();
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO relay_host_keys(id, endpoint_id, fingerprint, algorithm, state, created_by, created_at) VALUES (?1, ?2, ?3, ?4, 'trusted', ?5, ?6)",
                params![id_o, ep_o, fp_o, alg_o, ctx_o.username, now],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            RELAY_HOST_KEY_TRUSTED,
            "endpoint",
            &ep_o,
            &ep_o,
            &ctx_o,
            json!({"endpointId": ep_o, "fingerprint": fp_o, "algorithm": alg_o}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.hostkey.trust",
            &id_o,
            "success",
            &format!("host key trusted for endpoint {ep_o} (fingerprint {fp_o})"),
        )?;
        Ok(())
    })?;
    load_hostkey(engine, &id)
}

/// `relay.hostkey.list` — bare array (the UI assumes this shape).
/// Trusted keys only; revoked keys are gone from the trust list
/// (they remain rows, queryable by id, but are never trusted).
pub fn rpc_hostkey_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "relay.hostkey.list", Some(PERM_RELAY_READ))?;
    let host = p_opt(params, "host");
    let endpoint_id = p_opt(params, "endpointId");
    let mut stmt = engine.conn.prepare(
        "SELECT h.id, h.endpoint_id, h.fingerprint, h.algorithm, h.created_by, h.created_at, e.address FROM relay_host_keys h LEFT JOIN device_endpoints e ON e.id = h.endpoint_id WHERE h.state = 'trusted' AND (?1 IS NULL OR e.address = ?1) AND (?2 IS NULL OR h.endpoint_id = ?2) ORDER BY h.created_at ASC",
    )?;
    let rows = stmt
        .query_map(params![host, endpoint_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out: Vec<Value> = Vec::new();
    for r in rows {
        let (id, ep, fp, alg, by, at, address) = r.map_err(ApiError::from)?;
        out.push(hostkey_public_json(
            id,
            ep,
            address.unwrap_or_default(),
            fp,
            alg,
            by,
            at,
        ));
    }
    Ok(Value::Array(out))
}

/// `relay.hostkey.rotate` — Admin only (`relay:hostkey_trust`).
/// Revokes the old trusted key for the endpoint and trusts the new
/// fingerprint in the same transaction. The old key is revoked,
/// never deleted: revocation is audit history.
pub fn rpc_hostkey_rotate(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "relay.hostkey.rotate",
        Some(PERM_RELAY_HOSTKEY_TRUST),
    )?;
    let fingerprint = p_req(params, "fingerprint")?.trim().to_string();
    if !valid_fingerprint(&fingerprint) {
        return Err(ApiError::validation(
            "fingerprint must be a SHA256:<base64> or hex (optionally colon-separated) fingerprint with no whitespace",
        ));
    }
    let algorithm = p_opt(params, "algorithm").unwrap_or_else(|| "ssh-ed25519".to_string());
    let old_id: Option<String> = match p_opt(params, "id").or_else(|| p_opt(params, "hostKeyId")) {
        Some(id) => {
            let state: Option<String> = engine
                .conn
                .query_row(
                    "SELECT state FROM relay_host_keys WHERE id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(ApiError::from)?;
            match state.as_deref() {
                Some("trusted") => Some(id),
                Some(_) => {
                    return Err(ApiError::validation(format!(
                        "Host key '{id}' is not trusted (cannot rotate a revoked key)"
                    )))
                }
                None => return Err(ApiError::validation(format!("Host key not found: {id}"))),
            }
        }
        None => {
            let endpoint_id = p_req(params, "endpointId")?;
            let found: Option<String> = engine
                .conn
                .query_row(
                    "SELECT id FROM relay_host_keys WHERE endpoint_id = ?1 AND state = 'trusted' ORDER BY created_at DESC LIMIT 1",
                    params![endpoint_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(ApiError::from)?;
            Some(found.ok_or_else(|| {
                ApiError::validation(format!(
                    "Endpoint '{endpoint_id}' has no trusted host key to rotate"
                ))
            })?)
        }
    };
    let old_id = old_id.unwrap();
    let (endpoint_id, old_fp): (String, String) = engine
        .conn
        .query_row(
            "SELECT endpoint_id, fingerprint FROM relay_host_keys WHERE id = ?1",
            params![old_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(ApiError::from)?;
    if old_fp == fingerprint {
        return load_hostkey(engine, &old_id);
    }
    let id = new_id("hk");
    let now = now_str();
    let id_o = id.clone();
    let old_o = old_id.clone();
    let ep_o = endpoint_id.clone();
    let fp_o = fingerprint.clone();
    let alg_o = algorithm.clone();
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE relay_host_keys SET state = 'revoked', revoked_at = ?1, revoked_by = ?2 WHERE id = ?3",
                params![now, ctx_o.username, old_o],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute(
                "INSERT INTO relay_host_keys(id, endpoint_id, fingerprint, algorithm, state, created_by, created_at) VALUES (?1, ?2, ?3, ?4, 'trusted', ?5, ?6)",
                params![id_o, ep_o, fp_o, alg_o, ctx_o.username, now],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            RELAY_HOST_KEY_ROTATED,
            "endpoint",
            &ep_o,
            &ep_o,
            &ctx_o,
            json!({"endpointId": ep_o, "fingerprint": fp_o, "algorithm": alg_o}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.hostkey.rotate",
            &id_o,
            "success",
            &format!("host key rotated for endpoint {ep_o}"),
        )?;
        Ok(())
    })?;
    load_hostkey(engine, &id)
}

/// `relay.hostkey.revoke` — Admin only (`relay:hostkey_trust`).
/// Revokes one trusted key (row kept for audit, state='revoked');
/// it immediately stops matching at dispatch. Idempotent for an
/// already-revoked key.
pub fn rpc_hostkey_revoke(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.hostkey.revoke", Some(PERM_RELAY_HOSTKEY_TRUST))?;
    let id = p_opt(params, "id").or_else(|| p_opt(params, "hostKeyId"))
        .ok_or_else(|| ApiError::validation("id (host key id) is required"))?;
    let row: Option<(String, String)> = engine.conn.query_row(
        "SELECT endpoint_id, state FROM relay_host_keys WHERE id = ?1", params![id],
        |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(ApiError::from)?;
    let (endpoint_id, state) = row.ok_or_else(|| ApiError::validation(format!("Host key not found: {id}")))?;
    if state == "trusted" {
        let now = now_str(); let id_o = id.clone(); let ep_o = endpoint_id.clone(); let ctx_o = ctx.clone();
        in_tx(engine, |engine| {
            engine.conn.execute("UPDATE relay_host_keys SET state = 'revoked', revoked_at = ?1, revoked_by = ?2 WHERE id = ?3 AND state = 'trusted'",
                params![now, ctx_o.username, id_o]).map_err(ApiError::from)?;
            audit_row(&engine.conn, &ctx_o.username, "relay.hostkey.revoke", &id_o, "success",
                &format!("host key revoked for endpoint {ep_o}"))?;
            Ok(())
        })?;
    }
    let mut out = load_hostkey(engine, &id)?;
    out["state"] = json!("revoked");
    Ok(out)
}

// ---------------------------------------------------------------------------
// Evidence (`device_evidence`)
// ---------------------------------------------------------------------------

/// The GIVEN `RelayEvidence` shape for a list row (no content:
/// content is fetched per artifact via `relay.evidence.get`, which
/// enforces the 512 KiB inline limit).
fn evidence_list_json(row: &EvidenceRow) -> Value {
    json!({
        "id": row.id,
        "sha256": row.sha256,
        "kind": row.kind,
        "recordType": row.record_type,
        "recordId": row.record_id,
        "sizeBytes": row.size_bytes,
        "content": Value::Null,
        "requiresChunked": row.size_bytes > EVIDENCE_INLINE_MAX_BYTES as i64,
        "redacted": row.redacted,
        "createdAt": row.created_at,
    })
}

/// `relay.evidence.list` — the GIVEN `{ evidence, total }` shape.
pub fn rpc_evidence_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "relay.evidence.list",
        Some(PERM_RELAY_EVIDENCE_READ),
    )?;
    let limit = p_limit(params);
    let offset = p_offset(params);
    let record_type = p_opt(params, "recordType");
    let record_id = p_opt(params, "recordId");
    let job_id = p_opt(params, "jobId");
    let mut conds: Vec<String> = vec!["deleted_at IS NULL".to_string()];
    let mut args: Vec<String> = Vec::new();
    if let Some(t) = &record_type {
        conds.push("record_type = ?".to_string());
        args.push(t.clone());
    }
    if let Some(r) = &record_id {
        conds.push("record_id = ?".to_string());
        args.push(r.clone());
    }
    if let Some(j) = &job_id {
        conds.push("job_id = ?".to_string());
        args.push(j.clone());
    }
    let where_sql = format!(" WHERE {}", conds.join(" AND "));
    let total: i64 = engine
        .conn
        .query_row(
            &format!("SELECT COUNT(*) FROM device_evidence{where_sql}"),
            rusqlite::params_from_iter(args.iter()),
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let mut stmt = engine.conn.prepare(&format!(
        "SELECT {EVIDENCE_COLS} FROM device_evidence{where_sql} ORDER BY created_at DESC LIMIT ? OFFSET ?"
    ))?;
    let mut query_args: Vec<rusqlite::types::Value> = args
        .iter()
        .map(|a| rusqlite::types::Value::Text(a.clone()))
        .collect();
    query_args.push(rusqlite::types::Value::Integer(limit));
    query_args.push(rusqlite::types::Value::Integer(offset));
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(query_args.iter()),
            evidence_row_from,
        )
        .map_err(ApiError::from)?;
    let mut evidence: Vec<Value> = Vec::new();
    for r in rows {
        evidence.push(evidence_list_json(&r.map_err(ApiError::from)?));
    }
    Ok(json!({"evidence": evidence, "total": total}))
}

/// `relay.evidence.get` — the GIVEN `RelayEvidence` shape.
/// `content` is the artifact text for artifacts at or under 512 KiB
/// and null when `requiresChunked` is true (fetch via
/// `relay.evidence.getChunk`). A redacted artifact returns null
/// content: the UI shows it as redacted and never renders raw
/// secret material — and the chunked path refuses redacted
/// artifacts for the same reason.
pub fn rpc_evidence_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx =
        engine.require_session(params, "relay.evidence.get", Some(PERM_RELAY_EVIDENCE_READ))?;
    let evidence_id = p_req(params, "evidenceId").or_else(|_| p_req(params, "id"))?;
    let row = load_evidence(&engine.conn, evidence_id)?
        .ok_or_else(|| ApiError::validation(format!("Evidence not found: {evidence_id}")))?;
    let mut out = evidence_list_json(&row);
    if !row.redacted && row.size_bytes <= EVIDENCE_INLINE_MAX_BYTES as i64 {
        let bytes = read_evidence_bytes(engine, &row)?;
        out["content"] = json!(String::from_utf8_lossy(&bytes).into_owned());
        out["requiresChunked"] = json!(false);
    }
    Ok(out)
}

/// `relay.evidence.getChunk` — the GIVEN `RelayEvidenceChunk`
/// shape. `base64` is the chunk bytes base64-encoded; the caller
/// advances by the returned `length`, never by the request.
/// Redacted artifacts are refused (chunked fetch would reassemble
/// the artifact the UI must never render).
pub fn rpc_evidence_get_chunk(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "relay.evidence.getChunk",
        Some(PERM_RELAY_EVIDENCE_READ),
    )?;
    let evidence_id = p_req(params, "evidenceId").or_else(|_| p_req(params, "id"))?;
    let offset = params
        .get("offset")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);
    let length = params
        .get("length")
        .and_then(|v| v.as_i64())
        .unwrap_or(EVIDENCE_CHUNK_MAX_BYTES as i64)
        .clamp(1, EVIDENCE_CHUNK_MAX_BYTES as i64);
    let row = load_evidence(&engine.conn, evidence_id)?
        .ok_or_else(|| ApiError::validation(format!("Evidence not found: {evidence_id}")))?;
    if row.redacted {
        return Err(ApiError::validation(
            "Evidence is redacted at store time; chunked fetch is not offered for redacted artifacts",
        ));
    }
    if offset >= row.size_bytes {
        return Err(ApiError::validation(format!(
            "offset {offset} is past the end of the artifact ({} bytes)",
            row.size_bytes
        )));
    }
    let bytes = read_evidence_bytes(engine, &row)?;
    let start = offset as usize;
    let end = ((offset + length) as usize).min(bytes.len());
    let chunk = &bytes[start..end];
    Ok(json!({
        "evidenceId": row.id,
        "offset": offset,
        "length": chunk.len(),
        "base64": data_encoding::BASE64.encode(chunk),
    }))
}

/// `relay.evidence.delete` — Admin only (`relay:evidence_read`).
/// Soft-delete: the row is marked deleted (audited); the
/// content-addressed file is removed only when no other live row
/// references the same hash (several rows may share one file).
/// There is no `evidence_deleted` event in v18, so no event is
/// emitted — the audit row is the record of the deletion.
pub fn rpc_evidence_delete(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "relay.evidence.delete",
        Some(PERM_RELAY_EVIDENCE_READ),
    )?;
    let evidence_id = p_req(params, "evidenceId").or_else(|_| p_req(params, "id"))?;
    let row = load_evidence(&engine.conn, evidence_id)?
        .ok_or_else(|| ApiError::validation(format!("Evidence not found: {evidence_id}")))?;
    let id_o = row.id.clone();
    let sha_o = row.sha256.clone();
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE device_evidence SET deleted_at = ?1, deleted_by = ?2 WHERE id = ?3",
                params![now_str(), ctx_o.username, id_o],
            )
            .map_err(ApiError::from)?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.evidence.delete",
            &id_o,
            "success",
            &format!("evidence deleted (sha256 {sha_o})"),
        )?;
        Ok(())
    })?;
    let remaining: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM device_evidence WHERE sha256 = ?1 AND deleted_at IS NULL",
            params![sha_o],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if remaining == 0 {
        let path = evidence_path(&engine.data_dir, &sha_o);
        let _ = std::fs::remove_file(path);
    }
    Ok(json!({"id": id_o, "deleted": true}))
}

// ---------------------------------------------------------------------------
// Endpoints (`device_endpoints`)
// ---------------------------------------------------------------------------

/// The GIVEN `RelayEndpoint` shape. `platform` comes from the CI's
/// platform facts and `groupId` from the CI's relay group — the
/// endpoint row itself holds neither.
fn endpoint_public_json(engine: &Engine, endpoint_id: &str) -> Result<Value, ApiError> {
    let row = engine
        .conn
        .query_row(
            "SELECT id, ci_id, kind, address, port, transport, is_primary, state, created_at, tls_verify FROM device_endpoints WHERE id = ?1",
            params![endpoint_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, i64>(9)? != 0,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Endpoint not found: {endpoint_id}")))?;
    let (id, ci_id, kind, address, port, transport, is_primary, state, created_at, tls_verify) = row;
    let platform: Option<String> = engine
        .conn
        .query_row(
            "SELECT platform FROM device_platform_facts WHERE ci_id = ?1",
            params![ci_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    let group_id: Option<String> = engine
        .conn
        .query_row(
            "SELECT group_id FROM relay_group_members WHERE ci_id = ?1",
            params![ci_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    Ok(json!({
        "id": id,
        "ciId": ci_id,
        "kind": kind,
        "host": address.clone(),
        "address": address,
        "port": port,
        "transport": transport,
        "tlsVerify": tls_verify,
        "isPrimary": is_primary == 1,
        "platform": platform,
        "groupId": group_id,
        "state": state,
        "createdAt": created_at,
    }))
}

/// `relay.endpoint.create` — Admin only. Emits both the CMDB
/// endpoint event and the relay endpoint event in one transaction.
pub fn rpc_endpoint_create(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.endpoint.create", Some(PERM_RELAY_MANAGE))?;
    let ci_id = p_req(params, "ciId")?.to_string();
    if !ci_exists(&engine.conn, &ci_id)? {
        return Err(ApiError::validation(format!(
            "CI not found: {ci_id} (endpoints attach to real CMDB CIs)"
        )));
    }
    let kind = p_req(params, "kind")?.to_string();
    let address = p_req(params, "address")?.trim().to_string();
    let port = params.get("port").and_then(|v| v.as_i64()).unwrap_or(22);
    if !(1..=65535).contains(&port) {
        return Err(ApiError::validation(format!(
            "port must be 1-65535 (got {port})"
        )));
    }
    let transport = match p_opt(params, "transport") {
        Some(raw) => normalize_relay_transport(&raw).ok_or_else(|| {
            ApiError::validation(format!("transport must be ssh|tcp-cli|eapi (got '{raw}')"))
        })?,
        None => "ssh".to_string(),
    };
    let tls_verify = params.get("tlsVerify").and_then(|v| v.as_bool()).unwrap_or(true);
    if !tls_verify && transport != "eapi" {
        return Err(ApiError::validation(
            "tlsVerify:false is an eapi-only lab opt-out; refused for other transports"));
    }
    let is_primary = params
        .get("isPrimary")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let id = new_id("ep");
    let now = now_str();
    let id_o = id.clone();
    let ci_o = ci_id.clone();
    let kind_o = kind.clone();
    let addr_o = address.clone();
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        if is_primary {
            engine
                .conn
                .execute(
                    "UPDATE device_endpoints SET is_primary = 0 WHERE ci_id = ?1 AND kind = ?2",
                    params![ci_o, kind_o],
                )
                .map_err(ApiError::from)?;
        }
        engine
            .conn
            .execute(
                "INSERT INTO device_endpoints(id, ci_id, kind, address, port, transport, tls_verify, is_primary, state, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'active', ?9, ?10, ?9, ?10)",
                params![id_o, ci_o, kind_o, addr_o, port, transport, tls_verify as i64, if is_primary { 1 } else { 0 }, ctx_o.username, now],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            CMDB_ENDPOINT_CREATED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "endpointId": id_o, "kind": kind_o, "state": "active"}),
        )?;
        emit_relay_event(
            &engine.conn,
            RELAY_ENDPOINT_CHANGED,
            "endpoint",
            &id_o,
            &id_o,
            &ctx_o,
            json!({"endpointId": id_o, "ciId": ci_o, "kind": kind_o, "state": "active"}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.endpoint.create",
            &id_o,
            "success",
            &format!("endpoint created for CI {ci_o} ({addr_o}:{port})"),
        )?;
        Ok(())
    })?;
    endpoint_public_json(engine, &id)
}

/// `relay.endpoint.list` — bare array (the UI assumes this shape).
pub fn rpc_endpoint_list(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "relay.endpoint.list", Some(PERM_RELAY_READ))?;
    let ci_id = p_opt(params, "ciId");
    let kind = p_opt(params, "kind");
    let state = p_opt(params, "state");
    let mut stmt = engine.conn.prepare(
        "SELECT id FROM device_endpoints WHERE (?1 IS NULL OR ci_id = ?1) AND (?2 IS NULL OR kind = ?2) AND (?3 IS NULL OR state = ?3) ORDER BY created_at ASC",
    )?;
    let rows = stmt
        .query_map(params![ci_id, kind, state], |r| r.get::<_, String>(0))
        .map_err(ApiError::from)?;
    let mut out: Vec<Value> = Vec::new();
    for r in rows {
        out.push(endpoint_public_json(engine, &r.map_err(ApiError::from)?)?);
    }
    Ok(Value::Array(out))
}

/// `relay.endpoint.get`.
pub fn rpc_endpoint_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(params, "relay.endpoint.get", Some(PERM_RELAY_READ))?;
    let endpoint_id = p_req(params, "endpointId").or_else(|_| p_req(params, "id"))?;
    endpoint_public_json(engine, endpoint_id)
}

/// `relay.endpoint.update` — Admin only. `state` may move between
/// `active` and `suspended` here; retiring goes through
/// `relay.endpoint.retire` (it emits the retired event).
pub fn rpc_endpoint_update(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.endpoint.update", Some(PERM_RELAY_MANAGE))?;
    let endpoint_id = p_req(params, "endpointId")
        .or_else(|_| p_req(params, "id"))?
        .to_string();
    let current: (String, String) = engine
        .conn
        .query_row(
            "SELECT ci_id, kind FROM device_endpoints WHERE id = ?1",
            params![endpoint_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Endpoint not found: {endpoint_id}")))?;
    let (ci_id, kind) = current;
    let address = p_opt(params, "address").map(|a| a.trim().to_string());
    let port = params.get("port").and_then(|v| v.as_i64());
    if let Some(p) = port {
        if !(1..=65535).contains(&p) {
            return Err(ApiError::validation(format!(
                "port must be 1-65535 (got {p})"
            )));
        }
    }
    let transport = match p_opt(params, "transport") {
        Some(raw) => Some(normalize_relay_transport(&raw).ok_or_else(|| {
            ApiError::validation(format!("transport must be ssh|tcp-cli|eapi (got '{raw}')"))
        })?),
        None => None,
    };
    let new_kind = p_opt(params, "kind");
    let is_primary = params.get("isPrimary").and_then(|v| v.as_bool());
    let state = p_opt(params, "state");
    if let Some(s) = &state {
        if !["active", "suspended"].contains(&s.as_str()) {
            return Err(ApiError::validation(
                "endpoint state may only move between active and suspended here; retire via relay.endpoint.retire",
            ));
        }
    }
    if address.is_none()
        && port.is_none()
        && transport.is_none()
        && new_kind.is_none()
        && is_primary.is_none()
        && state.is_none()
    {
        return Err(ApiError::validation(
            "relay.endpoint.update needs at least one field to change (address, port, transport, kind, isPrimary, state)",
        ));
    }
    let id_o = endpoint_id.clone();
    let ci_o = ci_id.clone();
    let kind_o = new_kind.clone().unwrap_or_else(|| kind.clone());
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        if is_primary == Some(true) {
            engine
                .conn
                .execute(
                    "UPDATE device_endpoints SET is_primary = 0 WHERE ci_id = ?1 AND kind = ?2 AND id != ?3",
                    params![ci_o, kind_o, id_o],
                )
                .map_err(ApiError::from)?;
        }
        // One UPDATE per supplied field (rusqlite has no dynamic
        // SET builder; each field is its own statement, all inside
        // this transaction).
        if let Some(a) = &address {
            engine.conn.execute(
                "UPDATE device_endpoints SET address = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![a, ctx_o.username, now_str(), id_o],
            ).map_err(ApiError::from)?;
        }
        if let Some(p) = port {
            engine.conn.execute(
                "UPDATE device_endpoints SET port = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![p, ctx_o.username, now_str(), id_o],
            ).map_err(ApiError::from)?;
        }
        if let Some(t) = &transport {
            engine.conn.execute(
                "UPDATE device_endpoints SET transport = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![t, ctx_o.username, now_str(), id_o],
            ).map_err(ApiError::from)?;
        }
        if let Some(k) = &new_kind {
            engine.conn.execute(
                "UPDATE device_endpoints SET kind = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![k, ctx_o.username, now_str(), id_o],
            ).map_err(ApiError::from)?;
        }
        if let Some(ip) = is_primary {
            engine.conn.execute(
                "UPDATE device_endpoints SET is_primary = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![if ip { 1 } else { 0 }, ctx_o.username, now_str(), id_o],
            ).map_err(ApiError::from)?;
        }
        if let Some(s) = &state {
            engine.conn.execute(
                "UPDATE device_endpoints SET state = ?1, updated_by = ?2, updated_at = ?3 WHERE id = ?4",
                params![s, ctx_o.username, now_str(), id_o],
            ).map_err(ApiError::from)?;
        }
        emit_relay_event(
            &engine.conn,
            CMDB_ENDPOINT_UPDATED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "endpointId": id_o, "kind": kind_o, "state": state}),
        )?;
        emit_relay_event(
            &engine.conn,
            RELAY_ENDPOINT_CHANGED,
            "endpoint",
            &id_o,
            &id_o,
            &ctx_o,
            json!({"endpointId": id_o, "ciId": ci_o, "kind": kind_o, "state": state}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.endpoint.update",
            &id_o,
            "success",
            "endpoint updated",
        )?;
        Ok(())
    })?;
    endpoint_public_json(engine, &endpoint_id)
}

/// `relay.endpoint.retire` — Admin only. Terminal for the endpoint
/// (jobs resolve to active endpoints only, so a retired endpoint is
/// never dispatched to again).
pub fn rpc_endpoint_retire(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "relay.endpoint.retire", Some(PERM_RELAY_MANAGE))?;
    let endpoint_id = p_req(params, "endpointId")
        .or_else(|_| p_req(params, "id"))?
        .to_string();
    let current: (String, String, String) = engine
        .conn
        .query_row(
            "SELECT ci_id, kind, state FROM device_endpoints WHERE id = ?1",
            params![endpoint_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Endpoint not found: {endpoint_id}")))?;
    let (ci_id, kind, state) = current;
    if state == "retired" {
        return endpoint_public_json(engine, &endpoint_id);
    }
    let id_o = endpoint_id.clone();
    let ci_o = ci_id.clone();
    let kind_o = kind.clone();
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE device_endpoints SET state = 'retired', is_primary = 0, updated_by = ?1, updated_at = ?2 WHERE id = ?3",
                params![ctx_o.username, now_str(), id_o],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            CMDB_ENDPOINT_RETIRED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "endpointId": id_o, "kind": kind_o, "state": "retired"}),
        )?;
        emit_relay_event(
            &engine.conn,
            RELAY_ENDPOINT_CHANGED,
            "endpoint",
            &id_o,
            &id_o,
            &ctx_o,
            json!({"endpointId": id_o, "ciId": ci_o, "kind": kind_o, "state": "retired"}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.endpoint.retire",
            &id_o,
            "success",
            "endpoint retired",
        )?;
        Ok(())
    })?;
    endpoint_public_json(engine, &endpoint_id)
}

// ---------------------------------------------------------------------------
// Device facts / credentials / baseline
// ---------------------------------------------------------------------------

fn platform_facts_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "ciId": r.get::<_, String>(0)?,
        "platform": r.get::<_, String>(1)?,
        "facts": {
            "platform": r.get::<_, String>(1)?,
            "platformVersion": r.get::<_, Option<String>>(2)?,
            "model": r.get::<_, Option<String>>(3)?,
            "serial": r.get::<_, Option<String>>(4)?,
            "source": r.get::<_, String>(5)?,
            "confidence": r.get::<_, String>(6)?,
        },
        "updatedAt": r.get::<_, String>(7)?,
    }))
}

/// `relay.device.setPlatformFacts` — Admin only. Upserts the facts
/// row (source defaults to `manual`); emits the CMDB facts event.
pub fn rpc_device_set_platform_facts(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "relay.device.setPlatformFacts",
        Some(PERM_RELAY_MANAGE),
    )?;
    let ci_id = p_req(params, "ciId")?.to_string();
    if !ci_exists(&engine.conn, &ci_id)? {
        return Err(ApiError::validation(format!(
            "CI not found: {ci_id} (platform facts attach to real CMDB CIs)"
        )));
    }
    let platform = p_req(params, "platform")?.to_string();
    let platform_version = p_opt(params, "platformVersion");
    let model = p_opt(params, "model");
    let serial = p_opt(params, "serial").or_else(|| p_opt(params, "serialFromDevice"));
    let source = p_opt(params, "source").unwrap_or_else(|| "manual".to_string());
    let confidence = p_opt(params, "confidence").unwrap_or_else(|| "unverified".to_string());
    if !["unverified", "single-source", "multi-source", "verified"].contains(&confidence.as_str()) {
        return Err(ApiError::validation(format!(
            "confidence must be unverified, single-source, multi-source, or verified (got '{confidence}')"
        )));
    }
    let ci_o = ci_id.clone();
    let plat_o = platform.clone();
    let ctx_o = ctx.clone();
    let now = now_str();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO device_platform_facts(ci_id, platform, platform_version, model, serial_from_device, source, collected_at, confidence, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?7) ON CONFLICT(ci_id) DO UPDATE SET platform = excluded.platform, platform_version = excluded.platform_version, model = excluded.model, serial_from_device = excluded.serial_from_device, source = excluded.source, collected_at = excluded.collected_at, confidence = excluded.confidence, updated_by = excluded.updated_by, updated_at = excluded.updated_at",
                params![ci_o, plat_o, platform_version, model, serial, source, now, confidence, ctx_o.username],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            CMDB_PLATFORM_FACTS_UPDATED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "platform": plat_o, "source": source}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.device.setPlatformFacts",
            &ci_o,
            "success",
            &format!("platform facts set for CI (platform {plat_o})"),
        )?;
        Ok(())
    })?;
    rpc_device_get_platform_facts(engine, params)
}

/// `relay.device.getPlatformFacts`.
pub fn rpc_device_get_platform_facts(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "relay.device.getPlatformFacts",
        Some(PERM_RELAY_READ),
    )?;
    let ci_id = p_req(params, "ciId")?;
    engine
        .conn
        .query_row(
            "SELECT ci_id, platform, platform_version, model, serial_from_device, source, confidence, updated_at FROM device_platform_facts WHERE ci_id = ?1",
            params![ci_id],
            platform_facts_json,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::validation(format!(
                "No platform facts for CI '{ci_id}' (run inventory.collect first, or set them with relay.device.setPlatformFacts)"
            ))
        })
}

fn credential_public_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "ciId": r.get::<_, String>(1)?,
        "endpointId": r.get::<_, Option<String>>(2)?,
        "credentialRef": r.get::<_, String>(3)?,
        "kind": r.get::<_, String>(4)?,
        "privilege": r.get::<_, String>(5)?,
        "state": r.get::<_, String>(6)?,
        "createdAt": r.get::<_, String>(7)?,
        // Step 17 release (v20): real timestamps from the v20
        // columns — revokedAt was always null before v20 because
        // the v18 table had no revoked_at column.
        "revokedAt": r.get::<_, Option<String>>(8)?,
        "supersededAt": r.get::<_, Option<String>>(9)?,
        "supersededBy": r.get::<_, Option<String>>(10)?,
    }))
}

fn load_credential(engine: &Engine, credential_id: &str) -> Result<Value, ApiError> {
    engine
        .conn
        .query_row(
            "SELECT id, ci_id, endpoint_id, secret_ref, kind, privilege, state, created_at, revoked_at, superseded_at, superseded_by FROM device_credentials WHERE id = ?1",
            params![credential_id],
            credential_public_json,
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Device credential not found: {credential_id}")))
}

/// `relay.device.setCredential` — Admin only. Binds a credential
/// reference to a CI: either `secretRef` (an existing secret id,
/// validated) or `value` (stored as a new AES-256-GCM secret row in
/// the same transaction — the plaintext is encrypted immediately
/// and is never logged, evented, or returned). The response names
/// the reference only; the value is never returned.
///
/// Optional `supersedeExisting` (default false): when true, the
/// insert supersedes existing active credentials in the same
/// (ci_id, endpoint_id) scope in the same transaction, so the new
/// credential is the one job resolution returns. When absent or
/// false, behaviour is unchanged — earlier credentials stay
/// active and resolution returns the newest (Step 17 release,
/// v20: newest-active-wins).
pub fn rpc_device_set_credential(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    crate::vault::check_migration_fence(&engine.conn)?;
    let ctx = engine.require_session(
        params,
        "relay.device.setCredential",
        Some(PERM_RELAY_MANAGE),
    )?;
    let ci_id = p_req(params, "ciId")?.to_string();
    if !ci_exists(&engine.conn, &ci_id)? {
        return Err(ApiError::validation(format!(
            "CI not found: {ci_id} (credentials attach to real CMDB CIs)"
        )));
    }
    let endpoint_id = p_opt(params, "endpointId");
    if let Some(ep) = &endpoint_id {
        let owner: Option<String> = engine
            .conn
            .query_row(
                "SELECT ci_id FROM device_endpoints WHERE id = ?1",
                params![ep],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        if owner.as_deref() != Some(ci_id.as_str()) {
            return Err(ApiError::validation(format!(
                "Endpoint '{ep}' does not belong to CI '{ci_id}'"
            )));
        }
    }
    let secret_ref_opt = p_opt(params, "secretRef");
    let value_opt = p_opt(params, "value");
    if secret_ref_opt.is_some() && value_opt.is_some() {
        return Err(ApiError::validation(
            "relay.device.setCredential takes either secretRef or value, not both",
        ));
    }
    let kind = p_opt(params, "kind").unwrap_or_else(|| "password".to_string());
    let privilege = p_opt(params, "privilege").unwrap_or_else(|| "read-only".to_string());
    let username = p_opt(params, "username").unwrap_or_default();
    let expires_at = p_opt(params, "expiresAt");
    // Step 17 release (v20): optional `supersedeExisting`
    // (default false — unchanged behaviour when absent). When
    // true, the insert supersedes existing active credentials in
    // the same (ci_id, endpoint_id) scope in the same
    // transaction, so the new credential is the one resolution
    // returns. NULL endpoint matches NULL endpoint only.
    let supersede_existing = params
        .get("supersedeExisting")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    // Resolve the secret reference BEFORE the transaction: an
    // existing ref is validated; a value is encrypted now (the
    // ciphertext is what the transaction stores).
    let secret_ref: String;
    let new_secret: Option<(String, String)> = match (secret_ref_opt, value_opt) {
        (Some(r), None) => {
            let exists: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM secrets WHERE id = ?1",
                    params![r],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            if exists == 0 {
                return Err(ApiError::validation(format!(
                    "Secret not found: {r} (pass an existing secret id as secretRef, or a value to store)"
                )));
            }
            secret_ref = r;
            None
        }
        (None, Some(v)) => {
            // Vault Phase 1: value stored as an envelope-encrypted
            // vault secret; binding created after the credential row.
            let meta = crate::vault::create_secret(
                engine,
                &ctx.username,
                &format!("relay-credential-{}", crypto::new_uuid()),
                "device-credential",
                &ci_id,
                v.as_bytes(),
                None,
                false,
            )?;
            secret_ref = meta["id"].as_str().unwrap_or_default().to_string();
            Some((secret_ref.clone(), String::new()))
        }
        _ => {
            return Err(ApiError::validation(
                "relay.device.setCredential needs secretRef (an existing secret id) or value (stored as a new encrypted secret)",
            ))
        }
    };
    let id = new_id("cred");
    let now = now_str();
    let id_o = id.clone();
    let ci_o = ci_id.clone();
    let ep_o = endpoint_id.clone();
    let ref_o = secret_ref.clone();
    let kind_o = kind.clone();
    let priv_o = privilege.clone();
    let user_o = username.clone();
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        let _ = &new_secret; // vault secret created before the transaction
        engine
            .conn
            .execute(
                "INSERT INTO device_credentials(id, ci_id, endpoint_id, secret_ref, kind, privilege, username, state, expires_at, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'active', ?8, ?9, ?10, ?9, ?10)",
                params![id_o, ci_o, ep_o, ref_o, kind_o, priv_o, user_o, expires_at, ctx_o.username, now],
            )
            .map_err(ApiError::from)?;
        if supersede_existing {
            // NULL-safe scope match: (endpoint_id IS ? OR
            // (endpoint_id IS NULL AND ? IS NULL)).
            engine
                .conn
                .execute(
                    "UPDATE device_credentials SET state = 'superseded', superseded_by = ?1, superseded_at = ?2, updated_by = ?3, updated_at = ?2 WHERE ci_id = ?4 AND state = 'active' AND id != ?1 AND (endpoint_id IS ?5 OR (endpoint_id IS NULL AND ?5 IS NULL))",
                    params![id_o, now, ctx_o.username, ci_o, ep_o],
                )
                .map_err(ApiError::from)?;
        }
        emit_relay_event(
            &engine.conn,
            CMDB_CREDENTIAL_CREATED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "credentialId": id_o, "endpointId": ep_o, "kind": kind_o, "state": "active"}),
        )?;
        emit_relay_event(
            &engine.conn,
            RELAY_CREDENTIAL_REF_CHANGED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "credentialId": id_o, "endpointId": ep_o, "kind": kind_o}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.device.setCredential",
            &id_o,
            "success",
            &format!("device credential bound to CI {ci_o} (reference only; value never stored in clear)"),
        )?;
        Ok(())
    })?;
    // Vault binding for the new credential consumer (idempotent).
    crate::vault::bind(engine, &ctx.username, &secret_ref, "relay", &id)?;
    load_credential(engine, &id)
}

/// `relay.device.listCredentials` — bare array. References only;
/// values are never returned.
pub fn rpc_device_list_credentials(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "relay.device.listCredentials",
        Some(PERM_RELAY_READ),
    )?;
    let ci_id = p_req(params, "ciId")?;
    let mut stmt = engine.conn.prepare(
        "SELECT id, ci_id, endpoint_id, secret_ref, kind, privilege, state, created_at, revoked_at, superseded_at, superseded_by FROM device_credentials WHERE ci_id = ?1 ORDER BY created_at ASC",
    )?;
    let rows = stmt
        .query_map(params![ci_id], credential_public_json)
        .map_err(ApiError::from)?;
    let mut out: Vec<Value> = Vec::new();
    for r in rows {
        out.push(r.map_err(ApiError::from)?);
    }
    Ok(Value::Array(out))
}

/// `relay.device.revokeCredential` — Admin only. Terminal for the
/// reference (jobs resolve to active credentials only). The secret
/// row itself is untouched — revocation is about the binding, not
/// the secret's lifecycle. The revocation timestamp is recorded in
/// `revoked_at` (v20 column) and returned as `revokedAt`; the
/// audit row carries the revocation time as well.
pub fn rpc_device_revoke_credential(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "relay.device.revokeCredential",
        Some(PERM_RELAY_MANAGE),
    )?;
    let credential_id = p_req(params, "credentialId")
        .or_else(|_| p_req(params, "id"))?
        .to_string();
    let current: (String, Option<String>, String) = engine
        .conn
        .query_row(
            "SELECT ci_id, endpoint_id, state FROM device_credentials WHERE id = ?1",
            params![credential_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::validation(format!("Device credential not found: {credential_id}"))
        })?;
    let (ci_id, endpoint_id, state) = current;
    if state == "revoked" {
        return load_credential(engine, &credential_id);
    }
    let id_o = credential_id.clone();
    let ci_o = ci_id.clone();
    let ctx_o = ctx.clone();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE device_credentials SET state = 'revoked', revoked_at = ?2, updated_by = ?1, updated_at = ?2 WHERE id = ?3",
                params![ctx_o.username, now_str(), id_o],
            )
            .map_err(ApiError::from)?;
        emit_relay_event(
            &engine.conn,
            CMDB_CREDENTIAL_REVOKED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "credentialId": id_o, "endpointId": endpoint_id, "state": "revoked"}),
        )?;
        emit_relay_event(
            &engine.conn,
            RELAY_CREDENTIAL_REF_CHANGED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "credentialId": id_o, "endpointId": endpoint_id, "state": "revoked"}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.device.revokeCredential",
            &id_o,
            "success",
            "device credential revoked",
        )?;
        Ok(())
    })?;
    // Vault leases for this credential are revoked with it.
    if let Ok(mut stmt) = engine.conn.prepare(
        "SELECT lease_id FROM vault_leases WHERE consumer_type = 'relay' AND consumer_id = ?1 AND state = 'active'",
    ) {
        if let Ok(rows) = stmt.query_map(params![credential_id], |r| r.get::<_, String>(0)) {
            for lease_id in rows.flatten() {
                crate::vault::revoke_lease(engine, &lease_id);
            }
        }
    }
    load_credential(engine, &credential_id)
}

/// `relay.device.rotateCredential` — Admin only. Explicit
/// rotation of one device credential (Step 17 release, v20):
/// `credentialId` names the credential being rotated FROM — it
/// must exist, belong to the CI, and be in state `active` or
/// `suspended` (a `revoked` or `superseded` credential is refused
/// with VALIDATION_FAILED). The new credential arrives as
/// `secretRef` XOR `value` (same validation as setCredential:
/// an existing ref is validated, a value is encrypted
/// immediately and is never logged, evented, or returned).
/// `kind` / `privilege` / `username` / `endpointId` default to
/// the old credential's values when omitted. `policy` is
/// "supersede" (default) or "revoke": it decides the old row's
/// terminal state.
///
/// One transaction, atomic: insert the new row (state 'active');
/// move the old row to 'superseded' (or 'revoked'), stamping
/// `superseded_by` (new credential id, supersede policy),
/// `superseded_at` (or `revoked_at` for the revoke policy) and
/// `updated_by` / `updated_at`; emit
/// `molecule.relay.credential_rotated` AND the existing
/// `molecule.relay.credential_ref_changed`; audit with actor,
/// old + new credential refs, target CI, rotation timestamp and
/// outcome — never secret material. The response is
/// `load_credential` of the NEW credential.
///
/// Jobs submitted before the rotation keep the old credential
/// id pinned (relay_jobs.credential_id); jobs submitted after
/// resolve (newest-active-wins) and pin the new one.
pub fn rpc_device_rotate_credential(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    crate::vault::check_migration_fence(&engine.conn)?;
    let ctx = engine.require_session(
        params,
        "relay.device.rotateCredential",
        Some(PERM_RELAY_MANAGE),
    )?;
    let old_id = p_req(params, "credentialId")
        .or_else(|_| p_req(params, "id"))?
        .to_string();
    let old: (String, Option<String>, String, String, String, String) = engine
        .conn
        .query_row(
            "SELECT ci_id, endpoint_id, kind, privilege, username, state FROM device_credentials WHERE id = ?1",
            params![old_id],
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
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::validation(format!("Device credential not found: {old_id}")))?;
    let (ci_id, old_endpoint_id, old_kind, old_privilege, old_username, old_state) = old;
    if old_state == "revoked" || old_state == "superseded" {
        return Err(ApiError::validation(format!(
            "relay.device.rotateCredential refuses credential '{old_id}' in state '{old_state}' (only active or suspended credentials can be rotated)"
        )));
    }
    let policy = p_opt(params, "policy").unwrap_or_else(|| "supersede".to_string());
    if policy != "supersede" && policy != "revoke" {
        return Err(ApiError::validation(format!(
            "policy must be 'supersede' or 'revoke' (got '{policy}')"
        )));
    }
    let endpoint_id = match p_opt(params, "endpointId") {
        Some(ep) => Some(ep),
        None => old_endpoint_id.clone(),
    };
    if let Some(ep) = &endpoint_id {
        let owner: Option<String> = engine
            .conn
            .query_row(
                "SELECT ci_id FROM device_endpoints WHERE id = ?1",
                params![ep],
                |r| r.get(0),
            )
            .optional()
            .map_err(ApiError::from)?;
        if owner.as_deref() != Some(ci_id.as_str()) {
            return Err(ApiError::validation(format!(
                "Endpoint '{ep}' does not belong to CI '{ci_id}'"
            )));
        }
    }
    let kind = p_opt(params, "kind").unwrap_or_else(|| old_kind.clone());
    let privilege = p_opt(params, "privilege").unwrap_or_else(|| old_privilege.clone());
    let username = p_opt(params, "username").unwrap_or_else(|| old_username.clone());
    let secret_ref_opt = p_opt(params, "secretRef");
    let value_opt = p_opt(params, "value");
    if secret_ref_opt.is_some() && value_opt.is_some() {
        return Err(ApiError::validation(
            "relay.device.rotateCredential takes either secretRef or value, not both",
        ));
    }
    // Resolve the secret reference BEFORE the transaction, as
    // setCredential does: an existing ref is validated; a value
    // is encrypted now (the ciphertext is what the transaction
    // stores). A failure here leaves the old credential untouched
    // and creates no rows — the rotation is refused, not half
    // applied.
    let secret_ref: String;
    let new_secret: Option<(String, String)> = match (secret_ref_opt, value_opt) {
        (Some(r), None) => {
            let exists: i64 = engine
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM secrets WHERE id = ?1",
                    params![r],
                    |r| r.get(0),
                )
                .map_err(ApiError::from)?;
            if exists == 0 {
                return Err(ApiError::validation(format!(
                    "Secret not found: {r} (pass an existing secret id as secretRef, or a value to store)"
                )));
            }
            secret_ref = r;
            None
        }
        (None, Some(v)) => {
            // Vault Phase 1: value stored as an envelope-encrypted
            // vault secret; binding created after the credential row.
            let meta = crate::vault::create_secret(
                engine,
                &ctx.username,
                &format!("relay-credential-{}", crypto::new_uuid()),
                "device-credential",
                &ci_id,
                v.as_bytes(),
                None,
                false,
            )?;
            secret_ref = meta["id"].as_str().unwrap_or_default().to_string();
            Some((secret_ref.clone(), String::new()))
        }
        _ => {
            return Err(ApiError::validation(
                "relay.device.rotateCredential needs secretRef (an existing secret id) or value (stored as a new encrypted secret)",
            ))
        }
    };
    let new_id = new_id("cred");
    let now = now_str();
    let new_id_o = new_id.clone();
    let old_id_o = old_id.clone();
    let ci_o = ci_id.clone();
    let ep_o = endpoint_id.clone();
    let ref_o = secret_ref.clone();
    let kind_o = kind.clone();
    let priv_o = privilege.clone();
    let user_o = username.clone();
    let ctx_o = ctx.clone();
    let policy_o = policy.clone();
    let old_state_o = if policy == "revoke" {
        "revoked".to_string()
    } else {
        "superseded".to_string()
    };
    in_tx(engine, |engine| {
        let _ = &new_secret; // vault secret created before the transaction
        engine
            .conn
            .execute(
                "INSERT INTO device_credentials(id, ci_id, endpoint_id, secret_ref, kind, privilege, username, state, expires_at, created_by, created_at, updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'active', NULL, ?8, ?9, ?8, ?9)",
                params![new_id_o, ci_o, ep_o, ref_o, kind_o, priv_o, user_o, ctx_o.username, now],
            )
            .map_err(ApiError::from)?;
        // The old row moves to its terminal state in the same
        // transaction. `superseded_by` names the new credential
        // for the supersede policy; the revoke policy stamps
        // `revoked_at` instead.
        if policy_o == "revoke" {
            engine
                .conn
                .execute(
                    "UPDATE device_credentials SET state = 'revoked', revoked_at = ?1, updated_by = ?2, updated_at = ?1 WHERE id = ?3",
                    params![now, ctx_o.username, old_id_o],
                )
                .map_err(ApiError::from)?;
        } else {
            engine
                .conn
                .execute(
                    "UPDATE device_credentials SET state = 'superseded', superseded_by = ?1, superseded_at = ?2, updated_by = ?3, updated_at = ?2 WHERE id = ?4",
                    params![new_id_o, now, ctx_o.username, old_id_o],
                )
                .map_err(ApiError::from)?;
        }
        emit_relay_event(
            &engine.conn,
            CMDB_CREDENTIAL_CREATED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "credentialId": new_id_o, "endpointId": ep_o, "kind": kind_o, "state": "active"}),
        )?;
        emit_relay_event(
            &engine.conn,
            RELAY_CREDENTIAL_ROTATED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "oldCredentialId": old_id_o, "newCredentialId": new_id_o, "credentialId": new_id_o, "endpointId": ep_o, "kind": kind_o, "state": old_state_o}),
        )?;
        emit_relay_event(
            &engine.conn,
            RELAY_CREDENTIAL_REF_CHANGED,
            "ci",
            &ci_o,
            &ci_o,
            &ctx_o,
            json!({"ciId": ci_o, "credentialId": new_id_o, "endpointId": ep_o, "kind": kind_o}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.device.rotateCredential",
            &new_id_o,
            "success",
            &format!("device credential rotated for CI {ci_o} (old {old_id_o} -> new {new_id_o}, policy {policy_o}, old state {old_state_o}; references only, value never stored in clear)"),
        )?;
        Ok(())
    })?;
    crate::vault::bind(engine, &ctx.username, &secret_ref, "relay", &new_id)?;
    load_credential(engine, &new_id)
}

/// Baseline eligibility for `relay.device.compareBaseline` (Step 17
/// release FIX 3). A failed or incomplete inventory job must NEVER
/// qualify as a baseline: `closed` covers both outcomes, so the job
/// row's status alone says nothing about whether the facts it
/// collected are usable. Returns `(eligible, reason)` — `reason` is
/// `None` when eligible, else the human-readable ineligibility
/// reason (ids/codes only, never free text from a device).
///
/// Checks, in order:
/// 1. The job exists, is `inventory.collect`, is `closed`, and the
///    stored result's target entry for this CI has outcome status
///    `completed` with no failureKind/failureCode. Finding the entry
///    by `ciId` IS the target-identity-match check: a job whose
///    result targets a different CI has no entry for this CI.
/// 2. Valid inventory result: `result_json` parses and the matched
///    entry carries a `facts` object.
/// 3. Required fields present: `facts.platform`, `facts.model` and
///    `facts.serial` are non-empty strings.
/// 4. Evidence integrity: every id in the entry's `evidenceIds`
///    resolves to a live `device_evidence` row (`deleted_at IS
///    NULL`) whose sha256 matches the stored content-addressed
///    bytes (the same hash-on-read the evidence store applies in
///    `read_evidence_bytes`). An entry with no evidence references
///    passes vacuously — the inventory evidence is the facts
///    themselves.
///
/// DECISION (Step 17 release, user-ordered): `platformVersion` is
/// NOT required for eligibility. It is compared when present on
/// both sides, but a device may legitimately lack a version;
/// platform/model/serial are the identity fields and ARE required.
fn baseline_eligibility(engine: &Engine, job_id: &str, ci_id: &str) -> (bool, Option<String>) {
    let ineligible = |reason: String| (false, Some(reason));
    let row: Option<(String, String, String)> = match engine
        .conn
        .query_row(
            "SELECT capability, status, result_json FROM relay_jobs WHERE id = ?1",
            params![job_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
    {
        Ok(r) => r,
        Err(e) => return ineligible(format!("baseline job {job_id} could not be read: {e}")),
    };
    let Some((capability, status, result_json)) = row else {
        return ineligible(format!("baseline job {job_id} not found"));
    };
    if capability != "inventory.collect" {
        return ineligible(format!(
            "job {job_id} has capability {capability}, not inventory.collect"
        ));
    }
    if status != "closed" {
        return ineligible(format!("job {job_id} has status {status}, not closed"));
    }
    let result: Value = match serde_json::from_str(&result_json) {
        Ok(v) => v,
        Err(_) => {
            return ineligible(format!("job {job_id} has an unparsable stored result"));
        }
    };
    let entry = result
        .get("targets")
        .and_then(|t| t.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|t| t.get("ciId").and_then(|c| c.as_str()) == Some(ci_id))
        });
    let Some(entry) = entry else {
        return ineligible("result has no target entry for this CI".to_string());
    };
    let outcome = entry.get("status").and_then(|s| s.as_str()).unwrap_or("");
    let failure_kind = entry
        .get("failureKind")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let failure_code = entry
        .get("failureCode")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if outcome != "completed" || !failure_kind.is_empty() || !failure_code.is_empty() {
        return ineligible(format!(
            "target outcome for this CI is '{outcome}' (failureKind {}, failureCode {})",
            if failure_kind.is_empty() {
                "none"
            } else {
                failure_kind
            },
            if failure_code.is_empty() {
                "none"
            } else {
                failure_code
            },
        ));
    }
    // Facts contract (three-layer, issue #13): the stored facts
    // must normalize to a valid three-layer object (schema_version
    // 1 with vendor + platform + common.model + common.serial_number).
    // Legacy flat stored facts normalize too, so v19/v20 baselines
    // stay eligible; a null, malformed or identity-less facts value
    // is never eligible. The identity fields are guaranteed by the
    // normalization itself, so there is no separate field loop.
    let Some(_facts) = entry.get("facts").and_then(normalize_inventory_facts) else {
        return ineligible(format!(
            "target entry has no valid facts object (three-layer schema_version 1 with model + serial_number, or a normalizable legacy flat shape): {}",
            describe_facts_defect(entry.get("facts")),
        ));
    };
    if let Some(ids) = entry.get("evidenceIds").and_then(|v| v.as_array()) {
        for id in ids {
            let Some(id) = id.as_str() else {
                return ineligible("target entry has a malformed evidence reference".to_string());
            };
            let row: Option<(String, String)> = match engine
                .conn
                .query_row(
                    "SELECT sha256, storage_ref FROM device_evidence WHERE id = ?1 AND deleted_at IS NULL",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
            {
                Ok(r) => r,
                Err(e) => {
                    return ineligible(format!("evidence {id} could not be read: {e}"));
                }
            };
            let Some((sha256, storage_ref)) = row else {
                return ineligible(format!(
                    "evidence {id} referenced by the baseline is missing or deleted"
                ));
            };
            if sha256.is_empty() {
                return ineligible(format!("evidence {id} has no recorded sha256"));
            }
            let path = engine.data_dir.join(&storage_ref);
            let bytes = match std::fs::read(&path) {
                Ok(b) => b,
                Err(_) => {
                    return ineligible(format!(
                        "evidence {id} file is missing from the evidence store"
                    ));
                }
            };
            if crypto::sha256_hex(&String::from_utf8_lossy(&bytes)) != sha256 {
                return ineligible(format!(
                    "evidence {id} file hash does not match its recorded sha256"
                ));
            }
        }
    }
    (true, None)
}

/// `relay.device.compareBaseline` — read-only. There is no stored
/// baseline table in Step 16, so the baseline is the CI's latest
/// ELIGIBLE `inventory.collect` job (or the job named by
/// `baselineId`, validated for eligibility too): the stored platform
/// facts are compared field-by-field against the facts that job
/// collected. A CI whose facts were edited after collection (via
/// `relay.device.setPlatformFacts`) shows up here as drift — which
/// is exactly what a baseline comparison is for. `matches` is true
/// only when every compared field agrees; `differences` names the
/// field and both sides (ids/codes only, never free text).
///
/// Eligibility (Step 17 release FIX 3 — see `baseline_eligibility`):
/// a failed or incomplete inventory job NEVER qualifies as a
/// baseline. The default lookup walks the CI's closed
/// `inventory.collect` jobs newest-first and takes the first
/// eligible one, so a failed inventory leaves the previous valid
/// baseline unchanged instead of comparing against its (empty)
/// facts. When no closed job is eligible the call fails with
/// VALIDATION_FAILED naming the latest job's ineligibility reason;
/// an explicit `baselineId` naming an ineligible job is refused
/// with the same reason. `eligible: true` in the success response
/// marks that the chosen baseline passed the check.
///
/// Facts contract (three-layer, issue #13): both sides are
/// normalized to the three-layer shape before comparison. Common
/// facts (platform / os_version / model / serial_number) are always
/// compared. Vendor-specific facts are compared ONLY when the
/// baseline snapshot and the current snapshot (the newest eligible
/// inventory job's stored facts) share vendor, platform and
/// schema_version; otherwise `vendorSpecificCompared` is false and
/// no vendor difference is reported. Legacy flat stored facts
/// normalize on read, so v19/v20 baselines keep working.
pub fn rpc_device_compare_baseline(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "relay.device.compareBaseline",
        Some(PERM_RELAY_READ),
    )?;
    let ci_id = p_req(params, "ciId")?.to_string();
    let stored: (String, Option<String>, Option<String>, Option<String>) = engine
        .conn
        .query_row(
            "SELECT platform, platform_version, model, serial_from_device FROM device_platform_facts WHERE ci_id = ?1",
            params![ci_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::validation(format!(
                "No platform facts for CI '{ci_id}' (run inventory.collect first, or set them with relay.device.setPlatformFacts)"
            ))
        })?;
    let baseline_job_id: String = match p_opt(params, "baselineId") {
        Some(id) => {
            let row: Option<(String, String)> = engine
                .conn
                .query_row(
                    "SELECT capability, status FROM relay_jobs WHERE id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(ApiError::from)?;
            match row {
                Some((cap, status)) if cap == "inventory.collect" && status == "closed" => {
                    // FIX 3: capability + status are necessary, not
                    // sufficient — the named job must also be
                    // eligible (a failed inventory is closed too).
                    let (eligible, reason) = baseline_eligibility(engine, &id, &ci_id);
                    if !eligible {
                        return Err(ApiError::validation(format!(
                            "baselineId '{id}' is not an eligible inventory baseline: {}",
                            reason.unwrap_or_else(|| "unknown reason".to_string())
                        )));
                    }
                    id
                }
                Some((cap, status)) => {
                    return Err(ApiError::validation(format!(
                        "baselineId '{id}' is not a completed inventory.collect job (capability {cap}, status {status})"
                    )))
                }
                None => {
                    return Err(ApiError::validation(format!(
                        "Baseline job not found: {id}"
                    )))
                }
            }
        }
        None => {
            // FIX 3: walk the CI's closed inventory.collect jobs
            // newest-first and take the FIRST eligible one — a
            // failed or incomplete inventory never qualifies, and
            // the previous valid baseline is kept instead.
            let ids: Vec<String> = {
                let mut stmt = engine
                    .conn
                    .prepare(
                        "SELECT id FROM relay_jobs WHERE ci_id = ?1 AND capability = 'inventory.collect' AND status = 'closed' ORDER BY finished_at DESC, created_at DESC",
                    )
                    .map_err(ApiError::from)?;
                let rows = stmt
                    .query_map(params![ci_id], |r| r.get(0))
                    .map_err(ApiError::from)?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r.map_err(ApiError::from)?);
                }
                out
            };
            if ids.is_empty() {
                return Err(ApiError::validation(format!(
                    "No inventory baseline for CI '{ci_id}' yet (run inventory.collect first)"
                )));
            }
            let mut latest: Option<(String, String)> = None;
            let mut chosen: Option<String> = None;
            for id in ids {
                let (eligible, reason) = baseline_eligibility(engine, &id, &ci_id);
                if eligible {
                    chosen = Some(id);
                    break;
                }
                if latest.is_none() {
                    latest = Some((id, reason.unwrap_or_else(|| "unknown reason".to_string())));
                }
            }
            match chosen {
                Some(id) => id,
                None => {
                    let (latest_id, latest_reason) =
                        latest.expect("ids non-empty, so latest is set");
                    return Err(ApiError::validation(format!(
                        "No eligible inventory baseline for CI '{ci_id}': latest inventory.collect job {latest_id} is not eligible ({latest_reason}); no earlier eligible baseline exists"
                    )));
                }
            }
        }
    };
    let result_json: String = engine
        .conn
        .query_row(
            "SELECT result_json FROM relay_jobs WHERE id = ?1",
            params![baseline_job_id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    let result: Value = serde_json::from_str(&result_json).unwrap_or(json!({}));
    // The baseline job passed eligibility, so its stored facts
    // normalize to a valid three-layer object; normalize defensively
    // here too — an unnormalizable snapshot compares as empty
    // (every field differs, matches=false), never as a pass.
    let facts = result
        .get("targets")
        .and_then(|t| t.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|t| t.get("ciId").and_then(|c| c.as_str()) == Some(ci_id.as_str()))
        })
        .and_then(|t| t.get("facts"))
        .and_then(normalize_inventory_facts)
        .unwrap_or(json!({}));
    let (platform, platform_version, model, serial) = stored;
    let mut differences: Vec<Value> = Vec::new();
    let compare =
        |field: &str, expected: Option<&str>, actual: Option<&str>, out: &mut Vec<Value>| {
            let e = expected.unwrap_or("");
            let a = actual.unwrap_or("");
            if e != a {
                out.push(json!({"field": field, "expected": e, "actual": a}));
            }
        };
    // Common facts: compared whenever both sides carry them (the
    // stored row is the flat device_platform_facts identity).
    let common = facts.get("common").and_then(|c| c.as_object());
    compare(
        "platform",
        facts.get("platform").and_then(|v| v.as_str()),
        Some(platform.as_str()),
        &mut differences,
    );
    compare(
        "platformVersion",
        common
            .and_then(|c| c.get("os_version"))
            .and_then(|v| v.as_str()),
        platform_version.as_deref(),
        &mut differences,
    );
    compare(
        "model",
        common.and_then(|c| c.get("model")).and_then(|v| v.as_str()),
        model.as_deref(),
        &mut differences,
    );
    compare(
        "serial",
        common
            .and_then(|c| c.get("serial_number"))
            .and_then(|v| v.as_str()),
        serial.as_deref(),
        &mut differences,
    );
    // Vendor-specific facts: compared ONLY when the baseline
    // snapshot and the current snapshot share vendor, platform and
    // schema_version. The current snapshot is the newest eligible
    // inventory job's stored facts (the device-observed state);
    // when there is none (facts set by hand), the comparison is
    // skipped, never assumed.
    let (vendor_specific_compared, vendor_differences) =
        compare_vendor_specific(engine, &ci_id, &facts);
    differences.extend(vendor_differences);
    let matches = differences.is_empty();
    Ok(json!({
        "ciId": ci_id,
        "baselineId": baseline_job_id,
        "eligible": true,
        "matches": matches,
        "comparedAt": now_str(),
        "vendorSpecificCompared": vendor_specific_compared,
        "differences": differences,
    }))
}

/// Newest eligible inventory.collect job's stored facts for a CI,
/// normalized to the three-layer shape — the "current" snapshot for
/// vendor-specific comparison. None when no eligible inventory
/// exists (facts set by hand, or only failed/incomplete jobs).
fn newest_eligible_inventory_facts(engine: &Engine, ci_id: &str) -> Option<Value> {
    let ids: Vec<String> = {
        let mut stmt = engine
            .conn
            .prepare(
                "SELECT id FROM relay_jobs WHERE ci_id = ?1 AND capability = 'inventory.collect' AND status = 'closed' ORDER BY finished_at DESC, created_at DESC",
            )
            .ok()?;
        let rows = stmt.query_map(params![ci_id], |r| r.get(0)).ok()?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.ok()?);
        }
        out
    };
    for id in ids {
        let (eligible, _) = baseline_eligibility(engine, &id, ci_id);
        if !eligible {
            continue;
        }
        let result_json: String = engine
            .conn
            .query_row(
                "SELECT result_json FROM relay_jobs WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .ok()?;
        let result: Value = serde_json::from_str(&result_json).ok()?;
        let facts = result
            .get("targets")
            .and_then(|t| t.as_array())
            .and_then(|arr| {
                arr.iter()
                    .find(|t| t.get("ciId").and_then(|c| c.as_str()) == Some(ci_id))
            })
            .and_then(|t| t.get("facts"))
            .and_then(normalize_inventory_facts);
        if let Some(facts) = facts {
            return Some(facts);
        }
    }
    None
}

/// Deep-diff two JSON values, appending leaf differences as
/// {"field": dotted.path, "expected": ..., "actual": ...}. Objects
/// recurse key by key (union of keys); arrays and scalars compare
/// as a whole — a differing array is one difference, not a row-by-row
/// diff (vendor_specific arrays are small and row-shaped).
fn deep_diff_vendor(expected: &Value, actual: &Value, path: &str, out: &mut Vec<Value>) {
    if expected == actual {
        return;
    }
    match (expected.as_object(), actual.as_object()) {
        (Some(e), Some(a)) => {
            let mut keys: Vec<&String> = e.keys().chain(a.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                let ep = e.get(k).unwrap_or(&Value::Null);
                let ap = a.get(k).unwrap_or(&Value::Null);
                deep_diff_vendor(ep, ap, &format!("{path}.{k}"), out);
            }
        }
        _ => {
            out.push(
                json!({"field": path, "expected": expected.clone(), "actual": actual.clone()}),
            );
        }
    }
}

/// Compare vendor_specific between a baseline snapshot and the
/// current snapshot. Returns (compared, differences): compared is
/// false — with no differences — whenever the two snapshots do not
/// share vendor, platform and schema_version, or there is no
/// current snapshot at all.
fn compare_vendor_specific(
    engine: &Engine,
    ci_id: &str,
    baseline_facts: &Value,
) -> (bool, Vec<Value>) {
    let Some(current) = newest_eligible_inventory_facts(engine, ci_id) else {
        return (false, vec![]);
    };
    let get3 = |v: &Value| {
        (
            v.get("vendor")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            v.get("platform")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            v.get("schema_version")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
        )
    };
    let (bv, bp, bs) = get3(baseline_facts);
    let (cv, cp, cs) = get3(&current);
    if bv.is_empty() || bp.is_empty() || bs == 0 || bv != cv || bp != cp || bs != cs {
        return (false, vec![]);
    }
    let b_sub = baseline_facts
        .get("vendor_specific")
        .and_then(|v| v.get(bv.as_str()))
        .and_then(|v| v.get(bp.as_str()))
        .cloned()
        .unwrap_or(json!({}));
    let c_sub = current
        .get("vendor_specific")
        .and_then(|v| v.get(cv.as_str()))
        .and_then(|v| v.get(cp.as_str()))
        .cloned()
        .unwrap_or(json!({}));
    let mut diffs = vec![];
    deep_diff_vendor(
        &b_sub,
        &c_sub,
        &format!("vendor_specific.{bv}.{bp}"),
        &mut diffs,
    );
    (true, diffs)
}

// ---------------------------------------------------------------------------
// Platform capabilities (`device_platform_capabilities`)
// ---------------------------------------------------------------------------

const CAPABILITY_COLUMNS: &[&str] = &[
    "dry_run",
    "commit_confirm",
    "config_replace",
    "rollback",
    "candidate_config",
    "netconf",
];

fn capability_json(platform: &str, capability: &str, value: &str, updated_at: &str) -> Value {
    json!({
        "platform": platform,
        "capability": capability,
        "supported": value == "supported",
        "updatedAt": updated_at,
    })
}

/// `relay.platform.listCapabilities` — bare array. One entry per
/// (platform, capability) pair — six per platform row.
pub fn rpc_platform_list_capabilities(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let _ctx = engine.require_session(
        params,
        "relay.platform.listCapabilities",
        Some(PERM_RELAY_READ),
    )?;
    let platform = p_opt(params, "platform");
    let mut stmt = engine.conn.prepare(&format!(
        "SELECT platform, {}, updated_at FROM device_platform_capabilities WHERE (?1 IS NULL OR platform = ?1) ORDER BY platform ASC",
        CAPABILITY_COLUMNS.join(", ")
    ))?;
    let rows = stmt
        .query_map(params![platform], |r| {
            let platform: String = r.get(0)?;
            let mut values: Vec<String> = Vec::new();
            for i in 0..CAPABILITY_COLUMNS.len() {
                values.push(r.get(1 + i)?);
            }
            let updated_at: String = r.get(1 + CAPABILITY_COLUMNS.len())?;
            Ok((platform, values, updated_at))
        })
        .map_err(ApiError::from)?;
    let mut out: Vec<Value> = Vec::new();
    for r in rows {
        let (platform, values, updated_at) = r.map_err(ApiError::from)?;
        for (i, col) in CAPABILITY_COLUMNS.iter().enumerate() {
            out.push(capability_json(&platform, col, &values[i], &updated_at));
        }
    }
    Ok(Value::Array(out))
}

/// `relay.platform.setCapability` — Admin only. `value` is the
/// stored text (`supported` / `not-supported` / `via-backup-only`);
/// a boolean `supported` is accepted as a shorthand
/// (true -> `supported`, false -> `not-supported`). Upserts the
/// platform row (a new platform starts from the table defaults).
/// `supported` in the response is true only for the exact value
/// `supported` — `via-backup-only` (rollback without archive) is
/// partial support, reported as false rather than overstated.
pub fn rpc_platform_set_capability(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "relay.platform.setCapability",
        Some(PERM_RELAY_MANAGE),
    )?;
    let platform = p_req(params, "platform")?.to_string();
    let capability = p_req(params, "capability")?.to_string();
    if !CAPABILITY_COLUMNS.contains(&capability.as_str()) {
        return Err(ApiError::validation(format!(
            "capability must be one of {} (got '{capability}')",
            CAPABILITY_COLUMNS.join(", ")
        )));
    }
    let value: String = match p_opt(params, "value") {
        Some(v) => {
            if !["supported", "not-supported", "via-backup-only"].contains(&v.as_str()) {
                return Err(ApiError::validation(format!(
                    "value must be supported, not-supported, or via-backup-only (got '{v}')"
                )));
            }
            v
        }
        None => match params.get("supported").and_then(|v| v.as_bool()) {
            Some(true) => "supported".to_string(),
            Some(false) => "not-supported".to_string(),
            None => {
                return Err(ApiError::validation(
                    "relay.platform.setCapability needs value (supported / not-supported / via-backup-only) or supported (boolean)",
                ))
            }
        },
    };
    let plat_o = platform.clone();
    let cap_o = capability.clone();
    let val_o = value.clone();
    let ctx_o = ctx.clone();
    let now = now_str();
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO device_platform_capabilities(platform, updated_by, updated_at) VALUES (?1, ?2, ?3) ON CONFLICT(platform) DO NOTHING",
                params![plat_o, ctx_o.username, now],
            )
            .map_err(ApiError::from)?;
        let changed = engine
            .conn
            .execute(
                &format!(
                    "UPDATE device_platform_capabilities SET {cap_o} = ?1, updated_by = ?2, updated_at = ?3 WHERE platform = ?4"
                ),
                params![val_o, ctx_o.username, now, plat_o],
            )
            .map_err(ApiError::from)?;
        if changed == 0 {
            return Err(ApiError::unknown(format!(
                "platform capability row vanished for '{plat_o}'"
            )));
        }
        emit_relay_event(
            &engine.conn,
            RELAY_CAPABILITY_CHANGED,
            "relay_node",
            "local",
            "local",
            &ctx_o,
            json!({"platform": plat_o, "capability": cap_o, "supported": val_o == "supported"}),
        )?;
        audit_row(
            &engine.conn,
            &ctx_o.username,
            "relay.platform.setCapability",
            &plat_o,
            "success",
            &format!("platform capability {cap_o} -> {val_o} for {plat_o}"),
        )?;
        Ok(())
    })?;
    Ok(capability_json(&platform, &capability, &value, &now))
}

#[cfg(test)]
mod verify_loop_tests {
    use super::*;

    #[test]
    fn verify_run_admitted_like_precheck_run() {
        assert!(READ_ONLY_CAPABILITIES.contains(&"verify.run"));
        assert!(READ_ONLY_CAPABILITIES.contains(&"precheck.run"));
        assert!(KNOWN_WORKER_CAPABILITIES.contains(&"verify.run"));
        // Mutating / plan capabilities stay out of the submit gate.
        assert!(!READ_ONLY_CAPABILITIES.contains(&"config.apply"));
        assert!(!READ_ONLY_CAPABILITIES.contains(&"config.diff"));
    }

    #[test]
    fn sanitize_strips_sensitive_raw_and_non_test_parse_debug() {
        let details = json!({"collections": [
            {"command": "show running-config", "rawText": "secret", "parseDebug": {"x": 1}},
            {"command": "show version", "rawText": "ok", "parseDebug": {"y": 2}}
        ]});
        let prod = sanitize_check_details(&details, false);
        assert!(prod["collections"][0].get("rawText").is_none());
        assert!(prod["collections"][0].get("parseDebug").is_none());
        assert_eq!(prod["collections"][1]["rawText"], json!("ok"));
        assert!(prod["collections"][1].get("parseDebug").is_none());
        // Test Lab phase keeps parseDebug, still strips sensitive raw.
        let test = sanitize_check_details(&details, true);
        assert!(test["collections"][0].get("rawText").is_none());
        assert_eq!(test["collections"][0]["parseDebug"], json!({"x": 1}));
        assert_eq!(test["collections"][1]["parseDebug"], json!({"y": 2}));
    }

    #[test]
    fn scan_and_redact_whole_token_keyword_issue19() {
        // Benign lines survive; real assignments still redact.
        let (out, redacted, _) = scan_and_redact(
            b"set force-password-change disable\nservice password-encryption\npassword hunter2\nsnmp-server community public RO\n",
            None,
        );
        let text = String::from_utf8(out).unwrap();
        assert!(redacted);
        assert!(text.contains("set force-password-change disable"), "{text}");
        assert!(text.contains("service password-encryption"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("public"), "{text}");
    }
}
